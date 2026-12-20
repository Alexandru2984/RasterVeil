//! Develops DNG raw data into rendered RGB, following the DNG 1.7.1
//! processing model (chapter 6) and the DNG SDK's baseline rendering:
//! linearization, demosaicing, the camera profile (color and forward
//! matrices, hue/saturation map, look table, tone curve), the default crop
//! and the orientation.

use super::opcodes::{Image, Warp};
use super::raw::{RawImage, Samples};
use super::tiff::{Entry, Ifd, Tiff};
use engine_color::ColorSpace;
use engine_color::adapt::{self, D50_XY, D65_XY, IDENTITY, Mat3};
use engine_core::error::{EngineError, EngineResult};
use engine_core::par::*;

pub fn bad(msg: impl std::fmt::Display) -> EngineError {
    EngineError::Decode(format!("DNG: {msg}"))
}

/// Clips to 0–1, with NaN (from damaged float data) as 0.
#[inline]
fn unit(v: f32) -> f32 {
    if v >= 0.0 { v.min(1.0) } else { 0.0 }
}

/// Tag lookup: the raw IFD first, then IFD 0.
pub struct Tags<'a, 'b> {
    pub t: &'b Tiff<'a>,
    pub raw: &'b Ifd,
    pub main: &'b Ifd,
}

impl<'a> Tags<'a, '_> {
    fn entry(&self, tag: u16) -> Option<&Entry> {
        self.raw.get(tag).or_else(|| self.main.get(tag))
    }

    pub fn reals(&self, tag: u16) -> EngineResult<Option<Vec<f64>>> {
        self.entry(tag).map(|e| self.t.reals(e)).transpose()
    }

    pub fn uints(&self, tag: u16) -> EngineResult<Option<Vec<u32>>> {
        self.entry(tag).map(|e| self.t.uints(e)).transpose()
    }

    pub fn uint(&self, tag: u16) -> EngineResult<Option<u32>> {
        Ok(self.uints(tag)?.and_then(|v| v.first().copied()))
    }

    pub fn bytes(&self, tag: u16) -> EngineResult<Option<&'a [u8]>> {
        self.entry(tag).map(|e| self.t.raw(e)).transpose()
    }
}

/// Maps stored samples to linear values in 0–1 (linearization table, black
/// subtraction, white scaling) and crops to the active area.
pub fn linearize(raw: &RawImage, tags: &Tags, warnings: &mut Vec<String>) -> EngineResult<Image> {
    let (w, h, spp) = (raw.width, raw.height, raw.spp);
    let (top, left, bottom, right) = match tags.uints(50829)? {
        Some(a) if a.len() >= 4 => (a[0] as usize, a[1] as usize, a[2] as usize, a[3] as usize),
        _ => (0, 0, h, w),
    };
    if !(top < bottom && left < right && bottom <= h && right <= w) {
        return Err(bad("bad active area"));
    }
    let (aw, ah) = (right - left, bottom - top);
    let (rr, rc) = match tags.uints(50713)? {
        Some(d) if d.len() >= 2 => (d[0] as usize, d[1] as usize),
        _ => (1, 1),
    };
    if !(1..=64).contains(&rr) || !(1..=64).contains(&rc) {
        return Err(bad("bad black level pattern"));
    }
    let n = rr * rc * spp;
    let black: Vec<f64> = match tags.reals(50714)? {
        None => vec![0.0; n],
        Some(v) if v.len() == n => v,
        Some(v) if v.len() == 1 => vec![v[0]; n],
        Some(_) => return Err(bad("bad BlackLevel")),
    };
    let mut delta = |tag: u16, len: usize, what: &str| -> EngineResult<Vec<f32>> {
        Ok(match tags.reals(tag)? {
            Some(v) if v.len() == len => v.into_iter().map(|x| x as f32).collect(),
            Some(_) => {
                warnings.push(format!(
                    "Ignored a {what} black level delta of the wrong length."
                ));
                Vec::new()
            }
            None => Vec::new(),
        })
    };
    let dh = delta(50715, aw, "column")?;
    let dv = delta(50716, ah, "row")?;
    let default_white = if raw.float {
        1.0
    } else {
        ((1u64 << raw.bits) - 1) as f64
    };
    let white: Vec<f64> = match tags.reals(50717)? {
        None => vec![default_white; spp],
        Some(v) if v.len() == spp => v,
        Some(v) if v.len() == 1 => vec![v[0]; spp],
        Some(_) => return Err(bad("bad WhiteLevel")),
    };
    let max_of = |v: &[f32]| v.iter().copied().fold(f32::NEG_INFINITY, f32::max);
    let dmax = if dh.is_empty() { 0.0 } else { max_of(&dh) }
        + if dv.is_empty() { 0.0 } else { max_of(&dv) };
    let mut scale = vec![0f32; spp];
    for s in 0..spp {
        let bmax = (0..rr * rc)
            .map(|i| black[i * spp + s])
            .fold(f64::NEG_INFINITY, f64::max)
            + dmax as f64;
        let range = white[s] - bmax;
        if !range.is_finite() || range <= 0.0 {
            return Err(bad("white level is not above the black level"));
        }
        scale[s] = (1.0 / range) as f32;
    }
    let table: Option<Vec<f32>> = if raw.float {
        None
    } else {
        tags.uints(50712)?
            .filter(|t| !t.is_empty())
            .map(|t| t.into_iter().map(|v| v as f32).collect())
    };
    let p = Lin {
        w,
        spp,
        top,
        left,
        rr,
        rc,
        black: black.iter().map(|v| *v as f32).collect(),
        dh,
        dv,
        scale,
    };
    let mut data = vec![0f32; aw * ah * spp];
    match &raw.samples {
        Samples::U16(src) => match &table {
            Some(t) => {
                let last = t.len() - 1;
                lin_rows(src, |v: u16| t[(v as usize).min(last)], &p, &mut data, aw)
            }
            None => lin_rows(src, |v: u16| v as f32, &p, &mut data, aw),
        },
        Samples::F32(src) => lin_rows(src, |v: f32| v, &p, &mut data, aw),
    }
    Ok(Image {
        w: aw,
        h: ah,
        planes: spp,
        data,
    })
}

struct Lin {
    w: usize,
    spp: usize,
    top: usize,
    left: usize,
    rr: usize,
    rc: usize,
    black: Vec<f32>,
    dh: Vec<f32>,
    dv: Vec<f32>,
    scale: Vec<f32>,
}

fn lin_rows<T: Copy + Sync>(
    src: &[T],
    get: impl Fn(T) -> f32 + Sync + Send,
    p: &Lin,
    out: &mut [f32],
    aw: usize,
) {
    let spp = p.spp;
    let ah = out.len() / (aw * spp);
    rows_mut(out, aw * spp, aw * ah, |y, row| {
        let src_row = &src[((p.top + y) * p.w + p.left) * spp..][..aw * spp];
        let brow = (y % p.rr) * p.rc * spp;
        let dvy = p.dv.get(y).copied().unwrap_or(0.0);
        for x in 0..aw {
            let b = brow + (x % p.rc) * spp;
            let d = dvy + p.dh.get(x).copied().unwrap_or(0.0);
            for s in 0..spp {
                let v = (get(src_row[x * spp + s]) - p.black[b + s] - d) * p.scale[s];
                row[x * spp + s] = unit(v);
            }
        }
    });
}

