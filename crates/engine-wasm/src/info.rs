//! JSON snapshots of document state for the UI (layers panel, history,
//! properties). Pixel data is never included.

use engine_document::Document;
use engine_document::layer::{Layer, LayerKind};
use serde_json::{Value, json};

fn layer_json(doc: &Document, l: &Layer) -> Value {
    let canvas = doc.canvas_rect();
    let mut v = json!({
        "id": l.id,
        "name": l.name,
        "kind": l.kind.type_name(),
        "visible": l.visible,
        "opacity": l.opacity,
        "fillOpacity": l.fill_opacity,
        "blendMode": l.blend_mode,
        "locks": l.locks,
        "clipped": l.clipped,
        "background": l.background,
        "effects": l.effects,
        "effectsEnabled": l.effects_enabled,
        "revision": l.revision,
        "mask": l.mask.as_ref().map(|m| json!({
            "enabled": m.enabled,
            "linked": m.linked,
            "density": m.density,
            "feather": m.feather,
        })),
        "artboard": l.artboard.filter(|_| l.is_group()),
        // The path itself is read with `pathData` (it can be large).
        "vectorMask": l.vector_mask.as_ref().map(|m| json!({
            "enabled": m.enabled,
            "linked": m.linked,
            "density": m.density,
            "feather": m.feather,
            "invert": m.invert,
            "subpaths": m.path.subpath_count(),
        })),
    });
    let bounds = match l.pixel_content() {
        Some(rc) => {
            let b = rc
                .pixels
                .content_bounds()
                .translate(rc.offset.0, rc.offset.1);
            if b.is_empty() { Value::Null } else { json!(b) }
        }
        None => json!(canvas),
    };
    v["bounds"] = bounds;
    match &l.kind {
        LayerKind::Group {
            children,
            pass_through,
            expanded,
        } => {
            v["children"] = json!(children);
            v["passThrough"] = json!(pass_through);
            v["expanded"] = json!(expanded);
        }
        LayerKind::Adjustment(a) => v["adjustment"] = json!(a),
        LayerKind::Fill(f) => v["fill"] = json!(f),
        LayerKind::Text(t) => {
            v["text"] = json!({
                "text": t.text,
                "style": t.style,
                "origin": t.origin,
                "boxWidth": t.box_width,
                "boxHeight": t.box_height,
                "runs": t.runs,
                "path": t.path,
                "warp": t.warp,
                "layout": t.layout,
            });
        }
        LayerKind::Shape(s) => {
            v["shape"] = json!({
                "path": s.path,
                "fill": s.fill,
                "fillRule": s.fill_rule,
                "stroke": s.stroke,
            });
        }
        LayerKind::SmartObject(s) => {
            v["smart"] = json!({
                "sourceName": s.source.name,
                "sourceWidth": s.source.width,
                "sourceHeight": s.source.height,
                "transform": s.transform,
                "interpolation": s.interpolation,
                "filters": s.filters,
            });
        }
        LayerKind::Raster(_) => {}
    }
    v
}

pub fn document_info(doc: &Document) -> Value {
    let canvas = doc.canvas_rect();
    let layers: Vec<Value> = doc.layers().map(|l| layer_json(doc, l)).collect();
    let h = doc.history();
    let sel = doc.selection();
    json!({
        "name": doc.name,
        "width": doc.width(),
        "height": doc.height(),
        "depth": doc.depth(),
        "dpi": doc.dpi,
        "colorSpace": doc.color_space,
        "mode": doc.mode(),
        "hasIccProfile": doc.metadata.icc_profile.is_some(),
        "sourceFormat": doc.metadata.source_format,
        "modified": doc.is_modified(),
        "root": doc.root(),
        "layers": layers,
        "activeLayer": doc.active_layer,
        "selectedLayers": doc.selected_layers,
        "structureRevision": doc.structure_revision(),
        "selection": {
            "active": sel.is_active(),
            "bounds": if sel.is_active() { json!(sel.bounds(canvas)) } else { Value::Null },
            "revision": doc.selection_revision(),
            "canReselect": doc.last_selection.is_some(),
        },
        "history": {
            "labels": h.labels(),
            "states": h.state_ids(),
            "cursor": h.cursor(),
            "canUndo": h.can_undo(),
            "canRedo": h.can_redo(),
            "bytes": doc.history_bytes(),
        },
        "guides": doc.guides,
        "channels": doc.channels().iter().map(|c| json!({
            "id": c.id,
            "name": c.name,
            "color": c.color,
            "opacity": c.opacity,
        })).collect::<Vec<_>>(),
        "channelsRevision": doc.channels_revision(),
        "paths": doc.paths().iter().map(|p| json!({
            "id": p.id,
            "name": p.name,
            "work": p.work,
            "subpaths": p.path.subpath_count(),
        })).collect::<Vec<_>>(),
        "pathsRevision": doc.paths_revision(),
        "layerComps": doc.comps().iter().map(|c| json!({
            "id": c.id,
            "name": c.name,
            "comment": c.comment,
            "visibility": c.visibility,
            "position": c.position,
            "appearance": c.appearance,
            "missing": engine_tools::comps::missing_layers(doc, c),
        })).collect::<Vec<_>>(),
        "layerCompsRevision": doc.comps_revision(),
        "timeline": {
            "frames": doc.timeline().frames.iter().map(|f| json!({
                "id": f.id,
                "delayMs": f.delay_ms,
            })).collect::<Vec<_>>(),
            "activeFrame": doc.timeline().active_frame,
            "loopCount": doc.timeline().loop_count,
        },
        "timelineRevision": doc.timeline_revision(),
    })
}
