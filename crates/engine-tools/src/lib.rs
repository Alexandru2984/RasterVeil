//! Editing operations for RasterVeil.
//!
//! Every operation runs inside a document transaction so it is a single
//! undo step, validates its parameters, respects layer locks and the active
//! selection, and reports the modified region through the document's dirty
//! tracking.

pub mod align;
pub mod align_layers;
pub mod apply;
pub mod artboards;
pub mod blend_layers;
pub mod brush;
pub mod calc;
pub mod canvas;
pub mod channels;
pub mod comps;
pub mod content_aware;
pub mod fill;
pub mod layers;
pub mod liquify;
pub mod mode;
pub mod paths;
pub mod perspective_warp;
pub mod puppet;
pub mod refine;
pub mod region;
pub mod retouch;
pub mod seam_carve;
pub mod select;
pub mod timeline;
pub mod tonal;
pub mod transform;
pub mod vector;
