//! Document-level selection commands (Select menu and selection tools).

use crate::apply::PlaneSnapshot;
use crate::fill::{CompositeSource, SnapshotSource};
use crate::region::Target;
use engine_core::error::{EngineError, EngineResult};
use engine_core::geom::{IRect, Point};
use engine_core::ids::LayerId;
use engine_core::mask::MaskGrid;
use engine_document::{Document, Selection};
use engine_selection::wand::{WandOptions, color_range, magic_wand};
use engine_selection::{CombineMode, combine};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "kebab-case")]
pub enum SelectShape {
    Rect { x: f64, y: f64, w: f64, h: f64 },
    Ellipse { x: f64, y: f64, w: f64, h: f64 },
    Polygon { points: Vec<[f64; 2]> },
}

/// Combines `new` with the selection (feathered first if asked) as one
/// undo step labelled `label`.
pub(crate) fn apply_selection(
    doc: &mut Document,
    label: &str,
    new: MaskGrid,
    mode: CombineMode,
    feather: f32,
) -> EngineResult<()> {
    let canvas = doc.canvas_rect();
    let new = if feather > 0.0 {
        engine_selection::feather(&new, feather, canvas)?
    } else {
        new
    };
    let current = doc.selection().mask.clone();
    let combined = combine(current.as_ref(), new, mode);
    let sel = if combined.nonzero_bounds().is_none() && combined.default_value() == 0 {
        Selection::none()
    } else {
        Selection {
            mask: Some(combined),
        }
    };
    doc.transact(label, |d| d.set_selection(sel))
}

pub fn select_shape(
    doc: &mut Document,
    shape: &SelectShape,
    mode: CombineMode,
    anti_alias: bool,
    feather: f32,
) -> EngineResult<()> {
    if !(0.0..=1000.0).contains(&feather) {
        return Err(EngineError::InvalidParameter(
            "feather must be 0–1000 px".into(),
        ));
    }
    let canvas = doc.canvas_rect();
    let (mask, label) = match shape {
        SelectShape::Rect { x, y, w, h } => {
            if ![x, y, w, h].iter().all(|v| v.is_finite()) {
                return Err(EngineError::InvalidParameter("invalid rectangle".into()));
            }
            let r = IRect::from_ltrb(
                x.round() as i32,
                y.round() as i32,
                (x + w).round() as i32,
                (y + h).round() as i32,
            );
            (
                engine_selection::rect_selection(r, canvas),
                "Rectangular Marquee",
            )
        }
        SelectShape::Ellipse { x, y, w, h } => (
            engine_selection::ellipse_selection(
                *x as f32, *y as f32, *w as f32, *h as f32, anti_alias, canvas,
            )?,
            "Elliptical Marquee",
        ),
        SelectShape::Polygon { points } => {
            let pts: Vec<Point> = points.iter().map(|p| Point::new(p[0], p[1])).collect();
            (
                engine_selection::polygon_selection(&pts, anti_alias, canvas)?,
                "Lasso",
            )
        }
    };
    apply_selection(doc, label, mask, mode, feather)
}

pub fn select_all(doc: &mut Document) -> EngineResult<()> {
    let canvas = doc.canvas_rect();
    let mut m = MaskGrid::new(0);
    m.fill_rect(canvas, 255);
    doc.transact("Select All", |d| {
        d.set_selection(Selection { mask: Some(m) })
    })
}

pub fn deselect(doc: &mut Document) -> EngineResult<()> {
    if !doc.selection().is_active() {
        return Err(EngineError::Noop("nothing selected"));
    }
    doc.transact("Deselect", |d| d.set_selection(Selection::none()))
}

pub fn reselect(doc: &mut Document) -> EngineResult<()> {
    let last = doc
        .last_selection
        .clone()
        .ok_or(EngineError::Noop("no previous selection"))?;
    doc.transact("Reselect", |d| d.set_selection(last))
}

pub fn invert(doc: &mut Document) -> EngineResult<()> {
    let canvas = doc.canvas_rect();
    let mut m = match doc.selection().mask.clone() {
        Some(m) => engine_selection::bounded(&m, canvas),
        None => MaskGrid::new(0),
    };
    m.invert();
    let m = engine_selection::bounded(&m, canvas);
    doc.transact("Inverse", |d| d.set_selection(Selection { mask: Some(m) }))
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "kebab-case")]
pub enum Modify {
    Feather { radius: f32 },
    Expand { pixels: i32 },
    Contract { pixels: i32 },
    Border { width: i32 },
    Smooth { radius: f32 },
}

