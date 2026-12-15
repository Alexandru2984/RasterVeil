//! Sharpening, noise, edge detection and stylization filters.

use crate::blur::{gaussian_blur, sample_bilinear};
use engine_core::buffer::ImageBuf;
use engine_core::error::EngineResult;
use engine_core::geom::IRect;
use engine_core::par::{for_each_row, rows_mut};
use engine_core::pixel::luminosity;
use engine_core::rng::hash01;
use serde::{Deserialize, Serialize};

#[inline]
fn straight(p: [f32; 4]) -> [f32; 3] {
    if p[3] > 0.0 {
        [p[0] / p[3], p[1] / p[3], p[2] / p[3]]
    } else {
        [0.0; 3]
    }
}

#[inline]
fn premul(c: [f32; 3], a: f32) -> [f32; 4] {
    [
        c[0].clamp(0.0, 1.0) * a,
        c[1].clamp(0.0, 1.0) * a,
        c[2].clamp(0.0, 1.0) * a,
        a,
    ]
}

/// Unsharp mask: `orig + amount·(orig − blur)` where the local difference
/// exceeds `threshold` (straight colors, alpha preserved).
pub fn unsharp_mask(
    input: &ImageBuf,
    amount: f32,
    sigma: f32,
    threshold: f32,
    out: IRect,
) -> EngineResult<ImageBuf> {
    let mut dst = ImageBuf::new(out)?;
    if input.rect.is_empty() {
        // Nothing to sample: transparent, as edge-clamped reads would give.
        return Ok(dst);
    }
    let blurred = gaussian_blur(input, sigma, out)?;
    for_each_row(&mut dst, |y, row| {
        unsharp_row(input, &blurred, amount, threshold, out.x, y, row)
    });
    Ok(dst)
}

fn unsharp_row(
    input: &ImageBuf,
    blurred: &ImageBuf,
    amount: f32,
    threshold: f32,
    x0: i32,
    y: i32,
    row: &mut [f32],
) {
    // `input` is sampled with edge clamping, `blurred` covers the output.
    let ir = input.rect;
    let irow = clamped_row(input, y);
    let brow = blurred.row(y);
    for ((i, px), b) in row
        .chunks_exact_mut(4)
        .enumerate()
        .zip(brow.chunks_exact(4))
    {
        let sx = (x0 + i as i32).clamp(ir.x, ir.right() - 1) - ir.x;
        let o = &irow[sx as usize * 4..sx as usize * 4 + 4];
        let (so, sb) = (
            straight([o[0], o[1], o[2], o[3]]),
            straight([b[0], b[1], b[2], b[3]]),
        );
        let mut c = so;
        for k in 0..3 {
            let d = so[k] - sb[k];
            if d.abs() >= threshold {
                c[k] = so[k] + amount * d;
            }
        }
        px.copy_from_slice(&premul(c, o[3]));
    }
}

/// High pass: `0.5 + (orig − blur)` per channel.
pub fn high_pass(input: &ImageBuf, sigma: f32, out: IRect) -> EngineResult<ImageBuf> {
    let mut dst = ImageBuf::new(out)?;
    if input.rect.is_empty() {
        // Nothing to sample: transparent, as edge-clamped reads would give.
        return Ok(dst);
    }
    let blurred = gaussian_blur(input, sigma, out)?;
    for_each_row(&mut dst, |y, row| {
        high_pass_row(input, &blurred, out.x, y, row)
    });
    Ok(dst)
}

fn high_pass_row(input: &ImageBuf, blurred: &ImageBuf, x0: i32, y: i32, row: &mut [f32]) {
    let irow = clamped_row(input, y);
    let ir = input.rect;
    for ((i, px), b) in row
        .chunks_exact_mut(4)
        .enumerate()
        .zip(blurred.row(y).chunks_exact(4))
    {
        let sx = ((x0 + i as i32).clamp(ir.x, ir.right() - 1) - ir.x) as usize * 4;
        let o = &irow[sx..sx + 4];
        let (so, sb) = (
            straight([o[0], o[1], o[2], o[3]]),
            straight([b[0], b[1], b[2], b[3]]),
        );
        px.copy_from_slice(&premul(
            [
                0.5 + so[0] - sb[0],
                0.5 + so[1] - sb[1],
                0.5 + so[2] - sb[2],
            ],
            o[3],
        ));
    }
}

