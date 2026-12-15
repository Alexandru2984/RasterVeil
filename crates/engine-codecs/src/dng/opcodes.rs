//! DNG opcode lists (DNG 1.7.1 chapter 7) applied to linear images with
//! values in 0–1.

use super::tiff::Be;
use engine_core::error::EngineResult;
use engine_core::par::*;

pub struct Opcode {
    pub id: u32,
    pub optional: bool,
    pub params: Vec<u8>,
}

pub fn parse(list: &[u8]) -> EngineResult<Vec<Opcode>> {
    let mut r = Be::new(list);
    let n = r.u32()? as usize;
    let mut ops = Vec::with_capacity(n.min(256));
    for _ in 0..n {
        let id = r.u32()?;
        let _version = r.u32()?;
        let flags = r.u32()?;
        let size = r.u32()? as usize;
        ops.push(Opcode {
            id,
            optional: flags & 1 != 0,
            params: r.take(size)?.to_vec(),
        });
    }
    Ok(ops)
}

pub fn name(id: u32) -> &'static str {
    match id {
        1 => "WarpRectilinear",
        2 => "WarpFisheye",
        3 => "FixVignetteRadial",
        4 => "FixBadPixelsConstant",
        5 => "FixBadPixelsList",
        6 => "TrimBounds",
        7 => "MapTable",
        8 => "MapPolynomial",
        9 => "GainMap",
        10 => "DeltaPerRow",
        11 => "DeltaPerColumn",
        12 => "ScalePerRow",
        13 => "ScalePerColumn",
        14 => "WarpRectilinear2",
        _ => "unknown",
    }
}

/// An image of `planes` interleaved f32 planes.
pub struct Image {
    pub w: usize,
    pub h: usize,
    pub planes: usize,
    pub data: Vec<f32>,
}

/// A geometric warp: per plane, the position in the unwarped image that a
/// pixel of the warped image comes from.
#[derive(Clone, Debug)]
pub struct Warp {
    sets: Vec<[f64; 6]>,
    fisheye: bool,
    cx: f64,
    cy: f64,
    m: f64,
}

impl Warp {
    fn new(sets: Vec<[f64; 6]>, fisheye: bool, ncx: f64, ncy: f64, w: usize, h: usize) -> Self {
        // (x0, y0) and (x1, y1): the top-left and bottom-right pixels.
        let (x1, y1) = ((w.max(1) - 1) as f64, (h.max(1) - 1) as f64);
        let (cx, cy) = (ncx * x1, ncy * y1);
        let mx = cx.abs().max((x1 - cx).abs());
        let my = cy.abs().max((y1 - cy).abs());
        Warp {
            sets,
            fisheye,
            cx,
            cy,
            m: mx.hypot(my).max(1e-9),
        }
    }

    pub fn source(&self, plane: usize, x: f64, y: f64) -> (f64, f64) {
        let k = self.sets[plane.min(self.sets.len() - 1)];
        let (dx, dy) = ((x - self.cx) / self.m, (y - self.cy) / self.m);
        let r2 = dx * dx + dy * dy;
        if self.fisheye {
            let r = r2.sqrt();
            let f = if r < 1e-12 {
                k[0]
            } else {
                let t = r.atan();
                let t2 = t * t;
                t * (k[0] + t2 * (k[1] + t2 * (k[2] + t2 * k[3]))) / r
            };
            (self.cx + self.m * f * dx, self.cy + self.m * f * dy)
        } else {
            let f = k[0] + r2 * (k[1] + r2 * (k[2] + r2 * k[3]));
            let xt = k[4] * 2.0 * dx * dy + k[5] * (r2 + 2.0 * dx * dx);
            let yt = k[5] * 2.0 * dx * dy + k[4] * (r2 + 2.0 * dy * dy);
            (
                self.cx + self.m * (f * dx + xt),
                self.cy + self.m * (f * dy + yt),
            )
        }
    }
}

