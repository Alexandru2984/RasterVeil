//! Content-aware fill: exemplar-based image completion, without any learned
//! model.
//!
//! The hole is filled with texture copied from the known part of the image,
//! so that every patch overlapping the hole resembles some patch of the
//! known area (Wexler, Shechtman and Irani, "Space-Time Completion of
//! Video", 2007). Nearest patches are found with PatchMatch (Barnes,
//! Shechtman, Finkelstein and Goldman, 2009).
//!
//! The solution is built coarse to fine on an image pyramid. Each level
//! alternates two steps: a nearest-neighbour search for every patch that
//! overlaps the hole, and a vote in which each hole pixel becomes the
//! similarity-weighted mean of the values its overlapping patches propose.
//!
//! The result depends only on the input and the seed, not on the number of
//! threads. The search runs on fixed bands of rows; a band reads its own
//! rows as they are updated and its neighbours' rows as they were at the
//! start of the iteration. Random candidates are hashed from the seed, the
//! level, the iteration and the pixel.

use engine_core::error::{EngineError, EngineResult};
use engine_core::par;
use engine_core::par::{IndexedParallelIterator, ParallelIterator, ParallelSliceMut};
use engine_core::rng::SplitMix64;

/// Patch radius: patches are 7 × 7 pixels.
const R: i32 = 3;
const PATCH: usize = (2 * R + 1) as usize;
/// Rows per search band (fixed, so results do not depend on threads).
const BAND: usize = 16;
/// Fewer valid source patches than this ends the pyramid.
const MIN_SOURCES: usize = 16;
/// Largest area (pixels) given to [`complete`].
pub const MAX_PIXELS: usize = 8 << 20;
/// Working memory per pixel of the finest level, pyramid included.
const BYTES_PER_PIXEL: usize = 48;

/// Fills the pixels of `px` (premultiplied RGBA, `w × h`, row-major) where
/// `hole` is true, with texture from patches whose pixels all lie where
/// `source` is true and `hole` is false. Other pixels are left unchanged.
pub fn complete(
    px: &mut [[f32; 4]],
    w: usize,
    h: usize,
    hole: &[bool],
    source: &[bool],
    seed: u64,
) -> EngineResult<()> {
    let n = w * h;
    if px.len() != n || hole.len() != n || source.len() != n {
        return Err(EngineError::InvalidParameter(
            "content-aware fill: buffer sizes differ".into(),
        ));
    }
    if n > MAX_PIXELS {
        return Err(EngineError::InvalidParameter(format!(
            "area too large for content-aware fill ({} MP max)",
            MAX_PIXELS >> 20
        )));
    }
    if !hole.iter().any(|&h| h) {
        return Err(EngineError::Noop("nothing to fill"));
    }
    engine_core::memory::check_budget((n * BYTES_PER_PIXEL) as u64)?;
    let source: Vec<bool> = source.iter().zip(hole).map(|(&s, &h)| s && !h).collect();
    let mut levels = vec![Level::new(w, h, px.to_vec(), hole.to_vec(), source)?];
    if levels[0].sources.is_empty() {
        return Err(EngineError::InvalidParameter(
            "not enough area outside the selection to sample from".into(),
        ));
    }
    while levels.len() < 12 {
        let l = &levels[levels.len() - 1];
        let (cw, ch) = (l.w.div_ceil(2), l.h.div_ceil(2));
        if l.hole_extent() <= 2 * PATCH || cw.min(ch) < 4 * PATCH {
            break;
        }
        let next = l.downsample()?;
        if next.sources.len() < MIN_SOURCES {
            break;
        }
        levels.push(next);
    }

    let coarsest = levels.len() - 1;
    let mut nnf: Vec<u32> = Vec::new();
    for li in (0..levels.len()).rev() {
        let (finer, coarser) = levels.split_at_mut(li + 1);
        let level = &mut finer[li];
        let salt = seed ^ ((li as u64) << 56);
        if li == coarsest {
            level.fill_smooth();
            nnf = level.random_field(salt);
        } else {
            let prev = &coarser[0];
            level.upsample_from(prev);
            nnf = level.upsample_field(prev, &nnf, salt);
        }
        let em = if li == coarsest {
            10
        } else if li == 0 {
            3
        } else {
            5
        };
        let mut ssd = vec![f32::INFINITY; level.w * level.h];
        for e in 0..em {
            level.costs(&nnf, &mut ssd);
            let searches = if li == coarsest && e == 0 { 4 } else { 2 };
            for it in 0..searches {
                let iter_seed = salt ^ (((e * 8 + it) as u64) << 40);
                level.search(&mut nnf, &mut ssd, it % 2 == 0, iter_seed);
            }
            level.vote(&nnf, &ssd);
        }
        if li == 0 {
            // Averaging overlapping patches blurs fine texture (grass,
            // noise, film grain). The last pass copies each hole pixel from
            // the centre of its own best patch instead; the field is
            // coherent by now, so copied runs join without seams.
            level.costs(&nnf, &mut ssd);
            level.search(&mut nnf, &mut ssd, true, salt ^ (0xFF << 40));
            level.copy_centres(&nnf);
        }
    }
    let l0 = &levels[0];
    for (i, p) in px.iter_mut().enumerate() {
        if l0.hole[i] {
            *p = l0.px[i];
        }
    }
    Ok(())
}

