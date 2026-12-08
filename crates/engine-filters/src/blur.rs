//! Blur filters on premultiplied RGBA working buffers.
//!
//! All functions take an input buffer that already contains the halo needed
//! for the requested radius and return a buffer covering `out`. Sampling
//! beyond the input buffer clamps to its edge; callers build the input so its
//! edge coincides with the canvas edge (edge-extension policy) or with a halo
//! wide enough that clamping never affects `out`.

use engine_core::buffer::ImageBuf;
use engine_core::error::EngineResult;
use engine_core::geom::IRect;
use engine_core::par::*;

/// Normalized 1D Gaussian kernel for `sigma`, radius `ceil(3σ)`.
pub fn gaussian_kernel(sigma: f32) -> Vec<f32> {
    let sigma = sigma.max(0.01);
    let r = (sigma * 3.0).ceil() as i32;
    let mut k: Vec<f32> = (-r..=r)
        .map(|i| (-(i * i) as f32 / (2.0 * sigma * sigma)).exp())
        .collect();
    let s: f32 = k.iter().sum();
    for v in k.iter_mut() {
        *v /= s;
    }
    k
}

/// Halo (pixels) required by a Gaussian of `sigma`.
pub fn gaussian_halo(sigma: f32) -> i32 {
    if sigma > 20.0 {
        // Three box passes; each extends by its radius.
        let r = box_radii(sigma).iter().sum::<i32>();
        r + 1
    } else {
        (sigma.max(0.01) * 3.0).ceil() as i32
    }
}

/// Separable convolution of `input` with `kernel` horizontally then vertically.
pub fn convolve_separable(
    input: &ImageBuf,
    kh: &[f32],
    kv: &[f32],
    out: IRect,
) -> EngineResult<ImageBuf> {
    let src = input.rect;
    let rh = (kh.len() / 2) as i32;
    let rv = (kv.len() / 2) as i32;
    // Horizontal pass over rows needed by the vertical pass.
    let mid_rect = IRect::new(out.x, out.y - rv, out.w, out.h + 2 * rv);
    let mut mid = ImageBuf::new(mid_rect)?;
    let sw = input.width();
    for_each_row(&mut mid, |y, mrow| {
        let sy = y.clamp(src.y, src.bottom() - 1);
        let srow =
            &input.data[((sy - src.y) as usize * sw) * 4..((sy - src.y) as usize * sw + sw) * 4];
        for (i, o) in mrow.chunks_exact_mut(4).enumerate() {
            let x = out.x + i as i32;
            let mut acc = [0f32; 4];
            for (k, w) in kh.iter().enumerate() {
                let sx = (x + k as i32 - rh).clamp(src.x, src.right() - 1);
                let si = (sx - src.x) as usize * 4;
                acc[0] += srow[si] * w;
                acc[1] += srow[si + 1] * w;
                acc[2] += srow[si + 2] * w;
                acc[3] += srow[si + 3] * w;
            }
            o.copy_from_slice(&acc);
        }
    });
    // Vertical pass.
    let mut dst = ImageBuf::new(out)?;
    let mw = mid.width() * 4;
    for_each_row(&mut dst, |y, d| {
        for (k, w) in kv.iter().enumerate() {
            let my = y + k as i32 - rv;
            let moff = (my - mid_rect.y) as usize * mw;
            let m = &mid.data[moff..moff + mw];
            for (dv, mv) in d.iter_mut().zip(m.iter()) {
                *dv += mv * w;
            }
        }
    });
    Ok(dst)
}

/// Radii of three successive box blurs approximating a Gaussian (Kovesi).
pub fn box_radii(sigma: f32) -> [i32; 3] {
    let n = 3.0f32;
    let w_ideal = (12.0 * sigma * sigma / n + 1.0).sqrt();
    let mut wl = w_ideal.floor() as i32;
    if wl % 2 == 0 {
        wl -= 1;
    }
    let wu = wl + 2;
    let m_ideal = (12.0 * sigma * sigma - n * (wl * wl) as f32 - 4.0 * n * wl as f32 - 3.0 * n)
        / (-4.0 * wl as f32 - 4.0);
    let m = m_ideal.round() as i32;
    let mut r = [0; 3];
    for (i, v) in r.iter_mut().enumerate() {
        *v = (if (i as i32) < m { wl } else { wu } - 1) / 2;
    }
    r
}

