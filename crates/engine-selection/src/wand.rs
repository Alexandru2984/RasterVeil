//! Magic wand and color range selection.

use engine_core::geom::IRect;
use engine_core::mask::MaskGrid;
use serde::{Deserialize, Serialize};

/// Source of straight-alpha RGBA8 pixels for sampling.
pub trait PixelSource {
    fn rect(&self) -> IRect;
    fn get(&mut self, x: i32, y: i32) -> [u8; 4];
}

/// Simple in-memory source (tests, small regions).
pub struct BufferSource {
    pub rect: IRect,
    pub data: Vec<u8>,
}

impl PixelSource for BufferSource {
    fn rect(&self) -> IRect {
        self.rect
    }
    fn get(&mut self, x: i32, y: i32) -> [u8; 4] {
        if !self.rect.contains(x, y) {
            return [0; 4];
        }
        let i = (((y - self.rect.y) * self.rect.w + (x - self.rect.x)) * 4) as usize;
        [
            self.data[i],
            self.data[i + 1],
            self.data[i + 2],
            self.data[i + 3],
        ]
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub struct WandOptions {
    /// Tolerance in 8-bit levels (0..=255).
    pub tolerance: u8,
    pub contiguous: bool,
    pub anti_alias: bool,
}

#[inline]
fn within(a: [u8; 4], b: [u8; 4], tol: i32) -> bool {
    (0..4).all(|k| (a[k] as i32 - b[k] as i32).abs() <= tol)
}

/// Magic wand selection from seed `(x, y)`.
pub fn magic_wand(src: &mut dyn PixelSource, x: i32, y: i32, opts: WandOptions) -> MaskGrid {
    let rect = src.rect();
    let mut out = MaskGrid::new(0);
    if !rect.contains(x, y) {
        return out;
    }
    let seed = src.get(x, y);
    let tol = opts.tolerance as i32;
    let (w, h) = (rect.w as usize, rect.h as usize);
    let mut sel = vec![0u8; w * h];
    if opts.contiguous {
        // Scanline flood fill.
        let mut visited = vec![false; w * h];
        let mut stack = vec![(x, y)];
        while let Some((sx, sy)) = stack.pop() {
            let row = (sy - rect.y) as usize;
            let mut l = sx;
            while l > rect.x
                && !visited[row * w + (l - 1 - rect.x) as usize]
                && within(src.get(l - 1, sy), seed, tol)
            {
                l -= 1;
            }
            let mut r = sx;
            while r + 1 < rect.right()
                && !visited[row * w + (r + 1 - rect.x) as usize]
                && within(src.get(r + 1, sy), seed, tol)
            {
                r += 1;
            }
            if visited[row * w + (sx - rect.x) as usize] || !within(src.get(sx, sy), seed, tol) {
                continue;
            }
            for px in l..=r {
                let i = row * w + (px - rect.x) as usize;
                visited[i] = true;
                sel[i] = 255;
            }
            for ny in [sy - 1, sy + 1] {
                if ny < rect.y || ny >= rect.bottom() {
                    continue;
                }
                let nrow = (ny - rect.y) as usize;
                let mut px = l;
                while px <= r {
                    let i = nrow * w + (px - rect.x) as usize;
                    if !visited[i] && within(src.get(px, ny), seed, tol) {
                        stack.push((px, ny));
                        // Skip the rest of this run; the pushed seed expands it.
                        while px <= r && within(src.get(px, ny), seed, tol) {
                            px += 1;
                        }
                    } else {
                        px += 1;
                    }
                }
            }
        }
    } else {
        for yy in 0..h {
            for xx in 0..w {
                if within(src.get(rect.x + xx as i32, rect.y + yy as i32), seed, tol) {
                    sel[yy * w + xx] = 255;
                }
            }
        }
    }
    if opts.anti_alias {
        antialias_edges(&mut sel, w, h);
    }
    out.write_u8(rect, &sel, |_, n| n);
    out
}

/// Softens binary edges with a 3×3 average applied only at boundary pixels.
fn antialias_edges(sel: &mut [u8], w: usize, h: usize) {
    let src = sel.to_vec();
    for y in 0..h {
        for x in 0..w {
            let v = src[y * w + x];
            let mut sum = 0u32;
            let mut n = 0u32;
            let mut edge = false;
            for dy in -1i32..=1 {
                for dx in -1i32..=1 {
                    let (nx, ny) = (x as i32 + dx, y as i32 + dy);
                    if nx < 0 || ny < 0 || nx >= w as i32 || ny >= h as i32 {
                        continue;
                    }
                    let nv = src[ny as usize * w + nx as usize];
                    edge |= nv != v;
                    sum += nv as u32;
                    n += 1;
                }
            }
            if edge && v == 255 {
                sel[y * w + x] = ((sum + n / 2) / n).max(128) as u8;
            }
        }
    }
}

/// Color range: soft selection of pixels near `color`, with linear falloff
/// over `fuzziness` (8-bit levels, Euclidean RGB distance).
pub fn color_range(src: &mut dyn PixelSource, color: [u8; 3], fuzziness: f32) -> MaskGrid {
    let rect = src.rect();
    let (w, h) = (rect.w as usize, rect.h as usize);
    let fz = fuzziness.clamp(0.0, 442.0).max(0.5);
    let mut sel = vec![0u8; w * h];
    for yy in 0..h {
        for xx in 0..w {
            let p = src.get(rect.x + xx as i32, rect.y + yy as i32);
            if p[3] == 0 {
                continue;
            }
            let d = ((p[0] as f32 - color[0] as f32).powi(2)
                + (p[1] as f32 - color[1] as f32).powi(2)
                + (p[2] as f32 - color[2] as f32).powi(2))
            .sqrt();
            let v = (1.0 - d / fz).clamp(0.0, 1.0) * (p[3] as f32 / 255.0);
            sel[yy * w + xx] = (v * 255.0 + 0.5) as u8;
        }
    }
    let mut out = MaskGrid::new(0);
    out.write_u8(rect, &sel, |_, n| n);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn two_regions() -> BufferSource {
        // Left half red, right half blue, a red island at (35,5) inside blue.
        let rect = IRect::new(0, 0, 40, 10);
        let mut data = vec![0u8; 40 * 10 * 4];
        for y in 0..10 {
            for x in 0..40 {
                let red = x < 20 || (x == 35 && y == 5);
                let i = (y * 40 + x) * 4;
                data[i..i + 4].copy_from_slice(if red {
                    &[250, 0, 0, 255]
                } else {
                    &[0, 0, 250, 255]
                });
            }
        }
        BufferSource { rect, data }
    }

    #[test]
    fn contiguous_vs_global() {
        let mut s = two_regions();
        let opts = WandOptions {
            tolerance: 32,
            contiguous: true,
            anti_alias: false,
        };
        let m = magic_wand(&mut s, 2, 2, opts);
        assert_eq!(m.get(19, 9), 255);
        assert_eq!(m.get(20, 0), 0);
        assert_eq!(m.get(35, 5), 0, "island is not connected");
        let g = magic_wand(
            &mut s,
            2,
            2,
            WandOptions {
                contiguous: false,
                ..opts
            },
        );
        assert_eq!(g.get(35, 5), 255);
    }

    #[test]
    fn color_range_soft() {
        let mut s = two_regions();
        let m = color_range(&mut s, [250, 0, 0], 40.0);
        assert_eq!(m.get(0, 0), 255);
        assert_eq!(m.get(30, 0), 0);
    }
}