/// Row `y` of `input`, clamped to its edge rows.
fn clamped_row(input: &ImageBuf, y: i32) -> &[f32] {
    let ir = input.rect;
    input.row(y.clamp(ir.y, ir.bottom() - 1))
}

/// 3×3 convolution on straight colors (alpha preserved).
pub fn convolve3(
    input: &ImageBuf,
    k: [[f32; 3]; 3],
    bias: f32,
    out: IRect,
) -> EngineResult<ImageBuf> {
    let mut dst = ImageBuf::new(out)?;
    if input.rect.is_empty() {
        // Nothing to sample: transparent, as edge-clamped reads would give.
        return Ok(dst);
    }
    for_each_row(&mut dst, |y, row| {
        convolve3_row(input, &k, bias, out.x, y, row)
    });
    Ok(dst)
}

fn convolve3_row(
    input: &ImageBuf,
    k: &[[f32; 3]; 3],
    bias: f32,
    x0: i32,
    y: i32,
    dst_row: &mut [f32],
) {
    let ir = input.rect;
    let rows = [
        clamped_row(input, y - 1),
        clamped_row(input, y),
        clamped_row(input, y + 1),
    ];
    let at = |r: &[f32], x: i32| {
        let sx = (x.clamp(ir.x, ir.right() - 1) - ir.x) as usize * 4;
        [r[sx], r[sx + 1], r[sx + 2], r[sx + 3]]
    };
    for (n, px) in dst_row.chunks_exact_mut(4).enumerate() {
        let x = x0 + n as i32;
        let mut acc = [bias; 3];
        for (j, row) in k.iter().enumerate() {
            for (i, w) in row.iter().enumerate() {
                let s = straight(at(rows[j], x + i as i32 - 1));
                for c in 0..3 {
                    acc[c] += s[c] * w;
                }
            }
        }
        px.copy_from_slice(&premul(acc, at(rows[1], x)[3]));
    }
}

