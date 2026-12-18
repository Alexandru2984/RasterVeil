//! Auto-Blend Layers (Panorama & Focus Stacking), Photomerge and Merge to HDR.
//!
//! All pixel fusion modes share a deterministic Burt-Adelson 5-tap Gaussian
//! and Laplacian pyramid blender:
//! - **Auto-Blend (Panorama)**: distance-transform seam placement refined by
//!   local minimum color difference, optional global gain/color compensation
//!   (`seamless_tones`), and multiband Laplacian pyramid blending.
//! - **Auto-Blend (Stack / Focus Stacking)**: Nayar-Nakagawa Modified Laplacian
//!   local focus energy smoothed by a Gaussian window, selecting the sharpest
//!   plane per pixel and fusing via Laplacian pyramid to avoid focus halos.
//! - **Merge to HDR**:
//!   - `Linear32Bit`: automatic (or manual) EV alignment and hat-weighted
//!     linear irradiance reconstruction in 32-bit float (`BitDepth::F32`),
//!     ready for Image ▸ Adjustments ▸ HDR Toning.
//!   - `ExposureFusion`: Mertens, Kautz & Van Reeth (2007) contrast ×
//!     saturation × well-exposedness weights fused via Laplacian pyramid.
//! - **Photomerge**: single-transaction Auto-Align + optional Panorama blend.

use crate::align_layers::{
    AlignProjection, AutoAlignOptions, align_layers_in_tx, collect_raster_layers,
};
use engine_core::buffer::ImageBuf;
use engine_core::error::{EngineError, EngineResult};
use engine_core::geom::IRect;
use engine_core::ids::LayerId;
use engine_core::par::{IndexedParallelIterator, ParallelIterator, ParallelSliceMut};
use engine_core::pixel::BitDepth;
use engine_document::Document;
use engine_document::layer::RasterContent;
use engine_document::mode::ImageMode;
use serde::{Deserialize, Serialize};

