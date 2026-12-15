//! GPU renderer: composite tile cache, plan execution, mip generation and
//! presentation.
//!
//! The cache mirrors `engine_render::cache::CompositeCache`: level 0 holds the
//! document composite as premultiplied RGBA8 tiles, level `k` is a 2×2 box
//! filter of level `k−1`, and the viewport samples the level matching the
//! zoom. Tiles touched by features the GPU does not implement (layer styles)
//! are composited by the CPU reference and uploaded, so every document
//! renders; `RenderStats` reports how many tiles took which path.

use crate::arena::{Arena, Key, NONE};
use crate::context::{GpuContext, GpuError, GpuResult};
use crate::plan::{Action, MaskSpec, Plan, PlanOp, Source};
use bytemuck::{Pod, Zeroable};
use engine_core::blend::BlendMode;
use engine_core::geom::IRect;
use engine_core::pixel::{BitDepth, U8_TO_F32, f32_to_u8};
use engine_core::tile::{TILE_SIZE, TileCoord, tiles_in_rect};
use engine_document::Document;
use engine_document::dirty::DirtyRegion;
use engine_document::layer::Layer;
use engine_filters::adjust::{PreparedAdjustment, PreparedView};
use engine_render::cache::{MAX_LEVELS, level_tile_rect};
use engine_render::composite::{CompositeOptions, composite_region, layer_content, mask_values};
use engine_render::viewport::ViewState;
use rustc_hash::FxHashMap;
use serde::Serialize;

const TILE_PX: u64 = (TILE_SIZE as u64) * (TILE_SIZE as u64);
const TILE_BYTES: u64 = TILE_PX * 4;
const STACK_LEVEL_BYTES: u64 = TILE_PX * 16;
const MAX_BATCH: u32 = 16;
const UNIFORM_STRIDE: u64 = 256;

const KIND_CLEAR: u32 = 0;
const KIND_LOAD: u32 = 1;
const KIND_BLEND: u32 = 2;
const KIND_ATOP: u32 = 3;
const KIND_ADJUST: u32 = 4;
const KIND_LERP: u32 = 5;

const SRC_U8: u32 = 0;
const SRC_U16: u32 = 1;
const SRC_F32: u32 = 2;
const SRC_SOLID: u32 = 3;
const SRC_CONTENT: u32 = 4;
const SRC_STACK: u32 = 5;

const MASK_NONE: u32 = 0;
const MASK_GRID: u32 = 1;
const MASK_VALUES: u32 = 2;

