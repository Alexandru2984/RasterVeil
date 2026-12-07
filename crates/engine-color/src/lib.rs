//! Color science primitives.
//!
//! The engine works in the document's *encoded* RGB space by default (values
//! as stored in the file, e.g. sRGB-encoded). Operations that are physically
//! defined on light (exposure, linear-light blending, resampling in linear
//! mode) explicitly convert with [`srgb_to_linear`] / [`linear_to_srgb`].
//! See `docs/architecture/color-management.md`.

pub mod models;
pub mod spaces;
pub mod transfer;

pub use models::{hsl_to_rgb, hsv_to_rgb, rgb_to_hsl, rgb_to_hsv};
pub use spaces::{ColorSpace, Primaries};
pub use transfer::{linear_to_srgb, srgb_to_linear};
