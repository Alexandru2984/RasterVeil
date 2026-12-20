//! Layered interchange formats.
//!
//! * [`psd`]: Adobe Photoshop documents. Imports PSD and PSB (RGB and
//!   grayscale, 8/16/32 bits, raw, RLE and ZIP channels, groups, masks,
//!   blend modes) and exports layered 8- or 16-bit PSD with a flattened
//!   composite.
//! * [`ora`]: OpenRaster (`.ora`), the open layered format used by GIMP,
//!   Krita and MyPaint.
//!
//! * [`abr`]: Photoshop brush files (sampled tips and brush presets).
//!
//! The readers treat their input as untrusted: every length is checked,
//! decompression is size-limited and image dimensions are bounded.

pub mod abr;
mod common;
pub mod descriptor;
pub mod ora;
mod packbits;
pub mod psd;
mod psd_artboards;
mod psd_paths;
mod psd_text;
mod xml;
mod zip;

pub use common::{Exported, Imported, Limits};
