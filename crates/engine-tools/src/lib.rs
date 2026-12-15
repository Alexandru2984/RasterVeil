//! Editing operations for RasterVeil.
//!
//! Every operation runs inside a document transaction so it is a single
//! undo step, validates its parameters, respects layer locks and the active
//! selection, and reports the modified region through the document's dirty
//! tracking.

pub mod apply;
pub mod brush;
pub mod calc;
pub mod canvas;
pub mod channels;
pub mod content_aware;
pub mod fill;
pub mod layers;
pub mod liquify;
pub mod mode;
pub mod refine;
pub mod region;
pub mod retouch;
pub mod select;
pub mod tonal;
pub mod transform;
pub mod vector;
