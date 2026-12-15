//! Edge refinement for selections, on plain buffers:
//! * alpha estimation in an unknown band around the selection edge: each
//!   pixel's color is projected on the line between the mean colors of
//!   the nearby known foreground and background (color sampling), then
//!   regularized by
//! * the color guided filter (He, Sun and Tang, "Guided Image Filtering",
//!   PAMI 2013), so the matte follows the image's edges;
//! * foreground color estimation by blur fusion (Forte and Pitié,
//!   "Approximate Fast Foreground Colour Estimation", ICIP 2021), used to
//!   decontaminate the colors of semi-transparent edge pixels.
//!
//! Buffers are row-major `w × h`; colors are straight RGB in 0–1.

/// Box mean with radius `r` (window `2r + 1`, clipped at the borders), via
/// a summed-area table. `channels` interleaved values per pixel.
fn box_mean(src: &[f32], w: usize, h: usize, channels: usize, r: usize) -> Vec<f32> {
    let sw = w + 1;
    let mut sat = vec![0.0f64; sw * (h + 1) * channels];
    for y in 0..h {
        let mut row = vec![0.0f64; channels];
        for x in 0..w {
            for c in 0..channels {
                row[c] += src[(y * w + x) * channels + c] as f64;
                let above = sat[(y * sw + x + 1) * channels + c];
                sat[((y + 1) * sw + x + 1) * channels + c] = above + row[c];
            }
        }
    }
    let mut out = vec![0.0f32; w * h * channels];
    for y in 0..h {
        let (y0, y1) = (y.saturating_sub(r), (y + r + 1).min(h));
        for x in 0..w {
            let (x0, x1) = (x.saturating_sub(r), (x + r + 1).min(w));
            let n = ((y1 - y0) * (x1 - x0)) as f64;
            for c in 0..channels {
                let s = sat[(y1 * sw + x1) * channels + c]
                    - sat[(y0 * sw + x1) * channels + c]
                    - sat[(y1 * sw + x0) * channels + c]
                    + sat[(y0 * sw + x0) * channels + c];
                out[(y * w + x) * channels + c] = (s / n) as f32;
            }
        }
    }
    out
}

/// Inverse of a symmetric 3×3 matrix given as `[xx, xy, xz, yy, yz, zz]`.
fn inv3(m: [f32; 6]) -> [f32; 6] {
    let [a, b, c, d, e, f] = m.map(|v| v as f64);
    let (ia, ib, ic) = (d * f - e * e, c * e - b * f, b * e - c * d);
    let det = a * ia + b * ib + c * ic;
    let k = if det.abs() > 1e-30 { 1.0 / det } else { 0.0 };
    [
        ia * k,
        ib * k,
        ic * k,
        (a * f - c * c) * k,
        (b * c - a * e) * k,
        (a * d - b * b) * k,
    ]
    .map(|v| v as f32)
}

/// Color guided filter of `p` with guide `guide`, window radius `r` and
/// regularization `eps`. The output at a pixel depends on inputs up to
/// `2r` away.
pub fn guided_filter(
    guide: &[[f32; 3]],
    w: usize,
    h: usize,
    p: &[f32],
    r: usize,
    eps: f32,
) -> Vec<f32> {
    apply_coefficients(guide, &guided_coefficients(guide, w, h, p, r, eps))
}

/// `a·I + b` per pixel.
pub fn apply_coefficients(guide: &[[f32; 3]], coef: &[[f32; 4]]) -> Vec<f32> {
    guide
        .iter()
        .zip(coef)
        .map(|(c, m)| m[0] * c[0] + m[1] * c[1] + m[2] * c[2] + m[3])
        .collect()
}