/// Fallible allocation of `n` copies of `v`.
fn alloc<T: Clone>(n: usize, v: T) -> EngineResult<Vec<T>> {
    let mut out = Vec::new();
    out.try_reserve_exact(n)
        .map_err(|_| EngineError::MemoryBudgetExceeded {
            requested: (n * std::mem::size_of::<T>()) as u64,
            available: 0,
        })?;
    out.resize(n, v);
    Ok(out)
}

struct Level {
    w: usize,
    h: usize,
    px: Vec<[f32; 4]>,
    hole: Vec<bool>,
    source: Vec<bool>,
    /// Patch centres whose whole patch lies in the source area.
    valid: Vec<bool>,
    sources: Vec<u32>,
    /// Patch centres whose patch overlaps the hole.
    target: Vec<bool>,
}

impl Level {
    fn new(
        w: usize,
        h: usize,
        px: Vec<[f32; 4]>,
        hole: Vec<bool>,
        source: Vec<bool>,
    ) -> EngineResult<Level> {
        let outside = window_counts(w, h, &source, false)?;
        let in_hole = window_counts(w, h, &hole, true)?;
        let r = R as usize;
        let mut valid = alloc(w * h, false)?;
        let mut sources = Vec::new();
        for y in r..h.saturating_sub(r) {
            for x in r..w.saturating_sub(r) {
                let i = y * w + x;
                if outside[i] == 0 {
                    valid[i] = true;
                    sources.push(i as u32);
                }
            }
        }
        let target = in_hole.iter().map(|&c| c > 0).collect();
        Ok(Level {
            w,
            h,
            px,
            hole,
            source,
            valid,
            sources,
            target,
        })
    }

    fn hole_extent(&self) -> usize {
        let (mut x0, mut y0, mut x1, mut y1) = (usize::MAX, usize::MAX, 0, 0);
        for (i, _) in self.hole.iter().enumerate().filter(|(_, h)| **h) {
            let (x, y) = (i % self.w, i / self.w);
            x0 = x0.min(x);
            y0 = y0.min(y);
            x1 = x1.max(x);
            y1 = y1.max(y);
        }
        if x0 > x1 {
            0
        } else {
            (x1 - x0 + 1).max(y1 - y0 + 1)
        }
    }

