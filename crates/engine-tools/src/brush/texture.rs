//! Brush texture (a pattern modulating the coverage) and dual brush (a
//! second tip whose stroke is combined with the first).

use super::BrushTip;
use crate::fill::Pattern;
use serde::{Deserialize, Serialize};

fn one() -> f32 {
    1.0
}

fn one_u32() -> u32 {
    1
}

/// How the texture combines with the brush coverage. With depth 0 every
/// mode leaves the coverage unchanged.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum TextureMode {
    #[default]
    Multiply,
    Subtract,
    Darken,
    ColorBurn,
}

/// A pattern applied to the brush coverage.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BrushTexture {
    /// Key of a registered pattern.
    pub pattern: String,
    /// Pattern scale, `0.01–10`.
    #[serde(default = "one")]
    pub scale: f32,
    /// Added to the pattern's lightness, `−1–1`.
    #[serde(default)]
    pub brightness: f32,
    /// `−1–1`; 1 doubles the contrast around middle gray.
    #[serde(default)]
    pub contrast: f32,
    #[serde(default)]
    pub mode: TextureMode,
    /// How strongly the pattern shows, `0–1`.
    #[serde(default = "one")]
    pub depth: f32,
    /// Random reduction of the depth per dab, `0–1` (with `each_tip`).
    #[serde(default)]
    pub depth_jitter: f32,
    #[serde(default)]
    pub invert: bool,
    /// Texture every dab as it is placed, so flow builds up texture;
    /// otherwise the whole stroke is textured once.
    #[serde(default)]
    pub each_tip: bool,
}

impl BrushTexture {
    pub fn is_valid(&self) -> bool {
        !self.pattern.is_empty()
            && self.pattern.len() <= 256
            && (0.01..=10.0).contains(&self.scale)
            && (-1.0..=1.0).contains(&self.brightness)
            && (-1.0..=1.0).contains(&self.contrast)
            && (0.0..=1.0).contains(&self.depth)
            && (0.0..=1.0).contains(&self.depth_jitter)
    }
}

/// A brush texture with its pattern resolved.
#[derive(Clone, Debug)]
pub(crate) struct Texture {
    pub opts: BrushTexture,
    pub pattern: Pattern,
}

impl Texture {
    /// Pattern lightness at document pixel `(x, y)` after scale, brightness,
    /// contrast and invert: 1 lets paint through.
    pub fn value(&self, x: i32, y: i32) -> f32 {
        let p = &self.pattern;
        let s = self.opts.scale as f64;
        let fx = (x as f64 + 0.5) / s - 0.5;
        let fy = (y as f64 + 0.5) / s - 0.5;
        let (x0, y0) = (fx.floor(), fy.floor());
        let (tx, ty) = ((fx - x0) as f32, (fy - y0) as f32);
        let (xi, yi) = (x0 as i64, y0 as i64);
        let l = |x: i64, y: i64| {
            let px = (x - p.offset.0 as i64).rem_euclid(p.width as i64) as usize;
            let py = (y - p.offset.1 as i64).rem_euclid(p.height as i64) as usize;
            let i = (py * p.width as usize + px) * 4;
            let d = &p.data;
            let a = d[i + 3] as f32 / 255.0;
            let lum = (0.2126 * d[i] as f32 + 0.7152 * d[i + 1] as f32 + 0.0722 * d[i + 2] as f32)
                / 255.0;
            // Transparent pattern pixels count as white.
            lum * a + (1.0 - a)
        };
        let top = l(xi, yi) + (l(xi + 1, yi) - l(xi, yi)) * tx;
        let bottom = l(xi, yi + 1) + (l(xi + 1, yi + 1) - l(xi, yi + 1)) * tx;
        let mut v = top + (bottom - top) * ty;
        v += self.opts.brightness;
        v = (v - 0.5) * (1.0 + self.opts.contrast) + 0.5;
        v = v.clamp(0.0, 1.0);
        if self.opts.invert { 1.0 - v } else { v }
    }

    /// Coverage `cov` at `(x, y)` with the texture applied at `depth`.
    pub fn apply(&self, cov: f32, x: i32, y: i32, depth: f32) -> f32 {
        if cov <= 0.0 || depth <= 0.0 {
            return cov;
        }
        let m = 1.0 - depth * (1.0 - self.value(x, y));
        let r = match self.opts.mode {
            TextureMode::Multiply => cov * m,
            TextureMode::Subtract => cov - (1.0 - m),
            TextureMode::Darken => cov.min(m),
            TextureMode::ColorBurn => {
                if m <= 0.0 {
                    0.0
                } else {
                    1.0 - (1.0 - cov) / m
                }
            }
        };
        r.clamp(0.0, 1.0)
    }
}

