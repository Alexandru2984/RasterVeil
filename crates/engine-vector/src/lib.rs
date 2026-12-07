//! Vector paths: construction helpers for shape tools and anti-aliased
//! rasterization (tiny-skia scan converter) into tiled raster content.
//!
//! Rasterization produces coverage masks with tiny-skia and composites the
//! fill/stroke colors in f32, so shapes render at the document's precision.
//! Work is split into bounded chunks; no canvas-sized buffer is allocated.

use engine_core::blend::{BlendMode, composite_px};
use engine_core::buffer::ImageBuf;
use engine_core::error::{EngineError, EngineResult};
use engine_core::geom::{IRect, Point};
use engine_core::pixel::{BitDepth, Rgba};
use engine_document::layer::{
    FillRule, LineCap, LineJoin, PathCmd, RasterContent, ShapeContent, StrokeStyle,
};
use serde::{Deserialize, Serialize};
use tiny_skia::{Mask, Path, PathBuilder, Transform};

const CHUNK: i32 = 1024;
/// Hard bound on path size accepted from callers.
pub const MAX_PATH_COMMANDS: usize = 1_000_000;

pub fn validate_path(path: &[PathCmd]) -> EngineResult<()> {
    if path.len() > MAX_PATH_COMMANDS {
        return Err(EngineError::InvalidParameter("path is too complex".into()));
    }
    let ok = |v: f32| v.is_finite() && v.abs() < 1e7;
    for c in path {
        let fine = match c {
            PathCmd::MoveTo { x, y } | PathCmd::LineTo { x, y } => ok(*x) && ok(*y),
            PathCmd::QuadTo { x1, y1, x, y } => ok(*x1) && ok(*y1) && ok(*x) && ok(*y),
            PathCmd::CubicTo {
                x1,
                y1,
                x2,
                y2,
                x,
                y,
            } => ok(*x1) && ok(*y1) && ok(*x2) && ok(*y2) && ok(*x) && ok(*y),
            PathCmd::Close => true,
        };
        if !fine {
            return Err(EngineError::InvalidParameter(
                "path has invalid coordinates".into(),
            ));
        }
    }
    Ok(())
}

pub fn to_skia(path: &[PathCmd]) -> Option<Path> {
    let mut pb = PathBuilder::new();
    for c in path {
        match *c {
            PathCmd::MoveTo { x, y } => pb.move_to(x, y),
            PathCmd::LineTo { x, y } => pb.line_to(x, y),
            PathCmd::QuadTo { x1, y1, x, y } => pb.quad_to(x1, y1, x, y),
            PathCmd::CubicTo {
                x1,
                y1,
                x2,
                y2,
                x,
                y,
            } => pb.cubic_to(x1, y1, x2, y2, x, y),
            PathCmd::Close => pb.close(),
        }
    }
    pb.finish()
}

pub fn from_skia(path: &Path) -> Vec<PathCmd> {
    use tiny_skia::PathSegment;
    path.segments()
        .map(|s| match s {
            PathSegment::MoveTo(p) => PathCmd::MoveTo { x: p.x, y: p.y },
            PathSegment::LineTo(p) => PathCmd::LineTo { x: p.x, y: p.y },
            PathSegment::QuadTo(a, p) => PathCmd::QuadTo {
                x1: a.x,
                y1: a.y,
                x: p.x,
                y: p.y,
            },
            PathSegment::CubicTo(a, b, p) => PathCmd::CubicTo {
                x1: a.x,
                y1: a.y,
                x2: b.x,
                y2: b.y,
                x: p.x,
                y: p.y,
            },
            PathSegment::Close => PathCmd::Close,
        })
        .collect()
}

fn stroke_def(s: &StrokeStyle) -> tiny_skia::Stroke {
    let mut st = tiny_skia::Stroke {
        width: s.width.max(0.0),
        line_join: match s.join {
            LineJoin::Miter => tiny_skia::LineJoin::Miter,
            LineJoin::Round => tiny_skia::LineJoin::Round,
            LineJoin::Bevel => tiny_skia::LineJoin::Bevel,
        },
        line_cap: match s.cap {
            LineCap::Butt => tiny_skia::LineCap::Butt,
            LineCap::Round => tiny_skia::LineCap::Round,
            LineCap::Square => tiny_skia::LineCap::Square,
        },
        ..Default::default()
    };
    if s.dash.len() >= 2
        && s.dash.iter().all(|d| d.is_finite() && *d >= 0.0)
        && s.dash.iter().sum::<f32>() > 0.0
    {
        st.dash = tiny_skia::StrokeDash::new(s.dash.clone(), 0.0);
    }
    st
}

