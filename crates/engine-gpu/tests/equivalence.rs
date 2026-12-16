//! CPU/GPU equivalence: the GPU compositor against the CPU reference
//! (`engine_render::composite`), per tile, in premultiplied f32 before
//! quantization.
//!
//! Tolerance: 2e-4 absolute. The WGSL code performs the same operations in
//! the same order as the Rust reference; remaining differences come from
//! the accuracy WGSL allows for division (2.5 ULP), `sqrt`, `pow` and the
//! float remainder, and from fused multiply-add. On the reference software
//! rasterizer (Mesa lavapipe) most cases are bit-exact; measured maxima are
//! printed and recorded in docs/architecture/gpu-rendering.md.

mod common;

use common::*;
use engine_core::blend::BlendMode;
use engine_core::geom::{IRect, Point};
use engine_core::pixel::{BitDepth, Rgba};
use engine_document::layer::{FillContent, Layer, LayerKind};
use engine_filters::adjust::{Adjustment, BwWeights, LevelsChannel, ToneShift};
use engine_filters::curves::Curve;
use engine_filters::generate::{Gradient, GradientFill, GradientShape};

const TOL: f32 = 2e-4;

fn check(r: &mut engine_gpu::GpuRenderer, d: &engine_document::Document, what: &str) {
    let (max, over, n) = compare_tiles(r, d, TOL);
    eprintln!("{what}: max {max:e}, over {over}/{n}");
    assert_eq!(
        over, 0,
        "{what}: {over} values differ by more than {TOL} (max {max})"
    );
}

#[test]
fn single_normal_layer_is_exact() {
    let Some(mut r) = renderer() else { return };
    let mut d = document(BitDepth::U8);
    d.begin("t");
    raster(&mut d, "a", IRect::new(20, 30, 500, 400), (0, 0), 1);
    d.commit();
    let (max, over, _) = compare_tiles(&mut r, &d, 0.0);
    assert_eq!(over, 0, "max diff {max}");
}

#[test]
fn every_blend_mode_at_every_depth() {
    let Some(mut r) = renderer() else { return };
    for depth in [BitDepth::U8, BitDepth::U16, BitDepth::F32] {
        for &mode in all_modes() {
            let mut d = document(depth);
            d.begin("t");
            raster(&mut d, "bg", IRect::new(0, 0, 600, 520), (0, 0), 7);
            let top = raster(&mut d, "top", IRect::new(-40, 25, 610, 470), (37, -19), 11);
            set(&mut d, top, |l| {
                l.blend_mode = mode;
                l.opacity = 0.7;
                l.fill_opacity = 0.8;
            });
            d.commit();
            check(&mut r, &d, &format!("{depth:?} {mode:?}"));
        }
    }
}

#[test]
fn full_opacity_modes_and_masks() {
    let Some(mut r) = renderer() else { return };
    for &mode in all_modes() {
        let mut d = document(BitDepth::U8);
        d.begin("t");
        raster(&mut d, "bg", IRect::new(0, 0, 600, 520), (0, 0), 3);
        let top = raster(&mut d, "top", IRect::new(0, 0, 600, 520), (0, 0), 4);
        set(&mut d, top, |l| {
            l.blend_mode = mode;
            l.mask = Some(mask(
                IRect::new(-30, 10, 500, 400),
                200,
                (13, 41),
                0.85,
                0.0,
                5,
            ));
        });
        d.commit();
        check(&mut r, &d, &format!("masked {mode:?}"));
    }
}

#[test]
fn feathered_and_disabled_masks() {
    let Some(mut r) = renderer() else { return };
    let mut d = document(BitDepth::U16);
    d.begin("t");
    raster(&mut d, "bg", IRect::new(0, 0, 600, 520), (0, 0), 8);
    let a = raster(&mut d, "a", IRect::new(50, 40, 400, 400), (0, 0), 9);
    let b = raster(&mut d, "b", IRect::new(100, 0, 500, 300), (0, 0), 10);
    set(&mut d, a, |l| {
        l.mask = Some(mask(IRect::new(0, 0, 600, 520), 0, (0, 0), 1.0, 6.5, 12));
        l.blend_mode = BlendMode::Screen;
    });
    set(&mut d, b, |l| {
        let mut m = mask(IRect::new(0, 0, 600, 520), 255, (0, 0), 1.0, 0.0, 13);
        m.enabled = false;
        l.mask = Some(m);
    });
    d.commit();
    check(&mut r, &d, "feathered/disabled masks");
}