const ADJ_LUTS: u32 = 1;
const ADJ_EXPOSURE: u32 = 2;
const ADJ_HUE_SAT: u32 = 3;
const ADJ_VIBRANCE: u32 = 4;
const ADJ_COLOR_BALANCE: u32 = 5;
const ADJ_MATRIX: u32 = 6;
const ADJ_BLACK_WHITE: u32 = 7;
const ADJ_THRESHOLD: u32 = 8;
const ADJ_GRADIENT_MAP: u32 = 9;
const ADJ_PHOTO_FILTER: u32 = 10;
const ADJ_SELECTIVE: u32 = 11;
const ADJ_LUT3D: u32 = 12;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(crate) struct OpGpu {
    kind: u32,
    src_kind: u32,
    dst: u32,
    src_level: u32,
    mode: u32,
    mask_kind: u32,
    mask_default: f32,
    density: f32,
    fill: f32,
    opacity: f32,
    seed_lo: u32,
    seed_hi: u32,
    src_off: [i32; 2],
    mask_off: [i32; 2],
    adj_kind: u32,
    adj_flags: u32,
    adj_slot: u32,
    adj_size: u32,
    _pad: [u32; 4],
    color: [f32; 4],
    p: [[f32; 4]; 10],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct RecGpu {
    src: [u32; 4],
    mask: [u32; 4],
    src_tc: [i32; 2],
    mask_tc: [i32; 2],
    flags: u32,
    content: u32,
    values: u32,
    _pad: u32,
}

impl RecGpu {
    fn empty() -> Self {
        RecGpu {
            src: [NONE; 4],
            mask: [NONE; 4],
            src_tc: [0; 2],
            mask_tc: [0; 2],
            flags: 0,
            content: NONE,
            values: NONE,
            _pad: 0,
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct DispatchGpu {
    op: u32,
    batch: u32,
    consts: u32,
    _pad: u32,
    canvas: [i32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct ViewGpu {
    a: f32,
    b: f32,
    c: f32,
    d: f32,
    e: f32,
    f: f32,
    doc_w: f32,
    doc_h: f32,
    scale: f32,
    nearest: u32,
    lw: i32,
    lh: i32,
    t0x: i32,
    t0y: i32,
    nx: u32,
    ny: u32,
    checker: u32,
    light: u32,
    dark: u32,
    workspace: u32,
    /// Display conversion to sRGB (engine-render `display`): 0 = none.
    display: u32,
    /// Its fixed-point matrix, row-major.
    m: [i32; 9],
    /// View transform (engine-render `ViewLut`): 0 = none.
    lut: u32,
    /// Its gamut warning color, packed RGB.
    warning: u32,
}

/// The view transform grid: two words (RGB and flag, 16 bits each) per point.
const VIEW_LUT_WORDS: usize = 2 * engine_render::display::VIEW_LUT_SIZE.pow(3);

/// Display conversion tables: 256 decode entries, then the 65536-entry
/// encode table packed four bytes per word.
const DISPLAY_LUT_WORDS: usize = 256 + 65536 / 4;

/// Processing work submitted to the GPU since the renderer was created
/// (diagnostics: shows which operations actually ran there).
#[derive(Clone, Copy, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GpuWork {
    pub filter_chunks: u64,
    pub histograms: u64,
    pub offscreen_frames: u64,
}

/// GPU memory budget split.
#[derive(Clone, Copy, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GpuBudget {
    pub arena_bytes: u64,
    pub cache_bytes: u64,
    pub stack_bytes: u64,
}

impl GpuBudget {
    /// Splits `total` (40% arena, 40% composite cache, 20% working stack),
    /// each part limited to the largest buffer the device can bind.
    pub fn from_total(total: u64, max_binding: u64) -> GpuBudget {
        let part = |f: u64| (total / 10 * f).min(max_binding);
        GpuBudget {
            arena_bytes: part(4).max(32 << 20),
            cache_bytes: part(4).max(32 << 20).min(max_binding),
            stack_bytes: part(2).max(16 << 20).min(max_binding),
        }
    }

    pub fn total(&self) -> u64 {
        self.arena_bytes + self.cache_bytes + self.stack_bytes
    }
}

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RenderStats {
    /// Tiles composited on the GPU this frame.
    pub gpu_tiles: u64,
    /// Tiles composited by the CPU reference (layer styles, budget).
    pub cpu_tiles: u64,
    /// Mip tiles built this frame.
    pub mip_tiles: u64,
    pub cache_tiles: u64,
    pub plan_ops: u64,
    pub uploads: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct CacheKey {
    doc: u32,
    level: u8,
    coord: TileCoord,
}

struct CacheEntry {
    slot: u32,
    last_used: u64,
}

/// Composite tile cache in one storage buffer of fixed-size slots.
pub(crate) struct TileCache {
    pub(crate) buffer: wgpu::Buffer,
    slots: u32,
    free: Vec<u32>,
    map: FxHashMap<CacheKey, CacheEntry>,
    frame: u64,
    /// Entries used at or after this stamp are needed by the current frame.
    pin_from: u64,
    stamp: u64,
}

impl TileCache {
    fn new(device: &wgpu::Device, bytes: u64) -> TileCache {
        let slots = (bytes / TILE_BYTES).max(64) as u32;
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("rasterveil composite cache"),
            size: slots as u64 * TILE_BYTES,
            usage: wgpu::BufferUsages::STORAGE
                | wgpu::BufferUsages::COPY_DST
                | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        TileCache {
            buffer,
            slots,
            free: (0..slots).rev().collect(),
            map: FxHashMap::default(),
            frame: 0,
            pin_from: 0,
            stamp: 0,
        }
    }

    fn touch(&mut self, k: &CacheKey) -> Option<u32> {
        self.stamp += 1;
        let s = self.stamp;
        self.map.get_mut(k).map(|e| {
            e.last_used = s;
            e.slot
        })
    }

    /// Allocates a slot, evicting the least recently used tile that is not
    /// pinned (`last_used >= keep_from`).
    fn alloc(&mut self, k: CacheKey, keep_from: u64) -> Option<u32> {
        let slot = match self.free.pop() {
            Some(s) => s,
            None => {
                let victim = self
                    .map
                    .iter()
                    .filter(|(_, e)| e.last_used < keep_from)
                    .min_by_key(|(_, e)| e.last_used)
                    .map(|(k, _)| *k)?;
                self.map.remove(&victim)?.slot
            }
        };
        self.stamp += 1;
        self.map.insert(
            k,
            CacheEntry {
                slot,
                last_used: self.stamp,
            },
        );
        Some(slot)
    }

    fn remove(&mut self, k: &CacheKey) {
        if let Some(e) = self.map.remove(k) {
            self.free.push(e.slot);
        }
    }

    fn forget_doc(&mut self, doc: u32) {
        let keys: Vec<CacheKey> = self.map.keys().filter(|k| k.doc == doc).copied().collect();
        for k in keys {
            self.remove(&k);
        }
    }
}

struct Pipelines {
    composite_layout: wgpu::BindGroupLayout,
    composite: wgpu::ComputePipeline,
    resolve: wgpu::ComputePipeline,
    downsample: wgpu::ComputePipeline,
    present_layout: wgpu::BindGroupLayout,
    present_module: wgpu::ShaderModule,
    present_pipeline_layout: wgpu::PipelineLayout,
    present: FxHashMap<wgpu::TextureFormat, wgpu::RenderPipeline>,
}

pub const COMPOSITE_WGSL: &str = concat!(
    include_str!("shaders/common.wgsl"),
    "\n",
    include_str!("shaders/composite.wgsl")
);
pub const PRESENT_WGSL: &str = include_str!("shaders/present.wgsl");

pub(crate) fn storage(
    binding: u32,
    read_only: bool,
    vis: wgpu::ShaderStages,
) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: vis,
        ty: wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Storage { read_only },
            has_dynamic_offset: false,
            min_binding_size: None,
        },
        count: None,
    }
}

impl Pipelines {
    fn new(device: &wgpu::Device) -> Pipelines {
        let cs = wgpu::ShaderStages::COMPUTE;
        let composite_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("composite"),
            entries: &[
                storage(0, true, cs),
                storage(1, false, cs),
                storage(2, true, cs),
                storage(3, true, cs),
                storage(4, true, cs),
                wgpu::BindGroupLayoutEntry {
                    binding: 5,
                    visibility: cs,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: true,
                        min_binding_size: wgpu::BufferSize::new(
                            std::mem::size_of::<DispatchGpu>() as u64
                        ),
                    },
                    count: None,
                },
                storage(6, false, cs),
            ],
        });
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("composite.wgsl"),
            source: wgpu::ShaderSource::Wgsl(COMPOSITE_WGSL.into()),
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("composite"),
            bind_group_layouts: &[Some(&composite_layout)],
            immediate_size: 0,
        });
        let compute = |entry: &str| {
            device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some(entry),
                layout: Some(&layout),
                module: &module,
                entry_point: Some(entry),
                compilation_options: Default::default(),
                cache: None,
            })
        };
        let composite = compute("composite");
        let resolve = compute("resolve");
        let downsample = compute("downsample");
        let fs = wgpu::ShaderStages::FRAGMENT;
        let present_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("present"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: fs,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                storage(1, true, fs),
                storage(2, true, fs),
                storage(3, true, fs),
                storage(4, true, fs),
            ],
        });
        let present_module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("present.wgsl"),
            source: wgpu::ShaderSource::Wgsl(PRESENT_WGSL.into()),
        });
        let present_pipeline_layout =
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("present"),
                bind_group_layouts: &[Some(&present_layout)],
                immediate_size: 0,
            });
        Pipelines {
            composite_layout,
            composite,
            resolve,
            downsample,
            present_layout,
            present_module,
            present_pipeline_layout,
            present: FxHashMap::default(),
        }
    }

    fn present_pipeline(
        &mut self,
        device: &wgpu::Device,
        format: wgpu::TextureFormat,
    ) -> &wgpu::RenderPipeline {
        let module = &self.present_module;
        let layout = &self.present_pipeline_layout;
        self.present.entry(format).or_insert_with(|| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("present"),
                layout: Some(layout),
                vertex: wgpu::VertexState {
                    module,
                    entry_point: Some("vs"),
                    compilation_options: Default::default(),
                    buffers: &[],
                },
                fragment: Some(wgpu::FragmentState {
                    module,
                    entry_point: Some("fs"),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format,
                        blend: None,
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                multiview_mask: None,
                cache: None,
            })
        })
    }
}

/// Growable GPU buffer.
pub(crate) struct Scratch {
    pub(crate) buffer: wgpu::Buffer,
    usage: wgpu::BufferUsages,
    label: &'static str,
}

