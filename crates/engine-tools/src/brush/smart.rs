//! Color matching shared by the Background Eraser and the Color
//! Replacement tool, and the paint model of the Mixer Brush.

use engine_core::blend::{BlendMode, composite_px};
use serde::{Deserialize, Serialize};

/// Where the color to erase or replace comes from.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Sampling {
    /// Under the brush center, at every dab.
    #[default]
    Continuous,
    /// Under the brush center where the stroke starts.
    Once,
    /// The background color.
    BackgroundSwatch,
}

/// Blend mode of the Color Replacement tool.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ReplaceMode {
    Hue,
    Saturation,
    #[default]
    Color,
    Luminosity,
}

impl ReplaceMode {
    fn blend(self) -> BlendMode {
        match self {
            ReplaceMode::Hue => BlendMode::Hue,
            ReplaceMode::Saturation => BlendMode::Saturation,
            ReplaceMode::Color => BlendMode::Color,
            ReplaceMode::Luminosity => BlendMode::Luminosity,
        }
    }
}

/// How much a straight color matches `sample`: 1 up to three quarters of
/// the tolerance (largest channel difference, `0–1`), falling linearly to
/// 0 at the tolerance.
pub fn match_weight(c: [f32; 3], sample: [f32; 3], tolerance: f32) -> f32 {
    let d = (0..3)
        .map(|k| (c[k] - sample[k]).abs())
        .fold(0.0f32, f32::max);
    if tolerance <= 0.0 {
        return if d <= 0.5 / 255.0 { 1.0 } else { 0.0 };
    }
    ((tolerance - d) / (0.25 * tolerance)).clamp(0.0, 1.0)
}

/// Keeps only the weights 4-connected to `seed` through nonzero weights.
pub fn keep_contiguous(weights: &mut [f32], w: usize, h: usize, seed: (usize, usize)) {
    let mut keep = vec![false; w * h];
    let start = seed.1 * w + seed.0;
    if seed.0 < w && seed.1 < h && weights[start] > 0.0 {
        let mut stack = vec![start];
        keep[start] = true;
        while let Some(i) = stack.pop() {
            let (x, y) = (i % w, i / w);
            let mut visit = |j: usize| {
                if !keep[j] && weights[j] > 0.0 {
                    keep[j] = true;
                    stack.push(j);
                }
            };
            if x > 0 {
                visit(i - 1);
            }
            if x + 1 < w {
                visit(i + 1);
            }
            if y > 0 {
                visit(i - w);
            }
            if y + 1 < h {
                visit(i + w);
            }
        }
    }
    for (v, k) in weights.iter_mut().zip(keep) {
        if !k {
            *v = 0.0;
        }
    }
}

/// Erases a fraction `e` of a premultiplied pixel whose color is partly
/// `sample`, removing the sample's share from what remains (color
/// decontamination of edge pixels).
pub fn background_erase(p: [f32; 4], sample: [f32; 3], e: f32) -> [f32; 4] {
    let a = p[3];
    if a <= 0.0 || e <= 0.0 {
        return p;
    }
    if e >= 1.0 {
        return [0.0; 4];
    }
    let na = a * (1.0 - e);
    let mut out = [0.0, 0.0, 0.0, na];
    for k in 0..3 {
        let c = p[k] / a;
        // c = f·(1 − e) + sample·e  ⇒  f = (c − sample·e) / (1 − e)
        let f = ((c - sample[k] * e) / (1.0 - e)).clamp(0.0, 1.0);
        out[k] = f * na;
    }
    out
}

/// Replaces the hue, saturation, color or luminosity of a premultiplied
/// pixel with that of `fg` by `t`, keeping its alpha.
pub fn replace_color(p: [f32; 4], fg: [f32; 3], mode: ReplaceMode, t: f32) -> [f32; 4] {
    let a = p[3];
    if a <= 0.0 || t <= 0.0 {
        return p;
    }
    let base = [p[0] / a, p[1] / a, p[2] / a, 1.0];
    let r = composite_px(mode.blend(), base, [fg[0] * t, fg[1] * t, fg[2] * t, t]);
    [r[0] * a, r[1] * a, r[2] * a, a]
}

