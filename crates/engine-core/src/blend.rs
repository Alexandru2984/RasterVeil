//! Blend modes and source-over compositing.
//!
//! Semantics follow the W3C *Compositing and Blending Level 1* model, which is
//! the documented basis for the separable and non-separable modes shared by
//! professional editors:
//!
//! ```text
//! Cs' = (1 - αb)·Cs + αb·B(Cb, Cs)          (straight colors)
//! co  = αs·Cs' + (1 - αs)·cb                (premultiplied output)
//! αo  = αs + αb·(1 - αs)
//! ```
//!
//! which in premultiplied form is
//! `co = cs·(1 − αb) + cb·(1 − αs) + αs·αb·B(Cb, Cs)`.
//!
//! Modes not defined by the W3C spec (linear burn/dodge, vivid/linear/pin
//! light, hard mix, subtract, divide, darker/lighter color, dissolve) use the
//! formulas documented in `docs/algorithms/blend-modes.md`. Exact Photoshop
//! parity is NOT claimed (see that document's compatibility notes).

use crate::pixel::luminosity;
use crate::rng::hash01;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum BlendMode {
    #[default]
    Normal,
    Dissolve,
    Darken,
    Multiply,
    ColorBurn,
    LinearBurn,
    DarkerColor,
    Lighten,
    Screen,
    ColorDodge,
    LinearDodge,
    LighterColor,
    Overlay,
    SoftLight,
    HardLight,
    VividLight,
    LinearLight,
    PinLight,
    HardMix,
    Difference,
    Exclusion,
    Subtract,
    Divide,
    Hue,
    Saturation,
    Color,
    Luminosity,
}

impl BlendMode {
    pub const ALL: [BlendMode; 27] = [
        BlendMode::Normal,
        BlendMode::Dissolve,
        BlendMode::Darken,
        BlendMode::Multiply,
        BlendMode::ColorBurn,
        BlendMode::LinearBurn,
        BlendMode::DarkerColor,
        BlendMode::Lighten,
        BlendMode::Screen,
        BlendMode::ColorDodge,
        BlendMode::LinearDodge,
        BlendMode::LighterColor,
        BlendMode::Overlay,
        BlendMode::SoftLight,
        BlendMode::HardLight,
        BlendMode::VividLight,
        BlendMode::LinearLight,
        BlendMode::PinLight,
        BlendMode::HardMix,
        BlendMode::Difference,
        BlendMode::Exclusion,
        BlendMode::Subtract,
        BlendMode::Divide,
        BlendMode::Hue,
        BlendMode::Saturation,
        BlendMode::Color,
        BlendMode::Luminosity,
    ];

    /// Stable numeric code (used by the GPU shaders and the project format).
    pub fn code(self) -> u32 {
        BlendMode::ALL.iter().position(|m| *m == self).unwrap_or(0) as u32
    }

    pub fn from_code(c: u32) -> Option<BlendMode> {
        BlendMode::ALL.get(c as usize).copied()
    }

    pub fn is_separable(self) -> bool {
        !matches!(
            self,
            BlendMode::Hue
                | BlendMode::Saturation
                | BlendMode::Color
                | BlendMode::Luminosity
                | BlendMode::DarkerColor
                | BlendMode::LighterColor
        )
    }
}

#[inline]
fn screen(b: f32, s: f32) -> f32 {
    b + s - b * s
}

#[inline]
fn color_dodge(b: f32, s: f32) -> f32 {
    if b <= 0.0 {
        0.0
    } else if s >= 1.0 {
        1.0
    } else {
        (b / (1.0 - s)).min(1.0)
    }
}

#[inline]
fn color_burn(b: f32, s: f32) -> f32 {
    if b >= 1.0 {
        1.0
    } else if s <= 0.0 {
        0.0
    } else {
        1.0 - ((1.0 - b) / s).min(1.0)
    }
}

#[inline]
fn hard_light(b: f32, s: f32) -> f32 {
    if s <= 0.5 {
        b * (2.0 * s)
    } else {
        screen(b, 2.0 * s - 1.0)
    }
}

#[inline]
fn soft_light(b: f32, s: f32) -> f32 {
    if s <= 0.5 {
        b - (1.0 - 2.0 * s) * b * (1.0 - b)
    } else {
        let d = if b <= 0.25 {
            ((16.0 * b - 12.0) * b + 4.0) * b
        } else {
            b.sqrt()
        };
        b + (2.0 * s - 1.0) * (d - b)
    }
}

