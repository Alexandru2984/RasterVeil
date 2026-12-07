//! Tone curves: monotone cubic interpolation and lookup tables.

use serde::{Deserialize, Serialize};

/// Number of entries in tone lookup tables. 4096 keeps 16-bit documents free
/// of visible quantization while staying cheap to rebuild interactively.
pub const LUT_SIZE: usize = 4096;

/// A tone curve defined by control points in `[0,1]²`, interpolated with a
/// monotone cubic Hermite spline (Fritsch–Carlson). Monotone interpolation
/// guarantees the curve never overshoots between control points, which avoids
/// the tone reversals a natural cubic spline produces with close points.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Curve {
    pub points: Vec<[f32; 2]>,
}

impl Default for Curve {
    fn default() -> Self {
        Curve {
            points: vec![[0.0, 0.0], [1.0, 1.0]],
        }
    }
}

impl Curve {
    pub fn is_identity(&self) -> bool {
        self.points.iter().all(|p| (p[0] - p[1]).abs() < 1e-6) && self.points.len() >= 2
    }

    /// Returns sanitized points: clamped, sorted, de-duplicated by x, at least two.
    fn sanitized(&self) -> Vec<[f32; 2]> {
        let mut pts: Vec<[f32; 2]> = self
            .points
            .iter()
            .filter(|p| p[0].is_finite() && p[1].is_finite())
            .map(|p| [p[0].clamp(0.0, 1.0), p[1].clamp(0.0, 1.0)])
            .collect();
        pts.sort_by(|a, b| a[0].total_cmp(&b[0]));
        pts.dedup_by(|a, b| (a[0] - b[0]).abs() < 1e-5);
        if pts.is_empty() {
            return vec![[0.0, 0.0], [1.0, 1.0]];
        }
        if pts.len() == 1 {
            let y = pts[0][1];
            return vec![[0.0, y], [1.0, y]];
        }
        pts
    }

    /// Builds a lookup table with `LUT_SIZE` entries.
    pub fn lut(&self) -> Vec<f32> {
        let pts = self.sanitized();
        let n = pts.len();
        let xs: Vec<f32> = pts.iter().map(|p| p[0]).collect();
        let ys: Vec<f32> = pts.iter().map(|p| p[1]).collect();
        // Secant slopes.
        let mut d = vec![0f32; n - 1];
        for i in 0..n - 1 {
            d[i] = (ys[i + 1] - ys[i]) / (xs[i + 1] - xs[i]);
        }
        // Initial tangents.
        let mut m = vec![0f32; n];
        m[0] = d[0];
        m[n - 1] = d[n - 2];
        for i in 1..n - 1 {
            m[i] = if d[i - 1] * d[i] <= 0.0 {
                0.0
            } else {
                (d[i - 1] + d[i]) * 0.5
            };
        }
        // Fritsch–Carlson monotonicity constraint.
        for i in 0..n - 1 {
            if d[i].abs() < 1e-9 {
                m[i] = 0.0;
                m[i + 1] = 0.0;
                continue;
            }
            let a = m[i] / d[i];
            let b = m[i + 1] / d[i];
            let s = a * a + b * b;
            if s > 9.0 {
                let t = 3.0 / s.sqrt();
                m[i] = t * a * d[i];
                m[i + 1] = t * b * d[i];
            }
        }
        let mut lut = vec![0f32; LUT_SIZE];
        let mut seg = 0usize;
        for (i, out) in lut.iter_mut().enumerate() {
            let x = i as f32 / (LUT_SIZE - 1) as f32;
            if x <= xs[0] {
                *out = ys[0];
                continue;
            }
            if x >= xs[n - 1] {
                *out = ys[n - 1];
                continue;
            }
            while seg < n - 2 && x > xs[seg + 1] {
                seg += 1;
            }
            let h = xs[seg + 1] - xs[seg];
            let t = (x - xs[seg]) / h;
            let t2 = t * t;
            let t3 = t2 * t;
            let h00 = 2.0 * t3 - 3.0 * t2 + 1.0;
            let h10 = t3 - 2.0 * t2 + t;
            let h01 = -2.0 * t3 + 3.0 * t2;
            let h11 = t3 - t2;
            *out = (h00 * ys[seg] + h10 * h * m[seg] + h01 * ys[seg + 1] + h11 * h * m[seg + 1])
                .clamp(0.0, 1.0);
        }
        lut
    }
}

/// Linear-interpolated LUT lookup for `v` in `[0,1]`.
#[inline]
pub fn lut_lookup(lut: &[f32], v: f32) -> f32 {
    let n = lut.len();
    if n == 0 {
        return v;
    }
    let f = v.clamp(0.0, 1.0) * (n - 1) as f32;
    let i = f as usize;
    if i >= n - 1 {
        return lut[n - 1];
    }
    let t = f - i as f32;
    lut[i] + (lut[i + 1] - lut[i]) * t
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    #[test]
    fn identity_curve() {
        let lut = Curve::default().lut();
        for (i, v) in lut.iter().enumerate() {
            assert!((v - i as f32 / (LUT_SIZE - 1) as f32).abs() < 1e-5);
        }
    }

    #[test]
    fn passes_through_points() {
        let c = Curve {
            points: vec![[0.0, 0.0], [0.25, 0.4], [0.75, 0.6], [1.0, 1.0]],
        };
        let lut = c.lut();
        assert!((lut_lookup(&lut, 0.25) - 0.4).abs() < 2e-3);
        assert!((lut_lookup(&lut, 0.75) - 0.6).abs() < 2e-3);
    }

    proptest! {
        #[test]
        fn monotone_points_give_monotone_curve(mut ys in prop::collection::vec(0.0f32..=1.0, 2..8)) {
            ys.sort_by(|a, b| a.total_cmp(b));
            let n = ys.len();
            let points = ys.iter().enumerate().map(|(i, y)| [i as f32 / (n - 1) as f32, *y]).collect();
            let lut = Curve { points }.lut();
            for w in lut.windows(2) {
                prop_assert!(w[1] >= w[0] - 1e-5, "non-monotone: {} -> {}", w[0], w[1]);
            }
        }
    }
}
