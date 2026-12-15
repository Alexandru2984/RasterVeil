//! Lens Blur and the Blur Gallery (Field, Iris and Tilt-Shift Blur).
//!
//! Each output pixel averages the input over an aperture: a circle, or a
//! polygon whose blades may be curved. Averaging happens in linear light,
//! where highlights that are brightened beforehand turn into bright discs
//! (bokeh). The aperture radius may vary per pixel: with a depth map (Lens
//! Blur) or with the blur geometry (the Blur Gallery). A varying radius
//! blends the two nearest of a set of fixed radii √2 apart.
//!
//! An aperture is a list of row spans, so a pixel costs one prefix-sum
//! difference per kernel row. Radii above [`FULL_RES_MAX`] blur a
//! box-downsampled copy and interpolate it back. The cells are aligned to
//! document coordinates, so the result does not depend on how the region
//! is split into chunks.

use crate::stylize::{NoiseDistribution, add_noise};
use engine_color::spaces::ColorSpace;
use engine_core::buffer::ImageBuf;
use engine_core::error::EngineResult;
use engine_core::geom::IRect;
use engine_core::mask::MaskGrid;
use engine_core::par::rows_mut;
use engine_core::pixel::luminosity;
use serde::{Deserialize, Serialize};
use std::f32::consts::{PI, SQRT_2, TAU};
use std::fmt;
use std::sync::Arc;

/// Radii above this blur a downsampled copy.
const FULL_RES_MAX: f32 = 24.0;
/// Largest radius, in cells, that a downsampled blur runs at.
const CELL_RADIUS: f32 = 16.0;
/// Output rows processed together (they share prefix sums).
const BAND: usize = 64;
/// How much brighter boosted highlights get at full strength (linear).
const MAX_BOOST: f32 = 9.0;

pub const LENS_BLUR_MAX_RADIUS: f32 = 100.0;
pub const GALLERY_MAX_BLUR: f32 = 500.0;
pub const MAX_PINS: usize = 32;

/// Aperture shape: a circle (`blades` < 3) or a regular polygon whose
/// blades bow outwards by `curvature` (0 straight, 1 a circle).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Iris {
    pub blades: u32,
    pub curvature: f32,
    /// Degrees.
    pub rotation: f32,
}

impl Iris {
    pub const CIRCLE: Iris = Iris {
        blades: 0,
        curvature: 0.0,
        rotation: 0.0,
    };

    /// Distance from the center to the edge of an aperture of radius `r`
    /// (center to corner) in direction `theta`.
    fn reach(&self, r: f32, theta: f32) -> f32 {
        if self.blades < 3 {
            return r;
        }
        let n = self.blades as f32;
        let seg = TAU / n;
        let a = (theta - self.rotation.to_radians()).rem_euclid(seg) - seg / 2.0;
        let poly = r * (PI / n).cos() / a.cos();
        poly + (r - poly) * self.curvature.clamp(0.0, 1.0)
    }
}

/// Pixel offsets covered by an aperture, one span per row.
struct Kernel {
    r: i32,
    /// For rows `-r..=r`: first and last covered column (`lo > hi`: none).
    spans: Vec<(i32, i32)>,
    inv_area: f64,
}

impl Kernel {
    fn new(radius: f32, iris: Iris) -> Kernel {
        let r = radius.max(0.0).ceil() as i32;
        let mut spans = Vec::with_capacity((2 * r + 1) as usize);
        let mut area = 0i64;
        for dy in -r..=r {
            let (mut lo, mut hi) = (i32::MAX, i32::MIN);
            for dx in -r..=r {
                let d = ((dx * dx + dy * dy) as f32).sqrt();
                if d == 0.0 || d <= iris.reach(radius, (dy as f32).atan2(dx as f32)) {
                    lo = lo.min(dx);
                    hi = hi.max(dx);
                }
            }
            if lo <= hi {
                area += (hi - lo + 1) as i64;
            }
            spans.push((lo, hi));
        }
        Kernel {
            r,
            spans,
            inv_area: 1.0 / area.max(1) as f64,
        }
    }
}

/// Per-row prefix sums of premultiplied RGBA over `cols` columns starting
/// at `x0`: entry `i` is the sum of the first `i` pixels.
struct Prefix {
    x0: i32,
    y0: i32,
    stride: usize,
    sums: Vec<[f64; 4]>,
}

impl Prefix {
    fn new(x0: i32, y0: i32, cols: usize, rows: usize, at: impl Fn(i32, i32) -> [f32; 4]) -> Self {
        let stride = cols + 1;
        let mut sums = vec![[0.0f64; 4]; stride * rows];
        for j in 0..rows {
            let row = &mut sums[j * stride..(j + 1) * stride];
            let mut acc = [0.0f64; 4];
            for i in 0..cols {
                let p = at(x0 + i as i32, y0 + j as i32);
                for k in 0..4 {
                    acc[k] += p[k] as f64;
                }
                row[i + 1] = acc;
            }
        }
        Prefix {
            x0,
            y0,
            stride,
            sums,
        }
    }

