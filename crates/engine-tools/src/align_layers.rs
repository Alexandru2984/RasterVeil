//! Auto-Align Layers: classical feature-based image registration.
//!
//! Aligns two or more raster layers into a common coordinate frame using
//! multi-scale Harris corners, rotation-steered 256-bit rBRIEF descriptors
//! (invariant to monotonic exposure changes), Lowe ratio matching,
//! deterministic RANSAC model estimation (Reposition, Similarity, Perspective,
//! Cylindrical, or Auto), and a maximum-inlier spanning tree pose graph.
//!
//! When feature matching finds too few correspondences (for example, pairs
//! with very low texture or heavy defocus), a coarse-to-fine normalized
//! cross-correlation (NCC) fallback estimates translation.

use crate::perspective_warp::quad_homography;
use crate::region::editable_raster;
use crate::transform::map_bounds;
use engine_core::buffer::ImageBuf;
use engine_core::error::{EngineError, EngineResult};
use engine_core::geom::{Affine, Homography, IRect, Point};
use engine_core::ids::LayerId;
use engine_core::par::{IndexedParallelIterator, ParallelIterator, ParallelSliceMut};
use engine_document::layer::{LayerKind, RasterContent};
use engine_document::{Document, validate_dimensions};
use engine_filters::resample::{Filter, sample};
use serde::{Deserialize, Serialize};

/// Most layers accepted by a single Auto-Align call.
pub const MAX_ALIGN_LAYERS: usize = 24;
/// Largest output canvas area allowed by Auto-Align (pixels).
pub const MAX_ALIGN_PIXELS: u64 = 24_000_000;
/// Maximum analysis image side used for feature extraction.
const MAX_ANALYSIS_DIM: usize = 640;
/// Maximum retained features per layer.
const MAX_KEYPOINTS: usize = 640;

const H_IDENTITY: Homography = Homography {
    m: [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0],
};

