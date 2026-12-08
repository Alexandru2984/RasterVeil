//! GPU execution of local filters for one processing chunk.
//!
//! The input is gathered on the GPU from the layer tiles mirrored in the
//! arena (usually already resident from compositing), so only missing tiles
//! are uploaded. The result (premultiplied f32 over the chunk) is read back
//! and written into the layer by the CPU, which also applies the selection,
//! locks and depth conversion exactly as for CPU-computed chunks.

use crate::arena::NONE;
use crate::context::{GpuError, GpuResult};
use crate::readback::Readback;
use crate::renderer::{GpuRenderer, Scratch, storage};
use bytemuck::{Pod, Zeroable};
use engine_core::buffer::ImageBuf;
use engine_core::geom::IRect;
use engine_core::pixel::BitDepth;
use engine_core::tile::{TILE_SIZE, TileCoord};
use engine_document::layer::RasterContent;
use engine_filters::Filter;
use engine_filters::blur::{box_radii, gaussian_kernel};
use engine_filters::stylize::EdgeOperator;
use rustc_hash::FxHashMap;

pub const FILTER_WGSL: &str = include_str!("shaders/filter.wgsl");

const PARAM_STRIDE: u64 = 256;
const PX_BYTES: u64 = 16;

/// Whether `filter` has a GPU implementation (local filters on pixels).
pub fn supported(filter: &Filter) -> bool {
    matches!(
        filter,
        Filter::GaussianBlur { .. }
            | Filter::BoxBlur { .. }
            | Filter::UnsharpMask { .. }
            | Filter::HighPass { .. }
            | Filter::Sharpen { .. }
            | Filter::EdgeDetect { .. }
    )
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable, Default)]
struct ParamsGpu {
    in_rect: [i32; 4],
    out_rect: [i32; 4],
    mid_rect: [i32; 4],
    blur_rect: [i32; 4],
    layer_off: [i32; 2],
    t0: [i32; 2],
    nt: [u32; 2],
    depth: u32,
    consts: u32,
    tiles: u32,
    weights: u32,
    taps: u32,
    radius: i32,
    op: u32,
    blur_src: u32,
    amount: f32,
    threshold: f32,
    norm: f32,
    _pad: [u32; 3],
}

fn rect4(r: IRect) -> [i32; 4] {
    [r.x, r.y, r.w, r.h]
}

const ENTRIES: [&str; 11] = [
    "gather",
    "conv_h",
    "conv_v",
    "box_h_src",
    "box_h_b",
    "box_v",
    "out_blur",
    "out_unsharp",
    "out_high_pass",
    "out_sharpen",
    "out_edges",
];

pub(crate) struct FilterResources {
    layout: wgpu::BindGroupLayout,
    pipes: FxHashMap<&'static str, wgpu::ComputePipeline>,
    src: Scratch,
    a: Scratch,
    b: Scratch,
    res: Scratch,
    table: Scratch,
    params: Scratch,
}

impl FilterResources {
    fn new(device: &wgpu::Device) -> FilterResources {
        let cs = wgpu::ShaderStages::COMPUTE;
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("filter"),
            entries: &[
                storage(0, true, cs),
                storage(1, false, cs),
                storage(2, false, cs),
                storage(3, false, cs),
                storage(4, false, cs),
                storage(5, true, cs),
                wgpu::BindGroupLayoutEntry {
                    binding: 6,
                    visibility: cs,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: true,
                        min_binding_size: wgpu::BufferSize::new(
                            std::mem::size_of::<ParamsGpu>() as u64
                        ),
                    },
                    count: None,
                },
            ],
        });
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("filter.wgsl"),
            source: wgpu::ShaderSource::Wgsl(FILTER_WGSL.into()),
        });
        let pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("filter"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let pipes = ENTRIES
            .iter()
            .map(|&e| {
                (
                    e,
                    device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                        label: Some(e),
                        layout: Some(&pl),
                        module: &module,
                        entry_point: Some(e),
                        compilation_options: Default::default(),
                        cache: None,
                    }),
                )
            })
            .collect();
        let st = wgpu::BufferUsages::STORAGE;
        FilterResources {
            layout,
            pipes,
            src: Scratch::new(device, "filter src", 256, st),
            a: Scratch::new(device, "filter a", 256, st),
            b: Scratch::new(device, "filter b", 256, st),
            res: Scratch::new(device, "filter res", 256, st | wgpu::BufferUsages::COPY_SRC),
            table: Scratch::new(device, "filter table", 4096, st),
            params: Scratch::new(device, "filter params", 4096, wgpu::BufferUsages::UNIFORM),
        }
    }

    pub(crate) fn allocated_bytes(&self) -> u64 {
        [
            &self.src,
            &self.a,
            &self.b,
            &self.res,
            &self.table,
            &self.params,
        ]
        .iter()
        .map(|s| s.buffer.size())
        .sum()
    }
}

