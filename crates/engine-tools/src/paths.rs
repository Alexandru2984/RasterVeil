//! Paths panel operations and vector masks: path areas as masks, Make
//! Selection, Fill Path, Stroke Path, Make Work Path (selection to path)
//! and the vector mask commands.

use crate::brush::{Stroke, StrokeAssets, StrokeParams, StrokePoint};
use crate::fill::{FillOptions, FillSource, fill_with_mask};
use crate::region::Target;
use engine_core::error::{EngineError, EngineResult};
use engine_core::geom::IRect;
use engine_core::ids::LayerId;
use engine_core::mask::MaskGrid;
use engine_document::layer::PathCmd;
use engine_document::paths::{PathOp, VectorMask, VectorPath};
use engine_document::{Document, LayerMask, Selection};
use engine_selection::CombineMode;
use std::sync::Arc;

const BAND: i32 = 1024;
/// Largest selection area Make Work Path traces (one bit per pixel).
const MAX_TRACE_AREA: u64 = 1 << 28;

/// The area of `path` (with its operations) as a mask over `clip`.
pub fn path_mask(path: &VectorPath, antialias: bool, clip: IRect) -> MaskGrid {
    let mut out = MaskGrid::new(0);
    let Some(bounds) = engine_vector::vector_bounds(path).map(|b| b.intersect(&clip)) else {
        return out;
    };
    // Intersections can only shrink the area; subtractions and exclusions
    // inside the bounds are handled by the coverage.
    let mut y = bounds.y;
    while y < bounds.bottom() {
        let h = BAND.min(bounds.bottom() - y);
        let mut x = bounds.x;
        while x < bounds.right() {
            let w = BAND.min(bounds.right() - x);
            let r = IRect::new(x, y, w, h);
            let cov = engine_vector::vector_coverage(path, r, antialias);
            let bytes: Vec<u8> = cov.iter().map(|v| (v * 255.0).round() as u8).collect();
            out.write_u8(r, &bytes, |_, n| n);
            x += BAND;
        }
        y += BAND;
    }
    out
}

fn feathered(m: MaskGrid, feather: f32, canvas: IRect) -> EngineResult<MaskGrid> {
    if !(feather.is_finite() && (0.0..=1000.0).contains(&feather)) {
        return Err(EngineError::InvalidParameter(
            "invalid feather radius".into(),
        ));
    }
    if feather > 0.0 {
        engine_selection::feather(&m, feather, canvas)
    } else {
        Ok(m)
    }
}

fn validated(path: &VectorPath) -> EngineResult<()> {
    path.validate(engine_vector::MAX_PATH_COMMANDS)?;
    engine_vector::validate_path(&path.commands)
}

/// Make Selection: the path's area combined with the current selection.
pub fn make_selection(
    doc: &mut Document,
    path: &VectorPath,
    mode: CombineMode,
    feather: f32,
    antialias: bool,
) -> EngineResult<()> {
    validated(path)?;
    if path.is_empty() {
        return Err(EngineError::Noop("empty path"));
    }
    let canvas = doc.canvas_rect();
    let mask = feathered(path_mask(path, antialias, canvas), feather, canvas)?;
    let current = doc.selection().mask.clone();
    let combined = engine_selection::combine(current.as_ref(), mask, mode);
    doc.transact("Make Selection", |d| {
        d.set_selection(Selection {
            mask: Some(combined),
        })
    })
}

/// Fill Path: fills the path's area on a layer, its mask or a channel.
pub fn fill_path(
    doc: &mut Document,
    id: LayerId,
    target: Target,
    path: &VectorPath,
    source: &FillSource,
    opts: FillOptions,
    feather: f32,
    antialias: bool,
) -> EngineResult<IRect> {
    validated(path)?;
    let canvas = doc.canvas_rect();
    let mask = feathered(path_mask(path, antialias, canvas), feather, canvas)?;
    let region = mask
        .nonzero_bounds()
        .ok_or(EngineError::Noop("the path covers no pixels"))?;
    fill_with_mask(doc, id, target, "Fill Path", &mask, source, opts, region)
}

