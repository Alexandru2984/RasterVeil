//! Procedural content generators: gradients and solid fills.

use engine_core::buffer::ImageBuf;
use engine_core::geom::Point;
use engine_core::pixel::Rgba;
use engine_core::rng::hash01;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct ColorStop {
    pub pos: f32,
    pub color: [f32; 3],
    /// Position of the 50% blend point between this stop and the next, as a
    /// fraction of the segment (0.05..0.95).
    #[serde(default = "half")]
    pub midpoint: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct OpacityStop {
    pub pos: f32,
    pub opacity: f32,
    #[serde(default = "half")]
    pub midpoint: f32,
}

fn half() -> f32 {
    0.5
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum GradientInterpolation {
    /// Interpolate encoded RGB values (classic behaviour).
    #[default]
    Perceptual,
    /// Interpolate in linear light (physically smoother mixes).
    Linear,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Gradient {
    pub color_stops: Vec<ColorStop>,
    pub opacity_stops: Vec<OpacityStop>,
    #[serde(default)]
    pub interpolation: GradientInterpolation,
}

impl Gradient {
    pub fn two_color(a: Rgba, b: Rgba) -> Self {
        Gradient {
            color_stops: vec![
                ColorStop {
                    pos: 0.0,
                    color: [a.r, a.g, a.b],
                    midpoint: 0.5,
                },
                ColorStop {
                    pos: 1.0,
                    color: [b.r, b.g, b.b],
                    midpoint: 0.5,
                },
            ],
            opacity_stops: vec![
                OpacityStop {
                    pos: 0.0,
                    opacity: a.a,
                    midpoint: 0.5,
                },
                OpacityStop {
                    pos: 1.0,
                    opacity: b.a,
                    midpoint: 0.5,
                },
            ],
            interpolation: GradientInterpolation::Perceptual,
        }
    }

    fn segment(pos: f32, stops: &[(f32, f32)]) -> (usize, f32) {
        // stops: (position, midpoint); returns (index of left stop, eased t).
        let n = stops.len();
        if pos <= stops[0].0 {
            return (0, 0.0);
        }
        if pos >= stops[n - 1].0 {
            return (n - 1, 0.0);
        }
        let mut i = 0;
        while i + 1 < n && stops[i + 1].0 < pos {
            i += 1;
        }
        let (p0, mid) = stops[i];
        let p1 = stops[i + 1].0;
        let span = (p1 - p0).max(1e-6);
        let t = ((pos - p0) / span).clamp(0.0, 1.0);
        let m = mid.clamp(0.05, 0.95);
        // Bias curve so that t == m maps to 0.5.
        let eased = t.powf((0.5f32).ln() / m.ln());
        (i, eased)
    }

    /// Straight-alpha color at position `t ∈ [0,1]`.
    pub fn eval(&self, t: f32) -> Rgba {
        let t = t.clamp(0.0, 1.0);
        let mut cs = self.color_stops.clone();
        cs.sort_by(|a, b| a.pos.total_cmp(&b.pos));
        let mut os = self.opacity_stops.clone();
        os.sort_by(|a, b| a.pos.total_cmp(&b.pos));
        let color = if cs.is_empty() {
            [0.0; 3]
        } else {
            let keys: Vec<(f32, f32)> = cs.iter().map(|s| (s.pos, s.midpoint)).collect();
            let (i, e) = Self::segment(t, &keys);
            if i + 1 >= cs.len() || e == 0.0 {
                cs[i].color
            } else {
                let (a, b) = (cs[i].color, cs[i + 1].color);
                match self.interpolation {
                    GradientInterpolation::Perceptual => [
                        a[0] + (b[0] - a[0]) * e,
                        a[1] + (b[1] - a[1]) * e,
                        a[2] + (b[2] - a[2]) * e,
                    ],
                    GradientInterpolation::Linear => {
                        let mut o = [0.0; 3];
                        for k in 0..3 {
                            let la = engine_color::srgb_to_linear(a[k]);
                            let lb = engine_color::srgb_to_linear(b[k]);
                            o[k] = engine_color::linear_to_srgb(la + (lb - la) * e);
                        }
                        o
                    }
                }
            }
        };
        let opacity = if os.is_empty() {
            1.0
        } else {
            let keys: Vec<(f32, f32)> = os.iter().map(|s| (s.pos, s.midpoint)).collect();
            let (i, e) = Self::segment(t, &keys);
            if i + 1 >= os.len() || e == 0.0 {
                os[i].opacity
            } else {
                os[i].opacity + (os[i + 1].opacity - os[i].opacity) * e
            }
        };
        Rgba::new(color[0], color[1], color[2], opacity).clamped()
    }

    /// Precomputes 1024 samples for fast per-pixel evaluation.
    pub fn table(&self) -> Vec<Rgba> {
        (0..1024).map(|i| self.eval(i as f32 / 1023.0)).collect()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum GradientShape {
    #[default]
    Linear,
    Radial,
    Angle,
    Reflected,
    Diamond,
}

/// A gradient placed in document space.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct GradientFill {
    pub gradient: Gradient,
    pub shape: GradientShape,
    pub start: Point,
    pub end: Point,
    #[serde(default)]
    pub reverse: bool,
    #[serde(default = "yes")]
    pub dither: bool,
}

fn yes() -> bool {
    true
}

impl GradientFill {
    /// Gradient parameter at document point `(x, y)` (pixel centers).
    #[inline]
    fn param(&self, x: f64, y: f64) -> f32 {
        let dx = self.end.x - self.start.x;
        let dy = self.end.y - self.start.y;
        let len2 = (dx * dx + dy * dy).max(1e-12);
        let len = len2.sqrt();
        let px = x - self.start.x;
        let py = y - self.start.y;
        let t = match self.shape {
            GradientShape::Linear => (px * dx + py * dy) / len2,
            GradientShape::Reflected => ((px * dx + py * dy) / len2).abs(),
            GradientShape::Radial => (px * px + py * py).sqrt() / len,
            GradientShape::Diamond => {
                // Distance in the rotated frame using the L∞ norm.
                let ux = dx / len;
                let uy = dy / len;
                let a = (px * ux + py * uy).abs();
                let b = (-px * uy + py * ux).abs();
                a.max(b) / len
            }
            GradientShape::Angle => {
                let base = dy.atan2(dx);
                let ang = py.atan2(px) - base;
                let a = ang.rem_euclid(std::f64::consts::TAU);
                1.0 - a / std::f64::consts::TAU
            }
        };
        let t = t.clamp(0.0, 1.0) as f32;
        if self.reverse { 1.0 - t } else { t }
    }

    /// Renders the gradient into `buf` (premultiplied), replacing its content.
    pub fn render(&self, buf: &mut ImageBuf) {
        let table = self.gradient.table();
        let r = buf.rect;
        for y in r.y..r.bottom() {
            let row = buf.row_mut(y);
            for (i, px) in row.chunks_exact_mut(4).enumerate() {
                let x = r.x + i as i32;
                let mut t = self.param(x as f64 + 0.5, y as f64 + 0.5);
                if self.dither {
                    // Triangular-distributed offset of ±1 table step hides banding.
                    let n = hash01(x, y, 0x6D) - hash01(x, y, 0x9F);
                    t = (t + n / 1023.0).clamp(0.0, 1.0);
                }
                let c = table[(t * 1023.0 + 0.5) as usize];
                px[0] = c.r * c.a;
                px[1] = c.g * c.a;
                px[2] = c.b * c.a;
                px[3] = c.a;
            }
        }
    }

    /// Evaluates the gradient color at a document point (straight alpha).
    pub fn sample(&self, x: f64, y: f64) -> Rgba {
        self.gradient.eval(self.param(x, y))
    }
}

/// Fills `buf` with a solid straight-alpha color.
pub fn render_solid(buf: &mut ImageBuf, c: Rgba) {
    buf.fill(c.premultiplied());
}

#[cfg(test)]
mod tests {
    use super::*;
    use engine_core::geom::IRect;

    #[test]
    fn linear_endpoints() {
        let g = GradientFill {
            gradient: Gradient::two_color(Rgba::BLACK, Rgba::WHITE),
            shape: GradientShape::Linear,
            start: Point::new(0.0, 0.0),
            end: Point::new(100.0, 0.0),
            reverse: false,
            dither: false,
        };
        let mut b = ImageBuf::new(IRect::new(0, 0, 100, 1)).expect("alloc");
        g.render(&mut b);
        assert!(b.get(0, 0)[0] < 0.01);
        assert!(b.get(99, 0)[0] > 0.98);
        assert!((b.get(50, 0)[0] - 0.505).abs() < 0.01);
    }

    #[test]
    fn midpoint_bias() {
        let mut g = Gradient::two_color(Rgba::BLACK, Rgba::WHITE);
        g.color_stops[0].midpoint = 0.25;
        let c = g.eval(0.25);
        assert!((c.r - 0.5).abs() < 1e-3);
    }

    #[test]
    fn radial_center_is_start_color() {
        let g = GradientFill {
            gradient: Gradient::two_color(
                Rgba::new(1.0, 0.0, 0.0, 1.0),
                Rgba::new(0.0, 0.0, 1.0, 1.0),
            ),
            shape: GradientShape::Radial,
            start: Point::new(50.0, 50.0),
            end: Point::new(100.0, 50.0),
            reverse: false,
            dither: false,
        };
        let c = g.sample(50.0, 50.0);
        assert!(c.r > 0.99 && c.b < 0.01);
        let c = g.sample(150.0, 50.0);
        assert!(c.b > 0.99);
    }
}