/// Matrix product `a * b` (applies `b` first, then `a`).
fn h_mul(a: &Homography, b: &Homography) -> Homography {
    let mut m = [0.0f64; 9];
    for r in 0..3 {
        for c in 0..3 {
            m[r * 3 + c] =
                a.m[r * 3] * b.m[c] + a.m[r * 3 + 1] * b.m[3 + c] + a.m[r * 3 + 2] * b.m[6 + c];
        }
    }
    Homography { m }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AlignProjection {
    #[default]
    Auto,
    Perspective,
    Cylindrical,
    Reposition,
    Similarity,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AutoAlignOptions {
    #[serde(default)]
    pub projection: AlignProjection,
    /// Grow the document canvas to hold all aligned layers.
    #[serde(default = "default_true")]
    pub expand_canvas: bool,
}

impl Default for AutoAlignOptions {
    fn default() -> Self {
        Self {
            projection: AlignProjection::Auto,
            expand_canvas: true,
        }
    }
}

fn default_true() -> bool {
    true
}

/// Deterministic PRNG (SplitMix64) for sampling patterns and RANSAC.
struct Rng(u64);

impl Rng {
    fn new(seed: u64) -> Self {
        Self(seed)
    }
    fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }
    fn next_usize(&mut self, bound: usize) -> usize {
        (self.next_u64() as usize) % bound
    }
    fn next_f32(&mut self) -> f32 {
        ((self.next_u64() >> 40) as f32) / ((1u32 << 24) as f32)
    }
}

/// Grayscale luminance image with opacity mask for feature detection.
struct GrayImage {
    w: usize,
    h: usize,
    /// Grayscale luma in 0..1.
    luma: Vec<f32>,
    /// Valid pixel mask (true where layer alpha > 0.5).
    valid: Vec<bool>,
    /// Origin in source coordinates and pixel-to-source scale.
    origin_x: f64,
    origin_y: f64,
    scale_x: f64,
    scale_y: f64,
}

impl GrayImage {
    fn from_buf(buf: &ImageBuf, max_dim: usize) -> Self {
        let bw = buf.width();
        let bh = buf.height();
        let longest = bw.max(bh).max(1);
        let scale = if longest > max_dim {
            max_dim as f64 / longest as f64
        } else {
            1.0
        };
        let w = ((bw as f64 * scale).round() as usize).max(1);
        let h = ((bh as f64 * scale).round() as usize).max(1);
        let sx = bw as f64 / w as f64;
        let sy = bh as f64 / h as f64;
        let mut luma = vec![0.0f32; w * h];
        let mut valid = vec![false; w * h];
        for y in 0..h {
            let src_y = buf.rect.y as f64 + (y as f64 + 0.5) * sy;
            for x in 0..w {
                let src_x = buf.rect.x as f64 + (x as f64 + 0.5) * sx;
                let p = sample(buf, src_x as f32, src_y as f32, Filter::Bilinear);
                let idx = y * w + x;
                if p[3] > 0.5 {
                    let inv_a = 1.0 / p[3];
                    let r = (p[0] * inv_a).clamp(0.0, 1.0);
                    let g = (p[1] * inv_a).clamp(0.0, 1.0);
                    let b = (p[2] * inv_a).clamp(0.0, 1.0);
                    luma[idx] = 0.2126 * r + 0.7152 * g + 0.0722 * b;
                    valid[idx] = true;
                }
            }
        }
        Self {
            w,
            h,
            luma,
            valid,
            origin_x: buf.rect.x as f64,
            origin_y: buf.rect.y as f64,
            scale_x: sx,
            scale_y: sy,
        }
    }

    fn downsample_half(&self) -> Self {
        let nw = (self.w / 2).max(1);
        let nh = (self.h / 2).max(1);
        let mut luma = vec![0.0f32; nw * nh];
        let mut valid = vec![false; nw * nh];
        for y in 0..nh {
            let y0 = (y * 2).min(self.h - 1);
            let y1 = (y * 2 + 1).min(self.h - 1);
            for x in 0..nw {
                let x0 = (x * 2).min(self.w - 1);
                let x1 = (x * 2 + 1).min(self.w - 1);
                let idxs = [
                    y0 * self.w + x0,
                    y0 * self.w + x1,
                    y1 * self.w + x0,
                    y1 * self.w + x1,
                ];
                let mut sum = 0.0f32;
                let mut cnt = 0u32;
                for &k in &idxs {
                    if self.valid[k] {
                        sum += self.luma[k];
                        cnt += 1;
                    }
                }
                let out = y * nw + x;
                if cnt >= 3 {
                    luma[out] = sum / cnt as f32;
                    valid[out] = true;
                }
            }
        }
        Self {
            w: nw,
            h: nh,
            luma,
            valid,
            origin_x: self.origin_x,
            origin_y: self.origin_y,
            scale_x: self.scale_x * (self.w as f64 / nw as f64),
            scale_y: self.scale_y * (self.h as f64 / nh as f64),
        }
    }

    /// 3×3 box-smoothed luma for noise-resistant BRIEF comparisons.
    fn smoothed(&self) -> Vec<f32> {
        let mut out = vec![0.0f32; self.w * self.h];
        for y in 0..self.h {
            let y0 = y.saturating_sub(1);
            let y1 = (y + 1).min(self.h - 1);
            for x in 0..self.w {
                let x0 = x.saturating_sub(1);
                let x1 = (x + 1).min(self.w - 1);
                let mut sum = 0.0f32;
                let mut cnt = 0.0f32;
                for yy in y0..=y1 {
                    let row = yy * self.w;
                    for xx in x0..=x1 {
                        if self.valid[row + xx] {
                            sum += self.luma[row + xx];
                            cnt += 1.0;
                        }
                    }
                }
                out[y * self.w + x] = if cnt > 0.0 { sum / cnt } else { 0.0 };
            }
        }
        out
    }
}

#[derive(Clone, Copy)]
struct Keypoint {
    /// Document-space coordinates.
    x: f64,
    y: f64,
    /// Corner strength.
    score: f32,
    /// 256-bit rBRIEF descriptor.
    desc: [u64; 4],
}

/// Deterministic 256-pair sampling pattern inside a disk of radius 10.
fn brief_pattern() -> [(f32, f32, f32, f32); 256] {
    let mut rng = Rng::new(0x5241_5354_4552_564c);
    let mut pairs = [(0.0f32, 0.0f32, 0.0f32, 0.0f32); 256];
    let sample_pt = |r: &mut Rng| -> (f32, f32) {
        loop {
            let x = (r.next_f32() * 2.0 - 1.0) * 10.0;
            let y = (r.next_f32() * 2.0 - 1.0) * 10.0;
            if x * x + y * y <= 100.0 {
                return (x, y);
            }
        }
    };
    for slot in &mut pairs {
        let (x0, y0) = sample_pt(&mut rng);
        let (x1, y1) = sample_pt(&mut rng);
        *slot = (x0, y0, x1, y1);
    }
    pairs
}

fn sample_luma_bilinear(data: &[f32], w: usize, h: usize, x: f32, y: f32) -> f32 {
    let x0 = (x.floor() as isize).clamp(0, w as isize - 1) as usize;
    let y0 = (y.floor() as isize).clamp(0, h as isize - 1) as usize;
    let x1 = (x0 + 1).min(w - 1);
    let y1 = (y0 + 1).min(h - 1);
    let fx = (x - x0 as f32).clamp(0.0, 1.0);
    let fy = (y - y0 as f32).clamp(0.0, 1.0);
    let a = data[y0 * w + x0];
    let b = data[y0 * w + x1];
    let c = data[y1 * w + x0];
    let d = data[y1 * w + x1];
    (a * (1.0 - fx) + b * fx) * (1.0 - fy) + (c * (1.0 - fx) + d * fx) * fy
}

fn detect_scale_keypoints(
    gray: &GrayImage,
    pattern: &[(f32, f32, f32, f32); 256],
    rotation_invariant: bool,
    limit: usize,
) -> Vec<Keypoint> {
    let w = gray.w;
    let h = gray.h;
    let margin = 12usize;
    if w <= margin * 2 + 2 || h <= margin * 2 + 2 {
        return Vec::new();
    }

    // Gradients via central differences.
    let mut ixx = vec![0.0f32; w * h];
    let mut ixy = vec![0.0f32; w * h];
    let mut iyy = vec![0.0f32; w * h];
    for y in 1..h - 1 {
        let row = y * w;
        for x in 1..w - 1 {
            let idx = row + x;
            if !gray.valid[idx]
                || !gray.valid[idx - 1]
                || !gray.valid[idx + 1]
                || !gray.valid[idx - w]
                || !gray.valid[idx + w]
            {
                continue;
            }
            let gx = 0.5 * (gray.luma[idx + 1] - gray.luma[idx - 1]);
            let gy = 0.5 * (gray.luma[idx + w] - gray.luma[idx - w]);
            ixx[idx] = gx * gx;
            ixy[idx] = gx * gy;
            iyy[idx] = gy * gy;
        }
    }

    // Separable 5×5 box filter for structure tensor.
    let box5 = |src: &[f32]| -> Vec<f32> {
        let mut tmp = vec![0.0f32; w * h];
        for y in 0..h {
            let row = y * w;
            for x in 2..w - 2 {
                tmp[row + x] = src[row + x - 2]
                    + src[row + x - 1]
                    + src[row + x]
                    + src[row + x + 1]
                    + src[row + x + 2];
            }
        }
        let mut dst = vec![0.0f32; w * h];
        for y in 2..h - 2 {
            for x in 2..w - 2 {
                dst[y * w + x] = tmp[(y - 2) * w + x]
                    + tmp[(y - 1) * w + x]
                    + tmp[y * w + x]
                    + tmp[(y + 1) * w + x]
                    + tmp[(y + 2) * w + x];
            }
        }
        dst
    };
    let sxx = box5(&ixx);
    let sxy = box5(&ixy);
    let syy = box5(&iyy);

    // Noble / Harmonic mean corner response: det / (trace + eps).
    let mut resp = vec![0.0f32; w * h];
    for y in margin..h - margin {
        let row = y * w;
        for x in margin..w - margin {
            let idx = row + x;
            if !gray.valid[idx] {
                continue;
            }
            let tr = sxx[idx] + syy[idx];
            if tr < 1e-4 {
                continue;
            }
            let det = sxx[idx] * syy[idx] - sxy[idx] * sxy[idx];
            if det > 0.0 {
                resp[idx] = det / (tr + 1e-6);
            }
        }
    }

    // 5×5 non-maximum suppression and spatial bucketing (8×8 grid) so features cover the whole frame.
    let mut candidates: Vec<(usize, usize, f32)> = Vec::new();
    for y in margin..h - margin {
        for x in margin..w - margin {
            let v = resp[y * w + x];
            if v <= 1e-5 {
                continue;
            }
            let mut is_max = true;
            'nms: for dy in -2isize..=2 {
                let yy = (y as isize + dy) as usize * w;
                for dx in -2isize..=2 {
                    if dx == 0 && dy == 0 {
                        continue;
                    }
                    let xx = (x as isize + dx) as usize;
                    let nv = resp[yy + xx];
                    if nv > v || (nv == v && (dy < 0 || (dy == 0 && dx < 0))) {
                        is_max = false;
                        break 'nms;
                    }
                }
            }
            if is_max {
                candidates.push((x, y, v));
            }
        }
    }

    candidates.sort_by(|a, b| b.2.total_cmp(&a.2));
    // Spatial bucketing: cap per 8×8 cell before filling leftovers by global score.
    let grid = 8usize;
    let per_cell = (limit / (grid * grid)).max(4);
    let mut cell_counts = vec![0usize; grid * grid];
    let mut selected: Vec<(usize, usize, f32)> = Vec::with_capacity(limit);
    let mut overflow: Vec<(usize, usize, f32)> = Vec::new();
    for c in candidates {
        let gx = (c.0 * grid / w).min(grid - 1);
        let gy = (c.1 * grid / h).min(grid - 1);
        let cell = gy * grid + gx;
        if cell_counts[cell] < per_cell && selected.len() < limit {
            cell_counts[cell] += 1;
            selected.push(c);
        } else {
            overflow.push(c);
        }
    }
    for c in overflow {
        if selected.len() >= limit {
            break;
        }
        selected.push(c);
    }

    let smooth = gray.smoothed();
    let mut out = Vec::with_capacity(selected.len());
    for (x, y, score) in selected {
        // Skip keypoints whose BRIEF disk touches transparent pixels.
        let mut all_valid = true;
        for &(ox, oy) in &[
            (-10isize, 0),
            (10, 0),
            (0, -10),
            (0, 10),
            (-7, -7),
            (7, 7),
            (-7, 7),
            (7, -7),
        ] {
            let xx = (x as isize + ox) as usize;
            let yy = (y as isize + oy) as usize;
            if !gray.valid[yy * w + xx] {
                all_valid = false;
                break;
            }
        }
        if !all_valid {
            continue;
        }

        // Intensity centroid orientation (ORB style) when rotation invariance is needed.
        let (cos_t, sin_t) = if rotation_invariant {
            let mut m10 = 0.0f32;
            let mut m01 = 0.0f32;
            for dy in -6isize..=6 {
                let yy = (y as isize + dy) as usize * w;
                for dx in -6isize..=6 {
                    if dx * dx + dy * dy <= 36 {
                        let v = smooth[yy + (x as isize + dx) as usize];
                        m10 += dx as f32 * v;
                        m01 += dy as f32 * v;
                    }
                }
            }
            let theta = m01.atan2(m10);
            (theta.cos(), theta.sin())
        } else {
            (1.0f32, 0.0f32)
        };

        let mut desc = [0u64; 4];
        let xf = x as f32;
        let yf = y as f32;
        for (bit, &(x0, y0, x1, y1)) in pattern.iter().enumerate() {
            let rx0 = xf + x0 * cos_t - y0 * sin_t;
            let ry0 = yf + x0 * sin_t + y0 * cos_t;
            let rx1 = xf + x1 * cos_t - y1 * sin_t;
            let ry1 = yf + x1 * sin_t + y1 * cos_t;
            let a = sample_luma_bilinear(&smooth, w, h, rx0, ry0);
            let b = sample_luma_bilinear(&smooth, w, h, rx1, ry1);
            if a < b {
                desc[bit / 64] |= 1u64 << (bit % 64);
            }
        }

        // Sub-pixel peak refinement via 1D parabola fit on corner response.
        let mut sx = x as f64 + 0.5;
        let mut sy = y as f64 + 0.5;
        let c = resp[y * w + x];
        let l = resp[y * w + x - 1];
        let r = resp[y * w + x + 1];
        let dx_den = l - 2.0 * c + r;
        if dx_den.abs() > 1e-9 {
            sx += (0.5 * (l - r) / dx_den).clamp(-0.5, 0.5) as f64;
        }
        let u = resp[(y - 1) * w + x];
        let d = resp[(y + 1) * w + x];
        let dy_den = u - 2.0 * c + d;
        if dy_den.abs() > 1e-9 {
            sy += (0.5 * (u - d) / dy_den).clamp(-0.5, 0.5) as f64;
        }

        out.push(Keypoint {
            x: gray.origin_x + sx * gray.scale_x,
            y: gray.origin_y + sy * gray.scale_y,
            score,
            desc,
        });
    }
    out
}