#[inline]
fn vivid_light(b: f32, s: f32) -> f32 {
    if s <= 0.5 {
        color_burn(b, 2.0 * s)
    } else {
        color_dodge(b, 2.0 * (s - 0.5))
    }
}

/// Separable blend function `B(Cb, Cs)` on straight channel values.
#[inline(always)]
pub fn blend_channel(mode: BlendMode, b: f32, s: f32) -> f32 {
    let r = match mode {
        BlendMode::Normal | BlendMode::Dissolve => s,
        BlendMode::Darken => b.min(s),
        BlendMode::Multiply => b * s,
        BlendMode::ColorBurn => color_burn(b, s),
        BlendMode::LinearBurn => b + s - 1.0,
        BlendMode::Lighten => b.max(s),
        BlendMode::Screen => screen(b, s),
        BlendMode::ColorDodge => color_dodge(b, s),
        BlendMode::LinearDodge => b + s,
        BlendMode::Overlay => hard_light(s, b),
        BlendMode::SoftLight => soft_light(b, s),
        BlendMode::HardLight => hard_light(b, s),
        BlendMode::VividLight => vivid_light(b, s),
        BlendMode::LinearLight => b + 2.0 * s - 1.0,
        BlendMode::PinLight => {
            if s <= 0.5 {
                b.min(2.0 * s)
            } else {
                b.max(2.0 * s - 1.0)
            }
        }
        BlendMode::HardMix => {
            if b + s >= 1.0 {
                1.0
            } else {
                0.0
            }
        }
        BlendMode::Difference => (b - s).abs(),
        BlendMode::Exclusion => b + s - 2.0 * b * s,
        BlendMode::Subtract => b - s,
        BlendMode::Divide => {
            if s <= 0.0 {
                if b <= 0.0 { 0.0 } else { 1.0 }
            } else {
                b / s
            }
        }
        // Non-separable modes are handled in `blend_color`.
        _ => s,
    };
    r.clamp(0.0, 1.0)
}

#[inline]
fn lum3(c: [f32; 3]) -> f32 {
    luminosity(c[0], c[1], c[2])
}

#[inline]
fn clip_color(c: [f32; 3]) -> [f32; 3] {
    let l = lum3(c);
    let n = c[0].min(c[1]).min(c[2]);
    let x = c[0].max(c[1]).max(c[2]);
    let mut out = c;
    if n < 0.0 {
        let d = l - n;
        if d > 1e-9 {
            for v in out.iter_mut() {
                *v = l + (*v - l) * l / d;
            }
        }
    }
    if x > 1.0 {
        let d = x - l;
        if d > 1e-9 {
            for v in out.iter_mut() {
                *v = l + (*v - l) * (1.0 - l) / d;
            }
        }
    }
    [
        out[0].clamp(0.0, 1.0),
        out[1].clamp(0.0, 1.0),
        out[2].clamp(0.0, 1.0),
    ]
}

#[inline]
fn set_lum(c: [f32; 3], l: f32) -> [f32; 3] {
    let d = l - lum3(c);
    clip_color([c[0] + d, c[1] + d, c[2] + d])
}

#[inline]
fn sat(c: [f32; 3]) -> f32 {
    c[0].max(c[1]).max(c[2]) - c[0].min(c[1]).min(c[2])
}

#[inline]
fn set_sat(c: [f32; 3], s: f32) -> [f32; 3] {
    let mx = c[0].max(c[1]).max(c[2]);
    let mn = c[0].min(c[1]).min(c[2]);
    let range = mx - mn;
    let mut out = [0.0f32; 3];
    if range > 1e-9 {
        for i in 0..3 {
            out[i] = (c[i] - mn) * s / range;
        }
    }
    out
}