#[test]
fn artboards_clip_and_fill() {
    use engine_document::layer::Artboard;
    let Some(mut r) = renderer() else { return };
    let mut d = document(BitDepth::U8);
    d.begin("t");
    raster(&mut d, "bg", IRect::new(0, 0, 600, 520), (0, 0), 30);
    // A pass-through group made an artboard renders isolated, clipped to
    // a rectangle that cuts through tiles, over its background.
    let a = group(&mut d, true, None);
    let x = raster_in(&mut d, Some(a), IRect::new(0, 0, 600, 520), (0, 0), 31);
    set(&mut d, x, |l| {
        l.blend_mode = BlendMode::Multiply;
        l.opacity = 0.7;
    });
    set(&mut d, a, |l| {
        l.artboard = Some(Artboard {
            rect: IRect::new(37, 61, 301, 250),
            background: Some(Rgba::new(0.9, 0.8, 0.2, 1.0)),
        });
        l.blend_mode = BlendMode::Screen;
    });
    // A transparent artboard with a layer mask.
    let b = group(&mut d, false, None);
    raster_in(&mut d, Some(b), IRect::new(250, 200, 350, 320), (0, 0), 32);
    set(&mut d, b, |l| {
        l.artboard = Some(Artboard {
            rect: IRect::new(320, 290, 260, 200),
            background: None,
        });
        l.mask = Some(mask(IRect::new(0, 0, 600, 520), 200, (0, 0), 1.0, 0.0, 33));
    });
    d.commit();
    check(&mut r, &d, "artboards");
}

#[test]
fn groups_isolated_pass_through_and_nested() {
    let Some(mut r) = renderer() else { return };
    let mut d = document(BitDepth::U8);
    d.begin("t");
    raster(&mut d, "bg", IRect::new(0, 0, 600, 520), (0, 0), 20);
    let iso = group(&mut d, false, None);
    raster_in(&mut d, Some(iso), IRect::new(0, 0, 400, 520), (0, 0), 21);
    let c = raster_in(
        &mut d,
        Some(iso),
        IRect::new(100, 50, 500, 400),
        (-7, 3),
        22,
    );
    set(&mut d, c, |l| l.blend_mode = BlendMode::ColorDodge);
    set(&mut d, iso, |l| {
        l.blend_mode = BlendMode::Multiply;
        l.opacity = 0.8;
        l.fill_opacity = 0.9;
        l.mask = Some(mask(IRect::new(0, 0, 600, 520), 128, (0, 0), 1.0, 0.0, 23));
    });
    let pt = group(&mut d, true, None);
    let inner = group(&mut d, false, Some(pt));
    let x = raster_in(&mut d, Some(inner), IRect::new(0, 0, 600, 520), (0, 0), 24);
    set(&mut d, x, |l| l.blend_mode = BlendMode::Overlay);
    let y = raster_in(&mut d, Some(pt), IRect::new(200, 100, 300, 300), (0, 0), 25);
    set(&mut d, y, |l| l.blend_mode = BlendMode::Difference);
    set(&mut d, pt, |l| {
        l.opacity = 0.6;
        l.mask = Some(mask(IRect::new(0, 0, 600, 520), 255, (0, 0), 0.7, 0.0, 26));
    });
    // Pass-through group without opacity or mask (no backdrop copy).
    let pt2 = group(&mut d, true, None);
    let z = raster_in(&mut d, Some(pt2), IRect::new(0, 0, 600, 520), (0, 0), 27);
    set(&mut d, z, |l| {
        l.blend_mode = BlendMode::Hue;
        l.opacity = 0.5;
    });
    d.commit();
    check(&mut r, &d, "groups");
}

fn adjustment_layer(
    d: &mut engine_document::Document,
    adj: Adjustment,
    parent: Option<engine_core::ids::LayerId>,
) -> engine_core::ids::LayerId {
    let id = d.alloc_id();
    insert(d, Layer::new(id, "adj", LayerKind::Adjustment(adj)), parent)
}

