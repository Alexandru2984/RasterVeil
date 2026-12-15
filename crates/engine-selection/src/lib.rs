//! Selection construction and modification.
//!
//! Selections are [`MaskGrid`]s in document space with default 0. Shapes are
//! rasterized with tiny-skia's anti-aliased scan converter in bounded chunks
//! so that very large selections never require a full-canvas buffer.

pub mod graphcut;
pub mod matting;
pub mod outline;
pub mod quick;
pub mod wand;

use engine_core::buffer::MaskBuf;
use engine_core::error::{EngineError, EngineResult};
use engine_core::geom::{IRect, Point};
use engine_core::mask::MaskGrid;
use engine_filters::morph::distance_transform;
use serde::{Deserialize, Serialize};
use tiny_skia::{FillRule, Mask, Path, PathBuilder, Transform};

/// Fill rule used by [`rasterize_path`].
pub use tiny_skia::FillRule as PathFillRule;

const CHUNK: i32 = 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum CombineMode {
    #[default]
    Replace,
    Add,
    Subtract,
    Intersect,
}

/// Combines `new` into `current` (None = no selection).
pub fn combine(current: Option<&MaskGrid>, new: MaskGrid, mode: CombineMode) -> MaskGrid {
    match (mode, current) {
        (CombineMode::Replace, _) | (_, None) => {
            if mode == CombineMode::Subtract {
                // Subtracting from "nothing selected" yields nothing.
                return MaskGrid::new(0);
            }
            if mode == CombineMode::Intersect && current.is_none() {
                return new;
            }
            new
        }
        (CombineMode::Add, Some(c)) => c.combine(&new, |a, b| a.max(b)),
        (CombineMode::Subtract, Some(c)) => c.combine(&new, |a, b| {
            ((a as u32 * (255 - b as u32) + 127) / 255) as u8
        }),
        (CombineMode::Intersect, Some(c)) => c.combine(&new, |a, b| a.min(b)),
    }
}

/// Rasterizes a tiny-skia path into a mask clipped to `clip`.
pub fn rasterize_path(path: &Path, rule: FillRule, anti_alias: bool, clip: IRect) -> MaskGrid {
    let mut out = MaskGrid::new(0);
    let b = path.bounds();
    let bounds = IRect::from_ltrb(
        b.left().floor() as i32 - 1,
        b.top().floor() as i32 - 1,
        b.right().ceil() as i32 + 1,
        b.bottom().ceil() as i32 + 1,
    )
    .intersect(&clip);
    if bounds.is_empty() {
        return out;
    }
    let mut y = bounds.y;
    while y < bounds.bottom() {
        let mut x = bounds.x;
        let h = CHUNK.min(bounds.bottom() - y);
        while x < bounds.right() {
            let w = CHUNK.min(bounds.right() - x);
            if let Some(mut m) = Mask::new(w as u32, h as u32) {
                m.fill_path(
                    path,
                    rule,
                    anti_alias,
                    Transform::from_translate(-x as f32, -y as f32),
                );
                out.write_u8(IRect::new(x, y, w, h), m.data(), |_, n| n);
            }
            x += CHUNK;
        }
        y += CHUNK;
    }
    out
}

pub fn rect_selection(r: IRect, clip: IRect) -> MaskGrid {
    let mut m = MaskGrid::new(0);
    m.fill_rect(r.intersect(&clip), 255);
    m
}

pub fn ellipse_selection(
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    anti_alias: bool,
    clip: IRect,
) -> EngineResult<MaskGrid> {
    let rect = tiny_skia::Rect::from_xywh(x, y, w.max(0.5), h.max(0.5))
        .ok_or_else(|| EngineError::InvalidParameter("invalid ellipse".into()))?;
    let mut pb = PathBuilder::new();
    pb.push_oval(rect);
    let path = pb
        .finish()
        .ok_or_else(|| EngineError::InvalidParameter("invalid ellipse".into()))?;
    Ok(rasterize_path(&path, FillRule::Winding, anti_alias, clip))
}

