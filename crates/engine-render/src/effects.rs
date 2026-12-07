//! Layer effects (layer styles), rendered non-destructively at composite time.
//!
//! Order: drop shadow and outer glow composite onto the backdrop first; then
//! the layer interior (content × fill opacity) receives inner shadow, inner
//! glow, satin, color/gradient overlays, bevel and stroke; the interior is
//! finally blended onto the backdrop with the layer's blend mode and opacity.
//! Effects scale with layer opacity but not with fill opacity.

use crate::composite::{CompositeOptions, layer_content};
use engine_core::blend::{BlendMode, composite_row};
use engine_core::buffer::{ImageBuf, MaskBuf};
use engine_core::error::EngineResult;
use engine_core::geom::IRect;
use engine_document::Document;
use engine_document::effects::{LayerEffect, StrokePosition};
use engine_document::layer::Layer;
use engine_filters::blur::gaussian_kernel;
use engine_filters::generate::GradientFill;
use engine_filters::morph::distance_transform;

/// Separable Gaussian blur of a single plane with zero padding.
pub fn blur_plane(plane: &[f32], w: usize, h: usize, sigma: f32) -> Vec<f32> {
    if sigma <= 0.05 || w == 0 || h == 0 {
        return plane.to_vec();
    }
    let k = gaussian_kernel(sigma);
    let r = (k.len() / 2) as isize;
    let mut tmp = vec![0f32; w * h];
    for y in 0..h {
        let row = &plane[y * w..(y + 1) * w];
        for x in 0..w {
            let mut acc = 0f32;
            for (i, kv) in k.iter().enumerate() {
                let sx = x as isize + i as isize - r;
                if sx >= 0 && (sx as usize) < w {
                    acc += row[sx as usize] * kv;
                }
            }
            tmp[y * w + x] = acc;
        }
    }
    let mut out = vec![0f32; w * h];
    for y in 0..h {
        for x in 0..w {
            let mut acc = 0f32;
            for (i, kv) in k.iter().enumerate() {
                let sy = y as isize + i as isize - r;
                if sy >= 0 && (sy as usize) < h {
                    acc += tmp[sy as usize * w + x] * kv;
                }
            }
            out[y * w + x] = acc;
        }
    }
    out
}

/// Shifts a plane by an integer offset with zero fill.
fn shift_plane(plane: &[f32], w: usize, h: usize, dx: i32, dy: i32) -> Vec<f32> {
    let mut out = vec![0f32; w * h];
    for y in 0..h as i32 {
        let sy = y - dy;
        if sy < 0 || sy >= h as i32 {
            continue;
        }
        for x in 0..w as i32 {
            let sx = x - dx;
            if sx >= 0 && sx < w as i32 {
                out[(y * w as i32 + x) as usize] = plane[(sy * w as i32 + sx) as usize];
            }
        }
    }
    out
}

/// Spread (0..1) hardens a blurred matte: `clamp(v / (1 − spread))`.
fn spread_plane(p: &mut [f32], spread: f32) {
    let s = spread.clamp(0.0, 0.99);
    if s <= 0.0 {
        return;
    }
    for v in p.iter_mut() {
        *v = (*v / (1.0 - s)).min(1.0);
    }
}

fn color_layer(
    rect: IRect,
    color: [f32; 3],
    alpha: &[f32],
    opacity: f32,
) -> EngineResult<ImageBuf> {
    let mut b = ImageBuf::new(rect)?;
    for (p, a) in b.data.chunks_exact_mut(4).zip(alpha.iter()) {
        let a = (a * opacity).clamp(0.0, 1.0);
        p.copy_from_slice(&[color[0] * a, color[1] * a, color[2] * a, a]);
    }
    Ok(b)
}

fn composite_buf(mode: BlendMode, dst: &mut ImageBuf, src: &ImageBuf, opacity: f32, seed: u64) {
    let w = dst.rect.w as usize * 4;
    for (row, y) in (dst.rect.y..dst.rect.bottom()).enumerate() {
        let o = row * w;
        composite_row(
            mode,
            &mut dst.data[o..o + w],
            &src.data[o..o + w],
            opacity,
            None,
            dst.rect.x,
            y,
            seed,
        );
    }
}

/// Extracts the sub-plane for `inner` from a plane covering `outer`.
fn crop_plane(plane: &[f32], outer: IRect, inner: IRect) -> Vec<f32> {
    let ow = outer.w as usize;
    let mut out = Vec::with_capacity(inner.area() as usize);
    for y in inner.y..inner.bottom() {
        let o = (y - outer.y) as usize * ow + (inner.x - outer.x) as usize;
        out.extend_from_slice(&plane[o..o + inner.w as usize]);
    }
    out
}

