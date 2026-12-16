//! Layer ▸ Align and Distribute: moves layers by whole pixels so that the
//! bounds of their visible content line up or are evenly spaced.

use engine_core::error::{EngineError, EngineResult};
use engine_core::geom::IRect;
use engine_core::ids::LayerId;
use engine_document::document::Document;
use engine_document::layer::LayerKind;
use serde::{Deserialize, Serialize};

use crate::transform::translate_layer;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AlignEdge {
    Left,
    HorizontalCenter,
    Right,
    Top,
    VerticalCenter,
    Bottom,
}

/// What the layers are aligned to.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AlignTo {
    /// The combined bounds of the layers (at least two).
    #[default]
    Layers,
    /// The bounds of the selection.
    Selection,
    Canvas,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Distribute {
    Left,
    HorizontalCenter,
    Right,
    Top,
    VerticalCenter,
    Bottom,
    /// Equal gaps between neighbouring layers, left to right.
    HorizontalSpacing,
    /// Equal gaps between neighbouring layers, top to bottom.
    VerticalSpacing,
}

/// Bounds of a layer's non-transparent content (groups: of their
/// children). `None` for empty layers and for layers without bounded
/// content (adjustment and fill layers).
pub fn layer_bounds(doc: &Document, id: LayerId) -> Option<IRect> {
    let l = doc.layer(id)?;
    let b = match &l.kind {
        LayerKind::Group { children, .. } => children
            .iter()
            .filter_map(|c| layer_bounds(doc, *c))
            .fold(IRect::EMPTY, |a, b| a.union(&b)),
        _ => {
            let rc = l.pixel_content()?;
            rc.pixels
                .content_bounds()
                .translate(rc.offset.0, rc.offset.1)
        }
    };
    (!b.is_empty()).then_some(b)
}

/// The layers to move, without those inside a group that moves too, with
/// their bounds; layers without bounds are left out.
fn targets(doc: &Document, ids: &[LayerId]) -> EngineResult<Vec<(LayerId, IRect)>> {
    let mut out: Vec<(LayerId, IRect)> = Vec::new();
    for &id in ids {
        doc.layer(id).ok_or(EngineError::LayerNotFound(id.0))?;
        if out.iter().any(|(o, _)| *o == id) {
            continue;
        }
        // Skip layers whose group is also being moved.
        let mut p = doc.parent_of(id).flatten();
        let mut inside = false;
        while let Some(g) = p {
            if ids.contains(&g) {
                inside = true;
                break;
            }
            p = doc.parent_of(g).flatten();
        }
        if inside {
            continue;
        }
        if let Some(b) = layer_bounds(doc, id) {
            out.push((id, b));
        }
    }
    Ok(out)
}

fn edge(b: &IRect, e: AlignEdge) -> f64 {
    match e {
        AlignEdge::Left => b.x as f64,
        AlignEdge::HorizontalCenter => b.x as f64 + b.w as f64 / 2.0,
        AlignEdge::Right => b.right() as f64,
        AlignEdge::Top => b.y as f64,
        AlignEdge::VerticalCenter => b.y as f64 + b.h as f64 / 2.0,
        AlignEdge::Bottom => b.bottom() as f64,
    }
}

fn horizontal(e: AlignEdge) -> bool {
    matches!(
        e,
        AlignEdge::Left | AlignEdge::HorizontalCenter | AlignEdge::Right
    )
}

fn shift(doc: &mut Document, id: LayerId, d: f64, horiz: bool) -> EngineResult<()> {
    // Whole pixels keep the pixels sharp.
    let d = d.round();
    if d == 0.0 {
        return Ok(());
    }
    let (dx, dy) = if horiz { (d, 0.0) } else { (0.0, d) };
    translate_layer(doc, id, dx, dy, true)
}