/// Largest working pixel area for Auto-Blend / Merge to HDR.
pub const MAX_BLEND_PIXELS: u64 = 24_000_000;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AutoBlendMode {
    #[default]
    Panorama,
    Stack,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AutoBlendOptions {
    #[serde(default)]
    pub mode: AutoBlendMode,
    /// Match exposure/color across overlapping regions before blending.
    #[serde(default = "default_true")]
    pub seamless_tones: bool,
}

impl Default for AutoBlendOptions {
    fn default() -> Self {
        Self {
            mode: AutoBlendMode::Panorama,
            seamless_tones: true,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PhotomergeOptions {
    #[serde(default)]
    pub projection: AlignProjection,
    /// Blend aligned layers with multiband panorama seams after alignment.
    #[serde(default = "default_true")]
    pub blend: bool,
    #[serde(default = "default_true")]
    pub seamless_tones: bool,
}

impl Default for PhotomergeOptions {
    fn default() -> Self {
        Self {
            projection: AlignProjection::Auto,
            blend: true,
            seamless_tones: true,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum HdrMergeMode {
    /// Linear 32-bit float radiance merge (converts document to F32).
    #[default]
    Linear32Bit,
    /// Mertens exposure fusion directly at the current bit depth.
    ExposureFusion,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MergeHdrOptions {
    #[serde(default)]
    pub mode: HdrMergeMode,
    /// Auto-align layers (Reposition) before merging handheld brackets.
    #[serde(default = "default_true")]
    pub auto_align: bool,
    /// Optional per-layer EV offsets (same order as `ids`). Empty = auto-estimate.
    #[serde(default)]
    pub ev_offsets: Vec<f32>,
    /// Downweight pixels inconsistent with the middle-exposure reference frame.
    #[serde(default)]
    pub remove_ghosts: bool,
}

impl Default for MergeHdrOptions {
    fn default() -> Self {
        Self {
            mode: HdrMergeMode::Linear32Bit,
            auto_align: true,
            ev_offsets: Vec::new(),
            remove_ghosts: false,
        }
    }
}

fn default_true() -> bool {
    true
}

// ------------------------------------------------------------------ sRGB helpers

#[inline]
fn srgb_to_linear(c: f32) -> f32 {
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

/// Straight-alpha RGB + alpha frame mapped onto a common `rect`.
struct Plane {
    w: usize,
    h: usize,
    rgb: Vec<[f32; 3]>,
    alpha: Vec<f32>,
}

impl Plane {
    fn from_buf(buf: &ImageBuf, rect: IRect) -> Self {
        let w = rect.w as usize;
        let h = rect.h as usize;
        let mut rgb = vec![[0.0f32; 3]; w * h];
        let mut alpha = vec![0.0f32; w * h];
        let ov = rect.intersect(&buf.rect);
        if !ov.is_empty() {
            for y in ov.y..ov.bottom() {
                let dst_row = (y - rect.y) as usize * w;
                for x in ov.x..ov.right() {
                    let px = buf.get(x, y);
                    let a = px[3].clamp(0.0, 1.0);
                    let idx = dst_row + (x - rect.x) as usize;
                    alpha[idx] = a;
                    if a > 1e-5 {
                        let inv = 1.0 / a;
                        rgb[idx] = [px[0] * inv, px[1] * inv, px[2] * inv];
                    }
                }
            }
        }
        Self { w, h, rgb, alpha }
    }

    /// Extrapolates nearest valid colors outward into transparent regions so
    /// Laplacian pyramid filters near layer borders never bleed black.
    fn extrapolated_rgb(&self) -> Vec<[f32; 3]> {
        let w = self.w;
        let h = self.h;
        let mut out = self.rgb.clone();
        let mut dist = vec![u32::MAX / 2; w * h];
        for i in 0..w * h {
            if self.alpha[i] > 0.5 {
                dist[i] = 0;
            }
        }
        // Two-pass chamfer propagation (top-left -> bottom-right, then reverse).
        for y in 0..h {
            for x in 0..w {
                let idx = y * w + x;
                let mut best = dist[idx];
                if x > 0 && dist[idx - 1] + 1 < best {
                    best = dist[idx - 1] + 1;
                    out[idx] = out[idx - 1];
                }
                if y > 0 && dist[idx - w] + 1 < best {
                    best = dist[idx - w] + 1;
                    out[idx] = out[idx - w];
                }
                dist[idx] = best;
            }
        }
        for y in (0..h).rev() {
            for x in (0..w).rev() {
                let idx = y * w + x;
                let mut best = dist[idx];
                if x + 1 < w && dist[idx + 1] + 1 < best {
                    best = dist[idx + 1] + 1;
                    out[idx] = out[idx + 1];
                }
                if y + 1 < h && dist[idx + w] + 1 < best {
                    best = dist[idx + w] + 1;
                    out[idx] = out[idx + w];
                }
                dist[idx] = best;
            }
        }
        out
    }
}

// ------------------------------------------------------------------ Pyramids

/// Separable 5-tap binomial blur `[1, 4, 6, 4, 1] / 16` for 3-channel images.
fn blur5_rgb(src: &[[f32; 3]], w: usize, h: usize) -> Vec<[f32; 3]> {
    const K: [f32; 5] = [1.0 / 16.0, 4.0 / 16.0, 6.0 / 16.0, 4.0 / 16.0, 1.0 / 16.0];
    let mut tmp = vec![[0.0f32; 3]; w * h];
    tmp.par_chunks_exact_mut(w)
        .enumerate()
        .for_each(|(y, row)| {
            let base = y * w;
            for (x, dst) in row.iter_mut().enumerate() {
                let mut acc = [0.0f32; 3];
                for (t, &wt) in K.iter().enumerate() {
                    let xx = (x as isize + t as isize - 2).clamp(0, w as isize - 1) as usize;
                    let p = src[base + xx];
                    acc[0] += p[0] * wt;
                    acc[1] += p[1] * wt;
                    acc[2] += p[2] * wt;
                }
                *dst = acc;
            }
        });
    let mut dst = vec![[0.0f32; 3]; w * h];
    dst.par_chunks_exact_mut(w)
        .enumerate()
        .for_each(|(y, row)| {
            let ys = [
                (y as isize - 2).clamp(0, h as isize - 1) as usize * w,
                (y as isize - 1).clamp(0, h as isize - 1) as usize * w,
                y * w,
                (y as isize + 1).clamp(0, h as isize - 1) as usize * w,
                (y as isize + 2).clamp(0, h as isize - 1) as usize * w,
            ];
            for (x, out) in row.iter_mut().enumerate() {
                let mut acc = [0.0f32; 3];
                for (&yb, &wt) in ys.iter().zip(K.iter()) {
                    let p = tmp[yb + x];
                    acc[0] += p[0] * wt;
                    acc[1] += p[1] * wt;
                    acc[2] += p[2] * wt;
                }
                *out = acc;
            }
        });
    dst
}

fn blur5_f32(src: &[f32], w: usize, h: usize) -> Vec<f32> {
    const K: [f32; 5] = [1.0 / 16.0, 4.0 / 16.0, 6.0 / 16.0, 4.0 / 16.0, 1.0 / 16.0];
    let mut tmp = vec![0.0f32; w * h];
    tmp.par_chunks_exact_mut(w)
        .enumerate()
        .for_each(|(y, row)| {
            let base = y * w;
            for (x, dst) in row.iter_mut().enumerate() {
                let mut acc = 0.0f32;
                for (t, &wt) in K.iter().enumerate() {
                    let xx = (x as isize + t as isize - 2).clamp(0, w as isize - 1) as usize;
                    acc += src[base + xx] * wt;
                }
                *dst = acc;
            }
        });
    let mut dst = vec![0.0f32; w * h];
    dst.par_chunks_exact_mut(w)
        .enumerate()
        .for_each(|(y, row)| {
            let ys = [
                (y as isize - 2).clamp(0, h as isize - 1) as usize * w,
                (y as isize - 1).clamp(0, h as isize - 1) as usize * w,
                y * w,
                (y as isize + 1).clamp(0, h as isize - 1) as usize * w,
                (y as isize + 2).clamp(0, h as isize - 1) as usize * w,
            ];
            for (x, out) in row.iter_mut().enumerate() {
                let mut acc = 0.0f32;
                for (&yb, &wt) in ys.iter().zip(K.iter()) {
                    acc += tmp[yb + x] * wt;
                }
                *out = acc;
            }
        });
    dst
}

fn downsample_rgb(src: &[[f32; 3]], w: usize, h: usize) -> (Vec<[f32; 3]>, usize, usize) {
    let blurred = blur5_rgb(src, w, h);
    let nw = w.div_ceil(2);
    let nh = h.div_ceil(2);
    let mut out = vec![[0.0f32; 3]; nw * nh];
    for y in 0..nh {
        let sy = (y * 2).min(h - 1) * w;
        let dy = y * nw;
        for x in 0..nw {
            out[dy + x] = blurred[sy + (x * 2).min(w - 1)];
        }
    }
    (out, nw, nh)
}

fn downsample_f32(src: &[f32], w: usize, h: usize) -> (Vec<f32>, usize, usize) {
    let blurred = blur5_f32(src, w, h);
    let nw = w.div_ceil(2);
    let nh = h.div_ceil(2);
    let mut out = vec![0.0f32; nw * nh];
    for y in 0..nh {
        let sy = (y * 2).min(h - 1) * w;
        let dy = y * nw;
        for x in 0..nw {
            out[dy + x] = blurred[sy + (x * 2).min(w - 1)];
        }
    }
    (out, nw, nh)
}

fn upsample_rgb(src: &[[f32; 3]], sw: usize, sh: usize, dw: usize, dh: usize) -> Vec<[f32; 3]> {
    let mut out = vec![[0.0f32; 3]; dw * dh];
    out.par_chunks_exact_mut(dw)
        .enumerate()
        .for_each(|(y, row)| {
            let fy = y as f32 * 0.5;
            let y0 = (fy.floor() as usize).min(sh - 1);
            let y1 = (y0 + 1).min(sh - 1);
            let wy = fy - y0 as f32;
            for (x, dst) in row.iter_mut().enumerate() {
                let fx = x as f32 * 0.5;
                let x0 = (fx.floor() as usize).min(sw - 1);
                let x1 = (x0 + 1).min(sw - 1);
                let wx = fx - x0 as f32;
                let a = src[y0 * sw + x0];
                let b = src[y0 * sw + x1];
                let c = src[y1 * sw + x0];
                let d = src[y1 * sw + x1];
                for ch in 0..3 {
                    let top = a[ch] * (1.0 - wx) + b[ch] * wx;
                    let bot = c[ch] * (1.0 - wx) + d[ch] * wx;
                    dst[ch] = top * (1.0 - wy) + bot * wy;
                }
            }
        });
    out
}

/// Burt-Adelson multiband Laplacian pyramid blend across `layers` with per-pixel `weights`.
fn multiband_blend(
    rgb_layers: &[Vec<[f32; 3]>],
    weights: &[Vec<f32>],
    union_alpha: &[f32],
    rect: IRect,
    max_levels: usize,
) -> EngineResult<ImageBuf> {
    let w = rect.w as usize;
    let h = rect.h as usize;
    let mut dims = vec![(w, h)];
    while dims.len() < max_levels {
        let Some(&(lw, lh)) = dims.last() else {
            break;
        };
        if lw <= 8 || lh <= 8 {
            break;
        }
        dims.push((lw.div_ceil(2), lh.div_ceil(2)));
    }
    let levels = dims.len();

    let mut acc_lap: Vec<Vec<[f32; 3]>> = dims
        .iter()
        .map(|&(lw, lh)| vec![[0.0f32; 3]; lw * lh])
        .collect();
    let mut acc_w: Vec<Vec<f32>> = dims.iter().map(|&(lw, lh)| vec![0.0f32; lw * lh]).collect();

    for (rgb, wt) in rgb_layers.iter().zip(weights.iter()) {
        // Build Gaussian pyramid of RGB and weight.
        let mut g_rgb = Vec::with_capacity(levels);
        let mut g_w = Vec::with_capacity(levels);
        g_rgb.push(rgb.clone());
        g_w.push(wt.clone());
        for l in 1..levels {
            let (pw, ph) = dims[l - 1];
            let (nr, _, _) = downsample_rgb(&g_rgb[l - 1], pw, ph);
            let (nw, _, _) = downsample_f32(&g_w[l - 1], pw, ph);
            g_rgb.push(nr);
            g_w.push(nw);
        }
        // Accumulate Laplacian bands weighted by Gaussian mask pyramid.
        for l in 0..levels {
            let (lw, lh) = dims[l];
            let lap = if l + 1 < levels {
                let (nw, nh) = dims[l + 1];
                let up = upsample_rgb(&g_rgb[l + 1], nw, nh, lw, lh);
                g_rgb[l]
                    .iter()
                    .zip(up.iter())
                    .map(|(a, b)| [a[0] - b[0], a[1] - b[1], a[2] - b[2]])
                    .collect::<Vec<_>>()
            } else {
                g_rgb[l].clone()
            };
            let wl = &g_w[l];
            let dst_l = &mut acc_lap[l];
            let dst_w = &mut acc_w[l];
            for i in 0..lw * lh {
                let wi = wl[i];
                if wi > 0.0 {
                    dst_l[i][0] += lap[i][0] * wi;
                    dst_l[i][1] += lap[i][1] * wi;
                    dst_l[i][2] += lap[i][2] * wi;
                    dst_w[i] += wi;
                }
            }
        }
    }

    // Normalize each level by accumulated weight and collapse pyramid from coarsest to finest.
    for l in 0..levels {
        let dst_l = &mut acc_lap[l];
        let dst_w = &acc_w[l];
        for i in 0..dst_l.len() {
            if dst_w[i] > 1e-6 {
                let inv = 1.0 / dst_w[i];
                dst_l[i][0] *= inv;
                dst_l[i][1] *= inv;
                dst_l[i][2] *= inv;
            }
        }
    }

    let mut current = acc_lap
        .pop()
        .ok_or_else(|| EngineError::InvalidParameter("empty blend pyramid".into()))?;
    for l in (0..levels - 1).rev() {
        let (sw, sh) = dims[l + 1];
        let (dw, dh) = dims[l];
        let up = upsample_rgb(&current, sw, sh, dw, dh);
        let band = &acc_lap[l];
        current = up
            .into_iter()
            .zip(band.iter())
            .map(|(u, b)| [u[0] + b[0], u[1] + b[1], u[2] + b[2]])
            .collect();
    }

    let mut out = ImageBuf::new(rect)?;
    for (i, (&rgb, &a)) in current.iter().zip(union_alpha.iter()).enumerate() {
        let a = a.clamp(0.0, 1.0);
        let r = rgb[0].clamp(0.0, 1.0) * a;
        let g = rgb[1].clamp(0.0, 1.0) * a;
        let b = rgb[2].clamp(0.0, 1.0) * a;
        out.data[i * 4..i * 4 + 4].copy_from_slice(&[r, g, b, a]);
    }
    Ok(out)
}

// ------------------------------------------------------------------ Gain compensation

/// Computes per-layer, per-channel multiplicative gain factors that harmonize
/// exposure and white balance across overlapping valid regions.
fn compute_gain_compensation(planes: &[Plane]) -> Vec<[f32; 3]> {
    let n = planes.len();
    let len = planes[0].w * planes[0].h;
    // Pairwise mean color in overlapping regions.
    let mut sum_i = vec![vec![[0.0f64; 3]; n]; n];
    let mut sum_j = vec![vec![[0.0f64; 3]; n]; n];
    let mut ov_cnt = vec![vec![0usize; n]; n];

    for i in 0..n {
        for j in (i + 1)..n {
            let mut si = [0.0f64; 3];
            let mut sj = [0.0f64; 3];
            let mut c = 0usize;
            for k in (0..len).step_by(2) {
                if planes[i].alpha[k] > 0.9 && planes[j].alpha[k] > 0.9 {
                    let pi = planes[i].rgb[k];
                    let pj = planes[j].rgb[k];
                    // Ignore clipped highlights/blacks when estimating gain.
                    let yi = 0.2126 * pi[0] + 0.7152 * pi[1] + 0.0722 * pi[2];
                    let yj = 0.2126 * pj[0] + 0.7152 * pj[1] + 0.0722 * pj[2];
                    if (0.04..=0.95).contains(&yi) && (0.04..=0.95).contains(&yj) {
                        for ch in 0..3 {
                            si[ch] += pi[ch] as f64;
                            sj[ch] += pj[ch] as f64;
                        }
                        c += 1;
                    }
                }
            }
            if c >= 32 {
                for ch in 0..3 {
                    sum_i[i][j][ch] = si[ch] / c as f64;
                    sum_j[i][j][ch] = sj[ch] / c as f64;
                    sum_i[j][i][ch] = sj[ch] / c as f64;
                    sum_j[j][i][ch] = si[ch] / c as f64;
                }
                ov_cnt[i][j] = c;
                ov_cnt[j][i] = c;
            }
        }
    }

    // Solve damped Brown-Lowe gain minimization via Gauss-Seidel per channel.
    let mut gains = vec![[1.0f32; 3]; n];
    let sigma_n2 = 0.01f64; // overlap discrepancy variance
    let sigma_g2 = 0.15f64; // prior variance around gain = 1.0
    for ch in 0..3 {
        let mut g = vec![1.0f64; n];
        for _ in 0..24 {
            for i in 0..n {
                let mut num = 1.0 / sigma_g2;
                let mut den = 1.0 / sigma_g2;
                for j in 0..n {
                    let nij = ov_cnt[i][j];
                    if nij == 0 {
                        continue;
                    }
                    let mi = sum_i[i][j][ch];
                    let mj = sum_j[i][j][ch];
                    let wt = (nij as f64).min(2000.0) / (2000.0 * sigma_n2);
                    num += wt * mi * mj * g[j];
                    den += wt * mi * mi;
                }
                g[i] = (num / den).clamp(0.45, 2.2);
            }
        }
        // Normalize geometric mean to 1.0 so overall brightness stays anchored.
        let log_mean: f64 = g.iter().map(|v| v.ln()).sum::<f64>() / n as f64;
        let norm = (-log_mean).exp();
        for i in 0..n {
            gains[i][ch] = (g[i] * norm).clamp(0.45, 2.2) as f32;
        }
    }
    gains
}

fn apply_gains(rgb: &mut [[f32; 3]], gain: [f32; 3]) {
    for p in rgb.iter_mut() {
        p[0] = (p[0] * gain[0]).clamp(0.0, 1.0);
        p[1] = (p[1] * gain[1]).clamp(0.0, 1.0);
        p[2] = (p[2] * gain[2]).clamp(0.0, 1.0);
    }
}

// ------------------------------------------------------------------ Panorama seam masks

/// Distance to nearest transparent pixel (or canvas edge outside the layer's valid mask).
fn interior_distance(alpha: &[f32], w: usize, h: usize) -> Vec<u32> {
    let mut d = vec![u32::MAX / 2; w * h];
    for y in 0..h {
        for x in 0..w {
            let i = y * w + x;
            if alpha[i] <= 0.5 {
                d[i] = 0;
            } else if x == 0 || y == 0 || x + 1 == w || y + 1 == h {
                d[i] = 1;
            }
        }
    }
    for y in 0..h {
        for x in 0..w {
            let i = y * w + x;
            if d[i] == 0 {
                continue;
            }
            if x > 0 {
                d[i] = d[i].min(d[i - 1] + 1);
            }
            if y > 0 {
                d[i] = d[i].min(d[i - w] + 1);
            }
        }
    }
    for y in (0..h).rev() {
        for x in (0..w).rev() {
            let i = y * w + x;
            if d[i] == 0 {
                continue;
            }
            if x + 1 < w {
                d[i] = d[i].min(d[i + 1] + 1);
            }
            if y + 1 < h {
                d[i] = d[i].min(d[i + w] + 1);
            }
        }
    }
    d
}

/// Builds panorama seam masks: interior-distance Voronoi assignment refined
/// so seam pixels prefer low color discrepancy between overlapping frames.
fn panorama_masks(planes: &[Plane], rgb_layers: &[Vec<[f32; 3]>]) -> Vec<Vec<f32>> {
    let n = planes.len();
    let w = planes[0].w;
    let h = planes[0].h;
    let len = w * h;
    let dists: Vec<Vec<u32>> = planes
        .iter()
        .map(|p| interior_distance(&p.alpha, w, h))
        .collect();

    // Initial Voronoi assignment by largest distance from transparent boundary.
    let mut owner = vec![u16::MAX; len];
    for i in 0..len {
        let mut best_k = u16::MAX;
        let mut best_d = 0u32;
        for (k, dk) in dists.iter().enumerate() {
            if planes[k].alpha[i] > 0.5 && dk[i] > best_d {
                best_d = dk[i];
                best_k = k as u16;
            }
        }
        owner[i] = best_k;
    }

    // Iterative seam relaxation (6 passes) pushing boundaries toward low color-difference paths.
    let mut next_owner = owner.clone();
    for _ in 0..6 {
        for y in 1..h.saturating_sub(1) {
            let row = y * w;
            for x in 1..w.saturating_sub(1) {
                let i = row + x;
                let cur = owner[i];
                if cur == u16::MAX {
                    continue;
                }
                let nbrs = [owner[i - 1], owner[i + 1], owner[i - w], owner[i + w]];
                // Only adjust pixels adjacent to a seam between two valid layers.
                let mut other = u16::MAX;
                for &nb in &nbrs {
                    if nb != u16::MAX && nb != cur && planes[nb as usize].alpha[i] > 0.5 {
                        other = nb;
                        break;
                    }
                }
                if other == u16::MAX {
                    continue;
                }
                let ck = cur as usize;
                let ok = other as usize;
                let cost = |k: usize| -> f32 {
                    let mut c = 0.0f32;
                    for &nb in &nbrs {
                        if nb != u16::MAX && nb as usize != k {
                            let a = rgb_layers[k][i];
                            let b = rgb_layers[nb as usize][i];
                            c += (a[0] - b[0]).abs() + (a[1] - b[1]).abs() + (a[2] - b[2]).abs();
                        }
                    }
                    // Gentle distance preference keeps seams near overlap centers.
                    c - 0.002 * (dists[k][i].min(64) as f32)
                };
                if cost(ok) + 0.02 < cost(ck) {
                    next_owner[i] = other;
                }
            }
        }
        owner.copy_from_slice(&next_owner);
    }

    let mut masks = vec![vec![0.0f32; len]; n];
    for i in 0..len {
        let k = owner[i];
        if k != u16::MAX {
            masks[k as usize][i] = 1.0;
        }
    }
    masks
}

// ------------------------------------------------------------------ Focus stacking masks

/// Computes focus-stacking weights using Nayar-Nakagawa Modified Laplacian
/// focus energy smoothed with two 5-tap binomial passes.
fn focus_stack_masks(planes: &[Plane], rgb_layers: &[Vec<[f32; 3]>]) -> Vec<Vec<f32>> {
    let n = planes.len();
    let w = planes[0].w;
    let h = planes[0].h;
    let len = w * h;

    let energies: Vec<Vec<f32>> = planes
        .iter()
        .zip(rgb_layers.iter())
        .map(|(plane, rgb)| {
            let luma: Vec<f32> = rgb
                .iter()
                .map(|p| 0.2126 * p[0] + 0.7152 * p[1] + 0.0722 * p[2])
                .collect();
            let mut ml = vec![0.0f32; len];
            for y in 1..h.saturating_sub(1) {
                let row = y * w;
                for x in 1..w.saturating_sub(1) {
                    let i = row + x;
                    if plane.alpha[i] <= 0.5 {
                        continue;
                    }
                    let c = luma[i];
                    let lx = (2.0 * c - luma[i - 1] - luma[i + 1]).abs();
                    let ly = (2.0 * c - luma[i - w] - luma[i + w]).abs();
                    ml[i] = lx + ly;
                }
            }
            // Smooth focus measure over local neighborhood to suppress pixel noise.
            let s1 = blur5_f32(&ml, w, h);
            blur5_f32(&s1, w, h)
        })
        .collect();

    let mut masks = vec![vec![0.0f32; len]; n];
    for i in 0..len {
        let mut best_k = usize::MAX;
        let mut best_e = -1.0f32;
        for (k, ek) in energies.iter().enumerate() {
            if planes[k].alpha[i] > 0.5 && ek[i] > best_e {
                best_e = ek[i];
                best_k = k;
            }
        }
        if best_k != usize::MAX {
            masks[best_k][i] = 1.0;
        }
    }
    masks
}

// ------------------------------------------------------------------ Shared Auto-Blend routine

pub(crate) fn auto_blend_in_tx(
    doc: &mut Document,
    ids: &[LayerId],
    opts: &AutoBlendOptions,
    layer_name: &str,
) -> EngineResult<LayerId> {
    let sources = collect_raster_layers(doc, ids)?;
    let layer_ids: Vec<LayerId> = sources.iter().map(|(id, _)| *id).collect();
    let mut union = IRect::EMPTY;
    for (_, b) in &sources {
        union = union.union(&b.rect);
    }
    if union.is_empty() {
        return Err(EngineError::InvalidParameter(
            "selected layers are empty".into(),
        ));
    }
    if (union.w as u64) * (union.h as u64) > MAX_BLEND_PIXELS {
        return Err(EngineError::InvalidParameter(
            "blended region exceeds the 24 MP limit".into(),
        ));
    }

    let planes: Vec<Plane> = sources
        .iter()
        .map(|(_, b)| Plane::from_buf(b, union))
        .collect();
    let len = (union.w as usize) * (union.h as usize);
    let mut union_alpha = vec![0.0f32; len];
    for p in &planes {
        for i in 0..len {
            union_alpha[i] = union_alpha[i].max(p.alpha[i]);
        }
    }

    let mut rgb_layers: Vec<Vec<[f32; 3]>> = planes.iter().map(Plane::extrapolated_rgb).collect();
    if opts.seamless_tones {
        let gains = compute_gain_compensation(&planes);
        for (rgb, g) in rgb_layers.iter_mut().zip(gains) {
            apply_gains(rgb, g);
        }
    }

    let masks = match opts.mode {
        AutoBlendMode::Panorama => panorama_masks(&planes, &rgb_layers),
        AutoBlendMode::Stack => focus_stack_masks(&planes, &rgb_layers),
    };

    let levels = match opts.mode {
        AutoBlendMode::Panorama => 6,
        AutoBlendMode::Stack => 5,
    };
    let blended = multiband_blend(&rgb_layers, &masks, &union_alpha, union, levels)?;

    // Place blended composite above the topmost participating layer and hide source layers.
    let top = layer_ids.last().copied();
    let new_id = doc.new_raster_layer(layer_name, top)?;
    let mut rc = RasterContent::new(doc.depth());
    rc.pixels.write_from(&blended, union, (0, 0));
    if let Some(dst) = doc.layer_mut(new_id)?.raster_mut() {
        *dst = rc;
    }
    for id in &layer_ids {
        if let Ok(l) = doc.layer_mut(*id) {
            l.visible = false;
        }
    }
    doc.mark_all_dirty();
    Ok(new_id)
}

/// Edit ▸ Auto-Blend Layers: blends `ids` in Panorama or Stack (Focus Stack) mode.
pub fn auto_blend_layers(
    doc: &mut Document,
    ids: &[LayerId],
    opts: &AutoBlendOptions,
) -> EngineResult<LayerId> {
    let label = match opts.mode {
        AutoBlendMode::Panorama => "Auto-Blend Layers (Panorama)",
        AutoBlendMode::Stack => "Auto-Blend Layers (Focus Stack)",
    };
    let name = match opts.mode {
        AutoBlendMode::Panorama => "Blended Panorama",
        AutoBlendMode::Stack => "Focus Stack",
    };
    doc.transact(label, |d| auto_blend_in_tx(d, ids, opts, name))
}

/// File ▸ Automate ▸ Photomerge: aligns and optionally blends layers in one undo step.
pub fn photomerge(
    doc: &mut Document,
    ids: &[LayerId],
    opts: &PhotomergeOptions,
) -> EngineResult<Option<LayerId>> {
    doc.transact("Photomerge", |d| {
        let aligned = align_layers_in_tx(
            d,
            ids,
            &AutoAlignOptions {
                projection: opts.projection,
                expand_canvas: true,
            },
        )?;
        if opts.blend {
            let id = auto_blend_in_tx(
                d,
                &aligned,
                &AutoBlendOptions {
                    mode: AutoBlendMode::Panorama,
                    seamless_tones: opts.seamless_tones,
                },
                "Panorama",
            )?;
            Ok(Some(id))
        } else {
            Ok(None)
        }
    })
}

// ------------------------------------------------------------------ Merge to HDR

/// Estimates relative exposure offsets (EV) across bracketed layers relative to
/// the median-brightness reference layer.
fn estimate_ev_offsets(planes: &[Plane]) -> (usize, Vec<f32>) {
    let n = planes.len();
    let len = planes[0].w * planes[0].h;
    let step = (len / 16_384).max(1);

    let mut medians: Vec<(usize, f32)> = Vec::with_capacity(n);
    for (k, p) in planes.iter().enumerate() {
        let mut vals = Vec::new();
        for i in (0..len).step_by(step) {
            if p.alpha[i] > 0.9 {
                let c = p.rgb[i];
                let y = 0.2126 * srgb_to_linear(c[0].clamp(0.0, 1.0))
                    + 0.7152 * srgb_to_linear(c[1].clamp(0.0, 1.0))
                    + 0.0722 * srgb_to_linear(c[2].clamp(0.0, 1.0));
                vals.push(y);
            }
        }
        vals.sort_by(|a, b| a.total_cmp(b));
        let med = if vals.is_empty() {
            0.5
        } else {
            vals[vals.len() / 2]
        };
        medians.push((k, med));
    }
    medians.sort_by(|a, b| a.1.total_cmp(&b.1));
    let ref_idx = medians[n / 2].0;

    let mut evs = vec![0.0f32; n];
    for (k, p) in planes.iter().enumerate() {
        if k == ref_idx {
            continue;
        }
        let mut ratios = Vec::new();
        for i in (0..len).step_by(step) {
            if p.alpha[i] > 0.9 && planes[ref_idx].alpha[i] > 0.9 {
                let ck = p.rgb[i];
                let cr = planes[ref_idx].rgb[i];
                let yk_s = 0.2126 * ck[0] + 0.7152 * ck[1] + 0.0722 * ck[2];
                let yr_s = 0.2126 * cr[0] + 0.7152 * cr[1] + 0.0722 * cr[2];
                // Restrict to well-exposed midtones in both frames to avoid clipping bias.
                if (0.08..=0.88).contains(&yk_s) && (0.08..=0.88).contains(&yr_s) {
                    let yk = 0.2126 * srgb_to_linear(ck[0])
                        + 0.7152 * srgb_to_linear(ck[1])
                        + 0.0722 * srgb_to_linear(ck[2]);
                    let yr = 0.2126 * srgb_to_linear(cr[0])
                        + 0.7152 * srgb_to_linear(cr[1])
                        + 0.0722 * srgb_to_linear(cr[2]);
                    if yk > 1e-4 && yr > 1e-4 {
                        ratios.push((yk / yr).log2());
                    }
                }
            }
        }
        if !ratios.is_empty() {
            ratios.sort_by(|a, b| a.total_cmp(b));
            evs[k] = ratios[ratios.len() / 2].clamp(-8.0, 8.0);
        } else {
            // Fallback from overall medians when exposure gap is extreme.
            let mk = medians
                .iter()
                .find(|x| x.0 == k)
                .map_or(0.5, |x| x.1)
                .max(1e-4);
            let mr = medians
                .iter()
                .find(|x| x.0 == ref_idx)
                .map_or(0.5, |x| x.1)
                .max(1e-4);
            evs[k] = (mk / mr).log2().clamp(-8.0, 8.0);
        }
    }
    (ref_idx, evs)
}

/// Debevec-style hat weighting function peaking at midtones and tapering at 0 and 1.
#[inline]
fn hat_weight(v: f32) -> f32 {
    let z = v.clamp(0.0, 1.0);
    (1.0 - (2.0 * z - 1.0).abs()).max(0.0)
}

/// Linear 32-bit float radiance reconstruction.
fn merge_hdr_linear32(
    planes: &[Plane],
    evs: &[f32],
    ref_idx: usize,
    remove_ghosts: bool,
    rect: IRect,
) -> EngineResult<ImageBuf> {
    let len = (rect.w as usize) * (rect.h as usize);
    let scales: Vec<f32> = evs.iter().map(|&ev| 2.0f32.powf(ev)).collect();
    let ref_scale = scales[ref_idx];
    let mut out = ImageBuf::new(rect)?;

    out.data
        .par_chunks_exact_mut(4)
        .enumerate()
        .for_each(|(i, px)| {
            let mut sum = [0.0f32; 3];
            let mut w_sum = [0.0f32; 3];
            let mut max_a = 0.0f32;
            let mut darkest_k = 0usize;
            let mut darkest_s = f32::MAX;
            let mut brightest_k = 0usize;
            let mut brightest_s = -1.0f32;

            // Reference radiance estimate for deghosting.
            let ref_valid = planes[ref_idx].alpha[i] > 0.5;
            let ref_c = planes[ref_idx].rgb[i];
            let ref_y_lin = if ref_valid {
                (0.2126 * srgb_to_linear(ref_c[0].clamp(0.0, 1.0))
                    + 0.7152 * srgb_to_linear(ref_c[1].clamp(0.0, 1.0))
                    + 0.0722 * srgb_to_linear(ref_c[2].clamp(0.0, 1.0)))
                    / ref_scale
            } else {
                0.0
            };
            let ref_y_s = 0.2126 * ref_c[0] + 0.7152 * ref_c[1] + 0.0722 * ref_c[2];
            let ref_reliable = ref_valid && (0.05..=0.92).contains(&ref_y_s);

            for (k, p) in planes.iter().enumerate() {
                let a = p.alpha[i];
                if a <= 0.5 {
                    continue;
                }
                max_a = max_a.max(a);
                let s = scales[k];
                if s < darkest_s {
                    darkest_s = s;
                    darkest_k = k;
                }
                if s > brightest_s {
                    brightest_s = s;
                    brightest_k = k;
                }
                let c = p.rgb[i];
                let lin = [
                    srgb_to_linear(c[0].clamp(0.0, 1.0)),
                    srgb_to_linear(c[1].clamp(0.0, 1.0)),
                    srgb_to_linear(c[2].clamp(0.0, 1.0)),
                ];
                let mut ghost_w = 1.0f32;
                if remove_ghosts && k != ref_idx && ref_reliable {
                    let y_lin = (0.2126 * lin[0] + 0.7152 * lin[1] + 0.0722 * lin[2]) / s;
                    let rel_diff = (y_lin - ref_y_lin).abs() / (ref_y_lin + 0.03);
                    ghost_w = (-rel_diff * rel_diff * 4.0).exp();
                }
                for ch in 0..3 {
                    let w = (hat_weight(c[ch]) * hat_weight(c[ch]) + 1e-4) * ghost_w;
                    sum[ch] += w * (lin[ch] / s);
                    w_sum[ch] += w;
                }
            }

            if max_a <= 0.0 {
                return;
            }
            for ch in 0..3 {
                let val = if w_sum[ch] > 1e-3 {
                    sum[ch] / w_sum[ch]
                } else {
                    // Fallback when all exposures clip at this channel.
                    let dark_v = planes[darkest_k].rgb[i][ch];
                    if dark_v > 0.95 {
                        srgb_to_linear(dark_v.clamp(0.0, 1.0)) / darkest_s
                    } else {
                        srgb_to_linear(planes[brightest_k].rgb[i][ch].clamp(0.0, 1.0)) / brightest_s
                    }
                };
                px[ch] = val.max(0.0) * max_a;
            }
            px[3] = max_a;
        });

    let _ = len;
    Ok(out)
}

/// Mertens, Kautz & Van Reeth (2007) Exposure Fusion via Laplacian pyramid.
fn merge_hdr_exposure_fusion(
    planes: &[Plane],
    evs: &[f32],
    ref_idx: usize,
    remove_ghosts: bool,
    rect: IRect,
) -> EngineResult<ImageBuf> {
    let n = planes.len();
    let w = rect.w as usize;
    let h = rect.h as usize;
    let len = w * h;
    let scales: Vec<f32> = evs.iter().map(|&ev| 2.0f32.powf(ev)).collect();
    let ref_scale = scales[ref_idx];

    let mut union_alpha = vec![0.0f32; len];
    for p in planes {
        for i in 0..len {
            union_alpha[i] = union_alpha[i].max(p.alpha[i]);
        }
    }

    let rgb_layers: Vec<Vec<[f32; 3]>> = planes.iter().map(Plane::extrapolated_rgb).collect();

    let mut weights: Vec<Vec<f32>> = Vec::with_capacity(n);
    for (k, p) in planes.iter().enumerate() {
        let luma: Vec<f32> = p
            .rgb
            .iter()
            .map(|c| 0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2])
            .collect();
        let mut wk = vec![0.0f32; len];
        let sk = scales[k];
        for y in 0..h {
            let ym = y.saturating_sub(1) * w;
            let y0 = y * w;
            let yp = (y + 1).min(h - 1) * w;
            for x in 0..w {
                let i = y0 + x;
                if p.alpha[i] <= 0.5 {
                    continue;
                }
                let xm = x.saturating_sub(1);
                let xp = (x + 1).min(w - 1);
                // 1. Contrast: |Laplacian(luma)|
                let contrast =
                    (4.0 * luma[i] - luma[y0 + xm] - luma[y0 + xp] - luma[ym + x] - luma[yp + x])
                        .abs()
                        + 1e-3;
                // 2. Saturation: RGB standard deviation
                let c = p.rgb[i];
                let mean = (c[0] + c[1] + c[2]) / 3.0;
                let sat = (((c[0] - mean).powi(2) + (c[1] - mean).powi(2) + (c[2] - mean).powi(2))
                    / 3.0)
                    .sqrt()
                    + 1e-3;
                // 3. Well-exposedness: Gaussian centered at 0.5, sigma = 0.2
                let exposed =
                    (-((c[0] - 0.5).powi(2) + (c[1] - 0.5).powi(2) + (c[2] - 0.5).powi(2))
                        / (2.0 * 0.2 * 0.2))
                        .exp();
                let mut weight = contrast * sat * exposed + 1e-6;

                if remove_ghosts && k != ref_idx && planes[ref_idx].alpha[i] > 0.5 {
                    let rc = planes[ref_idx].rgb[i];
                    let ry_s = 0.2126 * rc[0] + 0.7152 * rc[1] + 0.0722 * rc[2];
                    if (0.05..=0.92).contains(&ry_s) {
                        let ref_lin = (0.2126 * srgb_to_linear(rc[0].clamp(0.0, 1.0))
                            + 0.7152 * srgb_to_linear(rc[1].clamp(0.0, 1.0))
                            + 0.0722 * srgb_to_linear(rc[2].clamp(0.0, 1.0)))
                            / ref_scale;
                        let cur_lin = (0.2126 * srgb_to_linear(c[0].clamp(0.0, 1.0))
                            + 0.7152 * srgb_to_linear(c[1].clamp(0.0, 1.0))
                            + 0.0722 * srgb_to_linear(c[2].clamp(0.0, 1.0)))
                            / sk;
                        let rel = (cur_lin - ref_lin).abs() / (ref_lin + 0.03);
                        weight *= (-rel * rel * 4.0).exp();
                    }
                }
                wk[i] = weight;
            }
        }
        weights.push(wk);
    }

    // Normalize weights across layers per pixel.
    for i in 0..len {
        let mut sum = 0.0f32;
        for wk in &weights {
            sum += wk[i];
        }
        if sum > 1e-8 {
            let inv = 1.0 / sum;
            for wk in &mut weights {
                wk[i] *= inv;
            }
        }
    }

    multiband_blend(&rgb_layers, &weights, &union_alpha, rect, 6)
}

/// File ▸ Automate ▸ Merge to HDR: merges bracketed exposures into a 32-bit
/// linear HDR layer or a Mertens exposure-fused layer in one undoable step.
pub fn merge_hdr(
    doc: &mut Document,
    ids: &[LayerId],
    opts: &MergeHdrOptions,
) -> EngineResult<LayerId> {
    if opts.mode == HdrMergeMode::Linear32Bit && matches!(doc.mode(), ImageMode::Indexed(_)) {
        return Err(EngineError::InvalidParameter(
            "32-bit HDR merge requires RGB or Grayscale mode".into(),
        ));
    }
    if !opts.ev_offsets.is_empty() {
        if opts.ev_offsets.len() != ids.len() {
            return Err(EngineError::InvalidParameter(
                "EV offsets count must match the number of selected layers".into(),
            ));
        }
        if opts
            .ev_offsets
            .iter()
            .any(|v| !v.is_finite() || !(-12.0..=12.0).contains(v))
        {
            return Err(EngineError::InvalidParameter(
                "EV offsets must be finite numbers between -12 and +12".into(),
            ));
        }
    }

    let label = match opts.mode {
        HdrMergeMode::Linear32Bit => "Merge to HDR (32-bit)",
        HdrMergeMode::ExposureFusion => "Merge to HDR (Exposure Fusion)",
    };

    doc.transact(label, |d| {
        let active_ids = if opts.auto_align {
            // Try alignment; if images are already identical or lack features, proceed with current positions.
            match align_layers_in_tx(
                d,
                ids,
                &AutoAlignOptions {
                    projection: AlignProjection::Reposition,
                    expand_canvas: true,
                },
            ) {
                Ok(v) => v,
                Err(_) => ids.to_vec(),
            }
        } else {
            ids.to_vec()
        };

        let sources = collect_raster_layers(d, &active_ids)?;
        let layer_ids: Vec<LayerId> = sources.iter().map(|(id, _)| *id).collect();
        let mut union = IRect::EMPTY;
        for (_, b) in &sources {
            union = union.union(&b.rect);
        }
        if union.is_empty() {
            return Err(EngineError::InvalidParameter(
                "selected layers are empty".into(),
            ));
        }
        if (union.w as u64) * (union.h as u64) > MAX_BLEND_PIXELS {
            return Err(EngineError::InvalidParameter(
                "HDR merge region exceeds the 24 MP limit".into(),
            ));
        }

        let planes: Vec<Plane> = sources
            .iter()
            .map(|(_, b)| Plane::from_buf(b, union))
            .collect();

        let (est_ref, est_evs) = estimate_ev_offsets(&planes);
        let (ref_idx, evs) = if opts.ev_offsets.is_empty() {
            (est_ref, est_evs)
        } else {
            let mut order: Vec<usize> = (0..opts.ev_offsets.len()).collect();
            order.sort_by(|&a, &b| opts.ev_offsets[a].total_cmp(&opts.ev_offsets[b]));
            (order[order.len() / 2], opts.ev_offsets.clone())
        };

        let merged = match opts.mode {
            HdrMergeMode::Linear32Bit => {
                d.set_depth(BitDepth::F32)?;
                merge_hdr_linear32(&planes, &evs, ref_idx, opts.remove_ghosts, union)?
            }
            HdrMergeMode::ExposureFusion => {
                merge_hdr_exposure_fusion(&planes, &evs, ref_idx, opts.remove_ghosts, union)?
            }
        };

        let name = match opts.mode {
            HdrMergeMode::Linear32Bit => "HDR Merge (32-bit)",
            HdrMergeMode::ExposureFusion => "HDR Exposure Fusion",
        };
        let top = layer_ids.last().copied();
        let new_id = d.new_raster_layer(name, top)?;
        let mut rc = RasterContent::new(d.depth());
        rc.pixels.write_from(&merged, union, (0, 0));
        if let Some(dst) = d.layer_mut(new_id)?.raster_mut() {
            *dst = rc;
        }
        for id in &layer_ids {
            if let Ok(l) = d.layer_mut(*id) {
                l.visible = false;
            }
        }
        d.mark_all_dirty();
        Ok(new_id)
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn panorama_blend_harmonizes_exposure_without_hard_seam() {
        // Two overlapping halves of a smooth scene: right half is 0.65x darker.
        let mut doc = Document::new("Test", 160, 80, BitDepth::U8).unwrap();
        let (l1, l2) = doc
            .transact("Setup", |d| {
                let a = d.new_raster_layer("Left", None)?;
                let b = d.new_raster_layer("Right", None)?;
                let mut b1 = ImageBuf::new(IRect::new(0, 0, 100, 80))?;
                b1.fill([0.7, 0.6, 0.5, 1.0]);
                let mut b2 = ImageBuf::new(IRect::new(60, 0, 100, 80))?;
                b2.fill([0.7 * 0.65, 0.6 * 0.65, 0.5 * 0.65, 1.0]);
                d.layer_mut(a)?
                    .raster_mut()
                    .unwrap()
                    .pixels
                    .write_from(&b1, b1.rect, (0, 0));
                d.layer_mut(b)?
                    .raster_mut()
                    .unwrap()
                    .pixels
                    .write_from(&b2, b2.rect, (0, 0));
                Ok((a, b))
            })
            .unwrap();

        let out_id = auto_blend_layers(
            &mut doc,
            &[l1, l2],
            &AutoBlendOptions {
                mode: AutoBlendMode::Panorama,
                seamless_tones: true,
            },
        )
        .unwrap();

        assert!(!doc.layer(l1).unwrap().visible);
        assert!(!doc.layer(l2).unwrap().visible);
        assert!(doc.layer(out_id).unwrap().visible);

        // Check there is no harsh jump across the overlap seam (x = 60..100).
        let mut out = ImageBuf::new(IRect::new(0, 0, 160, 80)).unwrap();
        doc.layer(out_id)
            .unwrap()
            .raster()
            .unwrap()
            .pixels
            .read_into(&mut out, (0, 0));
        let mut max_step = 0.0f32;
        for x in 10..150 {
            let p0 = out.get(x, 40);
            let p1 = out.get(x + 1, 40);
            max_step = max_step.max((p0[0] - p1[0]).abs());
        }
        assert!(max_step < 0.02, "visible seam step: {max_step}");

        // Undo restores source visibility and removes merged layer.
        assert!(doc.undo());
        assert!(doc.layer(out_id).is_none());
        assert!(doc.layer(l1).unwrap().visible);
    }

    #[test]
    fn focus_stack_keeps_sharp_half_from_each_plane() {
        let mut doc = Document::new("Test", 120, 80, BitDepth::U8).unwrap();
        let (l1, l2) = doc
            .transact("Setup", |d| {
                let a = d.new_raster_layer("Near", None)?;
                let b = d.new_raster_layer("Far", None)?;
                let mut b1 = ImageBuf::new(IRect::new(0, 0, 120, 80))?;
                let mut b2 = ImageBuf::new(IRect::new(0, 0, 120, 80))?;
                for y in 0..80 {
                    for x in 0..120 {
                        let checker = if ((x / 3) + (y / 3)) % 2 == 0 {
                            0.9
                        } else {
                            0.1
                        };
                        // Layer 1 sharp on left (x < 60), flat on right.
                        let v1 = if x < 60 { checker } else { 0.5 };
                        // Layer 2 flat on left, sharp on right (x >= 60).
                        let v2 = if x >= 60 { checker } else { 0.5 };
                        b1.set(x, y, [v1, v1, v1, 1.0]);
                        b2.set(x, y, [v2, v2, v2, 1.0]);
                    }
                }
                d.layer_mut(a)?
                    .raster_mut()
                    .unwrap()
                    .pixels
                    .write_from(&b1, b1.rect, (0, 0));
                d.layer_mut(b)?
                    .raster_mut()
                    .unwrap()
                    .pixels
                    .write_from(&b2, b2.rect, (0, 0));
                Ok((a, b))
            })
            .unwrap();

        let out_id = auto_blend_layers(
            &mut doc,
            &[l1, l2],
            &AutoBlendOptions {
                mode: AutoBlendMode::Stack,
                seamless_tones: false,
            },
        )
        .unwrap();

        let mut out = ImageBuf::new(IRect::new(0, 0, 120, 80)).unwrap();
        doc.layer(out_id)
            .unwrap()
            .raster()
            .unwrap()
            .pixels
            .read_into(&mut out, (0, 0));

        // Measure contrast (std dev proxy) on both left (x = 10..45) and right (x = 75..110).
        let contrast = |x0: i32, x1: i32| -> f32 {
            let mut sum = 0.0f32;
            let mut cnt = 0;
            for y in 15..65 {
                for x in x0..x1 {
                    sum += (out.get(x, y)[0] - 0.5).abs();
                    cnt += 1;
                }
            }
            sum / cnt as f32
        };
        assert!(contrast(10, 45) > 0.25, "left half lost sharpness");
        assert!(contrast(75, 110) > 0.25, "right half lost sharpness");
    }

    #[test]
    fn merge_hdr_linear32_and_exposure_fusion_recover_dynamic_range() {
        let make_brackets = || {
            let mut doc = Document::new("Test", 96, 64, BitDepth::U8).unwrap();
            let (d0, d1, d2) = doc
                .transact("Setup", |d| {
                    let dark = d.new_raster_layer("-2EV", None)?;
                    let mid = d.new_raster_layer("0EV", None)?;
                    let bright = d.new_raster_layer("+2EV", None)?;
                    let mut b_dark = ImageBuf::new(IRect::new(0, 0, 96, 64))?;
                    let mut b_mid = ImageBuf::new(IRect::new(0, 0, 96, 64))?;
                    let mut b_bright = ImageBuf::new(IRect::new(0, 0, 96, 64))?;
                    let to_srgb = |v: f32| {
                        let c = v.clamp(0.0, 1.0);
                        if c <= 0.0031308 {
                            c * 12.92
                        } else {
                            1.055 * c.powf(1.0 / 2.4) - 0.055
                        }
                    };
                    for y in 0..64 {
                        for x in 0..96 {
                            // Linear scene radiance: dark shadow (0.02..0.06) on left,
                            // midtone (0.25) in center, bright HDR highlight (2.0..3.5) on right.
                            let rad = if x < 32 {
                                0.02 + 0.04 * (((x + y) % 8) as f32 / 7.0)
                            } else if x < 64 {
                                0.25
                            } else {
                                2.0 + 1.5 * (((x + y) % 8) as f32 / 7.0)
                            };
                            let s_dark = to_srgb(rad * 0.25);
                            let s_mid = to_srgb(rad * 1.0);
                            let s_bright = to_srgb(rad * 4.0);
                            b_dark.set(x, y, [s_dark, s_dark, s_dark, 1.0]);
                            b_mid.set(x, y, [s_mid, s_mid, s_mid, 1.0]);
                            b_bright.set(x, y, [s_bright, s_bright, s_bright, 1.0]);
                        }
                    }
                    d.layer_mut(dark)?.raster_mut().unwrap().pixels.write_from(
                        &b_dark,
                        b_dark.rect,
                        (0, 0),
                    );
                    d.layer_mut(mid)?.raster_mut().unwrap().pixels.write_from(
                        &b_mid,
                        b_mid.rect,
                        (0, 0),
                    );
                    d.layer_mut(bright)?
                        .raster_mut()
                        .unwrap()
                        .pixels
                        .write_from(&b_bright, b_bright.rect, (0, 0));
                    Ok((dark, mid, bright))
                })
                .unwrap();
            (doc, vec![d0, d1, d2])
        };

        // 1. 32-bit Linear HDR merge: preserves HDR values > 1.0 and switches doc depth to F32.
        let (mut doc32, ids32) = make_brackets();
        let hdr_id = merge_hdr(
            &mut doc32,
            &ids32,
            &MergeHdrOptions {
                mode: HdrMergeMode::Linear32Bit,
                auto_align: false,
                ev_offsets: vec![-2.0, 0.0, 2.0],
                remove_ghosts: false,
            },
        )
        .unwrap();
        assert_eq!(doc32.depth(), BitDepth::F32);
        let mut buf32 = ImageBuf::new(IRect::new(0, 0, 96, 64)).unwrap();
        doc32
            .layer(hdr_id)
            .unwrap()
            .raster()
            .unwrap()
            .pixels
            .read_into(&mut buf32, (0, 0));
        // Highlight region (x >= 70) must reconstruct radiance well above 1.0!
        let hi = buf32.get(80, 32)[0];
        let lo = buf32.get(16, 32)[0];
        assert!(hi > 1.8, "expected HDR highlight > 1.8, got {hi}");
        assert!(lo < 0.1, "expected HDR shadow < 0.1, got {lo}");

        // Undo restores U8 depth and original layers.
        assert!(doc32.undo());
        assert_eq!(doc32.depth(), BitDepth::U8);

        // 2. Mertens Exposure Fusion: keeps U8 depth and produces well-exposed displayable output.
        let (mut doc_ef, ids_ef) = make_brackets();
        let ef_id = merge_hdr(
            &mut doc_ef,
            &ids_ef,
            &MergeHdrOptions {
                mode: HdrMergeMode::ExposureFusion,
                auto_align: false,
                ev_offsets: Vec::new(),
                remove_ghosts: true,
            },
        )
        .unwrap();
        assert_eq!(doc_ef.depth(), BitDepth::U8);
        let mut buf_ef = ImageBuf::new(IRect::new(0, 0, 96, 64)).unwrap();
        doc_ef
            .layer(ef_id)
            .unwrap()
            .raster()
            .unwrap()
            .pixels
            .read_into(&mut buf_ef, (0, 0));
        // Exposure fusion must keep both shadow detail and non-clipped highlight detail.
        let mut hi_min = 1.0f32;
        let mut hi_max = 0.0f32;
        for x in 72..88 {
            let v = buf_ef.get(x, 32)[0];
            hi_min = hi_min.min(v);
            hi_max = hi_max.max(v);
        }
        assert!(
            hi_max - hi_min > 0.02,
            "highlight detail lost in exposure fusion"
        );
    }

    #[test]
    fn photomerge_aligns_and_blends_panorama_in_one_step() {
        // Textured 220x120 scene split into two overlapping 140x120 frames stacked at (0, 0).
        let mut scene = ImageBuf::new(IRect::new(0, 0, 220, 120)).unwrap();
        for y in 0..120 {
            for x in 0..220 {
                let fx = x as f32 / 220.0;
                let fy = y as f32 / 120.0;
                scene.set(x, y, [0.2 + 0.5 * fx, 0.3 + 0.4 * fy, 0.5 - 0.3 * fx, 1.0]);
            }
        }
        // Deterministic landmarks for feature matching.
        for i in 0..40 {
            let rx = ((i * 37) % 196) + 6;
            let ry = ((i * 53) % 96) + 6;
            let c = if i % 2 == 0 {
                [0.95, 0.15, 0.15, 1.0]
            } else {
                [0.1, 0.2, 0.9, 1.0]
            };
            for y in ry..ry + 12 {
                for x in rx..rx + 12 {
                    scene.set(x, y, c);
                }
            }
        }

        let mut left = ImageBuf::new(IRect::new(0, 0, 140, 120)).unwrap();
        let mut right = ImageBuf::new(IRect::new(0, 0, 140, 120)).unwrap();
        for y in 0..120 {
            for x in 0..140 {
                left.set(x, y, scene.get(x, y));
                let p = scene.get(x + 80, y);
                right.set(x, y, [p[0] * 0.85, p[1] * 0.85, p[2] * 0.85, 1.0]);
            }
        }

        let mut doc = Document::new("Pano", 140, 120, BitDepth::U8).unwrap();
        let (l1, l2) = doc
            .transact("Setup", |d| {
                let a = d.new_raster_layer("Frame 1", None)?;
                let b = d.new_raster_layer("Frame 2", None)?;
                d.layer_mut(a)?
                    .raster_mut()
                    .unwrap()
                    .pixels
                    .write_from(&left, left.rect, (0, 0));
                d.layer_mut(b)?
                    .raster_mut()
                    .unwrap()
                    .pixels
                    .write_from(&right, right.rect, (0, 0));
                Ok((a, b))
            })
            .unwrap();

        let pano = photomerge(
            &mut doc,
            &[l1, l2],
            &PhotomergeOptions {
                projection: AlignProjection::Auto,
                blend: true,
                seamless_tones: true,
            },
        )
        .unwrap();

        let pano_id = pano.expect("panorama layer");
        assert!(
            (doc.width() as i32 - 220).abs() <= 4,
            "width = {}",
            doc.width()
        );
        assert!(doc.layer(pano_id).unwrap().visible);
        assert!(!doc.layer(l1).unwrap().visible);
        assert!(!doc.layer(l2).unwrap().visible);

        // Single undo reverts both alignment, canvas expansion and blended layer.
        assert!(doc.undo());
        assert_eq!((doc.width(), doc.height()), (140, 120));
        assert!(doc.layer(pano_id).is_none());
        assert!(doc.layer(l1).unwrap().visible);
    }
}
