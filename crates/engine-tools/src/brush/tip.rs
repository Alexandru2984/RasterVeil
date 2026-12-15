//! Brush tip shapes: the computed elliptical tip with hardness, and sampled
//! tips (grayscale images, as defined with Define Brush Preset or imported
//! from ABR files).

use engine_core::error::{EngineError, EngineResult};
use engine_core::geom::IRect;

/// Largest side of a sampled tip (Photoshop's limit).
pub const MAX_TIP_SIDE: u32 = 5000;

/// A grayscale brush tip: 255 paints fully, 0 not at all. Keeps
/// box-filtered half-size levels so that small dabs of a large tip do not
/// alias.
#[derive(Debug)]
pub struct SampledTip {
    levels: Vec<Level>,
}

#[derive(Debug)]
struct Level {
    w: usize,
    h: usize,
    data: Vec<u8>,
}

impl Level {
    #[inline]
    fn at(&self, x: isize, y: isize) -> f32 {
        if x < 0 || y < 0 || x as usize >= self.w || y as usize >= self.h {
            0.0
        } else {
            self.data[y as usize * self.w + x as usize] as f32
        }
    }
}

impl SampledTip {
    pub fn new(width: u32, height: u32, coverage: Vec<u8>) -> EngineResult<SampledTip> {
        if width == 0
            || height == 0
            || width > MAX_TIP_SIDE
            || height > MAX_TIP_SIDE
            || coverage.len() != width as usize * height as usize
        {
            return Err(EngineError::InvalidParameter("invalid brush tip".into()));
        }
        let mut levels = vec![Level {
            w: width as usize,
            h: height as usize,
            data: coverage,
        }];
        loop {
            let l = &levels[levels.len() - 1];
            if l.w == 1 && l.h == 1 {
                break;
            }
            let (w, h) = (l.w.div_ceil(2), l.h.div_ceil(2));
            let mut data = vec![0u8; w * h];
            for y in 0..h {
                for x in 0..w {
                    let mut s = 0u32;
                    for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                        let (sx, sy) = (2 * x + dx, 2 * y + dy);
                        if sx < l.w && sy < l.h {
                            s += l.data[sy * l.w + sx] as u32;
                        }
                    }
                    // Pixels past an odd edge count as empty, so the level
                    // keeps the tip's footprint.
                    data[y * w + x] = ((s + 2) / 4) as u8;
                }
            }
            levels.push(Level { w, h, data });
        }
        Ok(SampledTip { levels })
    }

    pub fn width(&self) -> u32 {
        self.levels[0].w as u32
    }

    pub fn height(&self) -> u32 {
        self.levels[0].h as u32
    }

    /// Memory held, in bytes.
    pub fn bytes(&self) -> usize {
        self.levels.iter().map(|l| l.data.len()).sum()
    }

    /// Bilinear coverage at `(tx, ty)` in full-size tip pixels (origin at
    /// the top-left corner) for a dab drawn with `texel` tip pixels per
    /// canvas pixel.
    fn sample(&self, tx: f64, ty: f64, texel: f64) -> f32 {
        let lv = (texel.max(1.0).log2().floor() as usize).min(self.levels.len() - 1);
        let l = &self.levels[lv];
        let f = (1u64 << lv) as f64;
        let x = tx / f - 0.5;
        let y = ty / f - 0.5;
        let (x0, y0) = (x.floor(), y.floor());
        let (fx, fy) = ((x - x0) as f32, (y - y0) as f32);
        let (xi, yi) = (x0 as isize, y0 as isize);
        let top = l.at(xi, yi) + (l.at(xi + 1, yi) - l.at(xi, yi)) * fx;
        let bottom = l.at(xi, yi + 1) + (l.at(xi + 1, yi + 1) - l.at(xi, yi + 1)) * fx;
        (top + (bottom - top) * fy) / 255.0
    }
}

/// One placed dab.
#[derive(Clone, Debug)]
pub(crate) struct Dab {
    pub x: f64,
    pub y: f64,
    pub diameter: f32,
    /// Degrees, counterclockwise on screen.
    pub angle: f32,
    pub roundness: f32,
    pub flip_x: bool,
    pub flip_y: bool,
    pub flow: f32,
    pub opacity: f32,
    /// Straight color of this dab (color dynamics applied per tip).
    pub color: Option<[f32; 3]>,
    /// Texture depth of this dab (texture applied per tip).
    pub depth: f32,
}

/// How dabs of one tip are drawn.
#[derive(Clone, Copy)]
pub(crate) struct TipShape<'a> {
    pub hardness: f32,
    pub sampled: Option<&'a SampledTip>,
    /// Pencil: every pixel is either painted or not.
    pub aliased: bool,
}

