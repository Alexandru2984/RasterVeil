//! Layer comp commands (Window ▸ Layer Comps).

use crate::commands::Command;
use engine_core::error::{EngineError, EngineResult};
use engine_document::Document;
use engine_document::comps::LayerComp;
use engine_tools::comps as tc;
use serde_json::{Value, json};

fn next_name(doc: &Document) -> String {
    let n = (1..)
        .find(|n| {
            let name = format!("Layer Comp {n}");
            !doc.comps().iter().any(|c| c.name == name)
        })
        .unwrap_or(1);
    format!("Layer Comp {n}")
}

fn existing(doc: &Document, id: u32) -> EngineResult<LayerComp> {
    doc.comp(id)
        .cloned()
        .ok_or_else(|| EngineError::InvalidParameter(format!("no layer comp {id}")))
}

/// Runs a layer comp command; `None` for other commands.
pub fn run(doc: &mut Document, cmd: &Command) -> Option<EngineResult<Value>> {
    let r = match cmd {
        Command::NewLayerComp {
            name,
            comment,
            visibility,
            position,
            appearance,
        } => (|| {
            let comp = LayerComp {
                id: 0,
                name: name.clone().unwrap_or_else(|| next_name(doc)),
                comment: comment.clone(),
                visibility: *visibility,
                position: *position,
                appearance: *appearance,
                layers: tc::capture(doc),
            };
            Ok(json!(
                doc.transact("New Layer Comp", |d| d.add_comp(comp, None))?
            ))
        })(),
        Command::UpdateLayerComp { comp } => (|| {
            let mut c = existing(doc, *comp)?;
            c.layers = tc::capture(doc);
            doc.transact("Update Layer Comp", |d| d.set_comp(*comp, c))?;
            Ok(Value::Null)
        })(),
        Command::ApplyLayerComp { comp } => tc::apply_comp(doc, *comp).map(|_| Value::Null),
        Command::SetLayerComp {
            comp,
            name,
            comment,
            visibility,
            position,
            appearance,
        } => (|| {
            let mut c = existing(doc, *comp)?;
            if let Some(n) = name {
                c.name = n.clone();
            }
            if let Some(t) = comment {
                c.comment = t.clone();
            }
            c.visibility = visibility.unwrap_or(c.visibility);
            c.position = position.unwrap_or(c.position);
            c.appearance = appearance.unwrap_or(c.appearance);
            doc.transact("Layer Comp Options", |d| d.set_comp(*comp, c))?;
            Ok(Value::Null)
        })(),
        Command::DeleteLayerComp { comp } => doc
            .transact("Delete Layer Comp", |d| d.remove_comp(*comp).map(|_| ()))
            .map(|_| Value::Null),
        Command::DuplicateLayerComp { comp } => (|| {
            let mut c = existing(doc, *comp)?;
            c.name = format!("{} copy", c.name);
            let at = doc
                .comps()
                .iter()
                .position(|x| x.id == *comp)
                .map(|i| i + 1);
            Ok(json!(
                doc.transact("Duplicate Layer Comp", |d| d.add_comp(c, at))?
            ))
        })(),
        Command::MoveLayerComp { comp, index } => doc
            .transact("Move Layer Comp", |d| d.move_comp(*comp, *index))
            .map(|_| Value::Null),
        _ => return None,
    };
    Some(r)
}