/// How the dual brush's stroke combines with the main stroke.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum DualMode {
    #[default]
    Multiply,
    Darken,
    Overlay,
    ColorDodge,
    ColorBurn,
    LinearBurn,
    HardMix,
}

impl DualMode {
    /// Combines main coverage `a` with dual coverage `b`. Zero main
    /// coverage always stays zero.
    pub fn combine(self, a: f32, b: f32) -> f32 {
        if a <= 0.0 {
            return 0.0;
        }
        let r = match self {
            DualMode::Multiply => a * b,
            DualMode::Darken => a.min(b),
            DualMode::Overlay => {
                if a < 0.5 {
                    2.0 * a * b
                } else {
                    1.0 - 2.0 * (1.0 - a) * (1.0 - b)
                }
            }
            DualMode::ColorDodge => {
                if b >= 1.0 {
                    1.0
                } else {
                    a / (1.0 - b)
                }
            }
            DualMode::ColorBurn => {
                if b <= 0.0 {
                    0.0
                } else {
                    1.0 - (1.0 - a) / b
                }
            }
            DualMode::LinearBurn => a + b - 1.0,
            DualMode::HardMix => {
                if a + b > 1.0 {
                    1.0
                } else {
                    0.0
                }
            }
        };
        r.clamp(0.0, 1.0)
    }
}

/// A second tip painted along the stroke; the main stroke shows where the
/// two combine.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DualBrush {
    pub tip: BrushTip,
    #[serde(default)]
    pub mode: DualMode,
    /// Random offset in diameters, `0–10`.
    #[serde(default)]
    pub scatter: f32,
    /// Scatter along the stroke too.
    #[serde(default)]
    pub both_axes: bool,
    /// Dabs per spacing step, `1–16`.
    #[serde(default = "one_u32")]
    pub count: u32,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texture(mode: TextureMode) -> Texture {
        // 2×1 pattern: black, white.
        let pattern = Pattern::new(2, 1, vec![0, 0, 0, 255, 255, 255, 255, 255]).expect("pattern");
        Texture {
            opts: BrushTexture {
                pattern: "p".into(),
                scale: 1.0,
                brightness: 0.0,
                contrast: 0.0,
                mode,
                depth: 1.0,
                depth_jitter: 0.0,
                invert: false,
                each_tip: false,
            },
            pattern,
        }
    }

    #[test]
    fn texture_modulates_coverage() {
        let t = texture(TextureMode::Multiply);
        assert_eq!(t.value(0, 0), 0.0);
        assert_eq!(t.value(1, 0), 1.0);
        assert_eq!(t.value(2, 5), 0.0);
        assert_eq!(t.apply(0.8, 0, 0, 1.0), 0.0);
        assert_eq!(t.apply(0.8, 1, 0, 1.0), 0.8);
        assert!((t.apply(0.8, 0, 0, 0.5) - 0.4).abs() < 1e-6);
        assert_eq!(t.apply(0.8, 0, 0, 0.0), 0.8);
        let s = texture(TextureMode::Subtract);
        assert!((s.apply(0.8, 0, 0, 0.5) - 0.3).abs() < 1e-6);
        let d = texture(TextureMode::Darken);
        assert!((d.apply(0.8, 0, 0, 0.5) - 0.5).abs() < 1e-6);
        let mut inv = texture(TextureMode::Multiply);
        inv.opts.invert = true;
        assert_eq!(inv.apply(0.8, 0, 0, 1.0), 0.8);
        let mut big = texture(TextureMode::Multiply);
        big.opts.scale = 4.0;
        // Each pattern pixel spans four document pixels.
        assert!(big.value(1, 0) < 0.2);
        assert!(big.value(5, 0) > 0.8);
        let mut bright = texture(TextureMode::Multiply);
        bright.opts.brightness = 0.5;
        assert_eq!(bright.value(0, 0), 0.5);
    }

    #[test]
    fn dual_modes() {
        assert_eq!(DualMode::Multiply.combine(0.5, 0.5), 0.25);
        assert_eq!(DualMode::Darken.combine(0.5, 0.2), 0.2);
        assert_eq!(DualMode::LinearBurn.combine(0.5, 0.2), 0.0);
        assert_eq!(DualMode::HardMix.combine(0.7, 0.4), 1.0);
        for m in [
            DualMode::Multiply,
            DualMode::Darken,
            DualMode::Overlay,
            DualMode::ColorDodge,
            DualMode::ColorBurn,
            DualMode::LinearBurn,
            DualMode::HardMix,
        ] {
            assert_eq!(m.combine(0.0, 1.0), 0.0, "{m:?}");
            assert!((0.0..=1.0).contains(&m.combine(0.9, 0.95)));
        }
    }
}
