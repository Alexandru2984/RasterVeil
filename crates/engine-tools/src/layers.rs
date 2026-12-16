//! Layer content operations: rasterize, merge, flatten, stamp, copy/cut to
//! a new layer, mask management and selection-from-layer.

use crate::apply::CHUNK;
use engine_core::blend::BlendMode;
use engine_core::buffer::{ImageBuf, MaskBuf};
use engine_core::error::{EngineError, EngineResult};
use engine_core::geom::IRect;
use engine_core::ids::LayerId;
use engine_core::mask::MaskGrid;
use engine_core::pixel::Rgba;
use engine_document::layer::{Layer, LayerKind, LayerMask, RasterContent};
use engine_document::{Document, Selection};
use engine_render::composite::{
    CompositeOptions, LayerFilter, composite_region, layer_content, render_layer,
};
use serde::{Deserialize, Serialize};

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

/// Converts text/shape/smart-object/fill layers to raster in place (inside
/// an open transaction). Raster layers are left unchanged.
pub fn rasterize_in_place(doc: &mut Document, id: LayerId) -> EngineResult<()> {
    let canvas = doc.canvas_rect();
    let layer = doc.layer(id).ok_or(EngineError::LayerNotFound(id.0))?;
    let depth = doc.depth();
    let new_content = match &layer.kind {
        LayerKind::Raster(_) => return Ok(()),
        LayerKind::Text(t) if t.cache_valid => t.cache.clone(),
        LayerKind::Shape(s) if s.cache_valid => s.cache.clone(),
        LayerKind::SmartObject(s) if s.cache_valid => s.cache.clone(),
        LayerKind::Text(_) | LayerKind::Shape(_) | LayerKind::SmartObject(_) => {
            return Err(EngineError::InvalidParameter(
                "layer is not rendered yet; try again".into(),
            ));
        }
        LayerKind::Fill(_) => {
            let mut rc = RasterContent::new(depth);
            let opts = CompositeOptions {
                effects: false,
                ..Default::default()
            };
            // Render the fill without its mask; the mask stays on the layer.
            let mut unmasked = layer.clone();
            unmasked.mask = None;
            unmasked.vector_mask = None;
            for chunk in chunks_of(canvas) {
                if let Some(b) = layer_content(doc, &unmasked, chunk, &opts)? {
                    rc.pixels.write_from(&b, chunk, (0, 0));
                }
            }
            rc
        }
        LayerKind::Adjustment(_) | LayerKind::Group { .. } => {
            return Err(EngineError::UnsupportedLayerKind(
                "this layer kind cannot be rasterized",
            ));
        }
    };
    let l = doc.layer_mut(id)?;
    l.kind = LayerKind::Raster(new_content);
    doc.mark_dirty(canvas);
    Ok(())
}

pub fn rasterize(doc: &mut Document, id: LayerId) -> EngineResult<()> {
    doc.transact("Rasterize Layer", |d| rasterize_in_place(d, id))
}

/// Renders `ids` (as an isolated stack, in document order) into a new
/// raster content covering `region`.
fn render_ids(doc: &Document, ids: &[LayerId], region: IRect) -> EngineResult<RasterContent> {
    let mut rc = RasterContent::new(doc.depth());
    let opts = CompositeOptions {
        filter: LayerFilter::Only(ids),
        effects: true,
    };
    for chunk in chunks_of(region) {
        let b = composite_region(doc, chunk, &opts)?;
        rc.pixels.write_from(&b, chunk, (0, 0));
    }
    Ok(rc)
}