/// The guided filter's averaged linear coefficients `[a_r, a_g, a_b, b]`
/// per pixel. They vary slowly, so a filter computed on a reduced image can
/// be applied to the full-resolution guide by interpolating them (He and
/// Sun, "Fast Guided Filter", 2015).
pub fn guided_coefficients(
    guide: &[[f32; 3]],
    w: usize,
    h: usize,
    p: &[f32],
    r: usize,
    eps: f32,
) -> Vec<[f32; 4]> {
    let n = w * h;
    // Per pixel: I (3), p, I·p (3), I·Iᵀ (6).
    let mut stats = Vec::with_capacity(n * 13);
    for (i, c) in guide.iter().enumerate() {
        let v = p[i];
        stats.extend_from_slice(&[
            c[0],
            c[1],
            c[2],
            v,
            c[0] * v,
            c[1] * v,
            c[2] * v,
            c[0] * c[0],
            c[0] * c[1],
            c[0] * c[2],
            c[1] * c[1],
            c[1] * c[2],
            c[2] * c[2],
        ]);
    }
    let mean = box_mean(&stats, w, h, 13, r);
    drop(stats);
    // Linear coefficients a (3) and b per window.
    let mut ab = Vec::with_capacity(n * 4);
    for s in mean.chunks_exact(13) {
        let (mi, mp) = ([s[0], s[1], s[2]], s[3]);
        let cov = [s[4] - mi[0] * mp, s[5] - mi[1] * mp, s[6] - mi[2] * mp];
        let sigma = [
            s[7] - mi[0] * mi[0] + eps,
            s[8] - mi[0] * mi[1],
            s[9] - mi[0] * mi[2],
            s[10] - mi[1] * mi[1] + eps,
            s[11] - mi[1] * mi[2],
            s[12] - mi[2] * mi[2] + eps,
        ];
        let v = inv3(sigma);
        let a = [
            cov[0] * v[0] + cov[1] * v[1] + cov[2] * v[2],
            cov[0] * v[1] + cov[1] * v[3] + cov[2] * v[4],
            cov[0] * v[2] + cov[1] * v[4] + cov[2] * v[5],
        ];
        let b = mp - a[0] * mi[0] - a[1] * mi[1] - a[2] * mi[2];
        ab.extend_from_slice(&[a[0], a[1], a[2], b]);
    }
    drop(mean);
    box_mean(&ab, w, h, 4, r)
        .chunks_exact(4)
        .map(|m| [m[0], m[1], m[2], m[3]])
        .collect()
}

/// Alpha matte for `mask` refined inside `band` (pixels whose alpha is
/// unknown); outside the band the mask is kept. `radius` is the band's
/// half-width: known pixels are searched up to `2·radius + 2` away.
pub fn refine_alpha(
    guide: &[[f32; 3]],
    w: usize,
    h: usize,
    mask: &[f32],
    band: &[bool],
    radius: usize,
) -> Vec<f32> {
    let q = apply_coefficients(guide, &matte_coefficients(guide, w, h, mask, band, radius));
    (0..w * h)
        .map(|i| {
            if band[i] {
                q[i].clamp(0.0, 1.0)
            } else {
                mask[i]
            }
        })
        .collect()
}

/// Window radius of the guided filter that regularizes a matte refined
/// with band half-width `radius`.
pub fn matte_filter_radius(radius: usize) -> usize {
    (radius / 4).clamp(1, 8)
}

/// How far (in pixels) the result of [`matte_coefficients`] depends on its
/// inputs, for band half-width `radius`.
pub fn matte_reach(radius: usize) -> usize {
    2 * radius + 2 + 2 * matte_filter_radius(radius)
}

/// Guided-filter coefficients of the matte of [`refine_alpha`]: applying
/// them to the guide gives the refined alpha inside the band.
pub fn matte_coefficients(
    guide: &[[f32; 3]],
    w: usize,
    h: usize,
    mask: &[f32],
    band: &[bool],
    radius: usize,
) -> Vec<[f32; 4]> {
    let fg_w: Vec<f32> = mask
        .iter()
        .zip(band)
        .map(|(&m, &b)| if !b && m >= 0.5 { 1.0 } else { 0.0 })
        .collect();
    let bg_w: Vec<f32> = mask
        .iter()
        .zip(band)
        .map(|(&m, &b)| if !b && m < 0.5 { 1.0 } else { 0.0 })
        .collect();
    let reach = 2 * radius + 2;
    let nan = vec![[f32::NAN; 3]; w * h];
    let f = weighted_blur(guide, &fg_w, w, h, reach, &nan);
    let b = weighted_blur(guide, &bg_w, w, h, reach, &nan);
    let p: Vec<f32> = (0..w * h)
        .map(|i| {
            if !band[i] {
                return mask[i];
            }
            let (fi, bi, c) = (f[i], b[i], guide[i]);
            if fi[0].is_nan() || bi[0].is_nan() {
                // Only one side is known nearby (the band is wider than
                // the object): keep the mask.
                return mask[i];
            }
            let d = [fi[0] - bi[0], fi[1] - bi[1], fi[2] - bi[2]];
            let dd = d[0] * d[0] + d[1] * d[1] + d[2] * d[2];
            if dd < 1e-4 {
                // Foreground and background look alike: keep the mask.
                return mask[i];
            }
            (((c[0] - bi[0]) * d[0] + (c[1] - bi[1]) * d[1] + (c[2] - bi[2]) * d[2]) / dd)
                .clamp(0.0, 1.0)
        })
        .collect();
    guided_coefficients(guide, w, h, &p, matte_filter_radius(radius), 1e-3)
}