/// A color filter array: the plane each pattern position samples.
pub struct Cfa {
    rows: usize,
    cols: usize,
    plane: Vec<usize>,
    /// Number of color planes, and the plane holding green when there is
    /// one.
    colors: usize,
    green: Option<usize>,
}

impl Cfa {
    /// Builds a CFA from explicit dimensions and color indices (`0=R, 1=G, 2=B`).
    pub fn from_pattern(rows: usize, cols: usize, pattern: &[u8]) -> EngineResult<Cfa> {
        if !(1..=16).contains(&rows) || !(1..=16).contains(&cols) || pattern.len() < rows * cols {
            return Err(bad("bad CFA pattern"));
        }
        let plane: Vec<usize> = pattern[..rows * cols]
            .iter()
            .map(|&c| {
                if c < 3 {
                    Ok(c as usize)
                } else {
                    Err(bad("CFA pattern uses an unknown color"))
                }
            })
            .collect::<EngineResult<Vec<_>>>()?;
        if !(0..3).all(|p| plane.contains(&p)) {
            return Err(bad("CFA pattern misses a color"));
        }
        Ok(Cfa {
            rows,
            cols,
            plane,
            colors: 3,
            green: Some(1),
        })
    }

    pub fn read(tags: &Tags) -> EngineResult<Cfa> {
        if tags.uint(50711)?.unwrap_or(1) != 1 {
            return Err(bad("staggered sensor layouts are not supported"));
        }
        let dims = tags
            .uints(33421)?
            .filter(|d| d.len() >= 2)
            .ok_or_else(|| bad("missing CFA pattern size"))?;
        let (rows, cols) = (dims[0] as usize, dims[1] as usize);
        if !(1..=16).contains(&rows) || !(1..=16).contains(&cols) {
            return Err(bad("bad CFA pattern size"));
        }
        let pattern = tags
            .bytes(33422)?
            .filter(|p| p.len() >= rows * cols)
            .ok_or_else(|| bad("missing CFA pattern"))?;
        let colors: Vec<u8> = tags
            .bytes(50710)?
            .map(|c| c.to_vec())
            .unwrap_or_else(|| vec![0, 1, 2]);
        if colors.is_empty() || colors.len() > 4 {
            return Err(bad("bad CFA plane colors"));
        }
        let plane = pattern[..rows * cols]
            .iter()
            .map(|c| {
                colors
                    .iter()
                    .position(|p| p == c)
                    .ok_or_else(|| bad("CFA pattern uses an unknown color"))
            })
            .collect::<EngineResult<Vec<_>>>()?;
        if (0..colors.len()).any(|p| !plane.contains(&p)) {
            return Err(bad("CFA pattern misses a color"));
        }
        let green = if colors.len() == 3 {
            colors.iter().position(|c| *c == 1)
        } else {
            None
        };
        Ok(Cfa {
            rows,
            cols,
            plane,
            colors: colors.len(),
            green,
        })
    }

    fn at(&self, y: usize, x: usize) -> usize {
        self.plane[(y % self.rows) * self.cols + x % self.cols]
    }

    /// The 2×2 Bayer phase: (row, column) of red, when this is RGGB-like.
    fn bayer(&self) -> Option<(usize, usize)> {
        let g = self.green?;
        if self.rows != 2 || self.cols != 2 || self.colors != 3 {
            return None;
        }
        if !(self.at(0, 0) == g && self.at(1, 1) == g || self.at(0, 1) == g && self.at(1, 0) == g) {
            return None;
        }
        // The kernels treat both non-green colors alike: call either "red".
        let red = (0..3).find(|p| *p != g)?;
        (0..4)
            .map(|i| (i / 2, i % 2))
            .find(|&(y, x)| self.at(y, x) == red)
    }
}

/// Reflects an index into 0..n without repeating the edge sample, which
/// keeps the CFA phase of a 2×2 pattern.
#[inline]
fn reflect(i: isize, n: usize) -> usize {
    let n = n as isize;
    let r = if i < 0 {
        -i
    } else if i >= n {
        2 * (n - 1) - i
    } else {
        i
    };
    r.clamp(0, n - 1) as usize
}

/// Interpolates the missing colors of a one-plane CFA image.
pub fn demosaic(img: &Image, cfa: &Cfa) -> Image {
    match cfa.bayer() {
        Some(phase) => malvar(img, cfa, phase),
        None => generic(img, cfa),
    }
}

/// Malvar, He and Cutler (2004), "High-quality linear interpolation for
/// demosaicing of Bayer-patterned color images": bilinear interpolation
/// corrected by the Laplacian of the sampled color (5×5 kernels).
fn malvar(img: &Image, cfa: &Cfa, (ry, rx): (usize, usize)) -> Image {
    let (w, h) = (img.w, img.h);
    let g = cfa.green.unwrap_or(1);
    let (rp, bp) = (cfa.at(ry, rx), cfa.at(ry + 1, rx + 1));
    let mut out = vec![0f32; w * h * 3];
    let d = &img.data;
    rows_mut(&mut out, w * 3, w * h, |y, row| {
        let r = |dy: isize| &d[reflect(y as isize + dy, h) * w..][..w];
        let (m2, m1, c0, p1, p2) = (r(-2), r(-1), r(0), r(1), r(2));
        let red_row = (y % 2) == ry;
        for x in 0..w {
            let (xm2, xm1, xp1, xp2) = if x >= 2 && x + 2 < w {
                (x - 2, x - 1, x + 1, x + 2)
            } else {
                let xi = x as isize;
                (
                    reflect(xi - 2, w),
                    reflect(xi - 1, w),
                    reflect(xi + 1, w),
                    reflect(xi + 2, w),
                )
            };
            let v = c0[x];
            let cross = m1[x] + p1[x] + c0[xm1] + c0[xp1];
            let far = m2[x] + p2[x] + c0[xm2] + c0[xp2];
            let diag = m1[xm1] + m1[xp1] + p1[xm1] + p1[xp1];
            let px = &mut row[x * 3..x * 3 + 3];
            let red_col = (x % 2) == rx;
            if red_row == red_col {
                // Red or blue site.
                let gv = (4.0 * v + 2.0 * cross - far) / 8.0;
                let other = (6.0 * v + 2.0 * diag - 1.5 * far) / 8.0;
                let (own, opp) = if red_row { (rp, bp) } else { (bp, rp) };
                px[own] = v;
                px[g] = gv;
                px[opp] = other;
            } else {
                // Green site: the color in this row, and the one above/below.
                let horiz = (5.0 * v + 4.0 * (c0[xm1] + c0[xp1]) - (c0[xm2] + c0[xp2]) - diag
                    + 0.5 * (m2[x] + p2[x]))
                    / 8.0;
                let vert = (5.0 * v + 4.0 * (m1[x] + p1[x]) - (m2[x] + p2[x]) - diag
                    + 0.5 * (c0[xm2] + c0[xp2]))
                    / 8.0;
                let (row_color, col_color) = if red_row { (rp, bp) } else { (bp, rp) };
                px[g] = v;
                px[row_color] = horiz;
                px[col_color] = vert;
            }
            for c in px.iter_mut() {
                *c = unit(*c);
            }
        }
    });
    Image {
        w,
        h,
        planes: 3,
        data: out,
    }
}