/// Merge Down: composites a layer onto the raster layer directly below it.
/// The result keeps the lower layer's name, blend mode, opacity and
/// position in the stack; the lower layer's mask is applied first.
pub fn merge_down(doc: &mut Document, id: LayerId) -> EngineResult<LayerId> {
    let (parent, idx) = doc
        .index_in_parent(id)
        .ok_or(EngineError::LayerNotFound(id.0))?;
    if idx == 0 {
        return Err(EngineError::Noop("no layer below"));
    }
    let below = doc.children_of(parent)[idx - 1];
    let canvas = doc.canvas_rect();
    doc.transact("Merge Down", |d| {
        rasterize_in_place(d, below).map_err(|e| match e {
            EngineError::UnsupportedLayerKind(_) => {
                EngineError::UnsupportedLayerKind("the layer below must have pixels")
            }
            e => e,
        })?;
        let lower = d
            .layer(below)
            .cloned()
            .ok_or(EngineError::LayerNotFound(below.0))?;
        let upper = d
            .layer(id)
            .cloned()
            .ok_or(EngineError::LayerNotFound(id.0))?;
        if lower.locks.pixels_locked() {
            return Err(EngineError::LayerLocked);
        }
        let lrc = lower.raster().ok_or(EngineError::UnsupportedLayerKind(
            "the layer below must have pixels",
        ))?;
        let region = lrc
            .bounds()
            .union(&upper.affected_bounds(canvas))
            .intersect(&canvas.union(&lrc.bounds()));
        let mut out = RasterContent::new(d.depth());
        let opts = CompositeOptions {
            effects: true,
            ..Default::default()
        };
        for chunk in chunks_of(region) {
            let mut b = ImageBuf::new(chunk)?;
            lrc.pixels.read_into(&mut b, lrc.offset);
            if let Some(m) = engine_render::composite::mask_values(&lower, chunk)? {
                for (p, v) in b.data.chunks_exact_mut(4).zip(m.iter()) {
                    for c in p.iter_mut() {
                        *c *= v;
                    }
                }
            }
            if upper.visible {
                render_layer(d, &upper, &mut b, &opts)?;
            }
            out.pixels.write_from(&b, chunk, (0, 0));
        }
        d.delete_layer(id)?;
        let l = d.layer_mut(below)?;
        l.kind = LayerKind::Raster(out);
        l.mask = None;
        l.vector_mask = None;
        d.mark_dirty(region.intersect(&canvas));
        d.active_layer = Some(below);
        Ok(below)
    })
}

/// Merge Visible: replaces all visible root-level layers by one raster layer.
pub fn merge_visible(doc: &mut Document) -> EngineResult<LayerId> {
    let visible: Vec<LayerId> = doc
        .root()
        .iter()
        .copied()
        .filter(|id| doc.layer(*id).is_some_and(|l| l.visible))
        .collect();
    if visible.is_empty() {
        return Err(EngineError::Noop("no visible layers"));
    }
    let canvas = doc.canvas_rect();
    doc.transact("Merge Visible", |d| {
        let rc = render_ids(d, &visible, canvas)?;
        let top = *visible
            .last()
            .ok_or(EngineError::Noop("no visible layers"))?;
        let nid = d.alloc_id();
        let mut l = Layer::new(nid, "Merged", LayerKind::Raster(rc));
        l.background = visible
            .first()
            .and_then(|b| d.layer(*b))
            .is_some_and(|b| b.background);
        d.insert_above(l, Some(top))?;
        for id in &visible {
            d.delete_layer(*id)?;
        }
        d.active_layer = Some(nid);
        d.mark_all_dirty();
        Ok(nid)
    })
}

/// Flatten Image: composites visible layers over `matte` into a single
/// background layer; hidden layers are discarded.
pub fn flatten(doc: &mut Document, matte: Rgba) -> EngineResult<LayerId> {
    let canvas = doc.canvas_rect();
    doc.transact("Flatten Image", |d| {
        let mut rc = RasterContent::new(d.depth());
        for chunk in chunks_of(canvas) {
            let mut b = ImageBuf::new(chunk)?;
            b.fill(matte.premultiplied());
            engine_render::composite::composite_stack(
                d,
                d.root(),
                &mut b,
                &CompositeOptions::default(),
            )?;
            rc.pixels.write_from(&b, chunk, (0, 0));
        }
        for id in d.root().to_vec() {
            d.delete_layer(id)?;
        }
        let nid = d.alloc_id();
        let mut l = Layer::new(nid, "Background", LayerKind::Raster(rc));
        l.background = true;
        l.locks.position = true;
        d.insert_above(l, None)?;
        d.active_layer = Some(nid);
        d.mark_all_dirty();
        Ok(nid)
    })
}

/// Stamp Visible: new layer on top with the current composite.
pub fn stamp_visible(doc: &mut Document) -> EngineResult<LayerId> {
    let canvas = doc.canvas_rect();
    doc.transact("Stamp Visible", |d| {
        let mut rc = RasterContent::new(d.depth());
        for chunk in chunks_of(canvas) {
            let b = composite_region(d, chunk, &CompositeOptions::default())?;
            rc.pixels.write_from(&b, chunk, (0, 0));
        }
        let nid = d.alloc_id();
        d.insert_above(Layer::new(nid, "Stamp", LayerKind::Raster(rc)), None)?;
        d.active_layer = Some(nid);
        Ok(nid)
    })
}