/// A filter chunk in flight on the GPU.
pub struct FilterTicket {
    readback: Readback,
    out: IRect,
}

impl FilterTicket {
    pub fn out_rect(&self) -> IRect {
        self.out
    }

    fn decode(&self, bytes: &[u8]) -> GpuResult<ImageBuf> {
        let mut buf = ImageBuf::new(self.out).map_err(|e| GpuError::Failed(e.to_string()))?;
        let n = buf.data.len() * 4;
        if bytes.len() < n {
            return Err(GpuError::Failed("short filter readback".into()));
        }
        buf.data
            .copy_from_slice(bytemuck::cast_slice::<u8, f32>(&bytes[..n]));
        Ok(buf)
    }
}

/// How the "blurred" image of a filter is produced.
enum Blur {
    /// No blur (sigma ≈ 0): the source itself.
    None,
    Kernel(Vec<f32>),
    /// Successive box passes over the whole input (large sigma, box blur).
    Boxes(Vec<i32>),
}

struct Steps {
    blur: Blur,
    finish: &'static str,
    amount: f32,
    threshold: f32,
    op: u32,
}

fn gaussian(sigma: f32) -> Blur {
    if sigma <= 0.05 {
        Blur::None
    } else if sigma > 20.0 {
        Blur::Boxes(box_radii(sigma).to_vec())
    } else {
        Blur::Kernel(gaussian_kernel(sigma))
    }
}

fn steps(filter: &Filter) -> Option<Steps> {
    let s = |blur, finish| Steps {
        blur,
        finish,
        amount: 0.0,
        threshold: 0.0,
        op: 0,
    };
    Some(match *filter {
        Filter::GaussianBlur { radius } => s(gaussian(radius), "out_blur"),
        Filter::BoxBlur { radius } => {
            let r = radius as i32;
            s(
                if r <= 0 {
                    Blur::None
                } else {
                    Blur::Boxes(vec![r])
                },
                "out_blur",
            )
        }
        Filter::UnsharpMask {
            amount,
            radius,
            threshold,
        } => Steps {
            amount,
            threshold,
            ..s(gaussian(radius), "out_unsharp")
        },
        Filter::HighPass { radius } => s(gaussian(radius), "out_high_pass"),
        Filter::Sharpen { amount } => Steps {
            amount: amount.clamp(0.0, 5.0),
            ..s(Blur::None, "out_sharpen")
        },
        Filter::EdgeDetect { operator } => Steps {
            op: match operator {
                EdgeOperator::Sobel => 0,
                EdgeOperator::Prewitt => 1,
                EdgeOperator::Laplacian => 2,
            },
            ..s(Blur::None, "out_edges")
        },
        _ => return None,
    })
}

fn groups(r: IRect) -> (u32, u32) {
    ((r.w as u32).div_ceil(16), (r.h as u32).div_ceil(16))
}