/// Polygon / freehand lasso selection (closed automatically, even-odd rule
/// matches lasso behaviour for self-intersecting strokes).
pub fn polygon_selection(
    points: &[Point],
    anti_alias: bool,
    clip: IRect,
) -> EngineResult<MaskGrid> {
    if points.len() < 3 {
        return Ok(MaskGrid::new(0));
    }
    if points.len() > 1_000_000 || points.iter().any(|p| !p.x.is_finite() || !p.y.is_finite()) {
        return Err(EngineError::InvalidParameter("invalid polygon".into()));
    }
    let mut pb = PathBuilder::new();
    pb.move_to(points[0].x as f32, points[0].y as f32);
    for p in &points[1..] {
        pb.line_to(p.x as f32, p.y as f32);
    }
    pb.close();
    let Some(path) = pb.finish() else {
        return Ok(MaskGrid::new(0));
    };
    Ok(rasterize_path(&path, FillRule::EvenOdd, anti_alias, clip))
}

/// Region a modification must consider: the selection bounds (or the canvas
/// when the selection is unbounded) inflated by `pad`, clipped to the canvas.
fn work_rect(m: &MaskGrid, canvas: IRect, pad: i32) -> IRect {
    match m.nonzero_bounds() {
        Some(b) => b.inflate(pad).intersect(&canvas),
        None => canvas,
    }
}

fn to_buf(m: &MaskGrid, r: IRect) -> EngineResult<MaskBuf> {
    let mut b = MaskBuf::new(r, 0.0)?;
    m.read_into(&mut b, (0, 0));
    Ok(b)
}

/// Gaussian feather with radius `r` (σ = r/2, as in common editors).
pub fn feather(m: &MaskGrid, r: f32, canvas: IRect) -> EngineResult<MaskGrid> {
    if r <= 0.0 {
        return Ok(m.clone());
    }
    let sigma = r / 2.0;
    let pad = engine_filters::blur::gaussian_halo(sigma);
    let wr = work_rect(m, canvas, pad);
    let src = to_buf(m, wr)?;
    let mut img = engine_core::buffer::ImageBuf::new(wr)?;
    for (p, v) in img.data.chunks_exact_mut(4).zip(src.data.iter()) {
        p.copy_from_slice(&[*v, 0.0, 0.0, 1.0]);
    }
    let blurred = engine_filters::blur::gaussian_blur(&img, sigma, wr)?;
    let out = MaskBuf {
        rect: wr,
        data: blurred.data.chunks_exact(4).map(|p| p[0]).collect(),
    };
    let mut g = MaskGrid::new(0);
    g.write_from(&out, wr, (0, 0));
    Ok(g)
}

/// Expands (`n > 0`) or contracts (`n < 0`) the selection by `|n|` pixels
/// using an exact Euclidean distance transform.
pub fn expand(m: &MaskGrid, n: i32, canvas: IRect) -> EngineResult<MaskGrid> {
    if n == 0 {
        return Ok(m.clone());
    }
    // Contraction treats everything outside the canvas as unselected, so the
    // work area extends past the canvas edge.
    let wr = if n > 0 {
        work_rect(m, canvas, n.abs() + 1)
    } else {
        m.nonzero_bounds().unwrap_or(canvas).inflate(n.abs() + 1)
    };
    let src = to_buf(m, wr)?;
    let d = n.unsigned_abs() as f32;
    let data: Vec<f32> = if n > 0 {
        let dist = distance_transform(&src, |v| v >= 0.5);
        dist.iter()
            .zip(src.data.iter())
            .map(|(dd, v)| if *dd <= d { 1.0f32.max(*v) } else { *v })
            .collect()
    } else {
        let dist = distance_transform(&src, |v| v < 0.5);
        dist.iter()
            .zip(src.data.iter())
            .map(|(dd, v)| if *dd <= d { 0.0 } else { *v })
            .collect()
    };
    let mut g = MaskGrid::new(0);
    g.write_from(&MaskBuf { rect: wr, data }, wr, (0, 0));
    Ok(g)
}

/// Border selection of width `w` centered on the selection edge.
pub fn border(m: &MaskGrid, w: i32, canvas: IRect) -> EngineResult<MaskGrid> {
    let half = (w / 2).max(1);
    let outer = expand(m, half, canvas)?;
    let inner = expand(m, -half, canvas)?;
    Ok(outer.combine(&inner, |a, b| a.saturating_sub(b)))
}

