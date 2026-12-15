//! GPU presentation against the CPU viewport renderer (`render_view`), plus
//! cache invalidation, CPU-rendered tiles, budget fallback and device loss.

mod common;

use common::*;
use engine_core::blend::BlendMode;
use engine_core::buffer::ImageBuf;
use engine_core::geom::IRect;
use engine_core::pixel::BitDepth;
use engine_document::Document;
use engine_document::effects::LayerEffect;
use engine_gpu::{GpuBudget, GpuContext, GpuError, GpuRenderer, GpuRequest};
use engine_render::cache::CompositeCache;
use engine_render::viewport::{ViewState, render_view};

fn cpu_frame(doc: &Document, view: &ViewState) -> Vec<u8> {
    let mut cache = CompositeCache::default();
    let mut out = vec![0u8; (view.width * view.height * 4) as usize];
    render_view(doc, &mut cache, view, &mut out).expect("cpu render");
    out
}

/// Pixels that differ by more than 1 whose sample position is NOT within
/// `eps` texels of a texel edge (nearest sampling) — i.e. differences that
/// the f32 (GPU) versus f64 (CPU) sample coordinates cannot explain.
fn unexplained(a: &[u8], b: &[u8], v: &ViewState, eps: f64) -> usize {
    let inv = v.screen_to_doc();
    let mut n = 0;
    for (i, (p, q)) in a.chunks_exact(4).zip(b.chunks_exact(4)).enumerate() {
        let d = p
            .iter()
            .zip(q)
            .map(|(x, y)| x.abs_diff(*y))
            .max()
            .unwrap_or(0);
        if d <= 1 {
            continue;
        }
        let sx = (i as u32 % v.width) as f64 + 0.5;
        let sy = (i as u32 / v.width) as f64 + 0.5;
        let pt = inv.apply(engine_core::geom::Point::new(sx, sy));
        let edge = |c: f64| {
            let f = c - c.floor();
            f.min(1.0 - f) < eps
        };
        if !(edge(pt.x) || edge(pt.y)) {
            n += 1;
        }
    }
    n
}

/// Returns (pixels differing by more than 1 in any channel, max channel difference).
fn diff(a: &[u8], b: &[u8]) -> (usize, u8) {
    let mut n = 0;
    let mut max = 0u8;
    for (p, q) in a.chunks_exact(4).zip(b.chunks_exact(4)) {
        let d = p
            .iter()
            .zip(q)
            .map(|(x, y)| x.abs_diff(*y))
            .max()
            .unwrap_or(0);
        max = max.max(d);
        if d > 1 {
            n += 1;
        }
    }
    (n, max)
}

fn scene() -> Document {
    let mut d = Document::new("present", 1500, 1100, BitDepth::U8).expect("doc");
    d.begin("t");
    raster(&mut d, "bg", IRect::new(0, 0, 1500, 1100), (0, 0), 1);
    let a = raster(&mut d, "a", IRect::new(200, 150, 900, 800), (13, 7), 2);
    set(&mut d, a, |l| {
        l.blend_mode = BlendMode::Multiply;
        l.opacity = 0.8;
    });
    let b = raster(&mut d, "b", IRect::new(700, 0, 800, 600), (0, 0), 3);
    set(&mut d, b, |l| l.blend_mode = BlendMode::Screen);
    d.commit();
    d
}

fn views() -> Vec<(&'static str, ViewState)> {
    let base = ViewState::fit(1500, 1100, 640, 480);
    let mut v1 = base;
    v1.zoom = 1.0;
    v1.center_x = 431.0;
    v1.center_y = 377.0;
    let mut v2 = base;
    v2.zoom = 2.75;
    v2.rotation = 0.35;
    v2.center_x = 800.3;
    v2.center_y = 500.6;
    let mut v3 = base;
    v3.zoom = 0.61;
    let mut v4 = base;
    v4.zoom = 0.13;
    v4.rotation = -1.1;
    vec![
        ("fit", base),
        ("1:1", v1),
        ("rotated 2.75x", v2),
        ("0.61x mip", v3),
        ("0.13x rotated", v4),
    ]
}

#[test]
fn frames_match_the_cpu_viewport() {
    let Some(mut r) = renderer() else { return };
    let d = scene();
    for (name, v) in views() {
        let cpu = cpu_frame(&d, &v);
        let (gpu, stats) = r.render_rgba(1, &d, &v).expect("gpu render");
        let (n, max) = diff(&cpu, &gpu);
        let total = (v.width * v.height) as usize;
        eprintln!("{name}: {n}/{total} pixels differ by >1 (max {max}); stats {stats:?}");
        // Sample positions are computed in f32 on the GPU and in f64 on the
        // CPU. With nearest sampling, a pixel whose sample point lies within
        // ~1e-3 texel of a texel edge may pick the neighbouring texel; every
        // larger difference must be such a pixel. Bilinear views (zoom < 1)
        // may differ by one rounding step only.
        if v.zoom >= 1.0 {
            assert_eq!(unexplained(&cpu, &gpu, &v, 1e-3), 0, "{name}");
        } else {
            assert!(max <= 2, "{name}: max {max}");
        }
        assert!(n * 1000 <= total, "{name}: {n} pixels differ");
    }
}

