//! Layer comps: named snapshots of the layers' visibility, position and
//! appearance, applied back on demand (Window ▸ Layer Comps).

use std::collections::BTreeMap;

use engine_core::blend::BlendMode;
use engine_core::error::{EngineError, EngineResult};
use serde::{Deserialize, Serialize};

use crate::effects::LayerEffect;

pub const MAX_LAYER_COMPS: usize = 500;
pub const MAX_COMP_NAME: usize = 255;
pub const MAX_COMP_COMMENT: usize = 4000;
/// Layer states one comp may hold (a file-reading bound).
pub const MAX_COMP_LAYERS: usize = 100_000;

/// One layer's state in a comp.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CompLayer {
    pub visible: bool,
    /// Top-left corner of the layer's content bounds; `None` for layers
    /// without bounded content (groups, adjustments, fills, empty layers).
    #[serde(default)]
    pub position: Option<(i32, i32)>,
    pub opacity: f32,
    pub fill_opacity: f32,
    pub blend_mode: BlendMode,
    #[serde(default)]
    pub effects: Vec<LayerEffect>,
    #[serde(default = "yes")]
    pub effects_enabled: bool,
}

fn yes() -> bool {
    true
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LayerComp {
    pub id: u32,
    pub name: String,
    #[serde(default)]
    pub comment: String,
    /// What applying the comp restores.
    pub visibility: bool,
    pub position: bool,
    pub appearance: bool,
    /// States by layer id; layers made after the comp are not in it.
    pub layers: BTreeMap<u64, CompLayer>,
}

pub fn validate_comp_name(name: &str) -> EngineResult<String> {
    let name = name.trim();
    if name.is_empty() {
        return Err(EngineError::InvalidParameter(
            "a layer comp needs a name".into(),
        ));
    }
    Ok(name.chars().take(MAX_COMP_NAME).collect())
}

pub fn validate_comp_comment(comment: &str) -> String {
    comment.chars().take(MAX_COMP_COMMENT).collect()
}