    /// Half resolution: a pixel is a hole if any of its children is, and a
    /// source if all of them are; its value averages the known children.
    fn downsample(&self) -> EngineResult<Level> {
        let (cw, ch) = (self.w.div_ceil(2), self.h.div_ceil(2));
        let mut px = alloc(cw * ch, [0f32; 4])?;
        let mut hole = alloc(cw * ch, false)?;
        let mut source = alloc(cw * ch, false)?;
        for cy in 0..ch {
            for cx in 0..cw {
                let (mut sum, mut n) = ([0f32; 4], 0f32);
                let (mut any_hole, mut all_source) = (false, true);
                for fy in (2 * cy)..(2 * cy + 2).min(self.h) {
                    for fx in (2 * cx)..(2 * cx + 2).min(self.w) {
                        let i = fy * self.w + fx;
                        if self.hole[i] {
                            any_hole = true;
                        } else {
                            for (s, v) in sum.iter_mut().zip(self.px[i]) {
                                *s += v;
                            }
                            n += 1.0;
                        }
                        all_source &= self.source[i];
                    }
                }
                let ci = cy * cw + cx;
                if n > 0.0 {
                    px[ci] = sum.map(|s| s / n);
                }
                hole[ci] = any_hole;
                source[ci] = all_source && !any_hole;
            }
        }
        Level::new(cw, ch, px, hole, source)
    }

    /// Initial guess at the coarsest level: fills the hole from its border
    /// inwards, each ring with the mean of its filled neighbours.
    fn fill_smooth(&mut self) {
        let (w, h) = (self.w as i32, self.h as i32);
        let mut known: Vec<bool> = self.hole.iter().map(|h| !h).collect();
        let mut left = known.iter().filter(|k| !**k).count();
        while left > 0 {
            let mut ring: Vec<(usize, [f32; 4])> = Vec::new();
            for i in 0..known.len() {
                if known[i] {
                    continue;
                }
                let (x, y) = ((i % self.w) as i32, (i / self.w) as i32);
                let (mut sum, mut n) = ([0f32; 4], 0f32);
                for (dx, dy) in NEIGHBOURS_8 {
                    let (nx, ny) = (x + dx, y + dy);
                    if nx < 0 || ny < 0 || nx >= w || ny >= h {
                        continue;
                    }
                    let j = (ny * w + nx) as usize;
                    if known[j] {
                        for (s, v) in sum.iter_mut().zip(self.px[j]) {
                            *s += v;
                        }
                        n += 1.0;
                    }
                }
                if n > 0.0 {
                    ring.push((i, sum.map(|s| s / n)));
                }
            }
            if ring.is_empty() {
                break;
            }
            left -= ring.len();
            for (i, v) in ring {
                self.px[i] = v;
                known[i] = true;
            }
        }
    }

    fn random_field(&self, seed: u64) -> Vec<u32> {
        let mut nnf = vec![0u32; self.w * self.h];
        for (i, m) in nnf.iter_mut().enumerate() {
            if self.target[i] {
                let mut rng = SplitMix64::new(pixel_seed(seed, i));
                *m = self.sources[(rng.next_u64() % self.sources.len() as u64) as usize];
            }
        }
        nnf
    }

    /// Initial values of the hole from the coarser, completed level.
    fn upsample_from(&mut self, coarse: &Level) {
        for i in 0..self.px.len() {
            if self.hole[i] {
                let (x, y) = (i % self.w, i / self.w);
                let c = (y / 2).min(coarse.h - 1) * coarse.w + (x / 2).min(coarse.w - 1);
                self.px[i] = coarse.px[c];
            }
        }
    }

    /// Nearest-neighbour field from the coarser level's, scaled by two.
    fn upsample_field(&self, coarse: &Level, cnnf: &[u32], seed: u64) -> Vec<u32> {
        let mut nnf = vec![0u32; self.w * self.h];
        for (i, m) in nnf.iter_mut().enumerate() {
            if !self.target[i] {
                continue;
            }
            let (x, y) = (i % self.w, i / self.w);
            let c = (y / 2).min(coarse.h - 1) * coarse.w + (x / 2).min(coarse.w - 1);
            let mut pick = None;
            if coarse.target[c] {
                let q = cnnf[c] as usize;
                let (qx, qy) = (q % coarse.w, q / coarse.w);
                for (cx, cy) in [(2 * qx + x % 2, 2 * qy + y % 2), (2 * qx, 2 * qy)] {
                    if cx < self.w && cy < self.h && self.valid[cy * self.w + cx] {
                        pick = Some((cy * self.w + cx) as u32);
                        break;
                    }
                }
            }
            *m = pick.unwrap_or_else(|| {
                let mut rng = SplitMix64::new(pixel_seed(seed, i));
                self.sources[(rng.next_u64() % self.sources.len() as u64) as usize]
            });
        }
        nnf
    }