impl Scratch {
    pub(crate) fn new(
        device: &wgpu::Device,
        label: &'static str,
        size: u64,
        usage: wgpu::BufferUsages,
    ) -> Scratch {
        Scratch {
            buffer: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size: size.max(256),
                usage: usage | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }),
            usage: usage | wgpu::BufferUsages::COPY_DST,
            label,
        }
    }

    /// Ensures capacity; returns true when the buffer was replaced.
    pub(crate) fn reserve(&mut self, device: &wgpu::Device, size: u64, max: u64) -> bool {
        if self.buffer.size() >= size {
            return false;
        }
        let size = size.next_power_of_two().min(max).max(size).max(256);
        self.buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some(self.label),
            size,
            usage: self.usage,
            mapped_at_creation: false,
        });
        true
    }
}

pub struct GpuRenderer {
    pub ctx: GpuContext,
    pub budget: GpuBudget,
    pipes: Pipelines,
    pub(crate) arena: Arena,
    pub(crate) cache: TileCache,
    stack: Scratch,
    ops: Scratch,
    recs: Scratch,
    origins: Scratch,
    mip_origins: Scratch,
    uniforms: Scratch,
    pages: Scratch,
    view_uniform: wgpu::Buffer,
    /// Tables of the display conversion, and the space they were filled
    /// for.
    display_lut: wgpu::Buffer,
    display_space: Option<engine_color::ColorSpace>,
    /// View transform grid, the transform to apply and the one uploaded.
    view_lut: wgpu::Buffer,
    view_lut_want: Option<std::sync::Arc<engine_render::display::ViewLut>>,
    view_lut_loaded: Option<std::sync::Arc<engine_render::display::ViewLut>>,
    pub(crate) consts: u32,
    stack_capacity_levels: u64,
    /// Filter and analysis pipelines and buffers, created on first use.
    pub(crate) filters: Option<crate::filters::FilterResources>,
    pub work: GpuWork,
    pub(crate) analysis: Option<crate::analysis::AnalysisResources>,
}

fn mode_code(m: BlendMode) -> u32 {
    m.code()
}

impl GpuRenderer {
    pub fn new(ctx: GpuContext, budget: GpuBudget) -> GpuResult<GpuRenderer> {
        let device = &ctx.device;
        let pipes = Pipelines::new(device);
        let mut arena = Arena::new(device, budget.arena_bytes);
        let cache = TileCache::new(device, budget.cache_bytes);
        let consts_bytes: Vec<u8> = bytemuck::cast_slice(&U8_TO_F32[..]).to_vec();
        let consts = arena
            .derived(&ctx.queue, Key::Consts, || Some(consts_bytes))
            .ok_or_else(|| GpuError::Budget("arena too small for constants".into()))?;
        let stack = Scratch::new(
            device,
            "stack",
            STACK_LEVEL_BYTES * 2,
            wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
        );
        let ops = Scratch::new(device, "ops", 64 * 1024, wgpu::BufferUsages::STORAGE);
        let recs = Scratch::new(device, "recs", 256 * 1024, wgpu::BufferUsages::STORAGE);
        let origins = Scratch::new(device, "origins", 4096, wgpu::BufferUsages::STORAGE);
        let mip_origins = Scratch::new(device, "mip origins", 4096, wgpu::BufferUsages::STORAGE);
        let uniforms = Scratch::new(device, "dispatch", 64 * 1024, wgpu::BufferUsages::UNIFORM);
        let pages = Scratch::new(device, "pages", 4096, wgpu::BufferUsages::STORAGE);
        let view_uniform = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("view"),
            size: std::mem::size_of::<ViewGpu>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let display_lut = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("display tables"),
            size: (DISPLAY_LUT_WORDS * 4) as u64,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let view_lut = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("view transform"),
            size: (VIEW_LUT_WORDS * 4) as u64,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let r = GpuRenderer {
            budget,
            pipes,
            arena,
            cache,
            stack,
            ops,
            recs,
            origins,
            mip_origins,
            uniforms,
            pages,
            view_uniform,
            display_lut,
            display_space: None,
            view_lut,
            view_lut_want: None,
            view_lut_loaded: None,
            consts,
            stack_capacity_levels: 2,
            filters: None,
            work: GpuWork::default(),
            analysis: None,
            ctx,
        };
        r.ctx.check()?;
        Ok(r)
    }

    pub fn info(&self) -> &crate::context::GpuInfo {
        &self.ctx.info
    }

    /// Bytes of GPU memory allocated by the renderer.
    pub fn allocated_bytes(&self) -> u64 {
        self.arena.bytes()
            + self.cache.slots as u64 * TILE_BYTES
            + self.stack.buffer.size()
            + self.ops.buffer.size()
            + self.recs.buffer.size()
            + self.uniforms.buffer.size()
            + self.pages.buffer.size()
            + self.filters.as_ref().map_or(0, |f| f.allocated_bytes())
            + self.analysis.as_ref().map_or(0, |a| a.allocated_bytes())
    }

    /// Starts a new pinning epoch: cache tiles touched from now on are kept
    /// until the next call (a frame, a histogram).
    pub(crate) fn pin_new_frame(&mut self) {
        self.cache.frame += 1;
        self.cache.stamp += 1;
        self.cache.pin_from = self.cache.stamp;
    }

    pub fn cache_tiles(&self) -> usize {
        self.cache.map.len()
    }

    /// Applies document invalidation to the composite cache.
    pub fn invalidate(&mut self, doc_id: u32, doc: &Document, dirty: &DirtyRegion) {
        if dirty.is_empty() {
            return;
        }
        if dirty.is_full() {
            self.cache.forget_doc(doc_id);
            return;
        }
        let canvas = doc.canvas_rect();
        for r in dirty.rects() {
            let r = r.intersect(&canvas);
            if r.is_empty() {
                continue;
            }
            for level in 0..MAX_LEVELS {
                let s = TILE_SIZE << level;
                let t0 = TileCoord::new(r.x.div_euclid(s), r.y.div_euclid(s));
                let t1 = TileCoord::new(
                    (r.right() - 1).div_euclid(s),
                    (r.bottom() - 1).div_euclid(s),
                );
                for ty in t0.ty..=t1.ty {
                    for tx in t0.tx..=t1.tx {
                        self.cache.remove(&CacheKey {
                            doc: doc_id,
                            level: level as u8,
                            coord: TileCoord::new(tx, ty),
                        });
                    }
                }
            }
        }
    }

    pub fn forget_doc(&mut self, doc_id: u32) {
        self.cache.forget_doc(doc_id);
        self.arena.forget_doc(doc_id);
    }

    // -----------------------------------------------------------------
    // Plan → GPU operations

    pub(crate) fn frame_ops(&self, plan: &Plan) -> Vec<OpGpu> {
        plan.ops.iter().map(op_record).collect()
    }

