//! HDR Toning: tone mapping of a layer, with the four methods of
//! Photoshop's Image ▸ Adjustments ▸ HDR Toning.
//!
//! - **Local Adaptation** splits log luminance into a base (an edge-aware
//!   guided filter of radius *Radius*; *Strength* sets which differences
//!   count as edges) and detail. The base is compressed around middle gray
//!   by *Gamma*, shifted by *Exposure*, *Shadow* and *Highlight*; the detail
//!   is scaled by *Detail* (Durand and Dorsey, *Fast Bilateral Filtering
//!   for the Display of High-Dynamic-Range Images*, 2002, with a guided
//!   filter in place of the bilateral one). Vibrance, Saturation and the
//!   toning curve follow.
//! - **Equalize Histogram** maps log luminance through its clipped
//!   cumulative histogram (Ward Larson, Rushmeier and Piatko, *A Visibility
//!   Matching Tone Reproduction Operator*, 1997), so contrast never exceeds
//!   the original's.
//! - **Exposure and Gamma** scales linear light, then applies a gamma.
//! - **Highlight Compression** maps luminance with Reinhard's global
//!   operator, white at the brightest pixel; images with no values above
//!   white are unchanged.

use crate::adjust::{Adjustment, PreparedAdjustment};
use crate::camera_raw::{Grid, guided, guided_halo};
use crate::curves::{Curve, lut_lookup};
use engine_color::spaces::ColorSpace;
use engine_core::buffer::ImageBuf;
use engine_core::error::{EngineError, EngineResult};
use engine_core::geom::IRect;
use engine_core::par::rows_mut;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum HdrMethod {
    #[default]
    LocalAdaptation,
    EqualizeHistogram,
    ExposureGamma,
    HighlightCompression,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct HdrToning {
    pub method: HdrMethod,
    /// Edge glow radius in pixels, 1–500.
    pub radius: f32,
    /// Edge glow strength, 0.1–4: log-luminance differences (in stops)
    /// smaller than about half of it are smoothed into the base.
    pub strength: f32,
    /// 0.1–2: below 1 adds base contrast, above 1 compresses it.
    pub gamma: f32,
    /// Stops, −5 to 5.
    pub exposure: f32,
    /// Detail gain −1 to 3 (−100 % to +300 %).
    pub detail: f32,
    /// −1 to 1: brightens (or darkens) the shadows by up to 2 stops.
    pub shadow: f32,
    /// −1 to 1: brightens (or darkens) the highlights by up to 2 stops.
    pub highlight: f32,
    pub vibrance: f32,
    pub saturation: f32,
    /// Toning curve on the encoded result.
    pub curve: Curve,
    #[serde(skip)]
    pub space: ColorSpace,
}

impl Default for HdrToning {
    fn default() -> Self {
        HdrToning {
            method: HdrMethod::LocalAdaptation,
            radius: 16.0,
            strength: 0.52,
            gamma: 1.0,
            exposure: 0.0,
            detail: 0.3,
            shadow: 0.0,
            highlight: 0.0,
            vibrance: 0.0,
            saturation: 0.2,
            curve: Curve::default(),
            space: ColorSpace::Srgb,
        }
    }
}

/// Added to luminance before taking its logarithm, so that black has a
/// finite value and noise in the deepest shadows is not amplified.
const FLOOR: f32 = 1.0 / 4096.0;
/// Middle gray (linear), the pivot of Gamma.
const MIDDLE: f32 = -2.473_931_2; // log2(0.18)
/// Guided filter cells are anchored at this document coordinate (a
/// multiple of every cell size), so that chunks agree.
const ORIGIN: i32 = -12 * 4096;

impl HdrToning {
    pub fn validate(&self) -> Result<(), String> {
        let ok = |v: f32, lo: f32, hi: f32| v.is_finite() && (lo..=hi).contains(&v);
        let checks = [
            (self.radius, 1.0, 500.0, "radius"),
            (self.strength, 0.1, 4.0, "strength"),
            (self.gamma, 0.1, 2.0, "gamma"),
            (self.exposure, -5.0, 5.0, "exposure"),
            (self.detail, -1.0, 3.0, "detail"),
            (self.shadow, -1.0, 1.0, "shadow"),
            (self.highlight, -1.0, 1.0, "highlight"),
            (self.vibrance, -1.0, 1.0, "vibrance"),
            (self.saturation, -1.0, 1.0, "saturation"),
        ];
        for (v, lo, hi, name) in checks {
            if !ok(v, lo, hi) {
                return Err(format!("HDR Toning: {name} out of range"));
            }
        }
        if self.curve.points.len() > 64 {
            return Err("HDR Toning: too many curve points".into());
        }
        Ok(())
    }

    fn r(&self) -> usize {
        self.radius.round().clamp(1.0, 500.0) as usize
    }

    /// `None` when the method needs the whole region.
    pub fn halo(&self) -> Option<i32> {
        match self.method {
            HdrMethod::LocalAdaptation => Some(guided_halo(self.r())),
            HdrMethod::ExposureGamma => Some(0),
            HdrMethod::EqualizeHistogram | HdrMethod::HighlightCompression => None,
        }
    }

    pub fn apply(&self, input: &ImageBuf, out: IRect) -> EngineResult<ImageBuf> {
        let space = self.space;
        let luma = space.primaries().to_xyz[1].map(|v| v as f32);
        let lum = |l: [f32; 3]| (luma[0] * l[0] + luma[1] * l[1] + luma[2] * l[2]).max(0.0);
        // Straight linear colors of the input.
        let lin: Vec<[f32; 3]> = input
            .data
            .chunks_exact(4)
            .map(|p| {
                if p[3] <= 0.0 {
                    [0.0; 3]
                } else {
                    [0, 1, 2].map(|k| space.decode((p[k] / p[3]).max(0.0)))
                }
            })
            .collect();
        let (w, h) = (input.rect.w as usize, input.rect.h as usize);
        // The new luminance of each input pixel, from its current one.
        let target: Vec<f32> = match self.method {
            HdrMethod::LocalAdaptation => {
                let (ox, oy) = (input.rect.x - ORIGIN, input.rect.y - ORIGIN);
                if ox < 0 || oy < 0 {
                    return Err(EngineError::InvalidParameter(
                        "HDR Toning: region too far outside the canvas".into(),
                    ));
                }
                let log: Vec<f32> = lin.iter().map(|c| (lum(*c) + FLOOR).log2()).collect();
                let grid = Grid {
                    w,
                    h,
                    ox: ox as usize,
                    oy: oy as usize,
                };
                let eps = (self.strength / 2.0).powi(2);
                let base = guided(&log, &log, grid, self.r(), eps);
                let inv_gamma = 1.0 / self.gamma;
                let gain = 1.0 + self.detail;
                log.iter()
                    .zip(&base)
                    .map(|(&l, &b)| {
                        let t = ((b + 8.0) / 8.0).clamp(0.0, 1.0);
                        let tone = MIDDLE
                            + (b - MIDDLE) * inv_gamma
                            + self.exposure
                            + 2.0 * self.shadow * (1.0 - t) * (1.0 - t)
                            + 2.0 * self.highlight * t * t;
                        ((tone + (l - b) * gain).exp2() - FLOOR).max(0.0)
                    })
                    .collect()
            }
            HdrMethod::EqualizeHistogram => {
                let y: Vec<f32> = lin.iter().map(|c| lum(*c)).collect();
                let map = histogram_adjustment(&y, input);
                y.iter().map(|&v| map(v)).collect()
            }
            HdrMethod::ExposureGamma => Vec::new(),
            HdrMethod::HighlightCompression => {
                let y: Vec<f32> = lin.iter().map(|c| lum(*c)).collect();
                let white = input
                    .data
                    .chunks_exact(4)
                    .zip(&y)
                    .filter(|(p, _)| p[3] > 0.0)
                    .fold(1.0f32, |m, (_, v)| m.max(*v));
                let w2 = white * white;
                y.iter().map(|&v| v * (1.0 + v / w2) / (1.0 + v)).collect()
            }
        };
        let finish = (self.method == HdrMethod::LocalAdaptation).then(|| {
            (
                PreparedAdjustment::new(&Adjustment::Vibrance {
                    vibrance: self.vibrance,
                    saturation: self.saturation,
                }),
                (!self.curve.is_identity()).then(|| self.curve.lut()),
            )
        });
        let gain = self.exposure.exp2();
        let inv_gamma = 1.0 / self.gamma;
        let mut dst = ImageBuf::new(out)?;
        let ow = out.w.max(0) as usize;
        let pixels = ow * out.h.max(0) as usize;
        rows_mut(&mut dst.data, ow * 4, pixels, |j, row| {
            let y = (out.y - input.rect.y) as usize + j;
            for (n, o) in row.chunks_exact_mut(4).enumerate() {
                let i = y * w + (out.x - input.rect.x) as usize + n;
                let a = input.data[i * 4 + 3];
                if a <= 0.0 {
                    o.fill(0.0);
                    continue;
                }
                let c = lin[i];
                let l = if self.method == HdrMethod::ExposureGamma {
                    c.map(|v| (v * gain).powf(inv_gamma))
                } else {
                    let y0 = lum(c);
                    if y0 > 1e-6 {
                        c.map(|v| v * target[i] / y0)
                    } else {
                        [target[i]; 3]
                    }
                };
                let mut e = l.map(|v| space.encode(v.clamp(0.0, 1.0)).clamp(0.0, 1.0));
                if let Some((vib, curve)) = &finish {
                    e = vib.apply_rgb(e);
                    if let Some(t) = curve {
                        e = e.map(|v| lut_lookup(t, v));
                    }
                }
                for k in 0..3 {
                    o[k] = e[k] * a;
                }
                o[3] = a;
            }
        });
        Ok(dst)
    }
}

/// Ward's histogram adjustment: log luminance through its cumulative
/// histogram, with every bin capped so that the mapping's slope stays at
/// most 1 (no more contrast than the original anywhere).
fn histogram_adjustment(y: &[f32], input: &ImageBuf) -> impl Fn(f32) -> f32 + use<> {
    const N: usize = 256;
    // Display range: 1/200 of white to white, as in Ward's paper.
    let (d0, d1) = ((0.005f32).log2(), 0.0f32);
    let logs: Vec<f32> = y
        .iter()
        .zip(input.data.chunks_exact(4))
        .filter(|(_, p)| p[3] > 0.0)
        .map(|(v, _)| (v + FLOOR).log2())
        .collect();
    let lo = logs.iter().copied().fold(f32::INFINITY, f32::min);
    let hi = logs.iter().copied().fold(f32::NEG_INFINITY, f32::max);
    let range = hi - lo;
    let mut cdf = vec![0f32; N + 1];
    let linear = !(range.is_finite() && range > d1 - d0);
    if !linear {
        let step = range / N as f32;
        let mut hist = vec![0f64; N];
        for l in &logs {
            hist[(((l - lo) / step) as usize).min(N - 1)] += 1.0;
        }
        // Trim bins above the ceiling until under 2.5 % is trimmed.
        let total0: f64 = hist.iter().sum();
        for _ in 0..100 {
            let total: f64 = hist.iter().sum();
            if total < total0 * 0.025 {
                break;
            }
            let ceiling = total * step as f64 / (d1 - d0) as f64;
            let mut trimmed = 0.0;
            for b in hist.iter_mut() {
                if *b > ceiling {
                    trimmed += *b - ceiling;
                    *b = ceiling;
                }
            }
            if trimmed < total * 0.025 {
                break;
            }
        }
        let total: f64 = hist.iter().sum::<f64>().max(1e-9);
        let mut acc = 0.0;
        for (i, b) in hist.iter().enumerate() {
            acc += b;
            cdf[i + 1] = (acc / total) as f32;
        }
    }
    move |v: f32| {
        let l = (v + FLOOR).log2();
        let d = if linear {
            // Nothing to compress: keep the luminance, white at the top.
            l - hi.max(d0) + d1
        } else {
            let u = ((l - lo) / range * N as f32).clamp(0.0, N as f32);
            let i = (u as usize).min(N - 1);
            let p = cdf[i] + (cdf[i + 1] - cdf[i]) * (u - i as f32);
            d0 + (d1 - d0) * p
        };
        (d.exp2() - FLOOR).max(0.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ramp(rect: IRect, hdr: f32) -> ImageBuf {
        let mut b = ImageBuf::new(rect).expect("alloc");
        for y in rect.y..rect.bottom() {
            for x in rect.x..rect.right() {
                let t = (x - rect.x) as f32 / (rect.w - 1) as f32;
                let edge = if (y - rect.y) < rect.h / 2 {
                    0.25
                } else {
                    0.75
                };
                let v = (t * 0.5 + edge * 0.5) * hdr;
                b.set(x, y, [v, v * 0.9, v * 0.8, 1.0]);
            }
        }
        b
    }

    #[test]
    fn local_adaptation_at_neutral_settings_is_close_to_identity() {
        let r = IRect::new(0, 0, 64, 32);
        let img = ramp(r, 1.0);
        let f = HdrToning {
            detail: 0.0,
            saturation: 0.0,
            ..HdrToning::default()
        };
        let out = f.apply(&img, r).expect("apply");
        for (a, b) in out.data.iter().zip(&img.data) {
            assert!((a - b).abs() < 2e-3, "{a} {b}");
        }
    }

    #[test]
    fn gamma_above_one_compresses_and_detail_boosts_edges() {
        let r = IRect::new(0, 0, 64, 32);
        let img = ramp(r, 1.0);
        let flat = HdrToning {
            gamma: 2.0,
            detail: 0.0,
            saturation: 0.0,
            ..HdrToning::default()
        }
        .apply(&img, r)
        .expect("apply");
        let span = |b: &ImageBuf| b.get(63, 31)[0] - b.get(0, 0)[0];
        assert!(
            span(&flat) < span(&img) - 0.1,
            "{} {}",
            span(&flat),
            span(&img)
        );
        let sharp = HdrToning {
            detail: 2.0,
            saturation: 0.0,
            radius: 4.0,
            ..HdrToning::default()
        }
        .apply(&img, r)
        .expect("apply");
        // Across the horizontal edge (rows 15/16), detail adds contrast.
        let step = |b: &ImageBuf| b.get(32, 16)[0] - b.get(32, 15)[0];
        assert!(
            step(&sharp) > step(&img) + 0.02,
            "{} {}",
            step(&sharp),
            step(&img)
        );
    }

    #[test]
    fn global_methods() {
        let r = IRect::new(0, 0, 64, 32);
        // Highlight Compression leaves an image without overbright values.
        let img = ramp(r, 1.0);
        let hc = HdrToning {
            method: HdrMethod::HighlightCompression,
            ..HdrToning::default()
        };
        let out = hc.apply(&img, r).expect("apply");
        for (a, b) in out.data.iter().zip(&img.data) {
            assert!((a - b).abs() < 2e-3);
        }
        // And brings values above white into range, keeping their order.
        let mut bright = ramp(r, 3.0);
        for p in bright.data.chunks_exact_mut(4) {
            p[1] = p[0];
            p[2] = p[0];
        }
        let out = hc.apply(&bright, r).expect("apply");
        assert!(out.get(63, 31)[0] <= 1.0 && out.get(40, 31)[0] < out.get(63, 31)[0] - 0.01);
        assert!(out.get(63, 31)[0] > 0.99, "the brightest pixel is white");
        // Equalize Histogram: monotone, white on top.
        let eq = HdrToning {
            method: HdrMethod::EqualizeHistogram,
            ..HdrToning::default()
        }
        .apply(&bright, r)
        .expect("apply");
        let row: Vec<f32> = (0..64).map(|x| eq.get(x, 31)[0]).collect();
        assert!(row.windows(2).all(|w| w[1] >= w[0] - 1e-5), "{row:?}");
        assert!(row[63] > 0.95);
        // Exposure and Gamma: +1 stop doubles linear light.
        let eg = HdrToning {
            method: HdrMethod::ExposureGamma,
            exposure: 1.0,
            ..HdrToning::default()
        }
        .apply(&img, r)
        .expect("apply");
        let lin = |v: f32| ColorSpace::Srgb.decode(v);
        let (a, b) = (lin(img.get(10, 0)[0]), lin(eg.get(10, 0)[0]));
        assert!((b - 2.0 * a).abs() < 1e-3, "{a} {b}");
    }

    #[test]
    fn validation() {
        assert!(HdrToning::default().validate().is_ok());
        assert!(
            HdrToning {
                radius: 0.5,
                ..HdrToning::default()
            }
            .validate()
            .is_err()
        );
        assert!(
            HdrToning {
                gamma: f32::NAN,
                ..HdrToning::default()
            }
            .validate()
            .is_err()
        );
    }
}