    /// Mean over the kernel centered on `(x, y)`; the kernel must lie
    /// inside the summed columns and rows.
    #[inline]
    fn mean(&self, k: &Kernel, x: i32, y: i32) -> [f32; 4] {
        let mut acc = [0.0f64; 4];
        for (j, &(lo, hi)) in k.spans.iter().enumerate() {
            if lo > hi {
                continue;
            }
            let row = (y - k.r + j as i32 - self.y0) as usize * self.stride;
            let a = &self.sums[row + (x + lo - self.x0) as usize];
            let b = &self.sums[row + (x + hi + 1 - self.x0) as usize];
            for c in 0..4 {
                acc[c] += b[c] - a[c];
            }
        }
        acc.map(|v| (v * k.inv_area) as f32)
    }
}

/// A fixed-radius blur of the source.
enum Level {
    /// The source itself.
    Sharp,
    Full(Kernel),
    /// A blur of `cell`×`cell` averages covering cells `x0..x0+w`,
    /// `y0..y0+h`, read back bilinearly.
    Cells {
        cell: i32,
        x0: i32,
        y0: i32,
        w: usize,
        h: usize,
        data: Vec<[f32; 4]>,
    },
}

fn cell_size(radius: f32) -> i32 {
    (radius / CELL_RADIUS).ceil().max(2.0) as i32
}

/// Pixels a blur of up to `radius` reads around its output.
pub fn halo(radius: f32) -> i32 {
    let r = radius.max(0.0);
    if r <= FULL_RES_MAX {
        r.ceil() as i32 + 1
    } else {
        r.ceil() as i32 + 3 * cell_size(r) + 2
    }
}

impl Level {
    fn new(radius: f32, iris: Iris, src: &ImageBuf, out: IRect) -> Level {
        if radius < 0.5 {
            return Level::Sharp;
        }
        if radius <= FULL_RES_MAX {
            return Level::Full(Kernel::new(radius, iris));
        }
        let cell = cell_size(radius);
        let k = Kernel::new(radius / cell as f32, iris);
        // Cells read by bilinear interpolation of the output, one more on
        // each side.
        let x0 = out.x.div_euclid(cell) - 1;
        let y0 = out.y.div_euclid(cell) - 1;
        let w = ((out.right() - 1).div_euclid(cell) + 2 - x0) as usize;
        let h = ((out.bottom() - 1).div_euclid(cell) + 2 - y0) as usize;
        // Cell averages of the source over the blurred cells plus the
        // kernel's reach.
        let (cx0, cy0) = (x0 - k.r, y0 - k.r);
        let (cw, ch) = (w + 2 * k.r as usize, h + 2 * k.r as usize);
        let inv = 1.0 / (cell * cell) as f32;
        let avg = |bx: i32, by: i32| {
            let mut acc = [0.0f32; 4];
            for y in by * cell..(by + 1) * cell {
                for x in bx * cell..(bx + 1) * cell {
                    let p = src.get_clamped(x, y);
                    for c in 0..4 {
                        acc[c] += p[c];
                    }
                }
            }
            acc.map(|v| v * inv)
        };
        let mut cells = vec![[0.0f32; 4]; cw * ch];
        rows_mut(
            &mut cells,
            cw,
            cw * ch * (cell * cell) as usize,
            |j, row| {
                for (i, v) in row.iter_mut().enumerate() {
                    *v = avg(cx0 + i as i32, cy0 + j as i32);
                }
            },
        );
        let prefix = Prefix::new(cx0, cy0, cw, ch, |x, y| {
            cells[(y - cy0) as usize * cw + (x - cx0) as usize]
        });
        let mut data = vec![[0.0f32; 4]; w * h];
        rows_mut(&mut data, w, w * h * k.spans.len(), |j, row| {
            for (i, v) in row.iter_mut().enumerate() {
                *v = prefix.mean(&k, x0 + i as i32, y0 + j as i32);
            }
        });
        Level::Cells {
            cell,
            x0,
            y0,
            w,
            h,
            data,
        }
    }

    /// Reach of full-resolution kernels.
    fn full_reach(&self) -> i32 {
        match self {
            Level::Full(k) => k.r,
            _ => 0,
        }
    }