/// Running-sum box blur of radius `r` along one axis, writing into `dst`
/// (same rect as `src`). Edges clamp.
fn box_pass(src: &ImageBuf, dst: &mut ImageBuf, r: i32, horizontal: bool) {
    let (w, h) = (src.width(), src.height());
    if w == 0 || h == 0 {
        return;
    }
    let norm = 1.0 / (2 * r + 1) as f32;
    if horizontal {
        // Rows are independent: one running sum per row.
        let len = w as i32;
        dst.data
            .par_chunks_mut(w * 4)
            .enumerate()
            .for_each(|(line, drow)| {
                let srow = &src.data[line * w * 4..(line + 1) * w * 4];
                let at = |pos: i32| pos.clamp(0, len - 1) as usize * 4;
                let mut acc = [0f32; 4];
                for p in -r..=r {
                    let i = at(p);
                    for k in 0..4 {
                        acc[k] += srow[i + k];
                    }
                }
                for pos in 0..len {
                    let o = pos as usize * 4;
                    for k in 0..4 {
                        drow[o + k] = acc[k] * norm;
                    }
                    let (add, sub) = (at(pos + r + 1), at(pos - r));
                    for k in 0..4 {
                        acc[k] += srow[add + k] - srow[sub + k];
                    }
                }
            });
        return;
    }
    // Columns: strips of adjacent columns advance row by row with one
    // running sum per column (each column sees the sequential arithmetic),
    // then the strips are copied into place.
    const STRIP: usize = 64;
    let len = h as i32;
    let row = |y: i32| y.clamp(0, len - 1) as usize * w * 4;
    let strips: Vec<(usize, Vec<f32>)> = (0..w.div_ceil(STRIP))
        .into_par_iter()
        .map(|s| {
            let x0 = s * STRIP;
            let sw = STRIP.min(w - x0) * 4;
            let mut out = vec![0f32; sw * h];
            let mut acc = vec![0f32; sw];
            for p in -r..=r {
                let o = row(p) + x0 * 4;
                for (a, v) in acc.iter_mut().zip(&src.data[o..o + sw]) {
                    *a += v;
                }
            }
            for pos in 0..len {
                let d = &mut out[pos as usize * sw..(pos as usize + 1) * sw];
                for (dv, a) in d.iter_mut().zip(&acc) {
                    *dv = a * norm;
                }
                let add = row(pos + r + 1) + x0 * 4;
                let sub = row(pos - r) + x0 * 4;
                for (i, a) in acc.iter_mut().enumerate() {
                    *a += src.data[add + i] - src.data[sub + i];
                }
            }
            (x0, out)
        })
        .collect();
    dst.data
        .par_chunks_mut(w * 4)
        .enumerate()
        .for_each(|(y, drow)| {
            for (x0, out) in &strips {
                let sw = out.len() / h;
                drow[x0 * 4..x0 * 4 + sw].copy_from_slice(&out[y * sw..(y + 1) * sw]);
            }
        });
}

/// Box blur with radius `r` (square kernel `2r+1`).
pub fn box_blur(input: &ImageBuf, r: i32, out: IRect) -> EngineResult<ImageBuf> {
    if r <= 0 {
        return input.crop(out);
    }
    let mut a = input.clone();
    let mut b = ImageBuf::new(input.rect)?;
    box_pass(&a, &mut b, r, true);
    box_pass(&b, &mut a, r, false);
    a.crop(out)
}

/// Gaussian blur with standard deviation `sigma` (Photoshop-style "radius").
pub fn gaussian_blur(input: &ImageBuf, sigma: f32, out: IRect) -> EngineResult<ImageBuf> {
    if sigma <= 0.05 {
        return input.crop(out);
    }
    if sigma > 20.0 {
        let radii = box_radii(sigma);
        let mut a = input.clone();
        let mut b = ImageBuf::new(input.rect)?;
        for r in radii {
            box_pass(&a, &mut b, r, true);
            box_pass(&b, &mut a, r, false);
        }
        return a.crop(out);
    }
    let k = gaussian_kernel(sigma);
    convolve_separable(input, &k, &k, out)
}

