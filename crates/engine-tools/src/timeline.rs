//! Frame animation timeline operations: creating, duplicating, deleting,
//! selecting, updating, reordering, tweening frames and building frames from
//! layers.

use std::collections::BTreeMap;

use engine_core::error::{EngineError, EngineResult};
use engine_core::ids::LayerId;
use engine_document::document::Document;
use engine_document::layer::LayerKind;
use engine_document::timeline::{
    AnimationFrame, DEFAULT_FRAME_DELAY_MS, FrameLayerState, MAX_ANIMATION_FRAMES, Timeline,
    validate_delay,
};

use crate::align::layer_bounds;
use crate::transform::translate_layer;

const MAX_TWEEN_STEPS: u32 = 100;

/// Captures the current animated state (visibility, opacity, position) of
/// every layer in `doc`.
pub fn capture_layers(doc: &Document) -> BTreeMap<u64, FrameLayerState> {
    doc.layers()
        .map(|l| {
            let position = match l.kind {
                LayerKind::Group { .. } => None,
                _ => layer_bounds(doc, l.id).map(|b| (b.x, b.y)),
            };
            (
                l.id.0,
                FrameLayerState {
                    visible: l.visible,
                    opacity: l.opacity,
                    position,
                },
            )
        })
        .collect()
}

/// Applies `layers` onto `doc` inside an open transaction. Unlocked layers
/// whose recorded position differs are translated to match.
pub fn apply_layers_in_tx(
    d: &mut Document,
    layers: &BTreeMap<u64, FrameLayerState>,
) -> EngineResult<()> {
    for (&lid_raw, state) in layers {
        let lid = LayerId(lid_raw);
        let Some(layer) = d.layer(lid) else { continue };
        let locked = layer.locks.position_locked();
        if layer.visible != state.visible || (layer.opacity - state.opacity).abs() > 1e-6 {
            let l = d.layer_mut(lid)?;
            l.visible = state.visible;
            l.opacity = state.opacity.clamp(0.0, 1.0);
        }
        if !locked
            && let Some((x, y)) = state.position
            && let Some(b) = layer_bounds(d, lid)
            && (b.x, b.y) != (x, y)
        {
            translate_layer(d, lid, (x - b.x) as f64, (y - b.y) as f64, true)?;
        }
    }
    Ok(())
}

/// Updates the active frame (if any) in `tl` with the document's live layer
/// states so edits made on the current frame are preserved before switching,
/// tweening or exporting.
pub fn sync_active(doc: &Document, tl: &mut Timeline) {
    if let Some(active_id) = tl.active_frame
        && let Some(f) = tl.frame_mut(active_id)
    {
        f.layers = capture_layers(doc);
    }
}

/// Adds a new frame capturing the current layer states. Inserts after `after`
/// (or at the end) and makes the new frame active. Returns its id.
pub fn add_frame(
    doc: &mut Document,
    delay_ms: Option<u32>,
    after: Option<u32>,
) -> EngineResult<u32> {
    let delay = validate_delay(delay_ms.unwrap_or(DEFAULT_FRAME_DELAY_MS))?;
    if doc.timeline().frames.len() >= MAX_ANIMATION_FRAMES {
        return Err(EngineError::InvalidParameter(format!(
            "a timeline holds at most {MAX_ANIMATION_FRAMES} frames"
        )));
    }
    doc.transact("Add Animation Frame", |d| {
        let mut tl = d.timeline().clone();
        sync_active(d, &mut tl);
        let id = d.alloc_frame_id();
        let frame = AnimationFrame {
            id,
            delay_ms: delay,
            layers: capture_layers(d),
        };
        let insert_at = after
            .and_then(|aid| tl.index_of(aid).map(|i| i + 1))
            .unwrap_or(tl.frames.len());
        tl.frames.insert(insert_at, frame);
        tl.active_frame = Some(id);
        d.set_timeline(tl)?;
        Ok(id)
    })
}