    /// Sum of squared differences between the patches centred on `p` and
    /// `q` (a valid source centre), over the part of `p`'s patch inside the
    /// image. Stops early once the sum reaches `bound`.
    #[inline]
    fn distance(&self, p: (i32, i32), q: (i32, i32), bound: f32) -> f32 {
        let (w, h) = (self.w as i32, self.h as i32);
        let x0 = (-R).max(-p.0);
        let x1 = R.min(w - 1 - p.0);
        let mut s = 0f32;
        for dy in -R..=R {
            let py = p.1 + dy;
            if py < 0 || py >= h {
                continue;
            }
            let prow = (py * w + p.0) as usize;
            let qrow = ((q.1 + dy) * w + q.0) as usize;
            for dx in x0..=x1 {
                let a = self.px[(prow as i64 + dx as i64) as usize];
                let b = self.px[(qrow as i64 + dx as i64) as usize];
                let d = [a[0] - b[0], a[1] - b[1], a[2] - b[2], a[3] - b[3]];
                s += d[0] * d[0] + d[1] * d[1] + d[2] * d[2] + d[3] * d[3];
            }
            if s >= bound {
                return s;
            }
        }
        s
    }

    /// Pixels of `p`'s patch inside the image.
    fn patch_area(&self, i: usize) -> f32 {
        let (x, y) = ((i % self.w) as i32, (i / self.w) as i32);
        let cw = (x + R).min(self.w as i32 - 1) - (x - R).max(0) + 1;
        let ch = (y + R).min(self.h as i32 - 1) - (y - R).max(0) + 1;
        (cw * ch) as f32
    }

    fn costs(&self, nnf: &[u32], ssd: &mut [f32]) {
        let w = self.w;
        par::rows_mut(ssd, w, w * self.h, |y, row| {
            for (x, c) in row.iter_mut().enumerate() {
                let i = y * w + x;
                if self.target[i] {
                    let q = nnf[i] as usize;
                    *c = self.distance(
                        (x as i32, y as i32),
                        ((q % w) as i32, (q / w) as i32),
                        f32::INFINITY,
                    );
                }
            }
        });
    }