/// Bilinear sample with edge clamping (premultiplied).
#[inline]
pub fn sample_bilinear(buf: &ImageBuf, x: f32, y: f32) -> [f32; 4] {
    let x = x - 0.5;
    let y = y - 0.5;
    let x0 = x.floor();
    let y0 = y.floor();
    let tx = x - x0;
    let ty = y - y0;
    let (xi, yi) = (x0 as i32, y0 as i32);
    let p00 = buf.get_clamped(xi, yi);
    let p10 = buf.get_clamped(xi + 1, yi);
    let p01 = buf.get_clamped(xi, yi + 1);
    let p11 = buf.get_clamped(xi + 1, yi + 1);
    let mut o = [0f32; 4];
    for k in 0..4 {
        let a = p00[k] + (p10[k] - p00[k]) * tx;
        let b = p01[k] + (p11[k] - p01[k]) * tx;
        o[k] = a + (b - a) * ty;
    }
    o
}

/// Linear motion blur along `angle` (degrees) over `distance` pixels.
pub fn motion_blur(
    input: &ImageBuf,
    angle_deg: f32,
    distance: f32,
    out: IRect,
) -> EngineResult<ImageBuf> {
    let mut dst = ImageBuf::new(out)?;
    let (s, c) = angle_deg.to_radians().sin_cos();
    let samples = (distance.abs().ceil() as i32).clamp(1, 1000);
    let half = distance / 2.0;
    for y in out.y..out.bottom() {
        for x in out.x..out.right() {
            let mut acc = [0f32; 4];
            for i in 0..=samples {
                let t = -half + distance * i as f32 / samples as f32;
                let p = sample_bilinear(input, x as f32 + 0.5 + c * t, y as f32 + 0.5 - s * t);
                for k in 0..4 {
                    acc[k] += p[k];
                }
            }
            let n = 1.0 / (samples + 1) as f32;
            dst.set(x, y, [acc[0] * n, acc[1] * n, acc[2] * n, acc[3] * n]);
        }
    }
    Ok(dst)
}

/// Spin blur around `center` by `angle_deg` total arc.
pub fn spin_blur(
    input: &ImageBuf,
    center: [f32; 2],
    angle_deg: f32,
    out: IRect,
) -> EngineResult<ImageBuf> {
    let mut dst = ImageBuf::new(out)?;
    let total = angle_deg.to_radians();
    for y in out.y..out.bottom() {
        for x in out.x..out.right() {
            let dx = x as f32 + 0.5 - center[0];
            let dy = y as f32 + 0.5 - center[1];
            let r = (dx * dx + dy * dy).sqrt();
            let arc = (r * total.abs()).ceil() as i32;
            let n = arc.clamp(1, 256);
            let base = dy.atan2(dx);
            let mut acc = [0f32; 4];
            for i in 0..=n {
                let a = base + total * (i as f32 / n as f32 - 0.5);
                let p = sample_bilinear(input, center[0] + r * a.cos(), center[1] + r * a.sin());
                for k in 0..4 {
                    acc[k] += p[k];
                }
            }
            let inv = 1.0 / (n + 1) as f32;
            dst.set(
                x,
                y,
                [acc[0] * inv, acc[1] * inv, acc[2] * inv, acc[3] * inv],
            );
        }
    }
    Ok(dst)
}

/// Zoom blur toward `center`, `amount` in `[0,1]` (fraction of the radius).
pub fn zoom_blur(
    input: &ImageBuf,
    center: [f32; 2],
    amount: f32,
    out: IRect,
) -> EngineResult<ImageBuf> {
    let mut dst = ImageBuf::new(out)?;
    let amount = amount.clamp(0.0, 1.0);
    for y in out.y..out.bottom() {
        for x in out.x..out.right() {
            let dx = x as f32 + 0.5 - center[0];
            let dy = y as f32 + 0.5 - center[1];
            let len = (dx * dx + dy * dy).sqrt() * amount;
            let n = (len.ceil() as i32).clamp(1, 256);
            let mut acc = [0f32; 4];
            for i in 0..=n {
                let s = 1.0 - amount * i as f32 / n as f32;
                let p = sample_bilinear(input, center[0] + dx * s, center[1] + dy * s);
                for k in 0..4 {
                    acc[k] += p[k];
                }
            }
            let inv = 1.0 / (n + 1) as f32;
            dst.set(
                x,
                y,
                [acc[0] * inv, acc[1] * inv, acc[2] * inv, acc[3] * inv],
            );
        }
    }
    Ok(dst)
}

