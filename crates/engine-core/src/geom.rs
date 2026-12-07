//! Integer rectangles and 2D transforms.

use serde::{Deserialize, Serialize};

/// Axis-aligned integer rectangle. `w`/`h` are always non-negative; an empty
/// rectangle has `w == 0 || h == 0`. Right/bottom edges are exclusive.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct IRect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl IRect {
    pub const EMPTY: IRect = IRect {
        x: 0,
        y: 0,
        w: 0,
        h: 0,
    };

    pub fn new(x: i32, y: i32, w: i32, h: i32) -> Self {
        IRect {
            x,
            y,
            w: w.max(0),
            h: h.max(0),
        }
    }

    /// Builds a rectangle from left/top/right/bottom (exclusive) edges.
    pub fn from_ltrb(l: i32, t: i32, r: i32, b: i32) -> Self {
        IRect::new(l, t, r.saturating_sub(l), b.saturating_sub(t))
    }

    pub fn right(&self) -> i32 {
        self.x.saturating_add(self.w)
    }

    pub fn bottom(&self) -> i32 {
        self.y.saturating_add(self.h)
    }

    pub fn is_empty(&self) -> bool {
        self.w <= 0 || self.h <= 0
    }

    pub fn area(&self) -> u64 {
        if self.is_empty() {
            0
        } else {
            self.w as u64 * self.h as u64
        }
    }

    pub fn contains(&self, x: i32, y: i32) -> bool {
        x >= self.x && y >= self.y && x < self.right() && y < self.bottom()
    }

    pub fn contains_rect(&self, other: &IRect) -> bool {
        other.is_empty()
            || (other.x >= self.x
                && other.y >= self.y
                && other.right() <= self.right()
                && other.bottom() <= self.bottom())
    }

    pub fn intersect(&self, other: &IRect) -> IRect {
        let l = self.x.max(other.x);
        let t = self.y.max(other.y);
        let r = self.right().min(other.right());
        let b = self.bottom().min(other.bottom());
        if r <= l || b <= t {
            IRect::EMPTY
        } else {
            IRect::from_ltrb(l, t, r, b)
        }
    }

    pub fn intersects(&self, other: &IRect) -> bool {
        !self.intersect(other).is_empty()
    }

    /// Smallest rectangle containing both. Empty rectangles are ignored.
    pub fn union(&self, other: &IRect) -> IRect {
        if self.is_empty() {
            return *other;
        }
        if other.is_empty() {
            return *self;
        }
        IRect::from_ltrb(
            self.x.min(other.x),
            self.y.min(other.y),
            self.right().max(other.right()),
            self.bottom().max(other.bottom()),
        )
    }

    pub fn translate(&self, dx: i32, dy: i32) -> IRect {
        IRect {
            x: self.x.saturating_add(dx),
            y: self.y.saturating_add(dy),
            ..*self
        }
    }

    /// Grows (or shrinks with negative `n`) the rectangle on every side.
    pub fn inflate(&self, n: i32) -> IRect {
        IRect::from_ltrb(
            self.x.saturating_sub(n),
            self.y.saturating_sub(n),
            self.right().saturating_add(n),
            self.bottom().saturating_add(n),
        )
    }

    /// Bounding rectangle of a set of floating-point coordinates, rounded outward.
    pub fn bounding(points: &[Point]) -> IRect {
        if points.is_empty() {
            return IRect::EMPTY;
        }
        let mut l = f64::INFINITY;
        let mut t = f64::INFINITY;
        let mut r = f64::NEG_INFINITY;
        let mut b = f64::NEG_INFINITY;
        for p in points {
            l = l.min(p.x);
            t = t.min(p.y);
            r = r.max(p.x);
            b = b.max(p.y);
        }
        if !(l.is_finite() && t.is_finite() && r.is_finite() && b.is_finite()) {
            return IRect::EMPTY;
        }
        IRect::from_ltrb(
            clamp_i32(l.floor()),
            clamp_i32(t.floor()),
            clamp_i32(r.ceil()),
            clamp_i32(b.ceil()),
        )
    }
}

