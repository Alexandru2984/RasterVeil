//! Gradient-domain retouching: Poisson (seamless) blending and the Patch
//! tool.
//!
//! [`poisson_blend`] solves `Δf = Δg` inside the region Ω with the
//! destination as the Dirichlet boundary (Pérez et al. 2003) using
//! successive over-relaxation, starting from the source shifted by the
//! mean boundary difference (which converges much faster than starting
//! from the source itself).

use crate::apply::process_region;
use crate::content_aware;
use crate::region::{Target, editable_raster, read_pixels};
use engine_core::buffer::{ImageBuf, MaskBuf};
use engine_core::error::{EngineError, EngineResult};
use engine_core::geom::IRect;
use engine_core::ids::LayerId;
use engine_document::{Document, Selection};
use engine_filters::Halo;
use serde::{Deserialize, Serialize};

/// Largest region (pixels) solved with Poisson blending.
pub const MAX_POISSON_PIXELS: u64 = 4_000_000;

/// Seamlessly blends `src` into `dst` where `inside[i]` is true. All
/// buffers cover the same rect; pixels on the rect border are treated as
/// boundary. Returns the number of iterations used.
pub fn poisson_blend(
    dst: &mut ImageBuf,
    src: &ImageBuf,
    inside: &[bool],
    max_iter: usize,
    tol: f32,
) -> usize {
    let w = dst.width();
    let h = dst.height();
    if w < 3 || h < 3 {
        return 0;
    }
    let idx = |x: usize, y: usize| y * w + x;
    let interior =
        |x: usize, y: usize| x > 0 && y > 0 && x + 1 < w && y + 1 < h && inside[idx(x, y)];
    // Initial guess: source + mean(dst - src) over the boundary ring.
    let mut diff = [0f64; 4];
    let mut n = 0.0;
    for y in 0..h {
        for x in 0..w {
            if interior(x, y) {
                continue;
            }
            let near = [(1i32, 0i32), (-1, 0), (0, 1), (0, -1)]
                .iter()
                .any(|(dx, dy)| {
                    let (nx, ny) = (x as i32 + dx, y as i32 + dy);
                    nx >= 0
                        && ny >= 0
                        && (nx as usize) < w
                        && (ny as usize) < h
                        && interior(nx as usize, ny as usize)
                });
            if near {
                let i = idx(x, y) * 4;
                for k in 0..4 {
                    diff[k] += (dst.data[i + k] - src.data[i + k]) as f64;
                }
                n += 1.0;
            }
        }
    }
    if n == 0.0 {
        return 0;
    }
    for d in diff.iter_mut() {
        *d /= n;
    }
    let mut f = dst.data.clone();
    for y in 0..h {
        for x in 0..w {
            if interior(x, y) {
                let i = idx(x, y) * 4;
                for k in 0..4 {
                    f[i + k] = src.data[i + k] + diff[k] as f32;
                }
            }
        }
    }
    let omega = 1.9f32;
    let mut iters = 0;
    for it in 0..max_iter {
        iters = it + 1;
        let mut max_delta = 0f32;
        for y in 1..h - 1 {
            for x in 1..w - 1 {
                if !inside[idx(x, y)] {
                    continue;
                }
                let i = idx(x, y) * 4;
                let nb = [
                    idx(x + 1, y) * 4,
                    idx(x - 1, y) * 4,
                    idx(x, y + 1) * 4,
                    idx(x, y - 1) * 4,
                ];
                for k in 0..4 {
                    let mut sum = 0f32;
                    let mut lap = 4.0 * src.data[i + k];
                    for j in nb {
                        sum += f[j + k];
                        lap -= src.data[j + k];
                    }
                    let new = (sum + lap) / 4.0;
                    let delta = new - f[i + k];
                    f[i + k] += omega * delta;
                    max_delta = max_delta.max(delta.abs());
                }
            }
        }
        if max_delta < tol {
            break;
        }
    }
    // Restore the premultiplied invariant.
    for p in f.chunks_exact_mut(4) {
        p[3] = p[3].clamp(0.0, 1.0);
        for k in 0..3 {
            p[k] = p[k].clamp(0.0, p[3]);
        }
    }
    dst.data = f;
    iters
}

