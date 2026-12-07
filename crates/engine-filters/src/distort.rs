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
    fn twirl_outside_radius_unchanged() {
        let r = IRect::new(0, 0, 30, 30);
        let g = gradient(r);
        let out = twirl(&g, [15.0, 15.0], 5.0, 90.0, r).expect("ok");
        assert_eq!(out.get(1, 1), g.get(1, 1));
        assert_ne!(out.get(15, 12), g.get(15, 12));
    }
}