    /// One PatchMatch iteration: propagation from the previous neighbour in
    /// scan order, then a random search around the best match and one
    /// uniformly drawn source patch.
    fn search(&self, nnf: &mut [u32], ssd: &mut [f32], forward: bool, seed: u64) {
        let w = self.w;
        let prev = nnf.to_vec();
        let step: i32 = if forward { -1 } else { 1 };
        let radius0 = self.w.max(self.h) as i32;
        let band = |b: usize, nb: &mut [u32], sb: &mut [f32]| {
            let y0 = b * BAND;
            let rows = nb.len() / w;
            for k in 0..rows {
                let ry = if forward { k } else { rows - 1 - k };
                let y = y0 + ry;
                for kx in 0..w {
                    let x = if forward { kx } else { w - 1 - kx };
                    let i = y * w + x;
                    if !self.target[i] {
                        continue;
                    }
                    let li = ry * w + x;
                    let p = (x as i32, y as i32);
                    let (mut best, mut best_d) = (nb[li], sb[li]);
                    let try_q = |qx: i32, qy: i32, best: &mut u32, best_d: &mut f32| {
                        if qx < 0 || qy < 0 || qx >= w as i32 || qy >= self.h as i32 {
                            return;
                        }
                        let q = qy as usize * w + qx as usize;
                        if q as u32 == *best || !self.valid[q] {
                            return;
                        }
                        let d = self.distance(p, (qx, qy), *best_d);
                        if d < *best_d {
                            *best = q as u32;
                            *best_d = d;
                        }
                    };
                    // Horizontal neighbour: same row, already updated.
                    let nx = x as i32 + step;
                    if nx >= 0 && nx < w as i32 && self.target[y * w + nx as usize] {
                        let q = nb[ry * w + nx as usize] as usize;
                        try_q(
                            (q % w) as i32 - step,
                            (q / w) as i32,
                            &mut best,
                            &mut best_d,
                        );
                    }
                    // Vertical neighbour: in this band, or from the start of
                    // the iteration.
                    let ny = y as i32 + step;
                    if ny >= 0 && (ny as usize) < self.h && self.target[ny as usize * w + x] {
                        let nry = ry as i32 + step;
                        let q = if nry >= 0 && (nry as usize) < rows {
                            nb[nry as usize * w + x]
                        } else {
                            prev[ny as usize * w + x]
                        } as usize;
                        try_q(
                            (q % w) as i32,
                            (q / w) as i32 - step,
                            &mut best,
                            &mut best_d,
                        );
                    }
                    let mut rng = SplitMix64::new(pixel_seed(seed, i));
                    let (bx, by) = ((best as usize % w) as i32, (best as usize / w) as i32);
                    let mut r = radius0;
                    while r >= 1 {
                        let span = (2 * r + 1) as u64;
                        let qx = bx + (rng.next_u64() % span) as i32 - r;
                        let qy = by + (rng.next_u64() % span) as i32 - r;
                        try_q(qx, qy, &mut best, &mut best_d);
                        r /= 2;
                    }
                    let q = self.sources[(rng.next_u64() % self.sources.len() as u64) as usize]
                        as usize;
                    try_q((q % w) as i32, (q / w) as i32, &mut best, &mut best_d);
                    nb[li] = best;
                    sb[li] = best_d;
                }
            }
        };
        if par::worth_it(w * self.h) {
            nnf.par_chunks_mut(BAND * w)
                .zip(ssd.par_chunks_mut(BAND * w))
                .enumerate()
                .for_each(|(b, (nb, sb))| band(b, nb, sb));
        } else {
            for (b, (nb, sb)) in nnf
                .chunks_mut(BAND * w)
                .zip(ssd.chunks_mut(BAND * w))
                .enumerate()
            {
                band(b, nb, sb);
            }
        }
    }

    /// Each hole pixel becomes the weighted mean of the values proposed by
    /// the patches that cover it. Weights fall off with patch distance;
    /// the scale is the 75th percentile of the distances (Wexler et al.).
    fn vote(&mut self, nnf: &[u32], ssd: &[f32]) {
        let w = self.w;
        let mut norm: Vec<f32> = (0..ssd.len())
            .map(|i| {
                if self.target[i] {
                    ssd[i] / (self.patch_area(i) * 4.0)
                } else {
                    f32::INFINITY
                }
            })
            .collect();
        let mut sorted: Vec<f32> = norm.iter().copied().filter(|c| c.is_finite()).collect();
        let sigma2 = if sorted.is_empty() {
            1.0
        } else {
            let k = (sorted.len() * 3 / 4).min(sorted.len() - 1);
            let (_, v, _) = sorted.select_nth_unstable_by(k, f32::total_cmp);
            v.max(1e-6)
        };
        for c in &mut norm {
            *c = if c.is_finite() {
                (-*c / (2.0 * sigma2)).exp()
            } else {
                0.0
            };
        }
        let weights = norm;
        let mut out = vec![[0f32; 4]; w * self.h];
        let this = &*self;
        par::rows_mut(&mut out, w, w * self.h, |y, row| {
            for (x, o) in row.iter_mut().enumerate() {
                let i = y * w + x;
                if !this.hole[i] {
                    continue;
                }
                *o = this.gather(x as i32, y as i32, nnf, &weights);
            }
        });
        for (i, v) in out.into_iter().enumerate() {
            if self.hole[i] {
                self.px[i] = v;
            }
        }
    }

