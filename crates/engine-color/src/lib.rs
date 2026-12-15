//! Color science primitives.
//!
//! The engine works in the document's *encoded* RGB space by default (values
//! as stored in the file, e.g. sRGB-encoded). Operations that are physically
//! defined on light (exposure, linear-light blending, resampling in linear
//! mode) explicitly convert with [`srgb_to_linear`] / [`linear_to_srgb`].
//! See `docs/architecture/color-management.md`.

pub mod adapt;
pub mod cmyk;
pub mod icc;
pub mod lab;
pub mod models;
pub mod spaces;
pub mod transfer;

pub use lab::LabConverter;
pub use models::{hsl_to_rgb, hsv_to_rgb, rgb_to_hsl, rgb_to_hsv};
pub use spaces::{ColorSpace, Primaries};
pub use transfer::{linear_to_srgb, srgb_to_linear};

/// Converts straight (not premultiplied) RGBA pixels in place; alpha is
/// kept. Implemented by conversions between built-in spaces and by
/// conversions from embedded ICC profiles.
pub trait PixelConverter: Sync {
    fn convert_straight(&self, rgba: &mut [f32]) -> Result<(), icc::IccError>;
}

impl PixelConverter for spaces::Conversion {
    fn convert_straight(&self, rgba: &mut [f32]) -> Result<(), icc::IccError> {
        for p in rgba.chunks_exact_mut(4) {
            let o = self.convert([p[0], p[1], p[2]]);
            p[..3].copy_from_slice(&o);
        }
        Ok(())
    }
}

impl PixelConverter for icc::IccConverter {
    fn convert_straight(&self, rgba: &mut [f32]) -> Result<(), icc::IccError> {
        self.convert(rgba)
    }
}