#[test]
fn clipping_groups() {
    let Some(mut r) = renderer() else { return };
    let mut d = document(BitDepth::U8);
    d.begin("t");
    raster(&mut d, "bg", IRect::new(0, 0, 600, 520), (0, 0), 30);
    let base = raster(&mut d, "base", IRect::new(60, 40, 400, 380), (5, 9), 31);
    set(&mut d, base, |l| {
        l.blend_mode = BlendMode::SoftLight;
        l.opacity = 0.9;
        l.fill_opacity = 0.75;
        l.mask = Some(mask(IRect::new(0, 0, 600, 520), 255, (0, 0), 1.0, 0.0, 32));
    });
    for (i, mode) in [
        BlendMode::Normal,
        BlendMode::Multiply,
        BlendMode::Color,
        BlendMode::VividLight,
    ]
    .iter()
    .enumerate()
    {
        let c = raster(
            &mut d,
            "clip",
            IRect::new(0, 0, 600, 520),
            (0, 0),
            40 + i as u64,
        );
        set(&mut d, c, |l| {
            l.clipped = true;
            l.blend_mode = *mode;
            l.opacity = 0.8;
            l.fill_opacity = 0.7;
        });
    }
    let adj = adjustment_layer(&mut d, Adjustment::Invert, None);
    set(&mut d, adj, |l| {
        l.clipped = true;
        l.opacity = 0.5;
        l.blend_mode = BlendMode::Screen;
    });
    // A clipped group, and a group as clipping base.
    let cg = group(&mut d, false, None);
    raster_in(&mut d, Some(cg), IRect::new(0, 0, 600, 520), (0, 0), 50);
    set(&mut d, cg, |l| l.clipped = true);
    let gb = group(&mut d, true, None);
    raster_in(&mut d, Some(gb), IRect::new(300, 0, 300, 520), (0, 0), 51);
    let over = raster(&mut d, "over", IRect::new(0, 0, 600, 520), (0, 0), 52);
    set(&mut d, over, |l| {
        l.clipped = true;
        l.blend_mode = BlendMode::LinearBurn;
    });
    // Clipping onto an adjustment layer behaves as unclipped.
    adjustment_layer(&mut d, Adjustment::Threshold { level: 0.4 }, None);
    let un = raster(
        &mut d,
        "unclipped",
        IRect::new(0, 300, 600, 220),
        (0, 0),
        53,
    );
    set(&mut d, un, |l| {
        l.clipped = true;
        l.opacity = 0.4;
    });
    d.commit();
    check(&mut r, &d, "clipping");
}

fn adjustments() -> Vec<Adjustment> {
    let lv = |b: f32, w: f32, g: f32| LevelsChannel {
        in_black: b,
        in_white: w,
        gamma: g,
        out_black: 0.05,
        out_white: 0.95,
    };
    let curve = |pts: &[[f32; 2]]| Curve {
        points: pts.to_vec(),
    };
    let ts = |a: f32, b: f32, c: f32| ToneShift {
        cyan_red: a,
        magenta_green: b,
        yellow_blue: c,
    };
    let mut lut = Vec::new();
    let n = 17;
    for z in 0..n {
        for y in 0..n {
            for x in 0..n {
                let f = |v: usize| v as f32 / (n - 1) as f32;
                lut.extend_from_slice(&[f(x).powf(1.3), (f(y) * 0.9 + 0.05), 1.0 - f(z) * 0.8]);
            }
        }
    }
    vec![
        Adjustment::BrightnessContrast {
            brightness: 0.3,
            contrast: -0.4,
        },
        Adjustment::BrightnessContrast {
            brightness: -0.2,
            contrast: 0.6,
        },
        Adjustment::Exposure {
            exposure: 0.7,
            offset: -0.02,
            gamma: 1.2,
        },
        Adjustment::Gamma { gamma: 1.8 },
        Adjustment::Levels {
            master: lv(0.1, 0.9, 1.3),
            red: LevelsChannel::default(),
            green: lv(0.0, 0.8, 0.7),
            blue: LevelsChannel::default(),
        },
        Adjustment::Curves {
            master: curve(&[[0.0, 0.0], [0.3, 0.2], [0.7, 0.85], [1.0, 1.0]]),
            red: curve(&[[0.0, 0.1], [1.0, 0.9]]),
            green: Curve::default(),
            blue: curve(&[[0.0, 0.0], [0.5, 0.6], [1.0, 1.0]]),
        },
        Adjustment::HueSaturation {
            hue: 40.0,
            saturation: 0.4,
            lightness: -0.1,
            colorize: false,
        },
        Adjustment::HueSaturation {
            hue: -120.0,
            saturation: -0.5,
            lightness: 0.2,
            colorize: true,
        },
        Adjustment::Vibrance {
            vibrance: 0.6,
            saturation: -0.2,
        },
        Adjustment::ColorBalance {
            shadows: ts(0.2, -0.1, 0.0),
            midtones: ts(-0.3, 0.2, 0.1),
            highlights: ts(0.0, 0.0, -0.4),
            preserve_luminosity: true,
        },
        Adjustment::WhiteBalance {
            temperature: 0.4,
            tint: -0.3,
        },
        Adjustment::ChannelMixer {
            matrix: [
                [0.8, 0.2, 0.1, 0.0],
                [0.1, 0.9, -0.1, 0.02],
                [0.0, 0.3, 0.7, -0.05],
            ],
            monochrome: false,
        },
        Adjustment::ChannelMixer {
            matrix: [[0.4, 0.4, 0.2, 0.0], [0.0; 4], [0.0; 4]],
            monochrome: true,
        },
        Adjustment::BlackWhite {
            weights: BwWeights {
                reds: 0.4,
                yellows: 0.6,
                greens: 0.4,
                cyans: 0.6,
                blues: 0.2,
                magentas: 0.8,
            },
            tint: Some([0.9, 0.7, 0.5]),
        },
        Adjustment::Invert,
        Adjustment::Threshold { level: 0.55 },
        Adjustment::Posterize { levels: 5 },
        Adjustment::GradientMap {
            gradient: Gradient::two_color(
                Rgba::new(0.1, 0.0, 0.3, 1.0),
                Rgba::new(1.0, 0.9, 0.2, 0.8),
            ),
            reverse: true,
        },
        Adjustment::PhotoFilter {
            color: [1.0, 0.6, 0.2],
            density: 0.4,
            preserve_luminosity: true,
        },
        Adjustment::SelectiveColor {
            reds: [0.2, -0.1, 0.0, 0.1],
            yellows: [0.0, 0.3, -0.2, 0.0],
            greens: [-0.2, 0.0, 0.1, 0.0],
            cyans: [0.1, 0.1, 0.1, -0.1],
            blues: [0.0, -0.3, 0.2, 0.0],
            magentas: [0.3, 0.0, 0.0, 0.0],
            whites: [0.0, 0.0, -0.1, 0.0],
            neutrals: [0.05, 0.0, 0.0, 0.1],
            blacks: [0.0, 0.0, 0.0, 0.2],
            absolute: false,
        },
        Adjustment::Lut3d {
            size: n as u32,
            data: lut,
        },
    ]
}

