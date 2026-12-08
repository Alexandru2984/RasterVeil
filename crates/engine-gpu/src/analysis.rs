//! Read-backs of composite data: the composite histogram and offscreen
//! frames (thumbnails). Both read the GPU composite cache, so documents
//! whose viewport is presented by the GPU are never recomposited on the CPU
//! for them.

use crate::arena::{Key, NONE};
use crate::context::{GpuError, GpuResult};
use crate::plan::Plan;
use crate::readback::Readback;
use crate::renderer::{GpuRenderer, RenderStats, Scratch, storage};
use engine_core::geom::IRect;
use engine_core::tile::{TILE_SIZE, TileCoord};
use engine_document::Document;
use engine_render::ViewState;
use engine_render::analysis::Histogram;

pub const ANALYSIS_WGSL: &str = include_str!("shaders/analysis.wgsl");

const BINS: usize = 1281;
const TABLE_WORDS: usize = 4 * 65536;

pub(crate) struct AnalysisResources {
    layout: wgpu::BindGroupLayout,
    pipeline: wgpu::ComputePipeline,
    pages: Scratch,
    coverage: Scratch,
    bins: Scratch,
    params: wgpu::Buffer,
}

impl AnalysisResources {
    fn new(device: &wgpu::Device) -> AnalysisResources {
        let cs = wgpu::ShaderStages::COMPUTE;
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("histogram"),
            entries: &[
                storage(0, true, cs),
                storage(1, true, cs),
                storage(2, true, cs),
                storage(3, true, cs),
                storage(4, false, cs),
                wgpu::BindGroupLayoutEntry {
                    binding: 5,
                    visibility: cs,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
            ],
        });
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("analysis.wgsl"),
            source: wgpu::ShaderSource::Wgsl(ANALYSIS_WGSL.into()),
        });
        let pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("histogram"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("histogram"),
            layout: Some(&pl),
            module: &module,
            entry_point: Some("histogram"),
            compilation_options: Default::default(),
            cache: None,
        });
        let st = wgpu::BufferUsages::STORAGE;
        AnalysisResources {
            layout,
            pipeline,
            pages: Scratch::new(device, "histogram pages", 4096, st),
            coverage: Scratch::new(device, "histogram coverage", 256, st),
            bins: Scratch::new(
                device,
                "histogram bins",
                (BINS * 4) as u64,
                st | wgpu::BufferUsages::COPY_SRC,
            ),
            params: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("histogram params"),
                size: 16,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }),
        }
    }

    pub(crate) fn allocated_bytes(&self) -> u64 {
        self.pages.buffer.size() + self.coverage.buffer.size() + self.bins.buffer.size() + 16
    }
}

/// The lookup tables of `analysis.wgsl`, computed with the CPU's arithmetic.
fn histogram_tables() -> Vec<u8> {
    let mut t = vec![0u32; TABLE_WORDS];
    for a in 1..256usize {
        let af = a as f32;
        for v in 0..256usize {
            // Same expressions as Histogram::add_premul8.
            let s = (v as f32 * 255.0 / af).min(255.0);
            let i = a * 256 + v;
            t[i] = s as u32;
            t[65536 + i] = (0.2126f32 * s).to_bits();
            t[131072 + i] = (0.7152f32 * s).to_bits();
            t[196608 + i] = (0.0722f32 * s).to_bits();
        }
    }
    bytemuck::cast_slice(&t).to_vec()
}

/// The mip level `composite_histogram` samples (smallest with ≥ ~1 MP).
fn histogram_level(doc: &Document) -> usize {
    let total = doc.width() as u64 * doc.height() as u64;
    let mut level = 0usize;
    while level < 6 && (total >> (2 * (level + 1))) >= 1_000_000 {
        level += 1;
    }
    level
}

pub struct HistogramTicket {
    readback: Readback,
    level: u32,
}