impl GpuRenderer {
    /// Starts computing `filter` for the output rectangle `out` from the
    /// layer `plane`, reading `input` (= `out` plus the filter's halo, as
    /// produced by `RegionJob::input_rect`). Poll the ticket with
    /// [`GpuRenderer::filter_poll`].
    ///
    /// Fails with [`GpuError::Budget`] when the chunk's buffers exceed the
    /// device's limits or the arena cannot hold its tiles; the caller then
    /// computes the chunk on the CPU.
    pub fn filter_begin(
        &mut self,
        plane: &RasterContent,
        input: IRect,
        out: IRect,
        filter: &Filter,
    ) -> GpuResult<FilterTicket> {
        self.ctx.check()?;
        let steps = steps(filter)
            .ok_or_else(|| GpuError::Failed(format!("{} has no GPU path", filter.name())))?;
        if out.is_empty() || !input.contains_rect(&out) {
            return Err(GpuError::Failed("invalid filter chunk".into()));
        }
        let max = self.ctx.max_binding();
        let area = |r: IRect| r.w as u64 * r.h as u64 * PX_BYTES;
        let (mid, blur_rect) = match &steps.blur {
            Blur::None => (out, out),
            Blur::Kernel(k) => {
                let rv = (k.len() / 2) as i32;
                (IRect::new(out.x, out.y - rv, out.w, out.h + 2 * rv), out)
            }
            Blur::Boxes(_) => (input, input),
        };
        let sizes = [area(input), area(mid), area(blur_rect), area(out)];
        if sizes.iter().any(|&s| s > max) {
            return Err(GpuError::Budget(
                "filter chunk exceeds GPU buffer limits".into(),
            ));
        }
        // Working buffers plus the read-back copy may use a third of the
        // renderer's budget (on top of it, like the per-frame transients).
        let working: u64 = sizes.iter().sum::<u64>() + sizes[3];
        if working > self.budget.total() / 3 {
            return Err(GpuError::Budget(
                "filter chunk exceeds the GPU working-memory budget".into(),
            ));
        }

        // Layer tiles covering the input, in layer coordinates.
        self.arena.next_epoch();
        let off = plane.offset;
        let lr = input.translate(-off.0, -off.1);
        let ts = TILE_SIZE;
        let t0 = TileCoord::new(lr.x.div_euclid(ts), lr.y.div_euclid(ts));
        let t1 = TileCoord::new(
            (lr.right() - 1).div_euclid(ts),
            (lr.bottom() - 1).div_euclid(ts),
        );
        let (ntx, nty) = ((t1.tx - t0.tx + 1) as u32, (t1.ty - t0.ty + 1) as u32);
        let mut table: Vec<u32> = Vec::with_capacity((ntx * nty) as usize + 256);
        for ty in t0.ty..=t1.ty {
            for tx in t0.tx..=t1.tx {
                let slot = match plane.pixels.tile(TileCoord::new(tx, ty)) {
                    Some(t) => self
                        .arena
                        .tile(&self.ctx.queue, t)
                        .ok_or_else(|| GpuError::Budget("arena full".into()))?,
                    None => NONE,
                };
                table.push(slot);
            }
        }
        let weights_at = table.len() as u32;
        if let Blur::Kernel(k) = &steps.blur {
            table.extend(k.iter().map(|w| w.to_bits()));
        }

        let base = ParamsGpu {
            in_rect: rect4(input),
            out_rect: rect4(out),
            mid_rect: rect4(mid),
            blur_rect: rect4(blur_rect),
            layer_off: [off.0, off.1],
            t0: [t0.tx, t0.ty],
            nt: [ntx, nty],
            depth: match plane.pixels.depth() {
                BitDepth::U8 => 0,
                BitDepth::U16 => 1,
                BitDepth::F32 => 2,
            },
            consts: self.consts,
            tiles: 0,
            weights: weights_at,
            blur_src: matches!(steps.blur, Blur::None) as u32,
            amount: steps.amount,
            threshold: steps.threshold,
            op: steps.op,
            ..Default::default()
        };
        // (entry, params, dispatch rectangle)
        let mut passes: Vec<(&'static str, ParamsGpu, IRect)> = vec![("gather", base, input)];
        match &steps.blur {
            Blur::None => {}
            Blur::Kernel(k) => {
                let p = ParamsGpu {
                    taps: k.len() as u32,
                    radius: (k.len() / 2) as i32,
                    ..base
                };
                passes.push(("conv_h", p, mid));
                passes.push(("conv_v", p, out));
            }
            Blur::Boxes(radii) => {
                for (i, &r) in radii.iter().enumerate() {
                    let p = ParamsGpu {
                        radius: r,
                        norm: 1.0 / (2 * r + 1) as f32,
                        ..base
                    };
                    passes.push((if i == 0 { "box_h_src" } else { "box_h_b" }, p, input));
                    passes.push(("box_v", p, input));
                }
            }
        }
        passes.push((steps.finish, base, out));

        let device = &self.ctx.device;
        let queue = &self.ctx.queue;
        let fr = self
            .filters
            .get_or_insert_with(|| FilterResources::new(device));
        fr.src.reserve(device, sizes[0], max);
        fr.a.reserve(device, sizes[1], max);
        fr.b.reserve(device, sizes[2], max);
        fr.res.reserve(device, sizes[3], max);
        fr.table.reserve(device, table.len() as u64 * 4, max);
        fr.params
            .reserve(device, passes.len() as u64 * PARAM_STRIDE, max);
        queue.write_buffer(&fr.table.buffer, 0, bytemuck::cast_slice(&table));
        let mut params = vec![0u8; passes.len() * PARAM_STRIDE as usize];
        for (i, (_, p, _)) in passes.iter().enumerate() {
            let o = i * PARAM_STRIDE as usize;
            params[o..o + std::mem::size_of::<ParamsGpu>()].copy_from_slice(bytemuck::bytes_of(p));
        }
        queue.write_buffer(&fr.params.buffer, 0, &params);

        fn entry(b: u32, buf: &wgpu::Buffer) -> wgpu::BindGroupEntry<'_> {
            wgpu::BindGroupEntry {
                binding: b,
                resource: buf.as_entire_binding(),
            }
        }
        let bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("filter"),
            layout: &fr.layout,
            entries: &[
                entry(0, &self.arena.buffer),
                entry(1, &fr.src.buffer),
                entry(2, &fr.a.buffer),
                entry(3, &fr.b.buffer),
                entry(4, &fr.res.buffer),
                entry(5, &fr.table.buffer),
                wgpu::BindGroupEntry {
                    binding: 6,
                    resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                        buffer: &fr.params.buffer,
                        offset: 0,
                        size: wgpu::BufferSize::new(std::mem::size_of::<ParamsGpu>() as u64),
                    }),
                },
            ],
        });
        let readback = Readback::new(device, sizes[3], "filter readback");
        let mut enc = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some(filter.name()),
        });
        {
            let mut pass = enc.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some(filter.name()),
                timestamp_writes: None,
            });
            for (i, (name, _, rect)) in passes.iter().enumerate() {
                pass.set_pipeline(&fr.pipes[name]);
                pass.set_bind_group(0, &bg, &[(i as u64 * PARAM_STRIDE) as u32]);
                // Box passes run one invocation per row (h) or column (v).
                let (gx, gy) = match *name {
                    "box_h_src" | "box_h_b" => ((rect.h as u32).div_ceil(64), 1),
                    "box_v" => ((rect.w as u32).div_ceil(64), 1),
                    _ => groups(*rect),
                };
                pass.dispatch_workgroups(gx, gy, 1);
            }
        }
        enc.copy_buffer_to_buffer(&fr.res.buffer, 0, readback.buffer(), 0, sizes[3]);
        queue.submit(Some(enc.finish()));
        readback.arm();
        self.work.filter_chunks += 1;
        Ok(FilterTicket { readback, out })
    }

    /// The chunk's result once the GPU has finished, `None` before.
    pub fn filter_poll(&self, t: &FilterTicket) -> GpuResult<Option<ImageBuf>> {
        match t.readback.poll(&self.ctx)? {
            Some(bytes) => t.decode(&bytes).map(Some),
            None => Ok(None),
        }
    }

    /// Blocks until the chunk is done (native only).
    #[cfg(not(target_arch = "wasm32"))]
    pub fn filter_wait(&self, t: &FilterTicket) -> GpuResult<ImageBuf> {
        let bytes = t.readback.wait(&self.ctx)?;
        t.decode(&bytes)
    }

    /// Frees the filter working buffers (after a filter job).
    pub fn release_filter_buffers(&mut self) {
        if let Some(fr) = &mut self.filters {
            let device = &self.ctx.device;
            let st = wgpu::BufferUsages::STORAGE;
            fr.src = Scratch::new(device, "filter src", 256, st);
            fr.a = Scratch::new(device, "filter a", 256, st);
            fr.b = Scratch::new(device, "filter b", 256, st);
            fr.res = Scratch::new(device, "filter res", 256, st | wgpu::BufferUsages::COPY_SRC);
        }
    }
}