    #[inline]
    fn sample(&self, src: &ImageBuf, prefix: &Prefix, x: i32, y: i32) -> [f32; 4] {
        match self {
            Level::Sharp => src.get_clamped(x, y),
            Level::Full(k) => prefix.mean(k, x, y),
            Level::Cells {
                cell,
                x0,
                y0,
                w,
                h,
                data,
            } => {
                let s = *cell as f32;
                let u = ((x as f32 + 0.5) / s - 0.5 - *x0 as f32).clamp(0.0, (*w - 1) as f32);
                let v = ((y as f32 + 0.5) / s - 0.5 - *y0 as f32).clamp(0.0, (*h - 1) as f32);
                let (i0, j0) = (u as usize, v as usize);
                let (i1, j1) = ((i0 + 1).min(w - 1), (j0 + 1).min(h - 1));
                let (fx, fy) = (u - i0 as f32, v - j0 as f32);
                let mut o = [0.0f32; 4];
                for c in 0..4 {
                    let t =
                        data[j0 * w + i0][c] + (data[j0 * w + i1][c] - data[j0 * w + i0][c]) * fx;
                    let b =
                        data[j1 * w + i0][c] + (data[j1 * w + i1][c] - data[j1 * w + i0][c]) * fx;
                    o[c] = t + (b - t) * fy;
                }
                o
            }
        }
    }
}

/// Blur radius per output pixel.
pub enum Radius<'a> {
    Uniform(f32),
    Varying {
        max: f32,
        at: &'a (dyn Fn(i32, i32) -> f32 + Sync),
    },
}

/// Aperture blur of premultiplied `src` over `out` (no color conversion).
pub fn aperture_blur(
    src: &ImageBuf,
    out: IRect,
    iris: Iris,
    radius: Radius,
) -> EngineResult<ImageBuf> {
    let mut dst = ImageBuf::new(out)?;
    if out.is_empty() {
        return Ok(dst);
    }
    let radii: Vec<f32> = match radius {
        Radius::Uniform(r) => vec![r.max(0.0)],
        Radius::Varying { max, .. } => {
            let mut v = vec![0.0];
            let mut r = 1.0f32;
            while r < max {
                v.push(r);
                r *= SQRT_2;
            }
            if max > 0.0 {
                v.push(max);
            }
            v
        }
    };
    let levels: Vec<Level> = radii
        .iter()
        .map(|&r| Level::new(r, iris, src, out))
        .collect();
    let reach = levels.iter().map(Level::full_reach).max().unwrap_or(0);
    let w = out.w as usize;
    let rows = out.h as usize;
    let band_len = BAND * w * 4;
    let cost = w * rows * (2 * reach as usize + 1);
    rows_mut(&mut dst.data, band_len, cost, |b, band| {
        let y0 = out.y + (b * BAND) as i32;
        let n = band.len() / (w * 4);
        let prefix = Prefix::new(
            out.x - reach,
            y0 - reach,
            w + 2 * reach as usize,
            n + 2 * reach as usize,
            |x, y| src.get_clamped(x, y),
        );
        for j in 0..n {
            let y = y0 + j as i32;
            for i in 0..w {
                let x = out.x + i as i32;
                let px = match &radius {
                    Radius::Uniform(_) => levels[0].sample(src, &prefix, x, y),
                    Radius::Varying { max, at } => {
                        let r = at(x, y).clamp(0.0, *max);
                        let k = radii.partition_point(|&v| v <= r).saturating_sub(1);
                        let t = if k + 1 < radii.len() {
                            (r - radii[k]) / (radii[k + 1] - radii[k])
                        } else {
                            0.0
                        };
                        let a = levels[k].sample(src, &prefix, x, y);
                        if t <= 0.0 {
                            a
                        } else {
                            let b = levels[k + 1].sample(src, &prefix, x, y);
                            std::array::from_fn(|c| a[c] + (b[c] - a[c]) * t)
                        }
                    }
                };
                band[(j * w + i) * 4..(j * w + i) * 4 + 4].copy_from_slice(&px);
            }
        }
    });
    Ok(dst)
}

/// `src` in linear light. `tone(encoded, linear)` returns the linear color
/// to blur (brightened highlights), from straight colors.
fn linearize(
    src: &ImageBuf,
    space: ColorSpace,
    tone: impl Fn([f32; 3], [f32; 3]) -> [f32; 3] + Sync,
) -> ImageBuf {
    let mut lin = src.clone();
    let w = lin.rect.w.max(0) as usize;
    let pixels = lin.data.len() / 4;
    rows_mut(&mut lin.data, w * 4, pixels, |_, row| {
        for p in row.chunks_exact_mut(4) {
            let a = p[3];
            if a <= 0.0 {
                continue;
            }
            let c = [p[0] / a, p[1] / a, p[2] / a].map(|v| v.clamp(0.0, 1.0));
            let l = tone(c, c.map(|v| space.decode(v)));
            for k in 0..3 {
                p[k] = l[k] * a;
            }
        }
    });
    lin
}