    fn copy_centres(&mut self, nnf: &[u32]) {
        for i in 0..self.px.len() {
            if self.hole[i] {
                self.px[i] = self.px[nnf[i] as usize];
            }
        }
    }

    #[inline]
    fn gather(&self, x: i32, y: i32, nnf: &[u32], weights: &[f32]) -> [f32; 4] {
        let (w, h) = (self.w as i32, self.h as i32);
        let (mut acc, mut wsum) = ([0f32; 4], 0f32);
        let (mut best, mut best_w) = (self.px[(y * w + x) as usize], -1f32);
        for oy in -R..=R {
            let py = y - oy;
            if py < 0 || py >= h {
                continue;
            }
            for ox in -R..=R {
                let px = x - ox;
                if px < 0 || px >= w {
                    continue;
                }
                let p = (py * w + px) as usize;
                if !self.target[p] {
                    continue;
                }
                let q = nnf[p] as usize;
                let s = ((q / self.w) as i32 + oy) * w + (q % self.w) as i32 + ox;
                let v = self.px[s as usize];
                let wt = weights[p];
                if wt > best_w {
                    best_w = wt;
                    best = v;
                }
                for (a, c) in acc.iter_mut().zip(v) {
                    *a += wt * c;
                }
                wsum += wt;
            }
        }
        if wsum > 1e-20 {
            acc.map(|a| a / wsum)
        } else {
            best
        }
    }
}

const NEIGHBOURS_8: [(i32, i32); 8] = [
    (-1, -1),
    (0, -1),
    (1, -1),
    (-1, 0),
    (1, 0),
    (-1, 1),
    (0, 1),
    (1, 1),
];

/// For every pixel, how many pixels of its patch window (clipped to the
/// image) have `mask == value`.
fn window_counts(w: usize, h: usize, mask: &[bool], value: bool) -> EngineResult<Vec<u32>> {
    // Summed-area table with a zero row and column.
    let (sw, sh) = (w + 1, h + 1);
    let mut sat = alloc(sw * sh, 0u32)?;
    for y in 0..h {
        let mut row = 0u32;
        for x in 0..w {
            row += u32::from(mask[y * w + x] == value);
            sat[(y + 1) * sw + x + 1] = sat[y * sw + x + 1] + row;
        }
    }
    let r = R as usize;
    let mut out = alloc(w * h, 0u32)?;
    for y in 0..h {
        let (y0, y1) = (y.saturating_sub(r), (y + r + 1).min(h));
        for x in 0..w {
            let (x0, x1) = (x.saturating_sub(r), (x + r + 1).min(w));
            out[y * w + x] =
                sat[y1 * sw + x1] + sat[y0 * sw + x0] - sat[y0 * sw + x1] - sat[y1 * sw + x0];
        }
    }
    Ok(out)
}

