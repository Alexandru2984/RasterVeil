//! Frequency-domain processing with rustfft.
//!
//! Used only where it beats spatial filtering: smooth Gaussian low/high-pass
//! with very large radii and spectrum visualization. Operates on the whole
//! region (global operation) and is bounded by a pixel-count limit.

use engine_core::buffer::ImageBuf;
use engine_core::error::{EngineError, EngineResult};
use rustfft::FftPlanner;
use rustfft::num_complex::Complex32;

/// Largest region (pixels) processed in the frequency domain.
pub const MAX_FFT_PIXELS: usize = 24_000_000;

fn fft2d(data: &mut [Complex32], w: usize, h: usize, inverse: bool) {
    let mut planner = FftPlanner::<f32>::new();
    let row_fft = if inverse {
        planner.plan_fft_inverse(w)
    } else {
        planner.plan_fft_forward(w)
    };
    let col_fft = if inverse {
        planner.plan_fft_inverse(h)
    } else {
        planner.plan_fft_forward(h)
    };
    for row in data.chunks_exact_mut(w) {
        row_fft.process(row);
    }
    let mut col = vec![Complex32::new(0.0, 0.0); h];
    for x in 0..w {
        for y in 0..h {
            col[y] = data[y * w + x];
        }
        col_fft.process(&mut col);
        for y in 0..h {
            data[y * w + x] = col[y];
        }
    }
}

/// Gaussian frequency response at frequency index `(u, v)`.
#[inline]
fn gaussian_response(u: usize, v: usize, w: usize, h: usize, sigma_spatial: f32) -> f32 {
    let fu = if u <= w / 2 {
        u as f32
    } else {
        u as f32 - w as f32
    } / w as f32;
    let fv = if v <= h / 2 {
        v as f32
    } else {
        v as f32 - h as f32
    } / h as f32;
    let f2 = fu * fu + fv * fv;
    // FT of a spatial Gaussian with std σ is a Gaussian with std 1/(2πσ).
    (-2.0 * std::f32::consts::PI * std::f32::consts::PI * sigma_spatial * sigma_spatial * f2).exp()
}

/// Gaussian low-pass (`high_pass == false`) or high-pass filter. High-pass
/// output is centered on mid-grey, like the spatial high-pass filter.
pub fn gaussian_frequency_filter(
    input: &ImageBuf,
    sigma: f32,
    high_pass: bool,
) -> EngineResult<ImageBuf> {
    let (w, h) = (input.width(), input.height());
    if w * h > MAX_FFT_PIXELS {
        return Err(EngineError::InvalidParameter(
            "region too large for frequency-domain filtering".into(),
        ));
    }
    let mut out = input.clone();
    let mut plane = vec![Complex32::new(0.0, 0.0); w * h];
    let norm = 1.0 / (w * h) as f32;
    for ch in 0..3 {
        for (i, p) in input.data.chunks_exact(4).enumerate() {
            let c = if p[3] > 0.0 { p[ch] / p[3] } else { 0.0 };
            plane[i] = Complex32::new(c, 0.0);
        }
        fft2d(&mut plane, w, h, false);
        for v in 0..h {
            for u in 0..w {
                let g = gaussian_response(u, v, w, h, sigma);
                let k = if high_pass { 1.0 - g } else { g };
                plane[v * w + u] *= k;
            }
        }
        fft2d(&mut plane, w, h, true);
        for (i, p) in out.data.chunks_exact_mut(4).enumerate() {
            let mut val = plane[i].re * norm;
            if high_pass {
                val += 0.5;
            }
            p[ch] = val.clamp(0.0, 1.0) * p[3];
        }
    }
    Ok(out)
}

/// Log-magnitude spectrum of luminance, centered, normalized to `[0,1]`.
pub fn spectrum(input: &ImageBuf) -> EngineResult<ImageBuf> {
    let (w, h) = (input.width(), input.height());
    if w * h > MAX_FFT_PIXELS {
        return Err(EngineError::InvalidParameter(
            "region too large for frequency-domain analysis".into(),
        ));
    }
    let mut plane: Vec<Complex32> = input
        .data
        .chunks_exact(4)
        .map(|p| {
            let a = p[3].max(1e-6);
            Complex32::new(
                engine_core::pixel::luminosity(p[0] / a, p[1] / a, p[2] / a) * p[3],
                0.0,
            )
        })
        .collect();
    fft2d(&mut plane, w, h, false);
    let mags: Vec<f32> = plane.iter().map(|c| (1.0 + c.norm()).ln()).collect();
    let mx = mags.iter().cloned().fold(0.0f32, f32::max).max(1e-6);
    let mut out = ImageBuf::new(input.rect)?;
    for y in 0..h {
        for x in 0..w {
            let sx = (x + w / 2) % w;
            let sy = (y + h / 2) % h;
            let v = mags[sy * w + sx] / mx;
            let i = (y * w + x) * 4;
            out.data[i..i + 4].copy_from_slice(&[v, v, v, 1.0]);
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use engine_core::geom::IRect;

    #[test]
    fn lowpass_preserves_mean_and_smooths() {
        let r = IRect::new(0, 0, 32, 32);
        let mut b = ImageBuf::new(r).expect("alloc");
        for y in 0..32 {
            for x in 0..32 {
                let v = if (x + y) % 2 == 0 { 1.0 } else { 0.0 };
                b.set(x, y, [v, v, v, 1.0]);
            }
        }
        let out = gaussian_frequency_filter(&b, 2.0, false).expect("ok");
        let mean: f32 = out.data.chunks_exact(4).map(|p| p[0]).sum::<f32>() / 1024.0;
        assert!((mean - 0.5).abs() < 1e-3);
        assert!(out.data.chunks_exact(4).all(|p| (p[0] - 0.5).abs() < 0.05));
    }

    #[test]
    fn highpass_of_constant_is_grey() {
        let r = IRect::new(0, 0, 16, 12);
        let mut b = ImageBuf::new(r).expect("alloc");
        b.fill([0.8, 0.8, 0.8, 1.0]);
        let out = gaussian_frequency_filter(&b, 3.0, true).expect("ok");
        assert!(out.data.chunks_exact(4).all(|p| (p[0] - 0.5).abs() < 1e-3));
    }
}