    /// Resolves per-tile resources for one plan op; returns false when the
    /// arena cannot hold them.
    fn resolve_rec(
        &mut self,
        doc_id: u32,
        doc: &Document,
        op: &PlanOp,
        gop: &mut OpGpu,
        tile: IRect,
        rec: &mut RecGpu,
    ) -> bool {
        let queue = &self.ctx.queue;
        let part = tile.intersect(&doc.canvas_rect());
        let coord = TileCoord::containing(tile.x, tile.y);
        let (mask, bounds) = match op {
            PlanOp::Clear { .. } => (None, None),
            PlanOp::Draw(d) => (d.mask.as_ref(), d.bounds),
            PlanOp::Adjust { mask, .. } | PlanOp::Lerp { mask, .. } => (mask.as_ref(), None),
        };
        if let Some(b) = bounds
            && !b.intersects(&part)
        {
            rec.flags = 1;
            return true;
        }
        if let PlanOp::Draw(d) = op {
            match &d.src {
                Source::Raster(content) => {
                    let off = content.offset;
                    let local = tile.translate(-off.0, -off.1);
                    let tc0 = TileCoord::containing(local.x, local.y);
                    rec.src_tc = [tc0.tx, tc0.ty];
                    for c in tiles_in_rect(local) {
                        let (ix, iy) = (c.tx - tc0.tx, c.ty - tc0.ty);
                        if !(0..2).contains(&ix) || !(0..2).contains(&iy) {
                            continue;
                        }
                        if let Some(t) = content.pixels.tile(c) {
                            match self.arena.tile(queue, t) {
                                Some(o) => rec.src[(iy * 2 + ix) as usize] = o,
                                None => return false,
                            }
                        }
                    }
                }
                Source::Content(layer) => {
                    let key = Key::Content {
                        doc: doc_id,
                        layer: layer.id,
                        rev: layer.revision,
                        tile: coord,
                    };
                    let made = self.arena.derived(queue, key, || {
                        let buf = layer_content(doc, layer, tile, &CompositeOptions::default())
                            .ok()??;
                        Some(bytemuck::cast_slice(&buf.data).to_vec())
                    });
                    match made {
                        Some(o) => rec.content = o,
                        None => return false,
                    }
                }
                Source::Solid(_) | Source::Stack(_) => {}
            }
        }
        if let Some(m) = mask {
            match m {
                MaskSpec::Grid(mask) => {
                    let local = tile.translate(-mask.offset.0, -mask.offset.1);
                    let tc0 = TileCoord::containing(local.x, local.y);
                    rec.mask_tc = [tc0.tx, tc0.ty];
                    for c in tiles_in_rect(local) {
                        let (ix, iy) = (c.tx - tc0.tx, c.ty - tc0.ty);
                        if !(0..2).contains(&ix) || !(0..2).contains(&iy) {
                            continue;
                        }
                        if let Some(t) = mask.grid.tile(c) {
                            match self.arena.mask(queue, t) {
                                Some(o) => rec.mask[(iy * 2 + ix) as usize] = o,
                                None => return false,
                            }
                        }
                    }
                }
                MaskSpec::Values(layer) => {
                    let key = Key::Values {
                        doc: doc_id,
                        layer: layer.id,
                        rev: layer.revision,
                        tile: coord,
                    };
                    let made = self.arena.derived(queue, key, || {
                        let v = mask_values(layer, tile).ok()??;
                        Some(bytemuck::cast_slice(&v).to_vec())
                    });
                    match made {
                        Some(o) => rec.values = o,
                        None => return false,
                    }
                }
            }
        }
        if let PlanOp::Adjust {
            layer, adjustment, ..
        } = op
            && needs_tables(gop.adj_kind)
        {
            let key = Key::Adjust {
                doc: doc_id,
                layer: layer.id,
                rev: layer.revision,
            };
            let made = self.arena.derived(queue, key, || {
                Some(adjustment_tables(&PreparedAdjustment::new(adjustment)))
            });
            match made {
                Some(o) => gop.adj_slot = o,
                None => return false,
            }
        }
        true
    }

    fn ensure_stack(&mut self, levels: u64, batch: u64) -> GpuResult<()> {
        let max_binding = self.ctx.max_binding();
        let need = levels * batch * STACK_LEVEL_BYTES;
        if need > self.ctx.max_binding() {
            return Err(GpuError::Budget(format!("{levels} compositing levels")));
        }
        self.stack.reserve(&self.ctx.device, need, max_binding);
        self.stack_capacity_levels = self.stack_capacity_levels.max(levels);
        Ok(())
    }

