//! GPU filters, histogram and offscreen frames against the CPU reference.

mod common;

use common::*;
use engine_core::blend::BlendMode;
use engine_core::geom::IRect;
use engine_core::ids::LayerId;
use engine_core::mask::MaskGrid;
use engine_core::pixel::BitDepth;
use engine_document::Document;
use engine_document::layer::LayerKind;
use engine_document::selection::Selection;
use engine_filters::Filter;
use engine_filters::stylize::EdgeOperator;
use engine_gpu::{FilterJob, GpuBudget, GpuContext, GpuRenderer, GpuRequest};
use engine_render::analysis::composite_histogram;
use engine_render::cache::CompositeCache;
use engine_render::viewport::{ViewState, render_view};
use engine_tools::apply::{RegionJob, apply_filter, default_region};
use engine_tools::region::Target;

/// Absolute tolerance on premultiplied f32 filter outputs (see
/// docs/architecture/gpu-rendering.md for the measured maxima).
const TOL: f32 = 2e-4;

fn filters() -> Vec<Filter> {
    vec![
        Filter::GaussianBlur { radius: 0.02 },
        Filter::GaussianBlur { radius: 0.8 },
        Filter::GaussianBlur { radius: 3.5 },
        Filter::GaussianBlur { radius: 12.0 },
        Filter::GaussianBlur { radius: 26.0 },
        Filter::BoxBlur { radius: 0 },
        Filter::BoxBlur { radius: 1 },
        Filter::BoxBlur { radius: 9 },
        Filter::UnsharpMask {
            amount: 1.5,
            radius: 2.0,
            threshold: 0.0,
        },
        Filter::UnsharpMask {
            amount: 0.8,
            radius: 24.0,
            threshold: 0.05,
        },
        Filter::HighPass { radius: 4.0 },
        Filter::Sharpen { amount: 0.7 },
        Filter::Sharpen { amount: 7.0 },
        Filter::EdgeDetect {
            operator: EdgeOperator::Sobel,
        },
        Filter::EdgeDetect {
            operator: EdgeOperator::Prewitt,
        },
        Filter::EdgeDetect {
            operator: EdgeOperator::Laplacian,
        },
    ]
}

fn layer_doc(
    w: u32,
    h: u32,
    depth: BitDepth,
    offset: (i32, i32),
    seed: u64,
) -> (Document, LayerId) {
    let mut d = Document::new("filters", w, h, depth).expect("doc");
    d.begin("t");
    let id = raster(
        &mut d,
        "l",
        IRect::new(-20, 10, w as i32 + 10, h as i32 - 30),
        offset,
        seed,
    );
    d.commit();
    (d, id)
}

fn max_diff(a: &[f32], b: &[f32]) -> (f32, usize) {
    let mut max = 0f32;
    let mut over = 0;
    for (x, y) in a.iter().zip(b) {
        let d = (x - y).abs();
        if !d.is_finite() || d > TOL {
            over += 1;
        }
        if d.is_finite() {
            max = max.max(d);
        }
    }
    (max, over)
}

/// Every chunk of every filter, at every depth, before quantization.
#[test]
fn chunk_outputs_match_the_cpu_filters() {
    let Some(mut r) = renderer() else { return };
    for depth in [BitDepth::U8, BitDepth::U16, BitDepth::F32] {
        // 1300 × 700: two chunks wide (chunks are 1024 px).
        let (d, id) = layer_doc(1300, 700, depth, (37, -19), 5);
        for f in filters() {
            let region = default_region(&d, id, Target::Pixels).expect("region");
            let job = RegionJob::new(&d, id, Target::Pixels, region, f.halo(), true).expect("job");
            let engine_tools::apply::PlaneSnapshot::Pixels(plane) = job.snapshot() else {
                panic!("pixels");
            };
            let mut worst = (0f32, 0usize);
            for &chunk in &job.chunks {
                let input = job.read_input(chunk).expect("input");
                let cpu = f.apply(&input, chunk).expect("cpu");
                let t = r
                    .filter_begin(plane, job.input_rect(chunk), chunk, &f)
                    .expect("gpu begin");
                let gpu = r.filter_wait(&t).expect("gpu");
                let (m, o) = max_diff(&cpu.data, &gpu.data);
                worst = (worst.0.max(m), worst.1 + o);
            }
            eprintln!("{depth:?} {f:?}: max {:e}, over {}", worst.0, worst.1);
            assert_eq!(worst.1, 0, "{depth:?} {f:?}: max {}", worst.0);
        }
    }
}