impl Warp {
    /// The first three planes of `img` at the source of pixel (x, y); one
    /// source position and one set of weights when every plane shares the
    /// warp.
    #[inline]
    pub fn sample_all(&self, img: &Image, x: usize, y: usize) -> [f32; 3] {
        let n = img.planes.min(3);
        let mut c = [0f32; 3];
        if self.sets.len() == 1 {
            let (sx, sy) = self.source(0, x as f64, y as f64);
            let sx = sx.clamp(0.0, (img.w - 1) as f64);
            let sy = sy.clamp(0.0, (img.h - 1) as f64);
            let (x0, y0) = (sx.floor() as usize, sy.floor() as usize);
            let (x1, y1) = ((x0 + 1).min(img.w - 1), (y0 + 1).min(img.h - 1));
            let (fx, fy) = ((sx - x0 as f64) as f32, (sy - y0 as f64) as f32);
            let p = img.planes;
            let (i00, i01) = ((y0 * img.w + x0) * p, (y0 * img.w + x1) * p);
            let (i10, i11) = ((y1 * img.w + x0) * p, (y1 * img.w + x1) * p);
            let d = &img.data;
            for k in 0..n {
                let top = d[i00 + k] + (d[i01 + k] - d[i00 + k]) * fx;
                let bot = d[i10 + k] + (d[i11 + k] - d[i10 + k]) * fx;
                c[k] = top + (bot - top) * fy;
            }
        } else {
            for (k, v) in c.iter_mut().enumerate().take(n) {
                let (sx, sy) = self.source(k, x as f64, y as f64);
                *v = sample(img, k, sx, sy);
            }
        }
        if n == 1 {
            c = [c[0]; 3];
        }
        c
    }
}

/// Bilinear sample of plane `p` at (x, y), clamped to the image.
pub fn sample(img: &Image, p: usize, x: f64, y: f64) -> f32 {
    let x = x.clamp(0.0, (img.w - 1) as f64);
    let y = y.clamp(0.0, (img.h - 1) as f64);
    let (x0, y0) = (x.floor() as usize, y.floor() as usize);
    let (x1, y1) = ((x0 + 1).min(img.w - 1), (y0 + 1).min(img.h - 1));
    let (fx, fy) = ((x - x0 as f64) as f32, (y - y0 as f64) as f32);
    let at = |xx: usize, yy: usize| img.data[(yy * img.w + xx) * img.planes + p];
    let top = at(x0, y0) + (at(x1, y0) - at(x0, y0)) * fx;
    let bot = at(x0, y1) + (at(x1, y1) - at(x0, y1)) * fx;
    top + (bot - top) * fy
}

/// Area of an opcode: bounds, planes and pitches.
struct Area {
    top: usize,
    left: usize,
    bottom: usize,
    right: usize,
    plane: usize,
    planes: usize,
    row_pitch: usize,
    col_pitch: usize,
}

impl Area {
    fn read(r: &mut Be, img: &Image) -> EngineResult<Area> {
        let (top, left, bottom, right) = (r.u32()?, r.u32()?, r.u32()?, r.u32()?);
        let (plane, planes) = (r.u32()? as usize, r.u32()? as usize);
        let (row_pitch, col_pitch) = (r.u32()?.max(1) as usize, r.u32()?.max(1) as usize);
        let plane = plane.min(img.planes);
        Ok(Area {
            top: (top as usize).min(img.h),
            left: (left as usize).min(img.w),
            bottom: (bottom as usize).min(img.h),
            right: (right as usize).min(img.w),
            plane,
            planes: planes.min(img.planes - plane),
            row_pitch,
            col_pitch,
        })
    }

    fn rows(&self) -> impl Iterator<Item = usize> + '_ {
        (self.top..self.bottom).step_by(self.row_pitch)
    }

    fn cols(&self) -> impl Iterator<Item = usize> + '_ {
        (self.left..self.right).step_by(self.col_pitch)
    }

    /// Applies `f(row index, col index, value)` to every affected sample.
    fn each(&self, img: &mut Image, f: impl Fn(usize, usize, usize, f32) -> f32 + Sync + Send) {
        let (w, planes) = (img.w, img.planes);
        let mut row_index = vec![usize::MAX; img.h];
        for (i, y) in self.rows().enumerate() {
            row_index[y] = i;
        }
        let cols: Vec<(usize, usize)> = self.cols().enumerate().collect();
        let row_len = w * planes;
        rows_mut(&mut img.data, row_len, img.w * img.h, |y, row| {
            let ri = row_index[y];
            if ri == usize::MAX {
                return;
            }
            for &(ci, x) in &cols {
                for p in self.plane..self.plane + self.planes {
                    let v = &mut row[x * planes + p];
                    *v = f(ri, ci, p - self.plane, *v).clamp(0.0, 1.0);
                }
            }
        });
    }
}

