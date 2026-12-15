//! Serializable filter definitions and dispatch.

use crate::blur::{self, gaussian_halo};
use crate::bokeh::{FieldBlur, IrisBlur, LensBlur, TiltShift};
use crate::camera_raw::CameraRaw;
use crate::denoise::{self, ReduceNoise};
use crate::distort::{self, EdgeMode, RippleSize, SpherizeMode, ZigZagStyle};
use crate::freq;
use crate::hdr_toning::HdrToning;
use crate::morph::{self, MorphOp};
use crate::render::{self, LensFlare, LightingEffects};
use crate::sharpen::SmartSharpen;
use crate::stylize::{self, DitherMethod, EdgeOperator, NoiseDistribution};
use crate::stylize_extra::{self, DiffuseMode, Extrude, TileFill, WindDirection, WindMethod};
use crate::tonal::{MatchColor, ReplaceColor};
use engine_color::spaces::ColorSpace;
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
    ReduceNoise(ReduceNoise),
    DustAndScratches {
        radius: u32,
        threshold: f32,
    },
    SmartSharpen(SmartSharpen),
    LensBlur(Box<LensBlur>),
    FieldBlur(Box<FieldBlur>),
    IrisBlur(Box<IrisBlur>),
    TiltShift(Box<TiltShift>),
    Clouds {
        foreground: [f32; 3],
        background: [f32; 3],
        seed: u64,
    },
    DifferenceClouds {
        foreground: [f32; 3],
        background: [f32; 3],
        seed: u64,
    },
    LensFlare(LensFlare),
    LightingEffects(Box<LightingEffects>),
    MatchColor(Box<MatchColor>),
    ReplaceColor(Box<ReplaceColor>),
    HdrToning(Box<HdrToning>),
    Ripple {
        /// −9.99…9.99 (±999 %).
        amount: f32,
        size: RippleSize,
    },
    Shear {
        /// Horizontal shifts (fractions of the width, −1…1) at evenly
        /// spaced heights from top to bottom.
        offsets: Vec<f32>,
        mode: EdgeMode,
    },
    Spherize {
        amount: f32,
        mode: SpherizeMode,
    },
    ZigZag {
        amount: f32,
        ridges: u32,
        style: ZigZagStyle,
    },
    Offset {
        horizontal: i32,
        vertical: i32,
        mode: EdgeMode,
    },
    Wind {
        method: WindMethod,
        direction: WindDirection,
        seed: u64,
    },
    Tiles {
        count: u32,
        max_offset: f32,
        fill: TileFill,
        foreground: [f32; 3],
        background: [f32; 3],
        seed: u64,
    },
    Extrude(Extrude),
    Diffuse {
        mode: DiffuseMode,
        seed: u64,
    },
    GlowingEdges {
        width: u32,
        brightness: u32,
        smoothness: u32,
    },
    Custom {
        /// 5×5 weights, row by row.
        kernel: Vec<f32>,
        scale: f32,
        /// Added after scaling, in 0–255 levels.
        offset: f32,
    },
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
            Filter::ReduceNoise(_) => "Reduce Noise",
            Filter::DustAndScratches { .. } => "Dust & Scratches",
            Filter::SmartSharpen(_) => "Smart Sharpen",
            Filter::LensBlur(_) => "Lens Blur",
            Filter::FieldBlur(_) => "Field Blur",
            Filter::IrisBlur(_) => "Iris Blur",
            Filter::TiltShift(_) => "Tilt-Shift",
            Filter::Clouds { .. } => "Clouds",
            Filter::DifferenceClouds { .. } => "Difference Clouds",
            Filter::LensFlare(_) => "Lens Flare",
            Filter::LightingEffects(_) => "Lighting Effects",
            Filter::MatchColor(_) => "Match Color",
            Filter::ReplaceColor(_) => "Replace Color",
            Filter::HdrToning(_) => "HDR Toning",
            Filter::Ripple { .. } => "Ripple",
            Filter::Shear { .. } => "Shear",
            Filter::Spherize { .. } => "Spherize",
            Filter::ZigZag { .. } => "ZigZag",
            Filter::Offset { .. } => "Offset",
            Filter::Wind { .. } => "Wind",
            Filter::Tiles { .. } => "Tiles",
            Filter::Extrude(_) => "Extrude",
            Filter::Diffuse { .. } => "Diffuse",
            Filter::GlowingEdges { .. } => "Glowing Edges",
            Filter::Custom { .. } => "Custom",
        }
    }

    /// Gives filters that work in linear light the document's color space.
    pub fn set_space(&mut self, space: ColorSpace) {
        match self {
            Filter::CameraRaw(c) => c.space = space,
            Filter::LensBlur(f) => f.space = space,
            Filter::FieldBlur(f) => f.space = space,
            Filter::IrisBlur(f) => f.space = space,
            Filter::TiltShift(f) => f.space = space,
            Filter::LensFlare(f) => f.space = space,
            Filter::LightingEffects(f) => f.space = space,
            Filter::MatchColor(f) => f.space = space,
            Filter::HdrToning(f) => f.space = space,
            _ => {}
        }
    }

    /// Validates and bounds parameters from untrusted input.
    pub fn validate(&self) -> EngineResult<()> {
        let bad = |m: &str| Err(EngineError::InvalidParameter(m.to_string()));
        let fin = |v: &[f32]| v.iter().all(|x| x.is_finite());
        let unit = |c: &[f32; 3]| c.iter().all(|x| x.is_finite() && (0.0..=1.0).contains(x));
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
            Filter::ReduceNoise(f) => f.validate().map_err(EngineError::InvalidParameter),
            Filter::SmartSharpen(f) => f.validate().map_err(EngineError::InvalidParameter),
            Filter::LensBlur(f) => f.validate().map_err(EngineError::InvalidParameter),
            Filter::FieldBlur(f) => f.validate().map_err(EngineError::InvalidParameter),
            Filter::IrisBlur(f) => f.validate().map_err(EngineError::InvalidParameter),
            Filter::TiltShift(f) => f.validate().map_err(EngineError::InvalidParameter),
            Filter::LensFlare(f) => f.validate().map_err(EngineError::InvalidParameter),
            Filter::LightingEffects(f) => f.validate().map_err(EngineError::InvalidParameter),
            Filter::MatchColor(f) => f.validate().map_err(EngineError::InvalidParameter),
            Filter::ReplaceColor(f) => f.validate().map_err(EngineError::InvalidParameter),
            Filter::HdrToning(f) => f.validate().map_err(EngineError::InvalidParameter),
            Filter::Extrude(f) => f.validate().map_err(EngineError::InvalidParameter),
            Filter::DustAndScratches { radius, threshold }
                if !((1..=100).contains(radius)
                    && fin(&[*threshold])
                    && (0.0..=1.0).contains(threshold)) =>
            {
                bad("Dust & Scratches radius must be 1–100 and threshold 0–1")
            }
            Filter::Clouds {
                foreground,
                background,
                ..
            }
            | Filter::DifferenceClouds {
                foreground,
                background,
                ..
            }
            | Filter::Tiles {
                foreground,
                background,
                ..
            } if !(unit(foreground) && unit(background)) => bad("colors out of range"),
            Filter::Ripple { amount, .. } if !(fin(&[*amount]) && amount.abs() <= 9.99) => {
                bad("ripple amount must be within ±999 %")
            }
            Filter::Shear { offsets, .. }
                if !((2..=16).contains(&offsets.len())
                    && fin(offsets)
                    && offsets.iter().all(|v| v.abs() <= 1.0)) =>
            {
                bad("shear needs 2–16 offsets within ±1")
            }
            Filter::Spherize { amount, .. } if !(fin(&[*amount]) && amount.abs() <= 1.0) => {
                bad("spherize amount must be within ±100 %")
            }
            Filter::ZigZag { amount, ridges, .. }
                if !(fin(&[*amount]) && amount.abs() <= 1.0 && (1..=20).contains(ridges)) =>
            {
                bad("zigzag amount must be within ±100 % and ridges 1–20")
            }
            Filter::Offset {
                horizontal,
                vertical,
                ..
            } if horizontal.unsigned_abs() > 1_000_000 || vertical.unsigned_abs() > 1_000_000 => {
                bad("offset out of range")
            }
            Filter::Tiles {
                count, max_offset, ..
            } if !((1..=99).contains(count)
                && fin(&[*max_offset])
                && (0.0..=1.0).contains(max_offset)) =>
            {
                bad("tiles: 1–99 tiles, offset 0–100 %")
            }
            Filter::GlowingEdges {
                width,
                brightness,
                smoothness,
            } if !((1..=14).contains(width)
                && *brightness <= 20
                && (1..=15).contains(smoothness)) =>
            {
                bad("glowing edges: width 1–14, brightness 0–20, smoothness 1–15")
            }
            Filter::Custom {
                kernel,
                scale,
                offset,
            } if !(kernel.len() == 25
                && fin(kernel)
                && kernel.iter().all(|v| v.abs() <= 999.0)
                && fin(&[*scale, *offset])
                && (1.0..=9999.0).contains(scale)
                && offset.abs() <= 9999.0) =>
            {
                bad("custom kernel out of range")
            }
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
            Filter::ReduceNoise(f) => Halo::Pixels(f.halo()),
            Filter::DustAndScratches { radius, .. } => Halo::Pixels(*radius as i32),
            Filter::SmartSharpen(f) => Halo::Pixels(f.halo()),
            Filter::LensBlur(f) => Halo::Pixels(f.halo()),
            Filter::FieldBlur(f) => Halo::Pixels(f.halo()),
            Filter::IrisBlur(f) => Halo::Pixels(f.halo()),
            Filter::TiltShift(f) => Halo::Pixels(f.halo()),
            Filter::Clouds { .. } | Filter::DifferenceClouds { .. } => Halo::Pixels(0),
            Filter::LightingEffects(f) => Halo::Pixels(f.halo()),
            Filter::MatchColor(_) | Filter::ReplaceColor(_) => Halo::Pixels(0),
            Filter::HdrToning(f) => f.halo().map_or(Halo::Global, Halo::Pixels),
            Filter::Ripple { amount, size } => {
                Halo::Pixels(distort::ripple_reach(*amount, *size).ceil() as i32 + 2)
            }
            Filter::Wind { method, .. } => Halo::Pixels(method.reach() + 1),
            Filter::Diffuse { .. } => Halo::Pixels(1),
            Filter::GlowingEdges {
                width, smoothness, ..
            } => Halo::Pixels(stylize_extra::glowing_edges_halo(*width, *smoothness)),
            Filter::Custom { .. } => Halo::Pixels(2),
            // The flare's ghosts line up with the region's center; the
            // rest move pixels across the region or depend on its frame.
            Filter::LensFlare(_)
            | Filter::Shear { .. }
            | Filter::Spherize { .. }
            | Filter::ZigZag { .. }
            | Filter::Offset { .. }
            | Filter::Tiles { .. }
            | Filter::Extrude(_) => Halo::Global,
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
            Filter::ReduceNoise(f) => f.apply(input, out)?,
            Filter::DustAndScratches { radius, threshold } => {
                denoise::dust_and_scratches(input, *radius as i32, *threshold, out)?
            }
            Filter::SmartSharpen(f) => f.apply(input, out)?,
            Filter::LensBlur(f) => f.apply(input, out)?,
            Filter::FieldBlur(f) => f.apply(input, out)?,
            Filter::IrisBlur(f) => f.apply(input, out)?,
            Filter::TiltShift(f) => f.apply(input, out)?,
            Filter::Clouds {
                foreground,
                background,
                seed,
            } => render::clouds(input, *foreground, *background, *seed, false, out)?,
            Filter::DifferenceClouds {
                foreground,
                background,
                seed,
            } => render::clouds(input, *foreground, *background, *seed, true, out)?,
            Filter::LensFlare(f) => f.apply(input, out)?,
            Filter::LightingEffects(f) => f.apply(input, out)?,
            Filter::MatchColor(f) => f.apply(input, out)?,
            Filter::ReplaceColor(f) => f.apply(input, out)?,
            Filter::HdrToning(f) => f.apply(input, out)?,
            Filter::Ripple { amount, size } => distort::ripple(input, *amount, *size, out)?,
            Filter::Shear { offsets, mode } => distort::shear(input, offsets, *mode, out)?,
            Filter::Spherize { amount, mode } => distort::spherize(input, *amount, *mode, out)?,
            Filter::ZigZag {
                amount,
                ridges,
                style,
            } => distort::zigzag(input, *amount, *ridges, *style, out)?,
            Filter::Offset {
                horizontal,
                vertical,
                mode,
            } => distort::offset(input, *horizontal, *vertical, *mode, out)?,
            Filter::Wind {
                method,
                direction,
                seed,
            } => stylize_extra::wind(input, *method, *direction, *seed, out)?,
            Filter::Tiles {
                count,
                max_offset,
                fill,
                foreground,
                background,
                seed,
            } => stylize_extra::tiles(
                input,
                *count,
                *max_offset,
                *fill,
                (*foreground, *background),
                *seed,
                out,
            )?,
            Filter::Extrude(f) => f.apply(input, out)?,
            Filter::Diffuse { mode, seed } => stylize_extra::diffuse(input, *mode, *seed, out)?,
            Filter::GlowingEdges {
                width,
                brightness,
                smoothness,
            } => stylize_extra::glowing_edges(input, *width, *brightness, *smoothness, out)?,
            Filter::Custom {
                kernel,
                scale,
                offset,
            } => stylize_extra::custom(input, kernel, *scale, *offset, out)?,
        };
        Ok(r)
    }
}