fn layer_pixels(d: &Document, id: LayerId) -> Vec<f32> {
    let LayerKind::Raster(rc) = &d.layer(id).expect("layer").kind else {
        panic!("raster");
    };
    let mut b = engine_core::buffer::ImageBuf::new(d.canvas_rect().inflate(40)).expect("buf");
    rc.pixels.read_into(&mut b, rc.offset);
    b.data.clone()
}

type Make<'a> = &'a dyn Fn() -> (Document, LayerId);

/// Runs `f` through a GPU job and through `apply_filter` on two identical
/// documents; returns the stored layer pixels of both and the job's chunk
/// counts (GPU, CPU).
fn job_vs_cpu(
    r: Option<&mut GpuRenderer>,
    make: Make,
    f: &Filter,
) -> (Vec<f32>, Vec<f32>, (u32, u32)) {
    let (mut cpu, id) = make();
    apply_filter(&mut cpu, id, Target::Pixels, f).expect("cpu apply");
    let (mut gpu, _) = make();
    gpu.begin(f.name());
    let mut job = FilterJob::new(&gpu, id, Target::Pixels, f)
        .expect("job")
        .expect("gpu job");
    job.run(r, &mut gpu).expect("run");
    gpu.commit();
    (
        layer_pixels(&cpu, id),
        layer_pixels(&gpu, id),
        (job.gpu_chunks, job.cpu_chunks),
    )
}

/// A horizontal selection ramp over most of the canvas.
fn feathered_selection(d: &mut Document) {
    let rect = IRect::new(100, 50, 1100, 500);
    let data: Vec<u8> = (0..rect.w * rect.h)
        .map(|i| ((i % rect.w) * 255 / rect.w) as u8)
        .collect();
    d.transact("sel", |d| {
        let mut m = MaskGrid::new(0);
        m.write_u8(rect, &data, |_, s| s);
        d.set_selection(Selection { mask: Some(m) })
    })
    .expect("selection");
}

/// Whole applications with a feathered selection and a transparency lock:
/// the stored results differ at most by one quantization step, where the
/// float difference straddles a rounding boundary.
#[test]
fn filter_jobs_match_cpu_application() {
    let Some(mut r) = renderer() else { return };
    for depth in [BitDepth::U8, BitDepth::U16] {
        let make = || {
            let (mut d, id) = layer_doc(1300, 700, depth, (5, 3), 9);
            feathered_selection(&mut d);
            d.transact("lock", |d| {
                d.layer_mut(id)?.locks.transparency = true;
                Ok(())
            })
            .expect("lock");
            (d, id)
        };
        let step = if depth == BitDepth::U8 {
            1.0 / 255.0
        } else {
            1.0 / 65535.0
        };
        for f in [
            Filter::GaussianBlur { radius: 6.0 },
            Filter::UnsharpMask {
                amount: 1.0,
                radius: 3.0,
                threshold: 0.0,
            },
            Filter::EdgeDetect {
                operator: EdgeOperator::Sobel,
            },
        ] {
            let (cpu, gpu, (g, c)) = job_vs_cpu(Some(&mut r), &make, &f);
            assert_eq!((g, c), (2, 0), "both chunks on the GPU");
            let mut steps = 0usize;
            let mut max = 0f32;
            for (a, b) in cpu.iter().zip(&gpu) {
                let diff = (a - b).abs();
                max = max.max(diff);
                if diff > 1e-6 {
                    steps += 1;
                }
            }
            eprintln!(
                "{depth:?} {f:?}: {steps}/{} stored values differ (max {max:e})",
                cpu.len()
            );
            assert!(max <= step * 1.01, "{depth:?} {f:?}: max {max}");
            assert!(
                steps * 10_000 <= cpu.len(),
                "{depth:?} {f:?}: {steps} values differ"
            );
        }
    }
}

#[test]
fn chunks_beyond_the_budget_run_on_the_cpu() {
    let make = || layer_doc(700, 500, BitDepth::F32, (0, 0), 3);
    let f = Filter::GaussianBlur { radius: 2.0 };
    for budget in [
        // The arena holds the constants and little else: tiles do not fit.
        GpuBudget {
            arena_bytes: 1 << 20,
            cache_bytes: 96 << 20,
            stack_bytes: 32 << 20,
        },
        // The tiles fit, but the chunk's working buffers (~28 MiB) exceed
        // a third of the budget.
        GpuBudget {
            arena_bytes: 16 << 20,
            cache_bytes: 32 << 20,
            stack_bytes: 16 << 20,
        },
    ] {
        let Some(ctx) = pollster::block_on(GpuContext::new(GpuRequest::default())).ok() else {
            return;
        };
        let mut r = GpuRenderer::new(ctx, budget).expect("renderer");
        let (cpu, gpu, (g, c)) = job_vs_cpu(Some(&mut r), &make, &f);
        assert_eq!((g, c), (0, 1), "{budget:?}");
        assert_eq!(cpu, gpu);
    }
}