#[inline]
fn pixel_seed(seed: u64, i: usize) -> u64 {
    seed ^ (i as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stripes(w: usize, h: usize, period: usize) -> Vec<[f32; 4]> {
        (0..w * h)
            .map(|i| {
                let x = i % w;
                let v = if (x / (period / 2)).is_multiple_of(2) {
                    0.9
                } else {
                    0.1
                };
                [v, v * 0.5, 0.3, 1.0]
            })
            .collect()
    }

    fn square_hole(w: usize, h: usize, x0: usize, y0: usize, s: usize) -> Vec<bool> {
        (0..w * h)
            .map(|i| {
                let (x, y) = (i % w, i / w);
                x >= x0 && x < x0 + s && y >= y0 && y < y0 + s
            })
            .collect()
    }

    fn max_error(a: &[[f32; 4]], b: &[[f32; 4]], hole: &[bool]) -> f32 {
        a.iter()
            .zip(b)
            .zip(hole)
            .filter(|(_, h)| **h)
            .map(|((p, q), _)| (0..4).map(|c| (p[c] - q[c]).abs()).fold(0.0, f32::max))
            .fold(0.0, f32::max)
    }

    #[test]
    fn flat_color_is_reproduced() {
        let (w, h) = (64, 48);
        let truth = vec![[0.25f32, 0.5, 0.75, 1.0]; w * h];
        let hole = square_hole(w, h, 20, 14, 18);
        let mut px = truth.clone();
        for (p, &hl) in px.iter_mut().zip(&hole) {
            if hl {
                *p = [1.0, 0.0, 0.0, 1.0];
            }
        }
        complete(&mut px, w, h, &hole, &vec![true; w * h], 7).expect("fill");
        assert!(max_error(&px, &truth, &hole) < 1e-5);
    }

    #[test]
    fn periodic_texture_is_continued_through_the_hole() {
        let (w, h) = (96, 64);
        let truth = stripes(w, h, 8);
        let hole = square_hole(w, h, 40, 20, 20);
        let mut px = truth.clone();
        for (p, &hl) in px.iter_mut().zip(&hole) {
            if hl {
                *p = [0.5, 0.25, 0.3, 1.0];
            }
        }
        complete(&mut px, w, h, &hole, &vec![true; w * h], 3).expect("fill");
        // Stripes are copied, not averaged into grey: every filled pixel is
        // close to one of the two stripe values, and most match exactly
        // where the stripes continue.
        let near = |v: f32| (v - 0.9).abs() < 0.1 || (v - 0.1).abs() < 0.1;
        let mut exact = 0;
        let mut total = 0;
        for i in 0..w * h {
            if hole[i] {
                total += 1;
                assert!(near(px[i][0]), "grey pixel {:?} at {}", px[i], i);
                if (px[i][0] - truth[i][0]).abs() < 0.05 {
                    exact += 1;
                }
            }
        }
        assert!(
            exact * 10 >= total * 9,
            "{exact} of {total} continue the stripes"
        );
    }

    #[test]
    fn pixels_outside_the_hole_and_excluded_sources_are_respected() {
        let (w, h) = (80, 60);
        let mut px: Vec<[f32; 4]> = (0..w * h)
            .map(|i| {
                if i % w < 40 {
                    [0.2, 0.2, 0.2, 1.0]
                } else {
                    [0.8, 0.8, 0.8, 1.0]
                }
            })
            .collect();
        let orig = px.clone();
        let hole = square_hole(w, h, 10, 20, 15);
        // Only the bright right half may be sampled.
        let source: Vec<bool> = (0..w * h).map(|i| i % w >= 40).collect();
        complete(&mut px, w, h, &hole, &source, 1).expect("fill");
        for i in 0..w * h {
            if hole[i] {
                assert!((px[i][0] - 0.8).abs() < 1e-5, "sampled outside the source");
            } else {
                assert_eq!(px[i], orig[i]);
            }
        }
    }

    #[test]
    fn result_is_independent_of_the_thread_count() {
        let (w, h) = (200, 180);
        let truth: Vec<[f32; 4]> = (0..w * h)
            .map(|i| {
                let (x, y) = ((i % w) as f32, (i / w) as f32);
                let v = 0.5 + 0.25 * (x * 0.3).sin() + 0.2 * (y * 0.17 + x * 0.05).cos();
                [v, 1.0 - v, (x / w as f32), 1.0]
            })
            .collect();
        let hole = square_hole(w, h, 60, 50, 70);
        let run = |n| {
            par::with_threads(n, || {
                let mut px = truth.clone();
                complete(&mut px, w, h, &hole, &vec![true; w * h], 11).expect("fill");
                px
            })
            .expect("pool")
        };
        let one = run(1);
        assert_eq!(one, run(4));
        assert_eq!(one, run(7));
    }

    #[test]
    fn refuses_without_a_source() {
        let (w, h) = (20, 20);
        let mut px = vec![[0f32; 4]; w * h];
        let hole = square_hole(w, h, 5, 5, 10);
        assert!(complete(&mut px, w, h, &hole, &vec![false; w * h], 0).is_err());
        assert!(matches!(
            complete(&mut px, w, h, &vec![false; w * h], &vec![true; w * h], 0),
            Err(EngineError::Noop(_))
        ));
    }
}
