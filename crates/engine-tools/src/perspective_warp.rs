//! Perspective Warp: multi-plane quad homography deformation.
//!
//! The user lays out one or more connected quadrilateral planes over
//! perspective surfaces (such as the walls of a building) and then moves
//! the shared vertices to change the viewpoint or straighten verticals and
//! horizontals. Each plane warps via its exact 2D projective homography;
//! pixels outside the planes follow a smooth inverse-distance blend of the
//! neighbouring planes' homographies.

use crate::region::editable_raster;
use engine_core::buffer::ImageBuf;
use engine_core::error::{EngineError, EngineResult};
use engine_core::geom::{Homography, IRect, Point};
use engine_core::ids::LayerId;
use engine_core::par::{IndexedParallelIterator, ParallelIterator, ParallelSliceMut};
use engine_document::Document;
use engine_document::layer::RasterContent;
use engine_filters::resample::{Filter, sample};
use serde::{Deserialize, Serialize};

/// Largest working pixel area for Perspective Warp.
pub const MAX_PERSPECTIVE_PIXELS: u64 = 16_000_000;
/// Most planes allowed in one Perspective Warp mesh.
pub const MAX_PERSPECTIVE_QUADS: usize = 32;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PerspectiveWarpOptions {
    /// Source vertex positions (document pixels).
    pub src_vertices: Vec<[f64; 2]>,
    /// Destination vertex positions (document pixels, same length as `src_vertices`).
    pub dst_vertices: Vec<[f64; 2]>,
    /// Quads: 4 vertex indices in cycle order (shared edges share vertex indices).
    pub quads: Vec<[usize; 4]>,
    #[serde(default = "default_filter")]
    pub filter: Filter,
}

fn default_filter() -> Filter {
    Filter::Bicubic
}

/// Solves an 8×8 linear system `A x = b` via Gaussian elimination with partial pivoting.
fn solve_8x8(mut a: [[f64; 9]; 8]) -> Option<[f64; 8]> {
    for col in 0..8 {
        let mut pivot = col;
        let mut best = a[col][col].abs();
        for (r, row) in a.iter().enumerate().skip(col + 1) {
            if row[col].abs() > best {
                best = row[col].abs();
                pivot = r;
            }
        }
        if best < 1e-12 {
            return None;
        }
        a.swap(col, pivot);
        let div = a[col][col];
        for v in &mut a[col][col..9] {
            *v /= div;
        }
        for r in 0..8 {
            if r == col {
                continue;
            }
            let f = a[r][col];
            if f.abs() < 1e-15 {
                continue;
            }
            for c in col..9 {
                a[r][c] -= f * a[col][c];
            }
        }
    }
    let mut x = [0.0; 8];
    for i in 0..8 {
        x[i] = a[i][8];
    }
    Some(x)
}

/// Solves the 2D projective homography mapping `src[i] -> dst[i]` for 4 points.
pub fn quad_homography(src: [[f64; 2]; 4], dst: [[f64; 2]; 4]) -> EngineResult<Homography> {
    let mut a = [[0.0f64; 9]; 8];
    for i in 0..4 {
        let (x, y) = (src[i][0], src[i][1]);
        let (u, v) = (dst[i][0], dst[i][1]);
        a[2 * i] = [x, y, 1.0, 0.0, 0.0, 0.0, -u * x, -u * y, u];
        a[2 * i + 1] = [0.0, 0.0, 0.0, x, y, 1.0, -v * x, -v * y, v];
    }
    let h = solve_8x8(a)
        .ok_or_else(|| EngineError::InvalidParameter("perspective quad is degenerate".into()))?;
    let m = [h[0], h[1], h[2], h[3], h[4], h[5], h[6], h[7], 1.0];
    if m.iter().any(|v| !v.is_finite()) {
        return Err(EngineError::InvalidParameter(
            "perspective quad is degenerate".into(),
        ));
    }
    Ok(Homography { m })
}

/// Signed area of a quad (non-zero and consistent winding check).
fn is_convex_quad(q: [[f64; 2]; 4]) -> bool {
    let mut sign = 0.0f64;
    for i in 0..4 {
        let a = q[i];
        let b = q[(i + 1) % 4];
        let c = q[(i + 2) % 4];
        let cross = (b[0] - a[0]) * (c[1] - b[1]) - (b[1] - a[1]) * (c[0] - b[0]);
        if cross.abs() < 1e-6 {
            return false;
        }
        if sign == 0.0 {
            sign = cross;
        } else if sign * cross < 0.0 {
            return false;
        }
    }
    sign != 0.0
}

