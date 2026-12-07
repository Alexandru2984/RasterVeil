//! Gradient-domain retouching: Poisson (seamless) blending and the Patch
//! tool.
//!
//! [`poisson_blend`] solves `Δf = Δg` inside the region Ω with the
//! destination as the Dirichlet boundary (Pérez et al. 2003) using
//! successive over-relaxation, starting from the source shifted by the
//! mean boundary difference (which converges much faster than starting
//! from the source itself).

use crate::region::editable_raster;
use engine_core::buffer::{ImageBuf, MaskBuf};
use engine_core::error::{EngineError, EngineResult};
use engine_core::ids::LayerId;
use engine_document::{Document, Selection};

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
}
