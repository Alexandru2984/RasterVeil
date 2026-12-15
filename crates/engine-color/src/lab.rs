//! CIE L*a*b* (1976) relative to the D65 white of the RGB working spaces.
//!
//! The built-in spaces all have a D65 white, so their colors convert to Lab
//! without chromatic adaptation. ICC Lab uses a D50 white; values here are
//! for statistics and color transfer inside one document, not for exchange.

use crate::spaces::ColorSpace;

/// D65 white, Y = 1.
const WHITE: [f32; 3] = [0.950_47, 1.0, 1.088_83];
const EPS: f32 = 216.0 / 24_389.0;
const KAPPA: f32 = 24_389.0 / 27.0;

/// Converts between a working space's encoded RGB and Lab.
#[derive(Clone, Copy, Debug)]
pub struct LabConverter {
    space: ColorSpace,
    to_xyz: [[f32; 3]; 3],
    from_xyz: [[f32; 3]; 3],
}

fn f(t: f32) -> f32 {
    if t > EPS {
        t.cbrt()
    } else {
        (KAPPA * t + 16.0) / 116.0
    }
}

fn f_inv(t: f32) -> f32 {
    let t3 = t * t * t;
    if t3 > EPS {
        t3
    } else {
        (116.0 * t - 16.0) / KAPPA
    }
}

fn mul(m: &[[f32; 3]; 3], v: [f32; 3]) -> [f32; 3] {
    [0, 1, 2].map(|i| m[i][0] * v[0] + m[i][1] * v[1] + m[i][2] * v[2])
}

impl LabConverter {
    pub fn new(space: ColorSpace) -> Self {
        let m = space.primaries().to_xyz;
        let det = m[0][0] * (m[1][1] * m[2][2] - m[1][2] * m[2][1])
            - m[0][1] * (m[1][0] * m[2][2] - m[1][2] * m[2][0])
            + m[0][2] * (m[1][0] * m[2][1] - m[1][1] * m[2][0]);
        let c = |a: usize, b: usize, c: usize, d: usize| m[a][b] * m[c][d];
        let inv = [
            [
                c(1, 1, 2, 2) - c(1, 2, 2, 1),
                c(0, 2, 2, 1) - c(0, 1, 2, 2),
                c(0, 1, 1, 2) - c(0, 2, 1, 1),
            ],
            [
                c(1, 2, 2, 0) - c(1, 0, 2, 2),
                c(0, 0, 2, 2) - c(0, 2, 2, 0),
                c(0, 2, 1, 0) - c(0, 0, 1, 2),
            ],
            [
                c(1, 0, 2, 1) - c(1, 1, 2, 0),
                c(0, 1, 2, 0) - c(0, 0, 2, 1),
                c(0, 0, 1, 1) - c(0, 1, 1, 0),
            ],
        ];
        LabConverter {
            space,
            to_xyz: m.map(|r| r.map(|v| v as f32)),
            from_xyz: inv.map(|r| r.map(|v| (v / det) as f32)),
        }
    }

    /// Lab of an encoded RGB color (L in 0–100).
    pub fn to_lab(&self, rgb: [f32; 3]) -> [f32; 3] {
        let lin = rgb.map(|v| self.space.decode(v.clamp(0.0, 1.0)));
        let xyz = mul(&self.to_xyz, lin);
        let [fx, fy, fz] = [0, 1, 2].map(|i| f(xyz[i] / WHITE[i]));
        [116.0 * fy - 16.0, 500.0 * (fx - fy), 200.0 * (fy - fz)]
    }

    /// Encoded RGB of a Lab color, clipped to the gamut.
    pub fn from_lab(&self, lab: [f32; 3]) -> [f32; 3] {
        let fy = (lab[0] + 16.0) / 116.0;
        let fx = fy + lab[1] / 500.0;
        let fz = fy - lab[2] / 200.0;
        let xyz = [f_inv(fx) * WHITE[0], f_inv(fy), f_inv(fz) * WHITE[2]];
        mul(&self.from_xyz, xyz).map(|v| self.space.encode(v.clamp(0.0, 1.0)).clamp(0.0, 1.0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn white_gray_and_primaries() {
        let c = LabConverter::new(ColorSpace::Srgb);
        let w = c.to_lab([1.0; 3]);
        assert!((w[0] - 100.0).abs() < 0.05 && w[1].abs() < 0.05 && w[2].abs() < 0.05);
        let g = c.to_lab([0.5; 3]);
        assert!((g[0] - 53.39).abs() < 0.1, "{g:?}");
        // sRGB red, D65: L 53.24, a 80.09, b 67.20.
        let r = c.to_lab([1.0, 0.0, 0.0]);
        assert!(
            (r[0] - 53.24).abs() < 0.1 && (r[1] - 80.09).abs() < 0.2 && (r[2] - 67.2).abs() < 0.2,
            "{r:?}"
        );
    }

    #[test]
    fn round_trips_in_every_space() {
        for s in [
            ColorSpace::Srgb,
            ColorSpace::DisplayP3,
            ColorSpace::AdobeRgb,
            ColorSpace::Rec2020,
            ColorSpace::LinearSrgb,
        ] {
            let c = LabConverter::new(s);
            for rgb in [
                [0.2, 0.5, 0.8],
                [0.9, 0.1, 0.3],
                [0.0, 0.0, 0.0],
                [0.7, 0.7, 0.7],
            ] {
                let back = c.from_lab(c.to_lab(rgb));
                for k in 0..3 {
                    assert!((back[k] - rgb[k]).abs() < 1e-3, "{s:?} {rgb:?} {back:?}");
                }
            }
        }
    }
}