/// Outline of the stroke as a fillable path.
pub fn stroke_outline(path: &Path, s: &StrokeStyle) -> Option<Path> {
    if s.width <= 0.0 {
        return None;
    }
    path.stroke(&stroke_def(s), 1.0)
}

fn bounds_of(p: &Path, clip: IRect) -> IRect {
    let b = p.bounds();
    IRect::from_ltrb(
        b.left().floor() as i32 - 1,
        b.top().floor() as i32 - 1,
        b.right().ceil() as i32 + 1,
        b.bottom().ceil() as i32 + 1,
    )
    .intersect(&clip)
}

/// Coverage (0..1) of `path` over `rect`.
pub fn coverage(path: &Path, rule: tiny_skia::FillRule, rect: IRect) -> Vec<f32> {
    let mut out = vec![0f32; rect.area() as usize];
    if let Some(mut m) = Mask::new(rect.w as u32, rect.h as u32) {
        m.fill_path(
            path,
            rule,
            true,
            Transform::from_translate(-rect.x as f32, -rect.y as f32),
        );
        for (o, v) in out.iter_mut().zip(m.data().iter()) {
            *o = *v as f32 / 255.0;
        }
    }
    out
}

fn chunks_of(r: IRect) -> Vec<IRect> {
    let mut v = Vec::new();
    let mut y = r.y;
    while y < r.bottom() {
        let mut x = r.x;
        while x < r.right() {
            v.push(IRect::new(
                x,
                y,
                CHUNK.min(r.right() - x),
                CHUNK.min(r.bottom() - y),
            ));
            x += CHUNK;
        }
        y += CHUNK;
    }
    v
}

/// One paint pass: (path, fill rule, color).
pub struct PaintPass<'a> {
    pub path: &'a Path,
    pub rule: tiny_skia::FillRule,
    pub color: Rgba,
}

/// Rasterizes paint passes (bottom to top) into new raster content,
/// clipped to `clip`.
pub fn rasterize(
    passes: &[PaintPass],
    depth: BitDepth,
    clip: IRect,
) -> EngineResult<RasterContent> {
    let mut rc = RasterContent::new(depth);
    let mut bounds = IRect::EMPTY;
    for p in passes {
        bounds = bounds.union(&bounds_of(p.path, clip));
    }
    for chunk in chunks_of(bounds) {
        let mut buf = ImageBuf::new(chunk)?;
        let mut any = false;
        for p in passes {
            if !bounds_of(p.path, clip).intersects(&chunk) {
                continue;
            }
            let cov = coverage(p.path, p.rule, chunk);
            let c = p.color.premultiplied();
            for (px, a) in buf.data.chunks_exact_mut(4).zip(cov.iter()) {
                if *a <= 0.0 {
                    continue;
                }
                any = true;
                let r = composite_px(
                    BlendMode::Normal,
                    [px[0], px[1], px[2], px[3]],
                    [c[0] * a, c[1] * a, c[2] * a, c[3] * a],
                );
                px.copy_from_slice(&r);
            }
        }
        if any {
            rc.pixels.write_from(&buf, chunk, (0, 0));
        }
    }
    Ok(rc)
}

/// Renders a shape layer's cache. Content is clipped to `clip` (typically
/// the canvas plus a margin).
pub fn render_shape(
    shape: &ShapeContent,
    depth: BitDepth,
    clip: IRect,
) -> EngineResult<RasterContent> {
    validate_path(&shape.path)?;
    let Some(path) = to_skia(&shape.path) else {
        return Ok(RasterContent::new(depth));
    };
    let rule = match shape.fill_rule {
        FillRule::NonZero => tiny_skia::FillRule::Winding,
        FillRule::EvenOdd => tiny_skia::FillRule::EvenOdd,
    };
    let stroke_path = shape
        .stroke
        .as_ref()
        .and_then(|s| stroke_outline(&path, s).map(|p| (p, s.color)));
    let mut passes = Vec::new();
    if let Some(c) = shape.fill {
        passes.push(PaintPass {
            path: &path,
            rule,
            color: c,
        });
    }
    if let Some((sp, c)) = &stroke_path {
        passes.push(PaintPass {
            path: sp,
            rule: tiny_skia::FillRule::Winding,
            color: *c,
        });
    }
    rasterize(&passes, depth, clip)
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "kebab-case")]
pub enum ShapeSpec {
    Rectangle {
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        #[serde(default)]
        radius: f32,
    },
    Ellipse {
        x: f32,
        y: f32,
        w: f32,
        h: f32,
    },
    /// Regular polygon or star (`inner_ratio < 1`).
    Polygon {
        cx: f32,
        cy: f32,
        radius: f32,
        sides: u32,
        #[serde(default = "one")]
        inner_ratio: f32,
        #[serde(default)]
        rotation: f32,
    },
    Line {
        x1: f32,
        y1: f32,
        x2: f32,
        y2: f32,
        width: f32,
    },
}