/// Weighted box blur of colors: `Σ wᵢ·cᵢ / Σ wᵢ` per window (normalized
/// convolution), falling back to `fallback` where the weights vanish.
fn weighted_blur(
    rgb: &[[f32; 3]],
    weight: &[f32],
    w: usize,
    h: usize,
    r: usize,
    fallback: &[[f32; 3]],
) -> Vec<[f32; 3]> {
    let mut v = Vec::with_capacity(w * h * 4);
    for (c, &k) in rgb.iter().zip(weight) {
        v.extend_from_slice(&[c[0] * k, c[1] * k, c[2] * k, k]);
    }
    let m = box_mean(&v, w, h, 4, r);
    m.chunks_exact(4)
        .zip(fallback)
        .map(|(s, f)| {
            if s[3] > 1e-6 {
                [s[0] / s[3], s[1] / s[3], s[2] / s[3]]
            } else {
                *f
            }
        })
        .collect()
}

/// Foreground colors of an image given its alpha matte, by blur fusion:
/// a coarse pass with radius `r_large` then a fine pass with `r_small`.
/// Output colors are clamped to 0–1. The result at a pixel depends on
/// inputs up to `r_large + r_small` away.
pub fn estimate_foreground(
    rgb: &[[f32; 3]],
    alpha: &[f32],
    w: usize,
    h: usize,
    r_large: usize,
    r_small: usize,
) -> Vec<[f32; 3]> {
    let mut f = rgb.to_vec();
    let mut b = rgb.to_vec();
    let inv: Vec<f32> = alpha.iter().map(|a| 1.0 - a).collect();
    for r in [r_large, r_small] {
        let fb = weighted_blur(&f, alpha, w, h, r, &f);
        let bb = weighted_blur(&b, &inv, w, h, r, &b);
        for i in 0..w * h {
            let a = alpha[i];
            for c in 0..3 {
                let resid = rgb[i][c] - a * fb[i][c] - (1.0 - a) * bb[i][c];
                f[i][c] = (fb[i][c] + a * resid).clamp(0.0, 1.0);
                b[i][c] = (bb[i][c] + (1.0 - a) * resid).clamp(0.0, 1.0);
            }
        }
    }
    f
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn box_mean_matches_a_direct_sum() {
        let (w, h) = (7, 5);
        let src: Vec<f32> = (0..w * h).map(|i| ((i * 37) % 11) as f32).collect();
        let m = box_mean(&src, w, h, 1, 2);
        for y in 0..h {
            for x in 0..w {
                let mut s = 0.0;
                let mut n = 0.0;
                for yy in y.saturating_sub(2)..(y + 3).min(h) {
                    for xx in x.saturating_sub(2)..(x + 3).min(w) {
                        s += src[yy * w + xx];
                        n += 1.0;
                    }
                }
                assert!((m[y * w + x] - s / n).abs() < 1e-4);
            }
        }
    }

    #[test]
    fn guided_filter_keeps_flat_areas_and_follows_edges() {
        // A noisy mask over a two-tone image becomes flat within each tone.
        let (w, h) = (40, 10);
        let guide: Vec<[f32; 3]> = (0..w * h)
            .map(|i| {
                if i % w < 20 {
                    [0.1; 3]
                } else {
                    [0.9, 0.8, 0.7]
                }
            })
            .collect();
        let p: Vec<f32> = (0..w * h)
            .map(|i| {
                if i % w >= 20 {
                    0.8 + 0.2 * ((i * 7) % 3) as f32 / 2.0
                } else {
                    0.1 * (i % 2) as f32
                }
            })
            .collect();
        let q = guided_filter(&guide, w, h, &p, 4, 1e-4);
        let at = |x: usize| q[5 * w + x];
        assert!(at(5) < 0.1 && at(19) < 0.1, "{} {}", at(5), at(19));
        assert!(at(20) > 0.8 && at(35) > 0.8, "{} {}", at(20), at(35));
        assert!((at(25) - at(30)).abs() < 0.05);
    }

    #[test]
    fn refinement_moves_a_misplaced_edge_to_the_image_edge() {
        // Dark left (x < 20), bright right; the mask's edge is at x = 23.
        let (w, h) = (48, 10);
        let guide: Vec<[f32; 3]> = (0..w * h)
            .map(|i| {
                if i % w < 20 {
                    [0.1; 3]
                } else {
                    [0.9, 0.8, 0.7]
                }
            })
            .collect();
        let mask: Vec<f32> = (0..w * h)
            .map(|i| if i % w >= 23 { 1.0 } else { 0.0 })
            .collect();
        let band: Vec<bool> = (0..w * h)
            .map(|i| ((i % w) as i32 - 23).abs() <= 6)
            .collect();
        let a = refine_alpha(&guide, w, h, &mask, &band, 6);
        let at = |x: usize| a[5 * w + x];
        assert!(at(18) < 0.05 && at(19) < 0.1, "{} {}", at(18), at(19));
        assert!(at(20) > 0.9 && at(22) > 0.95, "{} {}", at(20), at(22));
        assert_eq!((at(5), at(40)), (0.0, 1.0));
    }

    #[test]
    fn refinement_recovers_fractional_alpha_of_mixed_pixels() {
        // A soft ramp between two colors: alpha follows the mix.
        let (w, h) = (48, 6);
        let mix = |x: usize| ((x as f32 - 20.0) / 8.0).clamp(0.0, 1.0);
        let guide: Vec<[f32; 3]> = (0..w * h)
            .map(|i| {
                let a = mix(i % w);
                [0.2 + 0.6 * a, 0.3 + 0.2 * a, 0.7 - 0.5 * a]
            })
            .collect();
        let mask: Vec<f32> = (0..w * h)
            .map(|i| if i % w >= 24 { 1.0 } else { 0.0 })
            .collect();
        let band: Vec<bool> = (0..w * h)
            .map(|i| ((i % w) as i32 - 24).abs() <= 8)
            .collect();
        let a = refine_alpha(&guide, w, h, &mask, &band, 8);
        for x in 21..28 {
            assert!(
                (a[3 * w + x] - mix(x)).abs() < 0.12,
                "x={x}: {} vs {}",
                a[3 * w + x],
                mix(x)
            );
        }
    }

    #[test]
    fn foreground_estimation_removes_a_background_fringe() {
        // Red foreground over a blue background; edge pixels mix both.
        let (w, h) = (30, 6);
        let alpha: Vec<f32> = (0..w * h)
            .map(|i| ((i % w) as f32 - 12.0).clamp(0.0, 4.0) / 4.0)
            .collect();
        let fg = [0.9, 0.1, 0.1];
        let bg = [0.1, 0.2, 0.9];
        let rgb: Vec<[f32; 3]> = alpha
            .iter()
            .map(|&a| [0, 1, 2].map(|c| a * fg[c] + (1.0 - a) * bg[c]))
            .collect();
        let f = estimate_foreground(&rgb, &alpha, w, h, 8, 2);
        for x in 13..16 {
            let (c, before) = (f[2 * w + x], rgb[2 * w + x]);
            // Much closer to the foreground color than the observed mix.
            assert!(
                (c[0] - fg[0]).abs() < 0.08 && (c[2] - fg[2]).abs() < 0.08,
                "x={x}: {c:?}"
            );
            assert!(
                (c[2] - fg[2]).abs() < (before[2] - fg[2]).abs() / 4.0,
                "x={x}: {c:?} vs {before:?}"
            );
        }
    }
}
