//! Platform-independent core of the RasterVeil graphics engine.
//!
//! This crate deliberately has no dependency on browser APIs, GPU APIs or the
//! filesystem. Everything here must compile and behave identically on native
//! targets and on `wasm32-unknown-unknown`.
//!
//! Conventions used across the engine (see `docs/architecture/graphics-engine.md`):
//!
//! * Raster tiles store **straight (non-premultiplied) RGBA** in the
//!   document's bit depth.
//! * All processing happens on **premultiplied `f32` RGBA** working buffers.
//! * Channel values are in the document's *encoded* working space (sRGB-like
//!   transfer) unless an operation explicitly documents linear-light behaviour.

pub mod blend;
pub mod buffer;
pub mod error;
pub mod geom;
pub mod ids;
pub mod mask;
pub mod memory;
pub mod par;
pub mod pixel;
pub mod rng;
pub mod tile;

pub use blend::BlendMode;
pub use buffer::{ImageBuf, MaskBuf};
pub use error::{EngineError, EngineResult};
pub use geom::{Affine, IRect, Point};
pub use ids::{DocumentId, LayerId};
pub use mask::MaskGrid;
pub use pixel::{BitDepth, Rgba};
pub use tile::{TILE_SIZE, TileCoord, TileGrid};

/// Hard upper bound for any document or layer dimension, independent of the
/// configurable memory budget. Values above this are rejected before any
/// allocation is attempted.
pub const MAX_DIMENSION: u32 = 100_000;
