//! Display conversion: the viewport presents in sRGB (the color space of a
//! default canvas, which the browser then maps to the screen), so pixels of
//! documents in another working space are converted on their way to the
//! screen. The document and its composite cache are not affected.
//!
//! The conversion is integer arithmetic on lookup tables, so the WebGPU
//! presenter (`engine-gpu`'s `present.wgsl`) reproduces it exactly:
//! un-premultiply, decode to 16-bit linear light, a fixed-point matrix to
//! linear sRGB, clip, encode, re-premultiply.

use engine_color::ColorSpace;
use engine_color::spaces::Conversion;
use std::sync::OnceLock;

/// Fractional bits of [`DisplayTransform::matrix`].
pub const MATRIX_SHIFT: u32 = 12;

/// Working space → sRGB for 8-bit premultiplied pixels.
pub struct DisplayTransform {
    /// Encoded 8-bit value → linear light (0..=65535).
    pub decode: [u16; 256],
    /// Linear working RGB → linear sRGB, with `MATRIX_SHIFT` fractional
    /// bits. Rows sum below 3, so a product never overflows `i32`.
    pub matrix: [[i32; 3]; 3],
    /// Linear light (0..=65535) → sRGB-encoded 8-bit value.
    pub encode: Box<[u8; 65536]>,
}

impl DisplayTransform {
    /// The transform for documents in `space`; `None` for sRGB, which is
    /// presented as it is.
    pub fn for_space(space: ColorSpace) -> Option<&'static DisplayTransform> {
        static TABLES: [OnceLock<DisplayTransform>; 4] = [
            OnceLock::new(),
            OnceLock::new(),
            OnceLock::new(),
            OnceLock::new(),
        ];
        let i = match space {
            ColorSpace::Srgb => return None,
            ColorSpace::DisplayP3 => 0,
            ColorSpace::AdobeRgb => 1,
            ColorSpace::Rec2020 => 2,
            ColorSpace::LinearSrgb => 3,
        };
        Some(TABLES[i].get_or_init(|| DisplayTransform::new(space)))
    }

    fn new(space: ColorSpace) -> Self {
        let mut decode = [0u16; 256];
        for (i, d) in decode.iter_mut().enumerate() {
            *d = (space.decode(i as f32 / 255.0).clamp(0.0, 1.0) * 65535.0).round() as u16;
        }
        let m = Conversion::new(space, ColorSpace::Srgb).matrix();
        let mut matrix = [[0i32; 3]; 3];
        for (row, src) in matrix.iter_mut().zip(m) {
            for (v, c) in row.iter_mut().zip(src) {
                *v = (c * (1 << MATRIX_SHIFT) as f32).round() as i32;
            }
        }
        let mut encode: Box<[u8; 65536]> = vec![0u8; 65536]
            .into_boxed_slice()
            .try_into()
            .unwrap_or_else(|_| unreachable!("the length is 65536"));
        for (i, e) in encode.iter_mut().enumerate() {
            *e = (ColorSpace::Srgb.encode(i as f32 / 65535.0) * 255.0).round() as u8;
        }
        DisplayTransform {
            decode,
            matrix,
            encode,
        }
    }

    /// Converts one premultiplied RGBA8 pixel. Colors outside sRGB are
    /// clipped (on screen only).
    #[inline]
    pub fn apply(&self, p: [u8; 4]) -> [u8; 4] {
        let a = p[3] as u32;
        if a == 0 {
            return p;
        }
        let straight = |v: u8| {
            if a == 255 {
                v as usize
            } else {
                ((v as u32 * 255 + a / 2) / a).min(255) as usize
            }
        };
        let lin = [
            self.decode[straight(p[0])] as i32,
            self.decode[straight(p[1])] as i32,
            self.decode[straight(p[2])] as i32,
        ];
        let mut out = [0, 0, 0, p[3]];
        for (o, m) in out.iter_mut().zip(&self.matrix) {
            let v = (m[0] * lin[0] + m[1] * lin[1] + m[2] * lin[2] + (1 << (MATRIX_SHIFT - 1)))
                >> MATRIX_SHIFT;
            let e = self.encode[v.clamp(0, 65535) as usize] as u32;
            *o = if a == 255 { e } else { (e * a + 127) / 255 } as u8;
        }
        out
    }
}