    fn bind_group(&self, origins: &wgpu::Buffer) -> wgpu::BindGroup {
        fn e(b: u32, buf: &wgpu::Buffer) -> wgpu::BindGroupEntry<'_> {
            wgpu::BindGroupEntry {
                binding: b,
                resource: buf.as_entire_binding(),
            }
        }
        self.ctx
            .device
            .create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("composite"),
                layout: &self.pipes.composite_layout,
                entries: &[
                    e(0, &self.arena.buffer),
                    e(1, &self.stack.buffer),
                    e(2, &self.ops.buffer),
                    e(3, &self.recs.buffer),
                    e(4, origins),
                    wgpu::BindGroupEntry {
                        binding: 5,
                        resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                            buffer: &self.uniforms.buffer,
                            offset: 0,
                            size: wgpu::BufferSize::new(std::mem::size_of::<DispatchGpu>() as u64),
                        }),
                    },
                    e(6, &self.cache.buffer),
                ],
            })
    }

    /// Batch size that keeps the working stack within budget.
    fn batch_size(&self, levels: u32) -> u32 {
        let per_tile = levels.max(1) as u64 * STACK_LEVEL_BYTES;
        let fit = (self.budget.stack_bytes / per_tile).max(1);
        fit.min(MAX_BATCH as u64) as u32
    }

    /// Composites level-0 tiles `coords` (already allocated to `slots`).
    /// Tiles the plan leaves to the CPU are composited by the reference
    /// compositor and uploaded. Returns (gpu tiles, cpu tiles).
    fn composite_tiles(
        &mut self,
        doc_id: u32,
        doc: &Document,
        plan: &Plan,
        frame_ops: &[OpGpu],
        tiles: &[(TileCoord, u32)],
    ) -> GpuResult<(u64, u64)> {
        let canvas = doc.canvas_rect();
        let mut gpu: Vec<(TileCoord, u32)> = Vec::new();
        let mut cpu = 0u64;
        for &(c, slot) in tiles {
            let r = c.rect();
            if plan.gpu_renders(r.intersect(&canvas)) {
                gpu.push((c, slot));
            } else {
                self.cpu_tile(doc, c, slot)?;
                cpu += 1;
            }
        }
        if gpu.is_empty() {
            return Ok((0, cpu));
        }
        if plan.is_empty() {
            // Nothing visible: transparent tiles.
            let zero = vec![0u8; TILE_BYTES as usize];
            for (_, slot) in &gpu {
                self.ctx
                    .queue
                    .write_buffer(&self.cache.buffer, *slot as u64 * TILE_BYTES, &zero);
            }
            return Ok((gpu.len() as u64, cpu));
        }
        let levels = plan.levels;
        let batch = self.batch_size(levels);
        let mut done = 0u64;
        let mut i = 0usize;
        while i < gpu.len() {
            let n = (gpu.len() - i).min(batch as usize);
            let chunk: Vec<(TileCoord, u32)> = gpu[i..i + n].to_vec();
            match self.composite_batch(doc_id, doc, plan, frame_ops, &chunk) {
                Ok(()) => done += n as u64,
                Err(GpuError::Budget(_)) => {
                    // Arena or stack too small for this document: CPU reference.
                    for &(c, slot) in &chunk {
                        self.cpu_tile(doc, c, slot)?;
                        cpu += 1;
                    }
                }
                Err(e) => return Err(e),
            }
            i += n;
        }
        Ok((done, cpu))
    }

    fn cpu_tile(&mut self, doc: &Document, c: TileCoord, slot: u32) -> GpuResult<()> {
        let tr = c.rect();
        let part = tr.intersect(&doc.canvas_rect());
        let mut data = vec![0u8; TILE_BYTES as usize];
        if !part.is_empty() {
            let buf = composite_region(doc, part, &CompositeOptions::default())
                .map_err(|e| GpuError::Failed(e.to_string()))?;
            let pw = part.w as usize;
            for y in 0..part.h as usize {
                let ty = (part.y - tr.y) as usize + y;
                let tx = (part.x - tr.x) as usize;
                let to = (ty * TILE_SIZE as usize + tx) * 4;
                for i in 0..pw * 4 {
                    data[to + i] = f32_to_u8(buf.data[y * pw * 4 + i]);
                }
            }
        }
        self.ctx
            .queue
            .write_buffer(&self.cache.buffer, slot as u64 * TILE_BYTES, &data);
        Ok(())
    }

    fn composite_batch(
        &mut self,
        doc_id: u32,
        doc: &Document,
        plan: &Plan,
        frame_ops: &[OpGpu],
        tiles: &[(TileCoord, u32)],
    ) -> GpuResult<()> {
        let b = tiles.len();
        let max_binding = self.ctx.max_binding();
        self.ensure_stack(plan.levels as u64, b as u64)?;
        self.arena.next_epoch();
        let mut ops: Vec<OpGpu> = frame_ops.to_vec();
        let mut recs = vec![RecGpu::empty(); ops.len() * b];
        for (oi, op) in plan.ops.iter().enumerate() {
            for (t, (c, _)) in tiles.iter().enumerate() {
                let rec = &mut recs[oi * b + t];
                if !self.resolve_rec(doc_id, doc, op, &mut ops[oi], c.rect(), rec) {
                    return Err(GpuError::Budget("arena".into()));
                }
            }
        }
        let origins: Vec<[i32; 4]> = tiles
            .iter()
            .map(|(c, slot)| {
                let r = c.rect();
                [r.x, r.y, *slot as i32, 0]
            })
            .collect();
        let canvas = doc.canvas_rect();
        let dispatches: Vec<u8> = (0..ops.len().max(1))
            .flat_map(|i| {
                let d = DispatchGpu {
                    op: i as u32,
                    batch: b as u32,
                    consts: self.consts,
                    _pad: 0,
                    canvas: [canvas.x, canvas.y, canvas.w, canvas.h],
                };
                let mut bytes = bytemuck::bytes_of(&d).to_vec();
                bytes.resize(UNIFORM_STRIDE as usize, 0);
                bytes
            })
            .collect();
        let device = &self.ctx.device;
        self.ops.reserve(
            device,
            (ops.len() * std::mem::size_of::<OpGpu>()) as u64,
            max_binding,
        );
        self.recs.reserve(
            device,
            (recs.len() * std::mem::size_of::<RecGpu>()) as u64,
            max_binding,
        );
        self.origins
            .reserve(device, (origins.len() * 16) as u64, max_binding);
        self.uniforms
            .reserve(device, dispatches.len() as u64, max_binding);
        let queue = &self.ctx.queue;
        queue.write_buffer(&self.ops.buffer, 0, bytemuck::cast_slice(&ops));
        queue.write_buffer(&self.recs.buffer, 0, bytemuck::cast_slice(&recs));
        queue.write_buffer(&self.origins.buffer, 0, bytemuck::cast_slice(&origins));
        queue.write_buffer(&self.uniforms.buffer, 0, &dispatches);
        let bg = self.bind_group(&self.origins.buffer);
        let mut enc = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("composite"),
        });
        {
            let mut pass = enc.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("composite"),
                timestamp_writes: None,
            });
            pass.set_pipeline(&self.pipes.composite);
            for i in 0..ops.len() {
                pass.set_bind_group(0, &bg, &[(i as u64 * UNIFORM_STRIDE) as u32]);
                pass.dispatch_workgroups(16, 16, b as u32);
            }
            pass.set_pipeline(&self.pipes.resolve);
            pass.set_bind_group(0, &bg, &[0]);
            pass.dispatch_workgroups(16, 16, b as u32);
        }
        queue.submit(Some(enc.finish()));
        self.ctx.check()
    }

    /// Builds mip tiles: `parents[i]` from its four children slots.
    fn downsample(&mut self, jobs: &[(u32, [u32; 4])]) -> GpuResult<()> {
        let max_binding = self.ctx.max_binding();
        if jobs.is_empty() {
            return Ok(());
        }
        for chunk in jobs.chunks(MAX_BATCH as usize) {
            let data: Vec<[i32; 4]> = chunk
                .iter()
                .flat_map(|(p, c)| {
                    [
                        [*p as i32, c[0] as i32, c[1] as i32, c[2] as i32],
                        [c[3] as i32, 0, 0, 0],
                    ]
                })
                .collect();
            let d = DispatchGpu {
                op: 0,
                batch: chunk.len() as u32,
                consts: self.consts,
                _pad: 0,
                canvas: [0; 4],
            };
            self.mip_origins
                .reserve(&self.ctx.device, (data.len() * 16) as u64, max_binding);
            self.uniforms
                .reserve(&self.ctx.device, UNIFORM_STRIDE, max_binding);
            let queue = &self.ctx.queue;
            queue.write_buffer(&self.mip_origins.buffer, 0, bytemuck::cast_slice(&data));
            queue.write_buffer(&self.uniforms.buffer, 0, bytemuck::bytes_of(&d));
            let bg = self.bind_group(&self.mip_origins.buffer);
            let mut enc = self
                .ctx
                .device
                .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                    label: Some("mips"),
                });
            {
                let mut pass = enc.begin_compute_pass(&wgpu::ComputePassDescriptor {
                    label: Some("mips"),
                    timestamp_writes: None,
                });
                pass.set_pipeline(&self.pipes.downsample);
                pass.set_bind_group(0, &bg, &[0]);
                pass.dispatch_workgroups(16, 16, chunk.len() as u32);
            }
            queue.submit(Some(enc.finish()));
        }
        self.ctx.check()
    }

    // -----------------------------------------------------------------
    // Cache management

    /// Makes sure the given tiles exist in the cache, compositing level 0
    /// and building mips as needed. `pin` marks tiles needed by the frame.
    pub(crate) fn ensure_tiles(
        &mut self,
        doc_id: u32,
        doc: &Document,
        plan: &Plan,
        frame_ops: &[OpGpu],
        level: usize,
        coords: &[TileCoord],
        stats: &mut RenderStats,
    ) -> GpuResult<Vec<u32>> {
        let canvas = doc.canvas_rect();
        let key = |c: TileCoord, l: usize| CacheKey {
            doc: doc_id,
            level: l as u8,
            coord: c,
        };
        let mut slots = vec![NONE; coords.len()];
        let mut missing: Vec<usize> = Vec::new();
        for (i, c) in coords.iter().enumerate() {
            match self.cache.touch(&key(*c, level)) {
                Some(s) => slots[i] = s,
                None => missing.push(i),
            }
        }
        if missing.is_empty() {
            return Ok(slots);
        }
        if level == 0 {
            let mut jobs = Vec::with_capacity(missing.len());
            for &i in &missing {
                let s = self
                    .cache
                    .alloc(key(coords[i], 0), self.cache.pin_from)
                    .ok_or_else(|| GpuError::Budget("composite cache".into()))?;
                slots[i] = s;
                jobs.push((coords[i], s));
            }
            let (g, c) = self.composite_tiles(doc_id, doc, plan, frame_ops, &jobs)?;
            stats.gpu_tiles += g;
            stats.cpu_tiles += c;
            return Ok(slots);
        }
        // Parents are built a few at a time: their children stay pinned
        // only until the parents exist, which bounds peak cache use for
        // zoomed-out views of large documents.
        for group in missing.chunks(4) {
            let mut children: Vec<TileCoord> = Vec::new();
            let mut quads: Vec<[Option<usize>; 4]> = Vec::new();
            for &i in group {
                let c = coords[i];
                let mut quad = [None; 4];
                for (q, (qx, qy)) in [(0, 0), (1, 0), (0, 1), (1, 1)].iter().enumerate() {
                    let ch = TileCoord::new(c.tx * 2 + qx, c.ty * 2 + qy);
                    if level_tile_rect(level - 1, ch).intersects(&canvas) {
                        quad[q] = Some(children.len());
                        children.push(ch);
                    }
                }
                quads.push(quad);
            }
            let child_slots =
                self.ensure_tiles(doc_id, doc, plan, frame_ops, level - 1, &children, stats)?;
            let mut jobs = Vec::with_capacity(group.len());
            for (g, &i) in group.iter().enumerate() {
                let s = self
                    .cache
                    .alloc(key(coords[i], level), self.cache.pin_from)
                    .ok_or_else(|| GpuError::Budget("composite cache".into()))?;
                slots[i] = s;
                let quad = quads[g].map(|q| q.map_or(NONE, |k| child_slots[k]));
                jobs.push((s, quad));
            }
            self.downsample(&jobs)?;
            stats.mip_tiles += jobs.len() as u64;
            // Children below the presented level are no longer needed.
            let unpinned = self.cache.pin_from.saturating_sub(1);
            for ch in &children {
                if let Some(e) = self.cache.map.get_mut(&key(*ch, level - 1)) {
                    e.last_used = unpinned;
                }
            }
        }
        Ok(slots)
    }

    /// Renders `view` of the document into `target` (a surface texture or
    /// an offscreen texture of `format`).
    /// The view transform (Duotone inks, soft proof) of the next frames;
    /// `None` for none. Uploaded once per transform.
    pub fn set_view_lut(&mut self, lut: Option<std::sync::Arc<engine_render::display::ViewLut>>) {
        self.view_lut_want = lut;
    }

    pub fn render(
        &mut self,
        doc_id: u32,
        doc: &Document,
        view: &ViewState,
        target: &wgpu::TextureView,
        format: wgpu::TextureFormat,
    ) -> GpuResult<RenderStats> {
        self.ctx.check()?;
        let max_binding = self.ctx.max_binding();
        view.validate()
            .map_err(|e| GpuError::Failed(e.to_string()))?;
        let mut stats = RenderStats::default();
        let plan = Plan::build(doc);
        stats.plan_ops = plan.ops.len() as u64;
        let frame_ops = self.frame_ops(&plan);
        self.pin_new_frame();
        let canvas = doc.canvas_rect();
        let level = view.mip_level();
        let visible = view.visible_doc_rect().intersect(&canvas);
        let s = TILE_SIZE << level;
        let (t0, nx, ny) = if visible.is_empty() {
            (TileCoord::new(0, 0), 0u32, 0u32)
        } else {
            let t0 = TileCoord::new(visible.x.div_euclid(s), visible.y.div_euclid(s));
            let t1 = TileCoord::new(
                (visible.right() - 1).div_euclid(s),
                (visible.bottom() - 1).div_euclid(s),
            );
            (t0, (t1.tx - t0.tx + 1) as u32, (t1.ty - t0.ty + 1) as u32)
        };
        let mut coords = Vec::with_capacity((nx * ny) as usize);
        for ty in 0..ny as i32 {
            for tx in 0..nx as i32 {
                coords.push(TileCoord::new(t0.tx + tx, t0.ty + ty));
            }
        }
        let uploads_before = self.arena.uploads;
        let slots =
            self.ensure_tiles(doc_id, doc, &plan, &frame_ops, level, &coords, &mut stats)?;
        // Keep the CPU tiles referenced by the GPU mirror bounded in time.
        self.arena.trim(4096);
        stats.uploads = self.arena.uploads - uploads_before;
        stats.cache_tiles = self.cache.map.len() as u64;

        let scale = (1u32 << level) as f64;
        let inv = view.screen_to_doc();
        let pack = |c: [u8; 3]| c[0] as u32 | (c[1] as u32) << 8 | (c[2] as u32) << 16;
        let display = engine_render::display::DisplayTransform::for_space(doc.color_space);
        if let Some(t) = display
            && self.display_space != Some(doc.color_space)
        {
            let mut words = Vec::with_capacity(DISPLAY_LUT_WORDS);
            words.extend(t.decode.iter().map(|&v| v as u32));
            words.extend(
                t.encode
                    .chunks_exact(4)
                    .map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]])),
            );
            self.ctx
                .queue
                .write_buffer(&self.display_lut, 0, bytemuck::cast_slice(&words));
            self.display_space = Some(doc.color_space);
        }
        let m = display.map_or([[0; 3]; 3], |t| t.matrix);
        if let Some(l) = &self.view_lut_want
            && !self
                .view_lut_loaded
                .as_ref()
                .is_some_and(|u| std::sync::Arc::ptr_eq(u, l))
        {
            let words: Vec<u32> = l
                .data
                .iter()
                .flat_map(|e| {
                    [
                        e[0] as u32 | (e[1] as u32) << 16,
                        e[2] as u32 | (e[3] as u32) << 16,
                    ]
                })
                .collect();
            self.ctx
                .queue
                .write_buffer(&self.view_lut, 0, bytemuck::cast_slice(&words));
            self.view_lut_loaded = Some(l.clone());
        }
        let lut_warning = self.view_lut_want.as_ref().map(|l| pack(l.warning));
        let vg = ViewGpu {
            a: inv.a as f32,
            b: inv.b as f32,
            c: inv.c as f32,
            d: inv.d as f32,
            e: inv.e as f32,
            f: inv.f as f32,
            doc_w: doc.width() as f32,
            doc_h: doc.height() as f32,
            scale: scale as f32,
            nearest: (view.zoom >= 1.0) as u32,
            lw: ((doc.width() as f64) / scale).ceil() as i32,
            lh: ((doc.height() as f64) / scale).ceil() as i32,
            t0x: t0.tx,
            t0y: t0.ty,
            nx,
            ny,
            checker: view.checker_size.max(1),
            light: pack(view.checker_light),
            dark: pack(view.checker_dark),
            workspace: pack(view.workspace),
            display: display.is_some() as u32,
            m: [
                m[0][0], m[0][1], m[0][2], m[1][0], m[1][1], m[1][2], m[2][0], m[2][1], m[2][2],
            ],
            lut: lut_warning.is_some() as u32,
            warning: lut_warning.unwrap_or(0),
        };
        let queue = &self.ctx.queue;
        queue.write_buffer(&self.view_uniform, 0, bytemuck::bytes_of(&vg));
        let page_data: Vec<u32> = if slots.is_empty() { vec![NONE] } else { slots };
        self.pages
            .reserve(&self.ctx.device, (page_data.len() * 4) as u64, max_binding);
        queue.write_buffer(&self.pages.buffer, 0, bytemuck::cast_slice(&page_data));
        let device = &self.ctx.device;
        let bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("present"),
            layout: &self.pipes.present_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: self.view_uniform.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: self.cache.buffer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: self.pages.buffer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: self.display_lut.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: self.view_lut.as_entire_binding(),
                },
            ],
        });
        let pipeline = self.pipes.present_pipeline(device, format);
        let mut enc = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("present"),
        });
        {
            let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("present"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: target,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, &bg, &[]);
            pass.draw(0..3, 0..1);
        }
        queue.submit(Some(enc.finish()));
        self.ctx.check()?;
        Ok(stats)
    }
}