/// Duplicates `frame_id` right after itself and selects the duplicate.
pub fn duplicate_frame(doc: &mut Document, frame_id: u32) -> EngineResult<u32> {
    if doc.timeline().frames.len() >= MAX_ANIMATION_FRAMES {
        return Err(EngineError::InvalidParameter(format!(
            "a timeline holds at most {MAX_ANIMATION_FRAMES} frames"
        )));
    }
    let idx = doc.timeline().index_of(frame_id).ok_or_else(|| {
        EngineError::InvalidParameter(format!("animation frame {frame_id} not found"))
    })?;
    doc.transact("Duplicate Animation Frame", |d| {
        let mut tl = d.timeline().clone();
        sync_active(d, &mut tl);
        let mut cloned = tl.frames[idx].clone();
        let id = d.alloc_frame_id();
        cloned.id = id;
        let layers = cloned.layers.clone();
        tl.frames.insert(idx + 1, cloned);
        tl.active_frame = Some(id);
        apply_layers_in_tx(d, &layers)?;
        d.set_timeline(tl)?;
        Ok(id)
    })
}

/// Deletes `frame_id` and activates a neighbor frame if one remains.
pub fn delete_frame(doc: &mut Document, frame_id: u32) -> EngineResult<()> {
    let idx = doc.timeline().index_of(frame_id).ok_or_else(|| {
        EngineError::InvalidParameter(format!("animation frame {frame_id} not found"))
    })?;
    doc.transact("Delete Animation Frame", |d| {
        let mut tl = d.timeline().clone();
        let was_active = tl.active_frame == Some(frame_id);
        if !was_active {
            sync_active(d, &mut tl);
        }
        tl.frames.remove(idx);
        if tl.frames.is_empty() {
            tl.active_frame = None;
        } else if was_active {
            let next_idx = idx.min(tl.frames.len() - 1);
            let next_id = tl.frames[next_idx].id;
            let layers = tl.frames[next_idx].layers.clone();
            tl.active_frame = Some(next_id);
            apply_layers_in_tx(d, &layers)?;
        }
        d.set_timeline(tl)
    })
}

/// Selects `frame_id`, saving edits made on the previously active frame and
/// restoring `frame_id`'s layer states.
pub fn select_frame(doc: &mut Document, frame_id: u32) -> EngineResult<()> {
    let idx = doc.timeline().index_of(frame_id).ok_or_else(|| {
        EngineError::InvalidParameter(format!("animation frame {frame_id} not found"))
    })?;
    doc.transact("Select Animation Frame", |d| {
        let mut tl = d.timeline().clone();
        if tl.active_frame != Some(frame_id) {
            sync_active(d, &mut tl);
        }
        let layers = tl.frames[idx].layers.clone();
        tl.active_frame = Some(frame_id);
        apply_layers_in_tx(d, &layers)?;
        d.set_timeline(tl)
    })
}

/// Captures the current document layer states into `frame_id`.
pub fn update_frame(doc: &mut Document, frame_id: u32) -> EngineResult<()> {
    if doc.timeline().index_of(frame_id).is_none() {
        return Err(EngineError::InvalidParameter(format!(
            "animation frame {frame_id} not found"
        )));
    }
    doc.transact("Update Animation Frame", |d| {
        let mut tl = d.timeline().clone();
        if let Some(f) = tl.frame_mut(frame_id) {
            f.layers = capture_layers(d);
        }
        tl.active_frame = Some(frame_id);
        d.set_timeline(tl)
    })
}

/// Sets the duration of `frame_id` in milliseconds.
pub fn set_frame_delay(doc: &mut Document, frame_id: u32, delay_ms: u32) -> EngineResult<()> {
    let delay = validate_delay(delay_ms)?;
    if doc.timeline().index_of(frame_id).is_none() {
        return Err(EngineError::InvalidParameter(format!(
            "animation frame {frame_id} not found"
        )));
    }
    doc.transact("Set Frame Delay", |d| {
        let mut tl = d.timeline().clone();
        if let Some(f) = tl.frame_mut(frame_id) {
            f.delay_ms = delay;
        }
        d.set_timeline(tl)
    })
}

/// Reorders `frame_id` to `index`.
pub fn move_frame(doc: &mut Document, frame_id: u32, index: usize) -> EngineResult<()> {
    let old = doc.timeline().index_of(frame_id).ok_or_else(|| {
        EngineError::InvalidParameter(format!("animation frame {frame_id} not found"))
    })?;
    doc.transact("Reorder Animation Frame", |d| {
        let mut tl = d.timeline().clone();
        let f = tl.frames.remove(old);
        let at = index.min(tl.frames.len());
        tl.frames.insert(at, f);
        d.set_timeline(tl)
    })
}