/// Points along a subpath, at most `step` apart, closed subpaths returning
/// to their start.
fn subpath_points(cmds: &[PathCmd], step: f64) -> Vec<(f64, f64)> {
    let mut lines = engine_vector::flatten(cmds, 0.1);
    let Some(line) = lines.drain(..).next() else {
        return Vec::new();
    };
    let closed = cmds.iter().any(|c| matches!(c, PathCmd::Close));
    let mut pts: Vec<(f64, f64)> = line.iter().map(|p| (p.x, p.y)).collect();
    if closed && let Some(&first) = pts.first() {
        pts.push(first);
    }
    let mut out = Vec::with_capacity(pts.len());
    for w in pts.windows(2) {
        let ((x0, y0), (x1, y1)) = (w[0], w[1]);
        let n = ((x1 - x0).hypot(y1 - y0) / step).ceil().max(1.0) as usize;
        for i in 0..n {
            let t = i as f64 / n as f64;
            out.push((x0 + (x1 - x0) * t, y0 + (y1 - y0) * t));
        }
    }
    if let Some(&last) = pts.last() {
        out.push(last);
    }
    out
}

/// Stroke Path: paints every subpath with a brush stroke (any painting or
/// retouching tool's parameters). Simulate Pressure tapers each stroke:
/// pressure `sin(π·t)` along its length.
pub fn stroke_path(
    doc: &mut Document,
    id: LayerId,
    path: &VectorPath,
    params: StrokeParams,
    assets: StrokeAssets,
    simulate_pressure: bool,
) -> EngineResult<IRect> {
    validated(path)?;
    if path.is_empty() {
        return Err(EngineError::Noop("empty path"));
    }
    // Long paths are sampled more coarsely so a stroke stays bounded.
    let length: f64 = path
        .subpaths()
        .map(|(_, c)| {
            subpath_points(c, 1e9)
                .windows(2)
                .map(|w| (w[1].0 - w[0].0).hypot(w[1].1 - w[0].1))
                .sum::<f64>()
        })
        .sum();
    let step = (length / 2_000_000.0).max(1.0);
    let mut dirty = IRect::EMPTY;
    doc.begin("Stroke Path");
    let r = (|| {
        for (_, cmds) in path.subpaths() {
            let pts = subpath_points(cmds, step);
            if pts.is_empty() {
                continue;
            }
            let n = pts.len().max(2) - 1;
            let points: Vec<StrokePoint> = pts
                .iter()
                .enumerate()
                .map(|(i, &(x, y))| StrokePoint {
                    x,
                    y,
                    pressure: if simulate_pressure {
                        (std::f64::consts::PI * i as f64 / n as f64).sin().max(0.0) as f32
                    } else {
                        1.0
                    },
                    tilt_x: 0.0,
                    tilt_y: 0.0,
                })
                .collect();
            let mut s = Stroke::begin_with(doc, id, params.clone(), assets.clone())?;
            for chunk in points.chunks(4096) {
                if let Err(e) = s.add_points(doc, chunk) {
                    s.cancel(doc);
                    return Err(e);
                }
            }
            dirty = dirty.union(&s.end(doc)?);
        }
        Ok(())
    })();
    match r {
        Ok(()) => {
            doc.commit();
            Ok(dirty)
        }
        Err(e) => {
            doc.rollback();
            Err(e)
        }
    }
}

// ------------------------------------------------------------ Make Work Path

/// One bit per pixel over a rectangle.
struct Bits {
    w: usize,
    h: usize,
    words: Vec<u64>,
}

impl Bits {
    fn new(w: usize, h: usize) -> Self {
        Bits {
            w,
            h,
            words: vec![0; (w * h).div_ceil(64)],
        }
    }

    fn get(&self, x: isize, y: isize) -> bool {
        if x < 0 || y < 0 || x as usize >= self.w || y as usize >= self.h {
            return false;
        }
        let i = y as usize * self.w + x as usize;
        self.words[i / 64] >> (i % 64) & 1 == 1
    }

