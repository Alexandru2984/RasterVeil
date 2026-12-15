//! Smart Sharpen.
//!
//! One Van Cittert deconvolution step: the image plus `amount` times its
//! difference from a blur with the chosen point spread function (Gaussian,
//! lens disc or motion line). Differences at the level of noise are cored
//! away, the result may overshoot the local range of its neighbourhood by
//! only a tenth of that range (which keeps halos narrow), and sharpening
//! fades out in the shadows and highlights on request.

use crate::blur::{gaussian_blur, gaussian_halo, motion_blur};
use crate::bokeh::{self, Iris, Radius, aperture_blur};
use engine_core::buffer::ImageBuf;
use engine_core::error::{EngineError, EngineResult};
use engine_core::geom::IRect;
use engine_core::par::{for_each_row, rows_mut};
use engine_core::pixel::luminosity;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum BlurKind {
    #[default]
    Gaussian,
    Lens,
    Motion,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SmartSharpen {
    /// 0–5 (500 %).
    pub amount: f32,
    /// Blur radius in pixels, 0.1–64.
    pub radius: f32,
    /// 0–1.
    pub reduce_noise: f32,
    pub remove: BlurKind,
    /// Motion direction in degrees.
    pub angle: f32,
    /// Fade, 0–1, over the darkest `shadow_width` (0–1) of the tones.
    pub shadow_fade: f32,
    pub shadow_width: f32,
    pub highlight_fade: f32,
    pub highlight_width: f32,
}

impl Default for SmartSharpen {
    fn default() -> Self {
        SmartSharpen {
            amount: 2.0,
            radius: 1.0,
            reduce_noise: 0.1,
            remove: BlurKind::Gaussian,
            angle: 0.0,
            shadow_fade: 0.0,
            shadow_width: 0.5,
            highlight_fade: 0.0,
            highlight_width: 0.5,
        }
    }
}

/// Overshoot allowed beyond the local range, as a fraction of that range.
const OVERSHOOT: f32 = 0.1;

fn smoothstep(e0: f32, e1: f32, x: f32) -> f32 {
    if e1 <= e0 {
        return if x >= e1 { 1.0 } else { 0.0 };
    }
    let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn straight(p: [f32; 4]) -> [f32; 3] {
    if p[3] > 0.0 {
        [p[0] / p[3], p[1] / p[3], p[2] / p[3]]
    } else {
        [0.0; 3]
    }
}

impl SmartSharpen {
    pub fn validate(&self) -> Result<(), String> {
        let unit = |v: f32| v.is_finite() && (0.0..=1.0).contains(&v);
        let ok = self.amount.is_finite()
            && (0.0..=5.0).contains(&self.amount)
            && self.radius.is_finite()
            && (0.1..=64.0).contains(&self.radius)
            && unit(self.reduce_noise)
            && self.angle.is_finite()
            && unit(self.shadow_fade)
            && unit(self.shadow_width)
            && unit(self.highlight_fade)
            && unit(self.highlight_width);
        if ok {
            Ok(())
        } else {
            Err("Smart Sharpen parameters out of range".into())
        }
    }

    /// Radius of the neighbourhood whose range limits overshoot.
    fn range_radius(&self) -> i32 {
        (self.radius.ceil() as i32).clamp(1, 8)
    }

    fn psf_halo(&self) -> i32 {
        match self.remove {
            BlurKind::Gaussian => gaussian_halo(self.radius),
            BlurKind::Lens => bokeh::halo(self.radius),
            BlurKind::Motion => self.radius.ceil() as i32 + 2,
        }
    }

    pub fn halo(&self) -> i32 {
        self.psf_halo().max(self.range_radius()) + 1
    }

    pub fn apply(&self, input: &ImageBuf, out: IRect) -> EngineResult<ImageBuf> {
        self.validate().map_err(EngineError::InvalidParameter)?;
        let blurred = match self.remove {
            BlurKind::Gaussian => gaussian_blur(input, self.radius, out)?,
            BlurKind::Lens => {
                aperture_blur(input, out, Iris::CIRCLE, Radius::Uniform(self.radius))?
            }
            BlurKind::Motion => motion_blur(input, self.angle, 2.0 * self.radius, out)?,
        };
        // Local range: min and max of each channel over a square window,
        // rows first.
        let c = self.range_radius();
        let area = out.inflate(c);
        let (aw, ah) = (area.w as usize, area.h as usize);
        let mut rows = vec![([0.0f32; 3], [0.0f32; 3]); aw * ah];
        let cu = c as usize;
        rows_mut(&mut rows, aw, aw * ah * (2 * cu + 1), |j, row| {
            let y = area.y + j as i32;
            let px: Vec<[f32; 3]> = (area.x..area.right())
                .map(|x| straight(input.get_clamped(x, y)))
                .collect();
            for i in cu..aw - cu {
                let (mut lo, mut hi) = ([f32::MAX; 3], [f32::MIN; 3]);
                for p in &px[i - cu..=i + cu] {
                    for k in 0..3 {
                        lo[k] = lo[k].min(p[k]);
                        hi[k] = hi[k].max(p[k]);
                    }
                }
                row[i] = (lo, hi);
            }
        });
        let noise = 0.05 * self.reduce_noise;
        let mut dst = ImageBuf::new(out)?;
        for_each_row(&mut dst, |y, row| {
            // Rows y−c…y+c of the row-wise ranges.
            let j = (y - out.y) as usize;
            for (n, o) in row.chunks_exact_mut(4).enumerate() {
                let x = out.x + n as i32;
                let i = (x - area.x) as usize;
                let p = input.get(x, y);
                let orig = straight(p);
                let soft = straight(blurred.get(x, y));
                let tone = luminosity(soft[0], soft[1], soft[2]);
                let weight = (1.0
                    - self.shadow_fade * (1.0 - smoothstep(0.0, self.shadow_width, tone)))
                    * (1.0
                        - self.highlight_fade * smoothstep(1.0 - self.highlight_width, 1.0, tone));
                let (mut lo, mut hi) = ([f32::MAX; 3], [f32::MIN; 3]);
                for jj in j..=j + 2 * c as usize {
                    let (a, b) = rows[jj * aw + i];
                    for k in 0..3 {
                        lo[k] = lo[k].min(a[k]);
                        hi[k] = hi[k].max(b[k]);
                    }
                }
                let mut v = [0.0f32; 3];
                for k in 0..3 {
                    let d = orig[k] - soft[k];
                    // Soft coring: differences near the noise level fade.
                    let d = if noise > 0.0 {
                        d * d * d / (d * d + noise * noise)
                    } else {
                        d
                    };
                    let m = OVERSHOOT * (hi[k] - lo[k]);
                    v[k] = (orig[k] + self.amount * weight * d)
                        .clamp(lo[k] - m, hi[k] + m)
                        .clamp(0.0, 1.0);
                }
                o.copy_from_slice(&[v[0] * p[3], v[1] * p[3], v[2] * p[3], p[3]]);
            }
        });
        Ok(dst)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn edge(rect: IRect) -> ImageBuf {
        let mut b = ImageBuf::new(rect).expect("buffer");
        for y in rect.y..rect.bottom() {
            for x in rect.x..rect.right() {
                // A soft step from 0.2 to 0.8.
                let t = ((x - 20) as f32 / 3.0).tanh() * 0.5 + 0.5;
                let v = 0.2 + 0.6 * t;
                b.set(x, y, [v, v, v, 1.0]);
            }
        }
        b
    }

    #[test]
    fn sharpens_with_limited_halos() {
        let r = IRect::new(0, 0, 40, 10);
        let img = edge(r);
        for remove in [BlurKind::Gaussian, BlurKind::Lens, BlurKind::Motion] {
            let f = SmartSharpen {
                amount: 3.0,
                radius: 2.0,
                reduce_noise: 0.0,
                remove,
                ..SmartSharpen::default()
            };
            let out = f.apply(&img, r).expect("sharpen");
            // Steeper across the edge.
            let slope = |b: &ImageBuf| b.get(21, 5)[0] - b.get(19, 5)[0];
            assert!(slope(&out) > slope(&img) * 1.2, "{remove:?}");
            // Overshoot stays within a tenth of the local range (0.6).
            for x in 0..40 {
                let v = out.get(x, 5)[0];
                assert!(
                    (0.2 - 0.061..=0.8 + 0.061).contains(&v),
                    "{remove:?} at {x}: {v}"
                );
            }
        }
    }

    #[test]
    fn fades_in_the_shadows() {
        let r = IRect::new(0, 0, 40, 10);
        let img = edge(r);
        let on = SmartSharpen {
            amount: 3.0,
            radius: 2.0,
            reduce_noise: 0.0,
            ..SmartSharpen::default()
        };
        let faded = SmartSharpen {
            shadow_fade: 1.0,
            shadow_width: 1.0,
            ..on.clone()
        };
        let a = on.apply(&img, r).expect("on").get(18, 5)[0];
        let b = faded.apply(&img, r).expect("faded").get(18, 5)[0];
        let orig = img.get(18, 5)[0];
        assert!((b - orig).abs() < (a - orig).abs());
        assert!(SmartSharpen { radius: 0.0, ..on }.validate().is_err());
    }
}
