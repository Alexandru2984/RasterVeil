//! RGB color spaces defined by primaries, white point and transfer function.
//!
//! Conversions go through CIE XYZ (D65 for all spaces defined here, D50
//! adaptation is not needed between these spaces). ICC profile parsing is a
//! separate concern; see `docs/architecture/color-management.md` for what is
//! and is not color-managed today.

use crate::transfer::*;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum ColorSpace {
    #[default]
    Srgb,
    DisplayP3,
    AdobeRgb,
    Rec2020,
    LinearSrgb,
}

#[derive(Clone, Copy, Debug)]
pub struct Primaries {
    /// RGB (linear) → XYZ matrix, row-major.
    pub to_xyz: [[f64; 3]; 3],
}

impl ColorSpace {
    pub fn label(self) -> &'static str {
        match self {
            ColorSpace::Srgb => "sRGB IEC61966-2.1",
            ColorSpace::DisplayP3 => "Display P3",
            ColorSpace::AdobeRgb => "Adobe RGB (1998)",
            ColorSpace::Rec2020 => "Rec. ITU-R BT.2020",
            ColorSpace::LinearSrgb => "Linear sRGB",
        }
    }

    pub fn primaries(self) -> Primaries {
        let to_xyz = match self {
            ColorSpace::Srgb | ColorSpace::LinearSrgb => [
                [0.412_456_4, 0.357_576_1, 0.180_437_5],
                [0.212_672_9, 0.715_152_2, 0.072_175_0],
                [0.019_333_9, 0.119_192_0, 0.950_304_1],
            ],
            ColorSpace::DisplayP3 => [
                [0.486_570_9, 0.265_667_7, 0.198_217_3],
                [0.228_974_6, 0.691_738_5, 0.079_286_9],
                [0.000_000_0, 0.045_113_4, 1.043_944_4],
            ],
            ColorSpace::AdobeRgb => [
                [0.576_669_0, 0.185_558_2, 0.188_228_6],
                [0.297_344_9, 0.627_363_6, 0.075_291_5],
                [0.027_031_4, 0.070_688_9, 0.991_337_5],
            ],
            ColorSpace::Rec2020 => [
                [0.636_958_0, 0.144_616_9, 0.168_881_0],
                [0.262_700_2, 0.677_998_1, 0.059_301_7],
                [0.000_000_0, 0.028_072_7, 1.060_985_1],
            ],
        };
        Primaries { to_xyz }
    }

    pub fn decode(self, v: f32) -> f32 {
        match self {
            ColorSpace::Srgb | ColorSpace::DisplayP3 => srgb_to_linear(v),
            ColorSpace::AdobeRgb => gamma_decode(v, 563.0 / 256.0),
            ColorSpace::Rec2020 => rec709_to_linear(v),
            ColorSpace::LinearSrgb => v,
        }
    }

    pub fn encode(self, v: f32) -> f32 {
        match self {
            ColorSpace::Srgb | ColorSpace::DisplayP3 => linear_to_srgb(v),
            ColorSpace::AdobeRgb => gamma_encode(v, 563.0 / 256.0),
            ColorSpace::Rec2020 => linear_to_rec709(v),
            ColorSpace::LinearSrgb => v,
        }
    }
}

fn mat_mul(a: &[[f64; 3]; 3], b: &[[f64; 3]; 3]) -> [[f64; 3]; 3] {
    let mut o = [[0.0; 3]; 3];
    for i in 0..3 {
        for j in 0..3 {
            o[i][j] = (0..3).map(|k| a[i][k] * b[k][j]).sum();
        }
    }
    o
}

fn mat_inv(m: &[[f64; 3]; 3]) -> [[f64; 3]; 3] {
    let det = m[0][0] * (m[1][1] * m[2][2] - m[1][2] * m[2][1])
        - m[0][1] * (m[1][0] * m[2][2] - m[1][2] * m[2][0])
        + m[0][2] * (m[1][0] * m[2][1] - m[1][1] * m[2][0]);
    let d = 1.0 / det;
    [
        [
            (m[1][1] * m[2][2] - m[1][2] * m[2][1]) * d,
            (m[0][2] * m[2][1] - m[0][1] * m[2][2]) * d,
            (m[0][1] * m[1][2] - m[0][2] * m[1][1]) * d,
        ],
        [
            (m[1][2] * m[2][0] - m[1][0] * m[2][2]) * d,
            (m[0][0] * m[2][2] - m[0][2] * m[2][0]) * d,
            (m[0][2] * m[1][0] - m[0][0] * m[1][2]) * d,
        ],
        [
            (m[1][0] * m[2][1] - m[1][1] * m[2][0]) * d,
            (m[0][1] * m[2][0] - m[0][0] * m[2][1]) * d,
            (m[0][0] * m[1][1] - m[0][1] * m[1][0]) * d,
        ],
    ]
}

/// Precomputed conversion between two RGB spaces.
#[derive(Clone, Copy, Debug)]
pub struct Conversion {
    from: ColorSpace,
    to: ColorSpace,
    m: [[f32; 3]; 3],
}

impl Conversion {
    pub fn new(from: ColorSpace, to: ColorSpace) -> Self {
        let a = from.primaries().to_xyz;
        let b = mat_inv(&to.primaries().to_xyz);
        let m64 = mat_mul(&b, &a);
        let mut m = [[0f32; 3]; 3];
        for i in 0..3 {
            for j in 0..3 {
                m[i][j] = m64[i][j] as f32;
            }
        }
        Conversion { from, to, m }
    }

    /// The matrix from linear source RGB to linear destination RGB.
    pub fn matrix(&self) -> [[f32; 3]; 3] {
        self.m
    }

    /// Converts an encoded RGB triple. Out-of-gamut results are clipped
    /// (relative colorimetric intent without black point compensation).
    pub fn convert(&self, rgb: [f32; 3]) -> [f32; 3] {
        if self.from == self.to {
            return rgb;
        }
        let l = [
            self.from.decode(rgb[0]),
            self.from.decode(rgb[1]),
            self.from.decode(rgb[2]),
        ];
        let mut o = [0f32; 3];
        for i in 0..3 {
            o[i] =
                (self.m[i][0] * l[0] + self.m[i][1] * l[1] + self.m[i][2] * l[2]).clamp(0.0, 1.0);
        }
        [
            self.to.encode(o[0]),
            self.to.encode(o[1]),
            self.to.encode(o[2]),
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn white_maps_to_white() {
        for to in [
            ColorSpace::DisplayP3,
            ColorSpace::AdobeRgb,
            ColorSpace::Rec2020,
            ColorSpace::LinearSrgb,
        ] {
            let c = Conversion::new(ColorSpace::Srgb, to).convert([1.0, 1.0, 1.0]);
            for v in c {
                assert!((v - 1.0).abs() < 2e-3, "{to:?} {c:?}");
            }
        }
    }

    #[test]
    fn srgb_red_inside_p3() {
        let c = Conversion::new(ColorSpace::Srgb, ColorSpace::DisplayP3).convert([1.0, 0.0, 0.0]);
        // Known value: sRGB red in Display P3 ≈ (0.9175, 0.2003, 0.1386).
        assert!(
            (c[0] - 0.9175).abs() < 3e-3
                && (c[1] - 0.2003).abs() < 3e-3
                && (c[2] - 0.1386).abs() < 3e-3,
            "{c:?}"
        );
        let back = Conversion::new(ColorSpace::DisplayP3, ColorSpace::Srgb).convert(c);
        assert!((back[0] - 1.0).abs() < 3e-3 && back[1] < 3e-3 && back[2] < 3e-3);
    }
}
