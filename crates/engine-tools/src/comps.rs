//! Layer comps: capturing and applying the layers' visibility, position
//! and appearance.

use std::collections::BTreeMap;

use engine_core::error::{EngineError, EngineResult};
use engine_core::ids::LayerId;
use engine_document::comps::{CompLayer, LayerComp};
use engine_document::document::Document;
use engine_document::layer::LayerKind;

use crate::align::layer_bounds;
use crate::transform::translate_layer;

/// The current state of every layer.
pub fn capture(doc: &Document) -> BTreeMap<u64, CompLayer> {
    doc.layers()
        .map(|l| {
            let position = match l.kind {
                // A group's position is its children's.
                LayerKind::Group { .. } => None,
                _ => layer_bounds(doc, l.id).map(|b| (b.x, b.y)),
            };
            (
                l.id.0,
                CompLayer {
                    visible: l.visible,
                    position,
                    opacity: l.opacity,
                    fill_opacity: l.fill_opacity,
                    blend_mode: l.blend_mode,
                    effects: l.effects.clone(),
                    effects_enabled: l.effects_enabled,
                },
            )
        })
        .collect()
}

/// Layers of the comp that are no longer in the document.
pub fn missing_layers(doc: &Document, comp: &LayerComp) -> usize {
    comp.layers
        .keys()
        .filter(|id| doc.layer(LayerId(**id)).is_none())
        .count()
}

/// Restores what the comp records (its visibility, position and appearance
/// choices) on the layers that still exist; others are left alone. Layers
/// whose position is locked are not moved.
pub fn apply_comp(doc: &mut Document, id: u32) -> EngineResult<()> {
    let comp = doc
        .comp(id)
        .cloned()
        .ok_or_else(|| EngineError::InvalidParameter(format!("no layer comp {id}")))?;
    doc.transact("Apply Layer Comp", |d| {
        for (lid, state) in &comp.layers {
            let lid = LayerId(*lid);
            let Some(layer) = d.layer(lid) else { continue };
            let locked = layer.locks.position_locked();
            let differs = (comp.visibility && layer.visible != state.visible)
                || (comp.appearance
                    && (layer.opacity != state.opacity
                        || layer.fill_opacity != state.fill_opacity
                        || layer.blend_mode != state.blend_mode
                        || layer.effects != state.effects
                        || layer.effects_enabled != state.effects_enabled));
            if differs {
                let l = d.layer_mut(lid)?;
                if comp.visibility {
                    l.visible = state.visible;
                }
                if comp.appearance {
                    l.opacity = state.opacity;
                    l.fill_opacity = state.fill_opacity;
                    l.blend_mode = state.blend_mode;
                    l.effects = state.effects.clone();
                    l.effects_enabled = state.effects_enabled;
                }
            }
            if comp.position
                && !locked
                && let Some((x, y)) = state.position
                && let Some(b) = layer_bounds(d, lid)
                && (b.x, b.y) != (x, y)
            {
                translate_layer(d, lid, (x - b.x) as f64, (y - b.y) as f64, true)?;
            }
        }
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use engine_core::blend::BlendMode;
    use engine_core::buffer::ImageBuf;
    use engine_core::geom::IRect;
    use engine_core::pixel::BitDepth;

    fn doc() -> (Document, LayerId, LayerId) {
        let mut doc = Document::new("c", 200, 100, BitDepth::U8).expect("doc");
        let (a, b) = doc
            .transact("setup", |d| {
                let mut ids = Vec::new();
                for (i, x) in [10, 100].into_iter().enumerate() {
                    let id = d.new_raster_layer(&format!("L{i}"), None)?;
                    let mut buf = ImageBuf::new(IRect::new(x, 10, 20, 20))?;
                    buf.fill([1.0, 0.0, 0.0, 1.0]);
                    d.layer_mut(id)?
                        .raster_mut()
                        .expect("raster")
                        .pixels
                        .write_from(&buf, buf.rect, (0, 0));
                    ids.push(id);
                }
                Ok((ids[0], ids[1]))
            })
            .expect("setup");
        (doc, a, b)
    }

    fn comp(doc: &mut Document, visibility: bool, position: bool, appearance: bool) -> u32 {
        let c = LayerComp {
            id: 0,
            name: "Comp".into(),
            comment: String::new(),
            visibility,
            position,
            appearance,
            layers: capture(doc),
        };
        doc.transact("New Layer Comp", |d| d.add_comp(c, None))
            .expect("comp")
    }

    #[test]
    fn restores_the_recorded_properties_only() {
        let (mut d, a, b) = doc();
        let all = comp(&mut d, true, true, true);
        let vis_only = comp(&mut d, true, false, false);
        // Change visibility, position and appearance.
        d.transact("edit", |d| {
            d.layer_mut(a)?.visible = false;
            let l = d.layer_mut(b)?;
            l.opacity = 0.5;
            l.blend_mode = BlendMode::Multiply;
            Ok(())
        })
        .expect("edit");
        crate::transform::move_layers(&mut d, &[b], 30.0, 5.0).expect("move");
        apply_comp(&mut d, vis_only).expect("apply");
        assert!(d.layer(a).expect("a").visible);
        assert_eq!(d.layer(b).expect("b").opacity, 0.5);
        assert_eq!(layer_bounds(&d, b).map(|r| (r.x, r.y)), Some((130, 15)));
        apply_comp(&mut d, all).expect("apply");
        let l = d.layer(b).expect("b");
        assert_eq!((l.opacity, l.blend_mode), (1.0, BlendMode::Normal));
        assert_eq!(layer_bounds(&d, b).map(|r| (r.x, r.y)), Some((100, 10)));
        // One history state per application, undone as one.
        assert_eq!(
            d.history().labels().last().copied(),
            Some("Apply Layer Comp")
        );
        assert!(d.undo());
        assert_eq!(layer_bounds(&d, b).map(|r| (r.x, r.y)), Some((130, 15)));
    }

    #[test]
    fn deleted_layers_are_skipped_and_counted() {
        let (mut d, a, _) = doc();
        let c = comp(&mut d, true, true, true);
        d.transact("delete", |d| d.delete_layer(a)).expect("delete");
        let comp = d.comp(c).cloned().expect("comp");
        assert_eq!(missing_layers(&d, &comp), 1);
        apply_comp(&mut d, c).expect("apply");
        // Comps undo with the history.
        d.transact("rename", |d| {
            let mut x = d.comp(c).cloned().expect("comp");
            x.name = "Renamed".into();
            d.set_comp(c, x)
        })
        .expect("rename");
        assert!(d.undo());
        assert_eq!(d.comp(c).map(|x| x.name.as_str()), Some("Comp"));
        assert!(apply_comp(&mut d, 999).is_err());
    }
}