/// Aligns an edge or center of the layers' content.
pub fn align_layers(
    doc: &mut Document,
    ids: &[LayerId],
    to: AlignTo,
    e: AlignEdge,
) -> EngineResult<()> {
    let items = targets(doc, ids)?;
    let reference = match to {
        AlignTo::Layers => {
            if items.len() < 2 {
                return Err(EngineError::Noop(
                    "select at least two layers with content to align",
                ));
            }
            items.iter().fold(IRect::EMPTY, |a, (_, b)| a.union(b))
        }
        AlignTo::Selection => {
            if !doc.selection().is_active() {
                return Err(EngineError::Noop("there is no selection to align to"));
            }
            doc.selection().bounds(doc.canvas_rect())
        }
        AlignTo::Canvas => doc.canvas_rect(),
    };
    if items.is_empty() {
        return Err(EngineError::Noop("the layers have no content to align"));
    }
    let target = edge(&reference, e);
    let moves: Vec<(LayerId, f64)> = items
        .iter()
        .map(|(id, b)| (*id, target - edge(b, e)))
        .filter(|(_, d)| d.round() != 0.0)
        .collect();
    if moves.is_empty() {
        return Err(EngineError::Noop("the layers are already aligned"));
    }
    doc.transact("Align Layers", |d| {
        for (id, delta) in &moves {
            shift(d, *id, *delta, horizontal(e))?;
        }
        Ok(())
    })
}