/// Patch tool ("source" mode): the selection marks the area to repair;
/// texture comes from the same area shifted by `(dx, dy)` and is blended
/// seamlessly. Soft selection edges blend the result with the original.
pub fn patch(doc: &mut Document, id: LayerId, dx: i32, dy: i32) -> EngineResult<()> {
    let canvas = doc.canvas_rect();
    let sel = doc
        .selection()
        .mask
        .clone()
        .ok_or(EngineError::Noop("make a selection of the area to patch"))?;
    let sel = engine_selection::bounded(&sel, canvas);
    let bounds = sel
        .nonzero_bounds()
        .ok_or(EngineError::Noop("empty selection"))?;
    let rect = bounds.inflate(2).intersect(&canvas);
    if rect.area() > MAX_POISSON_PIXELS {
        return Err(EngineError::InvalidParameter(
            "patch area too large (4 MP max)".into(),
        ));
    }
    let src_rect = rect.translate(dx, dy);
    if !canvas.contains_rect(&src_rect) {
        return Err(EngineError::InvalidParameter(
            "patch source must lie inside the canvas".into(),
        ));
    }
    let rc = editable_raster(doc, id)?.clone();
    let mut dst = ImageBuf::new(rect)?;
    rc.pixels.read_into(&mut dst, rc.offset);
    let orig = dst.clone();
    let mut src = ImageBuf::new(src_rect)?;
    rc.pixels.read_into(&mut src, rc.offset);
    src.rect = rect;
    let mut m = MaskBuf::new(rect, 0.0)?;
    sel.read_into(&mut m, (0, 0));
    let inside: Vec<bool> = m.data.iter().map(|v| *v > 0.0).collect();
    poisson_blend(&mut dst, &src, &inside, 2000, 1e-4);
    for ((o, d), v) in orig
        .data
        .chunks_exact(4)
        .zip(dst.data.chunks_exact_mut(4))
        .zip(m.data.iter())
    {
        for k in 0..4 {
            d[k] = o[k] + (d[k] - o[k]) * v;
        }
    }
    doc.transact("Patch", |d| {
        let l = d.layer_mut(id)?;
        let r = l
            .raster_mut()
            .ok_or(EngineError::UnsupportedLayerKind("layer has no pixels"))?;
        let off = r.offset;
        r.pixels.write_from(&dst, rect, off);
        d.mark_dirty(rect);
        Ok(())
    })
}

/// Classical diffusion inpainting of the selected area (no texture
/// synthesis): solves Laplace's equation with the surrounding pixels as
/// boundary. Useful for small defects (dust, wires).
pub fn inpaint_diffuse(doc: &mut Document, id: LayerId) -> EngineResult<()> {
    let canvas = doc.canvas_rect();
    let sel = doc
        .selection()
        .mask
        .clone()
        .ok_or(EngineError::Noop("select the area to repair"))?;
    let sel = engine_selection::bounded(&sel, canvas);
    let bounds = sel
        .nonzero_bounds()
        .ok_or(EngineError::Noop("empty selection"))?;
    let rect = bounds.inflate(2).intersect(&canvas);
    if rect.area() > MAX_POISSON_PIXELS {
        return Err(EngineError::InvalidParameter(
            "area too large (4 MP max)".into(),
        ));
    }
    let rc = editable_raster(doc, id)?.clone();
    let mut dst = ImageBuf::new(rect)?;
    rc.pixels.read_into(&mut dst, rc.offset);
    let zero = ImageBuf::new(rect)?;
    let mut m = MaskBuf::new(rect, 0.0)?;
    sel.read_into(&mut m, (0, 0));
    let inside: Vec<bool> = m.data.iter().map(|v| *v > 0.0).collect();
    // With a zero source the guidance field vanishes: Δf = 0. Start from
    // the boundary mean (the solver's initial guess does exactly that).
    poisson_blend(&mut dst, &zero, &inside, 4000, 1e-5);
    doc.transact("Repair", |d| {
        let l = d.layer_mut(id)?;
        let r = l
            .raster_mut()
            .ok_or(EngineError::UnsupportedLayerKind("layer has no pixels"))?;
        let off = r.offset;
        r.pixels.write_from(&dst, rect, off);
        d.mark_dirty(rect);
        Ok(())
    })
}