    fn set(&mut self, x: usize, y: usize) {
        let i = y * self.w + x;
        self.words[i / 64] |= 1 << (i % 64);
    }
}

const DIRS: [(isize, isize); 4] = [(1, 0), (0, 1), (-1, 0), (0, -1)];

/// Boundary loops between pixels at or above half coverage and the rest,
/// as corner vertices (pixel-corner coordinates relative to the area).
/// Inside pixels are kept on the right, and diagonal neighbours stay apart.
fn trace_loops(inside: &Bits) -> Vec<Vec<(isize, isize)>> {
    let (w, h) = (inside.w, inside.h);
    // Edge visited flags: horizontal edges on top of pixel rows 0..=h and
    // vertical edges left of pixel columns 0..=w.
    let mut seen_h = Bits::new(w, h + 1);
    let mut seen_v = Bits::new(w + 1, h);
    let px = |x: isize, y: isize| inside.get(x, y);
    // Whether an edge leaves vertex (vx, vy) in direction d.
    let leaves = |vx: isize, vy: isize, d: usize| -> bool {
        match d {
            0 => px(vx, vy) && !px(vx, vy - 1),         // east: inside below
            1 => px(vx - 1, vy) && !px(vx, vy),         // south: inside left
            2 => px(vx - 1, vy - 1) && !px(vx - 1, vy), // west: inside above
            _ => px(vx, vy - 1) && !px(vx - 1, vy - 1), // north: inside right
        }
    };
    let mut loops = Vec::new();
    for sy in 0..=h {
        for sx in 0..w {
            // Start on an unvisited east-going edge.
            if seen_h.get(sx as isize, sy as isize) || !leaves(sx as isize, sy as isize, 0) {
                continue;
            }
            let (mut vx, mut vy, mut d) = (sx as isize, sy as isize, 0usize);
            let mut verts = vec![(vx, vy)];
            loop {
                match d {
                    0 => seen_h.set(vx as usize, vy as usize),
                    2 => seen_h.set(vx as usize - 1, vy as usize),
                    1 => seen_v.set(vx as usize, vy as usize),
                    _ => seen_v.set(vx as usize, vy as usize - 1),
                }
                vx += DIRS[d].0;
                vy += DIRS[d].1;
                if (vx, vy) == (sx as isize, sy as isize) {
                    break;
                }
                // Right turn first, then straight, then left.
                let next = [(d + 1) % 4, d, (d + 3) % 4]
                    .into_iter()
                    .find(|&n| leaves(vx, vy, n))
                    .unwrap_or(d);
                if next != d {
                    verts.push((vx, vy));
                }
                d = next;
            }
            // The start is a corner unless the loop arrives going east.
            if d == 0 && verts.len() > 1 {
                verts.remove(0);
            }
            loops.push(verts);
        }
    }
    loops
}

/// Points of a traced loop without the staircase's bias: the midpoints of
/// its unit edges, plus the corners between straight runs of at least two
/// pixels (so rectangles keep their corners). Convex and concave stair
/// corners would pull a simplified outline outward and inward.
fn loop_points(corners: &[(isize, isize)], origin: (f64, f64)) -> Vec<(f64, f64)> {
    let n = corners.len();
    let run = |i: usize| {
        let (a, b) = (corners[i], corners[(i + 1) % n]);
        ((b.0 - a.0).abs() + (b.1 - a.1).abs()) as usize
    };
    let mut out = Vec::new();
    for i in 0..n {
        let (a, b) = (corners[i], corners[(i + 1) % n]);
        let len = run(i);
        if len == 0 {
            continue;
        }
        let d = ((b.0 - a.0).signum() as f64, (b.1 - a.1).signum() as f64);
        let (ax, ay) = (a.0 as f64 + origin.0, a.1 as f64 + origin.1);
        if len >= 2 && run((i + n - 1) % n) >= 2 {
            out.push((ax, ay));
        }
        for k in 0..len {
            let t = k as f64 + 0.5;
            out.push((ax + d.0 * t, ay + d.1 * t));
        }
    }
    out
}