/// Any other pattern (X-Trans and the like): green from the green samples
/// around each pixel, the other colors from the color differences to that
/// green (plain averages when there is no green plane).
fn generic(img: &Image, cfa: &Cfa) -> Image {
    let (w, h, n) = (img.w, img.h, cfa.colors);
    // Same-color neighbors of each pattern position up to radius 3, by
    // ring (Chebyshev distance). A pixel averages the nearest ring that
    // has neighbors inside the image.
    let offsets: Vec<Vec<Vec<(isize, isize, isize)>>> = (0..cfa.rows * cfa.cols)
        .map(|i| {
            let (py, px) = (i / cfa.cols, i % cfa.cols);
            (0..n)
                .map(|p| {
                    let mut list: Vec<(isize, isize, isize)> = (-3..=3isize)
                        .flat_map(|dy| {
                            (-3..=3isize).map(move |dx| (dy.abs().max(dx.abs()), dy, dx))
                        })
                        .filter(|&(r, dy, dx)| {
                            let yy = (py as isize + dy).rem_euclid(cfa.rows as isize) as usize;
                            let xx = (px as isize + dx).rem_euclid(cfa.cols as isize) as usize;
                            r > 0 && cfa.at(yy, xx) == p
                        })
                        .collect();
                    list.sort_by_key(|o| o.0);
                    list
                })
                .collect()
        })
        .collect();
    let d = &img.data;
    let average =
        |y: usize, x: usize, p: usize, base: &dyn Fn(usize, usize) -> f32| -> Option<f32> {
            let list = &offsets[(y % cfa.rows) * cfa.cols + x % cfa.cols][p];
            let (mut sum, mut k, mut ring) = (0f32, 0f32, 0isize);
            for &(r, dy, dx) in list {
                if k > 0.0 && r > ring {
                    break;
                }
                let (yy, xx) = (y as isize + dy, x as isize + dx);
                if yy >= 0 && xx >= 0 && (yy as usize) < h && (xx as usize) < w {
                    let (yy, xx) = (yy as usize, xx as usize);
                    sum += d[yy * w + xx] - base(yy, xx);
                    k += 1.0;
                    ring = r;
                }
            }
            (k > 0.0).then(|| sum / k)
        };
    let zero = |_: usize, _: usize| 0.0f32;
    let green: Vec<f32> = match cfa.green {
        Some(g) => {
            let mut gv = vec![0f32; w * h];
            rows_mut(&mut gv, w, w * h, |y, row| {
                for (x, v) in row.iter_mut().enumerate() {
                    *v = if cfa.at(y, x) == g {
                        d[y * w + x]
                    } else {
                        average(y, x, g, &zero).unwrap_or(d[y * w + x])
                    };
                }
            });
            gv
        }
        None => Vec::new(),
    };
    let mut out = vec![0f32; w * h * n];
    rows_mut(&mut out, w * n, w * h, |y, row| {
        for x in 0..w {
            let own = cfa.at(y, x);
            for p in 0..n {
                let v = if p == own {
                    d[y * w + x]
                } else if Some(p) == cfa.green {
                    green[y * w + x]
                } else if cfa.green.is_some() {
                    let gat = |yy: usize, xx: usize| green[yy * w + xx];
                    green[y * w + x] + average(y, x, p, &gat).unwrap_or(0.0)
                } else {
                    average(y, x, p, &zero).unwrap_or(d[y * w + x])
                };
                row[x * n + p] = unit(v);
            }
        }
    });
    Image {
        w,
        h,
        planes: n,
        data: out,
    }
}

/// ProPhoto RGB (linear, D50) to XYZ.
const PROPHOTO: Mat3 = [
    [0.797_674_9, 0.135_191_7, 0.031_353_4],
    [0.288_040_2, 0.711_874_1, 0.000_085_7],
    [0.0, 0.0, 0.825_210_0],
];

/// Correlated color temperature of an EXIF light source (DNG SDK values).
fn illuminant_temperature(code: u32) -> f64 {
    match code {
        3 | 17 => 2850.0,
        24 => 3200.0,
        23 => 5000.0,
        1 | 4 | 9 | 18 | 20 => 5500.0,
        10 | 19 | 21 => 6500.0,
        11 | 22 => 7500.0,
        12 => 6400.0,
        13 => 5050.0,
        2 | 14 => 4150.0,
        15 => 3525.0,
        16 => 2925.0,
        _ => 0.0,
    }
}

fn mat3(v: &[f64]) -> Mat3 {
    [[v[0], v[1], v[2]], [v[3], v[4], v[5]], [v[6], v[7], v[8]]]
}

fn lerp(a: &Mat3, b: Option<&Mat3>, g: f64) -> Mat3 {
    match b {
        None => *a,
        Some(b) => {
            let mut o = *a;
            for i in 0..3 {
                for j in 0..3 {
                    o[i][j] = g * a[i][j] + (1.0 - g) * b[i][j];
                }
            }
            o
        }
    }
}

fn scale(m: &Mat3, k: f64) -> Mat3 {
    m.map(|r| r.map(|v| v * k))
}

fn to_f32(m: &Mat3) -> [[f32; 3]; 3] {
    m.map(|r| r.map(|v| v as f32))
}

/// The camera profile's matrices for 3-color cameras.
struct Matrices {
    cm: [Option<Mat3>; 2],
    cc: [Mat3; 2],
    fm: [Option<Mat3>; 2],
    ab: Mat3,
    temps: [f64; 2],
}