fn point_in_convex_quad(p: [f64; 2], q: [[f64; 2]; 4]) -> bool {
    let mut pos = false;
    let mut neg = false;
    for i in 0..4 {
        let a = q[i];
        let b = q[(i + 1) % 4];
        let cross = (b[0] - a[0]) * (p[1] - a[1]) - (b[1] - a[1]) * (p[0] - a[0]);
        if cross > 1e-9 {
            pos = true;
        } else if cross < -1e-9 {
            neg = true;
        }
        if pos && neg {
            return false;
        }
    }
    true
}

fn dist2_point_seg(p: [f64; 2], a: [f64; 2], b: [f64; 2]) -> f64 {
    let dx = b[0] - a[0];
    let dy = b[1] - a[1];
    let l2 = dx * dx + dy * dy;
    if l2 < 1e-12 {
        return (p[0] - a[0]).powi(2) + (p[1] - a[1]).powi(2);
    }
    let t = (((p[0] - a[0]) * dx + (p[1] - a[1]) * dy) / l2).clamp(0.0, 1.0);
    let qx = a[0] + t * dx;
    let qy = a[1] + t * dy;
    (p[0] - qx).powi(2) + (p[1] - qy).powi(2)
}

fn dist2_to_quad(p: [f64; 2], q: [[f64; 2]; 4]) -> f64 {
    let mut best = f64::MAX;
    for i in 0..4 {
        best = best.min(dist2_point_seg(p, q[i], q[(i + 1) % 4]));
    }
    best
}

struct Plane {
    dst: [[f64; 2]; 4],
    fwd: Homography,
    inv: Homography,
}

/// Applies `h` only if the projective denominator stays positive (avoids horizon flip).
fn safe_apply(h: &Homography, p: Point) -> Option<Point> {
    let w = h.m[6] * p.x + h.m[7] * p.y + h.m[8];
    if w <= 1e-4 {
        return None;
    }
    Some(Point::new(
        (h.m[0] * p.x + h.m[1] * p.y + h.m[2]) / w,
        (h.m[3] * p.x + h.m[4] * p.y + h.m[5]) / w,
    ))
}

/// Maps a destination point back to source coordinates across the plane set.
fn map_dst_to_src(planes: &[Plane], p: [f64; 2]) -> Option<Point> {
    let pt = Point::new(p[0], p[1]);
    for pl in planes {
        if point_in_convex_quad(p, pl.dst) {
            return safe_apply(&pl.inv, pt);
        }
    }
    if planes.len() == 1 {
        return safe_apply(&planes[0].inv, pt);
    }
    // Outside all planes: smooth inverse-distance blend of plane homographies.
    let mut sx = 0.0;
    let mut sy = 0.0;
    let mut wsum = 0.0;
    for pl in planes {
        let Some(q) = safe_apply(&pl.inv, pt) else {
            continue;
        };
        let d2 = dist2_to_quad(p, pl.dst);
        let w = 1.0 / (d2 + 1.0);
        sx += w * q.x;
        sy += w * q.y;
        wsum += w;
    }
    (wsum > 1e-12).then(|| Point::new(sx / wsum, sy / wsum))
}