impl HistogramTicket {
    fn decode(&self, bytes: &[u8]) -> GpuResult<Histogram> {
        if bytes.len() < BINS * 4 {
            return Err(GpuError::Failed("short histogram readback".into()));
        }
        let b: &[u32] = bytemuck::cast_slice(&bytes[..BINS * 4]);
        Ok(Histogram {
            red: b[0..256].to_vec(),
            green: b[256..512].to_vec(),
            blue: b[512..768].to_vec(),
            luminance: b[768..1024].to_vec(),
            alpha: b[1024..1280].to_vec(),
            count: b[1280] as u64,
            level: self.level,
        })
    }
}

/// An offscreen frame in flight (RGBA8, rows padded to 256 bytes).
pub struct FrameTicket {
    readback: Readback,
    /// Kept until the read-back completes (the copy reads from it).
    _texture: wgpu::Texture,
    width: u32,
    height: u32,
    pub stats: RenderStats,
}

impl FrameTicket {
    fn decode(&self, data: &[u8]) -> Vec<u8> {
        let row = self.width as usize * 4;
        let padded = row.div_ceil(256) * 256;
        let mut out = Vec::with_capacity(row * self.height as usize);
        for y in 0..self.height as usize {
            out.extend_from_slice(&data[y * padded..y * padded + row]);
        }
        out
    }
}

