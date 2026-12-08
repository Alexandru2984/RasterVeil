//! Layered interchange formats.
//!
//! * [`psd`]: Adobe Photoshop documents. Imports PSD and PSB (RGB and
//!   grayscale, 8/16/32 bits, raw, RLE and ZIP channels, groups, masks,
//!   blend modes) and exports layered 8- or 16-bit PSD with a flattened
//!   composite.
//! * [`ora`]: OpenRaster (`.ora`), the open layered format used by GIMP,
//!   Krita and MyPaint.
//!
//! Both readers treat their input as untrusted: every length is checked,
//! decompression is size-limited and image dimensions are bounded.

mod common;
pub mod ora;
mod packbits;
pub mod psd;
mod xml;
mod zip;

pub use common::{Exported, Imported, Limits};
