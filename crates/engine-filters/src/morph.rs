//! Morphological operators on images and masks.

use engine_core::buffer::{ImageBuf, MaskBuf};
use engine_core::error::EngineResult;
use engine_core::geom::IRect;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum MorphOp {
    Erode,
    Dilate,
    Open,
    Close,
    Gradient,
}

/// Running min/max along one axis using the van Herk / Gil–Werman algorithm
/// (O(1) per sample independent of radius).
fn vhgw_1d(src: &[f32], dst: &mut [f32], r: usize, take_max: bool) {
    let n = src.len();
    if n == 0 {
        return;
    }
    let k = 2 * r + 1;
    let pick = |a: f32, b: f32| if take_max { a.max(b) } else { a.min(b) };
    let pad = if take_max {
        f32::NEG_INFINITY
    } else {
        f32::INFINITY
    };
    // Edge-clamped padded signal.
    let total = n + 2 * r;
    let padded: Vec<f32> = (0..total)
        .map(|i| src[(i as isize - r as isize).clamp(0, n as isize - 1) as usize])
        .collect();
    let mut g = vec![pad; total];
    let mut h = vec![pad; total];
    for i in 0..total {
        g[i] = if i % k == 0 {
            padded[i]
        } else {
            pick(g[i - 1], padded[i])
        };
    }
    for i in (0..total).rev() {
        h[i] = if i == total - 1 || (i + 1) % k == 0 {
            padded[i]
        } else {
            pick(h[i + 1], padded[i])
        };
    }
    for (x, d) in dst.iter_mut().enumerate() {
        // Window in padded coordinates: [x, x + 2r].
        *d = pick(h[x], g[x + 2 * r]);
    }
}

/// Square-window min/max filter on a single channel plane.
fn plane_minmax(plane: &[f32], w: usize, h: usize, r: usize, take_max: bool) -> Vec<f32> {
    let mut tmp = vec![0f32; w * h];
    for y in 0..h {
        vhgw_1d(
            &plane[y * w..(y + 1) * w],
            &mut tmp[y * w..(y + 1) * w],
            r,
            take_max,
        );
    }
    let mut out = vec![0f32; w * h];
    let mut col = vec![0f32; h];
    let mut res = vec![0f32; h];
    for x in 0..w {
        for y in 0..h {
            col[y] = tmp[y * w + x];
        }
        vhgw_1d(&col, &mut res, r, take_max);
        for y in 0..h {
            out[y * w + x] = res[y];
        }
    }
    out
}

/// Applies a morphological operator to a mask.
pub fn morph_mask(mask: &MaskBuf, op: MorphOp, r: usize) -> MaskBuf {
    let (w, h) = (mask.width(), mask.height());
    let run = |p: &[f32], m: bool| plane_minmax(p, w, h, r, m);
    let data = match op {
        MorphOp::Erode => run(&mask.data, false),
        MorphOp::Dilate => run(&mask.data, true),
        MorphOp::Open => {
            let e = run(&mask.data, false);
            plane_minmax(&e, w, h, r, true)
        }
        MorphOp::Close => {
            let d = run(&mask.data, true);
            plane_minmax(&d, w, h, r, false)
        }
        MorphOp::Gradient => {
            let d = run(&mask.data, true);
            let e = run(&mask.data, false);
            d.iter().zip(e.iter()).map(|(a, b)| a - b).collect()
        }
    };
    MaskBuf {
        rect: mask.rect,
        data,
    }
}

/// Applies a morphological operator per channel to a premultiplied image.
pub fn morph_image(input: &ImageBuf, op: MorphOp, r: usize, out: IRect) -> EngineResult<ImageBuf> {
    let (w, h) = (input.width(), input.height());
    let mut planes: Vec<Vec<f32>> = (0..4)
        .map(|k| input.data.iter().skip(k).step_by(4).copied().collect())
        .collect();
    for p in planes.iter_mut() {
        let m = MaskBuf {
            rect: input.rect,
            data: std::mem::take(p),
        };
        *p = morph_mask(&m, op, r).data;
    }
    let mut full = ImageBuf::new(input.rect)?;
    for i in 0..w * h {
        let a = planes[3][i].clamp(0.0, 1.0);
        for k in 0..3 {
            full.data[i * 4 + k] = planes[k][i].clamp(0.0, a);
        }
        full.data[i * 4 + 3] = a;
    }
    full.crop(out)
}