fn delinearize(buf: &mut ImageBuf, space: ColorSpace) {
    let w = buf.rect.w.max(0) as usize;
    let pixels = buf.data.len() / 4;
    rows_mut(&mut buf.data, w * 4, pixels, |_, row| {
        for p in row.chunks_exact_mut(4) {
            let a = p[3].clamp(0.0, 1.0);
            p[3] = a;
            if a <= 0.0 {
                p[..3].fill(0.0);
                continue;
            }
            for k in 0..3 {
                p[k] = space.encode((p[k] / a).clamp(0.0, 1.0)).clamp(0.0, 1.0) * a;
            }
        }
    });
}

// ------------------------------------------------------------- Lens Blur

/// Where Lens Blur reads depth (white is far unless inverted).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum DepthSource {
    #[default]
    None,
    Transparency,
    LayerMask,
    Channel,
}

/// A layer mask or alpha channel, set by the engine, with the document
/// position of its origin.
#[derive(Clone, Default)]
pub struct DepthMap(pub Option<(Arc<MaskGrid>, (i32, i32))>);

impl PartialEq for DepthMap {
    fn eq(&self, o: &Self) -> bool {
        match (&self.0, &o.0) {
            (None, None) => true,
            (Some(a), Some(b)) => Arc::ptr_eq(&a.0, &b.0) && a.1 == b.1,
            _ => false,
        }
    }
}

impl fmt::Debug for DepthMap {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(if self.0.is_some() {
            "DepthMap(set)"
        } else {
            "DepthMap(none)"
        })
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LensBlur {
    /// Aperture radius in pixels, 0–100.
    pub radius: f32,
    /// Aperture blades: 0 for a circle, or 3–8.
    pub blades: u32,
    /// Blade curvature, 0–1.
    pub curvature: f32,
    /// Aperture rotation in degrees.
    pub rotation: f32,
    /// Specular highlights: brightening, 0–1, of pixels at or above
    /// `threshold` (0–1).
    pub brightness: f32,
    pub threshold: f32,
    pub depth_source: DepthSource,
    /// The alpha channel used with [`DepthSource::Channel`].
    pub depth_channel: u32,
    /// Depth that stays sharp, 0–1.
    pub focal_distance: f32,
    pub invert: bool,
    /// Noise added afterwards (as Add Noise's amount).
    pub noise: f32,
    pub distribution: NoiseDistribution,
    pub monochromatic: bool,
    pub seed: u64,
    /// Set by the engine for the layer mask and channel sources.
    #[serde(skip)]
    pub depth: DepthMap,
    /// Set by the engine: the document's color space.
    #[serde(skip)]
    pub space: ColorSpace,
}

impl Default for LensBlur {
    fn default() -> Self {
        LensBlur {
            radius: 15.0,
            blades: 6,
            curvature: 0.0,
            rotation: 0.0,
            brightness: 0.0,
            threshold: 1.0,
            depth_source: DepthSource::None,
            depth_channel: 0,
            focal_distance: 0.0,
            invert: false,
            noise: 0.0,
            distribution: NoiseDistribution::Uniform,
            monochromatic: false,
            seed: 1,
            depth: DepthMap::default(),
            space: ColorSpace::default(),
        }
    }
}

fn unit(v: f32) -> bool {
    v.is_finite() && (0.0..=1.0).contains(&v)
}

impl LensBlur {
    pub fn validate(&self) -> Result<(), String> {
        if !(self.radius.is_finite() && (0.0..=LENS_BLUR_MAX_RADIUS).contains(&self.radius)) {
            return Err("lens blur radius must be in 0..=100".into());
        }
        if self.blades != 0 && !(3..=8).contains(&self.blades) {
            return Err("an aperture has 3 to 8 blades (0 for a circle)".into());
        }
        if !(unit(self.curvature)
            && self.rotation.is_finite()
            && unit(self.brightness)
            && unit(self.threshold)
            && unit(self.focal_distance)
            && unit(self.noise))
        {
            return Err("lens blur parameters out of range".into());
        }
        Ok(())
    }

    pub fn halo(&self) -> i32 {
        halo(self.radius)
    }

    fn iris(&self) -> Iris {
        Iris {
            blades: self.blades,
            curvature: self.curvature,
            rotation: self.rotation,
        }
    }