fn needs_tables(kind: u32) -> bool {
    matches!(kind, ADJ_LUTS | ADJ_GRADIENT_MAP | ADJ_LUT3D)
}

/// Arena layout of an adjustment's tables (see `apply_adjustment` in WGSL).
fn adjustment_tables(p: &PreparedAdjustment) -> Vec<u8> {
    let mut words: Vec<f32> = Vec::new();
    match p.view() {
        PreparedView::Luts { master, rgb } => {
            let lut = engine_filters::curves::LUT_SIZE;
            words.resize(lut * 4, 0.0);
            if let Some(m) = master {
                words[..lut].copy_from_slice(m);
            }
            if let Some(l) = rgb {
                for k in 0..3 {
                    words[lut * (k + 1)..lut * (k + 2)].copy_from_slice(l[k]);
                }
            }
        }
        PreparedView::GradientMap(t) => words.extend(t.iter().flatten()),
        PreparedView::Lut3d { data, .. } => words.extend_from_slice(data),
        _ => words.push(0.0),
    }
    bytemuck::cast_slice(&words).to_vec()
}

fn op_record(op: &PlanOp) -> OpGpu {
    let mut g = OpGpu::zeroed();
    let set_mask = |g: &mut OpGpu, m: Option<&MaskSpec>| match m {
        None => g.mask_kind = MASK_NONE,
        Some(MaskSpec::Grid(mask)) => {
            g.mask_kind = MASK_GRID;
            g.mask_default = mask.grid.default_value() as f32 / 255.0;
            g.density = mask.density.clamp(0.0, 1.0);
            g.mask_off = [mask.offset.0, mask.offset.1];
        }
        Some(MaskSpec::Values(_)) => g.mask_kind = MASK_VALUES,
    };
    match op {
        PlanOp::Clear { dst } => {
            g.kind = KIND_CLEAR;
            g.dst = *dst;
        }
        PlanOp::Draw(d) => {
            g.kind = match d.action {
                Action::Load => KIND_LOAD,
                Action::Blend => KIND_BLEND,
                Action::Atop => KIND_ATOP,
            };
            g.dst = d.dst;
            g.mode = mode_code(d.mode);
            g.fill = d.fill;
            g.opacity = d.opacity;
            g.seed_lo = d.seed as u32;
            g.seed_hi = (d.seed >> 32) as u32;
            set_mask(&mut g, d.mask.as_ref());
            match &d.src {
                Source::Raster(c) => {
                    g.src_kind = match c.pixels.depth() {
                        BitDepth::U8 => SRC_U8,
                        BitDepth::U16 => SRC_U16,
                        BitDepth::F32 => SRC_F32,
                    };
                    g.src_off = [c.offset.0, c.offset.1];
                }
                Source::Solid(col) => {
                    g.src_kind = SRC_SOLID;
                    g.color = *col;
                }
                Source::Content(_) => g.src_kind = SRC_CONTENT,
                Source::Stack(l) => {
                    g.src_kind = SRC_STACK;
                    g.src_level = *l;
                }
            }
        }
        PlanOp::Adjust {
            dst,
            adjustment,
            mode,
            opacity,
            mask,
            ..
        } => {
            g.kind = KIND_ADJUST;
            g.dst = *dst;
            g.mode = mode_code(*mode);
            g.opacity = *opacity;
            set_mask(&mut g, mask.as_ref());
            g.adj_slot = NONE;
            let prepared = PreparedAdjustment::new(adjustment);
            fill_adjustment(&mut g, &prepared);
        }
        PlanOp::Lerp {
            dst,
            before,
            opacity,
            mask,
        } => {
            g.kind = KIND_LERP;
            g.dst = *dst;
            g.src_level = *before;
            g.opacity = *opacity;
            set_mask(&mut g, mask.as_ref());
        }
    }
    g
}

