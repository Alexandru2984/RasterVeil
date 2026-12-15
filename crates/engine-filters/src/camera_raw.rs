//! Camera Raw: photographic development of an image in one filter, in the
//! order of raw developers: white balance and exposure in linear light,
//! dehaze, local and global tone, color (Oklab), vignette, sharpening.
//!
//! * White balance: Bradford chromatic adaptation from an illuminant moved
//!   along the Planckian locus (temperature) and across it (tint).
//! * Dehaze: dark channel prior (He, Sun and Tang, CVPR 2009) with the
//!   transmission refined by a guided filter (He, Sun and Tang, PAMI 2013).
//! * Highlights, Shadows, Clarity and Texture: a base/detail decomposition
//!   of perceptual luminance with an edge-preserving guided filter, so tone
//!   changes follow regions instead of single pixels.
//! * Color: Oklab (Ottosson 2020) lightness, chroma and hue.
//!
//! Guided filters with large radii run on a reduced grid anchored to the
//! frame (He and Sun's fast guided filter), so pieces of an image, each read
//! with [`CameraRaw::halo`] pixels around it, match the whole.
//!
//! Radii scale with the image frame (its shorter side), so results look
//! the same at any resolution.

use crate::blur::{gaussian_halo, gaussian_kernel};
use engine_color::adapt;
use engine_color::spaces::ColorSpace;
use engine_core::buffer::ImageBuf;
use engine_core::error::{EngineError, EngineResult};
use engine_core::geom::IRect;
use engine_core::par::*;
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;

/// A color wheel of Color Grading.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Wheel {
    /// Degrees, 0–360 (0 = red, as on an HSV wheel).
    pub hue: f32,
    /// 0–100.
    pub saturation: f32,
    /// −100–100.
    pub luminance: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ColorGrading {
    pub shadows: Wheel,
    pub midtones: Wheel,
    pub highlights: Wheel,
    pub global: Wheel,
    /// Overlap of the tonal ranges, 0–100.
    pub blending: f32,
    /// Shifts the split between shadows and highlights, −100–100.
    pub balance: f32,
}