/// Smooths jagged edges: blur then re-threshold at 50%.
pub fn smooth(m: &MaskGrid, r: f32, canvas: IRect) -> EngineResult<MaskGrid> {
    let f = feather(m, r * 2.0, canvas)?;
    let wr = work_rect(&f, canvas, 0);
    let mut b = to_buf(&f, wr)?;
    for v in b.data.iter_mut() {
        *v = if *v >= 0.5 { 1.0 } else { 0.0 };
    }
    let mut g = MaskGrid::new(0);
    g.write_from(&b, wr, (0, 0));
    Ok(g)
}

/// Clamps an inverted (unbounded) selection to the canvas so later
/// operations work on bounded data.
pub fn bounded(m: &MaskGrid, canvas: IRect) -> MaskGrid {
    if m.default_value() == 0 {
        return m.clone();
    }
    let data = m.read_u8(canvas);
    let mut g = MaskGrid::new(0);
    g.write_u8(canvas, &data, |_, n| n);
    g
}

#[cfg(test)]
mod tests {
    use super::*;

    const CANVAS: IRect = IRect {
        x: 0,
        y: 0,
        w: 2000,
        h: 2000,
    };

    #[test]
    fn ellipse_is_antialiased_and_bounded() {
        let m = ellipse_selection(10.0, 10.0, 100.0, 50.0, true, CANVAS).expect("ellipse");
        assert_eq!(m.get(60, 35), 255);
        assert_eq!(m.get(5, 5), 0);
        let b = m.nonzero_bounds().expect("bounded");
        assert!(b.x >= 9 && b.right() <= 111);
        // Some partial coverage pixels exist on the rim.
        let edge: Vec<u8> = (10..30).map(|x| m.get(x, 15)).collect();
        assert!(edge.iter().any(|v| *v > 0 && *v < 255), "{edge:?}");
    }

    #[test]
    fn combine_modes() {
        let a = rect_selection(IRect::new(0, 0, 100, 100), CANVAS);
        let b = rect_selection(IRect::new(50, 50, 100, 100), CANVAS);
        let add = combine(Some(&a), b.clone(), CombineMode::Add);
        assert_eq!(add.get(10, 10), 255);
        assert_eq!(add.get(140, 140), 255);
        let sub = combine(Some(&a), b.clone(), CombineMode::Subtract);
        assert_eq!(sub.get(10, 10), 255);
        assert_eq!(sub.get(60, 60), 0);
        let int = combine(Some(&a), b, CombineMode::Intersect);
        assert_eq!(int.get(10, 10), 0);
        assert_eq!(int.get(60, 60), 255);
    }

    #[test]
    fn large_polygon_crosses_chunks() {
        let pts = [
            Point::new(0.0, 0.0),
            Point::new(1500.0, 0.0),
            Point::new(1500.0, 1500.0),
            Point::new(0.0, 1500.0),
        ];
        let m = polygon_selection(&pts, false, CANVAS).expect("poly");
        assert_eq!(m.get(1100, 1100), 255);
        assert_eq!(m.get(1499, 10), 255);
        assert_eq!(m.get(1501, 10), 0);
    }

    #[test]
    fn expand_and_contract() {
        let a = rect_selection(IRect::new(100, 100, 50, 50), CANVAS);
        let e = expand(&a, 5, CANVAS).expect("expand");
        assert_eq!(e.get(96, 120), 255);
        assert_eq!(e.get(94, 120), 0);
        let c = expand(&a, -5, CANVAS).expect("contract");
        assert_eq!(c.get(104, 120), 0);
        assert_eq!(c.get(106, 120), 255);
        let b = border(&a, 4, CANVAS).expect("border");
        assert_eq!(b.get(100, 120), 255);
        assert_eq!(b.get(125, 125), 0);
    }

    #[test]
    fn feather_softens_edge() {
        let a = rect_selection(IRect::new(100, 100, 100, 100), CANVAS);
        let f = feather(&a, 10.0, CANVAS).expect("feather");
        let v = f.get(100, 150);
        assert!(v > 100 && v < 160, "{v}");
        assert!(f.get(150, 150) > 250);
        assert!(f.get(90, 150) < 80);
    }
}