fn fill_adjustment(g: &mut OpGpu, p: &PreparedAdjustment) {
    let b = |v: bool| v as u32;
    match p.view() {
        PreparedView::Identity => g.adj_kind = 0,
        PreparedView::Luts { master, rgb } => {
            g.adj_kind = ADJ_LUTS;
            g.adj_flags = b(master.is_some()) | b(rgb.is_some()) << 1;
        }
        PreparedView::Exposure {
            mul,
            offset,
            inv_gamma,
        } => {
            g.adj_kind = ADJ_EXPOSURE;
            g.p[0] = [mul, offset, inv_gamma, 0.0];
        }
        PreparedView::HueSat {
            hue,
            sat,
            light,
            colorize,
        } => {
            g.adj_kind = ADJ_HUE_SAT;
            g.adj_flags = b(colorize);
            g.p[0] = [hue, sat, light, 0.0];
        }
        PreparedView::Vibrance { vib, sat } => {
            g.adj_kind = ADJ_VIBRANCE;
            g.p[0] = [vib, sat, 0.0, 0.0];
        }
        PreparedView::ColorBalance { shifts, preserve } => {
            g.adj_kind = ADJ_COLOR_BALANCE;
            g.adj_flags = b(preserve);
            for (k, s) in shifts.iter().enumerate() {
                g.p[k] = [s[0], s[1], s[2], 0.0];
            }
        }
        PreparedView::Matrix { m, mono } => {
            g.adj_kind = ADJ_MATRIX;
            g.adj_flags = b(mono);
            for (k, row) in m.iter().enumerate() {
                g.p[k] = *row;
            }
        }
        PreparedView::BlackWhite { weights, tint } => {
            g.adj_kind = ADJ_BLACK_WHITE;
            g.adj_flags = b(tint.is_some());
            g.p[0] = [weights[0], weights[1], weights[2], weights[3]];
            g.p[1] = [weights[4], weights[5], 0.0, 0.0];
            if let Some(t) = tint {
                g.p[2] = [t[0], t[1], t[2], 0.0];
            }
        }
        PreparedView::Threshold(t) => {
            g.adj_kind = ADJ_THRESHOLD;
            g.p[0] = [t, 0.0, 0.0, 0.0];
        }
        PreparedView::GradientMap(t) => {
            g.adj_kind = ADJ_GRADIENT_MAP;
            g.adj_size = t.len() as u32;
        }
        PreparedView::PhotoFilter {
            color,
            density,
            preserve,
        } => {
            g.adj_kind = ADJ_PHOTO_FILTER;
            g.adj_flags = b(preserve);
            g.p[0] = [color[0], color[1], color[2], density];
        }
        PreparedView::Selective { ranges, absolute } => {
            g.adj_kind = ADJ_SELECTIVE;
            g.adj_flags = b(absolute);
            for (k, r) in ranges.iter().enumerate() {
                g.p[k] = *r;
            }
        }
        PreparedView::Lut3d { size, .. } => {
            g.adj_kind = ADJ_LUT3D;
            g.adj_size = size as u32;
        }
    }
}