impl Matrices {
    fn read(tags: &Tags) -> EngineResult<Matrices> {
        let m = |tag: u16| -> EngineResult<Option<Mat3>> {
            Ok(tags
                .reals(tag)?
                .filter(|v| v.len() == 9 && v.iter().all(|x| x.is_finite()))
                .map(|v| mat3(&v)))
        };
        let d50 = adapt::xy_to_xyz(D50_XY);
        // Color matrices map D50 to a maximum of 1 (DNG SDK).
        let cm_norm = |c: Mat3| {
            let max = adapt::mat_vec(&c, d50).into_iter().fold(f64::MIN, f64::max);
            if max > 0.0 { scale(&c, 1.0 / max) } else { c }
        };
        // Forward matrices map camera (1, 1, 1) to D50.
        let fm_norm = |f: Mat3| {
            let xyz = adapt::mat_vec(&f, [1.0; 3]);
            let mut o = f;
            for i in 0..3 {
                if xyz[i].abs() > 1e-12 {
                    o[i] = f[i].map(|v| v * d50[i] / xyz[i]);
                }
            }
            o
        };
        let cm1 = m(50721)?.ok_or_else(|| bad("the camera profile has no color matrix"))?;
        let cm2 = m(50722)?;
        let trim = |b: Option<&[u8]>| {
            b.map(|b| {
                b.iter()
                    .rposition(|c| *c != 0)
                    .map_or(&b[..0], |i| &b[..=i])
                    .to_vec()
            })
        };
        let use_cc = trim(tags.bytes(50931)?) == trim(tags.bytes(50932)?);
        let cc = |tag| -> EngineResult<Mat3> {
            Ok(if use_cc {
                m(tag)?.unwrap_or(IDENTITY)
            } else {
                IDENTITY
            })
        };
        let ab = tags
            .reals(50727)?
            .filter(|v| v.len() == 3 && v.iter().all(|x| *x > 0.0 && x.is_finite()))
            .map(|v| adapt::diag([v[0], v[1], v[2]]))
            .unwrap_or(IDENTITY);
        let temp = |tag| -> EngineResult<f64> {
            Ok(tags.uint(tag)?.map(illuminant_temperature).unwrap_or(0.0))
        };
        Ok(Matrices {
            cm: [Some(cm_norm(cm1)), cm2.map(cm_norm)],
            cc: [cc(50723)?, cc(50724)?],
            fm: [m(50964)?.map(fm_norm), m(50965)?.map(fm_norm)],
            ab,
            temps: [temp(50778)?, temp(50779)?],
        })
    }

    /// Weight of the first illuminant's data for a white point.
    fn weight(&self, xy: [f64; 2]) -> f64 {
        let [t1, t2] = self.temps;
        if self.cm[1].is_none() || t1 <= 0.0 || t2 <= 0.0 || t1 == t2 {
            return 1.0;
        }
        let t = adapt::cct(xy);
        let (lo, hi) = (t1.min(t2), t1.max(t2));
        let w_lo = if t <= lo {
            1.0
        } else if t >= hi {
            0.0
        } else {
            (1.0 / t - 1.0 / hi) / (1.0 / lo - 1.0 / hi)
        };
        if t1 < t2 { w_lo } else { 1.0 - w_lo }
    }

    fn xyz_to_camera(&self, xy: [f64; 2]) -> Mat3 {
        let g = self.weight(xy);
        let cm = lerp(
            self.cm[0].as_ref().unwrap_or(&IDENTITY),
            self.cm[1].as_ref(),
            g,
        );
        let cc = lerp(&self.cc[0], Some(&self.cc[1]), g);
        adapt::mat_mul(&self.ab, &adapt::mat_mul(&cc, &cm))
    }

    /// White chromaticity of a camera neutral (DNG SDK: iterate until the
    /// matrix interpolated for the white maps the neutral back to it).
    fn neutral_to_xy(&self, neutral: [f64; 3]) -> EngineResult<[f64; 2]> {
        let mut last = D50_XY;
        for pass in 0..30 {
            let inv = adapt::invert(&self.xyz_to_camera(last))
                .ok_or_else(|| bad("singular color matrix"))?;
            let mut next = adapt::xyz_to_xy(adapt::mat_vec(&inv, neutral));
            if (next[0] - last[0]).abs() + (next[1] - last[1]).abs() < 1e-7 {
                return Ok(next);
            }
            if pass == 29 {
                next = [(next[0] + last[0]) * 0.5, (next[1] + last[1]) * 0.5];
            }
            last = next;
        }
        Ok(last)
    }

    /// Camera white (maximum 1) and the camera → XYZ D50 matrix.
    fn camera_to_pcs(&self, xy: [f64; 2]) -> EngineResult<([f64; 3], Mat3)> {
        let g = self.weight(xy);
        let to_cam = self.xyz_to_camera(xy);
        let raw_white = adapt::mat_vec(&to_cam, adapt::xy_to_xyz(xy));
        let max = raw_white.into_iter().fold(f64::MIN, f64::max);
        if max.is_nan() || max <= 0.0 {
            return Err(bad("bad white balance"));
        }
        let white = raw_white.map(|v| (v / max).clamp(0.001, 1.0));
        let fm = match (&self.fm[0], &self.fm[1]) {
            (Some(a), b) => Some(lerp(a, b.as_ref(), g)),
            (None, Some(b)) => Some(*b),
            (None, None) => None,
        };
        let m = if let Some(fm) = fm {
            let cc = lerp(&self.cc[0], Some(&self.cc[1]), g);
            let to_ref = adapt::invert(&adapt::mat_mul(&self.ab, &cc))
                .ok_or_else(|| bad("singular calibration"))?;
            let rw = adapt::mat_vec(&to_ref, white);
            let d = adapt::invert(&adapt::diag(rw)).ok_or_else(|| bad("bad white balance"))?;
            adapt::mat_mul(&fm, &adapt::mat_mul(&d, &to_ref))
        } else {
            let mut pcs_to_cam = adapt::mat_mul(&to_cam, &adapt::bradford_xy(D50_XY, xy));
            let k = adapt::mat_vec(&pcs_to_cam, adapt::xy_to_xyz(D50_XY))
                .into_iter()
                .fold(f64::MIN, f64::max);
            if k > 0.0 {
                pcs_to_cam = scale(&pcs_to_cam, 1.0 / k);
            }
            adapt::invert(&pcs_to_cam).ok_or_else(|| bad("singular color matrix"))?
        };
        Ok((white, m))
    }
}

/// A map with the second illuminant's data, if any.
type MapPair = (HsvMap, Option<Vec<[f32; 3]>>);

/// A hue/saturation/value map (ProfileHueSatMap or ProfileLookTable).
struct HsvMap {
    hues: usize,
    sats: usize,
    vals: usize,
    data: Vec<[f32; 3]>,
    srgb: bool,
    /// Index scales of hue (0–6), saturation and value.
    hue_scale: f32,
    sat_scale: f32,
    val_scale: f32,
}