/// Applies Perspective Warp to a raster layer as one undoable transaction.
pub fn perspective_warp(
    doc: &mut Document,
    id: LayerId,
    opts: &PerspectiveWarpOptions,
) -> EngineResult<()> {
    if opts.quads.is_empty() {
        return Err(EngineError::Noop("define at least one perspective plane"));
    }
    if opts.quads.len() > MAX_PERSPECTIVE_QUADS {
        return Err(EngineError::InvalidParameter(
            "too many perspective planes (32 max)".into(),
        ));
    }
    if opts.src_vertices.len() != opts.dst_vertices.len() || opts.src_vertices.len() < 4 {
        return Err(EngineError::InvalidParameter(
            "invalid perspective mesh vertices".into(),
        ));
    }
    for v in opts.src_vertices.iter().chain(&opts.dst_vertices) {
        if !(v[0].is_finite() && v[1].is_finite() && v[0].abs() < 1e7 && v[1].abs() < 1e7) {
            return Err(EngineError::InvalidParameter(
                "perspective vertex out of range".into(),
            ));
        }
    }

    let mut planes = Vec::with_capacity(opts.quads.len());
    for q in &opts.quads {
        if q.iter().any(|&idx| idx >= opts.src_vertices.len()) {
            return Err(EngineError::InvalidParameter(
                "perspective quad vertex index out of range".into(),
            ));
        }
        let sq = [
            opts.src_vertices[q[0]],
            opts.src_vertices[q[1]],
            opts.src_vertices[q[2]],
            opts.src_vertices[q[3]],
        ];
        let dq = [
            opts.dst_vertices[q[0]],
            opts.dst_vertices[q[1]],
            opts.dst_vertices[q[2]],
            opts.dst_vertices[q[3]],
        ];
        if !is_convex_quad(sq) || !is_convex_quad(dq) {
            return Err(EngineError::InvalidParameter(
                "each perspective plane must be a convex quad".into(),
            ));
        }
        let fwd = quad_homography(sq, dq)?;
        let inv = quad_homography(dq, sq)?;
        planes.push(Plane { dst: dq, fwd, inv });
    }

    let rc = editable_raster(doc, id)?.clone();
    let src_bounds = rc
        .pixels
        .content_bounds()
        .translate(rc.offset.0, rc.offset.1);
    if src_bounds.is_empty() {
        return Err(EngineError::Noop("the layer is empty"));
    }

    let canvas = doc.canvas_rect();
    let limit = canvas.inflate(canvas.w.max(canvas.h).max(1024));
    // Estimate output bounds from all destination quad vertices plus forward-mapped layer corners.
    let mut min_x = f64::MAX;
    let mut min_y = f64::MAX;
    let mut max_x = f64::MIN;
    let mut max_y = f64::MIN;
    let mut include = |x: f64, y: f64| {
        if x.is_finite() && y.is_finite() {
            min_x = min_x.min(x);
            min_y = min_y.min(y);
            max_x = max_x.max(x);
            max_y = max_y.max(y);
        }
    };
    for v in &opts.dst_vertices {
        include(v[0], v[1]);
    }
    let corners = [
        Point::new(src_bounds.x as f64, src_bounds.y as f64),
        Point::new(src_bounds.right() as f64, src_bounds.y as f64),
        Point::new(src_bounds.x as f64, src_bounds.bottom() as f64),
        Point::new(src_bounds.right() as f64, src_bounds.bottom() as f64),
    ];
    for c in corners {
        // Map each corner via the nearest plane's forward homography.
        if let Some(pl) = planes.iter().min_by(|a, b| {
            let da = dist2_to_quad([c.x, c.y], a.dst);
            let db = dist2_to_quad([c.x, c.y], b.dst);
            da.total_cmp(&db)
        }) && let Some(q) = safe_apply(&pl.fwd, c)
        {
            include(q.x, q.y);
        }
    }
    let dst_rect = IRect::from_ltrb(
        min_x.floor() as i32 - 1,
        min_y.floor() as i32 - 1,
        max_x.ceil() as i32 + 1,
        max_y.ceil() as i32 + 1,
    )
    .intersect(&limit)
    .union(&canvas.intersect(&src_bounds));

    if dst_rect.is_empty() {
        return Err(EngineError::InvalidParameter(
            "warped layer lies outside the canvas".into(),
        ));
    }
    if src_bounds.area() > MAX_PERSPECTIVE_PIXELS || dst_rect.area() > MAX_PERSPECTIVE_PIXELS {
        return Err(EngineError::InvalidParameter(
            "layer is too large for Perspective Warp (16 MP max)".into(),
        ));
    }

    let mut src = ImageBuf::new(src_bounds)?;
    rc.pixels.read_into(&mut src, rc.offset);

    let mut out = ImageBuf::new(dst_rect)?;
    let out_w = dst_rect.w as usize;
    let filter = opts.filter;
    out.data
        .par_chunks_exact_mut(out_w * 4)
        .enumerate()
        .for_each(|(ry, row)| {
            let y = dst_rect.y as f64 + ry as f64 + 0.5;
            for (rx, px) in row.chunks_exact_mut(4).enumerate() {
                let x = dst_rect.x as f64 + rx as f64 + 0.5;
                if let Some(q) = map_dst_to_src(&planes, [x, y]) {
                    let v = sample(&src, q.x as f32, q.y as f32, filter);
                    px.copy_from_slice(&v);
                }
            }
        });

    let depth = doc.depth();
    let mut new_rc = RasterContent::new(depth);
    new_rc.pixels.write_from(&out, dst_rect, (0, 0));

    doc.transact("Perspective Warp", |d| {
        let l = d.layer_mut(id)?;
        let before = l.affected_bounds(canvas);
        if let Some(r) = l.raster_mut() {
            *r = new_rc;
        }
        let after = l.affected_bounds(canvas);
        d.mark_dirty(before.union(&after).intersect(&canvas));
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use engine_core::pixel::BitDepth;

    #[test]
    fn quad_homography_maps_corners_exactly() {
        let src = [[10.0, 20.0], [110.0, 20.0], [110.0, 120.0], [10.0, 120.0]];
        let dst = [[25.0, 15.0], [105.0, 30.0], [120.0, 115.0], [5.0, 125.0]];
        let h = quad_homography(src, dst).expect("h");
        for (s, d) in src.iter().zip(&dst) {
            let p = h.apply(Point::new(s[0], s[1])).expect("apply");
            assert!((p.x - d[0]).abs() < 1e-6 && (p.y - d[1]).abs() < 1e-6);
        }
    }

    #[test]
    fn two_connected_planes_warp_seamlessly_and_undo() {
        let mut doc = Document::new("Persp", 160, 120, BitDepth::U8).expect("doc");
        let rect = IRect::new(20, 20, 120, 80);
        let mut buf = ImageBuf::new(rect).expect("buf");
        for y in rect.y..rect.bottom() {
            let row = buf.row_mut(y);
            for x in rect.x..rect.right() {
                let i = (x - rect.x) as usize * 4;
                if x < 80 {
                    row[i..i + 4].copy_from_slice(&[1.0, 0.0, 0.0, 1.0]);
                } else {
                    row[i..i + 4].copy_from_slice(&[0.0, 1.0, 0.0, 1.0]);
                }
            }
        }
        let id = doc
            .transact("draw", |d| {
                let id = d.new_raster_layer("L", None)?;
                d.layer_mut(id)?
                    .raster_mut()
                    .expect("r")
                    .pixels
                    .write_from(&buf, rect, (0, 0));
                Ok(id)
            })
            .expect("draw");

        // Two glued planes meeting at x=80; shift the shared seam right to x=95.
        let src_v = vec![
            [20.0, 20.0],
            [80.0, 20.0],
            [80.0, 100.0],
            [20.0, 100.0],
            [140.0, 20.0],
            [140.0, 100.0],
        ];
        let dst_v = vec![
            [20.0, 20.0],
            [95.0, 25.0],
            [95.0, 95.0],
            [20.0, 100.0],
            [140.0, 20.0],
            [140.0, 100.0],
        ];
        perspective_warp(
            &mut doc,
            id,
            &PerspectiveWarpOptions {
                src_vertices: src_v,
                dst_vertices: dst_v,
                quads: vec![[0, 1, 2, 3], [1, 4, 5, 2]],
                filter: Filter::Nearest,
            },
        )
        .expect("warp");
        let rc = doc.layer(id).expect("l").raster().expect("r");
        // x=88 was green before, now red because the seam moved right to x=95.
        let p = rc.pixels.pixel(88, 60);
        assert!(p.r > 0.8 && p.g < 0.2, "expected red at 88,60 got {p:?}");
        // x=110 stays green.
        let q = rc.pixels.pixel(110, 60);
        assert!(q.g > 0.8 && q.r < 0.2, "expected green at 110,60 got {q:?}");
        assert!(doc.undo());
        assert!(
            doc.layer(id)
                .expect("l")
                .raster()
                .expect("r")
                .pixels
                .pixel(88, 60)
                .g
                > 0.8
        );
    }

    #[test]
    fn rejects_non_convex_quad() {
        let mut doc = Document::new("Bad", 64, 64, BitDepth::U8).expect("doc");
        let mut buf = ImageBuf::new(IRect::new(0, 0, 64, 64)).expect("b");
        buf.fill([1.0, 1.0, 1.0, 1.0]);
        let id = doc
            .transact("fill", |d| {
                let id = d.new_raster_layer("L", None)?;
                d.layer_mut(id)?.raster_mut().expect("r").pixels.write_from(
                    &buf,
                    IRect::new(0, 0, 64, 64),
                    (0, 0),
                );
                Ok(id)
            })
            .expect("fill");
        let bow_tie = vec![[10.0, 10.0], [50.0, 50.0], [50.0, 10.0], [10.0, 50.0]];
        assert!(
            perspective_warp(
                &mut doc,
                id,
                &PerspectiveWarpOptions {
                    src_vertices: bow_tie.clone(),
                    dst_vertices: bow_tie,
                    quads: vec![[0, 1, 2, 3]],
                    filter: Filter::Bilinear,
                }
            )
            .is_err()
        );
    }
}
