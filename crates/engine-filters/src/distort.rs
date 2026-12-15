//! Geometric distortions defined by explicit inverse mappings.
//!
//! Each distortion maps an output pixel center to a source position; the
//! source is sampled bilinearly. Distortions whose displacement is bounded
//! (twirl, pinch, lens correction with known scale) still read the whole
//! region they operate on, so they are executed as global operations.

use crate::blur::sample_bilinear;
use engine_core::buffer::ImageBuf;
use engine_core::error::EngineResult;
use engine_core::geom::IRect;
use engine_core::par::for_each_row;
use serde::{Deserialize, Serialize};
use std::f32::consts::{FRAC_PI_4, TAU};

fn remap(
    input: &ImageBuf,
    out: IRect,
    f: impl Fn(f32, f32) -> Option<(f32, f32)>,
) -> EngineResult<ImageBuf> {
    let mut dst = ImageBuf::new(out)?;
    for y in out.y..out.bottom() {
        for x in out.x..out.right() {
            let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
            match f(px, py) {
                Some((sx, sy)) => {
                    let inside = input.rect.contains(sx.floor() as i32, sy.floor() as i32);
                    dst.set(
                        x,
                        y,
                        if inside {
                            sample_bilinear(input, sx, sy)
                        } else {
                            [0.0; 4]
                        },
                    );
                }
                None => dst.set(x, y, input.get(x, y)),
            }
        }
    }
    Ok(dst)
}

/// Twirl around `center`: rotation angle decreases linearly to zero at `radius`.
pub fn twirl(
    input: &ImageBuf,
    center: [f32; 2],
    radius: f32,
    angle_deg: f32,
    out: IRect,
) -> EngineResult<ImageBuf> {
    let a = angle_deg.to_radians();
    let r = radius.max(1.0);
    remap(input, out, |x, y| {
        let dx = x - center[0];
        let dy = y - center[1];
        let d = (dx * dx + dy * dy).sqrt();
        if d >= r {
            return None;
        }
        let t = (1.0 - d / r).powi(2) * a;
        let (s, c) = t.sin_cos();
        Some((center[0] + dx * c - dy * s, center[1] + dx * s + dy * c))
    })
}

/// Pinch (`amount > 0`) or bloat (`amount < 0`) inside `radius`.
pub fn pinch(
    input: &ImageBuf,
    center: [f32; 2],
    radius: f32,
    amount: f32,
    out: IRect,
) -> EngineResult<ImageBuf> {
    let r = radius.max(1.0);
    let amt = amount.clamp(-1.0, 1.0);
    remap(input, out, |x, y| {
        let dx = x - center[0];
        let dy = y - center[1];
        let d = (dx * dx + dy * dy).sqrt();
        if d >= r || d < 1e-6 {
            return None;
        }
        // GIMP-style pinch: factor = sin(π/2·n)^(−amount), n = normalized radius.
        let n = d / r;
        let k = (std::f32::consts::FRAC_PI_2 * n).sin().max(1e-4).powf(-amt);
        Some((center[0] + dx * k, center[1] + dy * k))
    })
}

/// Radial lens distortion correction around the region center:
/// `r_src = r·(1 + k1·r² + k2·r⁴)` with `r` normalized to the half-diagonal.
pub fn lens_correction(
    input: &ImageBuf,
    k1: f32,
    k2: f32,
    scale: f32,
    out: IRect,
) -> EngineResult<ImageBuf> {
    let c = [
        input.rect.x as f32 + input.width() as f32 / 2.0,
        input.rect.y as f32 + input.height() as f32 / 2.0,
    ];
    let norm = ((input.width() as f32 / 2.0).powi(2) + (input.height() as f32 / 2.0).powi(2))
        .sqrt()
        .max(1.0);
    let s = scale.clamp(0.25, 4.0);
    remap(input, out, |x, y| {
        let dx = (x - c[0]) / norm / s;
        let dy = (y - c[1]) / norm / s;
        let r2 = dx * dx + dy * dy;
        let f = 1.0 + k1 * r2 + k2 * r2 * r2;
        Some((c[0] + dx * f * norm, c[1] + dy * f * norm))
    })
}