#[cfg(test)]
pub(crate) fn new_filters(c: [f32; 2]) -> Vec<Filter> {
    use crate::bokeh::{GalleryEffects, Pin};
    use crate::render::{FlareLens, LightKind, TextureChannel};
    use crate::sharpen::BlurKind;
    use crate::stylize_extra::ExtrudeKind;
    let effects = GalleryEffects {
        light_bokeh: 0.5,
        bokeh_color: 0.3,
        noise: 0.02,
        ..GalleryEffects::default()
    };
    vec![
        Filter::ReduceNoise(ReduceNoise {
            strength: 6.0,
            preserve_details: 0.5,
            color_noise: 0.5,
            sharpen_details: 0.3,
        }),
        Filter::DustAndScratches {
            radius: 2,
            threshold: 0.1,
        },
        Filter::SmartSharpen(SmartSharpen::default()),
        Filter::SmartSharpen(SmartSharpen {
            remove: BlurKind::Lens,
            radius: 3.0,
            ..SmartSharpen::default()
        }),
        Filter::SmartSharpen(SmartSharpen {
            remove: BlurKind::Motion,
            angle: 30.0,
            shadow_fade: 0.5,
            highlight_fade: 0.5,
            ..SmartSharpen::default()
        }),
        Filter::LensBlur(Box::new(LensBlur {
            radius: 5.0,
            brightness: 0.5,
            threshold: 0.6,
            depth_source: crate::bokeh::DepthSource::Transparency,
            noise: 0.05,
            ..LensBlur::default()
        })),
        Filter::FieldBlur(Box::new(FieldBlur {
            pins: vec![
                Pin {
                    x: 2.0,
                    y: 2.0,
                    blur: 1.0,
                },
                Pin {
                    x: 20.0,
                    y: 20.0,
                    blur: 6.0,
                },
            ],
            effects: effects.clone(),
            ..FieldBlur::default()
        })),
        Filter::IrisBlur(Box::new(IrisBlur {
            center: c,
            radius: [6.0, 4.0],
            blur: 5.0,
            effects: effects.clone(),
            ..IrisBlur::default()
        })),
        Filter::TiltShift(Box::new(TiltShift {
            center: c,
            angle: 15.0,
            focus: 2.0,
            transition: 4.0,
            blur: 5.0,
            effects,
            ..TiltShift::default()
        })),
        Filter::Clouds {
            foreground: [0.0; 3],
            background: [1.0; 3],
            seed: 1,
        },
        Filter::DifferenceClouds {
            foreground: [0.0; 3],
            background: [1.0; 3],
            seed: 1,
        },
        Filter::LensFlare(LensFlare {
            center: c,
            brightness: 1.0,
            lens: FlareLens::Zoom,
            space: ColorSpace::default(),
        }),
        Filter::LightingEffects(Box::new(LightingEffects {
            light: LightKind::Point,
            center: c,
            texture: TextureChannel::Luminosity,
            ..LightingEffects::default()
        })),
        Filter::MatchColor(Box::new(crate::tonal::MatchColor {
            source: Some(crate::tonal::ColorStats {
                mean: [60.0, 10.0, -5.0],
                deviation: [20.0, 8.0, 12.0],
            }),
            target: Some(crate::tonal::ColorStats {
                mean: [50.0, 0.0, 5.0],
                deviation: [25.0, 5.0, 10.0],
            }),
            luminance: 1.2,
            intensity: 0.8,
            fade: 0.2,
            ..crate::tonal::MatchColor::default()
        })),
        Filter::ReplaceColor(Box::new(ReplaceColor {
            colors: vec![[0.8, 0.56, 0.2], [0.3, 0.21, 0.7]],
            fuzziness: 80.0,
            hue: 60.0,
            saturation: 0.3,
            lightness: -0.2,
        })),
        Filter::HdrToning(Box::new(HdrToning {
            radius: 12.0,
            detail: 1.0,
            gamma: 0.7,
            shadow: 0.5,
            highlight: -0.4,
            curve: crate::curves::Curve {
                points: vec![[0.0, 0.0], [0.5, 0.6], [1.0, 1.0]],
            },
            ..HdrToning::default()
        })),
        Filter::HdrToning(Box::new(HdrToning {
            radius: 100.0,
            ..HdrToning::default()
        })),
        Filter::HdrToning(Box::new(HdrToning {
            method: crate::hdr_toning::HdrMethod::ExposureGamma,
            exposure: -1.0,
            gamma: 1.5,
            ..HdrToning::default()
        })),
        Filter::Ripple {
            amount: 1.0,
            size: RippleSize::Medium,
        },
        Filter::Shear {
            offsets: vec![0.1, -0.1, 0.0],
            mode: EdgeMode::Wrap,
        },
        Filter::Spherize {
            amount: 0.5,
            mode: SpherizeMode::Normal,
        },
        Filter::ZigZag {
            amount: 0.3,
            ridges: 4,
            style: ZigZagStyle::PondRipples,
        },
        Filter::Offset {
            horizontal: 5,
            vertical: -3,
            mode: EdgeMode::Repeat,
        },
        Filter::Wind {
            method: WindMethod::Blast,
            direction: WindDirection::FromLeft,
            seed: 1,
        },
        Filter::Tiles {
            count: 4,
            max_offset: 0.1,
            fill: TileFill::Inverse,
            foreground: [0.0; 3],
            background: [1.0; 3],
            seed: 1,
        },
        Filter::Extrude(Extrude {
            kind: ExtrudeKind::Blocks,
            size: 4,
            depth: 5,
            random: true,
            solid_front: false,
            mask_incomplete: false,
            seed: 1,
        }),
        Filter::Diffuse {
            mode: DiffuseMode::Anisotropic,
            seed: 1,
        },
        Filter::GlowingEdges {
            width: 3,
            brightness: 6,
            smoothness: 3,
        },
        Filter::Custom {
            kernel: {
                let mut k = vec![0.0; 25];
                k[7] = -1.0;
                k[11] = -1.0;
                k[12] = 5.0;
                k[13] = -1.0;
                k[17] = -1.0;
                k
            },
            scale: 1.0,
            offset: 0.0,
        },
    ]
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

    /// Local filters give the same pixels whatever chunk they run in, as
    /// long as the input covers the chunk plus the halo.
    #[test]
    fn new_filters_are_chunk_invariant() {
        let full = IRect::new(0, 0, 160, 120);
        let mut img = ImageBuf::new(full).expect("alloc");
        for y in 0..120 {
            for x in 0..160 {
                let v = engine_core::rng::hash01(x, y, 3);
                let a = if (x / 9 + y / 7) % 5 == 0 { 0.4 } else { 1.0 };
                let s = if (x / 13 + y / 11) % 2 == 0 {
                    0.8
                } else {
                    0.25
                };
                img.set(x, y, [(s + 0.1 * v) * a, s * 0.6 * a, (1.0 - s) * a, a]);
            }
        }
        for f in new_filters([80.0, 60.0]) {
            let Halo::Pixels(h) = f.halo() else {
                continue;
            };
            let inner = full.inflate(-h);
            let whole = f.apply(&img, inner).expect("whole");
            let chunk = IRect::new(inner.x + 5, inner.y + 9, inner.w / 2, inner.h / 2);
            let part = f
                .apply(&img.crop(chunk.inflate(h)).expect("crop"), chunk)
                .expect("part");
            let expect = whole.crop(chunk).expect("crop");
            let d = part
                .data
                .iter()
                .zip(&expect.data)
                .map(|(a, b)| (a - b).abs())
                .fold(0.0, f32::max);
            assert!(d < 1e-5, "{} differs by {d}", f.name());
        }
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
        let filters: Vec<Filter> = filters.into_iter().chain(new_filters(c)).collect();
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