#[test]
fn every_adjustment_layer() {
    let Some(mut r) = renderer() else { return };
    for (i, adj) in adjustments().into_iter().enumerate() {
        for mode in [BlendMode::Normal, BlendMode::Luminosity] {
            let mut d = document(BitDepth::U8);
            d.begin("t");
            raster(&mut d, "bg", IRect::new(0, 0, 600, 520), (0, 0), 60);
            raster(&mut d, "mid", IRect::new(30, 30, 500, 450), (0, 0), 61);
            let name = adj.kind_name();
            let a = adjustment_layer(&mut d, adj.clone(), None);
            set(&mut d, a, |l| {
                l.opacity = 0.85;
                l.blend_mode = mode;
                l.mask = Some(mask(
                    IRect::new(0, 0, 600, 520),
                    255,
                    (0, 0),
                    0.9,
                    0.0,
                    62 + i as u64,
                ));
            });
            d.commit();
            check(&mut r, &d, &format!("adjustment {i} {name} {mode:?}"));
        }
    }
}

#[test]
fn fill_layers() {
    let Some(mut r) = renderer() else { return };
    let mut d = document(BitDepth::U8);
    d.begin("t");
    raster(&mut d, "bg", IRect::new(0, 0, 600, 520), (0, 0), 70);
    let id = d.alloc_id();
    let solid = insert(
        &mut d,
        Layer::new(
            id,
            "solid",
            LayerKind::Fill(FillContent::Solid {
                color: Rgba::new(0.2, 0.5, 0.9, 0.7),
            }),
        ),
        None,
    );
    set(&mut d, solid, |l| {
        l.blend_mode = BlendMode::Overlay;
        l.mask = Some(mask(IRect::new(0, 0, 600, 520), 0, (0, 0), 1.0, 2.0, 71));
    });
    let id = d.alloc_id();
    let grad = insert(
        &mut d,
        Layer::new(
            id,
            "gradient",
            LayerKind::Fill(FillContent::Gradient(GradientFill {
                gradient: Gradient::two_color(
                    Rgba::new(1.0, 0.0, 0.0, 1.0),
                    Rgba::new(0.0, 0.0, 1.0, 0.3),
                ),
                shape: GradientShape::Radial,
                start: Point::new(300.0, 260.0),
                end: Point::new(520.0, 400.0),
                reverse: false,
                dither: true,
            })),
        ),
        None,
    );
    set(&mut d, grad, |l| {
        l.blend_mode = BlendMode::Multiply;
        l.opacity = 0.75;
    });
    d.commit();
    check(&mut r, &d, "fills");
}

#[test]
fn small_arena_evicts_and_stays_correct() {
    let Some(ctx) = pollster::block_on(engine_gpu::GpuContext::new(
        engine_gpu::GpuRequest::default(),
    ))
    .ok() else {
        return;
    };
    // An arena barely larger than one batch of tiles forces eviction.
    let budget = engine_gpu::GpuBudget {
        arena_bytes: 6 << 20,
        cache_bytes: 32 << 20,
        stack_bytes: 2 << 20,
    };
    let mut r = engine_gpu::GpuRenderer::new(ctx, budget).expect("renderer");
    let mut d = document(BitDepth::U8);
    d.begin("t");
    for i in 0..5 {
        let l = raster(
            &mut d,
            "l",
            IRect::new(i * 20, i * 15, 560, 480),
            (i * 3, -i),
            80 + i as u64,
        );
        set(&mut d, l, |l| {
            l.blend_mode = BlendMode::ALL[(i as usize * 5) % 27]
        });
    }
    d.commit();
    check(&mut r, &d, "eviction");
}