/// Per-channel median filter with a square window of radius `r`, using a
/// 256-bin sliding histogram per channel (Huang's algorithm): O(r) per pixel.
/// Output values are quantized to 256 levels per channel.
pub fn median(input: &ImageBuf, r: i32, out: IRect) -> EngineResult<ImageBuf> {
    let mut dst = ImageBuf::new(out)?;
    let r = r.clamp(1, 100);
    let win = ((2 * r + 1) * (2 * r + 1)) as u32;
    let half = win / 2;
    let q = |v: f32| (v.clamp(0.0, 1.0) * 255.0 + 0.5) as usize;
    for_each_row(&mut dst, |y, row| {
        let mut hist = [[0u32; 256]; 4];
        let x0 = out.x;
        for wy in -r..=r {
            for wx in -r..=r {
                let p = input.get_clamped(x0 + wx, y + wy);
                for k in 0..4 {
                    hist[k][q(p[k])] += 1;
                }
            }
        }
        for (i, o) in row.chunks_exact_mut(4).enumerate() {
            let x = out.x + i as i32;
            if x > x0 {
                for wy in -r..=r {
                    let old = input.get_clamped(x - r - 1, y + wy);
                    let new = input.get_clamped(x + r, y + wy);
                    for k in 0..4 {
                        hist[k][q(old[k])] -= 1;
                        hist[k][q(new[k])] += 1;
                    }
                }
            }
            let mut px = [0f32; 4];
            for k in 0..4 {
                let mut acc = 0u32;
                for (bin, cnt) in hist[k].iter().enumerate() {
                    acc += cnt;
                    if acc > half {
                        px[k] = bin as f32 / 255.0;
                        break;
                    }
                }
            }
            // Keep premultiplied invariant (color ≤ alpha).
            px[0] = px[0].min(px[3]);
            px[1] = px[1].min(px[3]);
            px[2] = px[2].min(px[3]);
            o.copy_from_slice(&px);
        }
    });
    Ok(dst)
}

/// Edge-preserving bilateral filter (Gaussian spatial and range weights on
/// straight color; alpha is blurred spatially only).
pub fn bilateral(
    input: &ImageBuf,
    r: i32,
    sigma_space: f32,
    sigma_range: f32,
    out: IRect,
) -> EngineResult<ImageBuf> {
    edge_preserving(input, r, out, |d2_space, d_range| {
        (-d2_space / (2.0 * sigma_space * sigma_space)
            - d_range * d_range / (2.0 * sigma_range * sigma_range))
            .exp()
    })
}

/// "Surface blur": linear range weights with a hard threshold.
pub fn surface_blur(
    input: &ImageBuf,
    r: i32,
    threshold: f32,
    out: IRect,
) -> EngineResult<ImageBuf> {
    let t = threshold.max(1e-3);
    edge_preserving(input, r, out, |_d2, d_range| {
        (1.0 - d_range / (2.5 * t)).max(0.0)
    })
}