pub fn modify(doc: &mut Document, op: Modify) -> EngineResult<()> {
    let canvas = doc.canvas_rect();
    let m = doc
        .selection()
        .mask
        .clone()
        .ok_or(EngineError::Noop("nothing selected"))?;
    let m = engine_selection::bounded(&m, canvas);
    let (res, label) = match op {
        Modify::Feather { radius } if (0.0..=1000.0).contains(&radius) => {
            (engine_selection::feather(&m, radius, canvas)?, "Feather")
        }
        Modify::Expand { pixels } if (1..=500).contains(&pixels) => {
            (engine_selection::expand(&m, pixels, canvas)?, "Expand")
        }
        Modify::Contract { pixels } if (1..=500).contains(&pixels) => {
            (engine_selection::expand(&m, -pixels, canvas)?, "Contract")
        }
        Modify::Border { width } if (1..=200).contains(&width) => {
            (engine_selection::border(&m, width, canvas)?, "Border")
        }
        Modify::Smooth { radius } if (1.0..=100.0).contains(&radius) => {
            (engine_selection::smooth(&m, radius, canvas)?, "Smooth")
        }
        _ => {
            return Err(EngineError::InvalidParameter(
                "selection modification out of range".into(),
            ));
        }
    };
    doc.transact(label, |d| d.set_selection(Selection { mask: Some(res) }))
}

pub fn magic_wand_select(
    doc: &mut Document,
    layer: Option<LayerId>,
    x: i32,
    y: i32,
    opts: WandOptions,
    sample_merged: bool,
    mode: CombineMode,
) -> EngineResult<()> {
    let canvas = doc.canvas_rect();
    if !canvas.contains(x, y) {
        return Err(EngineError::Noop("outside canvas"));
    }
    let mask = match (sample_merged, layer) {
        (false, Some(id)) => {
            let snap = match PlaneSnapshot::take(doc, id, Target::Pixels) {
                Ok((s, _)) => s,
                // Locked layers can still be sampled.
                Err(EngineError::LayerLocked) => PlaneSnapshot::Pixels(
                    doc.layer(id)
                        .and_then(|l| l.pixel_content())
                        .cloned()
                        .ok_or(EngineError::UnsupportedLayerKind("layer has no pixels"))?,
                ),
                Err(e) => return Err(e),
            };
            let mut src = SnapshotSource::new(&snap, canvas);
            magic_wand(&mut src, x, y, opts)
        }
        _ => {
            let mut src = CompositeSource::new(doc);
            magic_wand(&mut src, x, y, opts)
        }
    };
    apply_selection(doc, "Magic Wand", mask, mode, 0.0)
}

pub fn color_range_select(
    doc: &mut Document,
    color: [u8; 3],
    fuzziness: f32,
    mode: CombineMode,
) -> EngineResult<()> {
    if !fuzziness.is_finite() {
        return Err(EngineError::InvalidParameter("invalid fuzziness".into()));
    }
    let mut src = CompositeSource::new(doc);
    let mask = color_range(&mut src, color, fuzziness);
    apply_selection(doc, "Color Range", mask, mode, 0.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use engine_core::pixel::BitDepth;

    #[test]
    fn select_invert_reselect_cycle() {
        let mut d = Document::new("t", 50, 50, BitDepth::U8).expect("doc");
        select_shape(
            &mut d,
            &SelectShape::Rect {
                x: 0.0,
                y: 0.0,
                w: 10.0,
                h: 10.0,
            },
            CombineMode::Replace,
            true,
            0.0,
        )
        .expect("rect");
        invert(&mut d).expect("invert");
        let m = d.selection().mask.clone().expect("mask");
        assert_eq!(m.get(5, 5), 0);
        assert_eq!(m.get(20, 20), 255);
        assert_eq!(
            m.get(60, 60),
            0,
            "inverted selection stays within the canvas"
        );
        deselect(&mut d).expect("deselect");
        assert!(!d.selection().is_active());
        reselect(&mut d).expect("reselect");
        assert_eq!(
            d.selection().mask.as_ref().map(|m| m.get(20, 20)),
            Some(255)
        );
        d.undo();
        d.undo();
        assert!(d.selection().is_active());
    }

    #[test]
    fn modify_rejects_bad_values() {
        let mut d = Document::new("t", 50, 50, BitDepth::U8).expect("doc");
        select_all(&mut d).expect("all");
        assert!(modify(&mut d, Modify::Expand { pixels: 0 }).is_err());
        modify(&mut d, Modify::Contract { pixels: 5 }).expect("contract");
        assert_eq!(d.selection().mask.as_ref().map(|m| m.get(2, 2)), Some(0));
    }
}
