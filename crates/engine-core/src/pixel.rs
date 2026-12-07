//! Pixel formats and color values.

use serde::{Deserialize, Serialize};

/// Storage precision of raster channels.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum BitDepth {
    #[default]
    U8,
    U16,
    F32,
}

impl BitDepth {
    pub fn bytes_per_channel(self) -> usize {
        match self {
            BitDepth::U8 => 1,
            BitDepth::U16 => 2,
            BitDepth::F32 => 4,
        }
    }

    pub fn bits(self) -> u32 {
        match self {
            BitDepth::U8 => 8,
            BitDepth::U16 => 16,
            BitDepth::F32 => 32,
        }
    }
}

/// Straight-alpha RGBA color with channels in `[0, 1]` (encoded space).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, Default)]
pub struct Rgba {
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub a: f32,
}

impl Rgba {
    pub const TRANSPARENT: Rgba = Rgba {
        r: 0.0,
        g: 0.0,
        b: 0.0,
        a: 0.0,
    };
    pub const BLACK: Rgba = Rgba {
        r: 0.0,
        g: 0.0,
        b: 0.0,
        a: 1.0,
    };
    pub const WHITE: Rgba = Rgba {
        r: 1.0,
        g: 1.0,
        b: 1.0,
        a: 1.0,
    };

    pub const fn new(r: f32, g: f32, b: f32, a: f32) -> Self {
        Rgba { r, g, b, a }
    }

    pub fn from_u8(c: [u8; 4]) -> Self {
        Rgba::new(
            c[0] as f32 / 255.0,
            c[1] as f32 / 255.0,
            c[2] as f32 / 255.0,
            c[3] as f32 / 255.0,
        )
    }

    pub fn to_u8(self) -> [u8; 4] {
        [
            f32_to_u8(self.r),
            f32_to_u8(self.g),
            f32_to_u8(self.b),
            f32_to_u8(self.a),
        ]
    }

    /// Parses `#rgb`, `#rrggbb` or `#rrggbbaa`.
    pub fn from_hex(s: &str) -> Option<Self> {
        let h = s.trim().trim_start_matches('#');
        let parse = |i: usize| u8::from_str_radix(h.get(i..i + 2)?, 16).ok();
        match h.len() {
            3 => {
                let v: Vec<u8> = h
                    .chars()
                    .map(|c| c.to_digit(16).map(|d| (d * 17) as u8))
                    .collect::<Option<Vec<_>>>()?;
                Some(Rgba::from_u8([v[0], v[1], v[2], 255]))
            }
            6 => Some(Rgba::from_u8([parse(0)?, parse(2)?, parse(4)?, 255])),
            8 => Some(Rgba::from_u8([parse(0)?, parse(2)?, parse(4)?, parse(6)?])),
            _ => None,
        }
    }

    pub fn to_hex(self) -> String {
        let c = self.to_u8();
        format!("#{:02x}{:02x}{:02x}", c[0], c[1], c[2])
    }

    pub fn premultiplied(self) -> [f32; 4] {
        [self.r * self.a, self.g * self.a, self.b * self.a, self.a]
    }

    pub fn clamped(self) -> Self {
        Rgba::new(
            clamp01(self.r),
            clamp01(self.g),
            clamp01(self.b),
            clamp01(self.a),
        )
    }
}

#[inline]
pub fn clamp01(v: f32) -> f32 {
    if v.is_nan() { 0.0 } else { v.clamp(0.0, 1.0) }
}

#[inline]
pub fn f32_to_u8(v: f32) -> u8 {
    (clamp01(v) * 255.0 + 0.5) as u8
}

#[inline]
pub fn f32_to_u16(v: f32) -> u16 {
    (clamp01(v) * 65535.0 + 0.5) as u16
}

/// Lookup table mapping `u8` channel values to `f32` in `[0, 1]`.
pub static U8_TO_F32: [f32; 256] = {
    let mut t = [0.0f32; 256];
    let mut i = 0;
    while i < 256 {
        t[i] = i as f32 / 255.0;
        i += 1;
    }
    t
};

/// Rec. 601 luma weights used by the non-separable blend modes (W3C
/// Compositing Level 1) and by luminosity-based selections.
#[inline]
pub fn luminosity(r: f32, g: f32, b: f32) -> f32 {
    0.3 * r + 0.59 * g + 0.11 * b
}

/// Rec. 709 luma, used by histograms and grayscale conversion.
#[inline]
pub fn luma709(r: f32, g: f32, b: f32) -> f32 {
    0.2126 * r + 0.7152 * g + 0.0722 * b
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_roundtrip() {
        let c = Rgba::from_hex("#ff8000").expect("valid");
        assert_eq!(c.to_u8(), [255, 128, 0, 255]);
        assert_eq!(c.to_hex(), "#ff8000");
        assert_eq!(
            Rgba::from_hex("#fff").map(|c| c.to_u8()),
            Some([255, 255, 255, 255])
        );
        assert!(Rgba::from_hex("#ggg").is_none());
        assert!(Rgba::from_hex("12345").is_none());
    }

    #[test]
    fn u8_conversion_exact() {
        for i in 0..=255u8 {
            assert_eq!(f32_to_u8(U8_TO_F32[i as usize]), i);
        }
        assert_eq!(f32_to_u8(f32::NAN), 0);
        assert_eq!(f32_to_u8(2.0), 255);
    }
}