/// Sets the playback loop count (`0` = forever, `1` = once, `N` = N times).
pub fn set_loop_count(doc: &mut Document, loop_count: u16) -> EngineResult<()> {
    doc.transact("Set Animation Loop", |d| {
        let mut tl = d.timeline().clone();
        tl.loop_count = loop_count;
        d.set_timeline(tl)
    })
}

/// Inserts `count` interpolated intermediate frames between `from_id` and
/// `to_id`, linearly blending layer opacity and/or position. Returns the new
/// frame ids.
pub fn tween_frames(
    doc: &mut Document,
    from_id: u32,
    to_id: u32,
    count: u32,
    interpolate_opacity: bool,
    interpolate_position: bool,
) -> EngineResult<Vec<u32>> {
    if !(1..=MAX_TWEEN_STEPS).contains(&count) {
        return Err(EngineError::InvalidParameter(format!(
            "tween frame count must be between 1 and {MAX_TWEEN_STEPS}"
        )));
    }
    if from_id == to_id {
        return Err(EngineError::InvalidParameter(
            "choose two different frames to tween between".into(),
        ));
    }
    if doc.timeline().frames.len() + count as usize > MAX_ANIMATION_FRAMES {
        return Err(EngineError::InvalidParameter(format!(
            "a timeline holds at most {MAX_ANIMATION_FRAMES} frames"
        )));
    }
    let from_idx = doc.timeline().index_of(from_id).ok_or_else(|| {
        EngineError::InvalidParameter(format!("animation frame {from_id} not found"))
    })?;
    let to_idx = doc.timeline().index_of(to_id).ok_or_else(|| {
        EngineError::InvalidParameter(format!("animation frame {to_id} not found"))
    })?;
    doc.transact("Tween Animation Frames", |d| {
        let mut tl = d.timeline().clone();
        sync_active(d, &mut tl);
        let a = tl.frames[from_idx].clone();
        let b = tl.frames[to_idx].clone();
        let insert_at = from_idx + 1;
        let mut created_ids = Vec::with_capacity(count as usize);
        let mut inserted = Vec::with_capacity(count as usize);
        for step in 1..=count {
            let t = step as f32 / (count + 1) as f32;
            let mut layers = BTreeMap::new();
            for (&lid, sa) in &a.layers {
                let st = if let Some(sb) = b.layers.get(&lid) {
                    let opacity = if interpolate_opacity {
                        (sa.opacity + (sb.opacity - sa.opacity) * t).clamp(0.0, 1.0)
                    } else {
                        sa.opacity
                    };
                    let position = match (interpolate_position, sa.position, sb.position) {
                        (true, Some((x0, y0)), Some((x1, y1))) => Some((
                            (x0 as f32 + (x1 - x0) as f32 * t).round() as i32,
                            (y0 as f32 + (y1 - y0) as f32 * t).round() as i32,
                        )),
                        _ => sa.position,
                    };
                    let visible = sa.visible || sb.visible;
                    FrameLayerState {
                        visible,
                        opacity,
                        position,
                    }
                } else {
                    sa.clone()
                };
                layers.insert(lid, st);
            }
            for (&lid, sb) in &b.layers {
                layers.entry(lid).or_insert_with(|| sb.clone());
            }
            let id = d.alloc_frame_id();
            created_ids.push(id);
            inserted.push(AnimationFrame {
                id,
                delay_ms: a.delay_ms,
                layers,
            });
        }
        for (i, frame) in inserted.into_iter().enumerate() {
            tl.frames.insert(insert_at + i, frame);
        }
        d.set_timeline(tl)?;
        Ok(created_ids)
    })
}

