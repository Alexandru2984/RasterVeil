//! Artboards: top-level groups whose content is clipped to a rectangle,
//! over a background. The canvas grows to the right and down to hold an
//! artboard that extends past it.

use crate::canvas::{Anchor, resize_canvas};
use engine_core::error::{EngineError, EngineResult};
use engine_core::geom::IRect;
use engine_core::ids::LayerId;
use engine_core::pixel::Rgba;
use engine_document::Document;
use engine_document::layer::{Artboard, Layer, LayerKind, MAX_ARTBOARDS};

/// Artboards of the document, top to bottom of the Layers panel order
/// reversed (bottom first, as stored).
pub fn artboards(doc: &Document) -> Vec<LayerId> {
    doc.root()
        .iter()
        .copied()
        .filter(|id| doc.layer(*id).is_some_and(|l| l.is_artboard()))
        .collect()
}

fn validate(doc: &Document, a: &Artboard) -> EngineResult<()> {
    if !a.is_valid() {
        return Err(EngineError::InvalidParameter(
            "invalid artboard size, position or background".into(),
        ));
    }
    let (w, h) = (a.rect.right() as i64, a.rect.bottom() as i64);
    engine_document::validate_dimensions(
        w.max(doc.width() as i64).min(u32::MAX as i64) as u32,
        h.max(doc.height() as i64).min(u32::MAX as i64) as u32,
    )
    .map_err(|_| EngineError::InvalidParameter("the artboard makes the canvas too large".into()))?;
    Ok(())
}

/// Grows the canvas to the right and down so that `rect` fits.
fn fit_canvas(doc: &mut Document, rect: IRect) -> EngineResult<()> {
    let w = (rect.right().max(0) as u32).max(doc.width());
    let h = (rect.bottom().max(0) as u32).max(doc.height());
    if (w, h) != (doc.width(), doc.height()) {
        resize_canvas(doc, w, h, Anchor::TopLeft, Rgba::WHITE)?;
    }
    Ok(())
}

/// Layer ▸ New ▸ Artboard, or Artboard from Layers when `ids` names
/// top-level layers: they are grouped into the new artboard. Returns its id.
pub fn new_artboard(
    doc: &mut Document,
    name: Option<&str>,
    artboard: Artboard,
    ids: &[LayerId],
) -> EngineResult<LayerId> {
    validate(doc, &artboard)?;
    if artboards(doc).len() >= MAX_ARTBOARDS {
        return Err(EngineError::InvalidParameter("too many artboards".into()));
    }
    for id in ids {
        let l = doc.layer(*id).ok_or(EngineError::LayerNotFound(id.0))?;
        if doc.parent_of(*id).flatten().is_some() {
            return Err(EngineError::InvalidParameter(
                "only top-level layers can go on an artboard".into(),
            ));
        }
        if l.background {
            return Err(EngineError::LayerLocked);
        }
    }
    let name = match name.map(str::trim).filter(|n| !n.is_empty()) {
        Some(n) => n.to_owned(),
        None => next_name(doc),
    };
    doc.transact("New Artboard", |d| {
        fit_canvas(d, artboard.rect)?;
        let id = if ids.is_empty() {
            let gid = d.alloc_id();
            let g = Layer::new(
                gid,
                name.clone(),
                LayerKind::Group {
                    children: Vec::new(),
                    pass_through: false,
                    expanded: true,
                },
            );
            let top = d.root().len();
            d.insert_layer(g, None, top)?
        } else {
            d.group_layers(ids, &name)?
        };
        let l = d.layer_mut(id)?;
        if let LayerKind::Group { pass_through, .. } = &mut l.kind {
            *pass_through = false;
        }
        l.artboard = Some(artboard);
        d.mark_all_dirty();
        Ok(id)
    })
}

/// Artboard Options (`Some`) on an artboard or a top-level group, or
/// Convert to Group (`None`).
pub fn set_artboard(
    doc: &mut Document,
    id: LayerId,
    artboard: Option<Artboard>,
) -> EngineResult<()> {
    let l = doc.layer(id).ok_or(EngineError::LayerNotFound(id.0))?;
    if !l.is_group() {
        return Err(EngineError::UnsupportedLayerKind("artboards are groups"));
    }
    let was = l.artboard;
    if was == artboard {
        return Err(EngineError::Noop("artboard unchanged"));
    }
    let label = match (was, artboard) {
        (None, Some(a)) => {
            if doc.parent_of(id).flatten().is_some() {
                return Err(EngineError::InvalidParameter(
                    "only top-level groups can become artboards".into(),
                ));
            }
            if artboards(doc).len() >= MAX_ARTBOARDS {
                return Err(EngineError::InvalidParameter("too many artboards".into()));
            }
            validate(doc, &a)?;
            "Convert to Artboard"
        }
        (Some(_), None) => "Convert to Group",
        (_, Some(a)) => {
            validate(doc, &a)?;
            "Artboard Options"
        }
        (None, None) => return Err(EngineError::Noop("not an artboard")),
    };
    doc.transact(label, |d| {
        if let Some(a) = artboard {
            fit_canvas(d, a.rect)?;
        }
        let l = d.layer_mut(id)?;
        if artboard.is_some()
            && let LayerKind::Group { pass_through, .. } = &mut l.kind
        {
            *pass_through = false;
        }
        l.artboard = artboard;
        d.mark_all_dirty();
        Ok(())
    })
}