/// Applies the opcodes of a list in order. A warp that ends the list is
/// returned to be applied while sampling; any other warp is applied at
/// once. Opcodes that cannot be applied are reported in `warnings`.
pub fn apply(
    ops: &[Opcode],
    img: &mut Image,
    warnings: &mut Vec<String>,
) -> EngineResult<Option<Warp>> {
    for (i, op) in ops.iter().enumerate() {
        let mut r = Be::new(&op.params);
        match op.id {
            1 | 2 => {
                let n = r.u32()? as usize;
                if n == 0 || (n != 1 && n != img.planes) {
                    warnings.push("Skipped a lens warp with a bad plane count.".into());
                    continue;
                }
                let mut sets = Vec::with_capacity(n);
                for _ in 0..n {
                    let mut k = [0.0; 6];
                    let count = if op.id == 1 { 6 } else { 4 };
                    for v in k.iter_mut().take(count) {
                        *v = r.f64()?;
                    }
                    sets.push(k);
                }
                let (cx, cy) = (r.f64()?, r.f64()?);
                let warp = Warp::new(sets, op.id == 2, cx, cy, img.w, img.h);
                if i + 1 == ops.len() {
                    return Ok(Some(warp));
                }
                *img = warped(img, &warp);
            }
            3 => {
                let mut k = [0.0f64; 5];
                for v in k.iter_mut() {
                    *v = r.f64()?;
                }
                let (ncx, ncy) = (r.f64()?, r.f64()?);
                let (x1, y1) = ((img.w - 1) as f64, (img.h - 1) as f64);
                let (cx, cy) = (ncx * x1, ncy * y1);
                let m = cx
                    .abs()
                    .max((x1 - cx).abs())
                    .hypot(cy.abs().max((y1 - cy).abs()))
                    .max(1e-9);
                let (w, planes) = (img.w, img.planes);
                rows_mut(&mut img.data, w * planes, img.w * img.h, |y, row| {
                    let dy = (y as f64 - cy) / m;
                    for (x, px) in row.chunks_exact_mut(planes).enumerate() {
                        let dx = (x as f64 - cx) / m;
                        let r2 = dx * dx + dy * dy;
                        let g =
                            1.0 + r2 * (k[0] + r2 * (k[1] + r2 * (k[2] + r2 * (k[3] + r2 * k[4]))));
                        for v in px.iter_mut() {
                            *v = (*v * g as f32).clamp(0.0, 1.0);
                        }
                    }
                });
            }
            7 => {
                let a = Area::read(&mut r, img)?;
                let n = r.u32()? as usize;
                let table: Vec<f32> = (0..n)
                    .map(|_| r.u16().map(|v| v as f32 / 65535.0))
                    .collect::<EngineResult<_>>()?;
                if table.is_empty() {
                    continue;
                }
                a.each(img, |_, _, _, v| {
                    let i = (v.clamp(0.0, 1.0) * 65535.0).round() as usize;
                    table[i.min(table.len() - 1)]
                });
            }
            8 => {
                let a = Area::read(&mut r, img)?;
                let degree = (r.u32()? as usize).min(8);
                let c: Vec<f64> = (0..=degree).map(|_| r.f64()).collect::<EngineResult<_>>()?;
                a.each(img, |_, _, _, v| {
                    let x = v as f64;
                    c.iter().rev().fold(0.0, |acc, k| acc * x + k) as f32
                });
            }
            9 => {
                let a = Area::read(&mut r, img)?;
                let (pv, ph) = (r.u32()? as usize, r.u32()? as usize);
                let (sv, sh) = (r.f64()?, r.f64()?);
                let (ov, oh) = (r.f64()?, r.f64()?);
                let mp = r.u32()? as usize;
                let count = pv
                    .checked_mul(ph)
                    .and_then(|v| v.checked_mul(mp))
                    .filter(|v| *v > 0 && *v <= 1 << 22);
                let Some(count) = count else {
                    warnings.push("Skipped a gain map with a bad size.".into());
                    continue;
                };
                let gains: Vec<f32> = (0..count).map(|_| r.f32()).collect::<EngineResult<_>>()?;
                let (fh, fw) = (img.h as f64, img.w as f64);
                let rows: Vec<f64> = a.rows().map(|y| index(y as f64 / fh, ov, sv, pv)).collect();
                let cols: Vec<f64> = a.cols().map(|x| index(x as f64 / fw, oh, sh, ph)).collect();
                a.each(img, |ri, ci, p, v| {
                    let plane = p.min(mp - 1);
                    let (y, x) = (rows[ri], cols[ci]);
                    let (y0, x0) = (y.floor() as usize, x.floor() as usize);
                    let (y1, x1) = ((y0 + 1).min(pv - 1), (x0 + 1).min(ph - 1));
                    let (fy, fx) = ((y - y0 as f64) as f32, (x - x0 as f64) as f32);
                    let g = |yy: usize, xx: usize| gains[(yy * ph + xx) * mp + plane];
                    let top = g(y0, x0) + (g(y0, x1) - g(y0, x0)) * fx;
                    let bot = g(y1, x0) + (g(y1, x1) - g(y1, x0)) * fx;
                    v * (top + (bot - top) * fy)
                });
            }
            10..=13 => {
                let a = Area::read(&mut r, img)?;
                let n = r.u32()? as usize;
                let expected = if op.id % 2 == 0 {
                    a.rows().count()
                } else {
                    a.cols().count()
                };
                if n != expected {
                    warnings.push(format!("Skipped {} with a bad count.", name(op.id)));
                    continue;
                }
                let vals: Vec<f32> = (0..n).map(|_| r.f32()).collect::<EngineResult<_>>()?;
                let id = op.id;
                a.each(img, |ri, ci, _, v| match id {
                    10 => v + vals[ri],
                    11 => v + vals[ci],
                    12 => v * vals[ri],
                    _ => v * vals[ci],
                });
            }
            id => {
                let what = name(id);
                warnings.push(if op.optional {
                    format!("Skipped the optional {what} correction ({id}).")
                } else {
                    format!("The {what} correction ({id}) is not supported and was not applied.")
                });
            }
        }
    }
    Ok(None)
}