/// Replaces the timeline with one frame per top-level layer (each showing
/// only that root layer visible) and activates the first frame.
pub fn frames_from_layers(doc: &mut Document, delay_ms: Option<u32>) -> EngineResult<Vec<u32>> {
    let delay = validate_delay(delay_ms.unwrap_or(DEFAULT_FRAME_DELAY_MS))?;
    let roots = doc.root().to_vec();
    if roots.is_empty() {
        return Err(EngineError::Noop("the document has no layers"));
    }
    if roots.len() > MAX_ANIMATION_FRAMES {
        return Err(EngineError::InvalidParameter(format!(
            "a timeline holds at most {MAX_ANIMATION_FRAMES} frames"
        )));
    }
    doc.transact("Make Frames From Layers", |d| {
        let base = capture_layers(d);
        let mut frames = Vec::with_capacity(roots.len());
        let mut ids = Vec::with_capacity(roots.len());
        for &target_root in &roots {
            let mut layers = base.clone();
            for &r in &roots {
                if let Some(st) = layers.get_mut(&r.0) {
                    st.visible = r == target_root;
                }
            }
            let id = d.alloc_frame_id();
            ids.push(id);
            frames.push(AnimationFrame {
                id,
                delay_ms: delay,
                layers,
            });
        }
        let first_layers = frames[0].layers.clone();
        let tl = Timeline {
            active_frame: Some(frames[0].id),
            loop_count: d.timeline().loop_count,
            frames,
        };
        apply_layers_in_tx(d, &first_layers)?;
        d.set_timeline(tl)?;
        Ok(ids)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use engine_core::buffer::ImageBuf;
    use engine_core::geom::IRect;
    use engine_core::pixel::BitDepth;

    fn sample_doc() -> (Document, LayerId, LayerId) {
        let mut doc = Document::new("anim", 100, 80, BitDepth::U8).expect("doc");
        let (a, b) = doc
            .transact("setup", |d| {
                let a = d.new_raster_layer("Red", None)?;
                let mut ba = ImageBuf::new(IRect::new(0, 0, 20, 20))?;
                ba.fill([1.0, 0.0, 0.0, 1.0]);
                d.layer_mut(a)?
                    .raster_mut()
                    .expect("raster")
                    .pixels
                    .write_from(&ba, ba.rect, (0, 0));

                let b = d.new_raster_layer("Blue", None)?;
                let mut bb = ImageBuf::new(IRect::new(10, 10, 20, 20))?;
                bb.fill([0.0, 0.0, 1.0, 1.0]);
                d.layer_mut(b)?
                    .raster_mut()
                    .expect("raster")
                    .pixels
                    .write_from(&bb, bb.rect, (0, 0));
                Ok((a, b))
            })
            .expect("setup");
        (doc, a, b)
    }

    #[test]
    fn frames_switch_tween_and_undo() {
        let (mut doc, _a, b) = sample_doc();
        let f1 = add_frame(&mut doc, Some(100), None).expect("f1");
        let f2 = duplicate_frame(&mut doc, f1).expect("f2");

        // Move and fade layer `b` on frame 2.
        crate::transform::move_layers(&mut doc, &[b], 40.0, 0.0).expect("move");
        doc.transact("fade", |d| {
            d.layer_mut(b)?.opacity = 0.2;
            Ok(())
        })
        .expect("fade");

        // Selecting frame 1 saves frame 2's edits and restores frame 1's position/opacity.
        select_frame(&mut doc, f1).expect("select f1");
        assert_eq!(layer_bounds(&doc, b).map(|r| (r.x, r.y)), Some((10, 10)));
        assert!((doc.layer(b).expect("b").opacity - 1.0).abs() < 1e-5);

        select_frame(&mut doc, f2).expect("select f2");
        assert_eq!(layer_bounds(&doc, b).map(|r| (r.x, r.y)), Some((50, 10)));
        assert!((doc.layer(b).expect("b").opacity - 0.2).abs() < 1e-5);

        // Tween 3 intermediate frames between f1 and f2.
        let mid = tween_frames(&mut doc, f1, f2, 3, true, true).expect("tween");
        assert_eq!(mid.len(), 3);
        assert_eq!(doc.timeline().frames.len(), 5);
        select_frame(&mut doc, mid[1]).expect("select mid");
        // Halfway between x=10 and x=50 is x=30, opacity halfway between 1.0 and 0.2 is 0.6.
        assert_eq!(layer_bounds(&doc, b).map(|r| (r.x, r.y)), Some((30, 10)));
        assert!((doc.layer(b).expect("b").opacity - 0.6).abs() < 1e-4);

        // Undo restores the frame count.
        doc.undo(); // undo select mid
        doc.undo(); // undo tween
        assert_eq!(doc.timeline().frames.len(), 2);
    }

    #[test]
    fn make_frames_from_layers_isolates_each_root_layer() {
        let (mut doc, a, b) = sample_doc();
        let ids = frames_from_layers(&mut doc, Some(150)).expect("from layers");
        assert_eq!(ids.len(), 2);
        assert!(doc.layer(a).expect("a").visible);
        assert!(!doc.layer(b).expect("b").visible);
        select_frame(&mut doc, ids[1]).expect("f2");
        assert!(!doc.layer(a).expect("a").visible);
        assert!(doc.layer(b).expect("b").visible);
    }
}