/// Mixer Brush paint at one pixel: the reservoir color `paint`
/// (premultiplied, already scaled by what is left in the reservoir) mixed
/// with the picked-up canvas color `pickup` (premultiplied), `mix` of the
/// brush being canvas paint where there is some.
pub fn mixer_paint(paint: [f32; 4], pickup: [f32; 4], mix: f32) -> [f32; 4] {
    let m = mix * pickup[3].min(1.0);
    let k = if pickup[3] > 0.0 { m / pickup[3] } else { 0.0 };
    [0, 1, 2, 3].map(|i| paint[i] * (1.0 - m) + pickup[i] * k)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn weights_follow_the_tolerance() {
        let s = [0.5, 0.5, 0.5];
        assert_eq!(match_weight([0.5, 0.5, 0.5], s, 0.0), 1.0);
        assert_eq!(match_weight([0.51, 0.5, 0.5], s, 0.0), 0.0);
        assert_eq!(match_weight([0.6, 0.5, 0.5], s, 0.2), 1.0);
        assert_eq!(match_weight([0.71, 0.5, 0.5], s, 0.2), 0.0);
        assert!((match_weight([0.675, 0.5, 0.5], s, 0.2) - 0.5).abs() < 1e-4);
    }

    #[test]
    fn contiguous_weights_stop_at_gaps() {
        // 5×1: match, match, gap, match, match.
        let mut w = vec![1.0, 1.0, 0.0, 1.0, 1.0];
        keep_contiguous(&mut w, 5, 1, (0, 0));
        assert_eq!(w, vec![1.0, 1.0, 0.0, 0.0, 0.0]);
        let mut none = vec![0.0, 1.0];
        keep_contiguous(&mut none, 2, 1, (0, 0));
        assert_eq!(none, vec![0.0, 0.0]);
    }

    #[test]
    fn erasing_decontaminates_edges() {
        // A pixel that is 30 % blue background over red: erasing 30 % of it
        // leaves pure red at 70 % opacity.
        let p = [0.7, 0.0, 0.3, 1.0];
        let r = background_erase(p, [0.0, 0.0, 1.0], 0.3);
        assert!((r[3] - 0.7).abs() < 1e-6);
        assert!((r[0] / r[3] - 1.0).abs() < 1e-5 && r[2].abs() < 1e-5);
        assert_eq!(background_erase(p, [0.0; 3], 1.0), [0.0; 4]);
    }

    #[test]
    fn color_replacement_keeps_luminosity_and_alpha() {
        // Mid-gray at half opacity replaced by red in Color mode.
        let p = [0.25, 0.25, 0.25, 0.5];
        let r = replace_color(p, [1.0, 0.0, 0.0], ReplaceMode::Color, 1.0);
        assert_eq!(r[3], 0.5);
        assert!(r[0] > r[1] && r[0] > r[2]);
        let lum = |c: [f32; 4]| engine_core::pixel::luminosity(c[0], c[1], c[2]) / c[3];
        assert!((lum(r) - 0.5).abs() < 0.02, "{}", lum(r));
        let same = replace_color(p, [1.0, 0.0, 0.0], ReplaceMode::Luminosity, 0.0);
        assert_eq!(same, p);
    }

    #[test]
    fn mixer_paint_mixes_with_pickup() {
        let red = [1.0, 0.0, 0.0, 1.0];
        let blue = [0.0, 0.0, 1.0, 1.0];
        assert_eq!(mixer_paint(red, [0.0; 4], 0.8), red);
        let m = mixer_paint(red, blue, 0.25);
        assert!((m[0] - 0.75).abs() < 1e-6 && (m[2] - 0.25).abs() < 1e-6 && m[3] == 1.0);
    }
}