fn perpendicular(p: (f64, f64), a: (f64, f64), b: (f64, f64)) -> f64 {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let len = dx.hypot(dy);
    if len < 1e-12 {
        return (p.0 - a.0).hypot(p.1 - a.1);
    }
    ((p.0 - a.0) * dy - (p.1 - a.1) * dx).abs() / len
}

/// Douglas–Peucker on an open polyline; keeps both ends.
fn simplify(pts: &[(f64, f64)], tol: f64, out: &mut Vec<(f64, f64)>) {
    let mut keep = vec![false; pts.len()];
    keep[0] = true;
    keep[pts.len() - 1] = true;
    let mut stack = vec![(0usize, pts.len() - 1)];
    while let Some((a, b)) = stack.pop() {
        let (mut best, mut at) = (0.0, 0);
        for i in a + 1..b {
            let d = perpendicular(pts[i], pts[a], pts[b]);
            if d > best {
                best = d;
                at = i;
            }
        }
        if best > tol {
            keep[at] = true;
            stack.push((a, at));
            stack.push((at, b));
        }
    }
    out.extend(pts.iter().zip(keep).filter(|(_, k)| *k).map(|(p, _)| *p));
}

/// A closed polygon as a smooth closed path: vertices whose turn is under
/// the corner angle get tangent handles, sharper ones stay corners.
fn smooth_closed(poly: &[(f64, f64)], out: &mut Vec<PathCmd>) {
    const CORNER: f64 = 55.0 * std::f64::consts::PI / 180.0;
    let n = poly.len();
    let at = |i: isize| poly[i.rem_euclid(n as isize) as usize];
    let mut handles = Vec::with_capacity(n);
    for i in 0..n as isize {
        let (p, a, b) = (at(i), at(i - 1), at(i + 1));
        let (u, v) = ((p.0 - a.0, p.1 - a.1), (b.0 - p.0, b.1 - p.1));
        let (lu, lv) = (u.0.hypot(u.1), v.0.hypot(v.1));
        let turn = if lu > 0.0 && lv > 0.0 {
            ((u.0 * v.0 + u.1 * v.1) / (lu * lv))
                .clamp(-1.0, 1.0)
                .acos()
        } else {
            std::f64::consts::PI
        };
        if turn >= CORNER {
            handles.push((p, p));
            continue;
        }
        let (tx, ty) = (b.0 - a.0, b.1 - a.1);
        let lt = tx.hypot(ty).max(1e-12);
        let (tx, ty) = (tx / lt, ty / lt);
        handles.push((
            (p.0 - tx * lu / 3.0, p.1 - ty * lu / 3.0),
            (p.0 + tx * lv / 3.0, p.1 + ty * lv / 3.0),
        ));
    }
    let f = |v: f64| v as f32;
    out.push(PathCmd::MoveTo {
        x: f(poly[0].0),
        y: f(poly[0].1),
    });
    for i in 0..n {
        let j = (i + 1) % n;
        let (p, q) = (poly[i], poly[j]);
        let (c1, c2) = (handles[i].1, handles[j].0);
        if c1 == p && c2 == q {
            out.push(PathCmd::LineTo {
                x: f(q.0),
                y: f(q.1),
            });
        } else {
            out.push(PathCmd::CubicTo {
                x1: f(c1.0),
                y1: f(c1.1),
                x2: f(c2.0),
                y2: f(c2.1),
                x: f(q.0),
                y: f(q.1),
            });
        }
    }
    out.push(PathCmd::Close);
}