fn edge_preserving(
    input: &ImageBuf,
    r: i32,
    out: IRect,
    weight: impl Fn(f32, f32) -> f32,
) -> EngineResult<ImageBuf> {
    let mut dst = ImageBuf::new(out)?;
    let r = r.clamp(1, 30);
    let straight = |p: [f32; 4]| -> [f32; 3] {
        if p[3] > 0.0 {
            [p[0] / p[3], p[1] / p[3], p[2] / p[3]]
        } else {
            [0.0; 3]
        }
    };
    for y in out.y..out.bottom() {
        for x in out.x..out.right() {
            let c = input.get_clamped(x, y);
            let cs = straight(c);
            let mut acc = [0f32; 4];
            let mut wsum = 0f32;
            for dy in -r..=r {
                for dx in -r..=r {
                    let d2 = (dx * dx + dy * dy) as f32;
                    if d2 > (r * r) as f32 {
                        continue;
                    }
                    let p = input.get_clamped(x + dx, y + dy);
                    let ps = straight(p);
                    let dr =
                        ((cs[0] - ps[0]).abs() + (cs[1] - ps[1]).abs() + (cs[2] - ps[2]).abs())
                            / 3.0;
                    let w = weight(d2, dr) * p[3].max(1e-4);
                    acc[0] += ps[0] * w;
                    acc[1] += ps[1] * w;
                    acc[2] += ps[2] * w;
                    acc[3] += p[3] * weight(d2, 0.0);
                    wsum += w;
                }
            }
            let mut wa = 0f32;
            for dy in -r..=r {
                for dx in -r..=r {
                    let d2 = (dx * dx + dy * dy) as f32;
                    if d2 <= (r * r) as f32 {
                        wa += weight(d2, 0.0);
                    }
                }
            }
            let a = if wa > 0.0 { acc[3] / wa } else { c[3] };
            if wsum > 0.0 {
                let inv = 1.0 / wsum;
                dst.set(
                    x,
                    y,
                    [acc[0] * inv * a, acc[1] * inv * a, acc[2] * inv * a, a],
                );
            } else {
                dst.set(x, y, c);
            }
        }
    }
    Ok(dst)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn noisy(rect: IRect) -> ImageBuf {
        let mut b = ImageBuf::new(rect).expect("alloc");
        for y in rect.y..rect.bottom() {
            for x in rect.x..rect.right() {
                let v = engine_core::rng::hash01(x, y, 3);
                b.set(x, y, [v, v * 0.5, 1.0 - v, 1.0]);
            }
        }
        b
    }

    #[test]
    fn kernel_normalized() {
        for s in [0.5f32, 1.0, 3.3, 10.0] {
            let k = gaussian_kernel(s);
            assert!((k.iter().sum::<f32>() - 1.0).abs() < 1e-5);
            assert_eq!(k.len() % 2, 1);
        }
    }

    #[test]
    fn blur_preserves_constant_image() {
        let r = IRect::new(0, 0, 40, 30);
        let mut b = ImageBuf::new(r).expect("alloc");
        b.fill([0.3, 0.2, 0.1, 0.6]);
        for out in [
            gaussian_blur(&b, 2.5, r),
            gaussian_blur(&b, 25.0, r),
            box_blur(&b, 3, r),
            median(&b, 2, r),
        ] {
            let out = out.expect("ok");
            // The median filter quantizes to 256 levels (documented limitation).
            for p in out.data.chunks_exact(4) {
                assert!(
                    (p[0] - 0.3).abs() < 2.0 / 255.0 && (p[3] - 0.6).abs() < 2.0 / 255.0,
                    "{p:?}"
                );
            }
        }
    }

    #[test]
    fn tiled_blur_matches_full_blur() {
        // Blurring a sub-rectangle with sufficient halo must equal the
        // corresponding region of a full-image blur (no tile seams).
        let full = IRect::new(0, 0, 120, 90);
        let img = noisy(full);
        let sigma = 4.0;
        let reference = gaussian_blur(&img, sigma, full).expect("ok");
        let halo = gaussian_halo(sigma);
        for part in [
            IRect::new(0, 0, 64, 64),
            IRect::new(64, 0, 56, 64),
            IRect::new(30, 40, 50, 50),
        ] {
            let input = img.crop(part.inflate(halo).intersect(&full)).expect("crop");
            let out = gaussian_blur(&input, sigma, part).expect("ok");
            for y in part.y..part.bottom() {
                for x in part.x..part.right() {
                    let a = out.get(x, y);
                    let b = reference.get(x, y);
                    for k in 0..4 {
                        assert!((a[k] - b[k]).abs() < 1e-5, "seam at {x},{y}");
                    }
                }
            }
        }
    }

    #[test]
    fn median_removes_impulse() {
        let r = IRect::new(0, 0, 9, 9);
        let mut b = ImageBuf::new(r).expect("alloc");
        b.fill([0.0, 0.0, 0.0, 1.0]);
        b.set(4, 4, [1.0, 1.0, 1.0, 1.0]);
        let out = median(&b, 1, r).expect("ok");
        assert_eq!(out.get(4, 4), [0.0, 0.0, 0.0, 1.0]);
    }

    #[test]
    fn box_radii_cover_sigma() {
        let r = box_radii(30.0);
        // Variance of three boxes ≈ σ².
        let var: f32 = r
            .iter()
            .map(|ri| ((2 * ri + 1) * (2 * ri + 1) - 1) as f32 / 12.0)
            .sum();
        assert!((var.sqrt() - 30.0).abs() < 1.5, "{r:?} {}", var.sqrt());
    }
}