    pub fn apply(&self, input: &ImageBuf, out: IRect) -> EngineResult<ImageBuf> {
        self.validate()
            .map_err(engine_core::error::EngineError::InvalidParameter)?;
        let boost = 1.0 + MAX_BOOST * self.brightness;
        let threshold = self.threshold;
        let lin = linearize(input, self.space, |c, l| {
            if boost > 1.0 && luminosity(c[0], c[1], c[2]) >= threshold {
                l.map(|v| v * boost)
            } else {
                l
            }
        });
        let (focal, invert, radius) = (self.focal_distance, self.invert, self.radius);
        let depth_at = |x: i32, y: i32| -> f32 {
            let d = match (self.depth_source, &self.depth.0) {
                (DepthSource::Transparency, _) => input.get_clamped(x, y)[3],
                (DepthSource::LayerMask | DepthSource::Channel, Some((m, o))) => {
                    m.coverage(x - o.0, y - o.1)
                }
                _ => 0.0,
            };
            let d = if invert { 1.0 - d } else { d };
            radius * (d - focal).abs()
        };
        let mut blurred = if self.depth_source == DepthSource::None {
            aperture_blur(&lin, out, self.iris(), Radius::Uniform(radius))?
        } else {
            aperture_blur(
                &lin,
                out,
                self.iris(),
                Radius::Varying {
                    max: radius,
                    at: &depth_at,
                },
            )?
        };
        delinearize(&mut blurred, self.space);
        if self.noise > 0.0 {
            blurred = add_noise(
                &blurred,
                self.noise,
                self.distribution,
                self.monochromatic,
                self.seed,
                out,
            )?;
        }
        Ok(blurred)
    }
}

// ----------------------------------------------------------- Blur Gallery

/// Bokeh and grain shared by the Blur Gallery filters.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct GalleryEffects {
    /// Brightening, 0–1, of pixels whose brightness is within `light_range`.
    pub light_bokeh: f32,
    /// Extra saturation, 0–1, of the brightened pixels.
    pub bokeh_color: f32,
    pub light_range: [f32; 2],
    /// Gaussian noise added afterwards (as Add Noise's amount).
    pub noise: f32,
    pub monochromatic: bool,
    pub seed: u64,
}

impl Default for GalleryEffects {
    fn default() -> Self {
        GalleryEffects {
            light_bokeh: 0.0,
            bokeh_color: 0.0,
            light_range: [0.75, 1.0],
            noise: 0.0,
            monochromatic: false,
            seed: 1,
        }
    }
}

impl GalleryEffects {
    fn validate(&self) -> Result<(), String> {
        let [lo, hi] = self.light_range;
        if unit(self.light_bokeh)
            && unit(self.bokeh_color)
            && unit(lo)
            && unit(hi)
            && lo <= hi
            && unit(self.noise)
        {
            Ok(())
        } else {
            Err("blur effects out of range".into())
        }
    }

    fn run(
        &self,
        input: &ImageBuf,
        out: IRect,
        space: ColorSpace,
        radius: Radius,
    ) -> EngineResult<ImageBuf> {
        let boost = 1.0 + MAX_BOOST * self.light_bokeh;
        let sat = 1.0 + 3.0 * self.bokeh_color;
        let [lo, hi] = self.light_range;
        // Brighten (and saturate) highlights in the light range.
        let lin = linearize(input, space, |c, l| {
            let y = luminosity(c[0], c[1], c[2]);
            if boost <= 1.0 || y < lo || y > hi {
                return l;
            }
            let m = luminosity(l[0], l[1], l[2]);
            l.map(|v| (m + (v - m) * sat).max(0.0) * boost)
        });
        let mut blurred = aperture_blur(&lin, out, Iris::CIRCLE, radius)?;
        delinearize(&mut blurred, space);
        if self.noise > 0.0 {
            blurred = add_noise(
                &blurred,
                self.noise,
                NoiseDistribution::Gaussian,
                self.monochromatic,
                self.seed,
                out,
            )?;
        }
        Ok(blurred)
    }
}

fn blur_ok(b: f32) -> bool {
    b.is_finite() && (0.0..=GALLERY_MAX_BLUR).contains(&b)
}

fn coord_ok(v: &[f32]) -> bool {
    v.iter().all(|x| x.is_finite() && x.abs() <= 1e7)
}

/// A Field Blur pin: a document position and the blur there.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Pin {
    pub x: f32,
    pub y: f32,
    pub blur: f32,
}

/// Field Blur: blur interpolated between pins (inverse squared distance).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct FieldBlur {
    pub pins: Vec<Pin>,
    pub effects: GalleryEffects,
    #[serde(skip)]
    pub space: ColorSpace,
}

impl Default for FieldBlur {
    fn default() -> Self {
        FieldBlur {
            pins: vec![Pin {
                x: 0.0,
                y: 0.0,
                blur: 15.0,
            }],
            effects: GalleryEffects::default(),
            space: ColorSpace::default(),
        }
    }
}

