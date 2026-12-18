//! Geometric transforms of layers, selections and the whole document.
//!
//! Pixel planes are warped by inverse mapping: every destination pixel
//! center is mapped back through the inverse homography and sampled with
//! the chosen interpolation. When the transform shrinks content, several
//! sub-samples per pixel are averaged (up to 4×4) so downscaling does not
//! alias. Work is chunked: each destination chunk reads only the source
//! region its corners map to.
//!
//! Vector-like layers stay editable where the model can represent the
//! transform: smart objects and shapes accept any affine transform, fill
//! gradients are transformed, text accepts translation and uniform scale.
//! Transforms a layer kind cannot represent rasterize it first
//! ([`TransformPolicy::RasterizeUnsupported`]) or fail.

use crate::apply::CHUNK;
use engine_core::buffer::{ImageBuf, MaskBuf};
use engine_core::error::{EngineError, EngineResult};
use engine_core::geom::{Affine, Homography, IRect, Point};
use engine_core::ids::LayerId;
use engine_core::mask::MaskGrid;
use engine_document::Document;
use engine_document::layer::{FillContent, LayerKind, PathCmd, RasterContent};
use engine_filters::resample::{Filter, sample};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TransformPolicy {
    Fail,
    RasterizeUnsupported,
}

/// Returns the affine part when `h` has no projective component.
pub fn as_affine(h: &Homography) -> Option<Affine> {
    let m = &h.m;
    if m[6].abs() > 1e-12 || m[7].abs() > 1e-12 || (m[8] - 1.0).abs() > 1e-12 {
        return None;
    }
    Some(Affine {
        a: m[0],
        c: m[1],
        e: m[2],
        b: m[3],
        d: m[4],
        f: m[5],
    })
}

/// Destination bounds of `src` under `h` (fails if the quad crosses the
/// horizon of a perspective transform).
pub fn map_bounds(h: &Homography, src: IRect) -> EngineResult<IRect> {
    let corners = [
        Point::new(src.x as f64, src.y as f64),
        Point::new(src.right() as f64, src.y as f64),
        Point::new(src.x as f64, src.bottom() as f64),
        Point::new(src.right() as f64, src.bottom() as f64),
    ];
    let m = &h.m;
    let mut pts = Vec::with_capacity(4);
    for p in corners {
        let w = m[6] * p.x + m[7] * p.y + m[8];
        if w <= 1e-9 {
            return Err(EngineError::InvalidParameter(
                "transform folds content behind the viewer".into(),
            ));
        }
        pts.push(
            h.apply(p)
                .ok_or(EngineError::InvalidParameter("degenerate transform".into()))?,
        );
    }
    if pts
        .iter()
        .any(|p| !p.x.is_finite() || !p.y.is_finite() || p.x.abs() > 1e8 || p.y.abs() > 1e8)
    {
        return Err(EngineError::InvalidParameter(
            "transform out of range".into(),
        ));
    }
    Ok(IRect::bounding(&pts))
}

/// Local scale (geometric mean of axis scales) of `h` around `p`.
fn local_scale(h: &Homography, p: Point) -> f64 {
    let (Some(a), Some(b), Some(c)) = (
        h.apply(p),
        h.apply(Point::new(p.x + 1.0, p.y)),
        h.apply(Point::new(p.x, p.y + 1.0)),
    ) else {
        return 1.0;
    };
    let jx = (b.x - a.x, b.y - a.y);
    let jy = (c.x - a.x, c.y - a.y);
    (jx.0 * jy.1 - jx.1 * jy.0).abs().sqrt()
}

