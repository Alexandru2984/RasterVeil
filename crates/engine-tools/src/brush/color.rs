//! Color dynamics: per-dab or per-stroke variation of the paint color.

use engine_core::rng::SplitMix64;
use serde::{Deserialize, Serialize};

fn yes() -> bool {
    true
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ColorDynamics {
    /// Vary every dab; otherwise one color per stroke.
    #[serde(default = "yes")]
    pub per_tip: bool,
    /// Random mix towards the background color, `0–1`.
    #[serde(default)]
    pub fg_bg_jitter: f32,
    /// Pen pressure mixes from the background (light) to the foreground
    /// (full) color.
    #[serde(default)]
    pub fg_bg_pressure: bool,
    /// Random hue shift, as a fraction of half the hue circle, `0–1`.
    #[serde(default)]
    pub hue_jitter: f32,
    /// Random saturation change, `0–1`.
    #[serde(default)]
    pub saturation_jitter: f32,
    /// Random brightness change, `0–1`.
    #[serde(default)]
    pub brightness_jitter: f32,
    /// Saturation shift: −1 grays the color, 1 saturates it fully.
    #[serde(default)]
    pub purity: f32,
}

impl ColorDynamics {
    pub fn is_valid(&self) -> bool {
        [
            self.fg_bg_jitter,
            self.hue_jitter,
            self.saturation_jitter,
            self.brightness_jitter,
        ]
        .iter()
        .all(|v| (0.0..=1.0).contains(v))
            && (-1.0..=1.0).contains(&self.purity)
    }

    /// The color of one dab (or stroke). Draws from `rng` in a fixed order.
    pub fn color(
        &self,
        fg: [f32; 3],
        bg: [f32; 3],
        pressure: f32,
        rng: &mut SplitMix64,
    ) -> [f32; 3] {
        let mut mix = self.fg_bg_jitter * rng.next_f32();
        if self.fg_bg_pressure {
            mix = mix.max(1.0 - pressure.clamp(0.0, 1.0));
        }
        let c = [0, 1, 2].map(|k| fg[k] + (bg[k] - fg[k]) * mix);
        let [mut h, mut s, mut v] = rgb_to_hsv(c);
        h += (rng.next_f32() - 0.5) * self.hue_jitter;
        s += (rng.next_f32() - 0.5) * 2.0 * self.saturation_jitter;
        v += (rng.next_f32() - 0.5) * 2.0 * self.brightness_jitter;
        s = s.clamp(0.0, 1.0);
        s = if self.purity < 0.0 {
            s * (1.0 + self.purity)
        } else {
            s + (1.0 - s) * self.purity
        };
        hsv_to_rgb([h.rem_euclid(1.0), s, v.clamp(0.0, 1.0)])
    }
}

/// `[hue 0–1, saturation, value]`.
pub fn rgb_to_hsv(c: [f32; 3]) -> [f32; 3] {
    let max = c[0].max(c[1]).max(c[2]);
    let min = c[0].min(c[1]).min(c[2]);
    let d = max - min;
    let h = if d <= 0.0 {
        0.0
    } else if max == c[0] {
        ((c[1] - c[2]) / d).rem_euclid(6.0) / 6.0
    } else if max == c[1] {
        ((c[2] - c[0]) / d + 2.0) / 6.0
    } else {
        ((c[0] - c[1]) / d + 4.0) / 6.0
    };
    let s = if max <= 0.0 { 0.0 } else { d / max };
    [h, s, max]
}

pub fn hsv_to_rgb([h, s, v]: [f32; 3]) -> [f32; 3] {
    let f = |n: f32| {
        let k = (n + h * 6.0).rem_euclid(6.0);
        v - v * s * k.min(4.0 - k).clamp(0.0, 1.0)
    };
    [f(5.0), f(3.0), f(1.0)]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn none() -> ColorDynamics {
        ColorDynamics {
            per_tip: true,
            fg_bg_jitter: 0.0,
            fg_bg_pressure: false,
            hue_jitter: 0.0,
            saturation_jitter: 0.0,
            brightness_jitter: 0.0,
            purity: 0.0,
        }
    }

    fn close(a: [f32; 3], b: [f32; 3]) -> bool {
        (0..3).all(|k| (a[k] - b[k]).abs() < 1e-4)
    }

    #[test]
    fn hsv_round_trips() {
        for c in [
            [1.0, 0.0, 0.0],
            [0.2, 0.6, 0.4],
            [0.9, 0.9, 0.1],
            [0.3, 0.3, 0.3],
            [0.1, 0.2, 0.9],
        ] {
            assert!(close(hsv_to_rgb(rgb_to_hsv(c)), c), "{c:?}");
        }
        assert!(close(rgb_to_hsv([0.0, 1.0, 0.0]), [1.0 / 3.0, 1.0, 1.0]));
    }

    #[test]
    fn no_dynamics_keep_the_color() {
        let mut rng = SplitMix64::new(3);
        let c = none().color([0.2, 0.6, 0.4], [1.0; 3], 0.3, &mut rng);
        assert!(close(c, [0.2, 0.6, 0.4]));
    }

    #[test]
    fn pressure_and_jitter_vary_the_color() {
        let mut rng = SplitMix64::new(3);
        let d = ColorDynamics {
            fg_bg_pressure: true,
            ..none()
        };
        assert!(close(
            d.color([0.0; 3], [1.0; 3], 0.25, &mut rng),
            [0.75; 3]
        ));
        let gray = ColorDynamics {
            purity: -1.0,
            ..none()
        };
        let g = gray.color([1.0, 0.0, 0.0], [1.0; 3], 1.0, &mut rng);
        assert!(close(g, [1.0; 3]));
        let hue = ColorDynamics {
            hue_jitter: 1.0,
            ..none()
        };
        let hues: Vec<f32> = (0..50)
            .map(|_| rgb_to_hsv(hue.color([1.0, 0.0, 0.0], [1.0; 3], 1.0, &mut rng))[0])
            .collect();
        assert!(hues.iter().any(|&h| h > 0.1 && h < 0.9));
        assert!(
            !ColorDynamics {
                purity: 2.0,
                ..none()
            }
            .is_valid()
        );
    }
}