pub fn render_with_effects(
    doc: &Document,
    layer: &Layer,
    backdrop: &mut ImageBuf,
    _mask_rect: Option<&[f32]>,
    opts: &CompositeOptions,
) -> EngineResult<()> {
    let rect = backdrop.rect;
    let extent = layer.effects_extent();
    let big = rect.inflate(extent + 2);
    let Some(mut content) = layer_content(doc, layer, big, opts)? else {
        return Ok(());
    };
    // Apply the layer mask over the enlarged region.
    if let Some(m) = crate::composite::mask_values(layer, big)? {
        for (p, mv) in content.data.chunks_exact_mut(4).zip(m.iter()) {
            for v in p.iter_mut() {
                *v *= mv;
            }
        }
    }
    let (bw, bh) = (big.w as usize, big.h as usize);
    let alpha: Vec<f32> = content.data.chunks_exact(4).map(|p| p[3]).collect();
    let inside_rect = |p: &[f32]| crop_plane(p, big, rect);
    let active: Vec<&LayerEffect> = layer.effects.iter().filter(|e| e.enabled()).collect();

    // ---- effects beneath the content --------------------------------------
    for e in &active {
        match e {
            LayerEffect::DropShadow {
                color,
                opacity,
                blend_mode,
                angle,
                distance,
                spread,
                size,
                ..
            } => {
                let (s, c) = angle.to_radians().sin_cos();
                let dx = (-c * distance).round() as i32;
                let dy = (s * distance).round() as i32;
                let mut p = blur_plane(&shift_plane(&alpha, bw, bh, dx, dy), bw, bh, size * 0.5);
                spread_plane(&mut p, *spread);
                let src = color_layer(rect, *color, &inside_rect(&p), *opacity)?;
                composite_buf(*blend_mode, backdrop, &src, layer.opacity, layer.seed);
            }
            LayerEffect::OuterGlow {
                color,
                opacity,
                blend_mode,
                spread,
                size,
                ..
            } => {
                let mut p = blur_plane(&alpha, bw, bh, size * 0.5);
                spread_plane(&mut p, *spread);
                let src = color_layer(rect, *color, &inside_rect(&p), *opacity)?;
                composite_buf(*blend_mode, backdrop, &src, layer.opacity, layer.seed);
            }
            _ => {}
        }
    }

    // ---- interior ----------------------------------------------------------
    let mut interior = content.crop(rect)?;
    let fill = layer.fill_opacity.clamp(0.0, 1.0);
    if fill < 1.0 {
        for v in interior.data.iter_mut() {
            *v *= fill;
        }
    }
    let shape = inside_rect(&alpha);
    for e in &active {
        match e {
            LayerEffect::InnerShadow {
                color,
                opacity,
                blend_mode,
                angle,
                distance,
                choke,
                size,
                ..
            } => {
                let (s, c) = angle.to_radians().sin_cos();
                let dx = (-c * distance).round() as i32;
                let dy = (s * distance).round() as i32;
                let inv: Vec<f32> = alpha.iter().map(|a| 1.0 - a).collect();
                let mut p = blur_plane(&shift_plane(&inv, bw, bh, dx, dy), bw, bh, size * 0.5);
                spread_plane(&mut p, *choke);
                let p = inside_rect(&p);
                let cov: Vec<f32> = p.iter().zip(shape.iter()).map(|(v, a)| v * a).collect();
                let src = color_layer(rect, *color, &cov, *opacity)?;
                composite_buf(*blend_mode, &mut interior, &src, 1.0, layer.seed);
            }
            LayerEffect::InnerGlow {
                color,
                opacity,
                blend_mode,
                choke,
                size,
                ..
            } => {
                let inv: Vec<f32> = alpha.iter().map(|a| 1.0 - a).collect();
                let mut p = blur_plane(&inv, bw, bh, size * 0.5);
                spread_plane(&mut p, *choke);
                let p = inside_rect(&p);
                let cov: Vec<f32> = p.iter().zip(shape.iter()).map(|(v, a)| v * a).collect();
                let src = color_layer(rect, *color, &cov, *opacity)?;
                composite_buf(*blend_mode, &mut interior, &src, 1.0, layer.seed);
            }
            LayerEffect::Satin {
                color,
                opacity,
                blend_mode,
                angle,
                distance,
                size,
                invert,
                ..
            } => {
                let (s, c) = angle.to_radians().sin_cos();
                let dx = (c * distance).round() as i32;
                let dy = (s * distance).round() as i32;
                let a1 = blur_plane(&shift_plane(&alpha, bw, bh, dx, dy), bw, bh, size * 0.5);
                let a2 = blur_plane(&shift_plane(&alpha, bw, bh, -dx, -dy), bw, bh, size * 0.5);
                let p: Vec<f32> = a1
                    .iter()
                    .zip(a2.iter())
                    .map(|(x, y)| {
                        let v = (x - y).abs();
                        if *invert { 1.0 - v } else { v }
                    })
                    .collect();
                let p = inside_rect(&p);
                let cov: Vec<f32> = p.iter().zip(shape.iter()).map(|(v, a)| v * a).collect();
                let src = color_layer(rect, *color, &cov, *opacity)?;
                composite_buf(*blend_mode, &mut interior, &src, 1.0, layer.seed);
            }
            LayerEffect::ColorOverlay {
                color,
                opacity,
                blend_mode,
                ..
            } => {
                let src = color_layer(rect, *color, &shape, *opacity)?;
                composite_buf(*blend_mode, &mut interior, &src, 1.0, layer.seed);
            }
            LayerEffect::GradientOverlay {
                gradient,
                shape: gshape,
                angle,
                opacity,
                blend_mode,
                reverse,
                ..
            } => {
                // Gradient spans the layer content bounds along `angle`.
                let cb = layer
                    .pixel_content()
                    .map(|r| r.bounds())
                    .unwrap_or(doc.canvas_rect())
                    .intersect(&doc.canvas_rect());
                let (cx, cy) = (
                    cb.x as f64 + cb.w as f64 / 2.0,
                    cb.y as f64 + cb.h as f64 / 2.0,
                );
                let (s, c) = (*angle as f64).to_radians().sin_cos();
                let half = (cb.w.max(cb.h) as f64) / 2.0;
                let gf = GradientFill {
                    gradient: gradient.clone(),
                    shape: *gshape,
                    start: engine_core::geom::Point::new(cx - c * half, cy + s * half),
                    end: engine_core::geom::Point::new(cx + c * half, cy - s * half),
                    reverse: *reverse,
                    dither: true,
                };
                let mut g = ImageBuf::new(rect)?;
                gf.render(&mut g);
                for (p, a) in g.data.chunks_exact_mut(4).zip(shape.iter()) {
                    let f = a * opacity;
                    for v in p.iter_mut() {
                        *v *= f;
                    }
                }
                composite_buf(*blend_mode, &mut interior, &g, 1.0, layer.seed);
            }
            LayerEffect::BevelEmboss {
                depth,
                size,
                angle,
                altitude,
                highlight_color,
                highlight_opacity,
                shadow_color,
                shadow_opacity,
                ..
            } => {
                // Height map = blurred alpha; shade by the light direction.
                let hmap = blur_plane(&alpha, bw, bh, (size * 0.5).max(0.5));
                let (ls, lc) = angle.to_radians().sin_cos();
                let alt = altitude.to_radians();
                let (lx, ly, lz) = (lc * alt.cos(), -ls * alt.cos(), alt.sin());
                let mut hi = vec![0f32; rect.area() as usize];
                let mut sh = vec![0f32; rect.area() as usize];
                let at = |x: i32, y: i32| -> f32 {
                    let xx = (x - big.x).clamp(0, bw as i32 - 1) as usize;
                    let yy = (y - big.y).clamp(0, bh as i32 - 1) as usize;
                    hmap[yy * bw + xx]
                };
                let mut i = 0;
                for y in rect.y..rect.bottom() {
                    for x in rect.x..rect.right() {
                        let gx = (at(x + 1, y) - at(x - 1, y)) * depth * 4.0;
                        let gy = (at(x, y + 1) - at(x, y - 1)) * depth * 4.0;
                        let n = (gx * gx + gy * gy + 1.0).sqrt();
                        let d = (-gx * lx - gy * ly + lz) / n - lz;
                        if d > 0.0 {
                            hi[i] = d.min(1.0);
                        } else {
                            sh[i] = (-d).min(1.0);
                        }
                        i += 1;
                    }
                }
                let hi: Vec<f32> = hi.iter().zip(shape.iter()).map(|(v, a)| v * a).collect();
                let sh: Vec<f32> = sh.iter().zip(shape.iter()).map(|(v, a)| v * a).collect();
                let h = color_layer(rect, *highlight_color, &hi, *highlight_opacity)?;
                composite_buf(BlendMode::Screen, &mut interior, &h, 1.0, layer.seed);
                let s = color_layer(rect, *shadow_color, &sh, *shadow_opacity)?;
                composite_buf(BlendMode::Multiply, &mut interior, &s, 1.0, layer.seed);
            }
            LayerEffect::Stroke {
                color,
                opacity,
                blend_mode,
                size,
                position,
                ..
            } => {
                let mb = MaskBuf {
                    rect: big,
                    data: alpha.clone(),
                };
                let size = size.max(0.0);
                let cov: Vec<f32> = match position {
                    StrokePosition::Outside => {
                        let d = distance_transform(&mb, |v| v >= 0.5);
                        d.iter()
                            .zip(alpha.iter())
                            .map(|(dist, a)| (size - dist + 0.5).clamp(0.0, 1.0) * (1.0 - a))
                            .collect()
                    }
                    StrokePosition::Inside => {
                        let d = distance_transform(&mb, |v| v < 0.5);
                        d.iter()
                            .zip(alpha.iter())
                            .map(|(dist, a)| (size - dist + 0.5).clamp(0.0, 1.0) * a)
                            .collect()
                    }
                    StrokePosition::Center => {
                        let half = size / 2.0;
                        let dout = distance_transform(&mb, |v| v >= 0.5);
                        let din = distance_transform(&mb, |v| v < 0.5);
                        dout.iter()
                            .zip(din.iter())
                            .zip(alpha.iter())
                            .map(|((o, i), a)| {
                                let outer = (half - o + 0.5).clamp(0.0, 1.0) * (1.0 - a);
                                let inner = (half - i + 0.5).clamp(0.0, 1.0) * a;
                                outer + inner
                            })
                            .collect()
                    }
                };
                let src = color_layer(rect, *color, &inside_rect(&cov), *opacity)?;
                composite_buf(*blend_mode, &mut interior, &src, 1.0, layer.seed);
            }
            _ => {}
        }
    }
    composite_buf(
        layer.blend_mode,
        backdrop,
        &interior,
        layer.opacity,
        layer.seed,
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::composite::{CompositeOptions, composite_region};
    use engine_core::pixel::BitDepth;
    use engine_document::layer::{LayerKind, RasterContent};

    fn doc_with_square(effect: LayerEffect) -> Document {
        let mut doc = Document::new("t", 64, 64, BitDepth::U8).expect("doc");
        doc.begin("setup");
        let id = doc.alloc_id();
        let mut rc = RasterContent::new(BitDepth::U8);
        let r = IRect::new(20, 20, 20, 20);
        let mut b = ImageBuf::new(r).expect("alloc");
        b.fill([1.0, 1.0, 1.0, 1.0]);
        rc.pixels.write_from(&b, r, (0, 0));
        let mut l = Layer::new(id, "sq", LayerKind::Raster(rc));
        l.effects.push(effect);
        doc.insert_above(l, None).expect("insert");
        doc.commit();
        doc
    }

    #[test]
    fn drop_shadow_appears_offset() {
        let doc = doc_with_square(LayerEffect::DropShadow {
            enabled: true,
            color: [0.0, 0.0, 0.0],
            opacity: 1.0,
            blend_mode: BlendMode::Normal,
            angle: 90.0,
            distance: 5.0,
            spread: 0.0,
            size: 0.0,
        });
        let out =
            composite_region(&doc, doc.canvas_rect(), &CompositeOptions::default()).expect("ok");
        // Light from above (90°) → shadow below the square.
        assert!(out.get(30, 42)[3] > 0.9, "{:?}", out.get(30, 42));
        assert!(out.get(30, 17)[3] < 0.01);
        // Content still on top.
        assert_eq!(out.get(30, 30), [1.0, 1.0, 1.0, 1.0]);
    }

    #[test]
    fn outside_stroke_surrounds_content() {
        let doc = doc_with_square(LayerEffect::Stroke {
            enabled: true,
            color: [1.0, 0.0, 0.0],
            opacity: 1.0,
            blend_mode: BlendMode::Normal,
            size: 3.0,
            position: StrokePosition::Outside,
        });
        let out =
            composite_region(&doc, doc.canvas_rect(), &CompositeOptions::default()).expect("ok");
        let p = out.get(18, 30);
        assert!(p[0] > 0.9 && p[1] < 0.1 && p[3] > 0.9, "{p:?}");
        assert!(out.get(10, 30)[3] < 0.01);
        assert_eq!(out.get(30, 30), [1.0, 1.0, 1.0, 1.0]);
    }

    #[test]
    fn color_overlay_ignores_fill_opacity() {
        let mut doc = doc_with_square(LayerEffect::ColorOverlay {
            enabled: true,
            color: [0.0, 0.0, 1.0],
            opacity: 1.0,
            blend_mode: BlendMode::Normal,
        });
        doc.begin("fill");
        let id = doc.root()[0];
        doc.layer_mut(id).expect("l").fill_opacity = 0.0;
        doc.commit();
        let out =
            composite_region(&doc, doc.canvas_rect(), &CompositeOptions::default()).expect("ok");
        let p = out.get(30, 30);
        assert!(p[2] > 0.99 && p[0] < 0.01 && p[3] > 0.99, "{p:?}");
    }
}