/// Warps one destination chunk. `read` returns premultiplied pixels for a
/// source rect; `limit` bounds where source content may exist.
pub fn warp_chunk(
    read: &dyn Fn(IRect) -> EngineResult<ImageBuf>,
    h: &Homography,
    inv: &Homography,
    chunk: IRect,
    limit: IRect,
    filter: Filter,
) -> EngineResult<ImageBuf> {
    let mut out = ImageBuf::new(chunk)?;
    let src_rect = match map_bounds(inv, chunk) {
        Ok(r) => r.inflate(4).intersect(&limit),
        Err(_) => limit,
    };
    if src_rect.is_empty() {
        return Ok(out);
    }
    let src = read(src_rect)?;
    // Supersampling factor from the forward scale at the chunk center.
    let center = inv
        .apply(Point::new(
            chunk.x as f64 + chunk.w as f64 / 2.0,
            chunk.y as f64 + chunk.h as f64 / 2.0,
        ))
        .unwrap_or(Point::new(0.0, 0.0));
    let s = local_scale(h, center);
    let n = if filter == Filter::Nearest || s >= 0.99 {
        1
    } else {
        ((1.0 / s).ceil() as usize).clamp(1, 4)
    };
    let inv_n = 1.0 / n as f64;
    let norm = 1.0 / (n * n) as f32;
    for y in chunk.y..chunk.bottom() {
        let row = out.row_mut(y);
        for (i, px) in row.chunks_exact_mut(4).enumerate() {
            let x = chunk.x + i as i32;
            let mut acc = [0f32; 4];
            for sy in 0..n {
                for sx in 0..n {
                    let p = Point::new(
                        x as f64 + (sx as f64 + 0.5) * inv_n,
                        y as f64 + (sy as f64 + 0.5) * inv_n,
                    );
                    let Some(q) = inv.apply(p) else { continue };
                    let v = sample(&src, q.x as f32, q.y as f32, filter);
                    for k in 0..4 {
                        acc[k] += v[k];
                    }
                }
            }
            for k in 0..4 {
                px[k] = acc[k] * norm;
            }
        }
    }
    Ok(out)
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

/// Maximum extent transformed content may occupy around the canvas.
fn dst_limit(doc: &Document) -> IRect {
    let c = doc.canvas_rect();
    c.inflate(c.w.max(c.h).max(1024))
}

/// Warps raster content in place (whole layer). Returns the dirty region.
fn warp_raster(
    rc: &mut RasterContent,
    h: &Homography,
    filter: Filter,
    limit: IRect,
) -> EngineResult<IRect> {
    let src_bounds = rc
        .pixels
        .content_bounds()
        .translate(rc.offset.0, rc.offset.1);
    if src_bounds.is_empty() {
        return Ok(IRect::EMPTY);
    }
    let inv = h.invert().ok_or(EngineError::InvalidParameter(
        "transform is not invertible".into(),
    ))?;
    let dst = map_bounds(h, src_bounds)?.inflate(1).intersect(&limit);
    let snap = rc.clone();
    let read = |r: IRect| -> EngineResult<ImageBuf> {
        let mut b = ImageBuf::new(r)?;
        snap.pixels.read_into(&mut b, snap.offset);
        Ok(b)
    };
    rc.pixels.clear();
    for chunk in chunks_of(dst) {
        let out = warp_chunk(&read, h, &inv, chunk, src_bounds, filter)?;
        let off = rc.offset;
        rc.pixels.write_from(&out, chunk, off);
    }
    Ok(src_bounds.union(&dst))
}

/// Warps a mask grid (document coordinates after applying `offset`).
/// Returns a new grid with offset (0, 0).
pub fn warp_mask(
    grid: &MaskGrid,
    offset: (i32, i32),
    h: &Homography,
    region: IRect,
    filter: Filter,
) -> EngineResult<MaskGrid> {
    let default = grid.default_value();
    let inv = h.invert().ok_or(EngineError::InvalidParameter(
        "transform is not invertible".into(),
    ))?;
    let mut out = MaskGrid::new(default);
    // Content region: non-default tiles; everything else maps to default.
    let src_bounds = match grid.nonzero_bounds() {
        Some(b) if default == 0 => b.translate(offset.0, offset.1),
        _ => region,
    };
    let dst = if default == 0 {
        map_bounds(h, src_bounds)?.inflate(1).intersect(&region)
    } else {
        region
    };
    let d = default as f32 / 255.0;
    let read = |r: IRect| -> EngineResult<ImageBuf> {
        let mut m = MaskBuf::new(r, 0.0)?;
        grid.read_into(&mut m, offset);
        let mut b = ImageBuf::new(r)?;
        // Encode as "value - default" premultiplied gray with alpha 1 so the
        // area outside the sampled region (transparent) reads as default.
        for (p, v) in b.data.chunks_exact_mut(4).zip(m.data.iter()) {
            p.copy_from_slice(&[*v, *v, *v, 1.0]);
        }
        Ok(b)
    };
    for chunk in chunks_of(dst) {
        let w = warp_chunk(&read, h, &inv, chunk, src_bounds, filter)?;
        let data = w
            .data
            .chunks_exact(4)
            .map(|p| p[0] + d * (1.0 - p[3]))
            .collect();
        out.write_from(&MaskBuf { rect: chunk, data }, chunk, (0, 0));
    }
    Ok(out)
}

/// Maps the points of a path, control points included (exact for affine
/// maps; perspective maps move the control points, as Photoshop does).
pub fn map_path(p: &mut engine_document::VectorPath, h: &Homography) {
    p.map_points(|x, y| {
        h.apply(Point::new(x as f64, y as f64))
            .map_or((x, y), |q| (q.x as f32, q.y as f32))
    });
}

fn transform_path(path: &mut [PathCmd], a: &Affine) {
    let t = |x: &mut f32, y: &mut f32| {
        let p = a.apply(Point::new(*x as f64, *y as f64));
        *x = p.x as f32;
        *y = p.y as f32;
    };
    for c in path.iter_mut() {
        match c {
            PathCmd::MoveTo { x, y } | PathCmd::LineTo { x, y } => t(x, y),
            PathCmd::QuadTo { x1, y1, x, y } => {
                t(x1, y1);
                t(x, y);
            }
            PathCmd::CubicTo {
                x1,
                y1,
                x2,
                y2,
                x,
                y,
            } => {
                t(x1, y1);
                t(x2, y2);
                t(x, y);
            }
            PathCmd::Close => {}
        }
    }
}

/// Transforms one layer (and its linked mask) in place. Must run inside a
/// transaction. Groups transform their descendants.
pub fn transform_layer(
    doc: &mut Document,
    id: LayerId,
    h: &Homography,
    filter: Filter,
    policy: TransformPolicy,
    include_mask: bool,
) -> EngineResult<()> {
    let limit = dst_limit(doc);
    let layer = doc.layer(id).ok_or(EngineError::LayerNotFound(id.0))?;
    if layer.locks.position_locked() {
        return Err(EngineError::LayerLocked);
    }
    let affine = as_affine(h);
    if let LayerKind::Group { children, .. } = &layer.kind {
        let children = children.clone();
        let artboard = layer.is_artboard();
        for c in children {
            transform_layer(doc, c, h, filter, policy, include_mask)?;
        }
        if artboard {
            map_artboard(doc, id, h)?;
        }
    } else {
        // Decide whether the kind can represent the transform.
        let needs_raster = match (&layer.kind, affine) {
            (LayerKind::Text(_), Some(a)) => {
                let uniform =
                    (a.a - a.d).abs() < 1e-9 && a.b.abs() < 1e-12 && a.c.abs() < 1e-12 && a.a > 0.0;
                !uniform
            }
            (LayerKind::Text(_) | LayerKind::Shape(_) | LayerKind::SmartObject(_), None) => true,
            _ => false,
        };
        if needs_raster {
            match policy {
                TransformPolicy::Fail => {
                    return Err(EngineError::UnsupportedLayerKind(
                        "this transform needs the layer to be rasterized first",
                    ));
                }
                TransformPolicy::RasterizeUnsupported => {
                    crate::layers::rasterize_in_place(doc, id)?
                }
            }
        }
        let mut dirty = IRect::EMPTY;
        let canvas = doc.canvas_rect();
        let l = doc.layer_mut(id)?;
        let before = l.affected_bounds(canvas);
        match &mut l.kind {
            LayerKind::Raster(rc) => {
                dirty = warp_raster(rc, h, filter, limit)?;
            }
            LayerKind::SmartObject(s) => {
                let a = affine.ok_or(EngineError::Noop("unreachable"))?;
                s.transform = s.transform.then(&a);
                s.cache_valid = false;
            }
            LayerKind::Shape(s) => {
                let a = affine.ok_or(EngineError::Noop("unreachable"))?;
                transform_path(&mut s.path, &a);
                if let Some(st) = s.stroke.as_mut() {
                    st.width *= a.determinant().abs().sqrt() as f32;
                }
                s.cache_valid = false;
            }
            LayerKind::Text(t) => {
                let a = affine.ok_or(EngineError::Noop("unreachable"))?;
                let p = a.apply(Point::new(t.origin.0 as f64, t.origin.1 as f64));
                t.origin = (p.x as f32, p.y as f32);
                if let Some(tp) = t.path.as_mut() {
                    tp.path.map_points(|x, y| {
                        let q = a.apply(Point::new(x as f64, y as f64));
                        (q.x as f32, q.y as f32)
                    });
                }
                if (a.a - 1.0).abs() > 1e-9 {
                    crate::vector::scale_text(t, a.a as f32);
                    t.cache_valid = false;
                    t.layout = None;
                } else if let Some((dx, dy)) = a.integer_translation() {
                    t.cache.offset.0 += dx;
                    t.cache.offset.1 += dy;
                    if let Some(l) = t.layout.as_mut() {
                        l.bounds[0] += dx as f32;
                        l.bounds[1] += dy as f32;
                    }
                } else {
                    t.cache_valid = false;
                    t.layout = None;
                }
            }
            LayerKind::Fill(FillContent::Gradient(g)) => {
                if let Some(a) = affine {
                    g.start = a.apply(g.start);
                    g.end = a.apply(g.end);
                }
            }
            _ => {}
        }
        if include_mask && let Some(m) = l.mask.as_mut().filter(|m| m.linked) {
            let region = canvas.inflate(canvas.w.max(canvas.h));
            m.grid = warp_mask(&m.grid, m.offset, h, region, Filter::Bilinear)?;
            m.offset = (0, 0);
            dirty = canvas;
        }
        if include_mask && let Some(v) = l.vector_mask.as_mut().filter(|v| v.linked) {
            map_path(std::sync::Arc::make_mut(&mut v.path), h);
            dirty = canvas;
        }
        let after = l.affected_bounds(canvas);
        doc.mark_dirty(before.union(&after).union(&dirty).intersect(&canvas));
    }
    Ok(())
}

/// Moves pixels inside the selection (floating selection semantics):
/// selected content is lifted, transformed and composited over what
/// remains. The selection is transformed too.
pub fn transform_selected_pixels(
    doc: &mut Document,
    id: LayerId,
    h: &Homography,
    filter: Filter,
) -> EngineResult<()> {
    let sel = doc
        .selection()
        .mask
        .clone()
        .ok_or(EngineError::Noop("no selection"))?;
    let canvas = doc.canvas_rect();
    let sel = engine_selection::bounded(&sel, canvas);
    let rc = crate::region::editable_raster(doc, id)?.clone();
    let Some(sel_bounds) = sel.nonzero_bounds() else {
        return Err(EngineError::Noop("empty selection"));
    };
    let inv = h.invert().ok_or(EngineError::InvalidParameter(
        "transform is not invertible".into(),
    ))?;
    let dst = map_bounds(h, sel_bounds)?
        .inflate(1)
        .intersect(&dst_limit(doc));
    let region = dst.union(&sel_bounds);
    let read_lifted = |r: IRect| -> EngineResult<ImageBuf> {
        let mut b = ImageBuf::new(r)?;
        rc.pixels.read_into(&mut b, rc.offset);
        let mut m = MaskBuf::new(r, 0.0)?;
        sel.read_into(&mut m, (0, 0));
        for (p, v) in b.data.chunks_exact_mut(4).zip(m.data.iter()) {
            for c in p.iter_mut() {
                *c *= v;
            }
        }
        Ok(b)
    };
    let mut writes = Vec::new();
    for chunk in chunks_of(region) {
        let moved = warp_chunk(&read_lifted, h, &inv, chunk, sel_bounds, filter)?;
        let mut base = ImageBuf::new(chunk)?;
        rc.pixels.read_into(&mut base, rc.offset);
        let mut m = MaskBuf::new(chunk, 0.0)?;
        sel.read_into(&mut m, (0, 0));
        for ((b, mv), s) in base
            .data
            .chunks_exact_mut(4)
            .zip(moved.data.chunks_exact(4))
            .zip(m.data.iter())
        {
            let k = 1.0 - s;
            let rest = [b[0] * k, b[1] * k, b[2] * k, b[3] * k];
            let r = engine_core::blend::composite_px(
                engine_core::blend::BlendMode::Normal,
                rest,
                [mv[0], mv[1], mv[2], mv[3]],
            );
            b.copy_from_slice(&r);
        }
        writes.push(base);
    }
    let l = doc.layer_mut(id)?;
    let r = l
        .raster_mut()
        .ok_or(EngineError::UnsupportedLayerKind("layer has no pixels"))?;
    let off = r.offset;
    for b in &writes {
        r.pixels.write_from(b, b.rect, off);
    }
    doc.mark_dirty(region.intersect(&canvas));
    let new_sel = warp_mask(&sel, (0, 0), h, dst_limit(doc), Filter::Bilinear)?;
    doc.set_selection(engine_document::Selection {
        mask: Some(new_sel),
    })?;
    Ok(())
}

/// Transforms only the selection outline (Select ▸ Transform Selection).
pub fn transform_selection(doc: &mut Document, h: &Homography) -> EngineResult<()> {
    let canvas = doc.canvas_rect();
    let sel = doc
        .selection()
        .mask
        .clone()
        .ok_or(EngineError::Noop("no selection"))?;
    let sel = engine_selection::bounded(&sel, canvas);
    let new_sel = warp_mask(&sel, (0, 0), h, dst_limit(doc), Filter::Bilinear)?;
    doc.transact("Transform Selection", |d| {
        d.set_selection(engine_document::Selection {
            mask: Some(new_sel),
        })
    })
}

/// Free transform / scale / rotate / skew / distort / perspective of the
/// given layers as one undo step. With an active selection and a single
/// raster layer, only the selected pixels move.
pub fn transform(
    doc: &mut Document,
    ids: &[LayerId],
    h: &Homography,
    filter: Filter,
) -> EngineResult<()> {
    if ids.is_empty() {
        return Err(EngineError::Noop("no layers"));
    }
    if h.m.iter().any(|v| !v.is_finite()) {
        return Err(EngineError::InvalidParameter("invalid transform".into()));
    }
    let floating = doc.selection().is_active()
        && ids.len() == 1
        && doc.layer(ids[0]).is_some_and(|l| l.raster().is_some());
    doc.transact("Free Transform", |d| {
        if floating {
            transform_selected_pixels(d, ids[0], h, filter)
        } else {
            for id in ids {
                transform_layer(d, *id, h, filter, TransformPolicy::Fail, true)?;
            }
            Ok(())
        }
    })
}

/// Move tool. Integer moves of raster layers only change the layer offset
/// (instant, lossless).
pub fn move_layers(doc: &mut Document, ids: &[LayerId], dx: f64, dy: f64) -> EngineResult<()> {
    if !(dx.is_finite() && dy.is_finite()) {
        return Err(EngineError::InvalidParameter("invalid offset".into()));
    }
    let h = Homography::from_affine(&Affine::translate(dx, dy));
    let integer = dx.fract() == 0.0 && dy.fract() == 0.0;
    let floating = doc.selection().is_active()
        && ids.len() == 1
        && doc.layer(ids[0]).is_some_and(|l| l.raster().is_some());
    doc.transact("Move", |d| {
        if floating {
            return transform_selected_pixels(
                d,
                ids[0],
                &h,
                if integer {
                    Filter::Nearest
                } else {
                    Filter::Bilinear
                },
            );
        }
        for id in ids {
            translate_layer(d, *id, dx, dy, integer)?;
        }
        Ok(())
    })
}

/// Translates a layer (recursively for groups).
/// Moves an artboard's rectangle with its group: it becomes the bounding
/// box of its mapped corners (artboards stay axis-aligned).
fn map_artboard(doc: &mut Document, id: LayerId, h: &Homography) -> EngineResult<()> {
    let canvas = doc.canvas_rect();
    let l = doc.layer_mut(id)?;
    let Some(a) = l.artboard.as_mut() else {
        return Ok(());
    };
    let r = a.rect;
    let corners = [
        (r.x, r.y),
        (r.right(), r.y),
        (r.x, r.bottom()),
        (r.right(), r.bottom()),
    ]
    .map(|(x, y)| h.apply(Point::new(x as f64, y as f64)));
    if corners.iter().any(|c| c.is_none()) {
        return Err(EngineError::InvalidParameter(
            "the transform cannot map the artboard".into(),
        ));
    }
    let (mut x0, mut y0, mut x1, mut y1) = (f64::MAX, f64::MAX, f64::MIN, f64::MIN);
    for p in corners.into_iter().flatten() {
        x0 = x0.min(p.x);
        y0 = y0.min(p.y);
        x1 = x1.max(p.x);
        y1 = y1.max(p.y);
    }
    let lim = engine_document::layer::MAX_ARTBOARD_COORD as f64;
    let clamp = |v: f64| v.round().clamp(-lim, lim) as i32;
    let (l0, t0) = (clamp(x0), clamp(y0));
    let mapped = IRect::from_ltrb(l0, t0, clamp(x1).max(l0 + 1), clamp(y1).max(t0 + 1));
    a.rect = mapped;
    doc.mark_dirty(r.union(&mapped).intersect(&canvas));
    Ok(())
}

pub fn translate_layer(
    doc: &mut Document,
    id: LayerId,
    dx: f64,
    dy: f64,
    integer: bool,
) -> EngineResult<()> {
    let canvas = doc.canvas_rect();
    let layer = doc.layer(id).ok_or(EngineError::LayerNotFound(id.0))?;
    if layer.locks.position_locked() {
        return Err(EngineError::LayerLocked);
    }
    if let LayerKind::Group { children, .. } = &layer.kind {
        let artboard = layer.is_artboard();
        for c in children.clone() {
            translate_layer(doc, c, dx, dy, integer)?;
        }
        if artboard {
            let h = Homography::from_affine(&Affine::translate(dx.round(), dy.round()));
            map_artboard(doc, id, &h)?;
        }
        return Ok(());
    }
    if !integer || !matches!(layer.kind, LayerKind::Raster(_)) {
        let h = Homography::from_affine(&Affine::translate(dx, dy));
        return transform_layer(doc, id, &h, Filter::Bilinear, TransformPolicy::Fail, true);
    }
    let (ix, iy) = (dx as i32, dy as i32);
    let l = doc.layer_mut(id)?;
    let before = l.affected_bounds(canvas);
    if let Some(r) = l.raster_mut() {
        r.offset.0 += ix;
        r.offset.1 += iy;
    }
    if let Some(m) = l.mask.as_mut().filter(|m| m.linked) {
        m.offset.0 += ix;
        m.offset.1 += iy;
    }
    if let Some(v) = l.vector_mask.as_mut().filter(|v| v.linked) {
        std::sync::Arc::make_mut(&mut v.path).map_points(|x, y| (x + ix as f32, y + iy as f32));
    }
    let after = l.affected_bounds(canvas);
    let masked = l.mask.is_some() || l.vector_mask.is_some();
    doc.mark_dirty(if masked {
        canvas
    } else {
        before.union(&after).intersect(&canvas)
    });
    Ok(())
}

/// Builds a transform from numeric controls: translate, scale, rotation
/// (degrees) and skew (degrees) around `origin`.
pub fn numeric_transform(
    origin: Point,
    tx: f64,
    ty: f64,
    sx: f64,
    sy: f64,
    rotate_deg: f64,
    skew_x_deg: f64,
    skew_y_deg: f64,
) -> EngineResult<Homography> {
    if [
        origin.x, origin.y, tx, ty, sx, sy, rotate_deg, skew_x_deg, skew_y_deg,
    ]
    .iter()
    .any(|v| !v.is_finite())
        || sx.abs() < 1e-6
        || sy.abs() < 1e-6
        || skew_x_deg.abs() >= 89.0
        || skew_y_deg.abs() >= 89.0
    {
        return Err(EngineError::InvalidParameter(
            "invalid transform values".into(),
        ));
    }
    let a = Affine::translate(-origin.x, -origin.y)
        .then(&Affine::scale(sx, sy))
        .then(&Affine::skew(
            skew_x_deg.to_radians().tan(),
            skew_y_deg.to_radians().tan(),
        ))
        .then(&Affine::rotate(rotate_deg.to_radians()))
        .then(&Affine::translate(origin.x + tx, origin.y + ty));
    Ok(Homography::from_affine(&a))
}

/// Distort/perspective: maps the corners of `src` (a rectangle) to `quad`
/// (top-left, top-right, bottom-right, bottom-left).
pub fn quad_transform(src: IRect, quad: [Point; 4]) -> EngineResult<Homography> {
    let s = [
        Point::new(src.x as f64, src.y as f64),
        Point::new(src.right() as f64, src.y as f64),
        Point::new(src.right() as f64, src.bottom() as f64),
        Point::new(src.x as f64, src.bottom() as f64),
    ];
    Homography::from_quad(&s, &quad).ok_or(EngineError::InvalidParameter(
        "invalid quadrilateral".into(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use engine_core::pixel::BitDepth;
    use engine_document::Selection;

    fn doc_square() -> (Document, LayerId) {
        let mut doc = Document::new("t", 100, 100, BitDepth::U8).expect("doc");
        let id = doc
            .transact("l", |d| {
                let id = d.new_raster_layer("L", None)?;
                let r = IRect::new(10, 20, 30, 10);
                let mut b = ImageBuf::new(r)?;
                b.fill([1.0, 0.0, 0.0, 1.0]);
                d.layer_mut(id)?
                    .raster_mut()
                    .expect("r")
                    .pixels
                    .write_from(&b, r, (0, 0));
                Ok(id)
            })
            .expect("layer");
        (doc, id)
    }

    fn alpha(doc: &Document, id: LayerId, x: i32, y: i32) -> u8 {
        doc.layer(id)
            .and_then(|l| l.raster())
            .map(|r| r.pixels.pixel(x - r.offset.0, y - r.offset.1).to_u8()[3])
            .unwrap_or(0)
    }

    #[test]
    fn integer_move_is_offset_only() {
        let (mut doc, id) = doc_square();
        let tiles_before = doc
            .layer(id)
            .and_then(|l| l.raster())
            .map(|r| r.pixels.clone())
            .expect("r");
        move_layers(&mut doc, &[id], 5.0, -3.0).expect("move");
        let r = doc.layer(id).and_then(|l| l.raster()).expect("r");
        assert!(r.pixels.shares_all_tiles(&tiles_before));
        assert_eq!(alpha(&doc, id, 15, 17), 255);
        assert_eq!(alpha(&doc, id, 14, 17), 0);
    }

    #[test]
    fn rotation_by_90_is_exact_with_nearest() {
        let (mut doc, id) = doc_square();
        let c = Point::new(50.0, 50.0);
        let h = numeric_transform(c, 0.0, 0.0, 1.0, 1.0, 90.0, 0.0, 0.0).expect("h");
        transform(&mut doc, &[id], &h, Filter::Nearest).expect("transform");
        // Rect (10..40, 20..30) rotated 90° clockwise (y down) around (50,50) → (70..80, 10..40).
        assert_eq!(alpha(&doc, id, 75, 25), 255);
        assert_eq!(alpha(&doc, id, 70, 10), 255);
        assert_eq!(alpha(&doc, id, 79, 39), 255);
        assert_eq!(alpha(&doc, id, 69, 25), 0);
        assert_eq!(alpha(&doc, id, 80, 25), 0);
        assert_eq!(alpha(&doc, id, 25, 25), 0);
    }

    #[test]
    fn downscale_preserves_coverage() {
        let (mut doc, id) = doc_square();
        let h = numeric_transform(Point::new(10.0, 20.0), 0.0, 0.0, 0.25, 0.25, 0.0, 0.0, 0.0)
            .expect("h");
        transform(&mut doc, &[id], &h, Filter::Bicubic).expect("transform");
        // 30×10 → 7.5×2.5 starting at (10,20).
        assert!(alpha(&doc, id, 12, 21) > 250);
        let edge = alpha(&doc, id, 17, 21);
        assert!(edge > 60 && edge < 200, "{edge}");
    }

    #[test]
    fn floating_selection_moves_only_selected_pixels() {
        let (mut doc, id) = doc_square();
        doc.transact("s", |d| {
            let mut m = MaskGrid::new(0);
            m.fill_rect(IRect::new(10, 20, 10, 10), 255);
            d.set_selection(Selection { mask: Some(m) })
        })
        .expect("sel");
        move_layers(&mut doc, &[id], 0.0, 40.0).expect("move");
        assert_eq!(alpha(&doc, id, 15, 25), 0);
        assert_eq!(alpha(&doc, id, 15, 65), 255);
        assert_eq!(alpha(&doc, id, 30, 25), 255);
        assert_eq!(
            doc.selection().mask.as_ref().map(|m| m.get(15, 65)),
            Some(255)
        );
        doc.undo();
        assert_eq!(alpha(&doc, id, 15, 25), 255);
    }

    #[test]
    fn perspective_quad_maps_corners() {
        let h = quad_transform(
            IRect::new(0, 0, 100, 100),
            [
                Point::new(10.0, 0.0),
                Point::new(90.0, 0.0),
                Point::new(100.0, 100.0),
                Point::new(0.0, 100.0),
            ],
        )
        .expect("quad");
        let p = h.apply(Point::new(100.0, 0.0)).expect("p");
        assert!((p.x - 90.0).abs() < 1e-6 && p.y.abs() < 1e-6);
        assert!(map_bounds(&h, IRect::new(0, 0, 100, 100)).is_ok());
    }
}
