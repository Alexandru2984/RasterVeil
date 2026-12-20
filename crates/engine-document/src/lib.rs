//! Document and layer model with transactional, structurally shared history.
//!
//! All mutations go through [`Document`] methods inside a transaction
//! ([`Document::begin`]/[`Document::commit`] or [`Document::transact`]). A
//! committed transaction becomes one undo step.

pub mod channels;
pub mod comps;
pub mod dirty;
pub mod document;
pub mod effects;
pub mod history;
pub mod layer;
pub mod mode;
pub mod paths;
pub mod selection;
pub mod timeline;

pub use channels::AlphaChannel;
pub use comps::{CompLayer, LayerComp};
pub use dirty::DirtyRegion;
pub use document::{DocMetadata, Document, Guide, validate_dimensions};
pub use effects::LayerEffect;
pub use layer::{FillContent, Layer, LayerKind, LayerMask, Locks, RasterContent};
pub use mode::ImageMode;
pub use paths::{DocPath, PathOp, VectorMask, VectorPath};
pub use selection::Selection;
pub use timeline::{AnimationFrame, FrameLayerState, Timeline};