pub fn clamp_i32(v: f64) -> i32 {
    if v.is_nan() {
        0
    } else {
        v.clamp(i32::MIN as f64 / 2.0, i32::MAX as f64 / 2.0) as i32
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Point {
    pub x: f64,
    pub y: f64,
}

impl Point {
    pub const fn new(x: f64, y: f64) -> Self {
        Point { x, y }
    }
    pub fn distance(&self, o: &Point) -> f64 {
        ((self.x - o.x).powi(2) + (self.y - o.y).powi(2)).sqrt()
    }
    pub fn lerp(&self, o: &Point, t: f64) -> Point {
        Point::new(self.x + (o.x - self.x) * t, self.y + (o.y - self.y) * t)
    }
}

/// 2D affine transform mapping `(x, y)` to
/// `(a*x + c*y + e, b*x + d*y + f)` (same layout as the Canvas/SVG matrix).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Affine {
    pub a: f64,
    pub b: f64,
    pub c: f64,
    pub d: f64,
    pub e: f64,
    pub f: f64,
}

impl Default for Affine {
    fn default() -> Self {
        Affine::IDENTITY
    }
}

impl Affine {
    pub const IDENTITY: Affine = Affine {
        a: 1.0,
        b: 0.0,
        c: 0.0,
        d: 1.0,
        e: 0.0,
        f: 0.0,
    };

    pub fn translate(tx: f64, ty: f64) -> Self {
        Affine {
            e: tx,
            f: ty,
            ..Affine::IDENTITY
        }
    }

    pub fn scale(sx: f64, sy: f64) -> Self {
        Affine {
            a: sx,
            d: sy,
            ..Affine::IDENTITY
        }
    }

    /// Rotation by `radians` (clockwise in a y-down coordinate system).
    pub fn rotate(radians: f64) -> Self {
        let (s, c) = radians.sin_cos();
        Affine {
            a: c,
            b: s,
            c: -s,
            d: c,
            e: 0.0,
            f: 0.0,
        }
    }

    pub fn skew(kx: f64, ky: f64) -> Self {
        Affine {
            a: 1.0,
            b: ky.tan(),
            c: kx.tan(),
            d: 1.0,
            e: 0.0,
            f: 0.0,
        }
    }

    /// Returns the transform that applies `self` first and then `next`.
    pub fn then(&self, next: &Affine) -> Affine {
        next.mul(self)
    }

    /// Matrix product `self * o` (applies `o` first).
    pub fn mul(&self, o: &Affine) -> Affine {
        Affine {
            a: self.a * o.a + self.c * o.b,
            b: self.b * o.a + self.d * o.b,
            c: self.a * o.c + self.c * o.d,
            d: self.b * o.c + self.d * o.d,
            e: self.a * o.e + self.c * o.f + self.e,
            f: self.b * o.e + self.d * o.f + self.f,
        }
    }

    pub fn determinant(&self) -> f64 {
        self.a * self.d - self.b * self.c
    }

    pub fn invert(&self) -> Option<Affine> {
        let det = self.determinant();
        if det.abs() < 1e-12 || !det.is_finite() {
            return None;
        }
        let inv = 1.0 / det;
        Some(Affine {
            a: self.d * inv,
            b: -self.b * inv,
            c: -self.c * inv,
            d: self.a * inv,
            e: (self.c * self.f - self.d * self.e) * inv,
            f: (self.b * self.e - self.a * self.f) * inv,
        })
    }

    pub fn apply(&self, p: Point) -> Point {
        Point::new(
            self.a * p.x + self.c * p.y + self.e,
            self.b * p.x + self.d * p.y + self.f,
        )
    }

    pub fn is_identity(&self) -> bool {
        (self.a - 1.0).abs() < 1e-12
            && self.b.abs() < 1e-12
            && self.c.abs() < 1e-12
            && (self.d - 1.0).abs() < 1e-12
            && self.e.abs() < 1e-12
            && self.f.abs() < 1e-12
    }

    /// True when the transform is a pure integer translation.
    pub fn integer_translation(&self) -> Option<(i32, i32)> {
        let lin = (self.a - 1.0).abs() < 1e-12
            && self.b.abs() < 1e-12
            && self.c.abs() < 1e-12
            && (self.d - 1.0).abs() < 1e-12;
        if lin && self.e.fract() == 0.0 && self.f.fract() == 0.0 {
            Some((clamp_i32(self.e), clamp_i32(self.f)))
        } else {
            None
        }
    }

    /// Bounding box of a transformed rectangle.
    pub fn map_rect(&self, r: &IRect) -> IRect {
        let pts = [
            self.apply(Point::new(r.x as f64, r.y as f64)),
            self.apply(Point::new(r.right() as f64, r.y as f64)),
            self.apply(Point::new(r.x as f64, r.bottom() as f64)),
            self.apply(Point::new(r.right() as f64, r.bottom() as f64)),
        ];
        IRect::bounding(&pts)
    }
}

/// Projective transform (3x3 homography, row-major, `m[8]` normally 1).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Homography {
    pub m: [f64; 9],
}

impl Homography {
    pub fn from_affine(a: &Affine) -> Self {
        Homography {
            m: [a.a, a.c, a.e, a.b, a.d, a.f, 0.0, 0.0, 1.0],
        }
    }

    pub fn apply(&self, p: Point) -> Option<Point> {
        let m = &self.m;
        let w = m[6] * p.x + m[7] * p.y + m[8];
        if w.abs() < 1e-12 {
            return None;
        }
        Some(Point::new(
            (m[0] * p.x + m[1] * p.y + m[2]) / w,
            (m[3] * p.x + m[4] * p.y + m[5]) / w,
        ))
    }