impl HsvMap {
    fn read(
        tags: &Tags,
        dims_tag: u16,
        data_tag: u16,
        encoding_tag: u16,
    ) -> EngineResult<Option<MapPair>> {
        let Some(dims) = tags.uints(dims_tag)? else {
            return Ok(None);
        };
        let (hues, sats, vals) = match dims.as_slice() {
            [h, s] => (*h as usize, *s as usize, 1),
            [h, s, v, ..] => (*h as usize, *s as usize, (*v as usize).max(1)),
            _ => return Ok(None),
        };
        let n = hues.checked_mul(sats).and_then(|v| v.checked_mul(vals));
        let Some(n) = n.filter(|n| *n > 0 && *n <= 1 << 20 && hues >= 1 && sats >= 2) else {
            return Ok(None);
        };
        let read = |tag: u16| -> EngineResult<Option<Vec<[f32; 3]>>> {
            Ok(tags
                .reals(tag)?
                .filter(|v| v.len() == n * 3 && v.iter().all(|x| x.is_finite()))
                .map(|v| {
                    v.chunks_exact(3)
                        .map(|c| [c[0] as f32, c[1] as f32, c[2] as f32])
                        .collect()
                }))
        };
        let Some(first) = read(data_tag)? else {
            return Ok(None);
        };
        // The look table has one data tag; the hue/sat map a second one.
        let second = if data_tag == 50938 {
            read(50939)?
        } else {
            None
        };
        let srgb = tags.uint(encoding_tag)?.unwrap_or(0) == 1;
        Ok(Some((
            HsvMap {
                hues,
                sats,
                vals,
                data: first,
                srgb,
                hue_scale: if hues < 2 { 0.0 } else { hues as f32 / 6.0 },
                sat_scale: (sats - 1) as f32,
                val_scale: (vals - 1) as f32,
            },
            second,
        )))
    }

    #[inline]
    fn apply(&self, rgb: [f32; 3], vmax: f32) -> [f32; 3] {
        let (h, s, v) = rgb_to_hsv(rgb);
        let encode = self.srgb && self.vals > 1;
        let ve = if encode {
            ColorSpace::Srgb.encode(v.min(1.0))
        } else {
            v
        };
        let hs = h * self.hue_scale;
        let h0 = (hs as usize).min(self.hues - 1);
        let h1 = if h0 + 1 >= self.hues { 0 } else { h0 + 1 };
        let hf = hs - h0 as f32;
        let ss = s * self.sat_scale;
        let s0 = (ss as usize).min(self.sats - 2);
        let sf = ss - s0 as f32;
        let (b0, b1) = (h0 * self.sats + s0, h1 * self.sats + s0);
        let d = &self.data;
        let layer = |off: usize| -> [f32; 3] {
            let (a, b, c, e) = (d[off + b0], d[off + b0 + 1], d[off + b1], d[off + b1 + 1]);
            let mut o = [0f32; 3];
            for k in 0..3 {
                let lo = a[k] + (b[k] - a[k]) * sf;
                let hi = c[k] + (e[k] - c[k]) * sf;
                o[k] = lo + (hi - lo) * hf;
            }
            o
        };
        let m = if self.vals < 2 {
            layer(0)
        } else {
            let vs = ve.clamp(0.0, 1.0) * self.val_scale;
            let v0 = (vs as usize).min(self.vals - 2);
            let vf = vs - v0 as f32;
            let page = self.hues * self.sats;
            let (l0, l1) = (layer(v0 * page), layer((v0 + 1) * page));
            [0, 1, 2].map(|k| l0[k] + (l1[k] - l0[k]) * vf)
        };
        let h = h + m[0] * (6.0 / 360.0);
        let s = (s * m[1]).min(1.0);
        let v = if encode {
            ColorSpace::Srgb.decode((ve * m[2]).clamp(0.0, 1.0))
        } else {
            (v * m[2]).clamp(0.0, vmax)
        };
        hsv_to_rgb(h, s, v)
    }
}

fn rgb_to_hsv([r, g, b]: [f32; 3]) -> (f32, f32, f32) {
    let v = r.max(g).max(b);
    let gap = v - r.min(g).min(b);
    if gap > 0.0 {
        let mut h = if r == v {
            (g - b) / gap
        } else if g == v {
            2.0 + (b - r) / gap
        } else {
            4.0 + (r - g) / gap
        };
        if h < 0.0 {
            h += 6.0;
        }
        (h, gap / v, v)
    } else {
        (0.0, 0.0, v)
    }
}

fn hsv_to_rgb(mut h: f32, s: f32, v: f32) -> [f32; 3] {
    if s <= 0.0 {
        return [v; 3];
    }
    h = h.rem_euclid(6.0);
    let i = (h as usize).min(5);
    let f = h - i as f32;
    let p = v * (1.0 - s);
    let q = v * (1.0 - s * f);
    let t = v * (1.0 - s * (1.0 - f));
    match i {
        0 => [v, t, p],
        1 => [q, v, p],
        2 => [p, v, t],
        3 => [p, q, v],
        4 => [t, p, v],
        _ => [v, p, q],
    }
}

/// A natural cubic spline through increasing x.
struct Spline {
    x: Vec<f64>,
    y: Vec<f64>,
    m: Vec<f64>,
}

impl Spline {
    fn new(x: Vec<f64>, y: Vec<f64>) -> Spline {
        let n = x.len();
        let mut m = vec![0.0; n];
        if n > 2 {
            // Tridiagonal system for the second derivatives (zero at ends).
            let mut c = vec![0.0; n];
            let mut d = vec![0.0; n];
            for i in 1..n - 1 {
                let (h0, h1) = (x[i] - x[i - 1], x[i + 1] - x[i]);
                let a = h0 / 6.0;
                let b = (h0 + h1) / 3.0;
                let cc = h1 / 6.0;
                let r = (y[i + 1] - y[i]) / h1 - (y[i] - y[i - 1]) / h0;
                let den = b - a * c[i - 1];
                c[i] = cc / den;
                d[i] = (r - a * d[i - 1]) / den;
            }
            for i in (1..n - 1).rev() {
                m[i] = d[i] - c[i] * m[i + 1];
            }
        }
        Spline { x, y, m }
    }

    fn eval(&self, t: f64) -> f64 {
        let n = self.x.len();
        if t <= self.x[0] {
            return self.y[0];
        }
        if t >= self.x[n - 1] {
            return self.y[n - 1];
        }
        let i = self.x.partition_point(|v| *v <= t).clamp(1, n - 1) - 1;
        let h = self.x[i + 1] - self.x[i];
        let a = (self.x[i + 1] - t) / h;
        let b = (t - self.x[i]) / h;
        a * self.y[i]
            + b * self.y[i + 1]
            + ((a * a * a - a) * self.m[i] + (b * b * b - b) * self.m[i + 1]) * h * h / 6.0
    }
}

/// A sampled function on [0, max] with linear interpolation.
struct Lut {
    v: Vec<f32>,
    k: f32,
}

impl Lut {
    const N: usize = 4096;

    fn new(max: f64, f: impl Fn(f64) -> f64) -> Lut {
        let v = (0..=Self::N)
            .map(|i| f(i as f64 / Self::N as f64 * max) as f32)
            .collect();
        Lut {
            v,
            k: (Self::N as f64 / max) as f32,
        }
    }

    #[inline]
    fn eval(&self, x: f32) -> f32 {
        let p = (x * self.k).clamp(0.0, Self::N as f32);
        let i = (p as usize).min(Self::N - 1);
        let f = p - i as f32;
        self.v[i] + (self.v[i + 1] - self.v[i]) * f
    }
}