/// Sine wave displacement.
pub fn wave(
    input: &ImageBuf,
    amplitude: f32,
    wavelength: f32,
    horizontal: bool,
    out: IRect,
) -> EngineResult<ImageBuf> {
    let wl = wavelength.max(1.0);
    remap(input, out, |x, y| {
        if horizontal {
            Some((x + amplitude * (std::f32::consts::TAU * y / wl).sin(), y))
        } else {
            Some((x, y + amplitude * (std::f32::consts::TAU * x / wl).sin()))
        }
    })
}

/// Rectangular → polar coordinates around the region center.
pub fn polar(input: &ImageBuf, out: IRect) -> EngineResult<ImageBuf> {
    let (w, h) = (input.width() as f32, input.height() as f32);
    let c = [input.rect.x as f32 + w / 2.0, input.rect.y as f32 + h / 2.0];
    let rmax = w.min(h) / 2.0;
    remap(input, out, |x, y| {
        let dx = x - c[0];
        let dy = y - c[1];
        let ang = dy.atan2(dx).rem_euclid(std::f32::consts::TAU) / std::f32::consts::TAU;
        let r = (dx * dx + dy * dy).sqrt() / rmax;
        Some((
            input.rect.x as f32 + ang * w,
            input.rect.y as f32 + r.min(0.9999) * h,
        ))
    })
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum RippleSize {
    Small,
    #[default]
    Medium,
    Large,
}

impl RippleSize {
    fn wavelength(self) -> f32 {
        match self {
            RippleSize::Small => 10.0,
            RippleSize::Medium => 20.0,
            RippleSize::Large => 40.0,
        }
    }
}

/// Largest displacement of Ripple at `amount` (−9.99…9.99).
pub fn ripple_reach(amount: f32, size: RippleSize) -> f32 {
    amount.abs() * size.wavelength() / 8.0
}

/// Ripple: small, slightly irregular waves in both directions, in
/// document coordinates (so it can run in chunks with a halo).
pub fn ripple(
    input: &ImageBuf,
    amount: f32,
    size: RippleSize,
    out: IRect,
) -> EngineResult<ImageBuf> {
    let wl = size.wavelength();
    let a = amount * wl / 8.0;
    let k = TAU / wl;
    remap(input, out, |x, y| {
        let dx = a * (k * y + 0.5 * (k * x / 3.7).sin()).sin();
        let dy = a * (k * x + 0.5 * (k * y / 3.3).sin()).sin();
        Some((x + dx, y + dy))
    })
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum EdgeMode {
    /// Pixels shifted out come back on the other side.
    #[default]
    Wrap,
    /// Edge pixels fill in.
    Repeat,
    /// Transparent.
    Transparent,
}

/// Maps a column outside `lo..lo+len` back in, or `None` for transparent.
fn edge(i: i32, lo: i32, len: i32, mode: EdgeMode) -> Option<i32> {
    if (lo..lo + len).contains(&i) {
        return Some(i);
    }
    match mode {
        EdgeMode::Wrap => Some(lo + (i - lo).rem_euclid(len)),
        EdgeMode::Repeat => Some(i.clamp(lo, lo + len - 1)),
        EdgeMode::Transparent => None,
    }
}

/// Catmull-Rom spline through values evenly spaced over 0…1.
fn spline(points: &[f32], t: f32) -> f32 {
    let n = points.len();
    if n == 1 {
        return points[0];
    }
    let u = t.clamp(0.0, 1.0) * (n - 1) as f32;
    let i = (u.floor() as usize).min(n - 2);
    let f = u - i as f32;
    let p = |j: isize| points[j.clamp(0, n as isize - 1) as usize];
    let (p0, p1, p2, p3) = (
        p(i as isize - 1),
        p(i as isize),
        p(i as isize + 1),
        p(i as isize + 2),
    );
    0.5 * (2.0 * p1
        + (p2 - p0) * f
        + (2.0 * p0 - 5.0 * p1 + 4.0 * p2 - p3) * f * f
        + (3.0 * p1 - p0 - 3.0 * p2 + p3) * f * f * f)
}

/// Shear: each row shifts sideways by a curve through `offsets` (fractions
/// of the width, evenly spaced from the top to the bottom of the region).
pub fn shear(
    input: &ImageBuf,
    offsets: &[f32],
    mode: EdgeMode,
    out: IRect,
) -> EngineResult<ImageBuf> {
    let f = input.rect;
    let mut dst = ImageBuf::new(out)?;
    if f.is_empty() || offsets.is_empty() {
        return Ok(dst);
    }
    for_each_row(&mut dst, |y, row| {
        let t = (y as f32 + 0.5 - f.y as f32) / f.h as f32;
        let shift = spline(offsets, t) * f.w as f32;
        for (n, o) in row.chunks_exact_mut(4).enumerate() {
            let sx = out.x as f32 + n as f32 + 0.5 - shift - 0.5;
            let x0 = sx.floor();
            let k = sx - x0;
            let fetch = |i: i32| edge(i, f.x, f.w, mode).map_or([0.0; 4], |i| input.get(i, y));
            let (a, b) = (fetch(x0 as i32), fetch(x0 as i32 + 1));
            for c in 0..4 {
                o[c] = a[c] + (b[c] - a[c]) * k;
            }
        }
    });
    Ok(dst)
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SpherizeMode {
    #[default]
    Normal,
    Horizontal,
    Vertical,
}

/// Spherize: wraps the region's inscribed ellipse around a sphere (or, in
/// one direction only, a cylinder). `amount` −1…1; negative pinches.
pub fn spherize(
    input: &ImageBuf,
    amount: f32,
    mode: SpherizeMode,
    out: IRect,
) -> EngineResult<ImageBuf> {
    let f = input.rect;
    let (rx, ry) = (f.w as f32 / 2.0, f.h as f32 / 2.0);
    let c = [f.x as f32 + rx, f.y as f32 + ry];
    let a = 0.9 * amount.clamp(-1.0, 1.0);
    let scale = |r: f32| 1.0 - a * (1.0 - r) * (1.0 - r);
    remap(input, out, |x, y| {
        let (u, v) = ((x - c[0]) / rx, (y - c[1]) / ry);
        let (su, sv) = match mode {
            SpherizeMode::Normal => {
                let r = (u * u + v * v).sqrt();
                if r >= 1.0 {
                    return None;
                }
                (u * scale(r), v * scale(r))
            }
            SpherizeMode::Horizontal => {
                if u.abs() >= 1.0 {
                    return None;
                }
                (u * scale(u.abs()), v)
            }
            SpherizeMode::Vertical => {
                if v.abs() >= 1.0 {
                    return None;
                }
                (u, v * scale(v.abs()))
            }
        };
        Some((c[0] + su * rx, c[1] + sv * ry))
    })
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ZigZagStyle {
    AroundCenter,
    OutFromCenter,
    #[default]
    PondRipples,
}

/// ZigZag: concentric ripples around the region center that fade out at
/// its inscribed circle. `amount` −1…1; `ridges` 1–20.
pub fn zigzag(
    input: &ImageBuf,
    amount: f32,
    ridges: u32,
    style: ZigZagStyle,
    out: IRect,
) -> EngineResult<ImageBuf> {
    let f = input.rect;
    let c = [f.x as f32 + f.w as f32 / 2.0, f.y as f32 + f.h as f32 / 2.0];
    let r = (f.w.min(f.h) as f32 / 2.0).max(1.0);
    let n = ridges.clamp(1, 20) as f32;
    let k = TAU * n / r;
    let a = amount.clamp(-1.0, 1.0);
    let amp = a * r / (2.0 * n);
    remap(input, out, |x, y| {
        let (dx, dy) = (x - c[0], y - c[1]);
        let d = (dx * dx + dy * dy).sqrt();
        if d >= r || d < 1e-6 {
            return None;
        }
        let fade = 1.0 - d / r;
        let theta = dy.atan2(dx);
        let (sd, st) = match style {
            ZigZagStyle::OutFromCenter => (d + amp * (k * d).sin() * fade, theta),
            ZigZagStyle::AroundCenter => (d, theta + a * FRAC_PI_4 * (k * d).sin() * fade),
            ZigZagStyle::PondRipples => (
                d + amp * (k * d).sin() * fade,
                theta + a * FRAC_PI_4 * 0.25 * (k * d).cos() * fade,
            ),
        };
        let (s, co) = st.sin_cos();
        Some((c[0] + sd * co, c[1] + sd * s))
    })
}

/// Offset: shifts the region by whole pixels; what moves out comes back
/// on the other side, repeats the edge or leaves transparency.
pub fn offset(
    input: &ImageBuf,
    dx: i32,
    dy: i32,
    mode: EdgeMode,
    out: IRect,
) -> EngineResult<ImageBuf> {
    let f = input.rect;
    let mut dst = ImageBuf::new(out)?;
    if f.is_empty() {
        return Ok(dst);
    }
    for_each_row(&mut dst, |y, row| {
        let Some(sy) = edge(y - dy, f.y, f.h, mode) else {
            return;
        };
        for (n, o) in row.chunks_exact_mut(4).enumerate() {
            if let Some(sx) = edge(out.x + n as i32 - dx, f.x, f.w, mode) {
                o.copy_from_slice(&input.get(sx, sy));
            }
        }
    });
    Ok(dst)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gradient(r: IRect) -> ImageBuf {
        let mut b = ImageBuf::new(r).expect("alloc");
        for y in r.y..r.bottom() {
            for x in r.x..r.right() {
                b.set(
                    x,
                    y,
                    [x as f32 / r.w as f32, y as f32 / r.h as f32, 0.0, 1.0],
                );
            }
        }
        b
    }

    #[test]
    fn zero_amount_distortions_are_identity() {
        let r = IRect::new(0, 0, 20, 20);
        let g = gradient(r);
        for out in [
            twirl(&g, [10.0, 10.0], 8.0, 0.0, r).expect("ok"),
            lens_correction(&g, 0.0, 0.0, 1.0, r).expect("ok"),
            wave(&g, 0.0, 10.0, true, r).expect("ok"),
        ] {
            for (a, b) in out.data.iter().zip(g.data.iter()) {
                assert!((a - b).abs() < 1e-4);
            }
        }
    }

    #[test]
    fn new_distortions_are_identity_at_zero() {
        let r = IRect::new(0, 0, 24, 18);
        let g = gradient(r);
        for out in [
            ripple(&g, 0.0, RippleSize::Large, r).expect("ok"),
            shear(&g, &[0.0, 0.0, 0.0], EdgeMode::Wrap, r).expect("ok"),
            spherize(&g, 0.0, SpherizeMode::Normal, r).expect("ok"),
            zigzag(&g, 0.0, 5, ZigZagStyle::PondRipples, r).expect("ok"),
            offset(&g, 0, 0, EdgeMode::Transparent, r).expect("ok"),
        ] {
            for (a, b) in out.data.iter().zip(g.data.iter()) {
                assert!((a - b).abs() < 1e-4);
            }
        }
    }

    #[test]
    fn offset_wraps_repeats_or_clears() {
        let r = IRect::new(0, 0, 10, 6);
        let g = gradient(r);
        let w = offset(&g, 3, -2, EdgeMode::Wrap, r).expect("ok");
        assert_eq!(w.get(3, 0), g.get(0, 2));
        assert_eq!(w.get(1, 5), g.get(8, 1));
        let p = offset(&g, 3, 0, EdgeMode::Repeat, r).expect("ok");
        assert_eq!(p.get(1, 2), g.get(0, 2));
        let t = offset(&g, 3, 0, EdgeMode::Transparent, r).expect("ok");
        assert_eq!(t.get(1, 2), [0.0; 4]);
        assert_eq!(t.get(9, 2), g.get(6, 2));
    }

    #[test]
    fn shear_follows_the_curve() {
        let r = IRect::new(0, 0, 20, 10);
        let g = gradient(r);
        // A constant offset of a quarter of the width, wrapped.
        let s = shear(&g, &[0.25, 0.25], EdgeMode::Wrap, r).expect("ok");
        assert_eq!(s.get(5, 3), g.get(0, 3));
        assert_eq!(s.get(2, 3), g.get(17, 3));
        assert!((spline(&[0.0, 1.0, 0.0], 0.5) - 1.0).abs() < 1e-6);
    }

    #[test]
    fn spherize_magnifies_the_middle() {
        let r = IRect::new(0, 0, 41, 41);
        let g = gradient(r);
        let s = spherize(&g, 1.0, SpherizeMode::Normal, r).expect("ok");
        // Near the center, a pixel shows a point closer to the center.
        let (a, b) = (s.get(25, 20)[0], g.get(25, 20)[0]);
        let mid = g.get(20, 20)[0];
        assert!((a - mid).abs() < (b - mid).abs());
        // Outside the ellipse nothing changes.
        assert_eq!(s.get(1, 1), g.get(1, 1));
    }

    #[test]
    fn twirl_outside_radius_unchanged() {
        let r = IRect::new(0, 0, 30, 30);
        let g = gradient(r);
        let out = twirl(&g, [15.0, 15.0], 5.0, 90.0, r).expect("ok");
        assert_eq!(out.get(1, 1), g.get(1, 1));
        assert_ne!(out.get(15, 12), g.get(15, 12));
    }
}
