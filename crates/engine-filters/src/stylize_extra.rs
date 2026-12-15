//! More Stylize filters (Wind, Tiles, Extrude, Diffuse and Glowing Edges)
//! and the Custom convolution kernel.

use crate::blur::{gaussian_blur, gaussian_halo};
use engine_core::buffer::ImageBuf;
use engine_core::error::{EngineError, EngineResult};
use engine_core::geom::IRect;
use engine_core::par::{for_each_row, rows_mut};
use engine_core::pixel::luminosity;
use engine_core::rng::hash01;
use serde::{Deserialize, Serialize};

fn straight(p: [f32; 4]) -> [f32; 3] {
    if p[3] > 0.0 {
        [p[0] / p[3], p[1] / p[3], p[2] / p[3]]
    } else {
        [0.0; 3]
    }
}

fn lum(p: [f32; 4]) -> f32 {
    let c = straight(p);
    luminosity(c[0], c[1], c[2])
}

fn lerp4(a: [f32; 4], b: [f32; 4], t: f32) -> [f32; 4] {
    std::array::from_fn(|k| a[k] + (b[k] - a[k]) * t)
}

// -------------------------------------------------------------------- wind

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum WindMethod {
    #[default]
    Wind,
    Blast,
    Stagger,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum WindDirection {
    #[default]
    FromRight,
    FromLeft,
}

impl WindMethod {
    /// Longest streak (or shift) in pixels.
    pub fn reach(self) -> i32 {
        match self {
            WindMethod::Wind => 24,
            WindMethod::Blast => 48,
            WindMethod::Stagger => 12,
        }
    }
}

/// Wind: streaks blown downwind from edges brighter than their downwind
/// neighbour; Stagger shifts row segments instead.
pub fn wind(
    input: &ImageBuf,
    method: WindMethod,
    dir: WindDirection,
    seed: u64,
    out: IRect,
) -> EngineResult<ImageBuf> {
    // Direction the streaks run in.
    let s = match dir {
        WindDirection::FromLeft => 1,
        WindDirection::FromRight => -1,
    };
    let reach = method.reach();
    let mut dst = ImageBuf::new(out)?;
    if method == WindMethod::Stagger {
        for_each_row(&mut dst, |y, row| {
            let phase = (hash01(0, y, seed) * 16.0) as i32;
            for (n, o) in row.chunks_exact_mut(4).enumerate() {
                let x = out.x + n as i32;
                let seg = (x + phase).div_euclid(16);
                let shift = (hash01(seg, y, seed ^ 0x5157) * (reach + 1) as f32) as i32;
                o.copy_from_slice(&input.get_clamped(x - s * shift, y));
            }
        });
        return Ok(dst);
    }
    let (strength, threshold) = match method {
        WindMethod::Blast => (1.0, 0.03),
        _ => (0.8, 0.06),
    };
    for_each_row(&mut dst, |y, row| {
        // The row's pixels and brightness, from `x0`, over every source and
        // downwind neighbour the output row reads.
        let x0 = out.x - reach - 1;
        let px: Vec<[f32; 4]> = (0..out.w + 2 * reach + 2)
            .map(|i| input.get_clamped(x0 + i, y))
            .collect();
        let l: Vec<f32> = px.iter().map(|p| lum(*p)).collect();
        for (n, o) in row.chunks_exact_mut(4).enumerate() {
            let x = out.x + n as i32;
            let p = px[(x - x0) as usize];
            let mut best: Option<([f32; 4], f32)> = None;
            for i in 1..=reach {
                let xs = x - s * i;
                let (a, b) = ((xs - x0) as usize, (xs + s - x0) as usize);
                if l[a] - l[b] <= threshold {
                    continue;
                }
                let src = px[a];
                let len = reach as f32 * (0.3 + 0.7 * hash01(xs, y, seed));
                if (i as f32) >= len {
                    continue;
                }
                let w = (1.0 - i as f32 / len) * strength;
                if best.is_none_or(|(_, b)| w > b) {
                    best = Some((src, w));
                }
            }
            o.copy_from_slice(&match best {
                Some((c, w)) => lerp4(p, c, w),
                None => p,
            });
        }
    });
    Ok(dst)
}

// ------------------------------------------------------------------- tiles

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum TileFill {
    #[default]
    Background,
    Foreground,
    Inverse,
    Unaltered,
    Transparent,
}

/// Tiles: the region cut into `count` tiles along its shorter side, each
/// shifted by up to `max_offset` (0–1) of a tile; gaps show `fill`.
pub fn tiles(
    input: &ImageBuf,
    count: u32,
    max_offset: f32,
    fill: TileFill,
    colors: ([f32; 3], [f32; 3]),
    seed: u64,
    out: IRect,
) -> EngineResult<ImageBuf> {
    let f = input.rect;
    let mut dst = ImageBuf::new(out)?;
    let gap = |p: [f32; 4]| -> [f32; 4] {
        match fill {
            TileFill::Background => [colors.1[0], colors.1[1], colors.1[2], 1.0],
            TileFill::Foreground => [colors.0[0], colors.0[1], colors.0[2], 1.0],
            TileFill::Inverse => [p[3] - p[0], p[3] - p[1], p[3] - p[2], p[3]],
            TileFill::Unaltered => p,
            TileFill::Transparent => [0.0; 4],
        }
    };
    for y in out.y..out.bottom() {
        for x in out.x..out.right() {
            dst.set(x, y, gap(input.get(x, y)));
        }
    }
    if f.is_empty() {
        return Ok(dst);
    }
    let size = (f.w.min(f.h) as f32 / count.clamp(1, 99) as f32).max(1.0);
    let edges = |len: i32| -> Vec<i32> {
        let n = (len as f32 / size).ceil() as i32;
        (0..=n)
            .map(|i| ((i as f32 * size).round() as i32).min(len))
            .collect()
    };
    let (xs, ys) = (edges(f.w), edges(f.h));
    let m = max_offset.clamp(0.0, 1.0) * size;
    for (j, w) in ys.windows(2).enumerate() {
        for (i, v) in xs.windows(2).enumerate() {
            let (ox, oy) = (
                ((hash01(i as i32, j as i32, seed) * 2.0 - 1.0) * m).round() as i32,
                ((hash01(i as i32, j as i32, seed ^ 0x7113) * 2.0 - 1.0) * m).round() as i32,
            );
            for y in f.y + w[0]..f.y + w[1] {
                for x in f.x + v[0]..f.x + v[1] {
                    let (tx, ty) = (x + ox, y + oy);
                    if out.contains(tx, ty) {
                        dst.set(tx, ty, input.get(x, y));
                    }
                }
            }
        }
    }
    Ok(dst)
}

// ----------------------------------------------------------------- extrude

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ExtrudeKind {
    #[default]
    Blocks,
    Pyramids,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Extrude {
    pub kind: ExtrudeKind,
    /// Base size in pixels, 2–255.
    pub size: u32,
    /// Height in pixels, 1–255.
    pub depth: u32,
    /// Random heights; otherwise brighter tiles stand taller.
    pub random: bool,
    /// Blocks: fronts filled with the tile's average color instead of its
    /// image.
    pub solid_front: bool,
    /// Tiles cut by the region's edge stay flat.
    pub mask_incomplete: bool,
    pub seed: u64,
}

/// Fills the pixels whose centers lie inside a convex polygon.
fn fill_convex(poly: &[[f32; 2]], clip: IRect, mut put: impl FnMut(i32, i32)) {
    let min_y = poly.iter().map(|p| p[1]).fold(f32::MAX, f32::min);
    let max_y = poly.iter().map(|p| p[1]).fold(f32::MIN, f32::max);
    let y0 = ((min_y - 0.5).ceil() as i32).max(clip.y);
    let y1 = ((max_y - 0.5).floor() as i32).min(clip.bottom() - 1);
    for y in y0..=y1 {
        let cy = y as f32 + 0.5;
        let (mut lo, mut hi) = (f32::MAX, f32::MIN);
        for i in 0..poly.len() {
            let (a, b) = (poly[i], poly[(i + 1) % poly.len()]);
            if (a[1] <= cy && b[1] > cy) || (b[1] <= cy && a[1] > cy) {
                let x = a[0] + (cy - a[1]) / (b[1] - a[1]) * (b[0] - a[0]);
                lo = lo.min(x);
                hi = hi.max(x);
            }
        }
        if lo > hi {
            continue;
        }
        let x0 = ((lo - 0.5).ceil() as i32).max(clip.x);
        let x1 = ((hi - 0.5).floor() as i32).min(clip.right() - 1);
        for x in x0..=x1 {
            put(x, y);
        }
    }
}

impl Extrude {
    pub fn validate(&self) -> Result<(), String> {
        if (2..=255).contains(&self.size) && (1..=255).contains(&self.depth) {
            Ok(())
        } else {
            Err("Extrude size must be 2–255 and depth 1–255".into())
        }
    }

    /// Blocks or pyramids rising towards a viewer above the region center,
    /// drawn from the lowest to the highest.
    pub fn apply(&self, input: &ImageBuf, out: IRect) -> EngineResult<ImageBuf> {
        self.validate().map_err(EngineError::InvalidParameter)?;
        let f = input.rect;
        let mut dst = ImageBuf::new(out)?;
        dst.fill([0.0, 0.0, 0.0, 1.0]);
        if f.is_empty() {
            return Ok(dst);
        }
        let s = self.size as i32;
        let mid = [f.x as f32 + f.w as f32 / 2.0, f.y as f32 + f.h as f32 / 2.0];
        let focal = f.w.max(f.h) as f32 + 4.0 * self.depth as f32;
        let project = |p: [f32; 2], z: f32| {
            let k = focal / (focal - z);
            [mid[0] + (p[0] - mid[0]) * k, mid[1] + (p[1] - mid[1]) * k]
        };
        struct Block {
            rect: IRect,
            z: f32,
            color: [f32; 4],
            flat: bool,
        }
        let mut blocks = Vec::new();
        let mut by = f.y;
        while by < f.bottom() {
            let mut bx = f.x;
            while bx < f.right() {
                let rect = IRect::new(bx, by, s, s).intersect(&f);
                let mut acc = [0.0f32; 4];
                for y in rect.y..rect.bottom() {
                    for x in rect.x..rect.right() {
                        let p = input.get(x, y);
                        for k in 0..4 {
                            acc[k] += p[k];
                        }
                    }
                }
                let n = (rect.w * rect.h).max(1) as f32;
                let color = acc.map(|v| v / n);
                let z = if self.random {
                    hash01(bx, by, self.seed)
                } else {
                    lum(color)
                } * self.depth as f32;
                let flat = self.mask_incomplete && (rect.w < s || rect.h < s);
                blocks.push(Block {
                    rect,
                    z,
                    color,
                    flat,
                });
                bx += s;
            }
            by += s;
        }
        blocks.sort_by(|a, b| a.z.total_cmp(&b.z));
        // Faces are shaded for light from the upper left.
        let shade = |c: [f32; 4], k: f32| [c[0] * k, c[1] * k, c[2] * k, c[3]];
        for b in &blocks {
            let r = b.rect;
            if b.flat || b.z <= 0.0 {
                for y in r.y.max(out.y)..r.bottom().min(out.bottom()) {
                    for x in r.x.max(out.x)..r.right().min(out.right()) {
                        dst.set(x, y, input.get(x, y));
                    }
                }
                continue;
            }
            let base = [
                [r.x as f32, r.y as f32],
                [r.right() as f32, r.y as f32],
                [r.right() as f32, r.bottom() as f32],
                [r.x as f32, r.bottom() as f32],
            ];
            // Side or face shades: top, right, bottom, left.
            let sides = [0.95, 0.55, 0.4, 0.75];
            match self.kind {
                ExtrudeKind::Blocks => {
                    let top = base.map(|p| project(p, b.z));
                    for i in 0..4 {
                        let quad = [base[i], base[(i + 1) % 4], top[(i + 1) % 4], top[i]];
                        let c = shade(b.color, sides[i]);
                        fill_convex(&quad, out, |x, y| dst.set(x, y, c));
                    }
                    let k = focal / (focal - b.z);
                    fill_convex(&top, out, |x, y| {
                        let c = if self.solid_front {
                            b.color
                        } else {
                            // The tile's own image, scaled onto the front.
                            let sx = mid[0] + (x as f32 + 0.5 - mid[0]) / k;
                            let sy = mid[1] + (y as f32 + 0.5 - mid[1]) / k;
                            input.get(
                                (sx.floor() as i32).clamp(r.x, r.right() - 1),
                                (sy.floor() as i32).clamp(r.y, r.bottom() - 1),
                            )
                        };
                        dst.set(x, y, c);
                    });
                }
                ExtrudeKind::Pyramids => {
                    let apex = project(
                        [r.x as f32 + r.w as f32 / 2.0, r.y as f32 + r.h as f32 / 2.0],
                        b.z,
                    );
                    for i in 0..4 {
                        let tri = [base[i], base[(i + 1) % 4], apex];
                        let c = shade(b.color, sides[i]);
                        fill_convex(&tri, out, |x, y| dst.set(x, y, c));
                    }
                }
            }
        }
        Ok(dst)
    }
}

// ----------------------------------------------------------------- diffuse

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum DiffuseMode {
    #[default]
    Normal,
    DarkenOnly,
    LightenOnly,
    Anisotropic,
}

/// Diffuse: each pixel takes a random neighbour's color (only darker or
/// lighter ones, or the most similar of three for Anisotropic).
pub fn diffuse(
    input: &ImageBuf,
    mode: DiffuseMode,
    seed: u64,
    out: IRect,
) -> EngineResult<ImageBuf> {
    let mut dst = ImageBuf::new(out)?;
    let pick = |x: i32, y: i32, k: u64| {
        let h = hash01(x, y, seed.wrapping_add(k));
        let i = (h * 8.0) as i32 % 8;
        // The eight neighbours.
        let (dx, dy) = [
            (-1, -1),
            (0, -1),
            (1, -1),
            (-1, 0),
            (1, 0),
            (-1, 1),
            (0, 1),
            (1, 1),
        ][i as usize];
        input.get_clamped(x + dx, y + dy)
    };
    for_each_row(&mut dst, |y, row| {
        for (n, o) in row.chunks_exact_mut(4).enumerate() {
            let x = out.x + n as i32;
            let p = input.get_clamped(x, y);
            let q = match mode {
                DiffuseMode::Normal => pick(x, y, 0),
                DiffuseMode::DarkenOnly => {
                    let q = pick(x, y, 0);
                    if lum(q) < lum(p) { q } else { p }
                }
                DiffuseMode::LightenOnly => {
                    let q = pick(x, y, 0);
                    if lum(q) > lum(p) { q } else { p }
                }
                DiffuseMode::Anisotropic => {
                    let dist = |q: [f32; 4]| (0..4).map(|k| (q[k] - p[k]).abs()).sum::<f32>();
                    (0..3)
                        .map(|k| pick(x, y, k))
                        .min_by(|a, b| dist(*a).total_cmp(&dist(*b)))
                        .unwrap_or(p)
                }
            };
            o.copy_from_slice(&q);
        }
    });
    Ok(dst)
}

// ----------------------------------------------------------- glowing edges

/// Per-channel Sobel magnitudes of straight colors along row `y` from `x0`.
fn sobel_row(soft: &ImageBuf, x0: i32, y: i32, row: &mut [[f32; 3]]) {
    // Straight colors of rows y−1…y+1, one column beyond each end.
    let line = |yy: i32| -> Vec<[f32; 3]> {
        (x0 - 1..x0 + row.len() as i32 + 1)
            .map(|x| straight(soft.get_clamped(x, yy)))
            .collect()
    };
    let (up, mid, down) = (line(y - 1), line(y), line(y + 1));
    for (i, edge) in row.iter_mut().enumerate() {
        let (a, b, c) = (up[i], up[i + 1], up[i + 2]);
        let (d, e) = (mid[i], mid[i + 2]);
        let (f, g, h) = (down[i], down[i + 1], down[i + 2]);
        for k in 0..3 {
            let gx = c[k] + 2.0 * e[k] + h[k] - a[k] - 2.0 * d[k] - f[k];
            let gy = f[k] + 2.0 * g[k] + h[k] - a[k] - 2.0 * b[k] - c[k];
            edge[k] = (gx * gx + gy * gy).sqrt();
        }
    }
}

pub fn glowing_edges_halo(width: u32, smoothness: u32) -> i32 {
    gaussian_halo(smoothness as f32 * 0.3) + 1 + (width as i32 - 1) / 2 + 1
}

/// Glowing Edges: color edges of a smoothed copy, widened and brightened
/// on black.
pub fn glowing_edges(
    input: &ImageBuf,
    width: u32,
    brightness: u32,
    smoothness: u32,
    out: IRect,
) -> EngineResult<ImageBuf> {
    let grow = (width.clamp(1, 14) as i32 - 1) / 2;
    let area = out.inflate(grow + 1);
    let soft = gaussian_blur(input, smoothness.clamp(1, 15) as f32 * 0.3, area)?;
    // Sobel magnitude per channel over `out` plus the widening.
    let er = out.inflate(grow);
    let (ew, eh) = (er.w as usize, er.h as usize);
    let mut edges = vec![[0.0f32; 3]; ew * eh];
    rows_mut(&mut edges, ew, ew * eh, |j, row| {
        sobel_row(&soft, er.x, er.y + j as i32, row)
    });
    let gain = brightness.min(20) as f32 / 4.0;
    let mut dst = ImageBuf::new(out)?;
    for_each_row(&mut dst, |y, row| {
        for (n, o) in row.chunks_exact_mut(4).enumerate() {
            let x = out.x + n as i32;
            let mut m = [0.0f32; 3];
            for yy in y - grow..=y + grow {
                for xx in x - grow..=x + grow {
                    let e = edges[(yy - er.y) as usize * ew + (xx - er.x) as usize];
                    for k in 0..3 {
                        m[k] = m[k].max(e[k]);
                    }
                }
            }
            let a = input.get(x, y)[3];
            for k in 0..3 {
                o[k] = (m[k] * gain).clamp(0.0, 1.0) * a;
            }
            o[3] = a;
        }
    });
    Ok(dst)
}

// ------------------------------------------------------------------ custom

pub const CUSTOM_SIZE: usize = 5;

/// Custom: a 5×5 kernel (centered) applied to straight colors, divided by
/// `scale` and offset by `offset` (in 0–255 levels); alpha is kept.
pub fn custom(
    input: &ImageBuf,
    kernel: &[f32],
    scale: f32,
    offset: f32,
    out: IRect,
) -> EngineResult<ImageBuf> {
    if kernel.len() != CUSTOM_SIZE * CUSTOM_SIZE
        || !kernel.iter().all(|v| v.is_finite() && v.abs() <= 999.0)
        || !(scale.is_finite() && (1.0..=9999.0).contains(&scale))
        || !(offset.is_finite() && offset.abs() <= 9999.0)
    {
        return Err(EngineError::InvalidParameter(
            "custom kernel out of range".into(),
        ));
    }
    let half = (CUSTOM_SIZE / 2) as i32;
    let bias = offset / 255.0;
    let mut dst = ImageBuf::new(out)?;
    for_each_row(&mut dst, |y, row| {
        for (n, o) in row.chunks_exact_mut(4).enumerate() {
            let x = out.x + n as i32;
            let mut acc = [0.0f32; 3];
            for (j, krow) in kernel.chunks_exact(CUSTOM_SIZE).enumerate() {
                for (i, k) in krow.iter().enumerate() {
                    if *k == 0.0 {
                        continue;
                    }
                    let s = straight(input.get_clamped(x + i as i32 - half, y + j as i32 - half));
                    for c in 0..3 {
                        acc[c] += s[c] * k;
                    }
                }
            }
            let a = input.get_clamped(x, y)[3];
            for c in 0..3 {
                o[c] = (acc[c] / scale + bias).clamp(0.0, 1.0) * a;
            }
            o[3] = a;
        }
    });
    Ok(dst)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn checker(rect: IRect) -> ImageBuf {
        let mut b = ImageBuf::new(rect).expect("buffer");
        for y in rect.y..rect.bottom() {
            for x in rect.x..rect.right() {
                let v = if (x / 8 + y / 8) % 2 == 0 { 0.9 } else { 0.1 };
                b.set(x, y, [v, v * 0.5, 0.2, 1.0]);
            }
        }
        b
    }

    #[test]
    fn wind_streaks_downwind_only() {
        let r = IRect::new(0, 0, 64, 16);
        let mut img = ImageBuf::new(r).expect("buffer");
        img.fill([0.0, 0.0, 0.0, 1.0]);
        for y in 0..16 {
            for x in 20..24 {
                img.set(x, y, [1.0, 1.0, 1.0, 1.0]);
            }
        }
        let out = wind(&img, WindMethod::Wind, WindDirection::FromLeft, 1, r).expect("wind");
        let right: f32 = (0..16).map(|y| out.get(27, y)[0]).sum();
        let left: f32 = (0..16).map(|y| out.get(16, y)[0]).sum();
        assert!(right > 1.0 && left == 0.0, "{right} {left}");
        let stagger =
            wind(&img, WindMethod::Stagger, WindDirection::FromRight, 1, r).expect("stagger");
        assert!(
            stagger
                .data
                .chunks_exact(4)
                .all(|p| p[0] == 0.0 || p[0] == 1.0)
        );
    }

    #[test]
    fn tiles_without_offset_keep_the_image() {
        let r = IRect::new(0, 0, 40, 30);
        let img = checker(r);
        let out = tiles(
            &img,
            5,
            0.0,
            TileFill::Background,
            ([0.0; 3], [1.0; 3]),
            1,
            r,
        )
        .expect("tiles");
        assert_eq!(out.data, img.data);
        let moved = tiles(
            &img,
            5,
            0.3,
            TileFill::Foreground,
            ([1.0, 0.0, 0.0], [1.0; 3]),
            1,
            r,
        )
        .expect("tiles");
        assert!(
            moved
                .data
                .chunks_exact(4)
                .any(|p| p == [1.0, 0.0, 0.0, 1.0])
        );
    }

    #[test]
    fn extrude_draws_blocks_and_pyramids() {
        let r = IRect::new(0, 0, 64, 64);
        let img = checker(r);
        for kind in [ExtrudeKind::Blocks, ExtrudeKind::Pyramids] {
            let e = Extrude {
                kind,
                size: 8,
                depth: 20,
                random: false,
                solid_front: true,
                mask_incomplete: true,
                seed: 1,
            };
            let out = e.apply(&img, r).expect("extrude");
            assert_ne!(out.data, img.data, "{kind:?}");
            assert!(
                out.data
                    .chunks_exact(4)
                    .all(|p| p[3] == 1.0 && p.iter().all(|v| v.is_finite()))
            );
        }
        assert!(
            Extrude {
                kind: ExtrudeKind::Blocks,
                size: 1,
                depth: 1,
                random: true,
                solid_front: false,
                mask_incomplete: false,
                seed: 0
            }
            .validate()
            .is_err()
        );
    }

    #[test]
    fn diffuse_moves_pixels_by_one_at_most() {
        let r = IRect::new(0, 0, 32, 32);
        let img = checker(r);
        let out = diffuse(&img, DiffuseMode::Normal, 1, r).expect("diffuse");
        assert_ne!(out.data, img.data);
        for y in 1..31 {
            for x in 1..31 {
                let p = out.get(x, y);
                let near = (-1..=1).any(|dy| (-1..=1).any(|dx| img.get(x + dx, y + dy) == p));
                assert!(near);
            }
        }
        let dark = diffuse(&img, DiffuseMode::DarkenOnly, 1, r).expect("darken");
        for (a, b) in dark.data.chunks_exact(4).zip(img.data.chunks_exact(4)) {
            assert!(a[0] <= b[0]);
        }
    }

    #[test]
    fn glowing_edges_light_up_edges_only() {
        let r = IRect::new(0, 0, 32, 32);
        let img = checker(r);
        let out = glowing_edges(&img, 2, 6, 3, r).expect("glow");
        assert!(out.get(8, 3)[0] > 0.3);
        assert!(out.get(3, 3)[0] < 0.05);
    }

    #[test]
    fn custom_identity_and_offset() {
        let r = IRect::new(0, 0, 16, 16);
        let img = checker(r);
        let mut k = vec![0.0; 25];
        k[12] = 1.0;
        let same = custom(&img, &k, 1.0, 0.0, r).expect("custom");
        for (a, b) in same.data.iter().zip(&img.data) {
            assert!((a - b).abs() < 1e-6);
        }
        let brighter = custom(&img, &k, 1.0, 25.5, r).expect("custom");
        assert!((brighter.get(10, 2)[0] - (img.get(10, 2)[0] + 0.1)).abs() < 1e-5);
        assert!(custom(&img, &k[..9], 1.0, 0.0, r).is_err());
        assert!(custom(&img, &k, 0.0, 0.0, r).is_err());
    }
}