#[test]
fn a_lost_device_mid_job_finishes_on_the_cpu() {
    let Some(mut r) = renderer() else { return };
    let f = Filter::GaussianBlur { radius: 3.0 };
    let (mut cpu, id) = layer_doc(1300, 700, BitDepth::U8, (0, 0), 4);
    apply_filter(&mut cpu, id, Target::Pixels, &f).expect("cpu");
    let (mut gpu, _) = layer_doc(1300, 700, BitDepth::U8, (0, 0), 4);
    gpu.begin("blur");
    let mut job = FilterJob::new(&gpu, id, Target::Pixels, &f)
        .expect("job")
        .expect("gpu");
    // Submit the first chunk, then lose the device.
    assert!(!job.step(Some(&mut r), &mut gpu).expect("step"));
    r.ctx.destroy();
    job.run(Some(&mut r), &mut gpu).expect("finishes");
    gpu.commit();
    assert!(job.gpu_error().is_some());
    assert_eq!(job.cpu_chunks, 2);
    assert_eq!(layer_pixels(&cpu, id), layer_pixels(&gpu, id));
}

#[test]
fn histograms_match_the_cpu_exactly() {
    let Some(mut r) = renderer() else { return };
    let mut doc_id = 100;
    // 600×520 (level 0) and 2100×2000 (sampled from mip level 1).
    for (w, h) in [(600u32, 520u32), (2100, 2000)] {
        let mut d = Document::new("hist", w, h, BitDepth::U8).expect("doc");
        d.begin("t");
        raster(
            &mut d,
            "bg",
            IRect::new(0, 0, w as i32, h as i32),
            (0, 0),
            11,
        );
        let top = raster(
            &mut d,
            "top",
            IRect::new(30, 20, w as i32 - 60, h as i32 - 40),
            (3, 1),
            12,
        );
        set(&mut d, top, |l| {
            l.blend_mode = BlendMode::Overlay;
            l.opacity = 0.6;
        });
        d.commit();
        for selected in [false, true] {
            if selected {
                d.transact("sel", |d| {
                    let mut m = MaskGrid::new(0);
                    m.fill_rect(IRect::new(40, 60, w as i32 / 2, h as i32 / 3), 255);
                    m.fill_rect(IRect::new(40, 60, 1, 1), 0);
                    d.set_selection(Selection { mask: Some(m) })
                })
                .expect("selection");
            }
            doc_id += 1;
            let mut cache = CompositeCache::default();
            let cpu = composite_histogram(&d, &mut cache).expect("cpu");
            let t = r.histogram_begin(doc_id, &d).expect("gpu");
            let gpu = r.histogram_wait(&t).expect("gpu");
            eprintln!(
                "{w}x{h} selected={selected}: level {}, {} pixels",
                cpu.level, cpu.count
            );
            assert_eq!(gpu.level, cpu.level);
            assert_eq!(gpu.count, cpu.count);
            assert_eq!(gpu.red, cpu.red);
            assert_eq!(gpu.green, cpu.green);
            assert_eq!(gpu.blue, cpu.blue);
            assert_eq!(gpu.luminance, cpu.luminance);
            assert_eq!(gpu.alpha, cpu.alpha);
        }
    }
}

#[test]
fn offscreen_frames_match_render_view() {
    let Some(mut r) = renderer() else { return };
    let mut d = Document::new("thumb", 1500, 1100, BitDepth::U8).expect("doc");
    d.begin("t");
    raster(&mut d, "a", IRect::new(100, 50, 1200, 900), (0, 0), 21);
    d.commit();
    // A 256-pixel thumbnail (as `thumbnail_png` builds it).
    let view = ViewState::fit(1500, 1100, 256, 188);
    let mut cache = CompositeCache::default();
    let mut cpu = vec![0u8; (256 * 188 * 4) as usize];
    render_view(&d, &mut cache, &view, &mut cpu).expect("cpu");
    let t = r.frame_begin(9, &d, &view).expect("gpu");
    let gpu = r.frame_wait(&t).expect("gpu");
    let max = cpu
        .iter()
        .zip(&gpu)
        .map(|(a, b)| a.abs_diff(*b))
        .max()
        .unwrap_or(0);
    assert!(max <= 1, "max {max}");
}