impl TipShape<'_> {
    /// Canvas pixels per tip pixel of a sampled tip.
    fn scale(t: &SampledTip, dab: &Dab) -> f64 {
        dab.diameter as f64 / t.width().max(t.height()) as f64
    }

    /// Pixels the dab can touch.
    pub fn rect(&self, dab: &Dab) -> IRect {
        let r = match self.sampled {
            None => dab.diameter as f64 / 2.0,
            Some(t) => {
                let (w, h) = (t.width() as f64, t.height() as f64);
                (w * w + h * h).sqrt() / 2.0 * Self::scale(t, dab)
            }
        } + 1.0;
        IRect::from_ltrb(
            (dab.x - r).floor() as i32,
            (dab.y - r).floor() as i32,
            (dab.x + r).ceil() as i32,
            (dab.y + r).ceil() as i32,
        )
    }

    /// Coverage of the dab at pixel center `(px, py)`.
    pub fn coverage(&self, dab: &Dab, px: f64, py: f64) -> f32 {
        let (s, c) = (dab.angle as f64).to_radians().sin_cos();
        let dx = px - dab.x;
        let dy = py - dab.y;
        // Tip axes: `u` along the angle (counterclockwise with y down),
        // `v` across it, stretched by the roundness.
        let roundness = dab.roundness.max(0.01) as f64;
        let mut u = dx * c - dy * s;
        let mut v = (dx * s + dy * c) / roundness;
        if dab.flip_x {
            u = -u;
        }
        if dab.flip_y {
            v = -v;
        }
        let cov = match self.sampled {
            None => self.computed(dab, u, v),
            Some(t) => {
                let scale = Self::scale(t, dab);
                let tx = u / scale + t.width() as f64 / 2.0;
                let ty = v / scale + t.height() as f64 / 2.0;
                t.sample(tx, ty, 1.0 / (scale * roundness))
            }
        };
        if self.aliased {
            if cov >= 0.5 { 1.0 } else { 0.0 }
        } else {
            cov
        }
    }

    fn computed(&self, dab: &Dab, u: f64, v: f64) -> f32 {
        let r = dab.diameter as f64 / 2.0;
        let d = (u * u + v * v).sqrt();
        if self.aliased {
            // At least the pixel holding the center.
            return if d <= r.max(0.5) { 1.0 } else { 0.0 };
        }
        if r < 0.75 {
            // Tiny brushes: approximate area coverage.
            return (1.0 - (d / 0.75)).clamp(0.0, 1.0) as f32 * (r / 0.75).min(1.0) as f32;
        }
        let edge = (r - d + 0.5).clamp(0.0, 1.0) as f32;
        if edge <= 0.0 {
            return 0.0;
        }
        let h = self.hardness.clamp(0.0, 1.0) as f64;
        let inner = r * h;
        let soft = if d <= inner {
            1.0
        } else {
            let t = ((d - inner) / (r - inner).max(1e-6)).clamp(0.0, 1.0);
            1.0 - t * t * (3.0 - 2.0 * t)
        };
        soft as f32 * edge
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dab(d: f32) -> Dab {
        Dab {
            x: 50.0,
            y: 50.0,
            diameter: d,
            angle: 0.0,
            roundness: 1.0,
            flip_x: false,
            flip_y: false,
            flow: 1.0,
            opacity: 1.0,
            color: None,
            depth: 1.0,
        }
    }

    /// A 4×2 tip whose left half paints.
    fn half_tip() -> SampledTip {
        SampledTip::new(4, 2, vec![255, 255, 0, 0, 255, 255, 0, 0]).expect("tip")
    }

    #[test]
    fn sampled_tip_scales_to_the_diameter() {
        let t = half_tip();
        let shape = TipShape {
            hardness: 1.0,
            sampled: Some(&t),
            aliased: false,
        };
        // 40 px across: the tip covers x 30..70, y 40..60; its left half paints.
        let d = dab(40.0);
        assert!(shape.coverage(&d, 35.0, 50.0) > 0.99);
        assert!(shape.coverage(&d, 65.0, 50.0) < 0.01);
        assert!(shape.coverage(&d, 35.0, 30.0) < 0.01);
        let r = shape.rect(&d);
        assert!(r.x <= 27 && r.right() >= 73);
    }

    #[test]
    fn angle_is_counterclockwise_and_flip_mirrors() {
        let t = half_tip();
        let shape = TipShape {
            hardness: 1.0,
            sampled: Some(&t),
            aliased: false,
        };
        // Rotated 90° counterclockwise, the painted left half faces down.
        let d = Dab {
            angle: 90.0,
            ..dab(40.0)
        };
        assert!(shape.coverage(&d, 50.0, 65.0) > 0.99);
        assert!(shape.coverage(&d, 50.0, 35.0) < 0.01);
        let f = Dab {
            flip_x: true,
            ..dab(40.0)
        };
        assert!(shape.coverage(&f, 65.0, 50.0) > 0.99);
    }

    #[test]
    fn levels_keep_small_dabs_smooth() {
        // A one-pixel checkerboard averages to half coverage when drawn small.
        let n = 64usize;
        let data = (0..n * n)
            .map(|i| {
                if (i % n + i / n).is_multiple_of(2) {
                    255
                } else {
                    0
                }
            })
            .collect();
        let t = SampledTip::new(n as u32, n as u32, data).expect("tip");
        let shape = TipShape {
            hardness: 1.0,
            sampled: Some(&t),
            aliased: false,
        };
        let c = shape.coverage(&dab(8.0), 50.5, 50.5);
        assert!((c - 0.5).abs() < 0.05, "{c}");
    }

    #[test]
    fn aliased_coverage_is_binary() {
        let shape = TipShape {
            hardness: 0.0,
            sampled: None,
            aliased: true,
        };
        let d = dab(10.0);
        assert_eq!(shape.coverage(&d, 50.5, 50.5), 1.0);
        assert_eq!(shape.coverage(&d, 54.5, 50.5), 1.0);
        assert_eq!(shape.coverage(&d, 55.6, 50.5), 0.0);
    }

    #[test]
    fn invalid_tips_are_rejected() {
        assert!(SampledTip::new(0, 1, vec![]).is_err());
        assert!(SampledTip::new(2, 2, vec![0; 3]).is_err());
        assert!(SampledTip::new(MAX_TIP_SIDE + 1, 1, vec![0; 5001]).is_err());
    }
}