/// "Artboard N", the first number no layer uses.
pub fn next_name(doc: &Document) -> String {
    let used: std::collections::HashSet<&str> = doc.layers().map(|l| l.name.as_str()).collect();
    (1..)
        .map(|n| format!("Artboard {n}"))
        .find(|n| !used.contains(n.as_str()))
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use engine_core::buffer::ImageBuf;
    use engine_core::pixel::BitDepth;
    use engine_render::composite::{CompositeOptions, composite_region};

    fn pixel(doc: &Document, x: i32, y: i32) -> [f32; 4] {
        let b = composite_region(doc, IRect::new(x, y, 1, 1), &CompositeOptions::default())
            .expect("composite");
        [b.data[0], b.data[1], b.data[2], b.data[3]]
    }

    #[test]
    fn artboards_clip_fill_grow_the_canvas_and_move() {
        let mut doc = Document::new("a", 100, 80, BitDepth::U8).expect("doc");
        let red = doc
            .transact("t", |d| {
                let id = d.new_raster_layer("red", None)?;
                let mut b = ImageBuf::new(IRect::new(0, 0, 100, 80))?;
                b.fill([1.0, 0.0, 0.0, 1.0]);
                d.layer_mut(id)?
                    .raster_mut()
                    .expect("raster")
                    .pixels
                    .write_from(&b, b.rect, (0, 0));
                Ok(id)
            })
            .expect("layer");
        let blue = Rgba {
            r: 0.0,
            g: 0.0,
            b: 1.0,
            a: 1.0,
        };
        let a = new_artboard(
            &mut doc,
            None,
            Artboard {
                rect: IRect::new(10, 10, 30, 20),
                background: Some(blue),
            },
            &[red],
        )
        .expect("artboard");
        assert_eq!(
            doc.layer(a).map(|l| l.name.clone()),
            Some("Artboard 1".into())
        );
        assert_eq!(pixel(&doc, 15, 15), [1.0, 0.0, 0.0, 1.0]);
        assert_eq!(pixel(&doc, 5, 5)[3], 0.0, "outside the artboard");
        // An empty artboard past the canvas grows it; its background shows.
        let b = new_artboard(
            &mut doc,
            Some("B"),
            Artboard {
                rect: IRect::new(90, 0, 50, 40),
                background: Some(blue),
            },
            &[],
        )
        .expect("artboard");
        assert_eq!((doc.width(), doc.height()), (140, 80));
        assert_eq!(pixel(&doc, 130, 5), [0.0, 0.0, 1.0, 1.0]);
        // Moving the artboard moves its rectangle and content.
        doc.transact("move", |d| {
            crate::transform::translate_layer(d, a, 5.0, 3.0, true)
        })
        .expect("move");
        assert_eq!(
            doc.layer(a).and_then(|l| l.artboard).map(|x| x.rect),
            Some(IRect::new(15, 13, 30, 20))
        );
        assert_eq!(pixel(&doc, 12, 12)[3], 0.0);
        assert_eq!(pixel(&doc, 16, 14), [1.0, 0.0, 0.0, 1.0]);
        // Flipping the canvas mirrors the rectangle.
        crate::canvas::flip_canvas(&mut doc, true).expect("flip");
        assert_eq!(
            doc.layer(b).and_then(|l| l.artboard).map(|x| x.rect),
            Some(IRect::new(0, 0, 50, 40))
        );
        // Artboards stay at the top level; options and conversion.
        let g = doc
            .transact("g", |d| {
                let id = d.alloc_id();
                let g = Layer::new(
                    id,
                    "G",
                    LayerKind::Group {
                        children: Vec::new(),
                        pass_through: true,
                        expanded: true,
                    },
                );
                d.insert_layer(g, None, 0)
            })
            .expect("group");
        assert!(doc.transact("m", |d| d.move_layer(a, Some(g), 0)).is_err());
        assert!(
            new_artboard(
                &mut doc,
                None,
                Artboard {
                    rect: IRect::new(0, 0, 0, 5),
                    background: None
                },
                &[]
            )
            .is_err()
        );
        set_artboard(
            &mut doc,
            b,
            Some(Artboard {
                rect: IRect::new(0, 0, 50, 40),
                background: None,
            }),
        )
        .expect("options");
        assert_eq!(pixel(&doc, 130, 5)[3], 0.0, "transparent now");
        set_artboard(&mut doc, b, None).expect("to group");
        assert!(!doc.layer(b).is_some_and(|l| l.is_artboard()));
        assert_eq!(
            doc.history().labels().last().copied(),
            Some("Convert to Group")
        );
        assert!(doc.undo());
        assert!(doc.layer(b).is_some_and(|l| l.is_artboard()));
    }
}
