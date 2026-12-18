//! Warp Text: envelope deformations of a text block.
//!
//! Photoshop does not publish the curves of its warp styles. These are
//! RasterVeil's own formulas, which give comparable shapes: each one maps
//! the block's normalized coordinates (u, v in −1…1) and is the identity
//! at zero bend and distortion. The distortions taper the block before the
//! style is applied.

use engine_document::layer::{TextWarp, WarpStyle};
use std::f32::consts::PI;

/// Maps a point of a text block (`bounds` = x, y, w, h) through the warp.
pub fn warp_point(w: &TextWarp, bounds: [f32; 4], x: f32, y: f32) -> (f32, f32) {
    let [bx, by, bw, bh] = bounds;
    let (cx, cy) = (bx + bw / 2.0, by + bh / 2.0);
    let (mut hw, mut hh) = ((bw / 2.0).max(1e-3), (bh / 2.0).max(1e-3));
    let (mut px, mut py) = (x - cx, y - cy);
    if w.vertical {
        std::mem::swap(&mut px, &mut py);
        std::mem::swap(&mut hw, &mut hh);
    }
    let (u, v) = (px / hw, py / hh);
    // Distortions: one end (or edge) larger than the other.
    let fy = (1.0 + w.horizontal_distortion * u).max(0.05);
    let fx = (1.0 + w.vertical_distortion * v).max(0.05);
    px *= fx;
    py *= fy;
    let (u, v) = (px / hw, py / hh);
    let b = w.bend;
    let bump = (1.0 - u * u).max(0.0);
    // 0 at the top edge, 1 at the bottom edge.
    let t = ((v + 1.0) / 2.0).clamp(0.0, 1.0);
    let (qx, qy) = match w.style {
        WarpStyle::Arc => {
            if b.abs() < 1e-4 {
                (px, py)
            } else {
                // Lines become concentric arcs spanning `b`·180°.
                let r = 2.0 * hw / (b * PI);
                let a = px / r;
                ((r - py) * a.sin(), r - (r - py) * a.cos())
            }
        }
        WarpStyle::ArcLower => (px, py + b * hh * bump * t),
        WarpStyle::ArcUpper => (px, py - b * hh * bump * (1.0 - t)),
        WarpStyle::Arch => (px, py - b * hh * bump),
        WarpStyle::Bulge => (px, py + b * hh * bump * v),
        WarpStyle::ShellLower => (px * (1.0 + 0.25 * b * t), py + b * hh * bump * t * t),
        WarpStyle::ShellUpper => {
            let s = 1.0 - t;
            (px * (1.0 + 0.25 * b * s), py - b * hh * bump * s * s)
        }
        WarpStyle::Flag => (px, py + 0.5 * b * hh * (PI * u).sin()),
        WarpStyle::Wave => (px, py + 0.5 * b * hh * (PI * u).sin() * (1.0 - 2.0 * t)),
        WarpStyle::Fish => (px, py + b * hh * v * bump * (1.0 - 0.5 * u)),
        WarpStyle::Rise => (px, py - b * hh * (PI * u / 2.0).sin()),
        WarpStyle::Fisheye => {
            let r2 = ((u * u + v * v) / 2.0).min(1.0);
            let k = 1.0 + b * (1.0 - r2);
            (px * k, py * k)
        }
        WarpStyle::Inflate => (
            px * (1.0 + 0.5 * b * (1.0 - v * v).max(0.0)),
            py * (1.0 + 0.5 * b * bump),
        ),
        WarpStyle::Squeeze => (
            px * (1.0 - 0.5 * b * (1.0 - v * v).max(0.0)),
            py * (1.0 + 0.5 * b * bump),
        ),
        WarpStyle::Twist => {
            let r = ((u * u + v * v) / 2.0).sqrt().min(1.0);
            let a = b * PI / 2.0 * (1.0 - r);
            let (s, c) = a.sin_cos();
            (px * c - py * s, px * s + py * c)
        }
    };
    let (qx, qy) = if w.vertical { (qy, qx) } else { (qx, qy) };
    (cx + qx, cy + qy)
}

#[cfg(test)]
mod tests {
    use super::*;

    const STYLES: [WarpStyle; 15] = [
        WarpStyle::Arc,
        WarpStyle::ArcLower,
        WarpStyle::ArcUpper,
        WarpStyle::Arch,
        WarpStyle::Bulge,
        WarpStyle::ShellLower,
        WarpStyle::ShellUpper,
        WarpStyle::Flag,
        WarpStyle::Wave,
        WarpStyle::Fish,
        WarpStyle::Rise,
        WarpStyle::Fisheye,
        WarpStyle::Inflate,
        WarpStyle::Squeeze,
        WarpStyle::Twist,
    ];

    fn warp(style: WarpStyle, bend: f32) -> TextWarp {
        TextWarp {
            style,
            vertical: false,
            bend,
            horizontal_distortion: 0.0,
            vertical_distortion: 0.0,
        }
    }

    #[test]
    fn zero_bend_is_the_identity_and_bends_stay_bounded() {
        let b = [10.0, 20.0, 200.0, 60.0];
        for s in STYLES {
            for vertical in [false, true] {
                let w = TextWarp {
                    vertical,
                    ..warp(s, 0.0)
                };
                for (x, y) in [(10.0, 20.0), (110.0, 50.0), (210.0, 80.0), (37.0, 71.0)] {
                    let (a, c) = warp_point(&w, b, x, y);
                    assert!((a - x).abs() < 1e-3 && (c - y).abs() < 1e-3, "{s:?}");
                }
                // Full bend keeps points near the block.
                let w = TextWarp {
                    vertical,
                    ..warp(s, 1.0)
                };
                for (x, y) in [(10.0, 20.0), (210.0, 80.0), (110.0, 50.0)] {
                    let (a, c) = warp_point(&w, b, x, y);
                    assert!(a.is_finite() && c.is_finite());
                    assert!(
                        (a - 110.0).abs() < 400.0 && (c - 50.0).abs() < 400.0,
                        "{s:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn styles_bend_the_expected_way() {
        let b = [0.0, 0.0, 200.0, 50.0];
        // Arc: the ends drop below the middle, which keeps its place.
        let arc = warp(WarpStyle::Arc, 0.5);
        let mid = warp_point(&arc, b, 100.0, 25.0);
        let end = warp_point(&arc, b, 200.0, 25.0);
        assert!((mid.1 - 25.0).abs() < 1e-3 && end.1 > 40.0, "{end:?}");
        // Bulge: the top edge rises and the bottom edge sinks at the center.
        let bulge = warp(WarpStyle::Bulge, 0.5);
        assert!(warp_point(&bulge, b, 100.0, 0.0).1 < -5.0);
        assert!(warp_point(&bulge, b, 100.0, 50.0).1 > 55.0);
        // Fisheye grows the center outward.
        let eye = warp(WarpStyle::Fisheye, 0.5);
        assert!(warp_point(&eye, b, 150.0, 25.0).0 > 160.0);
        // Horizontal distortion makes the right end taller.
        let taper = TextWarp {
            horizontal_distortion: 0.5,
            ..warp(WarpStyle::Arch, 0.0)
        };
        assert!(warp_point(&taper, b, 200.0, 0.0).1 < warp_point(&taper, b, 0.0, 0.0).1);
    }
}