/// Grid points per axis of a [`ViewLut`].
pub const VIEW_LUT_SIZE: usize = 33;

/// A per-pixel view transform applied before the display conversion:
/// Duotone inks and the soft proof of Proof Colors, with the gamut warning.
/// A 33³ grid over 8-bit working-space RGB, interpolated trilinearly in
/// integer arithmetic that the WebGPU presenter reproduces exactly.
pub struct ViewLut {
    /// Per grid point (red fastest, then green, then blue): RGB as 16-bit
    /// encoded working-space values, and a flag (65535: out of gamut).
    pub data: Vec<[u16; 4]>,
    /// Color shown for out-of-gamut pixels (8-bit working-space RGB).
    pub warning: [u8; 3],
}

impl ViewLut {
    /// The grid points (encoded RGB in 0–1), red fastest, then green, then
    /// blue: the order of [`ViewLut::from_samples`].
    pub fn grid() -> Vec<[f32; 3]> {
        let n = VIEW_LUT_SIZE;
        let step = 1.0 / (n - 1) as f32;
        let mut out = Vec::with_capacity(n * n * n);
        for b in 0..n {
            for g in 0..n {
                for r in 0..n {
                    out.push([r as f32 * step, g as f32 * step, b as f32 * step]);
                }
            }
        }
        out
    }

    /// A transform from its values at the [`ViewLut::grid`] points:
    /// encoded RGB and whether the point is out of gamut.
    pub fn from_samples(warning: [u8; 3], samples: &[([f32; 3], bool)]) -> ViewLut {
        debug_assert_eq!(samples.len(), VIEW_LUT_SIZE.pow(3));
        let q = |v: f32| (v.clamp(0.0, 1.0) * 65535.0).round() as u16;
        let data = samples
            .iter()
            .map(|(c, out)| [q(c[0]), q(c[1]), q(c[2]), if *out { 65535 } else { 0 }])
            .collect();
        ViewLut { data, warning }
    }

    /// Samples `f` (encoded RGB in 0–1 → encoded RGB, out of gamut) at the
    /// grid points.
    pub fn build(warning: [u8; 3], f: impl Fn([f32; 3]) -> ([f32; 3], bool)) -> ViewLut {
        let samples: Vec<_> = Self::grid().into_iter().map(f).collect();
        Self::from_samples(warning, &samples)
    }

    fn at(&self, r: u32, g: u32, b: u32) -> [u32; 4] {
        let n = VIEW_LUT_SIZE as u32;
        self.data[((b * n + g) * n + r) as usize].map(u32::from)
    }