impl GpuRenderer {
    /// Starts the composite histogram of `doc` (same sampling level and
    /// selection handling as `engine_render::analysis::composite_histogram`).
    pub fn histogram_begin(&mut self, doc_id: u32, doc: &Document) -> GpuResult<HistogramTicket> {
        self.ctx.check()?;
        let level = histogram_level(doc);
        let s = TILE_SIZE << level;
        let canvas = doc.canvas_rect();
        let selection = doc.selection();
        let sel_bounds = selection.bounds(canvas);
        let lw = (doc.width() as i32 + (1 << level) - 1) >> level;
        let lh = (doc.height() as i32 + (1 << level) - 1) >> level;
        let mut coords = Vec::new();
        for ty in 0..(doc.height() as i32 + s - 1) / s {
            for tx in 0..(doc.width() as i32 + s - 1) / s {
                if IRect::new(tx * s, ty * s, s, s).intersects(&sel_bounds) {
                    coords.push(TileCoord::new(tx, ty));
                }
            }
        }
        let tables = self
            .arena
            .derived(
                &self.ctx.queue,
                Key::HistTables,
                || Some(histogram_tables()),
            )
            .ok_or_else(|| GpuError::Budget("arena too small for histogram tables".into()))?;

        self.pin_new_frame();
        let plan = Plan::build(doc);
        let frame_ops = self.frame_ops(&plan);
        let mut stats = RenderStats::default();
        let slots =
            self.ensure_tiles(doc_id, doc, &plan, &frame_ops, level, &coords, &mut stats)?;

        // Per tile: slot, valid size, coverage bits (selection only).
        let mut pages: Vec<[u32; 4]> = Vec::with_capacity(coords.len());
        let mut cover: Vec<u32> = Vec::new();
        for (c, slot) in coords.iter().zip(&slots) {
            let vw = (lw - c.tx * TILE_SIZE).clamp(0, TILE_SIZE) as u32;
            let vh = (lh - c.ty * TILE_SIZE).clamp(0, TILE_SIZE) as u32;
            let cov = if selection.is_active() {
                let o = cover.len() as u32;
                cover.resize(cover.len() + 2048, 0);
                for y in 0..vh {
                    for x in 0..vw {
                        let lx = c.tx * TILE_SIZE + x as i32;
                        let ly = c.ty * TILE_SIZE + y as i32;
                        if selection.coverage(lx << level, ly << level) > 0.0 {
                            let px = (y * 256 + x) as usize;
                            cover[o as usize + px / 32] |= 1 << (px % 32);
                        }
                    }
                }
                o
            } else {
                NONE
            };
            pages.push([*slot, vw, vh, cov]);
        }
        if cover.is_empty() {
            cover.push(0);
        }
        if pages.is_empty() {
            pages.push([0, 0, 0, NONE]);
        }

        let max = self.ctx.max_binding();
        let device = &self.ctx.device;
        let queue = &self.ctx.queue;
        let ar = self
            .analysis
            .get_or_insert_with(|| AnalysisResources::new(device));
        ar.pages.reserve(device, (pages.len() * 16) as u64, max);
        ar.coverage.reserve(device, (cover.len() * 4) as u64, max);
        queue.write_buffer(&ar.pages.buffer, 0, bytemuck::cast_slice(&pages));
        queue.write_buffer(&ar.coverage.buffer, 0, bytemuck::cast_slice(&cover));
        queue.write_buffer(&ar.params, 0, bytemuck::cast_slice(&[tables, 0u32, 0, 0]));
        fn entry(b: u32, buf: &wgpu::Buffer) -> wgpu::BindGroupEntry<'_> {
            wgpu::BindGroupEntry {
                binding: b,
                resource: buf.as_entire_binding(),
            }
        }
        let bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("histogram"),
            layout: &ar.layout,
            entries: &[
                entry(0, &self.arena.buffer),
                entry(1, &self.cache.buffer),
                entry(2, &ar.pages.buffer),
                entry(3, &ar.coverage.buffer),
                entry(4, &ar.bins.buffer),
                entry(5, &ar.params),
            ],
        });
        let readback = Readback::new(device, (BINS * 4) as u64, "histogram readback");
        let mut enc = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("histogram"),
        });
        enc.clear_buffer(&ar.bins.buffer, 0, Some((BINS * 4) as u64));
        if !coords.is_empty() {
            let mut pass = enc.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("histogram"),
                timestamp_writes: None,
            });
            pass.set_pipeline(&ar.pipeline);
            pass.set_bind_group(0, &bg, &[]);
            pass.dispatch_workgroups(coords.len() as u32, 1, 1);
        }
        enc.copy_buffer_to_buffer(&ar.bins.buffer, 0, readback.buffer(), 0, (BINS * 4) as u64);
        queue.submit(Some(enc.finish()));
        readback.arm();
        self.work.histograms += 1;
        Ok(HistogramTicket {
            readback,
            level: level as u32,
        })
    }

    pub fn histogram_poll(&self, t: &HistogramTicket) -> GpuResult<Option<Histogram>> {
        match t.readback.poll(&self.ctx)? {
            Some(b) => t.decode(&b).map(Some),
            None => Ok(None),
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub fn histogram_wait(&self, t: &HistogramTicket) -> GpuResult<Histogram> {
        let b = t.readback.wait(&self.ctx)?;
        t.decode(&b)
    }

    /// Starts rendering `view` into an offscreen RGBA8 image (thumbnails).
    pub fn frame_begin(
        &mut self,
        doc_id: u32,
        doc: &Document,
        view: &ViewState,
    ) -> GpuResult<FrameTicket> {
        let format = wgpu::TextureFormat::Rgba8Unorm;
        let texture = self.ctx.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("offscreen"),
            size: wgpu::Extent3d {
                width: view.width,
                height: view.height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let tv = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let stats = self.render(doc_id, doc, view, &tv, format)?;
        let padded = (view.width as u64 * 4).div_ceil(256) * 256;
        let device = &self.ctx.device;
        let readback = Readback::new(device, padded * view.height as u64, "frame readback");
        let mut enc = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("frame readback"),
        });
        enc.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture: &texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: readback.buffer(),
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(padded as u32),
                    rows_per_image: Some(view.height),
                },
            },
            wgpu::Extent3d {
                width: view.width,
                height: view.height,
                depth_or_array_layers: 1,
            },
        );
        self.ctx.queue.submit(Some(enc.finish()));
        readback.arm();
        self.work.offscreen_frames += 1;
        Ok(FrameTicket {
            readback,
            _texture: texture,
            width: view.width,
            height: view.height,
            stats,
        })
    }

    /// The frame's RGBA8 pixels once rendered, `None` before.
    pub fn frame_poll(&self, t: &FrameTicket) -> GpuResult<Option<Vec<u8>>> {
        Ok(t.readback.poll(&self.ctx)?.map(|d| t.decode(&d)))
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub fn frame_wait(&self, t: &FrameTicket) -> GpuResult<Vec<u8>> {
        let d = t.readback.wait(&self.ctx)?;
        Ok(t.decode(&d))
    }
}
