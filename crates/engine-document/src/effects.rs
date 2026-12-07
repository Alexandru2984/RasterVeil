//! Non-destructive layer effect definitions (rendered by `engine-render`).

use engine_core::blend::BlendMode;
use engine_filters::generate::{Gradient, GradientShape};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum StrokePosition {
    #[default]
    Outside,
    Inside,
    Center,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "kebab-case")]
pub enum LayerEffect {
    DropShadow {
        enabled: bool,
        color: [f32; 3],
        opacity: f32,
        blend_mode: BlendMode,
        angle: f32,
        distance: f32,
        spread: f32,
        size: f32,
    },
    InnerShadow {
        enabled: bool,
        color: [f32; 3],
        opacity: f32,
        blend_mode: BlendMode,
        angle: f32,
        distance: f32,
        choke: f32,
        size: f32,
    },
    OuterGlow {
        enabled: bool,
        color: [f32; 3],
        opacity: f32,
        blend_mode: BlendMode,
        spread: f32,
        size: f32,
    },
    InnerGlow {
        enabled: bool,
        color: [f32; 3],
        opacity: f32,
        blend_mode: BlendMode,
        choke: f32,
        size: f32,
    },
    Stroke {
        enabled: bool,
        color: [f32; 3],
        opacity: f32,
        blend_mode: BlendMode,
        size: f32,
        position: StrokePosition,
    },
    ColorOverlay {
        enabled: bool,
        color: [f32; 3],
        opacity: f32,
        blend_mode: BlendMode,
    },
    GradientOverlay {
        enabled: bool,
        gradient: Gradient,
        shape: GradientShape,
        angle: f32,
        opacity: f32,
        blend_mode: BlendMode,
        reverse: bool,
    },
    BevelEmboss {
        enabled: bool,
        depth: f32,
        size: f32,
        angle: f32,
        altitude: f32,
        highlight_color: [f32; 3],
        highlight_opacity: f32,
        shadow_color: [f32; 3],
        shadow_opacity: f32,
    },
    Satin {
        enabled: bool,
        color: [f32; 3],
        opacity: f32,
        blend_mode: BlendMode,
        angle: f32,
        distance: f32,
        size: f32,
        invert: bool,
    },
}

impl LayerEffect {
    pub fn enabled(&self) -> bool {
        match self {
            LayerEffect::DropShadow { enabled, .. }
            | LayerEffect::InnerShadow { enabled, .. }
            | LayerEffect::OuterGlow { enabled, .. }
            | LayerEffect::InnerGlow { enabled, .. }
            | LayerEffect::Stroke { enabled, .. }
            | LayerEffect::ColorOverlay { enabled, .. }
            | LayerEffect::GradientOverlay { enabled, .. }
            | LayerEffect::BevelEmboss { enabled, .. }
            | LayerEffect::Satin { enabled, .. } => *enabled,
        }
    }

    /// Maximum distance (pixels) the effect can extend beyond the layer content.
    pub fn extent(&self) -> i32 {
        let e = match self {
            LayerEffect::DropShadow {
                distance,
                size,
                spread,
                ..
            } => distance.abs() + size * (1.0 + spread) + 2.0,
            LayerEffect::OuterGlow { size, spread, .. } => size * (1.0 + spread) + 2.0,
            LayerEffect::Stroke { size, position, .. } => match position {
                StrokePosition::Inside => 0.0,
                _ => *size + 1.0,
            },
            LayerEffect::Satin { distance, size, .. } => distance.abs() + size,
            LayerEffect::BevelEmboss { size, .. } => *size,
            LayerEffect::InnerShadow { distance, size, .. } => distance.abs() + size,
            LayerEffect::InnerGlow { size, .. } => *size,
            _ => 0.0,
        };
        if e.is_finite() {
            e.clamp(0.0, 2000.0).ceil() as i32
        } else {
            0
        }
    }

    /// Scales pixel-based sizes (used when resampling the image).
    pub fn scale(&mut self, k: f32) {
        if !(k.is_finite() && k > 0.0) {
            return;
        }
        match self {
            LayerEffect::DropShadow { distance, size, .. }
            | LayerEffect::InnerShadow { distance, size, .. }
            | LayerEffect::Satin { distance, size, .. } => {
                *distance *= k;
                *size *= k;
            }
            LayerEffect::OuterGlow { size, .. }
            | LayerEffect::InnerGlow { size, .. }
            | LayerEffect::Stroke { size, .. }
            | LayerEffect::BevelEmboss { size, .. } => *size *= k,
            LayerEffect::ColorOverlay { .. } | LayerEffect::GradientOverlay { .. } => {}
        }
    }

    pub fn name(&self) -> &'static str {
        match self {
            LayerEffect::DropShadow { .. } => "Drop Shadow",
            LayerEffect::InnerShadow { .. } => "Inner Shadow",
            LayerEffect::OuterGlow { .. } => "Outer Glow",
            LayerEffect::InnerGlow { .. } => "Inner Glow",
            LayerEffect::Stroke { .. } => "Stroke",
            LayerEffect::ColorOverlay { .. } => "Color Overlay",
            LayerEffect::GradientOverlay { .. } => "Gradient Overlay",
            LayerEffect::BevelEmboss { .. } => "Bevel & Emboss",
            LayerEffect::Satin { .. } => "Satin",
        }
    }
}