#[allow(dead_code)]
fn _layer_unused(_: &Layer) {}

/// Synchronous readback for native tests and benchmarks (browsers cannot
/// block on GPU work; the web path never reads composites back).
#[cfg(not(target_arch = "wasm32"))]
impl GpuRenderer {
    fn read_buffer(&self, src: &wgpu::Buffer, offset: u64, size: u64) -> GpuResult<Vec<u8>> {
        let device = &self.ctx.device;
        let staging = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("readback"),
            size,
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let mut enc = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("readback"),
        });
        enc.copy_buffer_to_buffer(src, offset, &staging, 0, size);
        self.ctx.queue.submit(Some(enc.finish()));
        self.map_read(&staging)
    }

    fn map_read(&self, staging: &wgpu::Buffer) -> GpuResult<Vec<u8>> {
        let slice = staging.slice(..);
        let (tx, rx) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |r| {
            let _ = tx.send(r);
        });
        self.ctx
            .device
            .poll(wgpu::PollType::wait_indefinitely())
            .map_err(|e| GpuError::Failed(e.to_string()))?;
        rx.recv()
            .map_err(|e| GpuError::Failed(e.to_string()))?
            .map_err(|e| GpuError::Failed(e.to_string()))?;
        let data = slice
            .get_mapped_range()
            .map_err(|e| GpuError::Failed(e.to_string()))?
            .to_vec();
        staging.unmap();
        self.ctx.check()?;
        Ok(data)
    }

    /// Composites one level-0 tile on the GPU and returns the premultiplied
    /// f32 result before quantization (for CPU/GPU equivalence tests).
    /// Fails when the plan leaves the tile to the CPU.
    pub fn composite_tile_f32(
        &mut self,
        doc_id: u32,
        doc: &Document,
        coord: TileCoord,
    ) -> GpuResult<Vec<f32>> {
        let plan = Plan::build(doc);
        if !plan.gpu_renders(coord.rect().intersect(&doc.canvas_rect())) {
            return Err(GpuError::Failed("tile is rendered by the CPU".into()));
        }
        let frame_ops = self.frame_ops(&plan);
        let key = CacheKey {
            doc: u32::MAX,
            level: 0,
            coord,
        };
        let slot = self
            .cache
            .alloc(key, u64::MAX)
            .ok_or_else(|| GpuError::Budget("composite cache".into()))?;
        let r = self.composite_batch(doc_id, doc, &plan, &frame_ops, &[(coord, slot)]);
        self.cache.remove(&key);
        r?;
        let bytes = self.read_buffer(&self.stack.buffer, 0, STACK_LEVEL_BYTES)?;
        Ok(bytemuck::cast_slice(&bytes).to_vec())
    }

    /// Renders `view` into an offscreen RGBA8 texture and reads it back.
    pub fn render_rgba(
        &mut self,
        doc_id: u32,
        doc: &Document,
        view: &ViewState,
    ) -> GpuResult<(Vec<u8>, RenderStats)> {
        let t = self.frame_begin(doc_id, doc, view)?;
        let px = self.frame_wait(&t)?;
        Ok((px, t.stats.clone()))
    }

    /// Reads a cached composite tile (RGBA8 premultiplied).
    pub fn read_cache_tile(&self, doc_id: u32, level: usize, coord: TileCoord) -> Option<Vec<u8>> {
        let e = self.cache.map.get(&CacheKey {
            doc: doc_id,
            level: level as u8,
            coord,
        })?;
        self.read_buffer(&self.cache.buffer, e.slot as u64 * TILE_BYTES, TILE_BYTES)
            .ok()
    }
}
