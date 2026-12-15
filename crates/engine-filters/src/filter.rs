//! Serializable filter definitions and dispatch.

use crate::blur::{self, gaussian_halo};
use crate::camera_raw::CameraRaw;
use crate::distort;
use crate::freq;
use crate::morph::{self, MorphOp};
use crate::stylize::{self, DitherMethod, EdgeOperator, NoiseDistribution};
use engine_core::buffer::ImageBuf;
use engine_core::error::{EngineError, EngineResult};
use engine_core::geom::IRect;
use serde::{Deserialize, Serialize};

/// Neighbourhood a filter needs around each output pixel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Halo {
    /// Local filter: output region plus this many pixels on every side.
    Pixels(i32),
    /// Needs the whole region (hysteresis, error diffusion, FFT, remaps).
    Global,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "kebab-case")]
pub enum Filter {
    GaussianBlur {
        radius: f32,
    },
    BoxBlur {
        radius: u32,
    },
    MotionBlur {
        angle: f32,
        distance: f32,
    },
    SpinBlur {
        center: [f32; 2],
        angle: f32,
    },
    ZoomBlur {
        center: [f32; 2],
        amount: f32,
    },
    SurfaceBlur {
        radius: u32,
        threshold: f32,
    },
    Bilateral {
        radius: u32,
        sigma_space: f32,
        sigma_range: f32,
    },
    Median {
        radius: u32,
    },
    Sharpen {
        amount: f32,
    },
    UnsharpMask {
        amount: f32,
        radius: f32,
        threshold: f32,
    },
    HighPass {
        radius: f32,
    },
    AddNoise {
        amount: f32,
        distribution: NoiseDistribution,
        monochromatic: bool,
        seed: u64,
    },
    SaltPepper {
        density: f32,
        seed: u64,
    },
    Emboss {
        angle: f32,
        height: u32,
        amount: f32,
    },
    Pixelate {
        size: u32,
    },
    EdgeDetect {
        operator: EdgeOperator,
    },
    Canny {
        sigma: f32,
        low: f32,
        high: f32,
    },
    Solarize,
    OilPaint {
        radius: u32,
        levels: u32,
    },
    ColorHalftone {
        cell: f32,
    },
    Dither {
        levels: u32,
        method: DitherMethod,
    },
    Morphology {
        op: MorphOp,
        radius: u32,
    },
    FrequencyLowPass {
        radius: f32,
    },
    FrequencyHighPass {
        radius: f32,
    },
    Twirl {
        center: [f32; 2],
        radius: f32,
        angle: f32,
    },
    Pinch {
        center: [f32; 2],
        radius: f32,
        amount: f32,
    },
    Wave {
        amplitude: f32,
        wavelength: f32,
        horizontal: bool,
    },
    PolarCoordinates,
    LensCorrection {
        k1: f32,
        k2: f32,
        scale: f32,
    },
    ShadowsHighlights {
        shadows: f32,
        highlights: f32,
        radius: f32,
    },
    CameraRaw(Box<CameraRaw>),
}

