//! Image resampling: nearest, bilinear, bicubic (Keys, a = −0.5) and Lanczos-3.
//!
//! Two entry points:
//! * [`resize`] – separable, scale-aware resampling for axis-aligned resizing
//!   (filter support widens when downscaling, so it does not alias).
//! * [`sample`] – point sampling for arbitrary (affine/projective) warps.

use engine_core::buffer::ImageBuf;
use engine_core::error::EngineResult;
use engine_core::geom::IRect;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum Filter {
    Nearest,
    Bilinear,
    #[default]
    Bicubic,
    Lanczos3,
}

impl Filter {
    fn support(self) -> f32 {
        match self {
            Filter::Nearest => 0.5,
            Filter::Bilinear => 1.0,
            Filter::Bicubic => 2.0,
            Filter::Lanczos3 => 3.0,
        }
    }

    fn weight(self, x: f32) -> f32 {
        let ax = x.abs();
        match self {
            Filter::Nearest => {
                if ax < 0.5 {
                    1.0
                } else {
                    0.0
                }
            }
            Filter::Bilinear => (1.0 - ax).max(0.0),
            Filter::Bicubic => {
                let a = -0.5;
                if ax <= 1.0 {
                    (a + 2.0) * ax * ax * ax - (a + 3.0) * ax * ax + 1.0
                } else if ax < 2.0 {
                    a * ax * ax * ax - 5.0 * a * ax * ax + 8.0 * a * ax - 4.0 * a
                } else {
                    0.0
                }
            }
            Filter::Lanczos3 => {
                if ax < 1e-6 {
                    1.0
                } else if ax < 3.0 {
                    let px = std::f32::consts::PI * ax;
                    3.0 * px.sin() * (px / 3.0).sin() / (px * px)
                } else {
                    0.0
                }
            }
        }
    }
}

/// Precomputed contributions for one output position along an axis.
struct Contrib {
    start: i32,
    weights: Vec<f32>,
}

fn contributions(src_len: i32, dst_len: i32, filter: Filter) -> Vec<Contrib> {
    let scale = dst_len as f32 / src_len as f32;
    let fscale = if scale < 1.0 { 1.0 / scale } else { 1.0 };
    let support = filter.support() * fscale;
    (0..dst_len)
        .map(|i| {
            let center = (i as f32 + 0.5) / scale;
            let start = (center - support).floor() as i32;
            let end = (center + support).ceil() as i32;
            let mut weights: Vec<f32> = (start..end)
                .map(|j| filter.weight((j as f32 + 0.5 - center) / fscale))
                .collect();
            let sum: f32 = weights.iter().sum();
            if sum.abs() > 1e-8 {
                for w in weights.iter_mut() {
                    *w /= sum;
                }
            }
            Contrib { start, weights }
        })
        .collect()
}

/// Resizes `src` (premultiplied) to `dst_w × dst_h`. Edges clamp. Output rect
/// origin is `(0, 0)`.
pub fn resize(src: &ImageBuf, dst_w: u32, dst_h: u32, filter: Filter) -> EngineResult<ImageBuf> {
    let (sw, sh) = (src.width() as i32, src.height() as i32);
    let (dw, dh) = (dst_w.max(1) as i32, dst_h.max(1) as i32);
    // Horizontal pass.
    let hc = contributions(sw, dw, filter);
    let mut mid = ImageBuf::new(IRect::new(0, 0, dw, sh))?;
    for y in 0..sh {
        let srow = &src.data[(y as usize * sw as usize) * 4..((y as usize + 1) * sw as usize) * 4];
        let mrow =
            &mut mid.data[(y as usize * dw as usize) * 4..((y as usize + 1) * dw as usize) * 4];
        for (x, c) in hc.iter().enumerate() {
            let mut acc = [0f32; 4];
            for (k, w) in c.weights.iter().enumerate() {
                let sx = (c.start + k as i32).clamp(0, sw - 1) as usize * 4;
                acc[0] += srow[sx] * w;
                acc[1] += srow[sx + 1] * w;
                acc[2] += srow[sx + 2] * w;
                acc[3] += srow[sx + 3] * w;
            }
            mrow[x * 4..x * 4 + 4].copy_from_slice(&acc);
        }
    }
    // Vertical pass.
    let vc = contributions(sh, dh, filter);
    let mut out = ImageBuf::new(IRect::new(0, 0, dw, dh))?;
    let row_len = dw as usize * 4;
    for (y, c) in vc.iter().enumerate() {
        let orow_off = y * row_len;
        for (k, w) in c.weights.iter().enumerate() {
            let sy = (c.start + k as i32).clamp(0, sh - 1) as usize;
            let mrow = &mid.data[sy * row_len..(sy + 1) * row_len];
            for (o, m) in out.data[orow_off..orow_off + row_len]
                .iter_mut()
                .zip(mrow.iter())
            {
                *o += m * w;
            }
        }
    }
    // Ringing filters can overshoot; restore the premultiplied invariant.
    for p in out.data.chunks_exact_mut(4) {
        p[3] = p[3].clamp(0.0, 1.0);
        for k in 0..3 {
            p[k] = p[k].clamp(0.0, p[3]);
        }
    }
    Ok(out)
}