/// Where content-aware fill takes its texture from.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SamplingArea {
    /// A band around the selection, as wide as the selection's longer side
    /// (at least 64 pixels).
    #[default]
    Around,
    /// The whole canvas.
    Canvas,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ContentAwareFill {
    #[serde(default)]
    pub sampling: SamplingArea,
    /// Samples the composite of all visible layers instead of the layer.
    #[serde(default)]
    pub sample_all_layers: bool,
    /// Writes the result to a new layer above the layer.
    #[serde(default)]
    pub new_layer: bool,
    /// Varies the result: each seed gives another valid fill.
    #[serde(default)]
    pub seed: u64,
}

/// Edit ▸ Content-Aware Fill: replaces the selection with texture
/// synthesized from the rest of the image (see [`content_aware`]). Soft
/// selection edges blend the result with the original. Returns the layer
/// written, which is a new one with `new_layer`.
pub fn content_aware_fill(
    doc: &mut Document,
    id: LayerId,
    opts: &ContentAwareFill,
) -> EngineResult<LayerId> {
    let canvas = doc.canvas_rect();
    let sel = doc
        .selection()
        .mask
        .clone()
        .ok_or(EngineError::Noop("select the area to fill"))?;
    let sel = engine_selection::bounded(&sel, canvas);
    let bounds = sel
        .nonzero_bounds()
        .ok_or(EngineError::Noop("empty selection"))?
        .intersect(&canvas);
    let rect = sampling_rect(bounds, canvas, opts.sampling)?;
    let mut buf = if opts.sample_all_layers {
        engine_render::composite_region(doc, rect, &engine_render::CompositeOptions::default())?
    } else {
        read_pixels(editable_raster(doc, id)?, rect)?
    };
    let mut m = MaskBuf::new(rect, 0.0)?;
    sel.read_into(&mut m, (0, 0));
    let hole: Vec<bool> = m.data.iter().map(|v| *v > 0.5 / 255.0).collect();
    let mut px: Vec<[f32; 4]> = buf
        .data
        .chunks_exact(4)
        .map(|c| [c[0], c[1], c[2], c[3]])
        .collect();
    let source = vec![true; px.len()];
    content_aware::complete(
        &mut px,
        rect.w as usize,
        rect.h as usize,
        &hole,
        &source,
        opts.seed,
    )?;
    for (d, p) in buf.data.chunks_exact_mut(4).zip(&px) {
        d.copy_from_slice(p);
    }
    doc.transact("Content-Aware Fill", |d| {
        let target = if opts.new_layer {
            let l = d.new_raster_layer("Content-Aware Fill", Some(id))?;
            d.active_layer = Some(l);
            l
        } else {
            id
        };
        process_region(
            d,
            target,
            Target::Pixels,
            bounds,
            Halo::Pixels(0),
            true,
            &|_, out| buf.crop(out),
        )?;
        Ok(target)
    })
}

/// The area content-aware fill works on: the selection and the region it
/// samples, within [`content_aware::MAX_PIXELS`].
fn sampling_rect(bounds: IRect, canvas: IRect, area: SamplingArea) -> EngineResult<IRect> {
    let max = content_aware::MAX_PIXELS as i64;
    let too_large = || {
        EngineError::InvalidParameter(format!(
            "selection too large for content-aware fill ({} MP max)",
            content_aware::MAX_PIXELS >> 20
        ))
    };
    if bounds.area() as i64 > max {
        return Err(too_large());
    }
    match area {
        SamplingArea::Canvas if canvas.area() as i64 <= max => Ok(canvas),
        SamplingArea::Canvas => Err(EngineError::InvalidParameter(format!(
            "canvas too large to sample whole ({} MP max): sample around the selection",
            content_aware::MAX_PIXELS >> 20
        ))),
        SamplingArea::Around => {
            let mut band = bounds.w.max(bounds.h).max(64);
            loop {
                let r = bounds.inflate(band).intersect(&canvas);
                if r.area() as i64 <= max || band <= 8 {
                    return if r.area() as i64 <= max {
                        Ok(r)
                    } else {
                        Err(too_large())
                    };
                }
                band = band * 3 / 4;
            }
        }
    }
}