fn one() -> f32 {
    1.0
}

/// Builds a path for a parametric shape.
pub fn shape_path(spec: &ShapeSpec) -> EngineResult<Vec<PathCmd>> {
    let bad = || EngineError::InvalidParameter("invalid shape".into());
    let mut pb = PathBuilder::new();
    match *spec {
        ShapeSpec::Rectangle { x, y, w, h, radius } => {
            let r = tiny_skia::Rect::from_xywh(x.min(x + w), y.min(y + h), w.abs(), h.abs())
                .ok_or_else(bad)?;
            let rad = radius.max(0.0).min(r.width() / 2.0).min(r.height() / 2.0);
            if rad <= 0.0 {
                pb.push_rect(r);
            } else {
                // Rounded rectangle with cubic corner arcs (k = 0.5523).
                let k = 0.552_284_8 * rad;
                let (l, t, rr, b) = (r.left(), r.top(), r.right(), r.bottom());
                pb.move_to(l + rad, t);
                pb.line_to(rr - rad, t);
                pb.cubic_to(rr - rad + k, t, rr, t + rad - k, rr, t + rad);
                pb.line_to(rr, b - rad);
                pb.cubic_to(rr, b - rad + k, rr - rad + k, b, rr - rad, b);
                pb.line_to(l + rad, b);
                pb.cubic_to(l + rad - k, b, l, b - rad + k, l, b - rad);
                pb.line_to(l, t + rad);
                pb.cubic_to(l, t + rad - k, l + rad - k, t, l + rad, t);
                pb.close();
            }
        }
        ShapeSpec::Ellipse { x, y, w, h } => {
            let r = tiny_skia::Rect::from_xywh(x.min(x + w), y.min(y + h), w.abs(), h.abs())
                .ok_or_else(bad)?;
            pb.push_oval(r);
        }
        ShapeSpec::Polygon {
            cx,
            cy,
            radius,
            sides,
            inner_ratio,
            rotation,
        } => {
            if !(3..=100).contains(&sides)
                || !(radius.is_finite() && radius > 0.0)
                || !(0.01..=1.0).contains(&inner_ratio)
            {
                return Err(bad());
            }
            let star = inner_ratio < 1.0;
            let n = if star { sides * 2 } else { sides };
            for i in 0..n {
                let a = rotation.to_radians() - std::f32::consts::FRAC_PI_2
                    + i as f32 * std::f32::consts::TAU / n as f32;
                let r = if star && i % 2 == 1 {
                    radius * inner_ratio
                } else {
                    radius
                };
                let (px, py) = (cx + r * a.cos(), cy + r * a.sin());
                if i == 0 {
                    pb.move_to(px, py);
                } else {
                    pb.line_to(px, py);
                }
            }
            pb.close();
        }
        ShapeSpec::Line {
            x1,
            y1,
            x2,
            y2,
            width,
        } => {
            let mut lb = PathBuilder::new();
            lb.move_to(x1, y1);
            lb.line_to(x2, y2);
            let line = lb.finish().ok_or_else(bad)?;
            let st = tiny_skia::Stroke {
                width: width.max(0.1),
                line_cap: tiny_skia::LineCap::Butt,
                ..Default::default()
            };
            let outline = line.stroke(&st, 1.0).ok_or_else(bad)?;
            return Ok(from_skia(&outline));
        }
    }
    let p = pb.finish().ok_or_else(bad)?;
    Ok(from_skia(&p))
}