/// Samples `src` at continuous position `(x, y)` (pixel centers at +0.5).
/// Positions outside the buffer return transparent.
#[inline]
pub fn sample(src: &ImageBuf, x: f32, y: f32, filter: Filter) -> [f32; 4] {
    let r = src.rect;
    if x < r.x as f32 - 0.5
        || y < r.y as f32 - 0.5
        || x > r.right() as f32 + 0.5
        || y > r.bottom() as f32 + 0.5
    {
        return [0.0; 4];
    }
    match filter {
        Filter::Nearest => src.get(x.floor() as i32, y.floor() as i32),
        Filter::Bilinear => sample_bilinear_transparent(src, x, y),
        Filter::Bicubic | Filter::Lanczos3 => {
            let support = filter.support() as i32;
            let fx = x - 0.5;
            let fy = y - 0.5;
            let ix = fx.floor() as i32;
            let iy = fy.floor() as i32;
            let mut acc = [0f32; 4];
            let mut wsum = 0f32;
            for j in iy - support + 1..=iy + support {
                let wy = filter.weight(fy - j as f32);
                if wy == 0.0 {
                    continue;
                }
                for i in ix - support + 1..=ix + support {
                    let w = wy * filter.weight(fx - i as f32);
                    if w == 0.0 {
                        continue;
                    }
                    let p = src.get(i, j);
                    for k in 0..4 {
                        acc[k] += p[k] * w;
                    }
                    wsum += w;
                }
            }
            if wsum.abs() > 1e-8 {
                for v in acc.iter_mut() {
                    *v /= wsum;
                }
            }
            acc[3] = acc[3].clamp(0.0, 1.0);
            for k in 0..3 {
                acc[k] = acc[k].clamp(0.0, acc[3]);
            }
            acc
        }
    }
}

/// Bilinear sampling where outside pixels are transparent (not clamped).
fn sample_bilinear_transparent(src: &ImageBuf, x: f32, y: f32) -> [f32; 4] {
    let fx = x - 0.5;
    let fy = y - 0.5;
    let x0 = fx.floor();
    let y0 = fy.floor();
    let tx = fx - x0;
    let ty = fy - y0;
    let (xi, yi) = (x0 as i32, y0 as i32);
    let p00 = src.get(xi, yi);
    let p10 = src.get(xi + 1, yi);
    let p01 = src.get(xi, yi + 1);
    let p11 = src.get(xi + 1, yi + 1);
    let mut o = [0f32; 4];
    for k in 0..4 {
        let a = p00[k] + (p10[k] - p00[k]) * tx;
        let b = p01[k] + (p11[k] - p01[k]) * tx;
        o[k] = a + (b - a) * ty;
    }
    o
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identity_resize_is_exact_for_all_filters() {
        let r = IRect::new(0, 0, 13, 7);
        let mut b = ImageBuf::new(r).expect("alloc");
        for y in 0..7 {
            for x in 0..13 {
                let v = ((x * 7 + y * 3) % 11) as f32 / 10.0;
                b.set(x, y, [v * 0.5, v * 0.25, 0.0, 0.5]);
            }
        }
        for f in [
            Filter::Nearest,
            Filter::Bilinear,
            Filter::Bicubic,
            Filter::Lanczos3,
        ] {
            let out = resize(&b, 13, 7, f).expect("resize");
            for (a, c) in out.data.iter().zip(b.data.iter()) {
                assert!((a - c).abs() < 1e-4, "{f:?}");
            }
        }
    }

    #[test]
    fn downscale_constant_preserved_and_averages_checker() {
        let r = IRect::new(0, 0, 64, 64);
        let mut b = ImageBuf::new(r).expect("alloc");
        for y in 0..64 {
            for x in 0..64 {
                let v = if (x + y) % 2 == 0 { 1.0 } else { 0.0 };
                b.set(x, y, [v, v, v, 1.0]);
            }
        }
        let out = resize(&b, 8, 8, Filter::Lanczos3).expect("resize");
        for p in out.data.chunks_exact(4) {
            assert!(
                (p[0] - 0.5).abs() < 0.03 && (p[3] - 1.0).abs() < 1e-4,
                "{p:?}"
            );
        }
    }

    #[test]
    fn upscale_nearest_duplicates() {
        let r = IRect::new(0, 0, 2, 1);
        let mut b = ImageBuf::new(r).expect("alloc");
        b.set(0, 0, [1.0, 0.0, 0.0, 1.0]);
        b.set(1, 0, [0.0, 0.0, 1.0, 1.0]);
        let out = resize(&b, 4, 1, Filter::Nearest).expect("resize");
        assert_eq!(out.get(1, 0), [1.0, 0.0, 0.0, 1.0]);
        assert_eq!(out.get(2, 0), [0.0, 0.0, 1.0, 1.0]);
    }
}