/// Full-color blend function `B(Cb, Cs)` (handles non-separable modes).
#[inline(always)]
pub fn blend_color(mode: BlendMode, cb: [f32; 3], cs: [f32; 3]) -> [f32; 3] {
    match mode {
        BlendMode::Hue => set_lum(set_sat(cs, sat(cb)), lum3(cb)),
        BlendMode::Saturation => set_lum(set_sat(cb, sat(cs)), lum3(cb)),
        BlendMode::Color => set_lum(cs, lum3(cb)),
        BlendMode::Luminosity => set_lum(cb, lum3(cs)),
        BlendMode::DarkerColor => {
            if lum3(cs) < lum3(cb) {
                cs
            } else {
                cb
            }
        }
        BlendMode::LighterColor => {
            if lum3(cs) > lum3(cb) {
                cs
            } else {
                cb
            }
        }
        _ => [
            blend_channel(mode, cb[0], cs[0]),
            blend_channel(mode, cb[1], cs[1]),
            blend_channel(mode, cb[2], cs[2]),
        ],
    }
}

/// Composites one premultiplied source pixel over a premultiplied backdrop.
/// `src` alpha must already include layer opacity and mask.
#[inline]
pub fn composite_px(mode: BlendMode, dst: [f32; 4], src: [f32; 4]) -> [f32; 4] {
    let as_ = src[3];
    if as_ <= 0.0 {
        return dst;
    }
    let ab = dst[3];
    if mode == BlendMode::Normal || mode == BlendMode::Dissolve || ab <= 0.0 {
        let k = 1.0 - as_;
        return [
            src[0] + dst[0] * k,
            src[1] + dst[1] * k,
            src[2] + dst[2] * k,
            as_ + ab * k,
        ];
    }
    let inv_ab = 1.0 / ab;
    let inv_as = 1.0 / as_;
    let cb = [
        (dst[0] * inv_ab).clamp(0.0, 1.0),
        (dst[1] * inv_ab).clamp(0.0, 1.0),
        (dst[2] * inv_ab).clamp(0.0, 1.0),
    ];
    let cs = [
        (src[0] * inv_as).clamp(0.0, 1.0),
        (src[1] * inv_as).clamp(0.0, 1.0),
        (src[2] * inv_as).clamp(0.0, 1.0),
    ];
    let bl = blend_color(mode, cb, cs);
    let k_s = 1.0 - ab;
    let k_b = 1.0 - as_;
    let k_bl = as_ * ab;
    [
        src[0] * k_s + dst[0] * k_b + k_bl * bl[0],
        src[1] * k_s + dst[1] * k_b + k_bl * bl[1],
        src[2] * k_s + dst[2] * k_b + k_bl * bl[2],
        as_ + ab * k_b,
    ]
}

/// Composites a row of premultiplied `src` pixels onto `dst`.
///
/// * `opacity` scales source alpha.
/// * `mask` (optional) scales source alpha per pixel.
/// * `(x0, y)` are the document coordinates of the first pixel; they seed the
///   Dissolve mode so the noise pattern is stable regardless of tile order.
pub fn composite_row(
    mode: BlendMode,
    dst: &mut [f32],
    src: &[f32],
    opacity: f32,
    mask: Option<&[f32]>,
    x0: i32,
    y: i32,
    seed: u64,
) {
    let n = dst.len().min(src.len()) / 4;
    if opacity <= 0.0 {
        return;
    }
    // Fast path: Normal with full opacity and no mask.
    if mode == BlendMode::Normal && mask.is_none() && opacity >= 1.0 {
        for (d, s) in dst.chunks_exact_mut(4).zip(src.chunks_exact(4)) {
            let k = 1.0 - s[3];
            if s[3] <= 0.0 {
                continue;
            }
            d[0] = s[0] + d[0] * k;
            d[1] = s[1] + d[1] * k;
            d[2] = s[2] + d[2] * k;
            d[3] = s[3] + d[3] * k;
        }
        return;
    }
    if mode != BlendMode::Dissolve {
        dispatch_row(mode, &mut dst[..n * 4], &src[..n * 4], opacity, mask);
        return;
    }
    for i in 0..n {
        let m = mask.map_or(1.0, |m| m[i]);
        let f = opacity * m;
        if f <= 0.0 {
            continue;
        }
        let o = i * 4;
        let mut s = [src[o] * f, src[o + 1] * f, src[o + 2] * f, src[o + 3] * f];
        {
            // Pixel is either fully shown (alpha 1, original color) or hidden.
            if s[3] > 0.0 && hash01(x0 + i as i32, y, seed) < s[3] {
                let a = src[o + 3];
                if a > 0.0 {
                    let inv = 1.0 / a;
                    s = [src[o] * inv, src[o + 1] * inv, src[o + 2] * inv, 1.0];
                }
            } else {
                continue;
            }
        }
        let d = [dst[o], dst[o + 1], dst[o + 2], dst[o + 3]];
        let r = composite_px(mode, d, s);
        dst[o..o + 4].copy_from_slice(&r);
    }
}