/// Exact Euclidean distance transform (Felzenszwalb–Huttenlocher) of a binary
/// mask: returns, for every pixel, the distance to the nearest pixel where
/// `inside(v)` is true (≈1e10 when no such pixel exists).
pub fn distance_transform(mask: &MaskBuf, inside: impl Fn(f32) -> bool) -> Vec<f32> {
    let (w, h) = (mask.width(), mask.height());
    const FAR: f64 = 1e20;
    let mut f: Vec<f64> = mask
        .data
        .iter()
        .map(|v| if inside(*v) { 0.0 } else { FAR })
        .collect();
    let n_max = w.max(h);
    let mut line = vec![0f64; n_max];
    let mut out = vec![0f64; n_max];
    let mut v = vec![0usize; n_max];
    let mut z = vec![0f64; n_max + 1];
    let mut dt1d = |f_in: &[f64], d_out: &mut [f64]| {
        let n = f_in.len();
        if n == 0 {
            return;
        }
        let mut k = 0usize;
        v[0] = 0;
        z[0] = f64::NEG_INFINITY;
        z[1] = f64::INFINITY;
        for q in 1..n {
            let qf = q as f64;
            let mut s;
            loop {
                let p = v[k] as f64;
                s = ((f_in[q] + qf * qf) - (f_in[v[k]] + p * p)) / (2.0 * qf - 2.0 * p);
                if s <= z[k] && k > 0 {
                    k -= 1;
                } else {
                    break;
                }
            }
            if s <= z[k] {
                // Only possible for k == 0 with z[0] == -inf when s is NaN; replace.
                v[0] = q;
                continue;
            }
            k += 1;
            v[k] = q;
            z[k] = s;
            z[k + 1] = f64::INFINITY;
        }
        k = 0;
        for (q, d) in d_out.iter_mut().enumerate().take(n) {
            while z[k + 1] < q as f64 {
                k += 1;
            }
            let p = v[k] as f64;
            *d = (q as f64 - p).powi(2) + f_in[v[k]];
        }
    };
    for x in 0..w {
        for y in 0..h {
            line[y] = f[y * w + x];
        }
        dt1d(&line[..h], &mut out[..h]);
        for y in 0..h {
            f[y * w + x] = out[y];
        }
    }
    for y in 0..h {
        line[..w].copy_from_slice(&f[y * w..(y + 1) * w]);
        dt1d(&line[..w], &mut out[..w]);
        f[y * w..(y + 1) * w].copy_from_slice(&out[..w]);
    }
    f.iter().map(|v| v.min(1e20).sqrt() as f32).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vhgw_matches_naive() {
        let src: Vec<f32> = (0..37).map(|i| ((i * 7919) % 31) as f32).collect();
        for r in 0..6 {
            let mut fast = vec![0f32; src.len()];
            vhgw_1d(&src, &mut fast, r, true);
            for i in 0..src.len() {
                let lo = i.saturating_sub(r);
                let hi = (i + r).min(src.len() - 1);
                let naive = src[lo..=hi]
                    .iter()
                    .cloned()
                    .fold(f32::NEG_INFINITY, f32::max);
                assert_eq!(fast[i], naive, "r={r} i={i}");
            }
        }
    }

    #[test]
    fn dilate_grows_square() {
        let r = IRect::new(0, 0, 11, 11);
        let mut m = MaskBuf::new(r, 0.0).expect("alloc");
        m.set(5, 5, 1.0);
        let d = morph_mask(&m, MorphOp::Dilate, 2);
        assert_eq!(d.get(3, 3), 1.0);
        assert_eq!(d.get(2, 5), 0.0);
        let e = morph_mask(&d, MorphOp::Erode, 2);
        assert_eq!(e.get(5, 5), 1.0);
        assert_eq!(e.get(4, 5), 0.0);
    }

    #[test]
    fn distance_transform_exact() {
        let r = IRect::new(0, 0, 9, 9);
        let mut m = MaskBuf::new(r, 0.0).expect("alloc");
        m.set(4, 4, 1.0);
        let d = distance_transform(&m, |v| v > 0.5);
        assert_eq!(d[4 * 9 + 4], 0.0);
        assert!((d[4 * 9 + 7] - 3.0).abs() < 1e-5);
        assert!((d[0] - (32f32).sqrt()).abs() < 1e-4);
    }
}