impl Filter {
    pub fn name(&self) -> &'static str {
        match self {
            Filter::GaussianBlur { .. } => "Gaussian Blur",
            Filter::BoxBlur { .. } => "Box Blur",
            Filter::MotionBlur { .. } => "Motion Blur",
            Filter::SpinBlur { .. } => "Radial Blur (Spin)",
            Filter::ZoomBlur { .. } => "Radial Blur (Zoom)",
            Filter::SurfaceBlur { .. } => "Surface Blur",
            Filter::Bilateral { .. } => "Bilateral Filter",
            Filter::Median { .. } => "Median",
            Filter::Sharpen { .. } => "Sharpen",
            Filter::UnsharpMask { .. } => "Unsharp Mask",
            Filter::HighPass { .. } => "High Pass",
            Filter::AddNoise { .. } => "Add Noise",
            Filter::SaltPepper { .. } => "Salt and Pepper Noise",
            Filter::Emboss { .. } => "Emboss",
            Filter::Pixelate { .. } => "Pixelate",
            Filter::EdgeDetect { .. } => "Find Edges",
            Filter::Canny { .. } => "Canny Edges",
            Filter::Solarize => "Solarize",
            Filter::OilPaint { .. } => "Oil Paint",
            Filter::ColorHalftone { .. } => "Color Halftone",
            Filter::Dither { .. } => "Dither",
            Filter::Morphology { .. } => "Morphology",
            Filter::FrequencyLowPass { .. } => "Frequency Low Pass",
            Filter::FrequencyHighPass { .. } => "Frequency High Pass",
            Filter::Twirl { .. } => "Twirl",
            Filter::Pinch { .. } => "Pinch",
            Filter::Wave { .. } => "Wave",
            Filter::PolarCoordinates => "Polar Coordinates",
            Filter::LensCorrection { .. } => "Lens Correction",
            Filter::ShadowsHighlights { .. } => "Shadows/Highlights",
            Filter::CameraRaw(_) => "Camera Raw Filter",
        }
    }

    /// Validates and bounds parameters from untrusted input.
    pub fn validate(&self) -> EngineResult<()> {
        let bad = |m: &str| Err(EngineError::InvalidParameter(m.to_string()));
        let fin = |v: &[f32]| v.iter().all(|x| x.is_finite());
        match self {
            Filter::GaussianBlur { radius }
                if !(fin(&[*radius]) && (0.0..=1000.0).contains(radius)) =>
            {
                bad("blur radius must be in 0..=1000")
            }
            Filter::BoxBlur { radius } if *radius > 1000 => bad("box radius must be ≤ 1000"),
            Filter::MotionBlur { angle, distance }
                if !(fin(&[*angle, *distance]) && distance.abs() <= 2000.0) =>
            {
                bad("motion distance must be ≤ 2000")
            }
            Filter::SurfaceBlur { radius, .. } | Filter::Bilateral { radius, .. }
                if *radius > 30 =>
            {
                bad("radius must be ≤ 30")
            }
            Filter::Median { radius } if *radius == 0 || *radius > 100 => {
                bad("median radius must be in 1..=100")
            }
            Filter::UnsharpMask {
                amount,
                radius,
                threshold,
            } if !(fin(&[*amount, *radius, *threshold]) && *radius <= 500.0 && *amount <= 10.0) => {
                bad("unsharp parameters out of range")
            }
            Filter::HighPass { radius } if !(fin(&[*radius]) && *radius <= 1000.0) => {
                bad("radius out of range")
            }
            Filter::Pixelate { size } if *size == 0 || *size > 1000 => {
                bad("cell size must be in 1..=1000")
            }
            Filter::OilPaint { radius, .. } if *radius > 12 => bad("oil paint radius must be ≤ 12"),
            Filter::Morphology { radius, .. } if *radius > 500 => bad("radius must be ≤ 500"),
            Filter::FrequencyLowPass { radius } | Filter::FrequencyHighPass { radius }
                if !(fin(&[*radius]) && (0.1..=5000.0).contains(radius)) =>
            {
                bad("radius out of range")
            }
            Filter::ShadowsHighlights { radius, .. } if !(fin(&[*radius]) && *radius <= 500.0) => {
                bad("radius out of range")
            }
            Filter::CameraRaw(c) => c.validate().map_err(EngineError::InvalidParameter),
            _ => Ok(()),
        }
    }

    pub fn halo(&self) -> Halo {
        match self {
            Filter::GaussianBlur { radius } => Halo::Pixels(gaussian_halo(*radius)),
            Filter::BoxBlur { radius } => Halo::Pixels(*radius as i32 + 1),
            Filter::MotionBlur { distance, .. } => {
                Halo::Pixels((distance.abs() / 2.0).ceil() as i32 + 2)
            }
            Filter::SurfaceBlur { radius, .. } | Filter::Bilateral { radius, .. } => {
                Halo::Pixels(*radius as i32)
            }
            Filter::Median { radius } => Halo::Pixels(*radius as i32),
            Filter::Sharpen { .. } | Filter::EdgeDetect { .. } => Halo::Pixels(1),
            Filter::UnsharpMask { radius, .. } | Filter::HighPass { radius } => {
                Halo::Pixels(gaussian_halo(*radius))
            }
            Filter::ShadowsHighlights { radius, .. } => {
                Halo::Pixels(gaussian_halo(radius.max(1.0)))
            }
            Filter::AddNoise { .. } | Filter::SaltPepper { .. } | Filter::Solarize => {
                Halo::Pixels(0)
            }
            Filter::Emboss { height, .. } => Halo::Pixels(*height as i32 + 2),
            Filter::Pixelate { size } => Halo::Pixels(*size as i32),
            Filter::OilPaint { radius, .. } => Halo::Pixels(*radius as i32),
            Filter::ColorHalftone { cell } => Halo::Pixels(cell.ceil() as i32 * 2),
            Filter::Dither {
                method: DitherMethod::Ordered,
                ..
            } => Halo::Pixels(0),
            Filter::Morphology { radius, op } => {
                let f = if matches!(op, MorphOp::Open | MorphOp::Close) {
                    2
                } else {
                    1
                };
                Halo::Pixels(*radius as i32 * f + 1)
            }
            Filter::SpinBlur { .. }
            | Filter::ZoomBlur { .. }
            | Filter::Canny { .. }
            | Filter::Dither { .. }
            | Filter::FrequencyLowPass { .. }
            | Filter::FrequencyHighPass { .. }
            | Filter::Twirl { .. }
            | Filter::Pinch { .. }
            | Filter::Wave { .. }
            | Filter::PolarCoordinates
            | Filter::LensCorrection { .. } => Halo::Global,
            // Radii follow the frame; without one the region is the frame.
            Filter::CameraRaw(c) => match c.frame {
                Some(f) => Halo::Pixels(c.halo(f)),
                None => Halo::Global,
            },
        }
    }

    /// Runs the filter. `input` must cover `out` plus the halo (or the whole
    /// region for global filters); the result covers exactly `out`.
    pub fn apply(&self, input: &ImageBuf, out: IRect) -> EngineResult<ImageBuf> {
        self.validate()?;
        let r = match self {
            Filter::GaussianBlur { radius } => blur::gaussian_blur(input, *radius, out)?,
            Filter::BoxBlur { radius } => blur::box_blur(input, *radius as i32, out)?,
            Filter::MotionBlur { angle, distance } => {
                blur::motion_blur(input, *angle, *distance, out)?
            }
            Filter::SpinBlur { center, angle } => blur::spin_blur(input, *center, *angle, out)?,
            Filter::ZoomBlur { center, amount } => blur::zoom_blur(input, *center, *amount, out)?,
            Filter::SurfaceBlur { radius, threshold } => {
                blur::surface_blur(input, *radius as i32, *threshold, out)?
            }
            Filter::Bilateral {
                radius,
                sigma_space,
                sigma_range,
            } => blur::bilateral(
                input,
                *radius as i32,
                sigma_space.max(0.1),
                sigma_range.max(1e-3),
                out,
            )?,
            Filter::Median { radius } => blur::median(input, *radius as i32, out)?,
            Filter::Sharpen { amount } => stylize::sharpen(input, *amount, out)?,
            Filter::UnsharpMask {
                amount,
                radius,
                threshold,
            } => stylize::unsharp_mask(input, *amount, *radius, *threshold, out)?,
            Filter::HighPass { radius } => stylize::high_pass(input, *radius, out)?,
            Filter::AddNoise {
                amount,
                distribution,
                monochromatic,
                seed,
            } => stylize::add_noise(input, *amount, *distribution, *monochromatic, *seed, out)?,
            Filter::SaltPepper { density, seed } => {
                stylize::salt_pepper(input, *density, *seed, out)?
            }
            Filter::Emboss {
                angle,
                height,
                amount,
            } => stylize::emboss(input, *angle, *height as i32, *amount, out)?,
            Filter::Pixelate { size } => stylize::pixelate(input, *size as i32, out)?,
            Filter::EdgeDetect { operator } => stylize::edge_detect(input, *operator, out)?,
            Filter::Canny { sigma, low, high } => {
                stylize::canny(input, *sigma, *low, *high)?.crop(out)?
            }
            Filter::Solarize => stylize::solarize(input, out)?,
            Filter::OilPaint { radius, levels } => {
                stylize::oil_paint(input, *radius as i32, *levels, out)?
            }
            Filter::ColorHalftone { cell } => {
                stylize::color_halftone(input, *cell, [15.0, 75.0, 0.0], out)?
            }
            Filter::Dither { levels, method } => match method {
                DitherMethod::Ordered => stylize::dither_ordered(input, *levels, out)?,
                DitherMethod::FloydSteinberg => {
                    stylize::dither_floyd_steinberg(input, *levels)?.crop(out)?
                }
            },
            Filter::Morphology { op, radius } => {
                morph::morph_image(input, *op, *radius as usize, out)?
            }
            Filter::FrequencyLowPass { radius } => {
                freq::gaussian_frequency_filter(input, *radius, false)?.crop(out)?
            }
            Filter::FrequencyHighPass { radius } => {
                freq::gaussian_frequency_filter(input, *radius, true)?.crop(out)?
            }
            Filter::Twirl {
                center,
                radius,
                angle,
            } => distort::twirl(input, *center, *radius, *angle, out)?,
            Filter::Pinch {
                center,
                radius,
                amount,
            } => distort::pinch(input, *center, *radius, *amount, out)?,
            Filter::Wave {
                amplitude,
                wavelength,
                horizontal,
            } => distort::wave(input, *amplitude, *wavelength, *horizontal, out)?,
            Filter::PolarCoordinates => distort::polar(input, out)?,
            Filter::LensCorrection { k1, k2, scale } => {
                distort::lens_correction(input, *k1, *k2, *scale, out)?
            }
            Filter::ShadowsHighlights {
                shadows,
                highlights,
                radius,
            } => stylize::shadows_highlights(input, *shadows, *highlights, *radius, out)?,
            Filter::CameraRaw(c) => c.apply(input, out)?,
        };
        Ok(r)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn serde_roundtrip_and_validation() {
        let f = Filter::GaussianBlur { radius: 3.5 };
        let s = serde_json::to_string(&f).expect("serialize");
        assert_eq!(s, r#"{"type":"gaussian-blur","radius":3.5}"#);
        let back: Filter = serde_json::from_str(&s).expect("deserialize");
        assert_eq!(back, f);
        assert!(
            Filter::GaussianBlur { radius: f32::NAN }
                .validate()
                .is_err()
        );
        assert!(Filter::Median { radius: 0 }.validate().is_err());
    }

    #[test]
    fn every_filter_runs_on_small_image() {
        let r = IRect::new(0, 0, 24, 24);
        let mut img = ImageBuf::new(r).expect("alloc");
        for y in 0..24 {
            for x in 0..24 {
                let v = engine_core::rng::hash01(x, y, 1);
                img.set(x, y, [v * 0.8, 0.5 * 0.8, (1.0 - v) * 0.8, 0.8]);
            }
        }
        let c = [12.0, 12.0];
        let filters = vec![
            Filter::GaussianBlur { radius: 2.0 },
            Filter::BoxBlur { radius: 2 },
            Filter::MotionBlur {
                angle: 30.0,
                distance: 6.0,
            },
            Filter::SpinBlur {
                center: c,
                angle: 10.0,
            },
            Filter::ZoomBlur {
                center: c,
                amount: 0.2,
            },
            Filter::SurfaceBlur {
                radius: 2,
                threshold: 0.1,
            },
            Filter::Bilateral {
                radius: 2,
                sigma_space: 2.0,
                sigma_range: 0.1,
            },
            Filter::Median { radius: 1 },
            Filter::Sharpen { amount: 0.5 },
            Filter::UnsharpMask {
                amount: 1.0,
                radius: 1.0,
                threshold: 0.0,
            },
            Filter::HighPass { radius: 2.0 },
            Filter::AddNoise {
                amount: 0.1,
                distribution: NoiseDistribution::Uniform,
                monochromatic: true,
                seed: 1,
            },
            Filter::SaltPepper {
                density: 0.1,
                seed: 1,
            },
            Filter::Emboss {
                angle: 45.0,
                height: 2,
                amount: 1.0,
            },
            Filter::Pixelate { size: 4 },
            Filter::EdgeDetect {
                operator: EdgeOperator::Prewitt,
            },
            Filter::Canny {
                sigma: 1.0,
                low: 0.05,
                high: 0.1,
            },
            Filter::Solarize,
            Filter::OilPaint {
                radius: 2,
                levels: 8,
            },
            Filter::ColorHalftone { cell: 4.0 },
            Filter::Dither {
                levels: 2,
                method: DitherMethod::Ordered,
            },
            Filter::Dither {
                levels: 4,
                method: DitherMethod::FloydSteinberg,
            },
            Filter::Morphology {
                op: MorphOp::Close,
                radius: 1,
            },
            Filter::FrequencyLowPass { radius: 2.0 },
            Filter::FrequencyHighPass { radius: 2.0 },
            Filter::Twirl {
                center: c,
                radius: 10.0,
                angle: 45.0,
            },
            Filter::Pinch {
                center: c,
                radius: 10.0,
                amount: 0.5,
            },
            Filter::Wave {
                amplitude: 2.0,
                wavelength: 8.0,
                horizontal: true,
            },
            Filter::PolarCoordinates,
            Filter::LensCorrection {
                k1: 0.1,
                k2: 0.0,
                scale: 1.0,
            },
            Filter::ShadowsHighlights {
                shadows: 0.5,
                highlights: 0.5,
                radius: 4.0,
            },
            Filter::CameraRaw(Box::new(CameraRaw {
                exposure: 0.5,
                clarity: 30.0,
                dehaze: 20.0,
                vibrance: 20.0,
                ..Default::default()
            })),
        ];
        for f in filters {
            let out = f
                .apply(&img, r)
                .unwrap_or_else(|e| panic!("{} failed: {e}", f.name()));
            assert_eq!(out.rect, r, "{}", f.name());
            for p in out.data.chunks_exact(4) {
                assert!(p.iter().all(|v| v.is_finite()), "{} produced NaN", f.name());
                assert!(
                    p[3] >= -1e-5 && p[3] <= 1.0 + 1e-5,
                    "{} alpha {p:?}",
                    f.name()
                );
                for k in 0..3 {
                    assert!(
                        p[k] <= p[3] + 1e-4,
                        "{} broke premultiplication {p:?}",
                        f.name()
                    );
                }
            }
        }
    }
}
