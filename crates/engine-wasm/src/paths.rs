//! Paths panel and vector mask commands.

use crate::commands::{Command, PathRef, VectorMaskSpec};
use engine_core::error::{EngineError, EngineResult};
use engine_document::Document;
use engine_document::layer::{FillRule, LayerKind};
use engine_document::paths::{PathOp, VectorPath};
use engine_tools::brush::StrokeAssets;
use engine_tools::fill::FillSource;
use engine_tools::paths::{self as tp, VectorMaskInit};
use serde_json::{Value, json};

/// The subpaths a reference names. A shape's even-odd fill becomes
/// Exclude operations (exact unless a subpath crosses itself).
pub fn resolve(doc: &Document, r: &PathRef) -> EngineResult<VectorPath> {
    let layer =
        |id: engine_core::ids::LayerId| doc.layer(id).ok_or(EngineError::LayerNotFound(id.0));
    Ok(match r {
        PathRef::Doc(id) => (*doc
            .path(*id)
            .ok_or_else(|| EngineError::InvalidParameter(format!("no path {id}")))?
            .path)
            .clone(),
        PathRef::VectorMask(id) => (*layer(*id)?
            .vector_mask
            .as_ref()
            .ok_or(EngineError::Noop("the layer has no vector mask"))?
            .path)
            .clone(),
        PathRef::Shape(id) => match &layer(*id)?.kind {
            LayerKind::Shape(s) => {
                let mut p = VectorPath::new(s.path.clone());
                if s.fill_rule == FillRule::EvenOdd {
                    p.ops = vec![PathOp::Exclude; p.subpath_count()];
                }
                p
            }
            _ => {
                return Err(EngineError::UnsupportedLayerKind(
                    "the layer is not a shape layer",
                ));
            }
        },
        PathRef::Inline(p) => p.clone(),
    })
}

/// The next free "Path N" name.
fn next_name(doc: &Document) -> String {
    let n = (1..)
        .find(|n| {
            let name = format!("Path {n}");
            !doc.paths().iter().any(|p| p.name == name)
        })
        .unwrap_or(1);
    format!("Path {n}")
}

/// Runs a Paths panel or vector mask command; `None` for other commands.
pub fn run(
    doc: &mut Document,
    cmd: &Command,
    fill: Option<&FillSource>,
    stroke: &StrokeAssets,
) -> Option<EngineResult<Value>> {
    let r = match cmd {
        Command::NewPath { name } => (|| {
            let name = name.clone().unwrap_or_else(|| next_name(doc));
            let id = doc.transact("New Path", |d| {
                d.add_path(&name, VectorPath::default(), false)
            })?;
            Ok(json!(id))
        })(),
        Command::SetPath {
            path: id,
            data: path,
        } => (|| {
            path.validate(engine_vector::MAX_PATH_COMMANDS)?;
            engine_vector::validate_path(&path.commands)?;
            let path = path.clone();
            let id = match id {
                Some(id) => doc.transact("Edit Path", |d| d.set_path(*id, path).map(|_| *id))?,
                None => doc.transact("Work Path", |d| d.add_path("Work Path", path, true))?,
            };
            Ok(json!(id))
        })(),
        Command::RenamePath { path: id, name } => doc
            .transact(
                if doc.path(*id).is_some_and(|p| p.work) {
                    "Save Path"
                } else {
                    "Rename Path"
                },
                |d| d.rename_path(*id, name),
            )
            .map(|_| Value::Null),
        Command::DeletePath { path: id } => doc
            .transact("Delete Path", |d| d.remove_path(*id).map(|_| ()))
            .map(|_| Value::Null),
        Command::DuplicatePath { path: id, name } => (|| {
            let p = doc
                .path(*id)
                .cloned()
                .ok_or_else(|| EngineError::InvalidParameter(format!("no path {id}")))?;
            let name = name.clone().unwrap_or_else(|| format!("{} copy", p.name));
            let id = doc.transact("Duplicate Path", |d| {
                d.add_path(&name, (*p.path).clone(), false)
            })?;
            Ok(json!(id))
        })(),
        Command::MovePath { path: id, index } => doc
            .transact("Move Path", |d| d.move_path(*id, *index))
            .map(|_| Value::Null),
        Command::SelectionToPath { tolerance } => (|| {
            let path = tp::selection_to_path(doc, *tolerance)?;
            let id = doc.transact("Make Work Path", |d| d.add_path("Work Path", path, true))?;
            Ok(json!(id))
        })(),
        Command::PathToSelection {
            path,
            source,
            mode,
            feather,
            antialias,
        } => (|| {
            let p = match (path, source) {
                (_, Some(r)) => resolve(doc, r)?,
                (Some(cmds), None) => VectorPath::new(cmds.clone()),
                (None, None) => return Err(EngineError::InvalidParameter("no path".into())),
            };
            tp::make_selection(doc, &p, *mode, *feather, *antialias)?;
            Ok(Value::Null)
        })(),
        Command::FillPath {
            source,
            id,
            target,
            options,
            feather,
            antialias,
            ..
        } => (|| {
            let p = resolve(doc, source)?;
            let src = fill.ok_or(EngineError::Noop("missing fill source"))?;
            Ok(json!(tp::fill_path(
                doc, *id, *target, &p, src, *options, *feather, *antialias
            )?))
        })(),
        Command::StrokePath {
            source,
            id,
            params,
            simulate_pressure,
        } => (|| {
            let p = resolve(doc, source)?;
            Ok(json!(tp::stroke_path(
                doc,
                *id,
                &p,
                params.clone(),
                stroke.clone(),
                *simulate_pressure
            )?))
        })(),
        Command::AddVectorMask { id, mask } => (|| {
            let init = match mask {
                VectorMaskSpec::RevealAll => VectorMaskInit::RevealAll,
                VectorMaskSpec::HideAll => VectorMaskInit::HideAll,
                VectorMaskSpec::Path(r) => VectorMaskInit::Path(resolve(doc, r)?),
            };
            tp::add_vector_mask(doc, *id, init)?;
            Ok(Value::Null)
        })(),
        Command::SetVectorMask { id, props } => {
            tp::set_vector_mask(doc, *id, props.clone()).map(|_| Value::Null)
        }
        Command::DeleteVectorMask { id } => tp::delete_vector_mask(doc, *id).map(|_| Value::Null),
        Command::RasterizeVectorMask { id } => {
            tp::rasterize_vector_mask(doc, *id).map(|_| Value::Null)
        }
        _ => return None,
    };
    Some(r)
}