/// Map index of a relative coordinate, clamped to the map.
fn index(rel: f64, origin: f64, spacing: f64, points: usize) -> f64 {
    if points < 2 || spacing <= 0.0 {
        return 0.0;
    }
    ((rel - origin) / spacing).clamp(0.0, (points - 1) as f64)
}

pub fn warped(img: &Image, warp: &Warp) -> Image {
    let mut out = Image {
        w: img.w,
        h: img.h,
        planes: img.planes,
        data: vec![0.0; img.data.len()],
    };
    let planes = img.planes;
    rows_mut(&mut out.data, img.w * planes, img.w * img.h, |y, row| {
        for (x, px) in row.chunks_exact_mut(planes).enumerate() {
            for (p, v) in px.iter_mut().enumerate() {
                let (sx, sy) = warp.source(p, x as f64, y as f64);
                *v = sample(img, p, sx, sy);
            }
        }
    });
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn op(id: u32, params: Vec<u8>) -> Vec<u8> {
        let mut v = Vec::new();
        for x in [id, 0x0103_0000, 0, params.len() as u32] {
            v.extend_from_slice(&x.to_be_bytes());
        }
        v.extend_from_slice(&params);
        v
    }

    fn list(ops: &[Vec<u8>]) -> Vec<u8> {
        let mut v = (ops.len() as u32).to_be_bytes().to_vec();
        for o in ops {
            v.extend_from_slice(o);
        }
        v
    }

    fn area(w: u32, h: u32, plane: u32, planes: u32, pitch: u32) -> Vec<u8> {
        [0, 0, h, w, plane, planes, pitch, pitch]
            .iter()
            .flat_map(|v| v.to_be_bytes())
            .collect()
    }

    fn flat(w: usize, h: usize, planes: usize, v: f32) -> Image {
        Image {
            w,
            h,
            planes,
            data: vec![v; w * h * planes],
        }
    }

    #[test]
    fn gain_map_interpolates_and_respects_pitch() {
        // 2×1 map: gain 1 at the left edge, 2 at the right.
        let mut p = area(8, 4, 0, 1, 1);
        p.truncate(24);
        p.extend_from_slice(&2u32.to_be_bytes()); // row pitch
        p.extend_from_slice(&1u32.to_be_bytes()); // col pitch
        for v in [1u32, 2] {
            p.extend_from_slice(&v.to_be_bytes()); // points V, H
        }
        for v in [1.0f64, 0.875, 0.0, 0.0] {
            p.extend_from_slice(&v.to_be_bytes()); // spacing V, H; origin V, H
        }
        p.extend_from_slice(&1u32.to_be_bytes());
        for g in [1.0f32, 2.0] {
            p.extend_from_slice(&g.to_be_bytes());
        }
        let ops = parse(&list(&[op(9, p)])).expect("parse");
        let mut img = flat(8, 4, 1, 0.25);
        let mut warnings = Vec::new();
        apply(&ops, &mut img, &mut warnings).expect("apply");
        assert!(warnings.is_empty());
        assert!((img.data[0] - 0.25).abs() < 1e-6);
        assert!((img.data[7] - 0.5).abs() < 1e-4, "{}", img.data[7]);
        // Odd rows are skipped by the row pitch.
        assert_eq!(img.data[8 + 7], 0.25);
    }

    #[test]
    fn polynomial_table_and_per_row_ops_clip() {
        let mut p = area(4, 2, 0, 1, 1);
        p.extend_from_slice(&1u32.to_be_bytes());
        for c in [0.1f64, 2.0] {
            p.extend_from_slice(&c.to_be_bytes());
        }
        let mut s = area(4, 2, 0, 1, 1);
        s.extend_from_slice(&2u32.to_be_bytes());
        for v in [1.0f32, 3.0] {
            s.extend_from_slice(&v.to_be_bytes());
        }
        let ops = parse(&list(&[op(8, p), op(12, s)])).expect("parse");
        let mut img = flat(4, 2, 1, 0.2);
        apply(&ops, &mut img, &mut Vec::new()).expect("apply");
        assert!((img.data[0] - 0.5).abs() < 1e-6);
        assert_eq!(img.data[4], 1.0, "row 1 scaled by 3 and clipped");
    }

    #[test]
    fn rectilinear_warp_identity_and_radial() {
        let id = Warp::new(
            vec![[1.0, 0.0, 0.0, 0.0, 0.0, 0.0]],
            false,
            0.5,
            0.5,
            101,
            51,
        );
        let (x, y) = id.source(0, 13.0, 40.0);
        assert!((x - 13.0).abs() < 1e-9 && (y - 40.0).abs() < 1e-9);
        // Barrel correction pulls corners from further out.
        let w = Warp::new(
            vec![[1.0, 0.1, 0.0, 0.0, 0.0, 0.0]],
            false,
            0.5,
            0.5,
            101,
            51,
        );
        let (cx, _) = w.source(0, 50.0, 25.0);
        assert!((cx - 50.0).abs() < 1e-9, "center stays");
        let (x, y) = w.source(0, 0.0, 0.0);
        assert!(x < 0.0 && y < 0.0);
        // A warp in the middle of a list is applied immediately; at the
        // end it is returned.
        let mut wp = 1u32.to_be_bytes().to_vec();
        for v in [1.0f64, 0.0, 0.0, 0.0, 0.0, 0.0, 0.5, 0.5] {
            wp.extend_from_slice(&v.to_be_bytes());
        }
        let ops = parse(&list(&[op(1, wp)])).expect("parse");
        let mut img = flat(4, 4, 3, 0.5);
        assert!(
            apply(&ops, &mut img, &mut Vec::new())
                .expect("apply")
                .is_some()
        );
    }

    #[test]
    fn unsupported_opcodes_warn() {
        let ops = parse(&list(&[op(6, vec![0; 16]), op(99, vec![])])).expect("parse");
        let mut warnings = Vec::new();
        apply(&ops, &mut flat(2, 2, 1, 0.5), &mut warnings).expect("apply");
        assert_eq!(warnings.len(), 2);
        assert!(parse(&[0, 0, 0, 2, 0, 0]).is_err(), "truncated list");
    }
}