/// Per-mode dispatch: each arm instantiates [`composite_row_with`] with a
/// constant mode, so the blend function is inlined and its `match` folded
/// away instead of being evaluated for every pixel.
fn dispatch_row(mode: BlendMode, dst: &mut [f32], src: &[f32], opacity: f32, mask: Option<&[f32]>) {
    macro_rules! arms {
        ($($m:ident),* $(,)?) => {
            match mode {
                BlendMode::Normal | BlendMode::Dissolve => normal_row(dst, src, opacity, mask),
                $(BlendMode::$m => composite_row_with(dst, src, opacity, mask, |b, s| {
                    blend_color(BlendMode::$m, b, s)
                }),)*
            }
        };
    }
    arms!(
        Darken,
        Multiply,
        ColorBurn,
        LinearBurn,
        DarkerColor,
        Lighten,
        Screen,
        ColorDodge,
        LinearDodge,
        LighterColor,
        Overlay,
        SoftLight,
        HardLight,
        VividLight,
        LinearLight,
        PinLight,
        HardMix,
        Difference,
        Exclusion,
        Subtract,
        Divide,
        Hue,
        Saturation,
        Color,
        Luminosity,
    );
}

/// Source-over with opacity and mask (identical to [`composite_px`] for Normal).
fn normal_row(dst: &mut [f32], src: &[f32], opacity: f32, mask: Option<&[f32]>) {
    for (i, (d, s)) in dst.chunks_exact_mut(4).zip(src.chunks_exact(4)).enumerate() {
        let f = opacity * mask.map_or(1.0, |m| m[i]);
        let as_ = s[3] * f;
        if f <= 0.0 || as_ <= 0.0 {
            continue;
        }
        let k = 1.0 - as_;
        d[0] = s[0] * f + d[0] * k;
        d[1] = s[1] * f + d[1] * k;
        d[2] = s[2] * f + d[2] * k;
        d[3] = as_ + d[3] * k;
    }
}

/// [`composite_px`] over a row with a fixed blend function.
#[inline(always)]
fn composite_row_with(
    dst: &mut [f32],
    src: &[f32],
    opacity: f32,
    mask: Option<&[f32]>,
    blend: impl Fn([f32; 3], [f32; 3]) -> [f32; 3],
) {
    for (i, (d, s)) in dst.chunks_exact_mut(4).zip(src.chunks_exact(4)).enumerate() {
        let f = opacity * mask.map_or(1.0, |m| m[i]);
        let as_ = s[3] * f;
        if f <= 0.0 || as_ <= 0.0 {
            continue;
        }
        let sp = [s[0] * f, s[1] * f, s[2] * f];
        let ab = d[3];
        let k_b = 1.0 - as_;
        if ab <= 0.0 {
            d[0] = sp[0] + d[0] * k_b;
            d[1] = sp[1] + d[1] * k_b;
            d[2] = sp[2] + d[2] * k_b;
            d[3] = as_ + ab * k_b;
            continue;
        }
        let inv_ab = 1.0 / ab;
        let inv_as = 1.0 / as_;
        let cb = [
            (d[0] * inv_ab).clamp(0.0, 1.0),
            (d[1] * inv_ab).clamp(0.0, 1.0),
            (d[2] * inv_ab).clamp(0.0, 1.0),
        ];
        let cs = [
            (sp[0] * inv_as).clamp(0.0, 1.0),
            (sp[1] * inv_as).clamp(0.0, 1.0),
            (sp[2] * inv_as).clamp(0.0, 1.0),
        ];
        let bl = blend(cb, cs);
        let k_s = 1.0 - ab;
        let k_bl = as_ * ab;
        d[0] = sp[0] * k_s + d[0] * k_b + k_bl * bl[0];
        d[1] = sp[1] * k_s + d[1] * k_b + k_bl * bl[1];
        d[2] = sp[2] * k_s + d[2] * k_b + k_bl * bl[2];
        d[3] = as_ + ab * k_b;
    }
}