#[test]
fn display_conversion_matches_the_cpu_viewport() {
    // Documents in other working spaces are converted to sRGB on their way
    // to the screen, with the same integer arithmetic on both renderers.
    // The composite cache is unaffected, so one renderer serves every
    // space, and the conversion tables follow the document's space.
    let Some(mut r) = renderer() else { return };
    let mut d = scene();
    for (name, v) in views() {
        d.color_space = engine_color::ColorSpace::Srgb;
        let cpu0 = cpu_frame(&d, &v);
        let (gpu0, _) = r.render_rgba(1, &d, &v).expect("gpu render");
        for space in [
            engine_color::ColorSpace::DisplayP3,
            engine_color::ColorSpace::Rec2020,
            engine_color::ColorSpace::AdobeRgb,
            engine_color::ColorSpace::LinearSrgb,
        ] {
            d.color_space = space;
            let cpu = cpu_frame(&d, &v);
            let (gpu, _) = r.render_rgba(1, &d, &v).expect("gpu render");
            assert_ne!(cpu, cpu0, "{space:?} {name}: the frame is converted");
            if name == "1:1" {
                // Every sample is a texel center: the frames agree before
                // conversion, so the conversion must agree exactly.
                assert_eq!(cpu0, gpu0, "{name}: unconverted");
                assert!(cpu == gpu, "{space:?} {name}: converted frames differ");
            } else if v.zoom >= 1.0 {
                assert_eq!(unexplained(&cpu, &gpu, &v, 1e-3), 0, "{space:?} {name}");
            } else {
                // Bilinear samples may differ by a rounding step (f32 vs f64
                // positions), which the conversion can amplify where it
                // darkens a channel. It is a per-pixel function, so it
                // creates no new disagreements beyond those.
                let count = |a: &[u8], b: &[u8]| {
                    a.chunks_exact(4)
                        .zip(b.chunks_exact(4))
                        .filter(|(p, q)| p != q)
                        .count()
                };
                let (after, before) = (count(&cpu, &gpu), count(&cpu0, &gpu0));
                assert!(after <= before, "{space:?} {name}: {after} > {before}");
            }
        }
    }
}

#[test]
fn view_transforms_match_the_cpu_viewport() {
    // Duotone inks and soft proofs are a 33³ grid with integer trilinear
    // interpolation and a gamut flag: both renderers apply it identically,
    // before the display conversion.
    use engine_render::display::ViewLut;
    let Some(mut r) = renderer() else { return };
    let mut d = scene();
    let lut = std::sync::Arc::new(ViewLut::build([200, 0, 200], |c| {
        ([c[2], c[0] * c[0], 1.0 - c[1]], c[0] > 0.7 && c[1] < 0.3)
    }));
    for (name, v) in views() {
        for space in [
            engine_color::ColorSpace::Srgb,
            engine_color::ColorSpace::DisplayP3,
        ] {
            d.color_space = space;
            r.set_view_lut(None);
            let cpu0 = cpu_frame(&d, &v);
            let (gpu0, _) = r.render_rgba(1, &d, &v).expect("gpu render");
            r.set_view_lut(Some(lut.clone()));
            let mut cache = CompositeCache::default();
            let mut cpu = vec![0u8; (v.width * v.height * 4) as usize];
            engine_render::render_view_with(&d, &mut cache, &v, Some(&lut), &mut cpu).expect("cpu");
            let (gpu, _) = r.render_rgba(1, &d, &v).expect("gpu render");
            assert_ne!(cpu, cpu0, "{space:?} {name}: the transform applies");
            if name == "1:1" {
                assert_eq!(cpu0, gpu0, "{name}: untransformed");
                assert!(cpu == gpu, "{space:?} {name}: transformed frames differ");
            } else {
                let count = |a: &[u8], b: &[u8]| {
                    a.chunks_exact(4)
                        .zip(b.chunks_exact(4))
                        .filter(|(p, q)| p != q)
                        .count()
                };
                // Bilinear samples may differ by a rounding step (f32 vs
                // f64 positions) that the checkerboard hides; a transform
                // with gain can show such a pixel. Allow 0.1 % more.
                let (after, before) = (count(&cpu, &gpu), count(&cpu0, &gpu0));
                let slack = cpu.len() / 4 / 1000;
                assert!(
                    after <= before + slack,
                    "{space:?} {name}: {after} > {before} + {slack}"
                );
            }
        }
    }
    r.set_view_lut(None);
}