/// Make Work Path: the outline of the selection (pixels at least half
/// selected), simplified to within `tolerance` pixels and smoothed into
/// curves. Outlines of holes and islands are separate subpaths combined
/// with Exclude, so the path covers exactly the traced area.
pub fn selection_to_path(doc: &Document, tolerance: f32) -> EngineResult<VectorPath> {
    if !(tolerance.is_finite() && (0.5..=10.0).contains(&tolerance)) {
        return Err(EngineError::InvalidParameter(
            "tolerance must be between 0.5 and 10 pixels".into(),
        ));
    }
    let canvas = doc.canvas_rect();
    let sel = doc
        .selection()
        .mask
        .as_ref()
        .ok_or(EngineError::Noop("no selection"))?;
    let sel = engine_selection::bounded(sel, canvas);
    let Some(r) = sel.nonzero_bounds().map(|b| b.intersect(&canvas)) else {
        return Err(EngineError::Noop("empty selection"));
    };
    if r.area() > MAX_TRACE_AREA {
        return Err(EngineError::InvalidParameter(
            "the selection is too large to turn into a path".into(),
        ));
    }
    let mut inside = Bits::new(r.w as usize, r.h as usize);
    let mut y = r.y;
    while y < r.bottom() {
        let band = IRect::new(r.x, y, r.w, BAND.min(r.bottom() - y));
        let data = sel.read_u8(band);
        for (i, v) in data.iter().enumerate() {
            if *v >= 128 {
                inside.set(i % r.w as usize, (y - r.y) as usize + i / r.w as usize);
            }
        }
        y += BAND;
    }
    let mut path = VectorPath::default();
    let mut poly = Vec::new();
    for lp in trace_loops(&inside) {
        let pts = loop_points(&lp, (r.x as f64, r.y as f64));
        if pts.len() < 3 {
            continue;
        }
        // Simplify the closed loop as an open polyline through its first
        // point and back.
        let mut open = pts.clone();
        open.push(pts[0]);
        poly.clear();
        simplify(&open, tolerance as f64, &mut poly);
        poly.pop();
        if poly.len() < 3 {
            continue;
        }
        smooth_closed(&poly, &mut path.commands);
        path.ops.push(PathOp::Exclude);
        if path.commands.len() > engine_vector::MAX_PATH_COMMANDS {
            return Err(EngineError::InvalidParameter(
                "the selection outline is too complex for a path".into(),
            ));
        }
    }
    if path.is_empty() {
        return Err(EngineError::Noop(
            "the selection is smaller than the tolerance",
        ));
    }
    Ok(path)
}

// ------------------------------------------------------------ vector masks

/// What a new vector mask shows.
#[derive(Clone, Debug)]
pub enum VectorMaskInit {
    RevealAll,
    HideAll,
    Path(VectorPath),
}

pub fn add_vector_mask(doc: &mut Document, id: LayerId, init: VectorMaskInit) -> EngineResult<()> {
    let layer = doc.layer(id).ok_or(EngineError::LayerNotFound(id.0))?;
    if layer.vector_mask.is_some() {
        return Err(EngineError::InvalidParameter(
            "the layer already has a vector mask".into(),
        ));
    }
    if layer.background {
        return Err(EngineError::UnsupportedLayerKind(
            "the background layer cannot have a vector mask",
        ));
    }
    let mask = match init {
        VectorMaskInit::RevealAll => VectorMask::new(VectorPath::default(), true),
        VectorMaskInit::HideAll => VectorMask::new(VectorPath::default(), false),
        VectorMaskInit::Path(p) => {
            validated(&p)?;
            VectorMask::new(p, false)
        }
    };
    doc.transact("Add Vector Mask", |d| {
        d.layer_mut(id)?.vector_mask = Some(mask);
        d.mark_all_dirty();
        Ok(())
    })
}

/// Vector mask settings; `None` fields are kept.
#[derive(Clone, Debug, Default, serde::Deserialize)]
pub struct VectorMaskProps {
    pub path: Option<VectorPath>,
    pub invert: Option<bool>,
    pub enabled: Option<bool>,
    pub linked: Option<bool>,
    pub density: Option<f32>,
    pub feather: Option<f32>,
}