/// Converts a path into a selection-ready polygon list (flattened curves).
pub fn flatten(path: &[PathCmd], tolerance: f32) -> Vec<Vec<Point>> {
    let tol = tolerance.max(0.05);
    let mut polys: Vec<Vec<Point>> = Vec::new();
    let mut cur: Vec<Point> = Vec::new();
    let mut last = (0f32, 0f32);
    let push = |cur: &mut Vec<Point>, x: f32, y: f32| cur.push(Point::new(x as f64, y as f64));
    for c in path {
        match *c {
            PathCmd::MoveTo { x, y } => {
                if cur.len() > 1 {
                    polys.push(std::mem::take(&mut cur));
                }
                cur.clear();
                push(&mut cur, x, y);
                last = (x, y);
            }
            PathCmd::LineTo { x, y } => {
                push(&mut cur, x, y);
                last = (x, y);
            }
            PathCmd::QuadTo { x1, y1, x, y } => {
                let len = ((x1 - last.0).hypot(y1 - last.1) + (x - x1).hypot(y - y1)).max(1.0);
                let n = ((len / tol).sqrt().ceil() as usize).clamp(2, 256);
                for i in 1..=n {
                    let t = i as f32 / n as f32;
                    let mt = 1.0 - t;
                    push(
                        &mut cur,
                        mt * mt * last.0 + 2.0 * mt * t * x1 + t * t * x,
                        mt * mt * last.1 + 2.0 * mt * t * y1 + t * t * y,
                    );
                }
                last = (x, y);
            }
            PathCmd::CubicTo {
                x1,
                y1,
                x2,
                y2,
                x,
                y,
            } => {
                let len = ((x1 - last.0).hypot(y1 - last.1)
                    + (x2 - x1).hypot(y2 - y1)
                    + (x - x2).hypot(y - y2))
                .max(1.0);
                let n = ((len / tol).sqrt().ceil() as usize).clamp(2, 512);
                for i in 1..=n {
                    let t = i as f32 / n as f32;
                    let mt = 1.0 - t;
                    let a = mt * mt * mt;
                    let b = 3.0 * mt * mt * t;
                    let c2 = 3.0 * mt * t * t;
                    let d = t * t * t;
                    push(
                        &mut cur,
                        a * last.0 + b * x1 + c2 * x2 + d * x,
                        a * last.1 + b * y1 + c2 * y2 + d * y,
                    );
                }
                last = (x, y);
            }
            PathCmd::Close => {
                if cur.len() > 1 {
                    polys.push(std::mem::take(&mut cur));
                }
            }
        }
    }
    if cur.len() > 1 {
        polys.push(cur);
    }
    polys
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shape(spec: ShapeSpec, fill: Option<Rgba>, stroke: Option<StrokeStyle>) -> ShapeContent {
        ShapeContent {
            path: shape_path(&spec).expect("path"),
            fill,
            fill_rule: FillRule::NonZero,
            stroke,
            cache: RasterContent::new(BitDepth::U8),
            cache_valid: false,
        }
    }

    #[test]
    fn rectangle_fill_is_exact() {
        let s = shape(
            ShapeSpec::Rectangle {
                x: 10.0,
                y: 10.0,
                w: 20.0,
                h: 10.0,
                radius: 0.0,
            },
            Some(Rgba::new(0.0, 1.0, 0.0, 1.0)),
            None,
        );
        let rc = render_shape(&s, BitDepth::U8, IRect::new(0, 0, 100, 100)).expect("render");
        assert_eq!(rc.pixels.pixel(10, 10).to_u8(), [0, 255, 0, 255]);
        assert_eq!(rc.pixels.pixel(29, 19).to_u8(), [0, 255, 0, 255]);
        assert_eq!(rc.pixels.pixel(30, 15).to_u8()[3], 0);
    }

    #[test]
    fn stroke_and_rounded_corner() {
        let st = StrokeStyle {
            color: Rgba::BLACK,
            width: 4.0,
            join: LineJoin::Miter,
            cap: LineCap::Butt,
            dash: vec![],
        };
        let s = shape(
            ShapeSpec::Rectangle {
                x: 20.0,
                y: 20.0,
                w: 60.0,
                h: 60.0,
                radius: 15.0,
            },
            None,
            Some(st),
        );
        let rc = render_shape(&s, BitDepth::U8, IRect::new(0, 0, 100, 100)).expect("render");
        assert_eq!(rc.pixels.pixel(50, 20).to_u8()[3], 255);
        assert_eq!(rc.pixels.pixel(50, 50).to_u8()[3], 0);
        // Rounded corner: the square corner point is outside the stroke.
        assert_eq!(rc.pixels.pixel(20, 20).to_u8()[3], 0);
    }

    #[test]
    fn star_and_flatten() {
        let p = shape_path(&ShapeSpec::Polygon {
            cx: 50.0,
            cy: 50.0,
            radius: 40.0,
            sides: 5,
            inner_ratio: 0.5,
            rotation: 0.0,
        })
        .expect("star");
        let polys = flatten(&p, 0.5);
        assert_eq!(polys.len(), 1);
        assert_eq!(polys[0].len(), 10);
        let e = shape_path(&ShapeSpec::Ellipse {
            x: 0.0,
            y: 0.0,
            w: 100.0,
            h: 50.0,
        })
        .expect("ellipse");
        let polys = flatten(&e, 0.25);
        assert!(polys[0].len() > 20);
        assert!(
            validate_path(&[PathCmd::MoveTo {
                x: f32::NAN,
                y: 0.0
            }])
            .is_err()
        );
    }
}