/// Mode of the Content-Aware Move tool.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ContentAwareMoveMode {
    #[default]
    Move,
    Extend,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ContentAwareMoveOptions {
    pub mode: ContentAwareMoveMode,
    /// Structure adherence (1–7; higher preserves the moved selection's edge strictly).
    pub structure: u8,
    /// Color adaptation strength (0–10; 0 keeps original color, 10 full Poisson adaptation).
    pub color: u8,
    /// Sample all visible layers when filling the vacated hole.
    pub sample_all_layers: bool,
    pub seed: u64,
}

impl Default for ContentAwareMoveOptions {
    fn default() -> Self {
        Self {
            mode: ContentAwareMoveMode::Move,
            structure: 4,
            color: 4,
            sample_all_layers: false,
            seed: 0,
        }
    }
}

/// Content-Aware Move / Extend tool.
///
/// Moves (or extends/copies) the selected region by `(dx, dy)`. In `Move`
/// mode the vacated source hole is completed with multiscale PatchMatch
/// (`content_aware::complete`); in both modes the placed object is adapted
/// into its new surroundings with gradient-domain Poisson blending weighted
/// by `color / 10` and edge feathering controlled by `structure`.
pub fn content_aware_move(
    doc: &mut Document,
    id: LayerId,
    dx: i32,
    dy: i32,
    opts: &ContentAwareMoveOptions,
) -> EngineResult<()> {
    if dx == 0 && dy == 0 {
        return Err(EngineError::Noop("move offset is zero"));
    }
    if !(1..=7).contains(&opts.structure) {
        return Err(EngineError::InvalidParameter(
            "structure must be between 1 and 7".into(),
        ));
    }
    if opts.color > 10 {
        return Err(EngineError::InvalidParameter(
            "color adaptation must be between 0 and 10".into(),
        ));
    }
    let canvas = doc.canvas_rect();
    let sel_mask = doc
        .selection()
        .mask
        .clone()
        .ok_or(EngineError::Noop("select an object to move"))?;
    let sel = engine_selection::bounded(&sel_mask, canvas);
    let src_bounds = sel
        .nonzero_bounds()
        .ok_or(EngineError::Noop("empty selection"))?;
    let dst_bounds = src_bounds.translate(dx, dy).intersect(&canvas);
    if dst_bounds.is_empty() {
        return Err(EngineError::InvalidParameter(
            "destination lies outside the canvas".into(),
        ));
    }
    let rc = editable_raster(doc, id)?.clone();

    // Capture the selected object and its mask at source coordinates before filling.
    let mut obj_px = ImageBuf::new(src_bounds)?;
    rc.pixels.read_into(&mut obj_px, rc.offset);
    let mut obj_mask = MaskBuf::new(src_bounds, 0.0)?;
    sel.read_into(&mut obj_mask, (0, 0));

    // Work region covering both source and destination plus context margin.
    let both = src_bounds.union(&dst_bounds);
    let work = sampling_rect(both, canvas, SamplingArea::Around)?;
    let w = work.w as usize;
    let h = work.h as usize;
    let mut layer_buf = ImageBuf::new(work)?;
    rc.pixels.read_into(&mut layer_buf, rc.offset);

    // 1. In Move mode, fill the vacated source hole using PatchMatch.
    if opts.mode == ContentAwareMoveMode::Move {
        let mut fill_src = if opts.sample_all_layers {
            engine_render::composite_region(doc, work, &engine_render::CompositeOptions::default())?
        } else {
            layer_buf.clone()
        };
        let mut px: Vec<[f32; 4]> = fill_src
            .data
            .chunks_exact(4)
            .map(|c| [c[0], c[1], c[2], c[3]])
            .collect();
        let mut hole = vec![false; w * h];
        let mut dst_footprint = vec![false; w * h];
        for y in src_bounds.y..src_bounds.bottom() {
            for x in src_bounds.x..src_bounds.right() {
                let m = obj_mask.get(x, y);
                if m > 0.0 {
                    let wx = (x - work.x) as usize;
                    let wy = (y - work.y) as usize;
                    hole[wy * w + wx] = true;
                    let tx = x + dx;
                    let ty = y + dy;
                    if work.contains(tx, ty) {
                        dst_footprint[((ty - work.y) as usize) * w + ((tx - work.x) as usize)] =
                            true;
                    }
                }
            }
        }
        // Dilate hole by 1 px so the fringe around the moved object heals cleanly.
        let mut dilated = hole.clone();
        for y in 0..h {
            for x in 0..w {
                if !hole[y * w + x] {
                    continue;
                }
                for (ox, oy) in [(-1isize, 0), (1, 0), (0, -1), (0, 1)] {
                    let nx = x as isize + ox;
                    let ny = y as isize + oy;
                    if nx >= 0 && ny >= 0 && (nx as usize) < w && (ny as usize) < h {
                        dilated[ny as usize * w + nx as usize] = true;
                    }
                }
            }
        }
        let source_avoid_dst: Vec<bool> = dilated
            .iter()
            .zip(&dst_footprint)
            .map(|(&hl, &df)| !hl && !df)
            .collect();
        let source = if source_avoid_dst.iter().filter(|&&s| s).count() >= 64 {
            source_avoid_dst
        } else {
            dilated.iter().map(|&hl| !hl).collect()
        };
        content_aware::complete(&mut px, w, h, &dilated, &source, opts.seed)?;
        for (dst, c) in fill_src.data.chunks_exact_mut(4).zip(&px) {
            dst.copy_from_slice(c);
        }
        // Copy healed pixels back into layer_buf where the hole was (softly at selection edge).
        for y in work.y..work.bottom() {
            for x in work.x..work.right() {
                let idx = ((y - work.y) as usize) * w + ((x - work.x) as usize);
                if dilated[idx] {
                    let a = if src_bounds.contains(x, y) {
                        obj_mask.get(x, y).max(if hole[idx] { 1.0 } else { 0.5 })
                    } else {
                        0.5
                    };
                    let o = layer_buf.get(x, y);
                    let f = fill_src.get(x, y);
                    layer_buf.set(
                        x,
                        y,
                        [
                            o[0] + (f[0] - o[0]) * a,
                            o[1] + (f[1] - o[1]) * a,
                            o[2] + (f[2] - o[2]) * a,
                            o[3] + (f[3] - o[3]) * a,
                        ],
                    );
                }
            }
        }
    }

    // 2. Place and seamlessly adapt the moved object at `dst_bounds`.
    let place_rect = dst_bounds.inflate(2).intersect(&work);
    if place_rect.area() > MAX_POISSON_PIXELS {
        return Err(EngineError::InvalidParameter(
            "selected object is too large for Content-Aware Move (4 MP max)".into(),
        ));
    }
    let pw = place_rect.w as usize;
    let ph = place_rect.h as usize;
    let mut bg = ImageBuf::new(place_rect)?;
    let mut fg = ImageBuf::new(place_rect)?;
    let mut alpha_map = vec![0.0f32; pw * ph];
    let mut inside = vec![false; pw * ph];

    for y in place_rect.y..place_rect.bottom() {
        for x in place_rect.x..place_rect.right() {
            let b = layer_buf.get(x, y);
            bg.set(x, y, b);
            let sx = x - dx;
            let sy = y - dy;
            if src_bounds.contains(sx, sy) {
                let m = obj_mask.get(sx, sy);
                if m > 0.0 {
                    fg.set(x, y, obj_px.get(sx, sy));
                    let pi = ((y - place_rect.y) as usize) * pw + ((x - place_rect.x) as usize);
                    alpha_map[pi] = m;
                    inside[pi] = true;
                    continue;
                }
            }
            fg.set(x, y, b);
        }
    }

    let mut adapted = bg.clone();
    let color_t = opts.color as f32 / 10.0;
    if color_t > 0.0 {
        poisson_blend(&mut adapted, &fg, &inside, 1500, 1e-4);
    }

    // Structure (1..=7) softens the outer boundary slightly when lower, keeps crisp when 7.
    let feather_passes = (7 - opts.structure) as usize;
    if feather_passes > 0 {
        let mut tmp = alpha_map.clone();
        for _ in 0..feather_passes {
            for y in 1..ph.saturating_sub(1) {
                for x in 1..pw.saturating_sub(1) {
                    let i = y * pw + x;
                    if !inside[i] {
                        continue;
                    }
                    let avg = (alpha_map[i] * 4.0
                        + alpha_map[i - 1]
                        + alpha_map[i + 1]
                        + alpha_map[i - pw]
                        + alpha_map[i + pw])
                        / 8.0;
                    tmp[i] = avg;
                }
            }
            alpha_map.copy_from_slice(&tmp);
        }
    }

    for y in place_rect.y..place_rect.bottom() {
        for x in place_rect.x..place_rect.right() {
            let pi = ((y - place_rect.y) as usize) * pw + ((x - place_rect.x) as usize);
            let m = alpha_map[pi];
            if m <= 0.0 {
                continue;
            }
            let b = bg.get(x, y);
            let d = fg.get(x, y);
            let a = adapted.get(x, y);
            let mut blended = [0.0f32; 4];
            for k in 0..4 {
                let placed = d[k] + (a[k] - d[k]) * color_t;
                blended[k] = b[k] + (placed - b[k]) * m;
            }
            layer_buf.set(x, y, blended);
        }
    }

    // Shift the active selection mask by `(dx, dy)` to follow the moved/extended object.
    let mut new_sel_buf = MaskBuf::new(dst_bounds, 0.0)?;
    for y in dst_bounds.y..dst_bounds.bottom() {
        for x in dst_bounds.x..dst_bounds.right() {
            let sx = x - dx;
            let sy = y - dy;
            if src_bounds.contains(sx, sy) {
                new_sel_buf.set(x, y, obj_mask.get(sx, sy));
            }
        }
    }
    let mut new_sel = engine_core::mask::MaskGrid::new(0);
    new_sel.write_from(&new_sel_buf, dst_bounds, (0, 0));

    let label = match opts.mode {
        ContentAwareMoveMode::Move => "Content-Aware Move",
        ContentAwareMoveMode::Extend => "Content-Aware Extend",
    };
    doc.transact(label, |d| {
        let l = d.layer_mut(id)?;
        let r = l
            .raster_mut()
            .ok_or(EngineError::UnsupportedLayerKind("layer has no pixels"))?;
        let off = r.offset;
        r.pixels.write_from(&layer_buf, work, off);
        d.set_selection(Selection {
            mask: Some(new_sel),
        })?;
        d.mark_dirty(work);
        Ok(())
    })
}