pub fn sharpen(input: &ImageBuf, amount: f32, out: IRect) -> EngineResult<ImageBuf> {
    let a = amount.clamp(0.0, 5.0);
    convolve3(
        input,
        [[0.0, -a, 0.0], [-a, 1.0 + 4.0 * a, -a], [0.0, -a, 0.0]],
        0.0,
        out,
    )
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum EdgeOperator {
    Sobel,
    Prewitt,
    Laplacian,
}

/// Gradient magnitude of luminance, written as grayscale.
pub fn edge_detect(input: &ImageBuf, op: EdgeOperator, out: IRect) -> EngineResult<ImageBuf> {
    let mut dst = ImageBuf::new(out)?;
    // Luminance of every input pixel, computed once (each is read by up to
    // nine output pixels). Sampling clamps to the input, as `get_clamped`.
    let (iw, ih) = (input.width(), input.height());
    if iw == 0 || ih == 0 {
        return Ok(dst);
    }
    let mut lum = vec![0f32; iw * ih];
    rows_mut(&mut lum, iw, iw * ih, |y, row| {
        luminance_row(&input.data[y * iw * 4..(y + 1) * iw * 4], row)
    });
    for_each_row(&mut dst, |y, row| edge_row(input, &lum, op, out.x, y, row));
    Ok(dst)
}

fn luminance_row(src: &[f32], row: &mut [f32]) {
    for (v, p) in row.iter_mut().zip(src.chunks_exact(4)) {
        let s = straight([p[0], p[1], p[2], p[3]]);
        *v = luminosity(s[0], s[1], s[2]);
    }
}

fn edge_row(input: &ImageBuf, lum: &[f32], op: EdgeOperator, x0: i32, y: i32, row: &mut [f32]) {
    let src = input.rect;
    let iw = input.width();
    let lum_row = |y: i32| {
        let ly = (y.clamp(src.y, src.bottom() - 1) - src.y) as usize;
        &lum[ly * iw..(ly + 1) * iw]
    };
    let (up, mid, down) = (lum_row(y - 1), lum_row(y), lum_row(y + 1));
    let irow = clamped_row(input, y);
    let col = |x: i32| (x.clamp(src.x, src.right() - 1) - src.x) as usize;
    let w = if op == EdgeOperator::Sobel { 2.0 } else { 1.0 };
    let norm = if op == EdgeOperator::Sobel { 4.0 } else { 3.0 };
    for (i, px) in row.chunks_exact_mut(4).enumerate() {
        let x = x0 + i as i32;
        let (l, c, r) = (col(x - 1), col(x), col(x + 1));
        let v = match op {
            EdgeOperator::Sobel | EdgeOperator::Prewitt => {
                let gx = (up[r] + w * mid[r] + down[r]) - (up[l] + w * mid[l] + down[l]);
                let gy = (down[l] + w * down[c] + down[r]) - (up[l] + w * up[c] + up[r]);
                (gx * gx + gy * gy).sqrt() / norm
            }
            EdgeOperator::Laplacian => (4.0 * mid[c] - mid[l] - mid[r] - up[c] - down[c]).abs(),
        };
        px.copy_from_slice(&premul([v, v, v], irow[c * 4 + 3]));
    }
}

/// Canny edge detector (global: requires the whole region for hysteresis).
pub fn canny(input: &ImageBuf, sigma: f32, low: f32, high: f32) -> EngineResult<ImageBuf> {
    let rect = input.rect;
    let smooth = gaussian_blur(input, sigma.max(0.3), rect)?;
    let (w, h) = (input.width(), input.height());
    let mut lum = vec![0f32; w * h];
    for (i, p) in smooth.data.chunks_exact(4).enumerate() {
        let s = straight([p[0], p[1], p[2], p[3]]);
        lum[i] = luminosity(s[0], s[1], s[2]);
    }
    let at = |x: i32, y: i32| {
        lum[(y.clamp(0, h as i32 - 1) as usize) * w + x.clamp(0, w as i32 - 1) as usize]
    };
    let mut mag = vec![0f32; w * h];
    let mut dir = vec![0u8; w * h];
    for y in 0..h as i32 {
        for x in 0..w as i32 {
            let gx = (at(x + 1, y - 1) + 2.0 * at(x + 1, y) + at(x + 1, y + 1))
                - (at(x - 1, y - 1) + 2.0 * at(x - 1, y) + at(x - 1, y + 1));
            let gy = (at(x - 1, y + 1) + 2.0 * at(x, y + 1) + at(x + 1, y + 1))
                - (at(x - 1, y - 1) + 2.0 * at(x, y - 1) + at(x + 1, y - 1));
            let i = y as usize * w + x as usize;
            mag[i] = (gx * gx + gy * gy).sqrt() / 4.0;
            let ang = gy.atan2(gx).to_degrees().rem_euclid(180.0);
            dir[i] = if !(22.5..157.5).contains(&ang) {
                0
            } else if ang < 67.5 {
                1
            } else if ang < 112.5 {
                2
            } else {
                3
            };
        }
    }
    // Non-maximum suppression.
    let m = |x: i32, y: i32| {
        if x < 0 || y < 0 || x >= w as i32 || y >= h as i32 {
            0.0
        } else {
            mag[y as usize * w + x as usize]
        }
    };
    let mut nms = vec![0f32; w * h];
    for y in 0..h as i32 {
        for x in 0..w as i32 {
            let i = y as usize * w + x as usize;
            let (a, b) = match dir[i] {
                0 => (m(x - 1, y), m(x + 1, y)),
                1 => (m(x - 1, y - 1), m(x + 1, y + 1)),
                2 => (m(x, y - 1), m(x, y + 1)),
                _ => (m(x + 1, y - 1), m(x - 1, y + 1)),
            };
            if mag[i] >= a && mag[i] >= b {
                nms[i] = mag[i];
            }
        }
    }
    // Hysteresis.
    let mut edge = vec![0u8; w * h];
    let mut stack = Vec::new();
    for i in 0..w * h {
        if nms[i] >= high && edge[i] == 0 {
            edge[i] = 1;
            stack.push(i);
            while let Some(j) = stack.pop() {
                let (jx, jy) = ((j % w) as i32, (j / w) as i32);
                for dy in -1..=1 {
                    for dx in -1..=1 {
                        let (nx, ny) = (jx + dx, jy + dy);
                        if nx < 0 || ny < 0 || nx >= w as i32 || ny >= h as i32 {
                            continue;
                        }
                        let k = ny as usize * w + nx as usize;
                        if edge[k] == 0 && nms[k] >= low {
                            edge[k] = 1;
                            stack.push(k);
                        }
                    }
                }
            }
        }
    }
    let mut dst = ImageBuf::new(rect)?;
    for (i, p) in dst.data.chunks_exact_mut(4).enumerate() {
        let a = input.data[i * 4 + 3];
        let v = if edge[i] == 1 { 1.0 } else { 0.0 };
        p.copy_from_slice(&[v * a, v * a, v * a, a]);
    }
    Ok(dst)
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum NoiseDistribution {
    Uniform,
    #[default]
    Gaussian,
}

/// Adds seeded, position-stable noise.
pub fn add_noise(
    input: &ImageBuf,
    amount: f32,
    dist: NoiseDistribution,
    mono: bool,
    seed: u64,
    out: IRect,
) -> EngineResult<ImageBuf> {
    let mut dst = ImageBuf::new(out)?;
    for y in out.y..out.bottom() {
        for x in out.x..out.right() {
            let p = input.get_clamped(x, y);
            let mut c = straight(p);
            let sample = |ch: u64| -> f32 {
                match dist {
                    NoiseDistribution::Uniform => (hash01(x, y, seed ^ ch) - 0.5) * 2.0,
                    NoiseDistribution::Gaussian => {
                        let u1 = hash01(x, y, seed ^ ch ^ 0xA5A5).max(1e-7);
                        let u2 = hash01(x, y, seed ^ ch ^ 0x5A5A);
                        (-2.0 * u1.ln()).sqrt() * (std::f32::consts::TAU * u2).cos() * 0.5
                    }
                }
            };
            if mono {
                let n = sample(1) * amount;
                for v in c.iter_mut() {
                    *v += n;
                }
            } else {
                for (k, v) in c.iter_mut().enumerate() {
                    *v += sample(k as u64 + 1) * amount;
                }
            }
            dst.set(x, y, premul(c, p[3]));
        }
    }
    Ok(dst)
}

/// Salt-and-pepper noise with the given pixel `density`.
pub fn salt_pepper(
    input: &ImageBuf,
    density: f32,
    seed: u64,
    out: IRect,
) -> EngineResult<ImageBuf> {
    let mut dst = ImageBuf::new(out)?;
    for y in out.y..out.bottom() {
        for x in out.x..out.right() {
            let p = input.get_clamped(x, y);
            let r = hash01(x, y, seed);
            let v = if r < density * 0.5 {
                Some(0.0)
            } else if r < density {
                Some(1.0)
            } else {
                None
            };
            match v {
                Some(v) => dst.set(x, y, premul([v, v, v], p[3])),
                None => dst.set(x, y, p),
            }
        }
    }
    Ok(dst)
}

/// Emboss: directional relief rendered as gray.
pub fn emboss(
    input: &ImageBuf,
    angle_deg: f32,
    height: i32,
    amount: f32,
    out: IRect,
) -> EngineResult<ImageBuf> {
    let mut dst = ImageBuf::new(out)?;
    let (s, c) = angle_deg.to_radians().sin_cos();
    let h = height.clamp(1, 10) as f32;
    for y in out.y..out.bottom() {
        for x in out.x..out.right() {
            let a = straight(sample_bilinear(
                input,
                x as f32 + 0.5 + c * h,
                y as f32 + 0.5 - s * h,
            ));
            let b = straight(sample_bilinear(
                input,
                x as f32 + 0.5 - c * h,
                y as f32 + 0.5 + s * h,
            ));
            let d = luminosity(a[0], a[1], a[2]) - luminosity(b[0], b[1], b[2]);
            let v = 0.5 + d * amount;
            dst.set(x, y, premul([v, v, v], input.get_clamped(x, y)[3]));
        }
    }
    Ok(dst)
}

/// Pixelate: average of `size`×`size` cells aligned to the document origin.
pub fn pixelate(input: &ImageBuf, size: i32, out: IRect) -> EngineResult<ImageBuf> {
    let size = size.clamp(1, 1000);
    let mut dst = ImageBuf::new(out)?;
    let cx0 = out.x.div_euclid(size);
    let cy0 = out.y.div_euclid(size);
    let cx1 = (out.right() - 1).div_euclid(size);
    let cy1 = (out.bottom() - 1).div_euclid(size);
    for cy in cy0..=cy1 {
        for cx in cx0..=cx1 {
            let cell = IRect::new(cx * size, cy * size, size, size);
            let mut acc = [0f32; 4];
            let mut n = 0f32;
            let src = cell.intersect(&input.rect);
            for y in src.y..src.bottom() {
                for x in src.x..src.right() {
                    let p = input.get(x, y);
                    for k in 0..4 {
                        acc[k] += p[k];
                    }
                    n += 1.0;
                }
            }
            if n == 0.0 {
                continue;
            }
            let avg = [acc[0] / n, acc[1] / n, acc[2] / n, acc[3] / n];
            let wr = cell.intersect(&out);
            for y in wr.y..wr.bottom() {
                for x in wr.x..wr.right() {
                    dst.set(x, y, avg);
                }
            }
        }
    }
    Ok(dst)
}

/// Solarize: inverts tones above 50%.
pub fn solarize(input: &ImageBuf, out: IRect) -> EngineResult<ImageBuf> {
    let mut dst = input.crop(out)?;
    for p in dst.data.chunks_exact_mut(4) {
        let a = p[3];
        if a <= 0.0 {
            continue;
        }
        for k in 0..3 {
            let v = p[k] / a;
            p[k] = if v > 0.5 { (1.0 - v) * a } else { v * a };
        }
    }
    Ok(dst)
}

/// Classic oil-paint effect: most frequent intensity bin in a circular
/// neighborhood, output as the mean color of that bin.
pub fn oil_paint(input: &ImageBuf, radius: i32, levels: u32, out: IRect) -> EngineResult<ImageBuf> {
    let r = radius.clamp(1, 12);
    let levels = levels.clamp(2, 64) as usize;
    let mut dst = ImageBuf::new(out)?;
    let mut count = vec![0u32; levels];
    let mut sum = vec![[0f32; 3]; levels];
    for y in out.y..out.bottom() {
        for x in out.x..out.right() {
            count.iter_mut().for_each(|c| *c = 0);
            sum.iter_mut().for_each(|s| *s = [0.0; 3]);
            for dy in -r..=r {
                for dx in -r..=r {
                    if dx * dx + dy * dy > r * r {
                        continue;
                    }
                    let s = straight(input.get_clamped(x + dx, y + dy));
                    let bin = ((luminosity(s[0], s[1], s[2]).clamp(0.0, 1.0)) * (levels - 1) as f32
                        + 0.5) as usize;
                    count[bin] += 1;
                    for k in 0..3 {
                        sum[bin][k] += s[k];
                    }
                }
            }
            let (best, cnt) = count
                .iter()
                .enumerate()
                .max_by_key(|(_, c)| **c)
                .map(|(i, c)| (i, *c))
                .unwrap_or((0, 1));
            let c = if cnt > 0 {
                [
                    sum[best][0] / cnt as f32,
                    sum[best][1] / cnt as f32,
                    sum[best][2] / cnt as f32,
                ]
            } else {
                [0.0; 3]
            };
            dst.set(x, y, premul(c, input.get_clamped(x, y)[3]));
        }
    }
    Ok(dst)
}

/// Color halftone: per-channel round dots on rotated screens.
pub fn color_halftone(
    input: &ImageBuf,
    cell: f32,
    angles_deg: [f32; 3],
    out: IRect,
) -> EngineResult<ImageBuf> {
    let cell = cell.clamp(2.0, 128.0);
    let mut dst = ImageBuf::new(out)?;
    for y in out.y..out.bottom() {
        for x in out.x..out.right() {
            let a = input.get_clamped(x, y)[3];
            let mut c = [0f32; 3];
            for k in 0..3 {
                let (s, co) = angles_deg[k].to_radians().sin_cos();
                let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
                // Rotate into screen space, find cell center, rotate back.
                let u = px * co + py * s;
                let v = -px * s + py * co;
                let cu = (u / cell).floor() * cell + cell / 2.0;
                let cv = (v / cell).floor() * cell + cell / 2.0;
                let cx = cu * co - cv * s;
                let cy = cu * s + cv * co;
                let sample = straight(sample_bilinear(input, cx, cy));
                // Dot area proportional to ink coverage (1 − channel).
                let ink = 1.0 - sample[k];
                let rmax = cell * std::f32::consts::FRAC_1_SQRT_2;
                let rad = rmax * ink.sqrt();
                let d = ((u - cu).powi(2) + (v - cv).powi(2)).sqrt();
                let cov = (rad - d + 0.5).clamp(0.0, 1.0);
                c[k] = 1.0 - cov;
            }
            dst.set(x, y, premul(c, a));
        }
    }
    Ok(dst)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum DitherMethod {
    Ordered,
    FloydSteinberg,
}

const BAYER8: [[u8; 8]; 8] = [
    [0, 32, 8, 40, 2, 34, 10, 42],
    [48, 16, 56, 24, 50, 18, 58, 26],
    [12, 44, 4, 36, 14, 46, 6, 38],
    [60, 28, 52, 20, 62, 30, 54, 22],
    [3, 35, 11, 43, 1, 33, 9, 41],
    [51, 19, 59, 27, 49, 17, 57, 25],
    [15, 47, 7, 39, 13, 45, 5, 37],
    [63, 31, 55, 23, 61, 29, 53, 21],
];

/// Ordered (Bayer 8×8) dithering to `levels` per channel (local operation).
pub fn dither_ordered(input: &ImageBuf, levels: u32, out: IRect) -> EngineResult<ImageBuf> {
    let n = levels.clamp(2, 256) as f32 - 1.0;
    let mut dst = ImageBuf::new(out)?;
    for y in out.y..out.bottom() {
        for x in out.x..out.right() {
            let p = input.get_clamped(x, y);
            let s = straight(p);
            let t = (BAYER8[y.rem_euclid(8) as usize][x.rem_euclid(8) as usize] as f32 + 0.5)
                / 64.0
                - 0.5;
            let c = [
                ((s[0] * n + t).round() / n),
                ((s[1] * n + t).round() / n),
                ((s[2] * n + t).round() / n),
            ];
            dst.set(x, y, premul(c, p[3]));
        }
    }
    Ok(dst)
}

/// Floyd–Steinberg error diffusion (global, sequential).
pub fn dither_floyd_steinberg(input: &ImageBuf, levels: u32) -> EngineResult<ImageBuf> {
    let n = levels.clamp(2, 256) as f32 - 1.0;
    let rect = input.rect;
    let (w, h) = (input.width(), input.height());
    let mut work: Vec<[f32; 3]> = input
        .data
        .chunks_exact(4)
        .map(|p| straight([p[0], p[1], p[2], p[3]]))
        .collect();
    let mut dst = ImageBuf::new(rect)?;
    for y in 0..h {
        for x in 0..w {
            let i = y * w + x;
            let old = work[i];
            let q = [
                (old[0] * n).round() / n,
                (old[1] * n).round() / n,
                (old[2] * n).round() / n,
            ];
            let a = input.data[i * 4 + 3];
            let o = premul(q, a);
            dst.data[i * 4..i * 4 + 4].copy_from_slice(&o);
            let err = [old[0] - q[0], old[1] - q[1], old[2] - q[2]];
            let mut push = |xx: isize, yy: isize, f: f32| {
                if xx >= 0 && (xx as usize) < w && (yy as usize) < h {
                    let j = yy as usize * w + xx as usize;
                    for k in 0..3 {
                        work[j][k] += err[k] * f;
                    }
                }
            };
            push(x as isize + 1, y as isize, 7.0 / 16.0);
            push(x as isize - 1, y as isize + 1, 3.0 / 16.0);
            push(x as isize, y as isize + 1, 5.0 / 16.0);
            push(x as isize + 1, y as isize + 1, 1.0 / 16.0);
        }
    }
    Ok(dst)
}

/// Shadows/highlights: lifts shadows and recovers highlights using a blurred
/// luminance mask as the local tone estimate.
pub fn shadows_highlights(
    input: &ImageBuf,
    shadows: f32,
    highlights: f32,
    sigma: f32,
    out: IRect,
) -> EngineResult<ImageBuf> {
    let blurred = gaussian_blur(input, sigma.max(1.0), out)?;
    let mut dst = ImageBuf::new(out)?;
    for y in out.y..out.bottom() {
        for x in out.x..out.right() {
            let p = input.get_clamped(x, y);
            let s = straight(p);
            let b = straight(blurred.get(x, y));
            let local = luminosity(b[0], b[1], b[2]);
            let sh = shadows.clamp(0.0, 1.0) * (1.0 - local).powi(2);
            let hi = highlights.clamp(0.0, 1.0) * local.powi(2);
            let mut c = s;
            for v in c.iter_mut() {
                // Shadows: brighten via screen-like curve; highlights: darken via multiply-like curve.
                *v = *v + sh * (*v * (1.0 - *v)) * 2.0;
                *v = *v - hi * (*v * (1.0 - *v)) * 2.0;
            }
            dst.set(x, y, premul(c, p[3]));
        }
    }
    Ok(dst)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn step(rect: IRect) -> ImageBuf {
        let mut b = ImageBuf::new(rect).expect("alloc");
        for y in rect.y..rect.bottom() {
            for x in rect.x..rect.right() {
                let v = if x < rect.x + rect.w / 2 { 0.2 } else { 0.8 };
                b.set(x, y, [v, v, v, 1.0]);
            }
        }
        b
    }

    #[test]
    fn unsharp_increases_edge_contrast() {
        let r = IRect::new(0, 0, 20, 5);
        let b = step(r);
        let out = unsharp_mask(&b, 1.0, 1.5, 0.0, r).expect("ok");
        assert!(out.get(9, 2)[0] < 0.2);
        assert!(out.get(10, 2)[0] > 0.8);
        assert!((out.get(0, 2)[0] - 0.2).abs() < 1e-4);
    }

    #[test]
    fn sobel_detects_vertical_edge() {
        let r = IRect::new(0, 0, 20, 5);
        let out = edge_detect(&step(r), EdgeOperator::Sobel, r).expect("ok");
        assert!(out.get(10, 2)[0] > 0.2);
        assert!(out.get(2, 2)[0] < 1e-5);
    }

    #[test]
    fn canny_thin_edge() {
        let r = IRect::new(0, 0, 30, 10);
        let out = canny(&step(r), 1.0, 0.05, 0.1).expect("ok");
        let edge_cols: Vec<i32> = (0..30).filter(|x| out.get(*x, 5)[0] > 0.5).collect();
        assert!(
            !edge_cols.is_empty() && edge_cols.len() <= 2,
            "{edge_cols:?}"
        );
    }

    #[test]
    fn pixelate_cells_uniform_and_aligned() {
        let r = IRect::new(0, 0, 16, 16);
        let mut b = ImageBuf::new(r).expect("alloc");
        for y in 0..16 {
            for x in 0..16 {
                let v = (x + y) as f32 / 30.0;
                b.set(x, y, [v, v, v, 1.0]);
            }
        }
        let out = pixelate(&b, 4, r).expect("ok");
        assert_eq!(out.get(0, 0), out.get(3, 3));
        assert_ne!(out.get(3, 3), out.get(4, 4));
    }

    #[test]
    fn noise_is_deterministic() {
        let r = IRect::new(0, 0, 8, 8);
        let mut b = ImageBuf::new(r).expect("alloc");
        b.fill([0.5, 0.5, 0.5, 1.0]);
        let a1 = add_noise(&b, 0.2, NoiseDistribution::Gaussian, false, 7, r).expect("ok");
        let a2 = add_noise(&b, 0.2, NoiseDistribution::Gaussian, false, 7, r).expect("ok");
        assert_eq!(a1.data, a2.data);
        let sub = add_noise(
            &b,
            0.2,
            NoiseDistribution::Gaussian,
            false,
            7,
            IRect::new(4, 4, 2, 2),
        )
        .expect("ok");
        assert_eq!(
            sub.get(4, 4),
            a1.get(4, 4),
            "noise must not depend on tile origin"
        );
    }

    #[test]
    fn floyd_steinberg_binary() {
        let r = IRect::new(0, 0, 16, 16);
        let mut b = ImageBuf::new(r).expect("alloc");
        b.fill([0.5, 0.5, 0.5, 1.0]);
        let out = dither_floyd_steinberg(&b, 2).expect("ok");
        let whites = out.data.chunks_exact(4).filter(|p| p[0] > 0.5).count();
        assert!((100..=156).contains(&whites), "{whites}");
    }
}