    /// Transforms one premultiplied RGBA8 pixel.
    #[inline]
    pub fn apply(&self, p: [u8; 4]) -> [u8; 4] {
        let a = p[3] as u32;
        if a == 0 {
            return p;
        }
        let s = |v: u8| {
            if a == 255 {
                v as u32
            } else {
                ((v as u32 * 255 + a / 2) / a).min(255)
            }
        };
        let last = VIEW_LUT_SIZE as u32 - 1;
        let pos = [s(p[0]), s(p[1]), s(p[2])].map(|v| v * last);
        let i0 = pos.map(|v| v / 255);
        let f = pos.map(|v| v % 255);
        let i1 = i0.map(|v| (v + 1).min(last));
        let lerp = |x: [u32; 4], y: [u32; 4], t: u32| -> [u32; 4] {
            std::array::from_fn(|k| (x[k] * (255 - t) + y[k] * t + 127) / 255)
        };
        let c00 = lerp(
            self.at(i0[0], i0[1], i0[2]),
            self.at(i1[0], i0[1], i0[2]),
            f[0],
        );
        let c10 = lerp(
            self.at(i0[0], i1[1], i0[2]),
            self.at(i1[0], i1[1], i0[2]),
            f[0],
        );
        let c01 = lerp(
            self.at(i0[0], i0[1], i1[2]),
            self.at(i1[0], i0[1], i1[2]),
            f[0],
        );
        let c11 = lerp(
            self.at(i0[0], i1[1], i1[2]),
            self.at(i1[0], i1[1], i1[2]),
            f[0],
        );
        let c0 = lerp(c00, c10, f[1]);
        let c1 = lerp(c01, c11, f[1]);
        let c = lerp(c0, c1, f[2]);
        let e: [u32; 3] = if c[3] >= 32768 {
            self.warning.map(u32::from)
        } else {
            [0, 1, 2].map(|k| (c[k] * 255 + 32767) / 65535)
        };
        let pm = |v: u32| if a == 255 { v } else { (v * a + 127) / 255 } as u8;
        [pm(e[0]), pm(e[1]), pm(e[2]), p[3]]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn view_luts_interpolate_and_flag() {
        // The identity reproduces every 8-bit color.
        let id = ViewLut::build([128, 128, 128], |c| (c, false));
        for v in 0..=255u8 {
            assert_eq!(id.apply([v, 255 - v, v / 2, 255]), [v, 255 - v, v / 2, 255]);
        }
        assert_eq!(id.apply([0, 0, 0, 0]), [0, 0, 0, 0]);
        assert_eq!(id.apply([64, 32, 16, 128]), [64, 32, 16, 128]);
        // Grid points are exact; between them, linear interpolation.
        let inv = ViewLut::build([0; 3], |c| (c.map(|v| 1.0 - v), false));
        assert_eq!(inv.apply([0, 255, 128, 255]), [255, 0, 127, 255]);
        // Out-of-gamut regions show the warning color.
        let warn = ViewLut::build([10, 20, 30], |c| (c, c[0] > 0.5));
        assert_eq!(warn.apply([255, 0, 0, 255]), [10, 20, 30, 255]);
        assert_eq!(warn.apply([0, 0, 0, 255]), [0, 0, 0, 255]);
    }

    #[test]
    fn srgb_is_presented_unchanged() {
        assert!(DisplayTransform::for_space(ColorSpace::Srgb).is_none());
    }

    #[test]
    fn display_conversion_matches_the_color_math() {
        for space in [
            ColorSpace::DisplayP3,
            ColorSpace::AdobeRgb,
            ColorSpace::Rec2020,
            ColorSpace::LinearSrgb,
        ] {
            let t = DisplayTransform::for_space(space).expect("transform");
            let conv = Conversion::new(space, ColorSpace::Srgb);
            let mut worst = 0i32;
            for r in (0..=255).step_by(15) {
                for g in (0..=255).step_by(15) {
                    for b in (0..=255).step_by(15) {
                        let got = t.apply([r as u8, g as u8, b as u8, 255]);
                        let want =
                            conv.convert([r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0]);
                        for k in 0..3 {
                            let w = (want[k] * 255.0).round() as i32;
                            worst = worst.max((got[k] as i32 - w).abs());
                        }
                        assert_eq!(got[3], 255);
                    }
                }
            }
            // 16-bit linear light and a 12-bit matrix: at most one step.
            assert!(worst <= 1, "{space:?}: off by {worst}");
            // White stays white, black stays black, transparent stays so.
            assert_eq!(t.apply([255, 255, 255, 255]), [255, 255, 255, 255]);
            assert_eq!(t.apply([0, 0, 0, 255]), [0, 0, 0, 255]);
            assert_eq!(t.apply([0, 0, 0, 0]), [0, 0, 0, 0]);
            // Premultiplied input keeps its alpha.
            let p = t.apply([60, 30, 10, 128]);
            assert_eq!(p[3], 128);
            assert!(p[0] <= 128 && p[1] <= 128 && p[2] <= 128);
        }
    }
}
