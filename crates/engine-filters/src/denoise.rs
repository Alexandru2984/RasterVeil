//! Noise removal: Reduce Noise and Dust & Scratches.

use crate::blur::{gaussian_halo, median};
use crate::camera_raw::{gauss1, guided_coefficients};
use engine_core::buffer::ImageBuf;
use engine_core::error::{EngineError, EngineResult};
use engine_core::geom::IRect;
use engine_core::par::for_each_row;
use engine_core::pixel::luminosity;
use serde::{Deserialize, Serialize};

/// Reduce Noise: luminance noise is smoothed by a self-guided filter (edges
/// with more contrast than the noise survive), color noise by blurring the
/// chroma, and the result can be sharpened.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ReduceNoise {
    /// 0–10.
    pub strength: f32,
    /// 0–1: higher keeps lower-contrast detail.
    pub preserve_details: f32,
    /// 0–1.
    pub color_noise: f32,
    /// 0–1.
    pub sharpen_details: f32,
}

const SHARPEN_SIGMA: f32 = 1.0;

impl ReduceNoise {
    pub fn validate(&self) -> Result<(), String> {
        let unit = |v: f32| v.is_finite() && (0.0..=1.0).contains(&v);
        if self.strength.is_finite()
            && (0.0..=10.0).contains(&self.strength)
            && unit(self.preserve_details)
            && unit(self.color_noise)
            && unit(self.sharpen_details)
        {
            Ok(())
        } else {
            Err("Reduce Noise parameters out of range".into())
        }
    }

    fn radius(&self) -> usize {
        if self.strength > 0.0 {
            (1.0 + self.strength / 2.0).round() as usize
        } else {
            0
        }
    }

    fn chroma_sigma(&self) -> f32 {
        0.5 + 4.5 * self.color_noise
    }

    pub fn halo(&self) -> i32 {
        let luma = 2 * self.radius() as i32
            + if self.sharpen_details > 0.0 {
                gaussian_halo(SHARPEN_SIGMA)
            } else {
                0
            };
        let chroma = if self.color_noise > 0.0 {
            gaussian_halo(self.chroma_sigma())
        } else {
            0
        };
        luma.max(chroma) + 1
    }

    pub fn apply(&self, input: &ImageBuf, out: IRect) -> EngineResult<ImageBuf> {
        self.validate().map_err(EngineError::InvalidParameter)?;
        let r = input.rect;
        let (w, h) = (r.w.max(0) as usize, r.h.max(0) as usize);
        let n = w * h;
        let mut luma = vec![0.0f32; n];
        let mut chroma = [vec![0.0f32; n], vec![0.0f32; n], vec![0.0f32; n]];
        for (i, p) in input.data.chunks_exact(4).enumerate() {
            let c = straight(p);
            let y = luminosity(c[0], c[1], c[2]);
            luma[i] = y;
            for k in 0..3 {
                chroma[k][i] = c[k] - y;
            }
        }
        let rad = self.radius();
        if rad > 0 && n > 0 {
            // Noise up to σ ≈ 0.08 at full strength counts as flat;
            // preserving details lowers that, so fainter edges survive.
            let sigma = 0.08 * self.strength / 10.0 * (1.0 - 0.9 * self.preserve_details);
            let (a, b) = guided_coefficients(&luma, &luma, w, h, rad, sigma * sigma);
            for i in 0..n {
                luma[i] = a[i] * luma[i] + b[i];
            }
        }
        if self.sharpen_details > 0.0 && n > 0 {
            let soft = gauss1(&luma, w, h, SHARPEN_SIGMA);
            let amount = 2.0 * self.sharpen_details;
            for (v, s) in luma.iter_mut().zip(&soft) {
                *v += amount * (*v - s);
            }
        }
        if self.color_noise > 0.0 && n > 0 {
            for c in chroma.iter_mut() {
                *c = gauss1(c, w, h, self.chroma_sigma());
            }
        }
        let mut dst = ImageBuf::new(out)?;
        for_each_row(&mut dst, |y, row| {
            for (i, o) in row.chunks_exact_mut(4).enumerate() {
                let x = out.x + i as i32;
                let a = input.get(x, y)[3];
                let j = (y - r.y) as usize * w + (x - r.x) as usize;
                for k in 0..3 {
                    o[k] = (luma[j] + chroma[k][j]).clamp(0.0, 1.0) * a;
                }
                o[3] = a;
            }
        });
        Ok(dst)
    }
}