/// The DNG SDK's darkening for negative exposure: a straight slope up to a
/// quarter, then a quadratic that still maps 1 to 1.
fn exposure_tone(e: f64) -> impl Fn(f64) -> f64 {
    let slope = 2f64.powf(e.min(0.0));
    let a = 16.0 / 9.0 * (1.0 - slope);
    let b = slope - 0.5 * a;
    let c = 1.0 - a - b;
    move |x| {
        if e >= 0.0 {
            x
        } else if x <= 0.25 {
            x * slope
        } else {
            (a * x + b) * x + c
        }
    }
}

/// Maps [0, max] onto [0, 1]: the identity up to `knee`, then an
/// exponential shoulder with matching slope that reaches 1 at `max`.
fn shoulder(max: f64) -> impl Fn(f64) -> f64 {
    let knee = 0.8;
    let span = max - knee;
    // Solve (1 - knee)·a = 1 - exp(-a·span) for the rate a (slope 1 at
    // the knee); a = 0 is the identity when max = 1.
    let mut a = 0.0;
    if max > 1.0 + 1e-6 {
        let f = |a: f64| (1.0 - knee) * a - 1.0 + (-a * span).exp();
        let (mut lo, mut hi) = (1e-9, 1.0);
        while f(hi) < 0.0 {
            hi *= 2.0;
        }
        for _ in 0..100 {
            let mid = 0.5 * (lo + hi);
            if f(mid) < 0.0 { lo = mid } else { hi = mid }
        }
        a = 0.5 * (lo + hi);
    }
    move |x| {
        if a == 0.0 || x <= knee {
            x.min(1.0)
        } else {
            knee + (1.0 - knee) * (1.0 - (-a * (x - knee)).exp()) / (1.0 - (-a * span).exp())
        }
    }
}

/// Everything needed to turn a camera pixel into an output pixel.
pub struct Render {
    mono: bool,
    white: [f32; 3],
    to_pro: [[f32; 3]; 3],
    hue_sat: Option<HsvMap>,
    look: Option<HsvMap>,
    ramp: f32,
    /// Largest value after the exposure ramp.
    vmax: f32,
    tone: Lut,
    to_out: [[f32; 3]; 3],
    encode: Lut,
}

impl Render {
    /// Builds a default renderer from a D65 XYZ → Camera color matrix (3×3,
    /// same convention as DNG `ColorMatrix2`) and optional camera-space
    /// `as_shot_neutral` (`[r, g, b]`, e.g. `[1/wb_r, 1/wb_g, 1/wb_b]`),
    /// outputting 16-bit Adobe RGB (1998).
    pub fn from_matrix(
        cm_d65: [[f64; 3]; 3],
        as_shot_neutral: Option<[f64; 3]>,
        warnings: &mut Vec<String>,
    ) -> EngineResult<Render> {
        let d50 = adapt::xy_to_xyz(D50_XY);
        let max = adapt::mat_vec(&cm_d65, d50)
            .into_iter()
            .fold(f64::MIN, f64::max);
        let cm_norm = if max > 0.0 {
            scale(&cm_d65, 1.0 / max)
        } else {
            cm_d65
        };
        let m = Matrices {
            cm: [Some(cm_norm), None],
            cc: [IDENTITY, IDENTITY],
            fm: [None, None],
            ab: IDENTITY,
            temps: [6500.0, 0.0],
        };
        let xy = match as_shot_neutral.filter(|n| n.iter().all(|x| *x > 0.0 && x.is_finite())) {
            Some(n) => m.neutral_to_xy(n)?,
            None => {
                warnings.push("No camera white balance found; daylight was assumed.".into());
                D65_XY
            }
        };
        let xy = [xy[0].clamp(0.15, 0.6), xy[1].clamp(0.15, 0.6)];
        let (w, cam_to_pcs) = m.camera_to_pcs(xy)?;
        let white = w.map(|v| v as f32);
        let pcs_to_pro = adapt::invert(&PROPHOTO).unwrap_or(IDENTITY);
        let to_pro = to_f32(&adapt::mat_mul(&pcs_to_pro, &cam_to_pcs));
        let sh = shoulder(1.0);
        let tone = Lut::new(1.0, move |x| sh(x).clamp(0.0, 1.0));
        let to_xyz = ColorSpace::AdobeRgb.primaries().to_xyz;
        let from_xyz = adapt::invert(&to_xyz).unwrap_or(IDENTITY);
        let pro_to_d65 = adapt::mat_mul(&adapt::bradford_xy(D50_XY, D65_XY), &PROPHOTO);
        let to_out = to_f32(&adapt::mat_mul(&from_xyz, &pro_to_d65));
        let encode = Lut::new(1.0, |s| ColorSpace::AdobeRgb.encode((s * s) as f32) as f64);
        Ok(Render {
            mono: false,
            white,
            to_pro,
            hue_sat: None,
            look: None,
            ramp: 1.0,
            vmax: 1.0,
            tone,
            to_out,
            encode,
        })
    }