pub fn set_vector_mask(
    doc: &mut Document,
    id: LayerId,
    props: VectorMaskProps,
) -> EngineResult<()> {
    if let Some(p) = &props.path {
        validated(p)?;
    }
    if props.density.is_some_and(|v| !(0.0..=1.0).contains(&v))
        || props
            .feather
            .is_some_and(|v| !(v.is_finite() && (0.0..=1000.0).contains(&v)))
    {
        return Err(EngineError::InvalidParameter(
            "invalid vector mask settings".into(),
        ));
    }
    let label = if props.path.is_some() {
        "Edit Vector Mask"
    } else {
        "Vector Mask Properties"
    };
    doc.transact(label, |d| {
        let l = d.layer_mut(id)?;
        let m = l
            .vector_mask
            .as_mut()
            .ok_or(EngineError::Noop("the layer has no vector mask"))?;
        if let Some(p) = props.path {
            m.path = Arc::new(p);
        }
        if let Some(v) = props.invert {
            m.invert = v;
        }
        if let Some(v) = props.enabled {
            m.enabled = v;
        }
        if let Some(v) = props.linked {
            m.linked = v;
        }
        if let Some(v) = props.density {
            m.density = v;
        }
        if let Some(v) = props.feather {
            m.feather = v;
        }
        d.mark_all_dirty();
        Ok(())
    })
}

pub fn delete_vector_mask(doc: &mut Document, id: LayerId) -> EngineResult<()> {
    if doc.layer(id).and_then(|l| l.vector_mask.as_ref()).is_none() {
        return Err(EngineError::Noop("the layer has no vector mask"));
    }
    doc.transact("Delete Vector Mask", |d| {
        d.layer_mut(id)?.vector_mask = None;
        d.mark_all_dirty();
        Ok(())
    })
}