/// Clears the selection after a destructive retouch if requested.
pub fn deselect(doc: &mut Document) -> EngineResult<()> {
    doc.transact("Deselect", |d| d.set_selection(Selection::none()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use engine_core::geom::IRect;
    use engine_core::mask::MaskGrid;
    use engine_core::pixel::BitDepth;

    #[test]
    fn poisson_matches_boundary_and_keeps_gradients() {
        let r = IRect::new(0, 0, 40, 40);
        let mut dst = ImageBuf::new(r).expect("alloc");
        dst.fill([0.8, 0.8, 0.8, 1.0]);
        let mut src = ImageBuf::new(r).expect("alloc");
        // Dark source with a bright 3×3 detail in the middle.
        src.fill([0.2, 0.2, 0.2, 1.0]);
        for y in 19..22 {
            for x in 19..22 {
                src.set(x, y, [0.5, 0.5, 0.5, 1.0]);
            }
        }
        let inside: Vec<bool> = (0..1600)
            .map(|i| (5..35).contains(&(i % 40)) && (5..35).contains(&(i / 40)))
            .collect();
        poisson_blend(&mut dst, &src, &inside, 3000, 1e-6);
        // Overall level pulled up to the surroundings…
        let c = dst.get(10, 10)[0];
        assert!((c - 0.8).abs() < 0.02, "{c}");
        // …while the detail (local contrast) survives.
        let detail = dst.get(20, 20)[0] - dst.get(26, 20)[0];
        assert!(detail > 0.15, "{detail}");
    }

    /// 8-bit document with a vertical-stripe layer and a square selection.
    fn striped(sel: IRect) -> (Document, LayerId) {
        let mut doc = Document::new("t", 120, 90, BitDepth::U8).expect("doc");
        let id = doc
            .transact("l", |d| {
                let id = d.new_raster_layer("L", None)?;
                let mut b = ImageBuf::new(IRect::new(0, 0, 120, 90))?;
                for y in 0..90 {
                    for x in 0..120 {
                        let v = if (x / 5) % 2 == 0 { 0.8 } else { 0.2 };
                        b.set(x, y, [v, v, v, 1.0]);
                    }
                }
                // A defect to remove.
                for y in sel.y..sel.bottom() {
                    for x in sel.x..sel.right() {
                        b.set(x, y, [1.0, 0.0, 0.0, 1.0]);
                    }
                }
                d.layer_mut(id)?
                    .raster_mut()
                    .expect("r")
                    .pixels
                    .write_from(&b, b.rect, (0, 0));
                let mut m = MaskGrid::new(0);
                m.fill_rect(sel, 255);
                d.set_selection(Selection { mask: Some(m) })?;
                Ok(id)
            })
            .expect("setup");
        (doc, id)
    }

    fn rgba(doc: &Document, id: LayerId, x: i32, y: i32) -> [u8; 4] {
        doc.layer(id)
            .and_then(|l| l.raster())
            .map(|r| r.pixels.pixel(x, y).to_u8())
            .expect("px")
    }

    #[test]
    fn content_aware_fill_continues_texture_in_one_undo_step() {
        let sel = IRect::new(50, 30, 20, 20);
        let (mut doc, id) = striped(sel);
        let steps = doc.history().len();
        let out = content_aware_fill(&mut doc, id, &ContentAwareFill::default()).expect("fill");
        assert_eq!(out, id);
        assert_eq!(doc.history().len(), steps + 1);
        let mut matching = 0;
        for y in sel.y..sel.bottom() {
            for x in sel.x..sel.right() {
                let p = rgba(&doc, id, x, y);
                assert_eq!(p[0], p[1], "red defect left at {x},{y}: {p:?}");
                let want = if (x / 5) % 2 == 0 { 204 } else { 51 };
                if (i32::from(p[0]) - want).abs() <= 3 {
                    matching += 1;
                }
            }
        }
        assert!(
            matching * 10 >= 400 * 9,
            "{matching} of 400 continue the stripes"
        );
        assert_eq!(rgba(&doc, id, 10, 10), [204, 204, 204, 255]);
        doc.undo();
        assert_eq!(rgba(&doc, id, 60, 40), [255, 0, 0, 255]);
    }

    #[test]
    fn content_aware_fill_can_write_a_new_layer() {
        let sel = IRect::new(50, 30, 20, 20);
        let (mut doc, id) = striped(sel);
        let opts = ContentAwareFill {
            new_layer: true,
            ..Default::default()
        };
        let out = content_aware_fill(&mut doc, id, &opts).expect("fill");
        assert_ne!(out, id);
        assert_eq!(
            rgba(&doc, id, 60, 40),
            [255, 0, 0, 255],
            "source layer changed"
        );
        assert_eq!(rgba(&doc, out, 60, 40)[3], 255);
        assert_eq!(
            rgba(&doc, out, 10, 10),
            [0, 0, 0, 0],
            "outside the selection"
        );
    }

    #[test]
    fn content_aware_fill_needs_a_selection() {
        let (mut doc, id) = striped(IRect::new(50, 30, 20, 20));
        doc.transact("d", |d| d.set_selection(Selection::none()))
            .expect("deselect");
        assert!(matches!(
            content_aware_fill(&mut doc, id, &ContentAwareFill::default()),
            Err(EngineError::Noop(_))
        ));
    }

    #[test]
    fn sampling_band_shrinks_to_the_size_limit() {
        let canvas = IRect::new(0, 0, 20_000, 20_000);
        let r = sampling_rect(
            IRect::new(9_000, 9_000, 2_000, 2_000),
            canvas,
            SamplingArea::Around,
        )
        .expect("rect");
        assert!(r.contains_rect(&IRect::new(9_000, 9_000, 2_000, 2_000)));
        assert!(r.area() as usize <= content_aware::MAX_PIXELS);
        let small =
            sampling_rect(IRect::new(10, 10, 4, 4), canvas, SamplingArea::Around).expect("rect");
        assert_eq!(
            small,
            IRect::new(10, 10, 4, 4).inflate(64).intersect(&canvas)
        );
        assert!(sampling_rect(IRect::new(0, 0, 10, 10), canvas, SamplingArea::Canvas).is_err());
        assert!(
            sampling_rect(IRect::new(0, 0, 4_000, 4_000), canvas, SamplingArea::Around).is_err()
        );
    }

    #[test]
    fn inpaint_fills_hole_smoothly() {
        let mut doc = Document::new("t", 32, 32, BitDepth::F32).expect("doc");
        let id = doc
            .transact("l", |d| {
                let id = d.new_raster_layer("L", None)?;
                let mut b = ImageBuf::new(IRect::new(0, 0, 32, 32))?;
                b.fill([0.5, 0.5, 0.5, 1.0]);
                b.set(16, 16, [1.0, 0.0, 0.0, 1.0]);
                d.layer_mut(id)?
                    .raster_mut()
                    .expect("r")
                    .pixels
                    .write_from(&b, b.rect, (0, 0));
                let mut m = MaskGrid::new(0);
                m.fill_rect(IRect::new(14, 14, 5, 5), 255);
                d.set_selection(Selection { mask: Some(m) })?;
                Ok(id)
            })
            .expect("setup");
        inpaint_diffuse(&mut doc, id).expect("inpaint");
        let p = doc
            .layer(id)
            .and_then(|l| l.raster())
            .map(|r| r.pixels.pixel(16, 16))
            .expect("px");
        assert!(
            (p.r - 0.5).abs() < 0.01 && (p.g - 0.5).abs() < 0.01,
            "{p:?}"
        );
    }

    #[test]
    fn content_aware_move_and_extend_relocate_and_heal_in_one_step() {
        let sel = IRect::new(20, 30, 18, 18);
        let (mut doc, id) = striped(sel);
        // Move the red square 45 px to the right; source heals with stripes, dest gets red.
        content_aware_move(
            &mut doc,
            id,
            45,
            0,
            &ContentAwareMoveOptions {
                mode: ContentAwareMoveMode::Move,
                structure: 6,
                color: 0,
                sample_all_layers: false,
                seed: 7,
            },
        )
        .expect("move");
        let old_center = rgba(&doc, id, 29, 39);
        assert_eq!(
            old_center[0], old_center[1],
            "old spot healed: {old_center:?}"
        );
        let new_center = rgba(&doc, id, 74, 39);
        assert!(
            new_center[0] > 200 && new_center[1] < 40,
            "moved spot is red: {new_center:?}"
        );
        // Selection moved with the object.
        let sb = doc.selection().bounds(doc.canvas_rect());
        assert_eq!((sb.x, sb.y), (65, 30));

        // Undo restores the original red square and selection.
        assert!(doc.undo());
        assert_eq!(rgba(&doc, id, 29, 39), [255, 0, 0, 255]);

        // Extend keeps the original square and duplicates it at the destination.
        content_aware_move(
            &mut doc,
            id,
            45,
            0,
            &ContentAwareMoveOptions {
                mode: ContentAwareMoveMode::Extend,
                structure: 6,
                color: 2,
                sample_all_layers: false,
                seed: 7,
            },
        )
        .expect("extend");
        assert_eq!(rgba(&doc, id, 29, 39), [255, 0, 0, 255]);
        assert!(rgba(&doc, id, 74, 39)[0] > 180);
    }
}
