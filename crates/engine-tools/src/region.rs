//! Shared helpers to read/write layer pixel regions with selection and lock
//! semantics.

use engine_core::buffer::{ImageBuf, MaskBuf};
use engine_core::error::{EngineError, EngineResult};
use engine_core::geom::IRect;
use engine_core::ids::LayerId;
use engine_document::layer::{Layer, LayerKind, Locks, RasterContent};
use engine_document::{Document, Selection};

/// Which plane of a layer an operation edits.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum Target {
    #[default]
    Pixels,
    Mask,
}

/// Returns the raster content of an editable raster layer.
pub fn editable_raster(doc: &Document, id: LayerId) -> EngineResult<&RasterContent> {
    let l = doc.layer(id).ok_or(EngineError::LayerNotFound(id.0))?;
    if l.locks.pixels_locked() {
        return Err(EngineError::LayerLocked);
    }
    match &l.kind {
        LayerKind::Raster(r) => Ok(r),
        LayerKind::Text(_) | LayerKind::Shape(_) | LayerKind::SmartObject(_) => Err(
            EngineError::UnsupportedLayerKind("rasterize this layer before editing its pixels"),
        ),
        _ => Err(EngineError::UnsupportedLayerKind("layer has no pixels")),
    }
}

pub fn read_pixels(r: &RasterContent, rect: IRect) -> EngineResult<ImageBuf> {
    let mut b = ImageBuf::new(rect)?;
    r.pixels.read_into(&mut b, r.offset);
    Ok(b)
}

/// Writes `buf` (document space) into a raster layer and marks it dirty.
pub fn write_pixels(
    doc: &mut Document,
    id: LayerId,
    buf: &ImageBuf,
    region: IRect,
) -> EngineResult<()> {
    let l = doc.layer_mut(id)?;
    let r = l
        .raster_mut()
        .ok_or(EngineError::UnsupportedLayerKind("layer has no pixels"))?;
    let off = r.offset;
    r.pixels.write_from(buf, region, off);
    doc.mark_dirty(region);
    Ok(())
}

/// Mask values of a layer for `rect` as a buffer (layer must have a mask).
pub fn read_mask(layer: &Layer, rect: IRect) -> EngineResult<MaskBuf> {
    let m = layer
        .mask
        .as_ref()
        .ok_or(EngineError::InvalidParameter("layer has no mask".into()))?;
    let mut b = MaskBuf::new(rect, 0.0)?;
    m.grid.read_into(&mut b, m.offset);
    Ok(b)
}

pub fn write_mask(
    doc: &mut Document,
    id: LayerId,
    buf: &MaskBuf,
    region: IRect,
) -> EngineResult<()> {
    let l = doc.layer_mut(id)?;
    let m = l
        .mask
        .as_mut()
        .ok_or(EngineError::InvalidParameter("layer has no mask".into()))?;
    let off = m.offset;
    m.grid.write_from(buf, region, off);
    doc.mark_dirty(region);
    Ok(())
}

/// Selection coverage for `rect` (all ones when nothing is selected).
pub fn selection_values(sel: &Selection, rect: IRect) -> EngineResult<Option<Vec<f32>>> {
    match &sel.mask {
        None => Ok(None),
        Some(m) => {
            let mut b = MaskBuf::new(rect, 0.0)?;
            m.read_into(&mut b, (0, 0));
            Ok(Some(b.data))
        }
    }
}

/// Final combination step shared by destructive operations:
/// `result = lerp(orig, new, selection)` with transparency lock applied.
pub fn finish(orig: &ImageBuf, new: &mut ImageBuf, sel: Option<&[f32]>, locks: Locks) {
    for (i, (n, o)) in new
        .data
        .chunks_exact_mut(4)
        .zip(orig.data.chunks_exact(4))
        .enumerate()
    {
        let t = sel.map_or(1.0, |s| s[i]);
        if t < 1.0 {
            for k in 0..4 {
                n[k] = o[k] + (n[k] - o[k]) * t;
            }
        }
        if locks.transparency_locked() {
            let a = o[3];
            if n[3] > 0.0 {
                let f = a / n[3];
                for v in n.iter_mut().take(3) {
                    *v = (*v * f).min(a);
                }
            } else {
                n[0] = o[0];
                n[1] = o[1];
                n[2] = o[2];
            }
            n[3] = a;
        }
    }
}

/// Region a destructive operation on `id` should cover: layer content ∪
/// selection, clipped to the canvas (or `override_rect`).
pub fn operation_rect(doc: &Document, id: LayerId, include_empty: bool) -> IRect {
    let canvas = doc.canvas_rect();
    let sel = doc.selection().bounds(canvas);
    let content = doc
        .layer(id)
        .and_then(|l| l.raster())
        .map(|r| r.pixels.content_bounds().translate(r.offset.0, r.offset.1))
        .unwrap_or(IRect::EMPTY);
    if doc.selection().is_active() {
        if include_empty {
            sel
        } else {
            sel.intersect(&content)
        }
    } else if include_empty {
        canvas
    } else {
        content.intersect(&canvas)
    }
}