/// Layer ▸ Rasterize ▸ Vector Mask: the vector mask (density and feather
/// applied) becomes the layer mask, multiplied into an existing one.
pub fn rasterize_vector_mask(doc: &mut Document, id: LayerId) -> EngineResult<()> {
    let layer = doc
        .layer(id)
        .cloned()
        .ok_or(EngineError::LayerNotFound(id.0))?;
    let vm = layer
        .vector_mask
        .clone()
        .ok_or(EngineError::Noop("the layer has no vector mask"))?;
    let canvas = doc.canvas_rect();
    // Outside the canvas: an empty inverted path reveals, anything else
    // hides, times the existing mask's own default.
    let vm_default = if vm.invert && vm.path.is_empty() {
        255u32
    } else {
        0
    };
    let old_default = layer
        .mask
        .as_ref()
        .map_or(255, |m| m.grid.default_value() as u32);
    let mut grid = MaskGrid::new(((vm_default * old_default + 127) / 255) as u8);
    let mut y = canvas.y;
    while y < canvas.bottom() {
        let band = IRect::new(canvas.x, y, canvas.w, BAND.min(canvas.bottom() - y));
        let mut v = engine_render::composite::vector_mask_coverage(&vm, band)?;
        if let Some(m) = &layer.mask {
            // The existing mask, as stored (density and feather stay its own).
            let mut buf = engine_core::buffer::MaskBuf::new(band, 0.0)?;
            m.grid.read_into(&mut buf, m.offset);
            for (a, b) in v.iter_mut().zip(buf.data) {
                *a *= b;
            }
        }
        let bytes: Vec<u8> = v.iter().map(|x| (x * 255.0).round() as u8).collect();
        grid.write_u8(band, &bytes, |_, n| n);
        y += BAND;
    }
    doc.transact("Rasterize Vector Mask", |d| {
        let l = d.layer_mut(id)?;
        let mut m = l.mask.clone().unwrap_or_else(LayerMask::reveal_all);
        m.grid = grid;
        m.offset = (0, 0);
        m.enabled = true;
        if l.mask.is_none() {
            m.density = 1.0;
            m.feather = 0.0;
        }
        l.mask = Some(m);
        l.vector_mask = None;
        d.mark_all_dirty();
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use engine_core::pixel::BitDepth;

    fn doc_with_selection(mask: MaskGrid) -> Document {
        let mut d = Document::new("t", 120, 100, BitDepth::U8).expect("doc");
        d.transact("sel", |d| d.set_selection(Selection { mask: Some(mask) }))
            .expect("select");
        d
    }

    fn area(m: &MaskGrid, r: IRect) -> (u64, Vec<u8>) {
        let data = m.read_u8(r);
        (data.iter().filter(|v| **v >= 128).count() as u64, data)
    }

    #[test]
    fn rectangles_trace_to_exact_line_paths() {
        let canvas = IRect::new(0, 0, 120, 100);
        let sel = engine_selection::rect_selection(IRect::new(10, 20, 30, 40), canvas);
        let d = doc_with_selection(sel.clone());
        let p = selection_to_path(&d, 2.0).expect("path");
        assert_eq!(p.subpath_count(), 1);
        assert!(
            p.commands
                .iter()
                .all(|c| !matches!(c, PathCmd::CubicTo { .. }))
        );
        let back = path_mask(&p, true, canvas);
        assert_eq!(back.read_u8(canvas), sel.read_u8(canvas));
    }

    #[test]
    fn rings_and_circles_trace_within_tolerance() {
        let canvas = IRect::new(0, 0, 120, 100);
        let outer = engine_selection::ellipse_selection(10.0, 5.0, 90.0, 90.0, true, canvas)
            .expect("ellipse");
        let inner = engine_selection::ellipse_selection(35.0, 30.0, 40.0, 40.0, true, canvas)
            .expect("ellipse");
        let island = engine_selection::rect_selection(IRect::new(50, 45, 10, 10), canvas);
        let ring = engine_selection::combine(Some(&outer), inner, CombineMode::Subtract);
        let sel = engine_selection::combine(Some(&ring), island, CombineMode::Add);
        let d = doc_with_selection(sel.clone());
        let p = selection_to_path(&d, 1.0).expect("path");
        assert_eq!(p.subpath_count(), 3);
        let back = path_mask(&p, true, canvas);
        let (n_sel, a) = area(&sel, canvas);
        let (n_path, b) = area(&back, canvas);
        let inside = |x: i32, y: i32| a[(y * 120 + x) as usize] >= 128;
        let mut differ = 0u64;
        for y in 0..100 {
            for x in 0..120 {
                let i = (y * 120 + x) as usize;
                if (a[i] >= 128) == (b[i] >= 128) {
                    continue;
                }
                differ += 1;
                // Every difference lies within the tolerance (plus the
                // pixel grid) of the selection's outline.
                let near = (-2..=2).any(|dy| {
                    (-2..=2).any(|dx| {
                        let (u, v) = ((x + dx).clamp(0, 119), (y + dy).clamp(0, 99));
                        inside(u, v) != inside(x, y)
                    })
                });
                assert!(near, "({x}, {y}) differs away from the outline");
            }
        }
        assert!(
            differ * 100 < n_sel * 3,
            "{differ} of {n_sel} differ ({n_path})"
        );
        // The hole stays empty and the island inside it is selected.
        assert!(b[(50 * 120 + 40) as usize] < 128);
        assert!(b[(50 * 120 + 55) as usize] >= 128);
    }

    #[test]
    fn diagonal_neighbours_trace_separately() {
        let canvas = IRect::new(0, 0, 120, 100);
        let a = engine_selection::rect_selection(IRect::new(10, 10, 10, 10), canvas);
        let b = engine_selection::rect_selection(IRect::new(20, 20, 10, 10), canvas);
        let sel = engine_selection::combine(Some(&a), b, CombineMode::Add);
        let d = doc_with_selection(sel.clone());
        let p = selection_to_path(&d, 0.5).expect("path");
        assert_eq!(p.subpath_count(), 2);
        assert_eq!(
            path_mask(&p, true, canvas).read_u8(canvas),
            sel.read_u8(canvas)
        );
    }

    #[test]
    fn tolerance_is_bounded() {
        let d = doc_with_selection(engine_selection::rect_selection(
            IRect::new(0, 0, 5, 5),
            IRect::new(0, 0, 120, 100),
        ));
        assert!(selection_to_path(&d, 0.1).is_err());
        assert!(selection_to_path(&d, 11.0).is_err());
    }
}
