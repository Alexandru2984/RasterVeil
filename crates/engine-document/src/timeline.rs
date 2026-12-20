//! Frame animation timeline: ordered animation frames storing per-layer
//! visibility, opacity and position, plus playback loop count.

use std::collections::BTreeMap;

use engine_core::error::{EngineError, EngineResult};
use serde::{Deserialize, Serialize};

pub const MAX_ANIMATION_FRAMES: usize = 500;
pub const MIN_FRAME_DELAY_MS: u32 = 10;
pub const MAX_FRAME_DELAY_MS: u32 = 60_000;
pub const DEFAULT_FRAME_DELAY_MS: u32 = 100;
/// Maximum layer states stored in one animation frame (file-reading bound).
pub const MAX_FRAME_LAYERS: usize = 100_000;

fn default_delay_ms() -> u32 {
    DEFAULT_FRAME_DELAY_MS
}

/// One layer's animated properties in a single frame.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FrameLayerState {
    pub visible: bool,
    pub opacity: f32,
    /// Top-left corner of the layer's content bounds; `None` for groups,
    /// fills, adjustments and empty layers.
    #[serde(default)]
    pub position: Option<(i32, i32)>,
}

/// A single frame in the frame animation timeline.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AnimationFrame {
    pub id: u32,
    /// Frame duration in milliseconds (`10..=60_000`).
    #[serde(default = "default_delay_ms")]
    pub delay_ms: u32,
    /// Layer states keyed by `LayerId::0`.
    #[serde(default)]
    pub layers: BTreeMap<u64, FrameLayerState>,
}

/// Document-level frame animation timeline.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Timeline {
    #[serde(default)]
    pub frames: Vec<AnimationFrame>,
    /// Currently selected frame id (`None` when `frames` is empty).
    #[serde(default)]
    pub active_frame: Option<u32>,
    /// 0 = loop forever; 1 = play once; N >= 2 = repeat N times.
    #[serde(default)]
    pub loop_count: u16,
}

impl Timeline {
    pub fn is_empty(&self) -> bool {
        self.frames.is_empty()
    }

    pub fn frame(&self, id: u32) -> Option<&AnimationFrame> {
        self.frames.iter().find(|f| f.id == id)
    }

    pub fn frame_mut(&mut self, id: u32) -> Option<&mut AnimationFrame> {
        self.frames.iter_mut().find(|f| f.id == id)
    }

    pub fn index_of(&self, id: u32) -> Option<usize> {
        self.frames.iter().position(|f| f.id == id)
    }
}

pub fn validate_delay(delay_ms: u32) -> EngineResult<u32> {
    if !(MIN_FRAME_DELAY_MS..=MAX_FRAME_DELAY_MS).contains(&delay_ms) {
        return Err(EngineError::InvalidParameter(format!(
            "frame delay must be between {MIN_FRAME_DELAY_MS} ms and {MAX_FRAME_DELAY_MS} ms"
        )));
    }
    Ok(delay_ms)
}