/// `dst = lerp(dst, src, t)` per pixel, premultiplied (used for pass-through
/// group opacity and adjustment layer masks).
pub fn lerp_row(dst: &mut [f32], src: &[f32], opacity: f32, mask: Option<&[f32]>) {
    let n = dst.len().min(src.len()) / 4;
    for i in 0..n {
        let t = opacity * mask.map_or(1.0, |m| m[i]);
        if t <= 0.0 {
            continue;
        }
        let o = i * 4;
        for k in 0..4 {
            dst[o + k] += (src[o + k] - dst[o + k]) * t;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn approx(a: [f32; 4], b: [f32; 4], eps: f32) -> bool {
        a.iter().zip(b.iter()).all(|(x, y)| (x - y).abs() <= eps)
    }

    #[test]
    fn known_values_opaque() {
        let b = [0.25f32, 0.5, 0.75];
        let s = [0.5f32, 0.5, 0.5];
        let cases: [(BlendMode, [f32; 3]); 8] = [
            (BlendMode::Multiply, [0.125, 0.25, 0.375]),
            (BlendMode::Screen, [0.625, 0.75, 0.875]),
            (BlendMode::Darken, [0.25, 0.5, 0.5]),
            (BlendMode::Lighten, [0.5, 0.5, 0.75]),
            (BlendMode::Difference, [0.25, 0.0, 0.25]),
            (BlendMode::Exclusion, [0.5, 0.5, 0.5]),
            (BlendMode::LinearDodge, [0.75, 1.0, 1.0]),
            (BlendMode::LinearBurn, [0.0, 0.0, 0.25]),
        ];
        for (mode, expect) in cases {
            let out = composite_px(mode, [b[0], b[1], b[2], 1.0], [s[0], s[1], s[2], 1.0]);
            assert!(
                approx(out, [expect[0], expect[1], expect[2], 1.0], 1e-6),
                "{mode:?} -> {out:?}"
            );
        }
    }

    #[test]
    fn specialized_rows_match_per_pixel_reference() {
        // Deterministic premultiplied pixels covering transparent, partial and opaque alpha.
        let mut state = 0x9e37_79b9_u32;
        let mut next = move || {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            (state % 1001) as f32 / 1000.0
        };
        let n = 512;
        let mut px = || {
            let a = match (next() * 4.0) as u32 {
                0 => 0.0,
                1 => 1.0,
                _ => next(),
            };
            [next() * a, next() * a, next() * a, a]
        };
        let dst0: Vec<f32> = (0..n).flat_map(|_| px()).collect();
        let src: Vec<f32> = (0..n).flat_map(|_| px()).collect();
        let mask: Vec<f32> = (0..n)
            .map(|i| {
                if i % 7 == 0 {
                    0.0
                } else {
                    (i % 11) as f32 / 10.0
                }
            })
            .collect();
        for mode in BlendMode::ALL {
            if mode == BlendMode::Dissolve {
                continue;
            }
            for (opacity, m) in [(1.0, None), (0.6, None), (0.8, Some(&mask[..]))] {
                let mut fast = dst0.clone();
                composite_row(mode, &mut fast, &src, opacity, m, 0, 0, 1);
                let mut reference = dst0.clone();
                for i in 0..n {
                    let f = opacity * m.map_or(1.0, |m| m[i]);
                    if f <= 0.0 {
                        continue;
                    }
                    let o = i * 4;
                    let s = [src[o] * f, src[o + 1] * f, src[o + 2] * f, src[o + 3] * f];
                    let d = [
                        reference[o],
                        reference[o + 1],
                        reference[o + 2],
                        reference[o + 3],
                    ];
                    reference[o..o + 4].copy_from_slice(&composite_px(mode, d, s));
                }
                assert_eq!(fast, reference, "{mode:?} opacity {opacity}");
            }
        }
    }

    #[test]
    fn overlay_is_commuted_hard_light() {
        for b in [0.0f32, 0.2, 0.5, 0.8, 1.0] {
            for s in [0.0f32, 0.3, 0.5, 0.7, 1.0] {
                assert_eq!(
                    blend_channel(BlendMode::Overlay, b, s),
                    blend_channel(BlendMode::HardLight, s, b)
                );
            }
        }
    }

    #[test]
    fn dodge_burn_edge_cases() {
        assert_eq!(blend_channel(BlendMode::ColorDodge, 0.0, 1.0), 0.0);
        assert_eq!(blend_channel(BlendMode::ColorDodge, 0.5, 1.0), 1.0);
        assert_eq!(blend_channel(BlendMode::ColorBurn, 1.0, 0.0), 1.0);
        assert_eq!(blend_channel(BlendMode::ColorBurn, 0.5, 0.0), 0.0);
        assert_eq!(blend_channel(BlendMode::Divide, 0.0, 0.0), 0.0);
        assert_eq!(blend_channel(BlendMode::Divide, 0.3, 0.0), 1.0);
        assert!((blend_channel(BlendMode::Divide, 0.3, 0.6) - 0.5).abs() < 1e-6);
    }

    #[test]
    fn luminosity_and_color_are_complementary() {
        let cb = [0.8f32, 0.2, 0.1];
        let cs = [0.1f32, 0.4, 0.9];
        let c = blend_color(BlendMode::Color, cb, cs);
        assert!((lum3(c) - lum3(cb)).abs() < 1e-4);
        let l = blend_color(BlendMode::Luminosity, cb, cs);
        assert!((lum3(l) - lum3(cs)).abs() < 1e-4);
    }

    #[test]
    fn normal_partial_alpha() {
        // 50% red over opaque blue.
        let out = composite_px(
            BlendMode::Normal,
            [0.0, 0.0, 1.0, 1.0],
            [0.5, 0.0, 0.0, 0.5],
        );
        assert!(approx(out, [0.5, 0.0, 0.5, 1.0], 1e-6));
        // Over a transparent backdrop the source is unchanged for every mode.
        for mode in BlendMode::ALL {
            if mode == BlendMode::Dissolve {
                continue;
            }
            let out = composite_px(mode, [0.0; 4], [0.2, 0.1, 0.3, 0.4]);
            assert!(approx(out, [0.2, 0.1, 0.3, 0.4], 1e-6), "{mode:?}");
        }
    }

    #[test]
    fn dissolve_is_deterministic_and_binary() {
        let src = [0.5f32, 0.25, 0.0, 0.5].repeat(64);
        let mut d1 = vec![0.0f32; 256];
        let mut d2 = vec![0.0f32; 256];
        composite_row(BlendMode::Dissolve, &mut d1, &src, 1.0, None, 0, 0, 9);
        composite_row(BlendMode::Dissolve, &mut d2, &src, 1.0, None, 0, 0, 9);
        assert_eq!(d1, d2);
        let shown = d1.chunks_exact(4).filter(|p| p[3] == 1.0).count();
        assert!(shown > 16 && shown < 48, "{shown}");
        assert!(d1.chunks_exact(4).all(|p| p[3] == 0.0 || p[3] == 1.0));
    }

    proptest! {
        #[test]
        fn zero_opacity_is_identity(mode_i in 0usize..27, d in prop::array::uniform4(0.0f32..1.0), s in prop::array::uniform4(0.0f32..1.0)) {
            let mode = BlendMode::ALL[mode_i];
            let dst = [d[0]*d[3], d[1]*d[3], d[2]*d[3], d[3]];
            let src = [s[0]*s[3], s[1]*s[3], s[2]*s[3], s[3]];
            let mut row = dst.to_vec();
            composite_row(mode, &mut row, &src, 0.0, None, 0, 0, 1);
            prop_assert_eq!(row, dst.to_vec());
        }

        #[test]
        fn output_is_valid_premultiplied(mode_i in 0usize..27, d in prop::array::uniform4(0.0f32..=1.0), s in prop::array::uniform4(0.0f32..=1.0)) {
            let mode = BlendMode::ALL[mode_i];
            let dst = [d[0]*d[3], d[1]*d[3], d[2]*d[3], d[3]];
            let src = [s[0]*s[3], s[1]*s[3], s[2]*s[3], s[3]];
            let out = composite_px(mode, dst, src);
            prop_assert!(out[3] >= -1e-6 && out[3] <= 1.0 + 1e-6);
            for k in 0..3 {
                prop_assert!(out[k] >= -1e-5 && out[k] <= out[3] + 1e-5, "{:?} {:?}", mode, out);
            }
        }

        #[test]
        fn transparent_source_never_changes_backdrop(mode_i in 0usize..27, d in prop::array::uniform4(0.0f32..=1.0)) {
            let mode = BlendMode::ALL[mode_i];
            let dst = [d[0]*d[3], d[1]*d[3], d[2]*d[3], d[3]];
            prop_assert_eq!(composite_px(mode, dst, [0.0; 4]), dst);
        }
    }
}
