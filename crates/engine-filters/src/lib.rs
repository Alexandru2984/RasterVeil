//! Pixel processing algorithms: color adjustments, convolution and
//! neighbourhood filters, frequency-domain filters, distortions, generators
//! (gradients) and morphology.
//!
//! Everything operates on [`engine_core::ImageBuf`] working buffers in
//! premultiplied `f32` RGBA. Region/tiling concerns (halos, selections,
//! history) are handled by the callers in `engine-tools` / `engine-render`.

pub mod adjust;
pub mod blur;
pub mod bokeh;
pub mod camera_raw;
pub mod curves;
pub mod denoise;
pub mod distort;
pub mod filter;
pub mod freq;
pub mod generate;
pub mod hdr_toning;
pub mod morph;
pub mod render;
pub mod resample;
pub mod sharpen;
pub mod stylize;
pub mod stylize_extra;
pub mod tonal;

pub use adjust::{Adjustment, PreparedAdjustment};
pub use camera_raw::CameraRaw;
pub use filter::{Filter, Halo};
pub use generate::{Gradient, GradientFill, GradientShape};