#[test]
fn mips_match_the_cpu_cache() {
    let Some(mut r) = renderer() else { return };
    let d = scene();
    let mut v = ViewState::fit(1500, 1100, 300, 220);
    v.zoom = 0.2;
    r.render_rgba(7, &d, &v).expect("render");
    let mut cache = CompositeCache::default();
    let level = v.mip_level();
    assert!(level >= 2);
    for c in [
        engine_core::tile::TileCoord::new(0, 0),
        engine_core::tile::TileCoord::new(1, 0),
    ] {
        let cpu = cache.tile(&d, level, c).expect("cpu tile").data.to_vec();
        let gpu = r.read_cache_tile(7, level, c).expect("gpu tile");
        assert_eq!(cpu, gpu, "mip level {level} tile {c:?}");
    }
}

#[test]
fn invalidation_recomposites_changed_tiles() {
    let Some(mut r) = renderer() else { return };
    let mut d = scene();
    let mut v = ViewState::fit(1500, 1100, 640, 480);
    v.zoom = 1.0;
    v.center_x = 600.0;
    v.center_y = 400.0;
    r.render_rgba(2, &d, &v).expect("first");
    let _ = d.take_dirty();
    // Paint into the top layer.
    d.begin("paint");
    let top = *d.root().last().expect("top");
    let rect = IRect::new(500, 300, 120, 90);
    let mut b = ImageBuf::new(rect).expect("buf");
    b.fill([0.0, 0.8, 0.2, 1.0]);
    d.layer_mut(top)
        .expect("layer")
        .raster_mut()
        .expect("raster")
        .pixels
        .write_from(&b, rect, (0, 0));
    d.mark_dirty(rect);
    d.commit();
    let dirty = d.take_dirty();
    r.invalidate(2, &d, &dirty);
    let (gpu, stats) = r.render_rgba(2, &d, &v).expect("second");
    assert!(stats.gpu_tiles >= 1, "changed tiles are recomposited");
    let cpu = cpu_frame(&d, &v);
    let (n, _) = diff(&cpu, &gpu);
    assert_eq!(n, 0);
}

#[test]
fn layer_styles_are_composited_by_the_cpu_reference() {
    let Some(mut r) = renderer() else { return };
    let mut d = scene();
    d.begin("fx");
    let top = *d.root().last().expect("top");
    d.layer_mut(top)
        .expect("l")
        .effects
        .push(LayerEffect::DropShadow {
            enabled: true,
            color: [0.0, 0.0, 0.0],
            opacity: 0.6,
            blend_mode: BlendMode::Multiply,
            angle: 135.0,
            distance: 8.0,
            spread: 0.1,
            size: 6.0,
        });
    d.commit();
    let mut v = ViewState::fit(1500, 1100, 640, 480);
    v.zoom = 0.5;
    let (gpu, stats) = r.render_rgba(3, &d, &v).expect("render");
    assert!(stats.cpu_tiles > 0, "{stats:?}");
    let cpu = cpu_frame(&d, &v);
    let (n, _) = diff(&cpu, &gpu);
    assert!(n * 1000 <= (v.width * v.height) as usize);
}

#[test]
fn budget_exhaustion_falls_back_to_the_cpu() {
    let Some(ctx) = pollster::block_on(GpuContext::new(GpuRequest::default())).ok() else {
        return;
    };
    // Room for the constants and a few tiles only.
    let budget = GpuBudget {
        arena_bytes: 1 << 20,
        cache_bytes: 32 << 20,
        stack_bytes: 1 << 20,
    };
    let mut r = GpuRenderer::new(ctx, budget).expect("renderer");
    let d = scene();
    let mut v = ViewState::fit(1500, 1100, 640, 480);
    v.zoom = 1.0;
    let (gpu, stats) = r.render_rgba(4, &d, &v).expect("render");
    assert!(stats.cpu_tiles > 0, "{stats:?}");
    let cpu = cpu_frame(&d, &v);
    assert_eq!(diff(&cpu, &gpu).0, 0);
}

#[test]
fn device_loss_is_reported() {
    let Some(mut r) = renderer() else { return };
    let d = scene();
    let v = ViewState::fit(1500, 1100, 320, 240);
    r.render_rgba(5, &d, &v).expect("render");
    r.ctx.destroy();
    match r.render_rgba(5, &d, &v) {
        Err(GpuError::Lost(_)) | Err(GpuError::Failed(_)) => {}
        other => panic!("expected a device error, got {:?}", other.map(|(_, s)| s)),
    }
    assert!(r.ctx.check().is_err());
}