fn extract_keypoints(gray: &GrayImage, rotation_invariant: bool) -> Vec<Keypoint> {
    let pattern = brief_pattern();
    let mut kps =
        detect_scale_keypoints(gray, &pattern, rotation_invariant, (MAX_KEYPOINTS * 2) / 3);
    if gray.w >= 80 && gray.h >= 80 {
        let half = gray.downsample_half();
        let half_kps =
            detect_scale_keypoints(&half, &pattern, rotation_invariant, MAX_KEYPOINTS / 3);
        kps.extend(half_kps);
    }
    kps.sort_by(|a, b| b.score.total_cmp(&a.score));
    kps.truncate(MAX_KEYPOINTS);
    kps
}

#[inline]
fn hamming(a: &[u64; 4], b: &[u64; 4]) -> u32 {
    (a[0] ^ b[0]).count_ones()
        + (a[1] ^ b[1]).count_ones()
        + (a[2] ^ b[2]).count_ones()
        + (a[3] ^ b[3]).count_ones()
}

/// Returns index pairs `(idx_src, idx_dst)` passing Lowe ratio and cross-check.
fn match_keypoints(src: &[Keypoint], dst: &[Keypoint]) -> Vec<(usize, usize)> {
    if src.is_empty() || dst.is_empty() {
        return Vec::new();
    }
    // Forward best + second best.
    let mut fwd: Vec<Option<usize>> = vec![None; src.len()];
    for (i, kp) in src.iter().enumerate() {
        let mut best = u32::MAX;
        let mut second = u32::MAX;
        let mut best_j = 0usize;
        for (j, dp) in dst.iter().enumerate() {
            let d = hamming(&kp.desc, &dp.desc);
            if d < best {
                second = best;
                best = d;
                best_j = j;
            } else if d < second {
                second = d;
            }
        }
        if best <= 68 && (best as f32) < 0.80 * (second as f32) {
            fwd[i] = Some(best_j);
        }
    }
    // Mutual cross-check: keep only pairs where dst's best match is also src.
    let mut bwd_best: Vec<usize> = vec![usize::MAX; dst.len()];
    for (j, dp) in dst.iter().enumerate() {
        let mut best = u32::MAX;
        let mut best_i = usize::MAX;
        for (i, kp) in src.iter().enumerate() {
            let d = hamming(&dp.desc, &kp.desc);
            if d < best {
                best = d;
                best_i = i;
            }
        }
        if best <= 68 {
            bwd_best[j] = best_i;
        }
    }
    let mut out = Vec::new();
    for (i, m) in fwd.into_iter().enumerate() {
        if let Some(j) = m
            && bwd_best[j] == i
        {
            out.push((i, j));
        }
    }
    out
}

/// Validates that a homography is well-conditioned and doesn't flip or explode `bounds`.
fn homography_sane(h: &Homography, bounds: IRect) -> bool {
    if h.m.iter().any(|v| !v.is_finite()) {
        return false;
    }
    let Ok(mapped) = map_bounds(h, bounds) else {
        return false;
    };
    let src_area = (bounds.w as f64) * (bounds.h as f64);
    let dst_area = (mapped.w as f64) * (mapped.h as f64);
    if dst_area < src_area * 0.15 || dst_area > src_area * 9.0 {
        return false;
    }
    // Check orientation preservation at the four corners via Jacobian determinant.
    let cx = bounds.x as f64 + bounds.w as f64 * 0.5;
    let cy = bounds.y as f64 + bounds.h as f64 * 0.5;
    let (Some(p0), Some(px), Some(py)) = (
        h.apply(Point::new(cx, cy)),
        h.apply(Point::new(cx + 1.0, cy)),
        h.apply(Point::new(cx, cy + 1.0)),
    ) else {
        return false;
    };
    let det = (px.x - p0.x) * (py.y - p0.y) - (px.y - p0.y) * (py.x - p0.x);
    (0.1..=10.0).contains(&det)
}

/// Solves a small symmetric positive-definite / normal linear system via Gaussian elimination.
fn solve_linear<const N: usize>(mut a: [[f64; N]; N], mut b: [f64; N]) -> Option<[f64; N]> {
    for col in 0..N {
        let mut pivot = col;
        let mut best = a[col][col].abs();
        for (r, row) in a.iter().enumerate().skip(col + 1) {
            if row[col].abs() > best {
                best = row[col].abs();
                pivot = r;
            }
        }
        if best < 1e-12 {
            return None;
        }
        a.swap(col, pivot);
        b.swap(col, pivot);
        let div = a[col][col];
        for v in &mut a[col][col..N] {
            *v /= div;
        }
        b[col] /= div;
        for r in 0..N {
            if r == col {
                continue;
            }
            let f = a[r][col];
            if f.abs() < 1e-15 {
                continue;
            }
            for c in col..N {
                a[r][c] -= f * a[col][c];
            }
            b[r] -= f * b[col];
        }
    }
    if b.iter().any(|v| !v.is_finite()) {
        return None;
    }
    Some(b)
}