    /// The camera profile and default rendering for `planes` color planes,
    /// output in Adobe RGB (1998).
    pub fn new(tags: &Tags, planes: usize, warnings: &mut Vec<String>) -> EngineResult<Render> {
        let mono = planes == 1;
        if !mono && planes != 3 {
            return Err(bad(format!("{planes}-color sensors are not supported")));
        }
        let mut white = [1f32; 3];
        let mut to_pro = to_f32(&IDENTITY);
        let mut hue_sat = None;
        if !mono {
            let m = Matrices::read(tags)?;
            let neutral = tags
                .reals(50728)?
                .filter(|v| v.len() == 3 && v.iter().all(|x| *x > 0.0 && x.is_finite()));
            let xy = match neutral {
                Some(n) => m.neutral_to_xy([n[0], n[1], n[2]])?,
                None => match tags.reals(50729)?.filter(|v| v.len() == 2) {
                    Some(xy) => [xy[0], xy[1]],
                    None => {
                        warnings
                            .push("The file has no white balance; daylight was assumed.".into());
                        adapt::planck_xy(5500.0)
                    }
                },
            };
            let xy = [xy[0].clamp(0.15, 0.6), xy[1].clamp(0.15, 0.6)];
            let (w, cam_to_pcs) = m.camera_to_pcs(xy)?;
            white = w.map(|v| v as f32);
            let pcs_to_pro = adapt::invert(&PROPHOTO).unwrap_or(IDENTITY);
            to_pro = to_f32(&adapt::mat_mul(&pcs_to_pro, &cam_to_pcs));
            if let Some((mut map, second)) = HsvMap::read(tags, 50937, 50938, 51107)? {
                if let Some(second) = second {
                    let g = m.weight(xy) as f32;
                    for (a, b) in map.data.iter_mut().zip(second) {
                        *a = [0, 1, 2].map(|k| g * a[k] + (1.0 - g) * b[k]);
                    }
                }
                hue_sat = Some(map);
            }
        }
        let look = if mono {
            None
        } else {
            HsvMap::read(tags, 50981, 50982, 51108)?.map(|(m, _)| m)
        };
        let exposure = tags
            .reals(50730)?
            .and_then(|v| v.first().copied())
            .unwrap_or(0.0)
            + tags
                .reals(51109)?
                .and_then(|v| v.first().copied())
                .unwrap_or(0.0);
        let exposure = if exposure.is_finite() {
            exposure.clamp(-10.0, 10.0)
        } else {
            0.0
        };
        let ramp = 2f64.powf(exposure.max(0.0));
        let curve = tags.reals(50940)?.and_then(|v| {
            let pts: Vec<(f64, f64)> = v.chunks_exact(2).map(|p| (p[0], p[1])).collect();
            let ok = pts.len() >= 2
                && pts.windows(2).all(|w| w[1].0 > w[0].0)
                && pts
                    .iter()
                    .all(|p| (0.0..=1.0).contains(&p.0) && (0.0..=1.0).contains(&p.1));
            ok.then(|| {
                Spline::new(
                    pts.iter().map(|p| p.0).collect(),
                    pts.iter().map(|p| p.1).collect(),
                )
            })
        });
        let darken = exposure_tone(exposure);
        let (vmax, tone) = match &curve {
            // The profile's curve after the exposure (values clip at 1).
            Some(s) => (1.0, Lut::new(1.0, |x| s.eval(darken(x)).clamp(0.0, 1.0))),
            // No profile curve: roll off what positive exposure pushed
            // past white instead of clipping it.
            None => {
                let sh = shoulder(ramp);
                (ramp, Lut::new(ramp, move |x| darken(sh(x)).clamp(0.0, 1.0)))
            }
        };
        let to_xyz = ColorSpace::AdobeRgb.primaries().to_xyz;
        let from_xyz = adapt::invert(&to_xyz).unwrap_or(IDENTITY);
        let pro_to_d65 = adapt::mat_mul(&adapt::bradford_xy(D50_XY, D65_XY), &PROPHOTO);
        let to_out = to_f32(&adapt::mat_mul(&from_xyz, &pro_to_d65));
        let encode = Lut::new(1.0, |s| ColorSpace::AdobeRgb.encode((s * s) as f32) as f64);
        Ok(Render {
            mono,
            white,
            to_pro,
            hue_sat,
            look,
            ramp: ramp as f32,
            vmax: vmax as f32,
            tone,
            to_out,
            encode,
        })
    }

    /// Linear camera values (0–1) to encoded output RGB.
    #[inline]
    fn pixel(&self, c: [f32; 3]) -> [f32; 3] {
        let mut rgb = if self.mono {
            [c[0]; 3]
        } else {
            let c = [
                c[0].min(self.white[0]),
                c[1].min(self.white[1]),
                c[2].min(self.white[2]),
            ];
            let m = &self.to_pro;
            [0, 1, 2].map(|i| (m[i][0] * c[0] + m[i][1] * c[1] + m[i][2] * c[2]).clamp(0.0, 1.0))
        };
        if let Some(map) = &self.hue_sat {
            rgb = map.apply(rgb, 1.0);
        }
        rgb = rgb.map(|v| (v * self.ramp).min(self.vmax));
        if let Some(map) = &self.look {
            rgb = map.apply(rgb, self.vmax);
        }
        rgb = rgb_tone(rgb, &self.tone);
        let m = &self.to_out;
        [0, 1, 2].map(|i| {
            let v = (m[i][0] * rgb[0] + m[i][1] * rgb[1] + m[i][2] * rgb[2]).clamp(0.0, 1.0);
            self.encode.eval(v.sqrt())
        })
    }
}

/// Applies a tone curve to the largest and smallest channel and keeps the
/// middle one at the same relative position (DNG SDK RGBTone), which
/// preserves hue.
fn rgb_tone([r, g, b]: [f32; 3], t: &Lut) -> [f32; 3] {
    let mid = |hi: f32, lo: f32, th: f32, tl: f32, m: f32| tl + (th - tl) * (m - lo) / (hi - lo);
    if r >= g {
        if g > b {
            let (rr, bb) = (t.eval(r), t.eval(b));
            [rr, mid(r, b, rr, bb, g), bb]
        } else if b > r {
            let (bb, gg) = (t.eval(b), t.eval(g));
            [mid(b, g, bb, gg, r), gg, bb]
        } else if r > g {
            let (rr, gg) = (t.eval(r), t.eval(g));
            [rr, gg, mid(r, g, rr, gg, b)]
        } else {
            [t.eval(r); 3]
        }
    } else if r >= b {
        let (gg, bb) = (t.eval(g), t.eval(b));
        [mid(g, b, gg, bb, r), gg, bb]
    } else if b > g {
        let (bb, rr) = (t.eval(b), t.eval(r));
        [rr, mid(b, r, bb, rr, g), bb]
    } else {
        let (gg, rr) = (t.eval(g), t.eval(r));
        [rr, gg, mid(g, r, gg, rr, b)]
    }
}

/// The default crop (x, y, w, h) in active-area pixels.
pub fn crop(
    tags: &Tags,
    w: usize,
    h: usize,
    warnings: &mut Vec<String>,
) -> EngineResult<[usize; 4]> {
    if let Some(s) = tags.reals(50718)?
        && s.len() >= 2
        && ((s[0] - 1.0).abs() > 1e-6 || (s[1] - 1.0).abs() > 1e-6)
    {
        warnings.push("Non-square sensor pixels were not resampled.".into());
    }
    let origin = tags.reals(50719)?.filter(|v| v.len() >= 2);
    let size = tags.reals(50720)?.filter(|v| v.len() >= 2);
    let (Some(o), Some(s)) = (origin, size) else {
        return Ok([0, 0, w, h]);
    };
    let r = |v: f64| {
        if v.is_finite() && v >= 0.0 {
            v.round() as usize
        } else {
            0
        }
    };
    let (x, y) = (r(o[0]).min(w - 1), r(o[1]).min(h - 1));
    let (cw, ch) = (r(s[0]).clamp(1, w - x), r(s[1]).clamp(1, h - y));
    Ok([x, y, cw, ch])
}

/// Source position in the unrotated image (w × h) of output pixel (x, y)
/// for an EXIF orientation.
#[inline]
fn unorient(o: u8, x: usize, y: usize, w: usize, h: usize) -> (usize, usize) {
    match o {
        2 => (w - 1 - x, y),
        3 => (w - 1 - x, h - 1 - y),
        4 => (x, h - 1 - y),
        5 => (y, x),
        6 => (y, h - 1 - x),
        7 => (w - 1 - y, h - 1 - x),
        8 => (w - 1 - y, x),
        _ => (x, y),
    }
}

/// Crops, unwarps, orients and renders the developed image into 16-bit
/// RGBA. Returns the output width and height and the pixels.
pub fn finish(
    img: &Image,
    warp: Option<&Warp>,
    crop: [usize; 4],
    orientation: u8,
    r: &Render,
) -> (usize, usize, Vec<u16>) {
    let [_, _, cw, ch] = crop;
    let (ow, oh) = if orientation >= 5 { (ch, cw) } else { (cw, ch) };
    let mut out = vec![0u16; ow * oh * 4];
    rows_mut(&mut out, ow * 4, ow * oh, |oy, row| {
        render_row(img, warp, crop, orientation, r, oy, row)
    });
    (ow, oh, out)
}