/// Spaces the layers' edges, centers or gaps evenly between the first
/// and the last layer, which stay in place.
pub fn distribute_layers(doc: &mut Document, ids: &[LayerId], how: Distribute) -> EngineResult<()> {
    let mut items = targets(doc, ids)?;
    if items.len() < 3 {
        return Err(EngineError::Noop(
            "select at least three layers with content to distribute",
        ));
    }
    let (horiz, by_edge) = match how {
        Distribute::Left => (true, Some(AlignEdge::Left)),
        Distribute::HorizontalCenter => (true, Some(AlignEdge::HorizontalCenter)),
        Distribute::Right => (true, Some(AlignEdge::Right)),
        Distribute::Top => (false, Some(AlignEdge::Top)),
        Distribute::VerticalCenter => (false, Some(AlignEdge::VerticalCenter)),
        Distribute::Bottom => (false, Some(AlignEdge::Bottom)),
        Distribute::HorizontalSpacing => (true, None),
        Distribute::VerticalSpacing => (false, None),
    };
    let n = items.len();
    let mut moves: Vec<(LayerId, f64)> = Vec::new();
    match by_edge {
        Some(e) => {
            items.sort_by(|a, b| edge(&a.1, e).total_cmp(&edge(&b.1, e)));
            let first = edge(&items[0].1, e);
            let step = (edge(&items[n - 1].1, e) - first) / (n - 1) as f64;
            for (i, (id, b)) in items.iter().enumerate().take(n - 1).skip(1) {
                moves.push((*id, first + step * i as f64 - edge(b, e)));
            }
        }
        None => {
            let start = if horiz {
                AlignEdge::Left
            } else {
                AlignEdge::Top
            };
            let size = |b: &IRect| if horiz { b.w as f64 } else { b.h as f64 };
            let end = if horiz {
                AlignEdge::Right
            } else {
                AlignEdge::Bottom
            };
            items.sort_by(|a, b| edge(&a.1, start).total_cmp(&edge(&b.1, start)));
            let span = edge(&items[n - 1].1, end) - edge(&items[0].1, start);
            let total: f64 = items.iter().map(|(_, b)| size(b)).sum();
            let gap = (span - total) / (n - 1) as f64;
            let mut at = edge(&items[0].1, end) + gap;
            for (id, b) in items.iter().take(n - 1).skip(1) {
                moves.push((*id, at - edge(b, start)));
                at += size(b) + gap;
            }
        }
    }
    moves.retain(|(_, d)| d.round() != 0.0);
    if moves.is_empty() {
        return Err(EngineError::Noop("the layers are already evenly spaced"));
    }
    doc.transact("Distribute Layers", |d| {
        for (id, delta) in &moves {
            shift(d, *id, *delta, horiz)?;
        }
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use engine_core::buffer::ImageBuf;
    use engine_core::pixel::BitDepth;

    /// A document with opaque rectangles, one per layer.
    fn doc(rects: &[IRect]) -> (Document, Vec<LayerId>) {
        let mut doc = Document::new("a", 400, 300, BitDepth::U8).expect("doc");
        let ids = doc
            .transact("setup", |d| {
                let mut ids = Vec::new();
                for (i, r) in rects.iter().enumerate() {
                    let id = d.new_raster_layer(&format!("L{i}"), None)?;
                    let mut b = ImageBuf::new(*r)?;
                    b.fill([1.0, 0.0, 0.0, 1.0]);
                    d.layer_mut(id)?
                        .raster_mut()
                        .expect("raster")
                        .pixels
                        .write_from(&b, b.rect, (0, 0));
                    ids.push(id);
                }
                Ok(ids)
            })
            .expect("setup");
        (doc, ids)
    }

    fn bounds(doc: &Document, ids: &[LayerId]) -> Vec<IRect> {
        ids.iter()
            .map(|id| layer_bounds(doc, *id).expect("bounds"))
            .collect()
    }

    #[test]
    fn aligns_edges_and_centers_to_layers_selection_and_canvas() {
        let (mut d, ids) = doc(&[IRect::new(10, 20, 30, 10), IRect::new(100, 50, 50, 40)]);
        align_layers(&mut d, &ids, AlignTo::Layers, AlignEdge::Left).expect("left");
        assert_eq!(
            bounds(&d, &ids).iter().map(|b| b.x).collect::<Vec<_>>(),
            [10, 10]
        );
        align_layers(&mut d, &ids, AlignTo::Layers, AlignEdge::Bottom).expect("bottom");
        assert_eq!(
            bounds(&d, &ids)
                .iter()
                .map(|b| b.bottom())
                .collect::<Vec<_>>(),
            [90, 90]
        );
        align_layers(&mut d, &ids, AlignTo::Canvas, AlignEdge::HorizontalCenter).expect("center");
        assert_eq!(
            bounds(&d, &ids).iter().map(|b| b.x).collect::<Vec<_>>(),
            [185, 175]
        );
        // Already aligned: nothing to do, and no history state.
        let states = d.history().len();
        assert!(align_layers(&mut d, &ids, AlignTo::Canvas, AlignEdge::HorizontalCenter).is_err());
        assert_eq!(d.history().len(), states);
        // To the selection; one layer is enough.
        assert!(align_layers(&mut d, &ids[..1], AlignTo::Selection, AlignEdge::Top).is_err());
        d.transact("sel", |d| {
            let mask =
                engine_selection::rect_selection(IRect::new(0, 200, 50, 50), d.canvas_rect());
            d.set_selection(engine_document::selection::Selection { mask: Some(mask) })
        })
        .expect("select");
        align_layers(&mut d, &ids[..1], AlignTo::Selection, AlignEdge::Top).expect("top");
        assert_eq!(bounds(&d, &ids)[0].y, 200);
        // Fewer than two layers cannot align to each other.
        assert!(align_layers(&mut d, &ids[..1], AlignTo::Layers, AlignEdge::Top).is_err());
        // Undo restores the previous positions in one step.
        assert!(d.undo());
        assert_eq!(bounds(&d, &ids)[0].y, 80);
    }

    #[test]
    fn distributes_centers_and_spacing() {
        let (mut d, ids) = doc(&[
            IRect::new(0, 0, 20, 10),
            IRect::new(30, 0, 40, 10),
            IRect::new(200, 0, 10, 10),
        ]);
        distribute_layers(&mut d, &ids, Distribute::HorizontalCenter).expect("centers");
        // Centers 10 and 205 stay; the middle one goes to 107.5, moved by whole pixels.
        assert_eq!(bounds(&d, &ids)[1].x, 88);
        distribute_layers(&mut d, &ids, Distribute::HorizontalSpacing).expect("spacing");
        let b = bounds(&d, &ids);
        // Span 210, widths 70: gaps of 70.
        assert_eq!((b[1].x - b[0].right(), b[2].x - b[1].right()), (70, 70));
        assert!(distribute_layers(&mut d, &ids[..2], Distribute::Left).is_err());
    }

    #[test]
    fn groups_move_with_their_children_once() {
        let (mut d, ids) = doc(&[IRect::new(10, 10, 10, 10), IRect::new(50, 60, 10, 10)]);
        let g = d
            .transact("group", |d| d.group_layers(&ids[..1], "G"))
            .expect("group");
        // The group and its child: the child moves once, with the group.
        align_layers(
            &mut d,
            &[g, ids[0], ids[1]],
            AlignTo::Layers,
            AlignEdge::Top,
        )
        .expect("align");
        assert_eq!(
            bounds(&d, &ids).iter().map(|b| b.y).collect::<Vec<_>>(),
            [10, 10]
        );
        assert_eq!(layer_bounds(&d, g), Some(IRect::new(10, 10, 10, 10)));
    }
}