/// Layer via Copy / Cut: moves or copies the selected pixels of a raster
/// layer to a new layer directly above.
pub fn layer_via(doc: &mut Document, id: LayerId, cut: bool) -> EngineResult<LayerId> {
    let canvas = doc.canvas_rect();
    let sel = doc.selection().mask.clone();
    let src = crate::region::editable_raster(doc, id).or_else(|e| match e {
        EngineError::LayerLocked if !cut => doc
            .layer(id)
            .and_then(|l| l.raster())
            .ok_or(EngineError::UnsupportedLayerKind("layer has no pixels")),
        e => Err(e),
    })?;
    let src = src.clone();
    let region = match &sel {
        Some(m) => m
            .nonzero_bounds()
            .map(|b| b.intersect(&canvas))
            .unwrap_or(IRect::EMPTY),
        None => src.bounds().intersect(&canvas),
    };
    if region.is_empty() {
        return Err(EngineError::Noop("nothing selected"));
    }
    let locks = doc.layer(id).map(|l| l.locks).unwrap_or_default();
    doc.transact(
        if cut {
            "Layer via Cut"
        } else {
            "Layer via Copy"
        },
        |d| {
            let mut copy = RasterContent::new(d.depth());
            let mut rest = Vec::new();
            for chunk in chunks_of(region) {
                let mut b = ImageBuf::new(chunk)?;
                src.pixels.read_into(&mut b, src.offset);
                let mut m = MaskBuf::new(chunk, 1.0)?;
                if let Some(s) = &sel {
                    s.read_into(&mut m, (0, 0));
                }
                let mut picked = b.clone();
                for ((p, q), v) in picked
                    .data
                    .chunks_exact_mut(4)
                    .zip(b.data.chunks_exact_mut(4))
                    .zip(m.data.iter())
                {
                    for k in 0..4 {
                        p[k] *= v;
                        q[k] *= 1.0 - v;
                    }
                }
                copy.pixels.write_from(&picked, chunk, (0, 0));
                rest.push(b);
            }
            if cut {
                if locks.transparency_locked() {
                    return Err(EngineError::LayerLocked);
                }
                let l = d.layer_mut(id)?;
                if let Some(r) = l.raster_mut() {
                    let off = r.offset;
                    for b in &rest {
                        r.pixels.write_from(b, b.rect, off);
                    }
                }
            }
            let nid = d.alloc_id();
            let mut l = Layer::new(
                nid,
                if cut {
                    "Layer via Cut"
                } else {
                    "Layer via Copy"
                },
                LayerKind::Raster(copy),
            );
            if let Some(src_layer) = d.layer(id) {
                l.blend_mode = src_layer.blend_mode;
                l.opacity = src_layer.opacity;
            }
            d.insert_above(l, Some(id))?;
            d.mark_dirty(region);
            d.active_layer = Some(nid);
            Ok(nid)
        },
    )
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum NewMask {
    RevealAll,
    HideAll,
    RevealSelection,
    HideSelection,
    FromTransparency,
}

pub fn add_mask(doc: &mut Document, id: LayerId, kind: NewMask) -> EngineResult<()> {
    let canvas = doc.canvas_rect();
    let layer = doc.layer(id).ok_or(EngineError::LayerNotFound(id.0))?;
    if layer.mask.is_some() {
        return Err(EngineError::InvalidParameter(
            "layer already has a mask".into(),
        ));
    }
    if layer.background {
        return Err(EngineError::UnsupportedLayerKind(
            "the background layer cannot have a mask",
        ));
    }
    let mask = match kind {
        NewMask::RevealAll => LayerMask::reveal_all(),
        NewMask::HideAll => LayerMask::hide_all(),
        NewMask::RevealSelection | NewMask::HideSelection => {
            let sel = doc
                .selection()
                .mask
                .clone()
                .ok_or(EngineError::Noop("no selection"))?;
            let mut grid = engine_selection::bounded(&sel, canvas);
            if kind == NewMask::HideSelection {
                grid.invert();
            }
            LayerMask {
                grid,
                ..LayerMask::reveal_all()
            }
        }
        NewMask::FromTransparency => LayerMask {
            grid: alpha_to_mask(doc, id)?,
            ..LayerMask::reveal_all()
        },
    };
    doc.transact("Add Layer Mask", |d| {
        let l = d.layer_mut(id)?;
        l.mask = Some(mask);
        d.mark_all_dirty();
        Ok(())
    })
}

pub fn delete_mask(doc: &mut Document, id: LayerId, apply: bool) -> EngineResult<()> {
    let has = doc.layer(id).is_some_and(|l| l.mask.is_some());
    if !has {
        return Err(EngineError::Noop("layer has no mask"));
    }
    doc.transact(
        if apply {
            "Apply Layer Mask"
        } else {
            "Delete Layer Mask"
        },
        |d| {
            if apply {
                let layer = d
                    .layer(id)
                    .cloned()
                    .ok_or(EngineError::LayerNotFound(id.0))?;
                if layer.locks.pixels_locked() {
                    return Err(EngineError::LayerLocked);
                }
                let rc = layer.raster().ok_or(EngineError::UnsupportedLayerKind(
                    "only raster layers can apply a mask",
                ))?;
                let region = rc
                    .pixels
                    .content_bounds()
                    .translate(rc.offset.0, rc.offset.1);
                let mut outs = Vec::new();
                for chunk in chunks_of(region) {
                    let mut b = ImageBuf::new(chunk)?;
                    rc.pixels.read_into(&mut b, rc.offset);
                    if let Some(m) = engine_render::composite::raster_mask_values(&layer, chunk)? {
                        for (p, v) in b.data.chunks_exact_mut(4).zip(m.iter()) {
                            for c in p.iter_mut() {
                                *c *= v;
                            }
                        }
                    }
                    outs.push(b);
                }
                let l = d.layer_mut(id)?;
                if let Some(r) = l.raster_mut() {
                    let off = r.offset;
                    for b in &outs {
                        r.pixels.write_from(b, b.rect, off);
                    }
                }
            }
            d.layer_mut(id)?.mask = None;
            d.mark_all_dirty();
            Ok(())
        },
    )
}

/// Layer alpha as a mask grid in document space.
pub fn alpha_to_mask(doc: &Document, id: LayerId) -> EngineResult<MaskGrid> {
    let layer = doc.layer(id).ok_or(EngineError::LayerNotFound(id.0))?;
    let canvas = doc.canvas_rect();
    let mut grid = MaskGrid::new(0);
    match layer.pixel_content() {
        Some(rc) => {
            let region = rc
                .pixels
                .content_bounds()
                .translate(rc.offset.0, rc.offset.1)
                .intersect(&canvas);
            for chunk in chunks_of(region) {
                let mut b = ImageBuf::new(chunk)?;
                rc.pixels.read_into(&mut b, rc.offset);
                let data = b.data.chunks_exact(4).map(|p| p[3]).collect();
                grid.write_from(&MaskBuf { rect: chunk, data }, chunk, (0, 0));
            }
        }
        None => {
            // Fill layers and others cover the whole canvas.
            grid.fill_rect(canvas, 255);
        }
    }
    Ok(grid)
}

/// Select ▸ Load Selection from a layer's transparency or mask.
pub fn selection_from_layer(
    doc: &mut Document,
    id: LayerId,
    from_mask: bool,
    invert: bool,
    mode: engine_selection::CombineMode,
) -> EngineResult<()> {
    let canvas = doc.canvas_rect();
    let mut grid = if from_mask {
        let l = doc.layer(id).ok_or(EngineError::LayerNotFound(id.0))?;
        let m = l
            .mask
            .as_ref()
            .ok_or(EngineError::Noop("layer has no mask"))?;
        let data = m.grid.read_u8(canvas.translate(-m.offset.0, -m.offset.1));
        let mut g = MaskGrid::new(0);
        g.write_u8(canvas, &data, |_, n| n);
        g
    } else {
        alpha_to_mask(doc, id)?
    };
    if invert {
        grid = engine_selection::bounded(&grid, canvas);
        grid.invert();
        grid = engine_selection::bounded(&grid, canvas);
    }
    let current = doc.selection().mask.clone();
    let combined = engine_selection::combine(current.as_ref(), grid, mode);
    doc.transact("Load Selection", |d| {
        d.set_selection(Selection {
            mask: Some(combined),
        })
    })
}

/// Sets a layer's blend mode (validated helper for the UI).
pub fn set_blend_mode(doc: &mut Document, id: LayerId, mode: BlendMode) -> EngineResult<()> {
    doc.transact("Blend Mode", |d| {
        let canvas = d.canvas_rect();
        let l = d.layer_mut(id)?;
        l.blend_mode = mode;
        let b = l.affected_bounds(canvas);
        d.mark_dirty(b.intersect(&canvas));
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use engine_core::pixel::BitDepth;

    fn doc2() -> (Document, LayerId, LayerId) {
        let mut doc = Document::new("t", 64, 64, BitDepth::U8).expect("doc");
        let (a, b) = doc
            .transact("l", |d| {
                let a = d.new_raster_layer("A", None)?;
                let b = d.new_raster_layer("B", Some(a))?;
                let mut buf = ImageBuf::new(IRect::new(0, 0, 32, 64))?;
                buf.fill([1.0, 0.0, 0.0, 1.0]);
                d.layer_mut(a)?
                    .raster_mut()
                    .expect("r")
                    .pixels
                    .write_from(&buf, buf.rect, (0, 0));
                let mut buf = ImageBuf::new(IRect::new(16, 0, 32, 64))?;
                buf.fill([0.0, 0.0, 0.5, 0.5]);
                d.layer_mut(b)?
                    .raster_mut()
                    .expect("r")
                    .pixels
                    .write_from(&buf, buf.rect, (0, 0));
                Ok((a, b))
            })
            .expect("layers");
        (doc, a, b)
    }

    fn px(doc: &Document, id: LayerId, x: i32, y: i32) -> [u8; 4] {
        doc.layer(id)
            .and_then(|l| l.raster())
            .map(|r| r.pixels.pixel(x - r.offset.0, y - r.offset.1).to_u8())
            .unwrap_or([0; 4])
    }

    #[test]
    fn merge_down_matches_composite() {
        let (mut doc, a, b) = doc2();
        let before = composite_region(&doc, doc.canvas_rect(), &CompositeOptions::default())
            .expect("c")
            .to_rgba8();
        let m = merge_down(&mut doc, b).expect("merge");
        assert_eq!(m, a);
        assert_eq!(doc.layer_count(), 1);
        let after = composite_region(&doc, doc.canvas_rect(), &CompositeOptions::default())
            .expect("c")
            .to_rgba8();
        assert_eq!(before, after);
        let p = px(&doc, a, 20, 5);
        assert!(
            p[0].abs_diff(128) <= 1 && p[1] == 0 && p[2].abs_diff(128) <= 1 && p[3] == 255,
            "{p:?}"
        );
        doc.undo();
        assert_eq!(doc.layer_count(), 2);
    }

    #[test]
    fn flatten_on_white() {
        let (mut doc, _, _) = doc2();
        let id = flatten(&mut doc, Rgba::WHITE).expect("flatten");
        assert_eq!(px(&doc, id, 60, 5), [255, 255, 255, 255]);
        let p = px(&doc, id, 40, 5);
        assert!(
            p[0].abs_diff(128) <= 1 && p[1].abs_diff(128) <= 1 && p[2] == 255,
            "{p:?}"
        );
        assert_eq!(px(&doc, id, 5, 5), [255, 0, 0, 255]);
        assert!(doc.layer(id).is_some_and(|l| l.background));
    }

    #[test]
    fn layer_via_cut_splits_pixels() {
        let (mut doc, a, _) = doc2();
        doc.transact("s", |d| {
            let mut m = MaskGrid::new(0);
            m.fill_rect(IRect::new(0, 0, 10, 10), 255);
            d.set_selection(Selection { mask: Some(m) })
        })
        .expect("sel");
        let n = layer_via(&mut doc, a, true).expect("cut");
        assert_eq!(px(&doc, a, 5, 5)[3], 0);
        assert_eq!(px(&doc, n, 5, 5), [255, 0, 0, 255]);
        assert_eq!(px(&doc, n, 20, 20)[3], 0);
    }

    #[test]
    fn apply_mask_bakes_alpha() {
        let (mut doc, a, _) = doc2();
        doc.transact("s", |d| {
            let mut m = MaskGrid::new(0);
            m.fill_rect(IRect::new(0, 0, 10, 64), 255);
            d.set_selection(Selection { mask: Some(m) })
        })
        .expect("sel");
        add_mask(&mut doc, a, NewMask::RevealSelection).expect("mask");
        delete_mask(&mut doc, a, true).expect("apply");
        assert_eq!(px(&doc, a, 5, 5)[3], 255);
        assert_eq!(px(&doc, a, 20, 5)[3], 0);
        assert!(doc.layer(a).is_some_and(|l| l.mask.is_none()));
    }
}