/// Hartley-normalized least-squares homography over `pairs` (`src -> dst`).
fn fit_homography_dlt(pairs: &[([f64; 2], [f64; 2])]) -> Option<Homography> {
    if pairs.len() < 4 {
        return None;
    }
    let normalize = |is_dst: bool| -> (f64, f64, f64) {
        let n = pairs.len() as f64;
        let (mut mx, mut my) = (0.0, 0.0);
        for &(s, d) in pairs {
            let p = if is_dst { d } else { s };
            mx += p[0];
            my += p[1];
        }
        mx /= n;
        my /= n;
        let mut md = 0.0;
        for &(s, d) in pairs {
            let p = if is_dst { d } else { s };
            md += (p[0] - mx).hypot(p[1] - my);
        }
        md = (md / n).max(1e-6);
        (mx, my, std::f64::consts::SQRT_2 / md)
    };
    let (sx, sy, ss) = normalize(false);
    let (dx, dy, ds) = normalize(true);

    let mut ata = [[0.0f64; 8]; 8];
    let mut atb = [0.0f64; 8];
    for &(s, d) in pairs {
        let x = (s[0] - sx) * ss;
        let y = (s[1] - sy) * ss;
        let u = (d[0] - dx) * ds;
        let v = (d[1] - dy) * ds;
        let r1 = [x, y, 1.0, 0.0, 0.0, 0.0, -u * x, -u * y];
        let r2 = [0.0, 0.0, 0.0, x, y, 1.0, -v * x, -v * y];
        for i in 0..8 {
            atb[i] += r1[i] * u + r2[i] * v;
            for j in 0..8 {
                ata[i][j] += r1[i] * r1[j] + r2[i] * r2[j];
            }
        }
    }
    let h = solve_linear(ata, atb)?;
    let h_norm = Homography {
        m: [h[0], h[1], h[2], h[3], h[4], h[5], h[6], h[7], 1.0],
    };
    let t_src = Homography::from_affine(&Affine {
        a: ss,
        b: 0.0,
        c: 0.0,
        d: ss,
        e: -sx * ss,
        f: -sy * ss,
    });
    let t_dst_inv = Homography::from_affine(&Affine {
        a: 1.0 / ds,
        b: 0.0,
        c: 0.0,
        d: 1.0 / ds,
        e: dx,
        f: dy,
    });
    let mut full = h_mul(&t_dst_inv, &h_mul(&h_norm, &t_src));
    if full.m[8].abs() > 1e-12 {
        let inv = 1.0 / full.m[8];
        for v in &mut full.m {
            *v *= inv;
        }
    }
    Some(full)
}

/// Least-squares similarity `[a, -b, tx; b, a, ty]` over `pairs`.
fn fit_similarity(pairs: &[([f64; 2], [f64; 2])]) -> Option<Homography> {
    if pairs.len() < 2 {
        return None;
    }
    let mut ata = [[0.0f64; 4]; 4];
    let mut atb = [0.0f64; 4];
    for &(s, d) in pairs {
        let (x, y) = (s[0], s[1]);
        let r1 = [x, -y, 1.0, 0.0];
        let r2 = [y, x, 0.0, 1.0];
        for i in 0..4 {
            atb[i] += r1[i] * d[0] + r2[i] * d[1];
            for j in 0..4 {
                ata[i][j] += r1[i] * r1[j] + r2[i] * r2[j];
            }
        }
    }
    let p = solve_linear(ata, atb)?;
    let scale2 = p[0] * p[0] + p[1] * p[1];
    if !(0.25..=4.0).contains(&scale2) {
        return None;
    }
    Some(Homography::from_affine(&Affine {
        a: p[0],
        b: p[1],
        c: -p[1],
        d: p[0],
        e: p[2],
        f: p[3],
    }))
}