impl FieldBlur {
    pub fn validate(&self) -> Result<(), String> {
        if self.pins.is_empty() || self.pins.len() > MAX_PINS {
            return Err(format!("Field Blur needs 1 to {MAX_PINS} pins"));
        }
        if !self
            .pins
            .iter()
            .all(|p| coord_ok(&[p.x, p.y]) && blur_ok(p.blur))
        {
            return Err("Field Blur pin out of range".into());
        }
        self.effects.validate()
    }

    fn max_blur(&self) -> f32 {
        self.pins.iter().map(|p| p.blur).fold(0.0, f32::max)
    }

    pub fn halo(&self) -> i32 {
        halo(self.max_blur())
    }

    pub fn blur_at(&self, x: f32, y: f32) -> f32 {
        let (mut num, mut den) = (0.0f64, 0.0f64);
        for p in &self.pins {
            let d2 = ((x - p.x) as f64).powi(2) + ((y - p.y) as f64).powi(2);
            if d2 < 1e-6 {
                return p.blur;
            }
            num += p.blur as f64 / d2;
            den += 1.0 / d2;
        }
        (num / den) as f32
    }

    pub fn apply(&self, input: &ImageBuf, out: IRect) -> EngineResult<ImageBuf> {
        self.validate()
            .map_err(engine_core::error::EngineError::InvalidParameter)?;
        let at = |x: i32, y: i32| self.blur_at(x as f32 + 0.5, y as f32 + 0.5);
        let first = self.pins[0].blur;
        let radius = if self.pins.iter().all(|p| p.blur == first) {
            Radius::Uniform(first)
        } else {
            Radius::Varying {
                max: self.max_blur(),
                at: &at,
            }
        };
        self.effects.run(input, out, self.space, radius)
    }
}

/// Iris Blur: sharp inside an ellipse, blurring towards its edge.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct IrisBlur {
    pub center: [f32; 2],
    /// Ellipse half-axes in pixels.
    pub radius: [f32; 2],
    /// Ellipse rotation in degrees.
    pub angle: f32,
    /// Fraction of the ellipse over which the blur ramps up (0–1); the rest
    /// stays sharp.
    pub feather: f32,
    pub blur: f32,
    pub effects: GalleryEffects,
    #[serde(skip)]
    pub space: ColorSpace,
}

impl Default for IrisBlur {
    fn default() -> Self {
        IrisBlur {
            center: [0.0, 0.0],
            radius: [100.0, 100.0],
            angle: 0.0,
            feather: 0.5,
            blur: 15.0,
            effects: GalleryEffects::default(),
            space: ColorSpace::default(),
        }
    }
}

fn smoothstep(e0: f32, e1: f32, x: f32) -> f32 {
    if e1 <= e0 {
        return if x >= e1 { 1.0 } else { 0.0 };
    }
    let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

impl IrisBlur {
    pub fn validate(&self) -> Result<(), String> {
        let ok = coord_ok(&self.center)
            && self
                .radius
                .iter()
                .all(|r| r.is_finite() && *r >= 1.0 && *r <= 1e7)
            && self.angle.is_finite()
            && unit(self.feather)
            && blur_ok(self.blur);
        if !ok {
            return Err("Iris Blur parameters out of range".into());
        }
        self.effects.validate()
    }

    pub fn halo(&self) -> i32 {
        halo(self.blur)
    }

    pub fn blur_at(&self, x: f32, y: f32) -> f32 {
        let (s, c) = self.angle.to_radians().sin_cos();
        let (dx, dy) = (x - self.center[0], y - self.center[1]);
        let u = (dx * c + dy * s) / self.radius[0];
        let v = (-dx * s + dy * c) / self.radius[1];
        let d = (u * u + v * v).sqrt();
        self.blur * smoothstep(1.0 - self.feather, 1.0, d)
    }

    pub fn apply(&self, input: &ImageBuf, out: IRect) -> EngineResult<ImageBuf> {
        self.validate()
            .map_err(engine_core::error::EngineError::InvalidParameter)?;
        let at = |x: i32, y: i32| self.blur_at(x as f32 + 0.5, y as f32 + 0.5);
        let radius = Radius::Varying {
            max: self.blur,
            at: &at,
        };
        self.effects.run(input, out, self.space, radius)
    }
}

/// Tilt-Shift: a sharp band through `center` at `angle`, blurring over
/// `transition` pixels beyond `focus` pixels from its center line.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TiltShift {
    pub center: [f32; 2],
    /// Direction of the band in degrees (0: horizontal).
    pub angle: f32,
    pub focus: f32,
    pub transition: f32,
    pub blur: f32,
    pub effects: GalleryEffects,
    #[serde(skip)]
    pub space: ColorSpace,
}

impl Default for TiltShift {
    fn default() -> Self {
        TiltShift {
            center: [0.0, 0.0],
            angle: 0.0,
            focus: 50.0,
            transition: 100.0,
            blur: 15.0,
            effects: GalleryEffects::default(),
            space: ColorSpace::default(),
        }
    }
}