    pub fn invert(&self) -> Option<Homography> {
        let m = &self.m;
        let det = m[0] * (m[4] * m[8] - m[5] * m[7]) - m[1] * (m[3] * m[8] - m[5] * m[6])
            + m[2] * (m[3] * m[7] - m[4] * m[6]);
        if det.abs() < 1e-14 || !det.is_finite() {
            return None;
        }
        let inv = 1.0 / det;
        Some(Homography {
            m: [
                (m[4] * m[8] - m[5] * m[7]) * inv,
                (m[2] * m[7] - m[1] * m[8]) * inv,
                (m[1] * m[5] - m[2] * m[4]) * inv,
                (m[5] * m[6] - m[3] * m[8]) * inv,
                (m[0] * m[8] - m[2] * m[6]) * inv,
                (m[2] * m[3] - m[0] * m[5]) * inv,
                (m[3] * m[7] - m[4] * m[6]) * inv,
                (m[1] * m[6] - m[0] * m[7]) * inv,
                (m[0] * m[4] - m[1] * m[3]) * inv,
            ],
        })
    }

    /// Computes the homography mapping the unit square corners
    /// `src[i]` to `dst[i]` (four point correspondences) by solving the
    /// standard 8x8 linear system with partial pivoting.
    pub fn from_quad(src: &[Point; 4], dst: &[Point; 4]) -> Option<Homography> {
        let mut a = [[0.0f64; 9]; 8];
        for i in 0..4 {
            let (x, y) = (src[i].x, src[i].y);
            let (u, v) = (dst[i].x, dst[i].y);
            a[2 * i] = [x, y, 1.0, 0.0, 0.0, 0.0, -u * x, -u * y, u];
            a[2 * i + 1] = [0.0, 0.0, 0.0, x, y, 1.0, -v * x, -v * y, v];
        }
        // Gaussian elimination.
        for col in 0..8 {
            let mut piv = col;
            for r in col + 1..8 {
                if a[r][col].abs() > a[piv][col].abs() {
                    piv = r;
                }
            }
            if a[piv][col].abs() < 1e-12 {
                return None;
            }
            a.swap(col, piv);
            let p = a[col][col];
            for k in col..9 {
                a[col][k] /= p;
            }
            for r in 0..8 {
                if r != col {
                    let f = a[r][col];
                    if f != 0.0 {
                        for k in col..9 {
                            a[r][k] -= f * a[col][k];
                        }
                    }
                }
            }
        }
        let h: Vec<f64> = (0..8).map(|i| a[i][8]).collect();
        Some(Homography {
            m: [h[0], h[1], h[2], h[3], h[4], h[5], h[6], h[7], 1.0],
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rect_ops() {
        let a = IRect::new(0, 0, 10, 10);
        let b = IRect::new(5, 5, 10, 10);
        assert_eq!(a.intersect(&b), IRect::new(5, 5, 5, 5));
        assert_eq!(a.union(&b), IRect::new(0, 0, 15, 15));
        assert!(a.intersect(&IRect::new(20, 20, 1, 1)).is_empty());
        assert_eq!(IRect::new(3, 3, -5, 2).area(), 0);
        assert_eq!(a.inflate(2), IRect::new(-2, -2, 14, 14));
    }

    #[test]
    fn affine_inverse_roundtrip() {
        let t = Affine::translate(10.0, -3.0)
            .mul(&Affine::rotate(0.7))
            .mul(&Affine::scale(2.0, 0.5));
        let inv = t.invert().expect("invertible");
        let p = Point::new(12.5, -7.25);
        let q = inv.apply(t.apply(p));
        assert!((p.x - q.x).abs() < 1e-9 && (p.y - q.y).abs() < 1e-9);
    }

    #[test]
    fn homography_from_quad_maps_corners() {
        let src = [
            Point::new(0.0, 0.0),
            Point::new(100.0, 0.0),
            Point::new(100.0, 100.0),
            Point::new(0.0, 100.0),
        ];
        let dst = [
            Point::new(10.0, 5.0),
            Point::new(90.0, 20.0),
            Point::new(110.0, 95.0),
            Point::new(-5.0, 80.0),
        ];
        let h = Homography::from_quad(&src, &dst).expect("solvable");
        for i in 0..4 {
            let p = h.apply(src[i]).expect("finite");
            assert!((p.x - dst[i].x).abs() < 1e-6 && (p.y - dst[i].y).abs() < 1e-6);
        }
        let inv = h.invert().expect("invertible");
        let back = inv.apply(dst[2]).expect("finite");
        assert!((back.x - 100.0).abs() < 1e-6 && (back.y - 100.0).abs() < 1e-6);
    }
}