#[derive(Clone)]
struct PairMatch {
    h: Homography,
    inliers: usize,
    mean_error: f64,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum FitModel {
    Translation,
    Similarity,
    Perspective,
}

fn ransac_fit(
    src: &[Keypoint],
    dst: &[Keypoint],
    matches: &[(usize, usize)],
    model: FitModel,
    src_bounds: IRect,
) -> Option<PairMatch> {
    let min_samples = match model {
        FitModel::Translation => 1,
        FitModel::Similarity => 2,
        FitModel::Perspective => 4,
    };
    let min_inliers = match model {
        FitModel::Translation => 4,
        FitModel::Similarity => 5,
        FitModel::Perspective => 6,
    };
    if matches.len() < min_inliers {
        return None;
    }
    let pairs: Vec<([f64; 2], [f64; 2])> = matches
        .iter()
        .map(|&(i, j)| ([src[i].x, src[i].y], [dst[j].x, dst[j].y]))
        .collect();
    let thresh = (src_bounds.w.max(src_bounds.h) as f64 * 0.008).clamp(2.5, 6.0);
    let thresh2 = thresh * thresh;
    let iters = match model {
        FitModel::Translation => matches.len().min(200),
        FitModel::Similarity => 400,
        FitModel::Perspective => 900,
    };

    let mut rng = Rng::new(0x414c_4947_4e5f_524e ^ (matches.len() as u64));
    let mut best_inliers: Vec<usize> = Vec::new();
    let mut best_err = f64::MAX;

    for iter in 0..iters {
        let cand = match model {
            FitModel::Translation => {
                let idx = if iters == matches.len() {
                    iter
                } else {
                    rng.next_usize(pairs.len())
                };
                let (s, d) = pairs[idx];
                Some(Homography::from_affine(&Affine::translate(
                    d[0] - s[0],
                    d[1] - s[1],
                )))
            }
            FitModel::Similarity => {
                let i0 = rng.next_usize(pairs.len());
                let mut i1 = rng.next_usize(pairs.len());
                if i1 == i0 {
                    i1 = (i0 + 1) % pairs.len();
                }
                fit_similarity(&[pairs[i0], pairs[i1]])
            }
            FitModel::Perspective => {
                let mut idx = [0usize; 4];
                let mut ok = true;
                for k in 0..4 {
                    for _ in 0..16 {
                        let pick = rng.next_usize(pairs.len());
                        if !idx[..k].contains(&pick) {
                            idx[k] = pick;
                            break;
                        }
                    }
                    if idx[..k].contains(&idx[k]) {
                        ok = false;
                        break;
                    }
                }
                if !ok {
                    continue;
                }
                let s4 = [
                    pairs[idx[0]].0,
                    pairs[idx[1]].0,
                    pairs[idx[2]].0,
                    pairs[idx[3]].0,
                ];
                let d4 = [
                    pairs[idx[0]].1,
                    pairs[idx[1]].1,
                    pairs[idx[2]].1,
                    pairs[idx[3]].1,
                ];
                quad_homography(s4, d4).ok()
            }
        };
        let Some(h) = cand else { continue };
        if !homography_sane(&h, src_bounds) {
            continue;
        }
        let mut inl = Vec::new();
        let mut err_sum = 0.0;
        for (k, &(s, d)) in pairs.iter().enumerate() {
            let Some(q) = h.apply(Point::new(s[0], s[1])) else {
                continue;
            };
            let e2 = (q.x - d[0]).powi(2) + (q.y - d[1]).powi(2);
            if e2 <= thresh2 {
                inl.push(k);
                err_sum += e2.sqrt();
            }
        }
        if inl.len() > best_inliers.len()
            || (inl.len() == best_inliers.len() && !inl.is_empty() && err_sum < best_err)
        {
            best_inliers = inl;
            best_err = err_sum;
        }
    }

    if best_inliers.len() < min_inliers.max(min_samples) {
        return None;
    }

    // Refine model over all inliers.
    let inl_pairs: Vec<([f64; 2], [f64; 2])> = best_inliers.iter().map(|&k| pairs[k]).collect();
    let refined = match model {
        FitModel::Translation => {
            let n = inl_pairs.len() as f64;
            let dx = inl_pairs.iter().map(|(s, d)| d[0] - s[0]).sum::<f64>() / n;
            let dy = inl_pairs.iter().map(|(s, d)| d[1] - s[1]).sum::<f64>() / n;
            Some(Homography::from_affine(&Affine::translate(dx, dy)))
        }
        FitModel::Similarity => fit_similarity(&inl_pairs),
        FitModel::Perspective => fit_homography_dlt(&inl_pairs),
    }?;
    if !homography_sane(&refined, src_bounds) {
        return None;
    }

    let mut final_inliers = 0usize;
    let mut final_err = 0.0;
    for &(s, d) in &pairs {
        if let Some(q) = refined.apply(Point::new(s[0], s[1])) {
            let e = (q.x - d[0]).hypot(q.y - d[1]);
            if e <= thresh {
                final_inliers += 1;
                final_err += e;
            }
        }
    }
    if final_inliers < min_inliers {
        return None;
    }
    Some(PairMatch {
        h: refined,
        inliers: final_inliers,
        mean_error: final_err / final_inliers as f64,
    })
}

/// Coarse-to-fine Normalized Cross-Correlation fallback for pure translations
/// when images have too few sharp corners (e.g. heavily blurred focus stack layers).
fn ncc_translation_fallback(src: &ImageBuf, dst: &ImageBuf) -> Option<PairMatch> {
    let gs = GrayImage::from_buf(src, 96);
    let gd = GrayImage::from_buf(dst, 96);
    if gs.w < 16 || gs.h < 16 || gd.w < 16 || gd.h < 16 {
        return None;
    }
    // Search translations up to 65% of image dimensions at coarse scale.
    let max_dx = ((gs.w.max(gd.w) * 65) / 100) as isize;
    let max_dy = ((gs.h.max(gd.h) * 65) / 100) as isize;
    let min_overlap = (gs.w * gs.h).min(gd.w * gd.h) / 6;

    let eval_ncc = |a: &GrayImage, b: &GrayImage, dx: isize, dy: isize, min_ov: usize| -> f64 {
        let x0 = 0isize.max(-dx);
        let y0 = 0isize.max(-dy);
        let x1 = (a.w as isize).min(b.w as isize - dx);
        let y1 = (a.h as isize).min(b.h as isize - dy);
        if x1 <= x0 || y1 <= y0 {
            return -1.0;
        }
        let mut sum_a = 0.0f64;
        let mut sum_b = 0.0f64;
        let mut cnt = 0usize;
        for y in y0..y1 {
            let ra = y as usize * a.w;
            let rb = (y + dy) as usize * b.w;
            for x in x0..x1 {
                let ia = ra + x as usize;
                let ib = rb + (x + dx) as usize;
                if a.valid[ia] && b.valid[ib] {
                    sum_a += a.luma[ia] as f64;
                    sum_b += b.luma[ib] as f64;
                    cnt += 1;
                }
            }
        }
        if cnt < min_ov {
            return -1.0;
        }
        let ma = sum_a / cnt as f64;
        let mb = sum_b / cnt as f64;
        let mut num = 0.0f64;
        let mut va = 0.0f64;
        let mut vb = 0.0f64;
        for y in y0..y1 {
            let ra = y as usize * a.w;
            let rb = (y + dy) as usize * b.w;
            for x in x0..x1 {
                let ia = ra + x as usize;
                let ib = rb + (x + dx) as usize;
                if a.valid[ia] && b.valid[ib] {
                    let da = a.luma[ia] as f64 - ma;
                    let db = b.luma[ib] as f64 - mb;
                    num += da * db;
                    va += da * da;
                    vb += db * db;
                }
            }
        }
        let den = (va * vb).sqrt();
        if den < 1e-6 { -1.0 } else { num / den }
    };

    let mut best_score = 0.55f64;
    let mut best_dx = 0isize;
    let mut best_dy = 0isize;
    for dy in (-max_dy..=max_dy).step_by(2) {
        for dx in (-max_dx..=max_dx).step_by(2) {
            let s = eval_ncc(&gs, &gd, dx, dy, min_overlap);
            if s > best_score {
                best_score = s;
                best_dx = dx;
                best_dy = dy;
            }
        }
    }
    if best_score <= 0.55 {
        return None;
    }
    // Fine 1-pixel neighborhood search at coarse scale.
    let (cdx, cdy) = (best_dx, best_dy);
    for dy in (cdy - 2)..=(cdy + 2) {
        for dx in (cdx - 2)..=(cdx + 2) {
            let s = eval_ncc(&gs, &gd, dx, dy, min_overlap);
            if s > best_score {
                best_score = s;
                best_dx = dx;
                best_dy = dy;
            }
        }
    }

    // Refine at higher resolution (up to 320 px).
    let fs = GrayImage::from_buf(src, 320);
    let fd = GrayImage::from_buf(dst, 320);
    let rx = fs.w as f64 / gs.w as f64;
    let ry = fs.h as f64 / gs.h as f64;
    let fdx0 = (best_dx as f64 * rx).round() as isize;
    let fdy0 = (best_dy as f64 * ry).round() as isize;
    let fine_ov = (fs.w * fs.h).min(fd.w * fd.h) / 8;
    let mut fbest = -1.0f64;
    let mut fdx = fdx0;
    let mut fdy = fdy0;
    for dy in (fdy0 - 4)..=(fdy0 + 4) {
        for dx in (fdx0 - 4)..=(fdx0 + 4) {
            let s = eval_ncc(&fs, &fd, dx, dy, fine_ov);
            if s > fbest {
                fbest = s;
                fdx = dx;
                fdy = dy;
            }
        }
    }
    if fbest < 0.55 {
        return None;
    }

    // Convert analysis shift to document translation: dst_origin + fdx * fd.scale - src_origin.
    let shift_x = fd.origin_x - fs.origin_x + fdx as f64 * fd.scale_x;
    let shift_y = fd.origin_y - fs.origin_y + fdy as f64 * fd.scale_y;
    Some(PairMatch {
        h: Homography::from_affine(&Affine::translate(shift_x, shift_y)),
        inliers: (fbest * 20.0).round() as usize,
        mean_error: (1.0 - fbest) * 5.0,
    })
}

/// Projects a raster buffer onto a cylinder of focal length `f` around its center.
fn project_cylindrical(buf: &ImageBuf) -> EngineResult<ImageBuf> {
    let w = buf.width();
    let h = buf.height();
    let f = 0.85 * (w.max(h) as f64);
    let cx = buf.rect.x as f64 + w as f64 * 0.5;
    let cy = buf.rect.y as f64 + h as f64 * 0.5;
    let half_w = w as f64 * 0.5;
    let half_h = h as f64 * 0.5;

    let max_u = (f * half_w.atan2(f)).ceil() as i32;
    let max_v = half_h.ceil() as i32;
    let out_rect = IRect::new(
        (cx - max_u as f64).floor() as i32,
        (cy - max_v as f64).floor() as i32,
        (max_u * 2).max(1),
        (max_v * 2).max(1),
    );
    let mut out = ImageBuf::new(out_rect)?;
    let ow = out.width();
    out.data
        .par_chunks_exact_mut(ow * 4)
        .enumerate()
        .for_each(|(row_idx, row)| {
            let oy = out_rect.y + row_idx as i32;
            let dy = (oy as f64 + 0.5) - cy;
            for col in 0..ow {
                let ox = out_rect.x + col as i32;
                let theta = ((ox as f64 + 0.5) - cx) / f;
                if theta.abs() >= 1.35 {
                    continue;
                }
                let cos_t = theta.cos();
                let sx = cx + f * theta.tan();
                let sy = cy + dy / cos_t;
                if sx >= buf.rect.x as f64
                    && sx < buf.rect.right() as f64
                    && sy >= buf.rect.y as f64
                    && sy < buf.rect.bottom() as f64
                {
                    let px = sample(buf, sx as f32, sy as f32, Filter::Bicubic);
                    row[col * 4..col * 4 + 4].copy_from_slice(&px);
                }
            }
        });
    Ok(out)
}

/// Composes global layer-to-reference transforms via a maximum-inlier spanning tree.
fn solve_pose_graph(
    n: usize,
    edges: &[Vec<Option<PairMatch>>],
) -> EngineResult<(usize, Vec<Option<Homography>>)> {
    // Choose reference layer with highest total inlier weight (tie-breaker: middle layer).
    let mid = n / 2;
    let mut best_ref = mid;
    let mut best_weight = 0usize;
    for (i, row) in edges.iter().enumerate() {
        let weight: usize = row
            .iter()
            .filter_map(|e| e.as_ref().map(|m| m.inliers))
            .sum();
        if weight > best_weight
            || (weight == best_weight && i.abs_diff(mid) < best_ref.abs_diff(mid))
        {
            best_weight = weight;
            best_ref = i;
        }
    }
    if best_weight == 0 {
        return Err(EngineError::InvalidParameter(
            "could not find enough matching features to align the layers".into(),
        ));
    }

    let mut poses: Vec<Option<Homography>> = vec![None; n];
    poses[best_ref] = Some(H_IDENTITY);

    // Prim's maximum-spanning-tree expansion from `best_ref`.
    loop {
        let mut best_edge: Option<(usize, usize, usize, Homography)> = None;
        for u in 0..n {
            if poses[u].is_none() {
                continue;
            }
            for v in 0..n {
                if poses[v].is_some() {
                    continue;
                }
                // Edge v -> u maps layer v into layer u's coordinates.
                if let Some(m) = &edges[v][u]
                    && best_edge.as_ref().is_none_or(|b| m.inliers > b.2)
                {
                    best_edge = Some((u, v, m.inliers, m.h));
                }
            }
        }
        let Some((u, v, _, h_v_to_u)) = best_edge else {
            break;
        };
        let h_u_to_ref = poses[u].unwrap_or(H_IDENTITY);
        poses[v] = Some(h_mul(&h_u_to_ref, &h_v_to_u));
    }

    Ok((best_ref, poses))
}

fn build_edges(
    buffers: &[ImageBuf],
    model: FitModel,
    rotation_invariant: bool,
) -> Vec<Vec<Option<PairMatch>>> {
    let n = buffers.len();
    let grays: Vec<GrayImage> = buffers
        .iter()
        .map(|b| GrayImage::from_buf(b, MAX_ANALYSIS_DIM))
        .collect();
    let kps: Vec<Vec<Keypoint>> = grays
        .iter()
        .map(|g| extract_keypoints(g, rotation_invariant))
        .collect();

    let mut edges: Vec<Vec<Option<PairMatch>>> = vec![vec![None; n]; n];
    for i in 0..n {
        for j in (i + 1)..n {
            let matches = match_keypoints(&kps[i], &kps[j]);
            let mut fit = ransac_fit(&kps[i], &kps[j], &matches, model, buffers[i].rect);
            if fit.is_none() && model != FitModel::Perspective {
                fit = ncc_translation_fallback(&buffers[i], &buffers[j]);
            }
            if let Some(m) = fit {
                if let Some(inv) = m.h.invert() {
                    edges[j][i] = Some(PairMatch {
                        h: inv,
                        inliers: m.inliers,
                        mean_error: m.mean_error,
                    });
                }
                edges[i][j] = Some(m);
            }
        }
    }
    edges
}

fn warp_buffer(src: &ImageBuf, h: &Homography, out_rect: IRect) -> EngineResult<ImageBuf> {
    let inv = h
        .invert()
        .ok_or_else(|| EngineError::InvalidParameter("singular alignment transform".into()))?;
    let mut out = ImageBuf::new(out_rect)?;
    let ow = out.width();
    out.data
        .par_chunks_exact_mut(ow * 4)
        .enumerate()
        .for_each(|(row_idx, row)| {
            let oy = out_rect.y + row_idx as i32;
            for col in 0..ow {
                let ox = out_rect.x + col as i32;
                let Some(sp) = inv.apply(Point::new(ox as f64 + 0.5, oy as f64 + 0.5)) else {
                    continue;
                };
                if sp.x >= src.rect.x as f64
                    && sp.x < src.rect.right() as f64
                    && sp.y >= src.rect.y as f64
                    && sp.y < src.rect.bottom() as f64
                {
                    let px = sample(src, sp.x as f32, sp.y as f32, Filter::Bicubic);
                    row[col * 4..col * 4 + 4].copy_from_slice(&px);
                }
            }
        });
    Ok(out)
}

/// Validates and reads source buffers for alignment/blending commands.
pub(crate) fn collect_raster_layers(
    doc: &Document,
    ids: &[LayerId],
) -> EngineResult<Vec<(LayerId, ImageBuf)>> {
    if ids.len() < 2 {
        return Err(EngineError::InvalidParameter(
            "select at least two raster layers".into(),
        ));
    }
    if ids.len() > MAX_ALIGN_LAYERS {
        return Err(EngineError::InvalidParameter(format!(
            "at most {MAX_ALIGN_LAYERS} layers can be aligned or blended at once"
        )));
    }
    let mut seen = Vec::with_capacity(ids.len());
    let mut out = Vec::with_capacity(ids.len());
    for &id in ids {
        if seen.contains(&id) {
            continue;
        }
        seen.push(id);
        editable_raster(doc, id)?;
        let rc = doc
            .layer(id)
            .and_then(|l| l.raster())
            .ok_or(EngineError::LayerNotFound(id.0))?;
        let bounds = rc
            .pixels
            .content_bounds()
            .translate(rc.offset.0, rc.offset.1);
        if bounds.is_empty() {
            return Err(EngineError::InvalidParameter(
                "one of the selected layers is empty".into(),
            ));
        }
        let mut buf = ImageBuf::new(bounds)?;
        rc.pixels.read_into(&mut buf, rc.offset);
        out.push((id, buf));
    }
    if out.len() < 2 {
        return Err(EngineError::InvalidParameter(
            "select at least two distinct raster layers".into(),
        ));
    }
    Ok(out)
}

/// Core alignment routine intended to run inside an open transaction.
pub(crate) fn align_layers_in_tx(
    doc: &mut Document,
    ids: &[LayerId],
    opts: &AutoAlignOptions,
) -> EngineResult<Vec<LayerId>> {
    let sources = collect_raster_layers(doc, ids)?;
    let layer_ids: Vec<LayerId> = sources.iter().map(|(id, _)| *id).collect();
    let raw_bufs: Vec<ImageBuf> = sources.into_iter().map(|(_, b)| b).collect();

    // Decide projection & solve pose graph.
    let (work_bufs, poses) = match opts.projection {
        AlignProjection::Reposition => {
            let edges = build_edges(&raw_bufs, FitModel::Translation, false);
            let (_, poses) = solve_pose_graph(raw_bufs.len(), &edges)?;
            (raw_bufs, poses)
        }
        AlignProjection::Similarity => {
            let edges = build_edges(&raw_bufs, FitModel::Similarity, true);
            let (_, poses) = solve_pose_graph(raw_bufs.len(), &edges)?;
            (raw_bufs, poses)
        }
        AlignProjection::Perspective => {
            let edges = build_edges(&raw_bufs, FitModel::Perspective, true);
            let (_, poses) = solve_pose_graph(raw_bufs.len(), &edges)?;
            (raw_bufs, poses)
        }
        AlignProjection::Cylindrical => {
            let cyl: Vec<ImageBuf> = raw_bufs
                .iter()
                .map(project_cylindrical)
                .collect::<EngineResult<_>>()?;
            let edges = build_edges(&cyl, FitModel::Translation, false);
            let (_, poses) = solve_pose_graph(cyl.len(), &edges)?;
            (cyl, poses)
        }
        AlignProjection::Auto => {
            // Try perspective first; fall back to cylindrical if perspective is wide/distorted,
            // or translation if perspective fails.
            let p_edges = build_edges(&raw_bufs, FitModel::Perspective, true);
            let persp_ok =
                solve_pose_graph(raw_bufs.len(), &p_edges)
                    .ok()
                    .and_then(|(r, poses)| {
                        let ref_w = raw_bufs[r].rect.w.max(1) as f64;
                        let mut u = IRect::EMPTY;
                        let mut aligned_count = 0usize;
                        for (b, pose) in raw_bufs.iter().zip(poses.iter()) {
                            if let Some(h) = pose {
                                let mb = map_bounds(h, b.rect).ok()?;
                                // Reject perspective if any single frame stretches > 2.2x its width.
                                if mb.w as f64 > b.rect.w as f64 * 2.2
                                    || mb.h as f64 > b.rect.h as f64 * 2.2
                                {
                                    return None;
                                }
                                u = u.union(&mb);
                                aligned_count += 1;
                            }
                        }
                        // Wide panoramas (> 2.2x reference width with 3+ frames) look better on a cylinder.
                        if raw_bufs.len() >= 3 && u.w as f64 > ref_w * 2.2 {
                            return None;
                        }
                        (aligned_count >= 2).then_some(poses)
                    });

            if let Some(poses) = persp_ok {
                (raw_bufs, poses)
            } else {
                // Try cylindrical for wide panoramas; fall back to pure translation.
                let cyl: Vec<ImageBuf> = raw_bufs
                    .iter()
                    .map(project_cylindrical)
                    .collect::<EngineResult<_>>()?;
                let c_edges = build_edges(&cyl, FitModel::Translation, false);
                if let Ok((_, poses)) = solve_pose_graph(cyl.len(), &c_edges) {
                    (cyl, poses)
                } else {
                    let t_edges = build_edges(&raw_bufs, FitModel::Translation, false);
                    let (_, poses) = solve_pose_graph(raw_bufs.len(), &t_edges)?;
                    (raw_bufs, poses)
                }
            }
        }
    };

    // Compute mapped bounds for every aligned layer.
    let mut mapped_rects = Vec::with_capacity(work_bufs.len());
    let mut union = IRect::EMPTY;
    for (buf, pose) in work_bufs.iter().zip(poses.iter()) {
        let h = pose.unwrap_or(H_IDENTITY);
        let r = map_bounds(&h, buf.rect)?;
        mapped_rects.push((h, r));
        union = union.union(&r);
    }
    if union.is_empty() {
        return Err(EngineError::InvalidParameter(
            "aligned bounds are empty".into(),
        ));
    }

    let shift_x = if opts.expand_canvas { -union.x } else { 0 };
    let shift_y = if opts.expand_canvas { -union.y } else { 0 };
    let new_w = if opts.expand_canvas {
        union.w as u32
    } else {
        doc.width()
    };
    let new_h = if opts.expand_canvas {
        union.h as u32
    } else {
        doc.height()
    };
    if (new_w as u64) * (new_h as u64) > MAX_ALIGN_PIXELS {
        return Err(EngineError::InvalidParameter(
            "aligned canvas exceeds the 24 MP limit".into(),
        ));
    }
    validate_dimensions(new_w, new_h)?;

    let shift = Homography::from_affine(&Affine::translate(shift_x as f64, shift_y as f64));
    let depth = doc.depth();

    // Shift non-participating layers if canvas origin moved so their positions stay consistent.
    if opts.expand_canvas && (shift_x != 0 || shift_y != 0) {
        let all_ids = doc.all_ids_bottom_up();
        for id in all_ids {
            if layer_ids.contains(&id) {
                continue;
            }
            if let Ok(l) = doc.layer_mut(id)
                && let LayerKind::Raster(r) = &mut l.kind
            {
                r.offset.0 += shift_x;
                r.offset.1 += shift_y;
            }
        }
    }

    for ((&id, buf), (h, raw_rect)) in layer_ids.iter().zip(work_bufs.iter()).zip(mapped_rects) {
        let total_h = h_mul(&shift, &h);
        let dst_rect = raw_rect.translate(shift_x, shift_y);
        let warped = warp_buffer(buf, &total_h, dst_rect)?;
        let mut fresh = RasterContent::new(depth);
        fresh.pixels.write_from(&warped, dst_rect, (0, 0));
        if let Some(rc) = doc.layer_mut(id)?.raster_mut() {
            *rc = fresh;
        }
        doc.mark_dirty(dst_rect);
    }

    if opts.expand_canvas && (new_w != doc.width() || new_h != doc.height()) {
        doc.set_canvas_size(new_w, new_h)?;
    }
    doc.mark_all_dirty();
    Ok(layer_ids)
}

/// Edit ▸ Auto-Align Layers: aligns `ids` in one undoable transaction.
pub fn auto_align_layers(
    doc: &mut Document,
    ids: &[LayerId],
    opts: &AutoAlignOptions,
) -> EngineResult<Vec<LayerId>> {
    doc.transact("Auto-Align Layers", |d| align_layers_in_tx(d, ids, opts))
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use engine_core::pixel::BitDepth;

    /// Generates a rich multi-frequency textured scene (deterministic) so Harris corners exist everywhere.
    fn synthetic_scene(w: i32, h: i32) -> ImageBuf {
        let mut buf = ImageBuf::new(IRect::new(0, 0, w, h)).unwrap();
        let mut rng = Rng::new(0x1234_5678_9abc_def0);
        // Paint high-contrast geometric shapes + checker patches.
        for y in 0..h {
            for x in 0..w {
                let fx = x as f32 / w as f32;
                let fy = y as f32 / h as f32;
                let base_r = 0.25 + 0.35 * fx;
                let base_g = 0.25 + 0.35 * fy;
                let base_b = 0.35 + 0.25 * (1.0 - fx);
                buf.set(x, y, [base_r, base_g, base_b, 1.0]);
            }
        }
        for _ in 0..70 {
            let rx = rng.next_usize((w - 16).max(1) as usize) as i32;
            let ry = rng.next_usize((h - 16).max(1) as usize) as i32;
            let rw = 6 + rng.next_usize(18) as i32;
            let rh = 6 + rng.next_usize(18) as i32;
            let col = [rng.next_f32(), rng.next_f32(), rng.next_f32(), 1.0];
            for y in ry..(ry + rh).min(h) {
                for x in rx..(rx + rw).min(w) {
                    buf.set(x, y, col);
                }
            }
        }
        buf
    }

    fn crop_and_place(scene: &ImageBuf, rect: IRect, place_at: (i32, i32)) -> ImageBuf {
        let mut out = ImageBuf::new(IRect::new(place_at.0, place_at.1, rect.w, rect.h)).unwrap();
        for y in 0..rect.h {
            for x in 0..rect.w {
                out.set(
                    place_at.0 + x,
                    place_at.1 + y,
                    scene.get(rect.x + x, rect.y + y),
                );
            }
        }
        out
    }

    #[test]
    fn reposition_recovers_translation_and_expands_canvas() {
        let scene = synthetic_scene(240, 140);
        // Two overlapping 160x140 tiles taken from x=0..160 and x=80..240, both stacked at (0, 0).
        let left = crop_and_place(&scene, IRect::new(0, 0, 160, 140), (0, 0));
        let right = crop_and_place(&scene, IRect::new(80, 0, 160, 140), (0, 0));

        let mut doc = Document::new("Test", 160, 140, BitDepth::U8).unwrap();
        let (l1, l2) = doc
            .transact("Setup", |d| {
                let a = d.new_raster_layer("Left", None)?;
                let b = d.new_raster_layer("Right", None)?;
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

        auto_align_layers(
            &mut doc,
            &[l1, l2],
            &AutoAlignOptions {
                projection: AlignProjection::Reposition,
                expand_canvas: true,
            },
        )
        .unwrap();

        // Expanded canvas width should recover ~240 px (within 2 px).
        assert!(
            (doc.width() as i32 - 240).abs() <= 2,
            "width = {}",
            doc.width()
        );
        assert!(
            (doc.height() as i32 - 140).abs() <= 2,
            "height = {}",
            doc.height()
        );

        // Overlapping region pixels should agree closely.
        let b1 = doc
            .layer(l1)
            .unwrap()
            .raster()
            .unwrap()
            .pixels
            .content_bounds();
        let b2 = doc
            .layer(l2)
            .unwrap()
            .raster()
            .unwrap()
            .pixels
            .content_bounds();
        let ov = b1.intersect(&b2);
        assert!(ov.w >= 70, "overlap = {ov:?}");
        let mut i1 = ImageBuf::new(ov).unwrap();
        let mut i2 = ImageBuf::new(ov).unwrap();
        doc.layer(l1)
            .unwrap()
            .raster()
            .unwrap()
            .pixels
            .read_into(&mut i1, (0, 0));
        doc.layer(l2)
            .unwrap()
            .raster()
            .unwrap()
            .pixels
            .read_into(&mut i2, (0, 0));
        let mut diff = 0.0f64;
        for (a, b) in i1.data.chunks_exact(4).zip(i2.data.chunks_exact(4)) {
            diff += ((a[0] - b[0]).abs() + (a[1] - b[1]).abs() + (a[2] - b[2]).abs()) as f64;
        }
        let mean = diff / (3.0 * (ov.w * ov.h) as f64);
        assert!(mean < 0.03, "aligned overlap mean error too high: {mean}");

        // Single undo restores original canvas size.
        assert!(doc.undo());
        assert_eq!((doc.width(), doc.height()), (160, 140));
    }

    #[test]
    fn perspective_aligns_rotated_and_exposed_frame() {
        let scene = synthetic_scene(180, 180);
        // Frame 2 is rotated 6 degrees, shifted (+12, -8), and darkened (gamma/exposure change).
        let rad = 6.0f64.to_radians();
        let cx = 90.0;
        let cy = 90.0;
        let rot = Affine::translate(-cx, -cy)
            .then(&Affine::rotate(rad))
            .then(&Affine::translate(cx + 12.0, cy - 8.0));
        let inv = rot.invert().unwrap();
        let mut warped = ImageBuf::new(scene.rect).unwrap();
        for y in 0..180 {
            for x in 0..180 {
                let p = inv.apply(Point::new(x as f64 + 0.5, y as f64 + 0.5));
                if p.x >= 0.0 && p.x < 180.0 && p.y >= 0.0 && p.y < 180.0 {
                    let px = sample(&scene, p.x as f32, p.y as f32, Filter::Bicubic);
                    // Exposure darken (-1 EV): rBRIEF is invariant to monotonic curves.
                    warped.set(x, y, [px[0] * 0.55, px[1] * 0.55, px[2] * 0.55, 1.0]);
                }
            }
        }

        let mut doc = Document::new("Test", 180, 180, BitDepth::U8).unwrap();
        let (l1, l2) = doc
            .transact("Setup", |d| {
                let a = d.new_raster_layer("Ref", None)?;
                let b = d.new_raster_layer("Moved", None)?;
                d.layer_mut(a)?
                    .raster_mut()
                    .unwrap()
                    .pixels
                    .write_from(&scene, scene.rect, (0, 0));
                d.layer_mut(b)?.raster_mut().unwrap().pixels.write_from(
                    &warped,
                    warped.rect,
                    (0, 0),
                );
                Ok((a, b))
            })
            .unwrap();

        auto_align_layers(
            &mut doc,
            &[l1, l2],
            &AutoAlignOptions {
                projection: AlignProjection::Perspective,
                expand_canvas: true,
            },
        )
        .unwrap();

        // Both layers should now agree in the interior (accounting for 0.55 exposure scale).
        let b1 = doc
            .layer(l1)
            .unwrap()
            .raster()
            .unwrap()
            .pixels
            .content_bounds();
        let b2 = doc
            .layer(l2)
            .unwrap()
            .raster()
            .unwrap()
            .pixels
            .content_bounds();
        let ov = b1.intersect(&b2).inflate(-20);
        assert!(!ov.is_empty());
        let mut i1 = ImageBuf::new(ov).unwrap();
        let mut i2 = ImageBuf::new(ov).unwrap();
        doc.layer(l1)
            .unwrap()
            .raster()
            .unwrap()
            .pixels
            .read_into(&mut i1, (0, 0));
        doc.layer(l2)
            .unwrap()
            .raster()
            .unwrap()
            .pixels
            .read_into(&mut i2, (0, 0));
        let mut err = 0.0f64;
        let mut cnt = 0usize;
        for (a, b) in i1.data.chunks_exact(4).zip(i2.data.chunks_exact(4)) {
            if a[3] > 0.9 && b[3] > 0.9 {
                err += ((a[0] * 0.55 - b[0]).abs()
                    + (a[1] * 0.55 - b[1]).abs()
                    + (a[2] * 0.55 - b[2]).abs()) as f64;
                cnt += 1;
            }
        }
        assert!(cnt > 1000);
        let mean = err / (3.0 * cnt as f64);
        assert!(mean < 0.04, "rotated+exposed alignment mean error = {mean}");
    }
}