#[inline]
fn store(px: &mut [u16], rgb: [f32; 3]) {
    px[0] = (rgb[0] * 65535.0 + 0.5) as u16;
    px[1] = (rgb[1] * 65535.0 + 0.5) as u16;
    px[2] = (rgb[2] * 65535.0 + 0.5) as u16;
    px[3] = 65535;
}

fn render_row(
    img: &Image,
    warp: Option<&Warp>,
    [cx, cy, cw, ch]: [usize; 4],
    o: u8,
    r: &Render,
    oy: usize,
    row: &mut [u16],
) {
    let (planes, d) = (img.planes, &img.data);
    if o == 1 && warp.is_none() {
        let src = &d[((cy + oy) * img.w + cx) * planes..][..cw * planes];
        if planes == 3 {
            for (px, s) in row.chunks_exact_mut(4).zip(src.chunks_exact(3)) {
                store(px, r.pixel([s[0], s[1], s[2]]));
            }
        } else {
            for (px, s) in row.chunks_exact_mut(4).zip(src) {
                store(px, r.pixel([*s; 3]));
            }
        }
        return;
    }
    for (ox, px) in row.chunks_exact_mut(4).enumerate() {
        let (u, v) = unorient(o, ox, oy, cw, ch);
        let (sx, sy) = (cx + u, cy + v);
        let c = match warp {
            Some(w) => w.sample_all(img, sx, sy),
            None => {
                let i = (sy * img.w + sx) * planes;
                if planes == 3 {
                    [d[i], d[i + 1], d[i + 2]]
                } else {
                    [d[i]; 3]
                }
            }
        };
        store(px, r.pixel(c));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hsv_round_trip_and_tone_preserves_hue() {
        for rgb in [
            [0.8f32, 0.3, 0.1],
            [0.1, 0.5, 0.9],
            [0.4, 0.4, 0.4],
            [0.2, 0.9, 0.5],
        ] {
            let (h, s, v) = rgb_to_hsv(rgb);
            let back = hsv_to_rgb(h, s, v);
            for k in 0..3 {
                assert!((back[k] - rgb[k]).abs() < 1e-5);
            }
            let lut = Lut::new(1.0, |x| x.sqrt());
            let toned = rgb_tone(rgb, &lut);
            let (h2, _, _) = rgb_to_hsv(toned);
            assert!((h2 - h).abs() < 1e-3 || s == 0.0, "hue {h} → {h2}");
        }
    }

    #[test]
    fn spline_interpolates_and_shoulder_is_smooth() {
        let s = Spline::new(vec![0.0, 0.25, 0.5, 1.0], vec![0.0, 0.3, 0.6, 1.0]);
        for (x, y) in [(0.0, 0.0), (0.25, 0.3), (0.5, 0.6), (1.0, 1.0)] {
            assert!((s.eval(x) - y).abs() < 1e-9);
        }
        let f = shoulder(2.0);
        assert!((f(0.5) - 0.5).abs() < 1e-12);
        assert!((f(2.0) - 1.0).abs() < 1e-9);
        let slope = (f(0.8 + 1e-6) - f(0.8)) / 1e-6;
        assert!((slope - 1.0).abs() < 1e-3, "slope {slope}");
        assert!(f(1.5) < f(1.6) && f(1.6) < 1.0);
        let id = shoulder(1.0);
        assert_eq!(id(0.9), 0.9);
        let dark = exposure_tone(-1.0);
        assert!((dark(0.2) - 0.1).abs() < 1e-12 && (dark(1.0) - 1.0).abs() < 1e-12);
        // Continuous at the split.
        assert!((dark(0.25) - dark(0.250_001)).abs() < 1e-5);
    }

    #[test]
    fn orientation_matches_the_image_crate() {
        use image::metadata::Orientation as O;
        let (w, h) = (3usize, 2usize);
        let src = image::RgbaImage::from_fn(w as u32, h as u32, |x, y| {
            image::Rgba([x as u8, y as u8, 0, 255])
        });
        for (code, o) in [
            (2, O::FlipHorizontal),
            (3, O::Rotate180),
            (4, O::FlipVertical),
            (5, O::Rotate90FlipH),
            (6, O::Rotate90),
            (7, O::Rotate270FlipH),
            (8, O::Rotate270),
        ] {
            let mut d = image::DynamicImage::ImageRgba8(src.clone());
            d.apply_orientation(o);
            let d = d.to_rgba8();
            for (x, y, p) in d.enumerate_pixels() {
                let (u, v) = unorient(code, x as usize, y as usize, w, h);
                assert_eq!((p[0] as usize, p[1] as usize), (u, v), "orientation {code}");
            }
        }
    }

    #[test]
    fn malvar_reproduces_flat_and_linear_fields() {
        // A smooth color field sampled through RGGB; MHC is exact on
        // linear gradients away from the borders.
        let (w, h) = (16, 12);
        let field = |x: usize, y: usize| {
            [
                0.2 + 0.01 * x as f32,
                0.3 + 0.005 * y as f32,
                0.5 - 0.004 * (x + y) as f32,
            ]
        };
        let cfa = Cfa {
            rows: 2,
            cols: 2,
            plane: vec![0, 1, 1, 2],
            colors: 3,
            green: Some(1),
        };
        let data = (0..w * h)
            .map(|i| field(i % w, i / w)[cfa.at(i / w, i % w)])
            .collect();
        let out = demosaic(
            &Image {
                w,
                h,
                planes: 1,
                data,
            },
            &cfa,
        );
        for y in 2..h - 2 {
            for x in 2..w - 2 {
                let f = field(x, y);
                for c in 0..3 {
                    assert!(
                        (out.data[(y * w + x) * 3 + c] - f[c]).abs() < 1e-5,
                        "({x},{y}) plane {c}"
                    );
                }
            }
        }
        // X-Trans-like patterns go through the generic path and keep a
        // flat field flat.
        let xt = Cfa {
            rows: 6,
            cols: 6,
            plane: [
                1, 1, 0, 1, 1, 2, 1, 1, 2, 1, 1, 0, 2, 0, 1, 0, 2, 1, 1, 1, 2, 1, 1, 0, 1, 1, 0, 1,
                1, 2, 0, 2, 1, 2, 0, 1,
            ]
            .to_vec(),
            colors: 3,
            green: Some(1),
        };
        let flat = [0.3f32, 0.6, 0.2];
        let data = (0..w * h).map(|i| flat[xt.at(i / w, i % w)]).collect();
        let out = demosaic(
            &Image {
                w,
                h,
                planes: 1,
                data,
            },
            &xt,
        );
        for px in out.data.chunks_exact(3) {
            for c in 0..3 {
                assert!((px[c] - flat[c]).abs() < 1e-5);
            }
        }
    }
}