impl Default for ColorGrading {
    fn default() -> Self {
        ColorGrading {
            shadows: Wheel::default(),
            midtones: Wheel::default(),
            highlights: Wheel::default(),
            global: Wheel::default(),
            blending: 50.0,
            balance: 0.0,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Sharpening {
    /// 0–150.
    pub amount: f32,
    /// Pixels, 0.5–3.
    pub radius: f32,
    /// Halo suppression: 0 suppresses halos most, 100 none. 0–100.
    pub detail: f32,
    /// Restricts sharpening to edges, 0–100.
    pub masking: f32,
}

impl Default for Sharpening {
    fn default() -> Self {
        Sharpening {
            amount: 0.0,
            radius: 1.0,
            detail: 25.0,
            masking: 0.0,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Vignette {
    /// Negative darkens the corners, positive lightens them. −100–100.
    pub amount: f32,
    /// Where the falloff starts, 0–100.
    pub midpoint: f32,
    /// −100 (rectangular) to 100 (circular); 0 follows the frame's aspect.
    pub roundness: f32,
    /// Softness of the falloff, 0–100.
    pub feather: f32,
    /// Protects bright areas when darkening, 0–100.
    pub highlights: f32,
}

impl Default for Vignette {
    fn default() -> Self {
        Vignette {
            amount: 0.0,
            midpoint: 50.0,
            roundness: 0.0,
            feather: 50.0,
            highlights: 0.0,
        }
    }
}

/// Camera Raw Filter settings. Slider values use the ranges of common raw
/// developers (mostly −100–100); every default leaves the image unchanged.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct CameraRaw {
    /// Relative white balance, −100 (cooler) to 100 (warmer).
    pub temperature: f32,
    /// −100 (greener) to 100 (more magenta).
    pub tint: f32,
    /// Stops, −5–5.
    pub exposure: f32,
    pub contrast: f32,
    pub highlights: f32,
    pub shadows: f32,
    pub whites: f32,
    pub blacks: f32,
    pub texture: f32,
    pub clarity: f32,
    pub dehaze: f32,
    pub vibrance: f32,
    pub saturation: f32,
    /// Hue, saturation and luminance per band (−100–100): red, orange,
    /// yellow, green, aqua, blue, purple, magenta.
    pub hsl: [[f32; 3]; 8],
    pub grading: ColorGrading,
    pub sharpening: Sharpening,
    /// Luminance noise reduction, 0–100.
    pub noise_reduction: f32,
    /// Color noise reduction, 0–100.
    pub color_noise_reduction: f32,
    pub vignette: Vignette,
    /// Set by the engine: the image frame that the vignette and the radii
    /// refer to (the region when absent).
    pub frame: Option<IRect>,
    /// Set by the engine: Dehaze's atmospheric light in linear RGB
    /// (estimated from the input when absent).
    pub haze: Option<[f32; 3]>,
    /// Set by the engine: the document's color space.
    pub space: ColorSpace,
}

impl Default for CameraRaw {
    fn default() -> Self {
        CameraRaw {
            temperature: 0.0,
            tint: 0.0,
            exposure: 0.0,
            contrast: 0.0,
            highlights: 0.0,
            shadows: 0.0,
            whites: 0.0,
            blacks: 0.0,
            texture: 0.0,
            clarity: 0.0,
            dehaze: 0.0,
            vibrance: 0.0,
            saturation: 0.0,
            hsl: [[0.0; 3]; 8],
            grading: ColorGrading::default(),
            sharpening: Sharpening::default(),
            noise_reduction: 0.0,
            color_noise_reduction: 0.0,
            vignette: Vignette::default(),
            frame: None,
            haze: None,
            space: ColorSpace::Srgb,
        }
    }
}

/// Radii in pixels for a frame.
struct Radii {
    /// Guided filter radius of the tone base layer.
    base: usize,
    /// Gaussian sigma separating Texture from Clarity detail.
    texture: f32,
    /// Dark channel patch radius.
    patch: usize,
    /// Guided filter radius refining the haze transmission.
    haze: usize,
}

fn radii(frame: IRect) -> Radii {
    let m = frame.w.min(frame.h).max(1) as f32;
    Radii {
        base: (m / 40.0).clamp(4.0, 64.0) as usize,
        texture: (m / 800.0).clamp(1.0, 4.0),
        patch: (m / 200.0).clamp(2.0, 15.0) as usize,
        haze: (m / 30.0).clamp(8.0, 60.0) as usize,
    }
}

/// Luminance noise reduction: guided filter radius.
const NR_RADIUS: usize = 2;
/// Hue centers (Oklab degrees) of the HSL bands.
const BANDS: [f32; 8] = [29.2, 55.0, 109.8, 142.5, 194.8, 264.1, 295.0, 328.4];

/// A working buffer's size and its offset from the frame's origin. The
/// offset anchors reduced grids to the frame, so that a piece of an image
/// is developed exactly as the same pixels of the whole.
#[derive(Clone, Copy)]
pub(crate) struct Grid {
    pub(crate) w: usize,
    pub(crate) h: usize,
    pub(crate) ox: usize,
    pub(crate) oy: usize,
}

impl Grid {
    pub(crate) fn len(&self) -> usize {
        self.w * self.h
    }
}

/// Cell size of the reduced grid of a guided filter of radius `r`.
fn cell(r: usize) -> usize {
    (r / 8).clamp(1, 4)
}

/// Pixels a guided filter of radius `r` reads around an output pixel.
pub(crate) fn guided_halo(r: usize) -> i32 {
    let s = cell(r);
    ((2 * r.div_ceil(s) + 2) * s) as i32
}

impl CameraRaw {
    pub fn validate(&self) -> Result<(), String> {
        let check = |v: f32, lo: f32, hi: f32, name: &str| {
            if v.is_finite() && (lo..=hi).contains(&v) {
                Ok(())
            } else {
                Err(format!("{name} must be between {lo} and {hi}"))
            }
        };
        for (v, name) in [
            (self.temperature, "temperature"),
            (self.tint, "tint"),
            (self.contrast, "contrast"),
            (self.highlights, "highlights"),
            (self.shadows, "shadows"),
            (self.whites, "whites"),
            (self.blacks, "blacks"),
            (self.texture, "texture"),
            (self.clarity, "clarity"),
            (self.dehaze, "dehaze"),
            (self.vibrance, "vibrance"),
            (self.saturation, "saturation"),
            (self.grading.balance, "balance"),
            (self.vignette.amount, "vignette amount"),
            (self.vignette.roundness, "roundness"),
        ] {
            check(v, -100.0, 100.0, name)?;
        }
        check(self.exposure, -5.0, 5.0, "exposure")?;
        for band in &self.hsl {
            for v in band {
                check(*v, -100.0, 100.0, "color mixer values")?;
            }
        }
        let g = &self.grading;
        for w in [g.shadows, g.midtones, g.highlights, g.global] {
            check(w.hue, 0.0, 360.0, "hue")?;
            check(w.saturation, 0.0, 100.0, "saturation")?;
            check(w.luminance, -100.0, 100.0, "luminance")?;
        }
        check(g.blending, 0.0, 100.0, "blending")?;
        let s = &self.sharpening;
        check(s.amount, 0.0, 150.0, "sharpening amount")?;
        check(s.radius, 0.5, 3.0, "sharpening radius")?;
        check(s.detail, 0.0, 100.0, "detail")?;
        check(s.masking, 0.0, 100.0, "masking")?;
        check(self.noise_reduction, 0.0, 100.0, "noise reduction")?;
        check(
            self.color_noise_reduction,
            0.0,
            100.0,
            "color noise reduction",
        )?;
        let v = &self.vignette;
        check(v.midpoint, 0.0, 100.0, "midpoint")?;
        check(v.feather, 0.0, 100.0, "feather")?;
        check(v.highlights, 0.0, 100.0, "vignette highlights")?;
        if let Some(a) = self.haze
            && !a.iter().all(|v| v.is_finite() && *v > 0.0 && *v <= 64.0)
        {
            return Err("invalid atmospheric light".into());
        }
        if let Some(f) = self.frame
            && f.is_empty()
        {
            return Err("empty frame".into());
        }
        Ok(())
    }

    fn local_tone(&self) -> bool {
        self.texture != 0.0 || self.clarity != 0.0 || self.highlights != 0.0 || self.shadows != 0.0
    }

    fn tone(&self) -> bool {
        self.local_tone()
            || self.noise_reduction > 0.0
            || self.whites != 0.0
            || self.blacks != 0.0
            || self.contrast != 0.0
    }

    fn grading_active(&self) -> bool {
        let g = &self.grading;
        [g.shadows, g.midtones, g.highlights, g.global]
            .iter()
            .any(|w| w.saturation != 0.0 || w.luminance != 0.0)
    }

    fn color(&self) -> bool {
        self.vibrance != 0.0
            || self.saturation != 0.0
            || self.color_noise_reduction > 0.0
            || self.hsl.iter().flatten().any(|v| *v != 0.0)
            || self.grading_active()
    }

    fn color_nr_sigma(&self) -> f32 {
        0.5 + self.color_noise_reduction / 100.0 * 3.5
    }

    pub fn is_identity(&self) -> bool {
        self.temperature == 0.0
            && self.tint == 0.0
            && self.exposure == 0.0
            && self.dehaze == 0.0
            && !self.tone()
            && !self.color()
            && self.vignette.amount == 0.0
            && self.sharpening.amount == 0.0
    }

    /// Pixels needed around each output pixel, for `frame`.
    pub fn halo(&self, frame: IRect) -> i32 {
        let r = radii(frame);
        let mut h = 0i32;
        if self.dehaze > 0.0 {
            h += r.patch as i32 + guided_halo(r.haze);
        }
        if self.noise_reduction > 0.0 {
            h += guided_halo(NR_RADIUS);
        }
        if self.local_tone() {
            h += guided_halo(r.base).max(gaussian_halo(r.texture));
        }
        if self.color_noise_reduction > 0.0 {
            h += gaussian_halo(self.color_nr_sigma());
        }
        if self.sharpening.amount > 0.0 {
            h += gaussian_halo(self.sharpening.radius);
            if self.sharpening.masking > 0.0 {
                h += gaussian_halo(1.0) + 1;
            }
        }
        h + 1
    }

    /// Develops `input` (premultiplied, encoded in `space`); the result
    /// covers `out`.
    pub fn apply(&self, input: &ImageBuf, out: IRect) -> EngineResult<ImageBuf> {
        self.validate().map_err(EngineError::InvalidParameter)?;
        if out.is_empty() || input.rect.is_empty() {
            return ImageBuf::new(out);
        }
        if self.is_identity() {
            return if input.rect == out {
                Ok(input.clone())
            } else {
                input.crop(out)
            };
        }
        let frame = self.frame.unwrap_or(input.rect);
        // Pixels outside the frame (transparent beyond the canvas or the
        // selection's bounds) take no part in the neighborhood operations.
        let inside = input.rect.intersect(&frame);
        if out.intersect(&inside) != out {
            return Err(EngineError::InvalidParameter(
                "Camera Raw output must lie inside its frame".into(),
            ));
        }
        let cropped;
        let input = if inside == input.rect {
            input
        } else {
            cropped = input.crop(inside)?;
            &cropped
        };
        let r = radii(frame);
        let rect = input.rect;
        let g = Grid {
            w: rect.w as usize,
            h: rect.h as usize,
            ox: (rect.x - frame.x) as usize,
            oy: (rect.y - frame.y) as usize,
        };
        let (w, n) = (g.w, g.len());
        let tf = Transfer::new(self.space);
        let to_xyz = self.space.primaries().to_xyz;
        let luma = [
            to_xyz[1][0] as f32,
            to_xyz[1][1] as f32,
            to_xyz[1][2] as f32,
        ];

        // Linear light, straight alpha, with white balance and exposure.
        let mut m = if self.temperature != 0.0 || self.tint != 0.0 {
            white_balance_matrix(self.temperature / 100.0, self.tint / 100.0, &to_xyz)
        } else {
            [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]]
        };
        let k = 2f32.powf(self.exposure);
        m.iter_mut().flatten().for_each(|v| *v *= k);
        let mut rgb = vec![[0.0f32; 3]; n];
        rows_mut(&mut rgb, w, n, |y, row| {
            let src = &input.data[y * w * 4..(y + 1) * w * 4];
            for (c, p) in row.iter_mut().zip(src.chunks_exact(4)) {
                let a = p[3];
                if a > 0.0 {
                    let lin = [0, 1, 2].map(|k| tf.decode((p[k] / a).max(0.0)));
                    *c = mul3(&m, lin).map(|v| v.max(0.0));
                }
            }
        });

        if self.dehaze != 0.0 {
            let a = self
                .haze
                .unwrap_or_else(|| haze_of(&rgb, g.w, g.h, r.patch));
            dehaze(&mut rgb, g, a, self.dehaze / 100.0, &r, luma);
        }
        if self.tone() {
            self.tone_stage(&mut rgb, g, &r, luma);
        }
        if self.color() {
            self.color_stage(&mut rgb, g, &to_xyz);
        }
        if self.vignette.amount != 0.0 {
            vignette(&mut rgb, rect, frame, &self.vignette, luma);
        }
        if self.sharpening.amount > 0.0 {
            sharpen(&mut rgb, g, &self.sharpening, luma);
        }

        let mut buf = ImageBuf::new(out)?;
        let ow = out.w as usize;
        let (sx, sy) = ((out.x - rect.x) as usize, (out.y - rect.y) as usize);
        rows_mut(&mut buf.data, ow * 4, ow * out.h as usize, |y, row| {
            let base = (sy + y) * w + sx;
            for (x, d) in row.chunks_exact_mut(4).enumerate() {
                let si = base + x;
                let a = input.data[si * 4 + 3];
                let c = rgb[si];
                for k in 0..3 {
                    d[k] = tf.encode(c[k]).min(1.0) * a;
                }
                d[3] = a;
            }
        });
        Ok(buf)
    }

    /// Luminance noise reduction, Highlights/Shadows, Texture, Clarity and
    /// the global tone curve, on √Y (a perceptual scale) with colors scaled
    /// by the change in luminance.
    fn tone_stage(&self, rgb: &mut [[f32; 3]], g: Grid, r: &Radii, luma: [f32; 3]) {
        let y = par_map(rgb, |c| dot(luma, *c).max(0.0));
        let mut p = par_map(&y, |v| v.sqrt());
        if self.noise_reduction > 0.0 {
            let s = self.noise_reduction / 100.0;
            p = guided(&p, &p, g, NR_RADIUS, s * s * 0.01);
        }
        if self.local_tone() {
            let base = guided(&p, &p, g, r.base, 0.02);
            let small = gauss1(&p, g.w, g.h, r.texture);
            let tex = (1.0 + self.texture / 100.0).max(0.0);
            let hl = self.highlights / 100.0;
            let sh = self.shadows / 100.0;
            let cl = self.clarity / 100.0;
            rows_mut(&mut p, g.w, g.len(), |row_y, row| {
                let o = row_y * g.w;
                for (x, v) in row.iter_mut().enumerate() {
                    let (b0, sm) = (base[o + x], small[o + x]);
                    let fine = *v - sm;
                    let mid = sm - b0;
                    let bc = b0.clamp(0.0, 1.0);
                    let midtone = 4.0 * bc * (1.0 - bc);
                    let cla = (1.0 + cl * 1.5 * (0.3 + 0.7 * midtone)).max(0.0);
                    let mut b = b0;
                    b += 0.25 * hl * smoothstep(0.4, 1.0, b0);
                    b += 0.25 * sh * (1.0 - smoothstep(0.0, 0.6, b0));
                    *v = b + mid * cla + fine * tex;
                }
            });
        }
        let curve = ToneCurve::new(
            self.whites / 100.0,
            self.blacks / 100.0,
            self.contrast / 100.0,
        );
        rows_mut(rgb, g.w, g.len(), |row_y, row| {
            let o = row_y * g.w;
            for (x, c) in row.iter_mut().enumerate() {
                let q = curve.eval(p[o + x]);
                let (y0, y1) = (y[o + x], q * q);
                *c = if y0 > 1e-7 {
                    let k = y1 / y0;
                    c.map(|v| v * k)
                } else {
                    [y1; 3]
                };
            }
        });
    }

    /// Color noise reduction, Vibrance, Saturation, the color mixer and
    /// Color Grading, in Oklab.
    fn color_stage(&self, rgb: &mut [[f32; 3]], g: Grid, to_xyz: &[[f64; 3]; 3]) {
        let to_lms = to_f32(&adapt::mat_mul(&OK_M1, to_xyz));
        let from_lms = to_f32(&adapt::mat_mul(&invert3(to_xyz), &OK_M1_INV));
        let to_lab = |c: &[f32; 3]| mul3(&OK_M2_F, mul3(&to_lms, *c).map(f32::cbrt));
        let to_rgb = |lab: [f32; 3]| {
            let lms = mul3(&OK_M2_INV_F, lab).map(|v| v * v * v);
            mul3(&from_lms, lms).map(|v| v.max(0.0))
        };
        let vib = self.vibrance / 100.0;
        let sat = self.saturation / 100.0;
        let hsl = self.hsl.iter().flatten().any(|v| *v != 0.0);
        let bands = self
            .hsl
            .map(|[h, s, l]| [h / 100.0 * 30.0, s / 100.0, l / 100.0]);
        let gr = &self.grading;
        let grading = self.grading_active();
        let wheel = |wh: &Wheel| {
            let [a, b] = hue_direction(wh.hue);
            let s = wh.saturation / 100.0 * 0.08;
            [a * s, b * s, wh.luminance / 100.0 * 0.1]
        };
        let wheels = [
            wheel(&gr.shadows),
            wheel(&gr.midtones),
            wheel(&gr.highlights),
            wheel(&gr.global),
        ];
        let split = 0.5 - 0.2 * gr.balance / 100.0;
        let width = 0.1 + 0.4 * gr.blending / 100.0;
        let adjust = |[l0, a, b]: [f32; 3]| -> [f32; 3] {
            let c = (a * a + b * b).sqrt();
            let colored = c > 1e-6;
            let hue = if colored && (hsl || vib > 0.0) {
                let h = b.atan2(a).to_degrees();
                if h < 0.0 { h + 360.0 } else { h }
            } else {
                0.0
            };
            let mut l = l0;
            let mut k = 1.0;
            if vib != 0.0 {
                let low = 1.0 - (c / 0.25).min(1.0);
                // Boosting spares skin tones (orange hues).
                let skin = if vib > 0.0 && colored {
                    1.0 - 0.5 * bump(angle_diff(hue, 55.0) / 40.0)
                } else {
                    1.0
                };
                k *= (1.0 + vib * low * skin).max(0.0);
            }
            if sat != 0.0 {
                k *= (1.0 + sat).max(0.0);
            }
            let (mut a2, mut b2) = (a * k, b * k);
            if hsl && colored {
                let wts = band_weights(hue);
                let (mut dh, mut ds, mut dl) = (0.0, 0.0, 0.0);
                for (wt, band) in wts.iter().zip(&bands) {
                    dh += wt * band[0];
                    ds += wt * band[1];
                    dl += wt * band[2];
                }
                if dh != 0.0 {
                    let (sn, cs) = dh.to_radians().sin_cos();
                    (a2, b2) = (a2 * cs - b2 * sn, a2 * sn + b2 * cs);
                }
                let f = (1.0 + ds).max(0.0);
                a2 *= f;
                b2 *= f;
                l += dl * 0.2 * (c / 0.08).min(1.0);
            }
            if grading {
                let t = smoothstep(split - width, split + width, l);
                let (ws, wh) = ((1.0 - t) * (1.0 - t), t * t);
                for (w, wt) in wheels.iter().zip([ws, 1.0 - ws - wh, wh, 1.0]) {
                    a2 += wt * w[0];
                    b2 += wt * w[1];
                    l += wt * w[2];
                }
            }
            [l.max(0.0), a2, b2]
        };
        if self.color_noise_reduction > 0.0 {
            let s = self.color_noise_reduction / 100.0;
            let sigma = self.color_nr_sigma();
            let lab = par_map(rgb, to_lab);
            let a = par_map(&lab, |v| v[1]);
            let b = par_map(&lab, |v| v[2]);
            let (ba, bb) = (gauss1(&a, g.w, g.h, sigma), gauss1(&b, g.w, g.h, sigma));
            rows_mut(rgb, g.w, g.len(), |y, row| {
                let o = y * g.w;
                for (x, c) in row.iter_mut().enumerate() {
                    let i = o + x;
                    let [l, a0, b0] = lab[i];
                    let v = [l, a0 + (ba[i] - a0) * s, b0 + (bb[i] - b0) * s];
                    *c = to_rgb(adjust(v));
                }
            });
        } else {
            rows_mut(rgb, g.w, g.len(), |_, row| {
                for c in row.iter_mut() {
                    *c = to_rgb(adjust(to_lab(c)));
                }
            });
        }
    }
}

// ---------------------------------------------------------------- helpers

fn par_map<T: Sync, U: Send>(v: &[T], f: impl Fn(&T) -> U + Sync + Send) -> Vec<U> {
    if worth_it(v.len()) {
        v.par_iter().map(f).collect()
    } else {
        v.iter().map(f).collect()
    }
}

/// The document's transfer function through tables (linear interpolation;
/// the encoding table is indexed by √v, where the curve is smooth).
struct Transfer {
    space: ColorSpace,
    dec: Vec<f32>,
    enc: Vec<f32>,
}

const TRANSFER_STEPS: usize = 4096;

impl Transfer {
    fn new(space: ColorSpace) -> Self {
        if space == ColorSpace::LinearSrgb {
            return Transfer {
                space,
                dec: Vec::new(),
                enc: Vec::new(),
            };
        }
        let n = TRANSFER_STEPS as f32;
        Transfer {
            space,
            dec: (0..=TRANSFER_STEPS)
                .map(|i| space.decode(i as f32 / n))
                .collect(),
            enc: (0..=TRANSFER_STEPS)
                .map(|i| {
                    let t = i as f32 / n;
                    space.encode(t * t)
                })
                .collect(),
        }
    }

    fn lookup(t: &[f32], v: f32) -> f32 {
        let x = v.max(0.0) * TRANSFER_STEPS as f32;
        let i = (x as usize).min(TRANSFER_STEPS - 1);
        let f = x - i as f32;
        t[i] + (t[i + 1] - t[i]) * f
    }

    fn decode(&self, v: f32) -> f32 {
        if self.dec.is_empty() {
            v
        } else if v >= 1.0 {
            self.space.decode(v)
        } else {
            Self::lookup(&self.dec, v)
        }
    }

    fn encode(&self, v: f32) -> f32 {
        if self.enc.is_empty() {
            v.max(0.0)
        } else if v >= 1.0 {
            self.space.encode(v)
        } else {
            Self::lookup(&self.enc, v.max(0.0).sqrt())
        }
    }
}

/// Whites, Blacks and Contrast on √Y, tabulated over 0–1.
struct ToneCurve {
    wh: f32,
    bl: f32,
    ct: f32,
    lut: Vec<f32>,
}

impl ToneCurve {
    fn new(wh: f32, bl: f32, ct: f32) -> Self {
        let mut c = ToneCurve {
            wh,
            bl,
            ct,
            lut: Vec::new(),
        };
        if wh != 0.0 || bl != 0.0 || ct != 0.0 {
            c.lut = (0..=TRANSFER_STEPS)
                .map(|i| c.exact(i as f32 / TRANSFER_STEPS as f32))
                .collect();
        }
        c
    }

    fn exact(&self, p: f32) -> f32 {
        let mut q = p;
        if self.wh != 0.0 {
            q += 0.2 * self.wh * smoothstep(0.5, 1.0, q);
        }
        if self.bl != 0.0 {
            q += 0.15 * self.bl * (1.0 - smoothstep(0.0, 0.4, q));
        }
        if self.ct != 0.0 {
            q = contrast_curve(q, self.ct);
        }
        q.max(0.0)
    }

    fn eval(&self, p: f32) -> f32 {
        if self.lut.is_empty() {
            p.max(0.0)
        } else if !(0.0..1.0).contains(&p) {
            self.exact(p)
        } else {
            Transfer::lookup(&self.lut, p)
        }
    }
}

fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn mul3(m: &[[f32; 3]; 3], v: [f32; 3]) -> [f32; 3] {
    [dot(m[0], v), dot(m[1], v), dot(m[2], v)]
}

fn to_f32(m: &[[f64; 3]; 3]) -> [[f32; 3]; 3] {
    m.map(|r| r.map(|v| v as f32))
}

fn invert3(m: &[[f64; 3]; 3]) -> [[f64; 3]; 3] {
    adapt::invert(m).unwrap_or(adapt::IDENTITY)
}

fn smoothstep(e0: f32, e1: f32, x: f32) -> f32 {
    let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Smooth bump: 1 at 0, falling to 0 at ±1.
fn bump(x: f32) -> f32 {
    let t = 1.0 - x * x;
    if t > 0.0 { t * t } else { 0.0 }
}

/// Distance between two hues in 0–360.
fn angle_diff(a: f32, b: f32) -> f32 {
    let d = (a - b).abs();
    if d > 180.0 { 360.0 - d } else { d }
}

/// S-curve around middle gray (√0.18 on the √Y scale): positive values add
/// contrast, negative reduce it.
fn contrast_curve(p: f32, c: f32) -> f32 {
    if p <= 0.0 || p >= 1.0 {
        return p;
    }
    let pivot = 0.18f32.sqrt();
    let g = 0.5f32.ln() / pivot.ln();
    let q = p.powf(g);
    let s = if c > 0.0 {
        q * q * (3.0 - 2.0 * q)
    } else {
        0.5 - ((1.0 - 2.0 * q).asin() / 3.0).sin()
    };
    (q + (s - q) * c.abs()).max(0.0).powf(1.0 / g)
}

/// Triangular weights of the eight hue bands (a partition of unity) for a
/// hue in 0–360.
fn band_weights(hue: f32) -> [f32; 8] {
    let mut w = [0.0f32; 8];
    // The band at or below `hue`, wrapping from the last to the first.
    let k = BANDS.iter().rposition(|c| *c <= hue).unwrap_or(7);
    let next = (k + 1) % 8;
    let (c, cn) = (BANDS[k], BANDS[next]);
    let span = if next == 0 { cn + 360.0 - c } else { cn - c };
    let d = if hue >= c { hue - c } else { hue + 360.0 - c };
    let t = (d / span).clamp(0.0, 1.0);
    w[k] = 1.0 - t;
    w[next] = t;
    w
}

/// Unit direction in Oklab's a–b plane of the HSV hue `deg`.
fn hue_direction(deg: f32) -> [f32; 2] {
    let h = deg.rem_euclid(360.0) / 60.0;
    let x = 1.0 - (h % 2.0 - 1.0).abs();
    let rgb = match h as u32 {
        0 => [1.0, x, 0.0],
        1 => [x, 1.0, 0.0],
        2 => [0.0, 1.0, x],
        3 => [0.0, x, 1.0],
        4 => [x, 0.0, 1.0],
        _ => [1.0, 0.0, x],
    }
    .map(engine_color::transfer::srgb_to_linear);
    let to_lms = to_f32(&adapt::mat_mul(
        &OK_M1,
        &ColorSpace::Srgb.primaries().to_xyz,
    ));
    let lab = mul3(&OK_M2_F, mul3(&to_lms, rgb).map(f32::cbrt));
    let n = lab[1].hypot(lab[2]).max(1e-6);
    [lab[1] / n, lab[2] / n]
}

// Oklab (Ottosson 2020): XYZ → LMS, cube root, LMS' → Lab.
const OK_M1: [[f64; 3]; 3] = [
    [0.818_933_010_1, 0.361_866_742_4, -0.128_859_713_7],
    [0.032_984_543_6, 0.929_311_871_5, 0.036_145_638_7],
    [0.048_200_301_8, 0.264_366_269_1, 0.633_851_707_0],
];
const OK_M1_INV: [[f64; 3]; 3] = [
    [1.227_013_851_1, -0.557_799_980_7, 0.281_256_149_0],
    [-0.040_580_178_4, 1.112_256_869_6, -0.071_676_678_7],
    [-0.076_381_284_5, -0.421_481_978_4, 1.586_163_220_4],
];
const OK_M2_F: [[f32; 3]; 3] = [
    [0.210_454_26, 0.793_617_8, -0.004_072_047],
    [1.977_998_5, -2.428_592_2, 0.450_593_7],
    [0.025_904_037, 0.782_771_77, -0.808_675_77],
];
const OK_M2_INV_F: [[f32; 3]; 3] = [
    [1.0, 0.396_337_78, 0.215_803_76],
    [1.0, -0.105_561_346, -0.063_854_17],
    [1.0, -0.089_484_18, -1.291_485_5],
];

// ------------------------------------------------------------- white balance

/// Linear-RGB matrix for a relative white balance: the image is treated
/// as lit by an illuminant `t` (−1–1, ±1.2 stops of color temperature
/// around 6504 K) and `m` (tint) away from neutral, and adapted back.
fn white_balance_matrix(t: f32, m: f32, to_xyz: &[[f64; 3]; 3]) -> [[f32; 3]; 3] {
    let neutral = adapt::planck_xy(6504.0);
    // A warmer result comes from adapting a bluer (hotter) illuminant.
    let assumed = adapt::illuminant_xy(6504.0 * 2f64.powf(1.2 * t as f64), 0.02 * m as f64);
    let cat = adapt::bradford_xy(assumed, neutral);
    to_f32(&adapt::mat_mul(
        &invert3(to_xyz),
        &adapt::mat_mul(&cat, to_xyz),
    ))
}

// ------------------------------------------------------------- filters

/// Box mean with radius `r`, windows clipped at the borders.
pub(crate) fn box_mean(src: &[f32], w: usize, h: usize, r: usize) -> Vec<f32> {
    let n = w * h;
    let mut tmp = vec![0.0f32; n];
    rows_mut(&mut tmp, w, n, |y, row| {
        let s = &src[y * w..(y + 1) * w];
        let mut acc = 0.0f64;
        let (mut lo, mut hi) = (0usize, 0usize);
        for (x, o) in row.iter_mut().enumerate() {
            let (a, b) = (x.saturating_sub(r), (x + r + 1).min(w));
            while hi < b {
                acc += s[hi] as f64;
                hi += 1;
            }
            while lo < a {
                acc -= s[lo] as f64;
                lo += 1;
            }
            *o = (acc / (b - a) as f64) as f32;
        }
    });
    // Vertical running sums over strips of columns, in parallel.
    const STRIP: usize = 64;
    let strip = |x0: usize| {
        let sw = STRIP.min(w - x0);
        let mut col = vec![0.0f32; sw * h];
        let mut acc = vec![0.0f64; sw];
        let (mut lo, mut hi) = (0usize, 0usize);
        for y in 0..h {
            let (a, b) = (y.saturating_sub(r), (y + r + 1).min(h));
            while hi < b {
                for (s, v) in acc.iter_mut().zip(&tmp[hi * w + x0..hi * w + x0 + sw]) {
                    *s += *v as f64;
                }
                hi += 1;
            }
            while lo < a {
                for (s, v) in acc.iter_mut().zip(&tmp[lo * w + x0..lo * w + x0 + sw]) {
                    *s -= *v as f64;
                }
                lo += 1;
            }
            let k = 1.0 / (b - a) as f64;
            for (o, s) in col[y * sw..(y + 1) * sw].iter_mut().zip(&acc) {
                *o = (s * k) as f32;
            }
        }
        col
    };
    let starts: Vec<usize> = (0..w).step_by(STRIP).collect();
    let strips: Vec<Vec<f32>> = if worth_it(n) {
        starts.par_iter().map(|&x0| strip(x0)).collect()
    } else {
        starts.iter().map(|&x0| strip(x0)).collect()
    };
    let mut out = vec![0.0f32; n];
    rows_mut(&mut out, w, n, |y, row| {
        for (&x0, col) in starts.iter().zip(&strips) {
            let sw = STRIP.min(w - x0);
            row[x0..x0 + sw].copy_from_slice(&col[y * sw..(y + 1) * sw]);
        }
    });
    out
}

/// Guided filter mean coefficients `(ā, b̄)` of `p` guided by `guide`.
pub(crate) fn guided_coefficients(
    guide: &[f32],
    p: &[f32],
    w: usize,
    h: usize,
    r: usize,
    eps: f32,
) -> (Vec<f32>, Vec<f32>) {
    let mi = box_mean(guide, w, h, r);
    let mp = box_mean(p, w, h, r);
    let ip: Vec<f32> = guide.iter().zip(p).map(|(a, b)| a * b).collect();
    let mip = box_mean(&ip, w, h, r);
    drop(ip);
    let ii: Vec<f32> = guide.iter().map(|a| a * a).collect();
    let mii = box_mean(&ii, w, h, r);
    drop(ii);
    let mut a = vec![0.0f32; w * h];
    let mut b = vec![0.0f32; w * h];
    for i in 0..w * h {
        let var = (mii[i] - mi[i] * mi[i]).max(0.0);
        let cov = mip[i] - mi[i] * mp[i];
        a[i] = cov / (var + eps);
        b[i] = mp[i] - a[i] * mi[i];
    }
    (box_mean(&a, w, h, r), box_mean(&b, w, h, r))
}

/// Guided filter (He, Sun and Tang) of `p` by `guide`. Large radii run on
/// cells of `cell(r)`² pixels aligned to the frame, with the coefficients
/// interpolated back to full resolution (He and Sun's fast guided filter).
pub(crate) fn guided(guide: &[f32], p: &[f32], g: Grid, r: usize, eps: f32) -> Vec<f32> {
    let s = cell(r);
    let n = g.len();
    if s == 1 {
        let (a, b) = guided_coefficients(guide, p, g.w, g.h, r, eps);
        return (0..n).map(|i| a[i] * guide[i] + b[i]).collect();
    }
    // Cells cover frame pixels [X·s, X·s + s); edge cells may be partial.
    let (x0, y0) = (g.ox / s, g.oy / s);
    let lw = (g.ox + g.w - 1) / s - x0 + 1;
    let lh = (g.oy + g.h - 1) / s - y0 + 1;
    let mut cells = vec![[0.0f32; 2]; lw * lh];
    rows_mut(&mut cells, lw, lw * lh, |cy, row| {
        let ya = ((y0 + cy) * s).max(g.oy) - g.oy;
        let yb = ((y0 + cy + 1) * s).min(g.oy + g.h) - g.oy;
        for (cx, c) in row.iter_mut().enumerate() {
            let xa = ((x0 + cx) * s).max(g.ox) - g.ox;
            let xb = ((x0 + cx + 1) * s).min(g.ox + g.w) - g.ox;
            let (mut si, mut sp) = (0.0f32, 0.0f32);
            for y in ya..yb {
                for i in y * g.w + xa..y * g.w + xb {
                    si += guide[i];
                    sp += p[i];
                }
            }
            let k = 1.0 / ((yb - ya) * (xb - xa)) as f32;
            *c = [si * k, sp * k];
        }
    });
    let gi: Vec<f32> = cells.iter().map(|c| c[0]).collect();
    let gp: Vec<f32> = cells.iter().map(|c| c[1]).collect();
    let (a, b) = guided_coefficients(&gi, &gp, lw, lh, r.div_ceil(s), eps);
    // Bilinear positions of pixel centers between cell centers.
    let pos = |o: usize, c0: usize, len: usize, i: usize| {
        let u = ((o + i) as f32 + 0.5) / s as f32 - 0.5 - c0 as f32;
        let u = u.clamp(0.0, (len - 1) as f32);
        let i0 = u as usize;
        (i0, (i0 + 1).min(len - 1), u - i0 as f32)
    };
    let cols: Vec<(usize, usize, f32)> = (0..g.w).map(|x| pos(g.ox, x0, lw, x)).collect();
    let mut out = vec![0.0f32; n];
    rows_mut(&mut out, g.w, n, |y, row| {
        let (j0, j1, fy) = pos(g.oy, y0, lh, y);
        let lerp2 = |t: &[f32], i0: usize, i1: usize, fx: f32| {
            let top = t[j0 * lw + i0] + (t[j0 * lw + i1] - t[j0 * lw + i0]) * fx;
            let bot = t[j1 * lw + i0] + (t[j1 * lw + i1] - t[j1 * lw + i0]) * fx;
            top + (bot - top) * fy
        };
        for (x, o) in row.iter_mut().enumerate() {
            let (i0, i1, fx) = cols[x];
            *o = lerp2(&a, i0, i1, fx) * guide[y * g.w + x] + lerp2(&b, i0, i1, fx);
        }
    });
    out
}

/// Gaussian blur of one channel (edges clamped).
pub(crate) fn gauss1(src: &[f32], w: usize, h: usize, sigma: f32) -> Vec<f32> {
    let k = gaussian_kernel(sigma);
    let r = k.len() / 2;
    let n = w * h;
    let mut tmp = vec![0.0f32; n];
    rows_mut(&mut tmp, w, n, |y, row| {
        let s = &src[y * w..(y + 1) * w];
        for (x, o) in row.iter_mut().enumerate() {
            let mut acc = 0.0;
            for (j, kv) in k.iter().enumerate() {
                acc += kv * s[(x + j).saturating_sub(r).min(w - 1)];
            }
            *o = acc;
        }
    });
    let mut out = vec![0.0f32; n];
    rows_mut(&mut out, w, n, |y, row| {
        for (j, kv) in k.iter().enumerate() {
            let yy = (y + j).saturating_sub(r).min(h - 1);
            for (o, v) in row.iter_mut().zip(&tmp[yy * w..(yy + 1) * w]) {
                *o += kv * v;
            }
        }
    });
    out
}

/// Minimum over a (2r+1)² window (edges clipped).
fn min_filter(src: &[f32], w: usize, h: usize, r: usize) -> Vec<f32> {
    let n = w * h;
    let mut tmp = vec![0.0f32; n];
    rows_mut(&mut tmp, w, n, |y, row| {
        let s = &src[y * w..(y + 1) * w];
        // Monotonic queue of candidate minima.
        let mut q: VecDeque<usize> = VecDeque::new();
        let mut next = 0;
        for (i, o) in row.iter_mut().enumerate() {
            while next <= (i + r).min(w - 1) {
                while q.back().is_some_and(|&j| s[j] >= s[next]) {
                    q.pop_back();
                }
                q.push_back(next);
                next += 1;
            }
            while q.front().is_some_and(|&j| j + r < i) {
                q.pop_front();
            }
            *o = q.front().map(|&j| s[j]).unwrap_or(0.0);
        }
    });
    let mut out = vec![0.0f32; n];
    rows_mut(&mut out, w, n, |y, row| {
        let (a, b) = (y.saturating_sub(r), (y + r + 1).min(h));
        row.copy_from_slice(&tmp[a * w..(a + 1) * w]);
        for yy in a + 1..b {
            for (o, v) in row.iter_mut().zip(&tmp[yy * w..(yy + 1) * w]) {
                *o = o.min(*v);
            }
        }
    });
    out
}

// ------------------------------------------------------------- dehaze

/// Atmospheric light (linear RGB): the brightest pixel among the 0.1 % with
/// the highest dark channel.
fn haze_of(rgb: &[[f32; 3]], w: usize, h: usize, patch: usize) -> [f32; 3] {
    if rgb.is_empty() {
        return [1.0; 3];
    }
    let dc: Vec<f32> = rgb.iter().map(|c| c[0].min(c[1]).min(c[2])).collect();
    let dark = min_filter(&dc, w, h, patch);
    let mut idx: Vec<usize> = (0..dark.len()).collect();
    let n = (dark.len() / 1000).max(1);
    let nth = n.min(idx.len() - 1);
    idx.select_nth_unstable_by(nth, |a, b| dark[*b].total_cmp(&dark[*a]));
    let sum = |i: usize| rgb[i][0] + rgb[i][1] + rgb[i][2];
    let best = idx[..n]
        .iter()
        .copied()
        .max_by(|a, b| sum(*a).total_cmp(&sum(*b)))
        .unwrap_or(0);
    rgb[best].map(|v| v.clamp(0.05, 16.0))
}

/// Atmospheric light of an image for Dehaze (premultiplied, encoded in
/// `space`), for callers that develop an image in pieces.
pub fn estimate_haze(img: &ImageBuf, space: ColorSpace) -> [f32; 3] {
    let (w, h) = (img.rect.w as usize, img.rect.h as usize);
    if w == 0 || h == 0 {
        return [1.0; 3];
    }
    let rgb: Vec<[f32; 3]> = img
        .data
        .chunks_exact(4)
        .map(|p| {
            if p[3] > 0.0 {
                [0, 1, 2].map(|k| space.decode((p[k] / p[3]).max(0.0)))
            } else {
                [0.0; 3]
            }
        })
        .collect();
    let patch = (w.min(h) / 100).clamp(1, 7);
    haze_of(&rgb, w, h, patch)
}

fn dehaze(rgb: &mut [[f32; 3]], g: Grid, a: [f32; 3], amount: f32, r: &Radii, luma: [f32; 3]) {
    if amount < 0.0 {
        // Adds a uniform veil of the atmospheric light.
        let k = -amount * 0.6;
        rows_mut(rgb, g.w, g.len(), |_, row| {
            for c in row.iter_mut() {
                for i in 0..3 {
                    c[i] = c[i] * (1.0 - k) + a[i] * k;
                }
            }
        });
        return;
    }
    let dc = par_map(rgb, |c| (c[0] / a[0]).min(c[1] / a[1]).min(c[2] / a[2]));
    let dark = min_filter(&dc, g.w, g.h, r.patch);
    drop(dc);
    let t = par_map(&dark, |d| 1.0 - 0.95 * amount * d.clamp(0.0, 1.0));
    let guide = par_map(rgb, |c| dot(luma, *c).max(0.0).sqrt());
    let t = guided(&guide, &t, g, r.haze, 1e-3);
    rows_mut(rgb, g.w, g.len(), |y, row| {
        for (x, c) in row.iter_mut().enumerate() {
            let ti = t[y * g.w + x].clamp(0.1, 1.0);
            for i in 0..3 {
                c[i] = ((c[i] - a[i]) / ti + a[i]).max(0.0);
            }
        }
    });
}

// ------------------------------------------------------------- vignette

fn vignette(rgb: &mut [[f32; 3]], rect: IRect, frame: IRect, v: &Vignette, luma: [f32; 3]) {
    let cx = frame.x as f32 + frame.w as f32 / 2.0;
    let cy = frame.y as f32 + frame.h as f32 / 2.0;
    let (hw, hh) = (frame.w.max(1) as f32 / 2.0, frame.h.max(1) as f32 / 2.0);
    let round = v.roundness / 100.0;
    // Positive roundness moves the ellipse toward a circle; negative toward
    // a rounded rectangle (a superellipse).
    let (sx, sy) = if round > 0.0 {
        let m = hw.min(hh);
        (hw + (m - hw) * round, hh + (m - hh) * round)
    } else {
        (hw, hh)
    };
    let n = 2.0 + (-round).max(0.0) * 6.0;
    let mid = 0.3 + 0.7 * v.midpoint / 100.0;
    let soft = 0.05 + 0.95 * v.feather / 100.0;
    let amount = v.amount / 100.0;
    let protect = v.highlights / 100.0;
    let w = rect.w as usize;
    rows_mut(rgb, w, w * rect.h as usize, |y, row| {
        let py = ((rect.y + y as i32) as f32 + 0.5 - cy) / sy;
        for (x, c) in row.iter_mut().enumerate() {
            let px = ((rect.x + x as i32) as f32 + 0.5 - cx) / sx;
            let d = (px.abs().powf(n) + py.abs().powf(n)).powf(1.0 / n);
            let k = smoothstep(mid - soft / 2.0, mid + soft / 2.0, d);
            if k <= 0.0 {
                continue;
            }
            if amount < 0.0 {
                let bright = smoothstep(0.5, 1.0, dot(luma, *c).max(0.0).sqrt());
                let f = 2f32.powf(2.0 * amount * k * (1.0 - protect * bright));
                *c = c.map(|v| v * f);
            } else {
                let t = amount * k;
                *c = c.map(|v| v + (1.0 - v) * t);
            }
        }
    });
}

// ------------------------------------------------------------- sharpening

fn sharpen(rgb: &mut [[f32; 3]], g: Grid, s: &Sharpening, luma: [f32; 3]) {
    let (w, h) = (g.w, g.h);
    let y = par_map(rgb, |c| dot(luma, *c).max(0.0));
    let p = par_map(&y, |v| v.sqrt());
    let blur = gauss1(&p, w, h, s.radius);
    let mask: Option<Vec<f32>> = (s.masking > 0.0).then(|| {
        let gb = gauss1(&p, w, h, 1.0);
        let thr = s.masking / 100.0 * 0.08;
        let mut m = vec![0.0f32; w * h];
        rows_mut(&mut m, w, w * h, |yy, row| {
            let (up, down) = (yy.saturating_sub(1), (yy + 1).min(h - 1));
            for (x, o) in row.iter_mut().enumerate() {
                let gx = gb[yy * w + (x + 1).min(w - 1)] - gb[yy * w + x.saturating_sub(1)];
                let gy = gb[down * w + x] - gb[up * w + x];
                *o = smoothstep(thr * 0.5, thr * 1.5, gx.hypot(gy) * 0.5);
            }
        });
        m
    });
    // Detail: low values damp large differences (halos).
    let k = (100.0 - s.detail) / 100.0 * 8.0;
    let amount = s.amount / 100.0 * 1.5;
    rows_mut(rgb, w, w * h, |yy, row| {
        for (x, c) in row.iter_mut().enumerate() {
            let i = yy * w + x;
            let d = p[i] - blur[i];
            let mut d = d / (1.0 + k * d.abs());
            if let Some(m) = &mask {
                d *= m[i];
            }
            let q = (p[i] + amount * d).max(0.0);
            let y1 = q * q;
            *c = if y[i] > 1e-7 {
                let f = y1 / y[i];
                c.map(|v| v * f)
            } else {
                [y1; 3]
            };
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use engine_color::transfer::srgb_to_linear;

    fn image(w: i32, h: i32, f: impl Fn(i32, i32) -> [f32; 3]) -> ImageBuf {
        let rect = IRect::new(0, 0, w, h);
        let mut b = ImageBuf::new(rect).expect("buf");
        for y in 0..h {
            for x in 0..w {
                let i = ((y * w + x) * 4) as usize;
                let c = f(x, y);
                b.data[i..i + 4].copy_from_slice(&[c[0], c[1], c[2], 1.0]);
            }
        }
        b
    }

    fn px(b: &ImageBuf, x: i32, y: i32) -> [f32; 3] {
        let i = (((y - b.rect.y) * b.rect.w + (x - b.rect.x)) * 4) as usize;
        [b.data[i], b.data[i + 1], b.data[i + 2]]
    }

    fn run(cr: CameraRaw, img: &ImageBuf) -> ImageBuf {
        cr.apply(img, img.rect).expect("apply")
    }

    fn photo() -> ImageBuf {
        // Gradient with texture, a bright window and a saturated patch.
        image(96, 64, |x, y| {
            let t = x as f32 / 95.0;
            let tex = if (x / 2 + y / 2) % 2 == 0 {
                0.03
            } else {
                -0.03
            };
            if (60..80).contains(&x) && (10..30).contains(&y) {
                [0.95, 0.95, 0.93]
            } else if (10..30).contains(&x) && (40..60).contains(&y) {
                [0.8, 0.3 + tex, 0.2]
            } else {
                [
                    0.2 + 0.5 * t + tex,
                    0.25 + 0.4 * t + tex,
                    0.3 + 0.3 * t + tex,
                ]
            }
        })
    }

    #[test]
    fn defaults_leave_the_image_unchanged() {
        let img = photo();
        let out = run(CameraRaw::default(), &img);
        assert_eq!(out.data, img.data);
        // A non-default setting with no effect on this path still round-trips.
        let out = run(
            CameraRaw {
                vignette: Vignette {
                    amount: 0.0,
                    ..Default::default()
                },
                ..Default::default()
            },
            &img,
        );
        assert_eq!(out.data, img.data);
    }

    #[test]
    fn exposure_works_in_linear_light() {
        let img = image(4, 4, |_, _| [0.5, 0.5, 0.5]);
        let out = run(
            CameraRaw {
                exposure: 1.0,
                ..Default::default()
            },
            &img,
        );
        let v = px(&out, 1, 1)[0];
        assert!(
            (srgb_to_linear(v) - 2.0 * srgb_to_linear(0.5)).abs() < 1e-4,
            "{v}"
        );
    }

    #[test]
    fn temperature_and_tint_shift_white_balance_and_keep_luminance_roughly() {
        let img = image(4, 4, |_, _| [0.6, 0.6, 0.6]);
        let warm = px(
            &run(
                CameraRaw {
                    temperature: 50.0,
                    ..Default::default()
                },
                &img,
            ),
            0,
            0,
        );
        assert!(warm[0] > warm[2] + 0.05, "warmer is redder: {warm:?}");
        let cool = px(
            &run(
                CameraRaw {
                    temperature: -50.0,
                    ..Default::default()
                },
                &img,
            ),
            0,
            0,
        );
        assert!(cool[2] > cool[0] + 0.05, "cooler is bluer: {cool:?}");
        let magenta = px(
            &run(
                CameraRaw {
                    tint: 60.0,
                    ..Default::default()
                },
                &img,
            ),
            0,
            0,
        );
        assert!(
            magenta[1] < magenta[0] - 0.03 && magenta[1] < magenta[2] - 0.03,
            "{magenta:?}"
        );
        let y = |c: [f32; 3]| {
            0.2126 * srgb_to_linear(c[0])
                + 0.7152 * srgb_to_linear(c[1])
                + 0.0722 * srgb_to_linear(c[2])
        };
        assert!((y(warm) - y([0.6; 3])).abs() < 0.05);
    }

    #[test]
    fn highlights_and_shadows_recover_regions_and_keep_detail() {
        let img = photo();
        let base = px(&img, 70, 20)[0];
        let down = run(
            CameraRaw {
                highlights: -100.0,
                ..Default::default()
            },
            &img,
        );
        assert!(
            px(&down, 70, 20)[0] < base - 0.03,
            "highlights darken the window"
        );
        let up = run(
            CameraRaw {
                shadows: 100.0,
                ..Default::default()
            },
            &img,
        );
        assert!(
            px(&up, 2, 2)[0] > px(&img, 2, 2)[0] + 0.03,
            "shadows lift the dark side"
        );
        // Local texture survives: neighbors still differ.
        let d0 = (px(&img, 40, 5)[1] - px(&img, 42, 5)[1]).abs();
        let d1 = (px(&up, 40, 5)[1] - px(&up, 42, 5)[1]).abs();
        assert!(d1 > d0 * 0.7, "{d0} → {d1}");
    }

    #[test]
    fn texture_and_clarity_change_local_contrast() {
        let img = photo();
        let contrast = |b: &ImageBuf| (px(b, 40, 5)[1] - px(b, 42, 5)[1]).abs();
        let more = run(
            CameraRaw {
                texture: 100.0,
                ..Default::default()
            },
            &img,
        );
        let less = run(
            CameraRaw {
                texture: -100.0,
                ..Default::default()
            },
            &img,
        );
        assert!(
            contrast(&more) > contrast(&img) * 1.3,
            "{} vs {}",
            contrast(&more),
            contrast(&img)
        );
        assert!(contrast(&less) < contrast(&img) * 0.7);
        let clear = run(
            CameraRaw {
                clarity: 100.0,
                ..Default::default()
            },
            &img,
        );
        // Clarity raises the step at the window's edge.
        let step = |b: &ImageBuf| px(b, 61, 20)[0] - px(b, 57, 20)[0];
        assert!(step(&clear) > step(&img));
    }

    #[test]
    fn contrast_whites_and_blacks_move_the_tonal_range() {
        let img = image(16, 1, |x, _| [x as f32 / 15.0; 3]);
        let c = run(
            CameraRaw {
                contrast: 80.0,
                ..Default::default()
            },
            &img,
        );
        assert!(px(&c, 3, 0)[0] < px(&img, 3, 0)[0] && px(&c, 12, 0)[0] > px(&img, 12, 0)[0]);
        let w = run(
            CameraRaw {
                whites: 100.0,
                ..Default::default()
            },
            &img,
        );
        assert!(px(&w, 13, 0)[0] > px(&img, 13, 0)[0] + 0.02);
        let b = run(
            CameraRaw {
                blacks: -100.0,
                ..Default::default()
            },
            &img,
        );
        assert!(px(&b, 2, 0)[0] < px(&img, 2, 0)[0] - 0.02);
        // Monotonic curves.
        for out in [&c, &w, &b] {
            for x in 1..16 {
                assert!(px(out, x, 0)[0] >= px(out, x - 1, 0)[0] - 1e-5);
            }
        }
    }

    #[test]
    fn dehaze_restores_contrast_of_a_hazy_scene() {
        // A scene of dark and mid patches behind a bright veil.
        let haze = [0.85, 0.87, 0.9];
        let img = image(80, 80, |x, y| {
            let j = if (x / 10 + y / 10) % 2 == 0 {
                [0.1, 0.15, 0.1]
            } else {
                [0.4, 0.3, 0.25]
            };
            let t = 0.4;
            [0, 1, 2].map(|k| {
                engine_color::transfer::linear_to_srgb(
                    srgb_to_linear(j[k]) * t + srgb_to_linear(haze[k]) * (1.0 - t),
                )
            })
        });
        let spread = |b: &ImageBuf| px(b, 15, 5)[0] - px(b, 5, 5)[0];
        let out = run(
            CameraRaw {
                dehaze: 80.0,
                ..Default::default()
            },
            &img,
        );
        assert!(
            spread(&out).abs() > spread(&img).abs() * 1.5,
            "{} vs {}",
            spread(&out),
            spread(&img)
        );
        let veiled = run(
            CameraRaw {
                dehaze: -80.0,
                ..Default::default()
            },
            &img,
        );
        assert!(spread(&veiled).abs() < spread(&img).abs());
    }

    #[test]
    fn saturation_vibrance_and_the_color_mixer() {
        let img = photo();
        let red = px(&img, 20, 50);
        let chroma = |c: [f32; 3]| {
            c.iter().cloned().fold(f32::MIN, f32::max) - c.iter().cloned().fold(f32::MAX, f32::min)
        };
        let gray = run(
            CameraRaw {
                saturation: -100.0,
                ..Default::default()
            },
            &img,
        );
        assert!(chroma(px(&gray, 20, 50)) < 0.01, "{:?}", px(&gray, 20, 50));
        let vivid = run(
            CameraRaw {
                vibrance: 100.0,
                ..Default::default()
            },
            &img,
        );
        assert!(
            chroma(px(&vivid, 50, 5)) > chroma(px(&img, 50, 5)),
            "muted colors gain most"
        );
        // Desaturating the red band leaves the bluish gradient alone.
        let mut hsl = [[0.0; 3]; 8];
        hsl[0][1] = -100.0;
        hsl[1][1] = -100.0;
        let mixed = run(
            CameraRaw {
                hsl,
                ..Default::default()
            },
            &img,
        );
        assert!(chroma(px(&mixed, 20, 50)) < chroma(red) * 0.5);
        let blueish = px(&img, 2, 2);
        let after = px(&mixed, 2, 2);
        assert!(
            (0..3).all(|k| (blueish[k] - after[k]).abs() < 0.01),
            "{blueish:?} vs {after:?}"
        );
    }

    #[test]
    fn color_grading_tints_shadows_and_highlights_separately() {
        let img = image(16, 1, |x, _| [x as f32 / 15.0; 3]);
        let g = ColorGrading {
            shadows: Wheel {
                hue: 240.0,
                saturation: 80.0,
                luminance: 0.0,
            },
            highlights: Wheel {
                hue: 40.0,
                saturation: 80.0,
                luminance: 0.0,
            },
            ..Default::default()
        };
        let out = run(
            CameraRaw {
                grading: g,
                ..Default::default()
            },
            &img,
        );
        let dark = px(&out, 3, 0);
        let bright = px(&out, 13, 0);
        assert!(dark[2] > dark[0], "blue shadows {dark:?}");
        assert!(bright[0] > bright[2], "warm highlights {bright:?}");
    }

    #[test]
    fn vignette_darkens_corners_not_the_center() {
        let img = image(64, 48, |_, _| [0.6; 3]);
        let out = run(
            CameraRaw {
                vignette: Vignette {
                    amount: -80.0,
                    ..Default::default()
                },
                ..Default::default()
            },
            &img,
        );
        assert!((px(&out, 32, 24)[0] - 0.6).abs() < 1e-3);
        assert!(px(&out, 0, 0)[0] < 0.45);
        // The frame decides the geometry: a tile of a larger frame gets the
        // corner of that frame.
        let frame = IRect::new(0, 0, 640, 480);
        let tile = image(64, 48, |_, _| [0.6; 3]);
        let out = run(
            CameraRaw {
                vignette: Vignette {
                    amount: -80.0,
                    ..Default::default()
                },
                frame: Some(frame),
                ..Default::default()
            },
            &tile,
        );
        assert!(px(&out, 0, 0)[0] < 0.45 && px(&out, 63, 47)[0] < 0.5);
    }

    #[test]
    fn sharpening_increases_edge_contrast_and_masking_spares_flat_areas() {
        let img = image(32, 8, |x, y| {
            let n = if (x * 7 + y * 3) % 5 == 0 { 0.01 } else { 0.0 };
            if x < 16 { [0.3 + n; 3] } else { [0.7 + n; 3] }
        });
        let out = run(
            CameraRaw {
                sharpening: Sharpening {
                    amount: 100.0,
                    ..Default::default()
                },
                ..Default::default()
            },
            &img,
        );
        assert!(px(&out, 16, 4)[0] > px(&img, 16, 4)[0] && px(&out, 15, 4)[0] < px(&img, 15, 4)[0]);
        let masked = run(
            CameraRaw {
                sharpening: Sharpening {
                    amount: 150.0,
                    masking: 100.0,
                    ..Default::default()
                },
                ..Default::default()
            },
            &img,
        );
        assert!(
            (px(&masked, 5, 4)[0] - px(&img, 5, 4)[0]).abs() < 0.003,
            "flat areas untouched"
        );
    }

    fn assert_pieces_match(cr: &CameraRaw, img: &ImageBuf, out: IRect) {
        let whole = cr.apply(img, img.rect).expect("whole");
        let halo = cr.halo(cr.frame.expect("frame"));
        let input = img
            .crop(out.inflate(halo).intersect(&img.rect))
            .expect("crop");
        assert!(
            input.rect != img.rect,
            "the piece must not read the whole image"
        );
        let piece = cr.apply(&input, out).expect("piece");
        for y in out.y..out.bottom() {
            for x in out.x..out.right() {
                let (a, b) = (px(&whole, x, y), px(&piece, x, y));
                assert!(
                    (0..3).all(|k| (a[k] - b[k]).abs() < 2e-4),
                    "({x}, {y}): {a:?} vs {b:?}"
                );
            }
        }
        let moved = (out.y..out.bottom())
            .flat_map(|y| (out.x..out.right()).map(move |x| (x, y)))
            .filter(|&(x, y)| (px(&whole, x, y)[0] - px(img, x, y)[0]).abs() > 0.01)
            .count();
        assert!(
            moved > (out.w * out.h / 2) as usize,
            "the settings changed the image"
        );
    }

    fn busy(w: i32, h: i32) -> ImageBuf {
        image(w, h, |x, y| {
            let n = ((x * 31 + y * 17) % 13) as f32 / 13.0 * 0.1;
            let wx = w as f32 - 1.0;
            let hy = h as f32 - 1.0;
            [
                0.2 + 0.5 * (x as f32 / wx) + n,
                0.3 + n,
                0.6 - 0.3 * (y as f32 / hy),
            ]
        })
    }

    fn everything(frame: IRect, img: &ImageBuf) -> CameraRaw {
        CameraRaw {
            exposure: 0.3,
            highlights: -40.0,
            shadows: 30.0,
            clarity: 40.0,
            texture: 30.0,
            dehaze: 30.0,
            noise_reduction: 30.0,
            color_noise_reduction: 40.0,
            vibrance: 20.0,
            contrast: 20.0,
            sharpening: Sharpening {
                amount: 60.0,
                masking: 20.0,
                ..Default::default()
            },
            vignette: Vignette {
                amount: -30.0,
                ..Default::default()
            },
            frame: Some(frame),
            haze: Some(estimate_haze(img, ColorSpace::Srgb)),
            ..Default::default()
        }
    }

    #[test]
    fn pieces_with_the_halo_match_the_whole_image() {
        let img = busy(200, 160);
        let cr = everything(img.rect, &img);
        assert_pieces_match(&cr, &img, IRect::new(80, 60, 30, 25));
    }

    #[test]
    fn pieces_match_on_reduced_grids() {
        // A large frame uses cells of 2 and 3 pixels; the piece starts off
        // the cell grid.
        let frame = IRect::new(0, 0, 1000, 800);
        assert!(cell(radii(frame).base) > 1 && cell(radii(frame).haze) > 1);
        let img = busy(400, 320);
        let cr = everything(frame, &img);
        assert_pieces_match(&cr, &img, IRect::new(151, 121, 50, 41));
    }

    #[test]
    fn rejects_out_of_range_values() {
        assert!(
            CameraRaw {
                exposure: 9.0,
                ..Default::default()
            }
            .validate()
            .is_err()
        );
        assert!(
            CameraRaw {
                contrast: f32::NAN,
                ..Default::default()
            }
            .validate()
            .is_err()
        );
        assert!(
            CameraRaw {
                haze: Some([0.0, 1.0, 1.0]),
                ..Default::default()
            }
            .validate()
            .is_err()
        );
    }

    #[test]
    fn hue_bands_partition_unity() {
        for i in 0..720 {
            let h = i as f32 / 2.0;
            let w = band_weights(h);
            assert!((w.iter().sum::<f32>() - 1.0).abs() < 1e-5, "{h}");
        }
        for (k, c) in BANDS.iter().enumerate() {
            assert!((band_weights(*c)[k] - 1.0).abs() < 1e-5);
        }
        let between = band_weights((BANDS[7] + 360.0 + BANDS[0]) / 2.0 - 360.0);
        assert!((between[7] - 0.5).abs() < 1e-3 && (between[0] - 0.5).abs() < 1e-3);
    }

    #[test]
    fn box_mean_matches_a_direct_sum() {
        let (w, h, r) = (150, 37, 5);
        let src: Vec<f32> = (0..w * h).map(|i| ((i * 37) % 11) as f32).collect();
        let fast = box_mean(&src, w, h, r);
        for y in 0..h {
            for x in 0..w {
                let (mut s, mut n) = (0.0, 0.0);
                for yy in y.saturating_sub(r)..(y + r + 1).min(h) {
                    for xx in x.saturating_sub(r)..(x + r + 1).min(w) {
                        s += src[yy * w + xx];
                        n += 1.0;
                    }
                }
                assert!((fast[y * w + x] - s / n).abs() < 1e-4, "({x}, {y})");
            }
        }
    }
}