fn straight(p: &[f32]) -> [f32; 3] {
    if p[3] > 0.0 {
        [p[0] / p[3], p[1] / p[3], p[2] / p[3]]
    } else {
        [0.0; 3]
    }
}

/// Dust & Scratches: pixels that differ from the median of their
/// neighbourhood by more than `threshold` take the median.
pub fn dust_and_scratches(
    input: &ImageBuf,
    radius: i32,
    threshold: f32,
    out: IRect,
) -> EngineResult<ImageBuf> {
    let mut dst = median(input, radius, out)?;
    for_each_row(&mut dst, |y, row| {
        for (i, m) in row.chunks_exact_mut(4).enumerate() {
            let p = input.get(out.x + i as i32, y);
            if (0..4).all(|k| (p[k] - m[k]).abs() <= threshold) {
                m.copy_from_slice(&p);
            }
        }
    });
    Ok(dst)
}

#[cfg(test)]
mod tests {
    use super::*;
    use engine_core::rng::hash01;

    fn noisy(rect: IRect, sigma: f32) -> ImageBuf {
        let mut b = ImageBuf::new(rect).expect("buffer");
        for y in rect.y..rect.bottom() {
            for x in rect.x..rect.right() {
                let base = if x < rect.x + rect.w / 2 { 0.3 } else { 0.7 };
                let n = |s: u64| (hash01(x, y, s) - 0.5) * 2.0 * sigma;
                b.set(
                    x,
                    y,
                    [base + n(1), base + n(2), base + n(3), 1.0].map(|v| v.clamp(0.0, 1.0)),
                );
            }
        }
        b
    }

    fn stddev(b: &ImageBuf, rect: IRect, k: usize) -> f32 {
        let v: Vec<f32> = (rect.y..rect.bottom())
            .flat_map(|y| (rect.x..rect.right()).map(move |x| (x, y)))
            .map(|(x, y)| b.get(x, y)[k])
            .collect();
        let m = v.iter().sum::<f32>() / v.len() as f32;
        (v.iter().map(|x| (x - m).powi(2)).sum::<f32>() / v.len() as f32).sqrt()
    }

    #[test]
    fn reduce_noise_flattens_noise_and_keeps_the_edge() {
        let r = IRect::new(0, 0, 80, 40);
        let img = noisy(r, 0.05);
        let f = ReduceNoise {
            strength: 10.0,
            preserve_details: 0.0,
            color_noise: 1.0,
            sharpen_details: 0.0,
        };
        let out = f.apply(&img, r).expect("denoise");
        let flat = IRect::new(8, 8, 20, 24);
        for k in 0..3 {
            assert!(
                stddev(&out, flat, k) < 0.4 * stddev(&img, flat, k),
                "channel {k}"
            );
        }
        // The step between 0.3 and 0.7 stays a step.
        assert!(out.get(37, 20)[1] < 0.45 && out.get(42, 20)[1] > 0.55);
        let none = ReduceNoise {
            strength: 0.0,
            preserve_details: 0.0,
            color_noise: 0.0,
            sharpen_details: 0.0,
        };
        let same = none.apply(&img, r).expect("identity");
        let d = same
            .data
            .iter()
            .zip(&img.data)
            .map(|(a, b)| (a - b).abs())
            .fold(0.0, f32::max);
        assert!(d < 1e-5);
    }

    #[test]
    fn dust_and_scratches_removes_specks_only() {
        let r = IRect::new(0, 0, 20, 20);
        let mut img = ImageBuf::new(r).expect("buffer");
        for y in 0..20 {
            for x in 0..20 {
                let v = 0.4 + 0.01 * (x % 3) as f32;
                img.set(x, y, [v, v, v, 1.0]);
            }
        }
        img.set(10, 10, [1.0, 1.0, 1.0, 1.0]);
        let out = dust_and_scratches(&img, 1, 0.1, r).expect("dust");
        assert!(out.get(10, 10)[0] < 0.45);
        // Small variations under the threshold stay as they were.
        assert_eq!(out.get(4, 4), img.get(4, 4));
        assert_eq!(out.get(5, 4), img.get(5, 4));
    }
}