impl TiltShift {
    pub fn validate(&self) -> Result<(), String> {
        let ok = coord_ok(&self.center)
            && self.angle.is_finite()
            && self.focus.is_finite()
            && (0.0..=1e7).contains(&self.focus)
            && self.transition.is_finite()
            && (0.0..=1e7).contains(&self.transition)
            && blur_ok(self.blur);
        if !ok {
            return Err("Tilt-Shift parameters out of range".into());
        }
        self.effects.validate()
    }

    pub fn halo(&self) -> i32 {
        halo(self.blur)
    }

    pub fn blur_at(&self, x: f32, y: f32) -> f32 {
        let (s, c) = self.angle.to_radians().sin_cos();
        let d = (-(x - self.center[0]) * s + (y - self.center[1]) * c).abs();
        self.blur * smoothstep(self.focus, self.focus + self.transition, d)
    }

    pub fn apply(&self, input: &ImageBuf, out: IRect) -> EngineResult<ImageBuf> {
        self.validate()
            .map_err(engine_core::error::EngineError::InvalidParameter)?;
        let at = |x: i32, y: i32| self.blur_at(x as f32 + 0.5, y as f32 + 0.5);
        let radius = Radius::Varying {
            max: self.blur,
            at: &at,
        };
        self.effects.run(input, out, self.space, radius)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::filter::{Filter, Halo};

    fn image(rect: IRect) -> ImageBuf {
        let mut b = ImageBuf::new(rect).expect("buffer");
        for y in rect.y..rect.bottom() {
            for x in rect.x..rect.right() {
                let v = engine_core::rng::hash01(x, y, 7);
                let a = if (x / 7 + y / 5) % 4 == 0 { 0.5 } else { 1.0 };
                b.set(x, y, [v * a, (1.0 - v) * 0.7 * a, 0.3 * a, a]);
            }
        }
        b
    }

    fn max_diff(a: &ImageBuf, b: &ImageBuf) -> f32 {
        a.data
            .iter()
            .zip(&b.data)
            .map(|(x, y)| (x - y).abs())
            .fold(0.0, f32::max)
    }

    #[test]
    fn kernels_have_the_aperture_area() {
        for r in [3.0f32, 10.0, 20.0] {
            let k = Kernel::new(r, Iris::CIRCLE);
            let area = 1.0 / k.inv_area;
            let disc = (PI * r * r) as f64;
            assert!((area - disc).abs() / disc < 0.08, "r {r}: {area} vs {disc}");
            // A hexagon (corner radius r) has area 3√3/2·r².
            let k = Kernel::new(
                r,
                Iris {
                    blades: 6,
                    curvature: 0.0,
                    rotation: 0.0,
                },
            );
            let hex = 1.5 * 3f64.sqrt() * (r * r) as f64;
            let area = 1.0 / k.inv_area;
            assert!((area - hex).abs() / hex < 0.1, "r {r}: {area} vs {hex}");
        }
    }

    #[test]
    fn a_flat_image_stays_flat() {
        let r = IRect::new(0, 0, 80, 60);
        let mut img = ImageBuf::new(r).expect("buffer");
        img.fill([0.2, 0.4, 0.6, 1.0]);
        for radius in [0.0, 5.0, 40.0, 100.0] {
            let lb = LensBlur {
                radius,
                ..LensBlur::default()
            };
            let out = lb.apply(&img, r).expect("blur");
            for p in out.data.chunks_exact(4) {
                assert!(
                    (p[0] - 0.2).abs() < 1e-4 && (p[2] - 0.6).abs() < 1e-4,
                    "{radius}: {p:?}"
                );
            }
        }
    }

    #[test]
    fn a_point_spreads_into_the_aperture_shape() {
        let r = IRect::new(0, 0, 41, 41);
        let mut img = ImageBuf::new(r).expect("buffer");
        img.fill([0.0, 0.0, 0.0, 1.0]);
        img.set(20, 20, [1.0, 1.0, 1.0, 1.0]);
        let lb = LensBlur {
            radius: 10.0,
            blades: 0,
            space: ColorSpace::default(),
            ..LensBlur::default()
        };
        let out = lb.apply(&img, r).expect("blur");
        // Lit inside the disc, dark outside it.
        assert!(out.get(20, 12)[0] > 0.0);
        assert!(out.get(27, 27)[0] > 0.0);
        assert_eq!(out.get(20, 9)[0], 0.0);
        assert_eq!(out.get(28, 28)[0], 0.0);
        // Equal inside: a flat disc, not a Gaussian.
        assert!((out.get(20, 20)[0] - out.get(26, 20)[0]).abs() < 1e-5);
    }

    #[test]
    fn highlights_get_brighter_bokeh() {
        let r = IRect::new(0, 0, 41, 41);
        let mut img = ImageBuf::new(r).expect("buffer");
        img.fill([0.1, 0.1, 0.1, 1.0]);
        img.set(20, 20, [1.0, 1.0, 1.0, 1.0]);
        let plain = LensBlur {
            radius: 6.0,
            ..LensBlur::default()
        };
        let lit = LensBlur {
            brightness: 1.0,
            threshold: 0.9,
            ..plain.clone()
        };
        let a = plain.apply(&img, r).expect("blur").get(22, 20)[0];
        let b = lit.apply(&img, r).expect("blur").get(22, 20)[0];
        assert!(b > a + 0.05, "{a} {b}");
    }

    #[test]
    fn chunks_match_the_whole() {
        let full = IRect::new(0, 0, 300, 200);
        let img = image(full);
        let mut depth = MaskGrid::new(0);
        let ramp: Vec<u8> = (0..200 * 300)
            .map(|i| ((i % 300) * 255 / 300) as u8)
            .collect();
        depth.write_u8(full, &ramp, |_, v| v);
        let depth = DepthMap(Some((Arc::new(depth), (0, 0))));
        let cases = [
            Filter::LensBlur(Box::new(LensBlur {
                radius: 30.0,
                brightness: 0.5,
                threshold: 0.7,
                depth_source: DepthSource::LayerMask,
                focal_distance: 0.3,
                depth: depth.clone(),
                noise: 0.05,
                ..LensBlur::default()
            })),
            Filter::LensBlur(Box::new(LensBlur {
                radius: 8.0,
                depth_source: DepthSource::Transparency,
                ..LensBlur::default()
            })),
            Filter::IrisBlur(Box::new(IrisBlur {
                center: [150.0, 100.0],
                radius: [60.0, 40.0],
                angle: 20.0,
                blur: 40.0,
                ..IrisBlur::default()
            })),
            Filter::FieldBlur(Box::new(FieldBlur {
                pins: vec![
                    Pin {
                        x: 20.0,
                        y: 20.0,
                        blur: 0.0,
                    },
                    Pin {
                        x: 280.0,
                        y: 180.0,
                        blur: 26.0,
                    },
                ],
                ..FieldBlur::default()
            })),
        ];
        for (n, f) in cases.iter().enumerate() {
            let Halo::Pixels(h) = f.halo() else {
                panic!("global")
            };
            let inner = full.inflate(-h);
            let whole = f.apply(&img, inner).expect("whole");
            let chunk = IRect::new(inner.x + 7, inner.y + 3, inner.w / 2, inner.h / 2 + 1);
            let input = img.crop(chunk.inflate(h)).expect("crop");
            let part = f.apply(&input, chunk).expect("part");
            let expect = whole.crop(chunk).expect("crop");
            assert!(max_diff(&part, &expect) < 1e-5, "case {n}");
        }
    }

    #[test]
    fn blur_geometry() {
        let t = TiltShift {
            center: [100.0, 100.0],
            angle: 0.0,
            focus: 10.0,
            transition: 20.0,
            blur: 30.0,
            ..TiltShift::default()
        };
        assert_eq!(t.blur_at(5.0, 105.0), 0.0);
        assert_eq!(t.blur_at(5.0, 140.0), 30.0);
        assert_eq!(t.blur_at(5.0, 60.0), 30.0);
        let i = IrisBlur {
            center: [0.0, 0.0],
            radius: [100.0, 50.0],
            feather: 0.5,
            blur: 10.0,
            ..IrisBlur::default()
        };
        assert_eq!(i.blur_at(40.0, 0.0), 0.0);
        assert_eq!(i.blur_at(0.0, 60.0), 10.0);
        let f = FieldBlur {
            pins: vec![
                Pin {
                    x: 0.0,
                    y: 0.0,
                    blur: 0.0,
                },
                Pin {
                    x: 100.0,
                    y: 0.0,
                    blur: 20.0,
                },
            ],
            ..FieldBlur::default()
        };
        assert!((f.blur_at(50.0, 0.0) - 10.0).abs() < 1e-4);
        assert_eq!(f.blur_at(100.0, 0.0), 20.0);
        assert!(f.validate().is_ok());
        assert!(
            FieldBlur {
                pins: vec![],
                ..FieldBlur::default()
            }
            .validate()
            .is_err()
        );
        assert!(
            LensBlur {
                blades: 2,
                ..LensBlur::default()
            }
            .validate()
            .is_err()
        );
        assert!(
            LensBlur {
                radius: 101.0,
                ..LensBlur::default()
            }
            .validate()
            .is_err()
        );
    }
}
