//! The document: canvas properties, layer tree, selection, transactions.

use crate::channels::AlphaChannel;
use crate::comps::{LayerComp, MAX_LAYER_COMPS};
use crate::dirty::DirtyRegion;
use crate::history::{CanvasProps, History, HistoryEntry, Snapshot, visit_layer_tiles};
use crate::layer::{Layer, LayerKind, RasterContent};
use crate::mode::{ImageMode, Projector};
use crate::paths::{DocPath, MAX_DOC_PATHS, VectorPath};
use crate::selection::Selection;
use crate::timeline::Timeline;
use engine_color::ColorSpace;
use engine_core::MAX_DIMENSION;
use engine_core::error::{EngineError, EngineResult};
use engine_core::geom::IRect;
use engine_core::ids::LayerId;
use engine_core::mask::MaskGrid;
use engine_core::pixel::BitDepth;
use rustc_hash::{FxHashMap, FxHashSet};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Guide {
    pub horizontal: bool,
    pub position: f64,
}

/// Opaque metadata blocks preserved from imported files.
#[derive(Clone, Debug, Default)]
pub struct DocMetadata {
    pub icc_profile: Option<Arc<Vec<u8>>>,
    pub exif: Option<Arc<Vec<u8>>>,
    pub source_format: Option<String>,
}

/// Photoshop allows 56 channels including the color channels.
pub const MAX_ALPHA_CHANNELS: usize = 53;

fn channel_not_found(id: u32) -> EngineError {
    EngineError::InvalidParameter(format!("alpha channel {id} not found"))
}

struct Transaction {
    label: String,
    depth: u32,
    touched: FxHashSet<LayerId>,
    layers_before: Vec<(LayerId, Option<Layer>)>,
    root_before: Option<Vec<LayerId>>,
    selection_before: Option<Selection>,
    canvas_before: Option<CanvasProps>,
    channels_before: Option<Vec<AlphaChannel>>,
    paths_before: Option<Vec<DocPath>>,
    comps_before: Option<Vec<LayerComp>>,
    timeline_before: Option<Timeline>,
    dirty: DirtyRegion,
}

pub struct Document {
    pub name: String,
    width: u32,
    height: u32,
    pub dpi: f64,
    depth: BitDepth,
    pub color_space: ColorSpace,
    mode: ImageMode,
    pub metadata: DocMetadata,
    layers: FxHashMap<LayerId, Layer>,
    root: Vec<LayerId>,
    next_id: u64,
    next_revision: u64,
    selection: Selection,
    /// Last non-empty selection, for "Reselect".
    pub last_selection: Option<Selection>,
    selection_revision: u64,
    channels: Vec<AlphaChannel>,
    next_channel_id: u32,
    channels_revision: u64,
    paths: Vec<DocPath>,
    next_path_id: u32,
    paths_revision: u64,
    comps: Vec<LayerComp>,
    next_comp_id: u32,
    comps_revision: u64,
    timeline: Timeline,
    next_frame_id: u32,
    timeline_revision: u64,
    pub guides: Vec<Guide>,
    pub active_layer: Option<LayerId>,
    pub selected_layers: Vec<LayerId>,
    history: History,
    tx: Option<Transaction>,
    dirty: DirtyRegion,
    saved_state: Option<u64>,
    structure_revision: u64,
}

/// Projects a raster layer's pixels inside `rects` (document space) onto a
/// mode, in blocks. Returns whether anything changed.
fn project_raster(r: &mut RasterContent, rects: &[IRect], proj: &Projector) -> bool {
    let bounds = r.bounds();
    let mut changed = false;
    for rect in rects {
        let area = rect.intersect(&bounds);
        let mut y = area.y;
        while y < area.bottom() {
            let h = 512.min(area.bottom() - y);
            let mut x = area.x;
            while x < area.right() {
                let w = 512.min(area.right() - x);
                let block = IRect::new(x, y, w, h);
                if let Ok(mut b) = engine_core::buffer::ImageBuf::new(block) {
                    r.pixels.read_into(&mut b, r.offset);
                    if proj.project(&mut b, false) {
                        r.pixels.write_from(&b, block, r.offset);
                        changed = true;
                    }
                }
                x += w;
            }
            y += h;
        }
    }
    changed
}

pub fn validate_dimensions(width: u32, height: u32) -> EngineResult<()> {
    if width == 0 || height == 0 || width > MAX_DIMENSION || height > MAX_DIMENSION {
        return Err(EngineError::InvalidDimensions {
            width: width as u64,
            height: height as u64,
        });
    }
    Ok(())
}

impl Document {
    pub fn new(
        name: impl Into<String>,
        width: u32,
        height: u32,
        depth: BitDepth,
    ) -> EngineResult<Self> {
        validate_dimensions(width, height)?;
        Ok(Document {
            name: name.into(),
            width,
            height,
            dpi: 72.0,
            depth,
            color_space: ColorSpace::Srgb,
            mode: ImageMode::Rgb,
            metadata: DocMetadata::default(),
            layers: FxHashMap::default(),
            root: Vec::new(),
            next_id: 1,
            next_revision: 1,
            selection: Selection::none(),
            last_selection: None,
            selection_revision: 0,
            channels: Vec::new(),
            next_channel_id: 1,
            channels_revision: 0,
            paths: Vec::new(),
            next_path_id: 1,
            paths_revision: 0,
            comps: Vec::new(),
            next_comp_id: 1,
            comps_revision: 0,
            timeline: Timeline::default(),
            next_frame_id: 1,
            timeline_revision: 0,
            guides: Vec::new(),
            active_layer: None,
            selected_layers: Vec::new(),
            history: History::default(),
            tx: None,
            dirty: DirtyRegion::default(),
            saved_state: Some(0),
            structure_revision: 0,
        })
    }

    // ---------------------------------------------------------------- properties

    pub fn width(&self) -> u32 {
        self.width
    }
    pub fn height(&self) -> u32 {
        self.height
    }
    pub fn depth(&self) -> BitDepth {
        self.depth
    }
    pub fn canvas_rect(&self) -> IRect {
        IRect::new(0, 0, self.width as i32, self.height as i32)
    }
    pub fn selection(&self) -> &Selection {
        &self.selection
    }
    pub fn selection_revision(&self) -> u64 {
        self.selection_revision
    }
    pub fn structure_revision(&self) -> u64 {
        self.structure_revision
    }
    pub fn history(&self) -> &History {
        &self.history
    }
    pub fn history_mut(&mut self) -> &mut History {
        &mut self.history
    }

    pub fn layer(&self, id: LayerId) -> Option<&Layer> {
        self.layers.get(&id)
    }

    pub fn layer_count(&self) -> usize {
        self.layers.len()
    }

    pub fn root(&self) -> &[LayerId] {
        &self.root
    }

    pub fn layers(&self) -> impl Iterator<Item = &Layer> {
        self.layers.values()
    }

    /// Children of `parent` (`None` = document root), bottom to top.
    pub fn children_of(&self, parent: Option<LayerId>) -> &[LayerId] {
        match parent {
            None => &self.root,
            Some(p) => self.layers.get(&p).map(|l| l.children()).unwrap_or(&[]),
        }
    }

    /// `Some(parent)` if the layer exists (`Some(None)` for root children).
    pub fn parent_of(&self, id: LayerId) -> Option<Option<LayerId>> {
        if self.root.contains(&id) {
            return Some(None);
        }
        self.layers
            .values()
            .find(|l| l.children().contains(&id))
            .map(|l| Some(l.id))
    }

    pub fn index_in_parent(&self, id: LayerId) -> Option<(Option<LayerId>, usize)> {
        let parent = self.parent_of(id)?;
        let idx = self.children_of(parent).iter().position(|c| *c == id)?;
        Some((parent, idx))
    }

    /// True if `id` is `ancestor` or nested anywhere inside it.
    pub fn is_within(&self, id: LayerId, ancestor: LayerId) -> bool {
        let mut cur = Some(id);
        while let Some(c) = cur {
            if c == ancestor {
                return true;
            }
            cur = self.parent_of(c).flatten();
        }
        false
    }

    /// All layers in display order (top to bottom, depth-first), with depth.
    pub fn flatten_tree(&self) -> Vec<(LayerId, usize)> {
        fn walk(doc: &Document, ids: &[LayerId], depth: usize, out: &mut Vec<(LayerId, usize)>) {
            for id in ids.iter().rev() {
                out.push((*id, depth));
                if let Some(l) = doc.layers.get(id) {
                    walk(doc, l.children(), depth + 1, out);
                }
            }
        }
        let mut out = Vec::new();
        walk(self, &self.root, 0, &mut out);
        out
    }

    /// All raster-like layer ids (bottom to top, depth-first).
    pub fn all_ids_bottom_up(&self) -> Vec<LayerId> {
        let mut v: Vec<LayerId> = self.flatten_tree().into_iter().map(|(id, _)| id).collect();
        v.reverse();
        v
    }

    pub fn alloc_id(&mut self) -> LayerId {
        let id = LayerId(self.next_id);
        self.next_id += 1;
        id
    }

    /// Ensures future ids do not collide with `id` (used by project loading).
    pub fn reserve_id(&mut self, id: LayerId) {
        if id.0 >= self.next_id {
            self.next_id = id.0 + 1;
        }
    }

    pub fn next_revision(&mut self) -> u64 {
        let r = self.next_revision;
        self.next_revision += 1;
        r
    }

    // -------------------------------------------------------------- transactions

    pub fn in_transaction(&self) -> bool {
        self.tx.is_some()
    }

    pub fn begin(&mut self, label: impl Into<String>) {
        match &mut self.tx {
            Some(tx) => tx.depth += 1,
            None => {
                self.tx = Some(Transaction {
                    label: label.into(),
                    depth: 1,
                    touched: FxHashSet::default(),
                    layers_before: Vec::new(),
                    root_before: None,
                    selection_before: None,
                    canvas_before: None,
                    channels_before: None,
                    paths_before: None,
                    comps_before: None,
                    timeline_before: None,
                    dirty: DirtyRegion::default(),
                })
            }
        }
    }

    /// Closes the current transaction. Returns `true` if a history entry was recorded.
    pub fn commit(&mut self) -> bool {
        let Some(tx) = &mut self.tx else { return false };
        if tx.depth > 1 {
            tx.depth -= 1;
            return false;
        }
        self.project_touched();
        let Some(tx) = self.tx.take() else {
            return false;
        };
        let has_changes = !tx.layers_before.is_empty()
            || tx.root_before.is_some()
            || tx.selection_before.is_some()
            || tx.canvas_before.is_some()
            || tx.channels_before.is_some()
            || tx.paths_before.is_some()
            || tx.comps_before.is_some()
            || tx.timeline_before.is_some();
        if !has_changes {
            return false;
        }
        let after = Snapshot {
            layers: tx
                .layers_before
                .iter()
                .map(|(id, _)| (*id, self.layers.get(id).cloned()))
                .collect(),
            root: tx.root_before.as_ref().map(|_| self.root.clone()),
            selection: tx.selection_before.as_ref().map(|_| self.selection.clone()),
            canvas: tx.canvas_before.as_ref().map(|_| self.canvas_props()),
            channels: tx.channels_before.as_ref().map(|_| self.channels.clone()),
            paths: tx.paths_before.as_ref().map(|_| self.paths.clone()),
            comps: tx.comps_before.as_ref().map(|_| self.comps.clone()),
            timeline: tx.timeline_before.as_ref().map(|_| self.timeline.clone()),
        };
        let before = Snapshot {
            layers: tx.layers_before,
            root: tx.root_before,
            selection: tx.selection_before,
            canvas: tx.canvas_before,
            channels: tx.channels_before,
            paths: tx.paths_before,
            comps: tx.comps_before,
            timeline: tx.timeline_before,
        };
        self.history.push(HistoryEntry {
            label: tx.label,
            before,
            after,
            dirty: tx.dirty,
            serial: 0,
        });
        self.enforce_history_budget();
        true
    }

    /// Abandons the current transaction, restoring every touched state.
    pub fn rollback(&mut self) {
        let Some(tx) = self.tx.take() else { return };
        let snap = Snapshot {
            layers: tx.layers_before,
            root: tx.root_before,
            selection: tx.selection_before,
            canvas: tx.canvas_before,
            channels: tx.channels_before,
            paths: tx.paths_before,
            comps: tx.comps_before,
            timeline: tx.timeline_before,
        };
        self.apply_snapshot(&snap);
        self.dirty.merge(&tx.dirty);
    }

    /// Runs `f` inside a transaction; commits on success, rolls back on error.
    pub fn transact<T>(
        &mut self,
        label: &str,
        f: impl FnOnce(&mut Self) -> EngineResult<T>,
    ) -> EngineResult<T> {
        let outer = self.in_transaction();
        self.begin(label);
        match f(self) {
            Ok(v) => {
                self.commit();
                Ok(v)
            }
            Err(e) => {
                if outer {
                    // Let the outer transaction decide; just unwind depth.
                    if let Some(tx) = &mut self.tx {
                        tx.depth = tx.depth.saturating_sub(1).max(1);
                    }
                } else {
                    self.rollback();
                }
                Err(e)
            }
        }
    }

    fn require_tx(&self) -> EngineResult<()> {
        if self.tx.is_none() {
            return Err(EngineError::InvalidParameter(
                "document mutation outside a transaction".into(),
            ));
        }
        Ok(())
    }

    fn touch_layer(&mut self, id: LayerId) {
        if let Some(tx) = &mut self.tx
            && tx.touched.insert(id)
        {
            tx.layers_before.push((id, self.layers.get(&id).cloned()));
        }
    }

    fn touch_root(&mut self) {
        self.structure_revision += 1;
        if let Some(tx) = &mut self.tx
            && tx.root_before.is_none()
        {
            tx.root_before = Some(self.root.clone());
        }
    }

    fn touch_selection(&mut self) {
        self.selection_revision += 1;
        if let Some(tx) = &mut self.tx
            && tx.selection_before.is_none()
        {
            tx.selection_before = Some(self.selection.clone());
        }
    }

    fn touch_comps(&mut self) {
        self.comps_revision += 1;
        if let Some(tx) = &mut self.tx
            && tx.comps_before.is_none()
        {
            tx.comps_before = Some(self.comps.clone());
        }
    }

    fn touch_timeline(&mut self) {
        self.timeline_revision += 1;
        if let Some(tx) = &mut self.tx
            && tx.timeline_before.is_none()
        {
            tx.timeline_before = Some(self.timeline.clone());
        }
    }

    fn touch_paths(&mut self) {
        self.paths_revision += 1;
        if let Some(tx) = &mut self.tx
            && tx.paths_before.is_none()
        {
            tx.paths_before = Some(self.paths.clone());
        }
    }

    fn touch_channels(&mut self) {
        self.channels_revision += 1;
        if let Some(tx) = &mut self.tx
            && tx.channels_before.is_none()
        {
            tx.channels_before = Some(self.channels.clone());
        }
    }

    fn touch_canvas(&mut self) {
        let props = self.canvas_props();
        if let Some(tx) = &mut self.tx
            && tx.canvas_before.is_none()
        {
            tx.canvas_before = Some(props);
        }
    }

    fn canvas_props(&self) -> CanvasProps {
        CanvasProps {
            width: self.width,
            height: self.height,
            dpi: self.dpi,
            depth: self.depth,
            color_space: self.color_space,
            icc_profile: self.metadata.icc_profile.clone(),
            mode: self.mode.clone(),
        }
    }

    /// Image ▸ Mode: the values pixels may take.
    pub fn mode(&self) -> &ImageMode {
        &self.mode
    }

    /// Sets the mode (one undoable step with the rest of the transaction).
    /// Pixels are not converted: callers convert them first.
    pub fn set_mode(&mut self, mode: ImageMode) -> EngineResult<()> {
        self.require_tx()?;
        mode.validate()?;
        self.touch_canvas();
        self.mode = mode;
        self.mark_all_dirty();
        Ok(())
    }

    /// Internal: sets the mode without history (project loading).
    pub fn load_mode(&mut self, mode: ImageMode) -> EngineResult<()> {
        mode.validate()?;
        self.mode = mode;
        self.dirty.add_full();
        Ok(())
    }

    /// Projects the pixels the open transaction changed onto the mode.
    fn project_touched(&mut self) {
        let Some(tx) = &self.tx else { return };
        if matches!(self.mode, ImageMode::Rgb | ImageMode::Lab) || tx.dirty.is_empty() {
            return;
        }
        let canvas = self.canvas_rect();
        let rects: Vec<IRect> = if tx.dirty.is_full() {
            vec![canvas]
        } else {
            tx.dirty.rects().to_vec()
        };
        let mut ids: Vec<LayerId> = tx.touched.iter().copied().collect();
        ids.sort();
        let proj = Projector::new(&self.mode, self.color_space);
        for id in ids {
            let rev = self.next_revision();
            let Some(l) = self.layers.get_mut(&id) else {
                continue;
            };
            let LayerKind::Raster(r) = &mut l.kind else {
                continue;
            };
            if project_raster(r, &rects, &proj) {
                l.revision = rev;
            }
        }
    }

    /// Mutable access to a layer within the current transaction. Records the
    /// layer's prior state on first access and bumps its revision.
    pub fn layer_mut(&mut self, id: LayerId) -> EngineResult<&mut Layer> {
        self.require_tx()?;
        if !self.layers.contains_key(&id) {
            return Err(EngineError::LayerNotFound(id.0));
        }
        self.touch_layer(id);
        let rev = self.next_revision();
        let l = self
            .layers
            .get_mut(&id)
            .ok_or(EngineError::LayerNotFound(id.0))?;
        l.revision = rev;
        Ok(l)
    }

    /// Records a region that must be recomposited.
    pub fn mark_dirty(&mut self, r: IRect) {
        let r = r.intersect(&self.canvas_rect());
        self.dirty.add(r);
        if let Some(tx) = &mut self.tx {
            tx.dirty.add(r);
        }
    }

    pub fn mark_all_dirty(&mut self) {
        self.dirty.add_full();
        if let Some(tx) = &mut self.tx {
            tx.dirty.add_full();
        }
    }

    pub fn take_dirty(&mut self) -> DirtyRegion {
        self.dirty.take()
    }

    pub fn peek_dirty(&self) -> &DirtyRegion {
        &self.dirty
    }

    // ------------------------------------------------------------ structure ops

    fn siblings_mut(&mut self, parent: Option<LayerId>) -> EngineResult<&mut Vec<LayerId>> {
        match parent {
            None => {
                self.touch_root();
                Ok(&mut self.root)
            }
            Some(p) => {
                self.touch_layer(p);
                self.structure_revision += 1;
                match self.layers.get_mut(&p).map(|l| &mut l.kind) {
                    Some(LayerKind::Group { children, .. }) => Ok(children),
                    Some(_) => Err(EngineError::UnsupportedLayerKind("parent is not a group")),
                    None => Err(EngineError::LayerNotFound(p.0)),
                }
            }
        }
    }

    /// Inserts `layer` into `parent` at `index` (0 = bottom). The layer's id
    /// must be fresh (from [`alloc_id`](Self::alloc_id)).
    pub fn insert_layer(
        &mut self,
        mut layer: Layer,
        parent: Option<LayerId>,
        index: usize,
    ) -> EngineResult<LayerId> {
        self.require_tx()?;
        let id = layer.id;
        if self.layers.contains_key(&id) {
            return Err(EngineError::InvalidParameter(format!(
                "duplicate layer id {id}"
            )));
        }
        if let Some(p) = parent
            && !self.layers.get(&p).is_some_and(|l| l.is_group())
        {
            return Err(EngineError::UnsupportedLayerKind("parent is not a group"));
        }
        self.reserve_id(id);
        layer.revision = self.next_revision();
        let bounds = layer.affected_bounds(self.canvas_rect());
        self.touch_layer(id);
        self.layers.insert(id, layer);
        let sib = self.siblings_mut(parent)?;
        let idx = index.min(sib.len());
        sib.insert(idx, id);
        self.mark_dirty(bounds);
        Ok(id)
    }

    /// Inserts a layer directly above `above` (same parent), or at the top of
    /// the root when `above` is `None`.
    pub fn insert_above(&mut self, layer: Layer, above: Option<LayerId>) -> EngineResult<LayerId> {
        match above.and_then(|a| self.index_in_parent(a)) {
            Some((parent, idx)) => {
                // Inserting above a group places the layer inside the parent of the group.
                self.insert_layer(layer, parent, idx + 1)
            }
            None => {
                let n = self.root.len();
                self.insert_layer(layer, None, n)
            }
        }
    }

    /// Creates an empty raster layer above `above`.
    pub fn new_raster_layer(
        &mut self,
        name: &str,
        above: Option<LayerId>,
    ) -> EngineResult<LayerId> {
        let id = self.alloc_id();
        let layer = Layer::new(id, name, LayerKind::Raster(RasterContent::new(self.depth)));
        self.insert_above(layer, above)
    }

    /// Removes a layer and (recursively) its children.
    pub fn delete_layer(&mut self, id: LayerId) -> EngineResult<()> {
        self.require_tx()?;
        let (parent, _) = self
            .index_in_parent(id)
            .ok_or(EngineError::LayerNotFound(id.0))?;
        let mut stack = vec![id];
        let mut all = Vec::new();
        while let Some(c) = stack.pop() {
            all.push(c);
            if let Some(l) = self.layers.get(&c) {
                stack.extend_from_slice(l.children());
            }
        }
        let canvas = self.canvas_rect();
        for c in &all {
            if let Some(l) = self.layers.get(c) {
                let b = l.affected_bounds(canvas);
                self.mark_dirty(b);
            }
            self.touch_layer(*c);
        }
        self.siblings_mut(parent)?.retain(|c| *c != id);
        for c in &all {
            self.layers.remove(c);
        }
        if self.active_layer.is_some_and(|a| all.contains(&a)) {
            self.active_layer = None;
        }
        self.selected_layers.retain(|s| !all.contains(s));
        Ok(())
    }

    /// Moves a layer to `parent` at `index` (index in the destination list
    /// after removal of the layer from its current position).
    pub fn move_layer(
        &mut self,
        id: LayerId,
        parent: Option<LayerId>,
        index: usize,
    ) -> EngineResult<()> {
        self.require_tx()?;
        let (old_parent, _) = self
            .index_in_parent(id)
            .ok_or(EngineError::LayerNotFound(id.0))?;
        if let Some(p) = parent {
            if self.is_within(p, id) {
                return Err(EngineError::InvalidParameter(
                    "cannot move a group into itself".into(),
                ));
            }
            if !self.layers.get(&p).is_some_and(|l| l.is_group()) {
                return Err(EngineError::UnsupportedLayerKind("parent is not a group"));
            }
            if self.layers.get(&id).is_some_and(|l| l.is_artboard()) {
                return Err(EngineError::InvalidParameter(
                    "artboards cannot be put in groups".into(),
                ));
            }
        }
        if self.layers.get(&id).is_some_and(|l| l.background) {
            return Err(EngineError::LayerLocked);
        }
        self.siblings_mut(old_parent)?.retain(|c| *c != id);
        let sib = self.siblings_mut(parent)?;
        let idx = index.min(sib.len());
        sib.insert(idx, id);
        let b = self
            .layers
            .get(&id)
            .map(|l| l.affected_bounds(self.canvas_rect()))
            .unwrap_or(IRect::EMPTY);
        self.mark_dirty(b);
        // Clipping relationships depend on order; conservatively repaint.
        self.mark_all_dirty();
        Ok(())
    }

    /// Duplicates a layer (deep for groups). The copy is placed above the original.
    pub fn duplicate_layer(&mut self, id: LayerId) -> EngineResult<LayerId> {
        self.require_tx()?;
        let (parent, idx) = self
            .index_in_parent(id)
            .ok_or(EngineError::LayerNotFound(id.0))?;
        let new_id = self.clone_subtree(id)?;
        if let Some(l) = self.layers.get_mut(&new_id) {
            l.background = false;
            if !l.name.ends_with(" copy") {
                l.name.push_str(" copy");
            }
        }
        self.siblings_mut(parent)?.insert(idx + 1, new_id);
        let b = self
            .layers
            .get(&new_id)
            .map(|l| l.affected_bounds(self.canvas_rect()))
            .unwrap_or(IRect::EMPTY);
        self.mark_dirty(b);
        Ok(new_id)
    }

    fn clone_subtree(&mut self, id: LayerId) -> EngineResult<LayerId> {
        let src = self
            .layers
            .get(&id)
            .cloned()
            .ok_or(EngineError::LayerNotFound(id.0))?;
        let new_id = self.alloc_id();
        let mut copy = src;
        copy.id = new_id;
        copy.seed = new_id.0.wrapping_mul(0x9E37_79B9_7F4A_7C15);
        copy.revision = self.next_revision();
        if let LayerKind::Group { children, .. } = &copy.kind {
            let kids = children.clone();
            let mut new_kids = Vec::with_capacity(kids.len());
            for k in kids {
                new_kids.push(self.clone_subtree(k)?);
            }
            if let LayerKind::Group { children, .. } = &mut copy.kind {
                *children = new_kids;
            }
        }
        self.touch_layer(new_id);
        self.layers.insert(new_id, copy);
        Ok(new_id)
    }

    /// Wraps `ids` (which must share a parent) in a new group placed at the
    /// position of the topmost of them.
    pub fn group_layers(&mut self, ids: &[LayerId], name: &str) -> EngineResult<LayerId> {
        self.require_tx()?;
        if ids.is_empty() {
            return Err(EngineError::Noop("no layers to group"));
        }
        let parent = self
            .parent_of(ids[0])
            .ok_or(EngineError::LayerNotFound(ids[0].0))?;
        let siblings = self.children_of(parent).to_vec();
        let mut ordered: Vec<LayerId> = siblings
            .iter()
            .copied()
            .filter(|s| ids.contains(s))
            .collect();
        if ordered.len() != ids.len() {
            return Err(EngineError::InvalidParameter(
                "layers to group must share a parent".into(),
            ));
        }
        if ordered
            .iter()
            .any(|i| self.layers.get(i).is_some_and(|l| l.background))
        {
            return Err(EngineError::LayerLocked);
        }
        if ordered
            .iter()
            .any(|i| self.layers.get(i).is_some_and(|l| l.is_artboard()))
        {
            return Err(EngineError::InvalidParameter(
                "artboards cannot be put in groups".into(),
            ));
        }
        let top_idx = siblings.iter().rposition(|s| ids.contains(s)).unwrap_or(0);
        let below_removed = siblings[..top_idx]
            .iter()
            .filter(|s| ids.contains(s))
            .count();
        let gid = self.alloc_id();
        let group = Layer::new(
            gid,
            name,
            LayerKind::Group {
                children: Vec::new(),
                pass_through: true,
                expanded: true,
            },
        );
        self.siblings_mut(parent)?.retain(|c| !ids.contains(c));
        let insert_at = top_idx - below_removed;
        let mut g = group;
        g.revision = self.next_revision();
        if let LayerKind::Group { children, .. } = &mut g.kind {
            children.append(&mut ordered);
        }
        self.touch_layer(gid);
        self.layers.insert(gid, g);
        self.siblings_mut(parent)?.insert(insert_at, gid);
        self.mark_all_dirty();
        Ok(gid)
    }

    /// Replaces a group by its children.
    pub fn ungroup(&mut self, gid: LayerId) -> EngineResult<Vec<LayerId>> {
        self.require_tx()?;
        let children = match self.layers.get(&gid).map(|l| &l.kind) {
            Some(LayerKind::Group { children, .. }) => children.clone(),
            Some(_) => return Err(EngineError::UnsupportedLayerKind("not a group")),
            None => return Err(EngineError::LayerNotFound(gid.0)),
        };
        let (parent, idx) = self
            .index_in_parent(gid)
            .ok_or(EngineError::LayerNotFound(gid.0))?;
        self.touch_layer(gid);
        let sib = self.siblings_mut(parent)?;
        sib.remove(idx);
        for (k, c) in children.iter().enumerate() {
            sib.insert(idx + k, *c);
        }
        self.layers.remove(&gid);
        if self.active_layer == Some(gid) {
            self.active_layer = children.last().copied();
        }
        self.mark_all_dirty();
        Ok(children)
    }

    pub fn set_selection(&mut self, sel: Selection) -> EngineResult<()> {
        self.require_tx()?;
        self.touch_selection();
        if self.selection.is_active() {
            self.last_selection = Some(self.selection.clone());
        }
        self.selection = sel;
        Ok(())
    }

    /// The selection as an editable mask (Quick Mask editing). With nothing
    /// selected the mask starts fully selected. Unlike
    /// [`Document::set_selection`] it leaves "Reselect" unchanged.
    pub fn selection_mask_mut(&mut self) -> EngineResult<&mut MaskGrid> {
        self.require_tx()?;
        self.touch_selection();
        Ok(self
            .selection
            .mask
            .get_or_insert_with(|| MaskGrid::new(255)))
    }

    // ---------------------------------------------------------------- paths

    /// Paths of the Paths panel, in panel order.
    pub fn paths(&self) -> &[DocPath] {
        &self.paths
    }

    pub fn path(&self, id: u32) -> Option<&DocPath> {
        self.paths.iter().find(|p| p.id == id)
    }

    pub fn work_path(&self) -> Option<&DocPath> {
        self.paths.iter().find(|p| p.work)
    }

    pub fn paths_revision(&self) -> u64 {
        self.paths_revision
    }

    fn path_index(&self, id: u32) -> EngineResult<usize> {
        self.paths
            .iter()
            .position(|p| p.id == id)
            .ok_or(EngineError::InvalidParameter(format!("no path {id}")))
    }

    /// Adds a saved path, or replaces the work path when `work` is set.
    pub fn add_path(&mut self, name: &str, path: VectorPath, work: bool) -> EngineResult<u32> {
        self.require_tx()?;
        let name = crate::paths::validate_path_name(name)?;
        if work && let Some(i) = self.paths.iter().position(|p| p.work) {
            self.touch_paths();
            let id = self.paths[i].id;
            self.paths[i].path = std::sync::Arc::new(path);
            return Ok(id);
        }
        if self.paths.len() >= MAX_DOC_PATHS {
            return Err(EngineError::InvalidParameter(format!(
                "a document holds at most {MAX_DOC_PATHS} paths"
            )));
        }
        self.touch_paths();
        let id = self.next_path_id;
        self.next_path_id += 1;
        self.paths.push(DocPath {
            id,
            name,
            work,
            path: std::sync::Arc::new(path),
        });
        Ok(id)
    }

    pub fn set_path(&mut self, id: u32, path: VectorPath) -> EngineResult<()> {
        self.require_tx()?;
        let i = self.path_index(id)?;
        self.touch_paths();
        self.paths[i].path = std::sync::Arc::new(path);
        Ok(())
    }

    /// Renames a path; a work path becomes a saved path.
    pub fn rename_path(&mut self, id: u32, name: &str) -> EngineResult<()> {
        self.require_tx()?;
        let name = crate::paths::validate_path_name(name)?;
        let i = self.path_index(id)?;
        self.touch_paths();
        self.paths[i].name = name;
        self.paths[i].work = false;
        Ok(())
    }

    pub fn remove_path(&mut self, id: u32) -> EngineResult<DocPath> {
        self.require_tx()?;
        let i = self.path_index(id)?;
        self.touch_paths();
        Ok(self.paths.remove(i))
    }

    pub fn move_path(&mut self, id: u32, index: usize) -> EngineResult<()> {
        self.require_tx()?;
        let i = self.path_index(id)?;
        self.touch_paths();
        let p = self.paths.remove(i);
        let index = index.min(self.paths.len());
        self.paths.insert(index, p);
        Ok(())
    }

    /// Applies `f` to every path's points (whole-document geometry).
    pub fn map_path_points(&mut self, f: impl Fn(f32, f32) -> (f32, f32)) -> EngineResult<()> {
        self.require_tx()?;
        if self.paths.is_empty() {
            return Ok(());
        }
        self.touch_paths();
        for p in self.paths.iter_mut() {
            std::sync::Arc::make_mut(&mut p.path).map_points(&f);
        }
        Ok(())
    }

    // ---------------------------------------------------------------- comps

    /// Layer comps in panel order.
    pub fn comps(&self) -> &[LayerComp] {
        &self.comps
    }

    pub fn comp(&self, id: u32) -> Option<&LayerComp> {
        self.comps.iter().find(|c| c.id == id)
    }

    pub fn comps_revision(&self) -> u64 {
        self.comps_revision
    }

    fn comp_index(&self, id: u32) -> EngineResult<usize> {
        self.comps
            .iter()
            .position(|c| c.id == id)
            .ok_or_else(|| EngineError::InvalidParameter(format!("no layer comp {id}")))
    }

    /// Adds a comp (its id is assigned); returns the id.
    pub fn add_comp(&mut self, mut comp: LayerComp, index: Option<usize>) -> EngineResult<u32> {
        self.require_tx()?;
        if self.comps.len() >= MAX_LAYER_COMPS {
            return Err(EngineError::InvalidParameter(format!(
                "a document holds at most {MAX_LAYER_COMPS} layer comps"
            )));
        }
        comp.name = crate::comps::validate_comp_name(&comp.name)?;
        comp.comment = crate::comps::validate_comp_comment(&comp.comment);
        self.touch_comps();
        comp.id = self.next_comp_id;
        self.next_comp_id += 1;
        let id = comp.id;
        let at = index.unwrap_or(self.comps.len()).min(self.comps.len());
        self.comps.insert(at, comp);
        Ok(id)
    }

    /// Replaces a comp's contents (the id stays).
    pub fn set_comp(&mut self, id: u32, mut comp: LayerComp) -> EngineResult<()> {
        self.require_tx()?;
        let i = self.comp_index(id)?;
        comp.name = crate::comps::validate_comp_name(&comp.name)?;
        comp.comment = crate::comps::validate_comp_comment(&comp.comment);
        comp.id = id;
        self.touch_comps();
        self.comps[i] = comp;
        Ok(())
    }

    pub fn remove_comp(&mut self, id: u32) -> EngineResult<LayerComp> {
        self.require_tx()?;
        let i = self.comp_index(id)?;
        self.touch_comps();
        Ok(self.comps.remove(i))
    }

    pub fn move_comp(&mut self, id: u32, index: usize) -> EngineResult<()> {
        self.require_tx()?;
        let i = self.comp_index(id)?;
        self.touch_comps();
        let c = self.comps.remove(i);
        let index = index.min(self.comps.len());
        self.comps.insert(index, c);
        Ok(())
    }

    /// Internal: replaces the comps without history (file loading).
    pub fn load_comps(&mut self, comps: Vec<LayerComp>) {
        self.next_comp_id = comps.iter().map(|c| c.id + 1).max().unwrap_or(1);
        self.comps = comps;
        self.comps_revision += 1;
    }

    /// Internal: replaces the paths without history (file loading).
    pub fn load_paths(&mut self, paths: Vec<DocPath>) {
        self.next_path_id = paths.iter().map(|p| p.id + 1).max().unwrap_or(1);
        self.paths = paths;
        self.paths_revision += 1;
    }

    // ---------------------------------------------------------------- timeline

    pub fn timeline(&self) -> &Timeline {
        &self.timeline
    }

    pub fn timeline_revision(&self) -> u64 {
        self.timeline_revision
    }

    pub fn alloc_frame_id(&mut self) -> u32 {
        let id = self.next_frame_id;
        self.next_frame_id += 1;
        id
    }

    /// Replaces the timeline inside a transaction (undoable).
    pub fn set_timeline(&mut self, timeline: Timeline) -> EngineResult<()> {
        self.require_tx()?;
        self.touch_timeline();
        if let Some(max_id) = timeline.frames.iter().map(|f| f.id).max() {
            self.next_frame_id = self.next_frame_id.max(max_id + 1);
        }
        self.timeline = timeline;
        Ok(())
    }

    /// Internal: replaces the timeline without history (project loading).
    pub fn load_timeline(&mut self, timeline: Timeline) {
        self.next_frame_id = timeline.frames.iter().map(|f| f.id + 1).max().unwrap_or(1);
        self.timeline = timeline;
        self.timeline_revision += 1;
    }

    /// Creates a lightweight copy-on-write snapshot of this document (with
    /// empty history) suitable for offscreen multi-frame rendering such as
    /// animated GIF export without mutating the live document.
    pub fn clone_snapshot(&self) -> Document {
        Document {
            name: self.name.clone(),
            width: self.width,
            height: self.height,
            dpi: self.dpi,
            depth: self.depth,
            color_space: self.color_space,
            mode: self.mode.clone(),
            metadata: self.metadata.clone(),
            layers: self.layers.clone(),
            root: self.root.clone(),
            next_id: self.next_id,
            next_revision: self.next_revision,
            selection: self.selection.clone(),
            last_selection: None,
            selection_revision: 0,
            channels: self.channels.clone(),
            next_channel_id: self.next_channel_id,
            channels_revision: 0,
            paths: self.paths.clone(),
            next_path_id: self.next_path_id,
            paths_revision: 0,
            comps: self.comps.clone(),
            next_comp_id: self.next_comp_id,
            comps_revision: 0,
            timeline: self.timeline.clone(),
            next_frame_id: self.next_frame_id,
            timeline_revision: 0,
            guides: self.guides.clone(),
            active_layer: self.active_layer,
            selected_layers: self.selected_layers.clone(),
            history: History::default(),
            tx: None,
            dirty: DirtyRegion::default(),
            saved_state: Some(0),
            structure_revision: self.structure_revision,
        }
    }

    // ---------------------------------------------------------------- channels

    pub fn channels(&self) -> &[AlphaChannel] {
        &self.channels
    }

    pub fn channel(&self, id: u32) -> Option<&AlphaChannel> {
        self.channels.iter().find(|c| c.id == id)
    }

    pub fn channels_revision(&self) -> u64 {
        self.channels_revision
    }

    /// Appends an alpha channel and returns its id.
    pub fn add_channel(&mut self, name: &str, mask: MaskGrid) -> EngineResult<u32> {
        self.require_tx()?;
        if self.channels.len() >= MAX_ALPHA_CHANNELS {
            return Err(EngineError::InvalidParameter(format!(
                "a document holds at most {MAX_ALPHA_CHANNELS} alpha channels"
            )));
        }
        self.touch_channels();
        let id = self.next_channel_id;
        self.next_channel_id += 1;
        self.channels.push(AlphaChannel::new(id, name, mask));
        Ok(id)
    }

    pub fn channel_mut(&mut self, id: u32) -> EngineResult<&mut AlphaChannel> {
        self.require_tx()?;
        if self.channel(id).is_none() {
            return Err(channel_not_found(id));
        }
        self.touch_channels();
        self.channels
            .iter_mut()
            .find(|c| c.id == id)
            .ok_or_else(|| channel_not_found(id))
    }

    pub fn remove_channel(&mut self, id: u32) -> EngineResult<AlphaChannel> {
        self.require_tx()?;
        let i = self
            .channels
            .iter()
            .position(|c| c.id == id)
            .ok_or_else(|| channel_not_found(id))?;
        self.touch_channels();
        Ok(self.channels.remove(i))
    }

    /// Moves a channel to `index` in the channel list.
    pub fn move_channel(&mut self, id: u32, index: usize) -> EngineResult<()> {
        self.require_tx()?;
        let i = self
            .channels
            .iter()
            .position(|c| c.id == id)
            .ok_or_else(|| channel_not_found(id))?;
        self.touch_channels();
        let c = self.channels.remove(i);
        let index = index.min(self.channels.len());
        self.channels.insert(index, c);
        Ok(())
    }

    /// Internal: replaces the channels without history (project loading).
    pub fn load_channels(&mut self, channels: Vec<AlphaChannel>) {
        self.next_channel_id = channels.iter().map(|c| c.id + 1).max().unwrap_or(1);
        self.channels = channels;
        self.channels_revision += 1;
    }

    /// Changes canvas size (layers keep their document positions).
    pub fn set_canvas_size(&mut self, width: u32, height: u32) -> EngineResult<()> {
        self.require_tx()?;
        validate_dimensions(width, height)?;
        self.touch_canvas();
        self.width = width;
        self.height = height;
        self.mark_all_dirty();
        Ok(())
    }

    pub fn set_dpi(&mut self, dpi: f64) -> EngineResult<()> {
        self.require_tx()?;
        if !(dpi.is_finite() && (1.0..=100_000.0).contains(&dpi)) {
            return Err(EngineError::InvalidParameter(
                "resolution out of range".into(),
            ));
        }
        self.touch_canvas();
        self.dpi = dpi;
        Ok(())
    }

    /// Converts every raster layer to another bit depth (one history step).
    pub fn set_depth(&mut self, depth: BitDepth) -> EngineResult<()> {
        self.require_tx()?;
        if depth == self.depth {
            return Ok(());
        }
        let ids: Vec<LayerId> = self.layers.keys().copied().collect();
        for id in ids {
            let l = self.layer_mut(id)?;
            match &mut l.kind {
                LayerKind::Raster(r) => r.pixels = r.pixels.converted(depth),
                LayerKind::Text(t) => t.cache_valid = false,
                LayerKind::Shape(s) => s.cache_valid = false,
                LayerKind::SmartObject(s) => s.cache_valid = false,
                _ => {}
            }
        }
        self.touch_canvas();
        self.depth = depth;
        self.mark_all_dirty();
        Ok(())
    }

    /// Tags the document with another working space without changing pixel
    /// values (their appearance is reinterpreted). The embedded ICC profile,
    /// which no longer describes the pixels, is dropped.
    pub fn assign_color_space(&mut self, space: ColorSpace) -> EngineResult<()> {
        self.require_tx()?;
        self.touch_canvas();
        self.color_space = space;
        self.metadata.icc_profile = None;
        self.mark_all_dirty();
        Ok(())
    }

    /// Converts every layer's pixels and colors to another working space
    /// (relative colorimetric, out-of-gamut values clipped; one history
    /// step). Adjustment parameters and layer style colors are kept as they
    /// are. The embedded ICC profile is dropped.
    pub fn convert_color_space(&mut self, space: ColorSpace) -> EngineResult<()> {
        self.require_tx()?;
        if space == self.color_space {
            return Ok(());
        }
        let conv = engine_color::spaces::Conversion::new(self.color_space, space);
        self.convert_with(&conv, space)
    }

    /// Converts every layer's pixels and colors with `conv`, then tags the
    /// document with `space`: the destination of `conv`. Used for
    /// conversions between working spaces and from an embedded ICC
    /// profile. The embedded profile is dropped, since it no longer
    /// describes the pixels.
    pub fn convert_with(
        &mut self,
        conv: &dyn engine_color::PixelConverter,
        space: ColorSpace,
    ) -> EngineResult<()> {
        self.map_colors(conv)?;
        self.touch_canvas();
        self.color_space = space;
        self.metadata.icc_profile = None;
        self.mark_all_dirty();
        Ok(())
    }

    /// Converts every layer's pixels and colors (text, shapes, fills,
    /// gradient stops, smart object sources) with `conv`, keeping the
    /// document's color space. Adjustment parameters and layer style colors
    /// are kept as they are.
    pub fn map_colors(&mut self, conv: &dyn engine_color::PixelConverter) -> EngineResult<()> {
        self.require_tx()?;
        let color = |c: [f32; 3]| -> EngineResult<[f32; 3]> {
            let mut px = [c[0], c[1], c[2], 1.0];
            conv.convert_straight(&mut px).map_err(color_err)?;
            Ok([px[0], px[1], px[2]])
        };
        let rgba = |c: &mut engine_core::pixel::Rgba| -> EngineResult<()> {
            [c.r, c.g, c.b] = color([c.r, c.g, c.b])?;
            Ok(())
        };
        let ids: Vec<LayerId> = self.layers.keys().copied().collect();
        for id in ids {
            let l = self.layer_mut(id)?;
            match &mut l.kind {
                LayerKind::Raster(r) => convert_grid(&mut r.pixels, conv)?,
                LayerKind::Text(t) => {
                    rgba(&mut t.style.color)?;
                    for r in &mut t.runs {
                        rgba(&mut r.style.color)?;
                    }
                    t.cache_valid = false;
                }
                LayerKind::Shape(s) => {
                    if let Some(f) = s.fill.as_mut() {
                        rgba(f)?;
                    }
                    if let Some(st) = s.stroke.as_mut() {
                        rgba(&mut st.color)?;
                    }
                    s.cache_valid = false;
                }
                LayerKind::SmartObject(s) => {
                    let mut pixels = s.source.pixels.clone();
                    convert_grid(&mut pixels, conv)?;
                    s.source = std::sync::Arc::new(crate::layer::SmartSource {
                        width: s.source.width,
                        height: s.source.height,
                        pixels,
                        name: s.source.name.clone(),
                    });
                    s.cache_valid = false;
                }
                LayerKind::Fill(crate::layer::FillContent::Solid { color }) => rgba(color)?,
                LayerKind::Fill(crate::layer::FillContent::Gradient(g)) => {
                    for stop in &mut g.gradient.color_stops {
                        stop.color = color(stop.color)?;
                    }
                }
                LayerKind::Group { .. } | LayerKind::Adjustment(_) => {}
            }
        }
        self.mark_all_dirty();
        Ok(())
    }

    /// Internal: replaces the layer table wholesale (project loading).
    pub fn load_layers(&mut self, layers: Vec<Layer>, root: Vec<LayerId>) -> EngineResult<()> {
        let mut map = FxHashMap::default();
        for l in layers {
            self.reserve_id(l.id);
            if map.insert(l.id, l).is_some() {
                return Err(EngineError::Project("duplicate layer id".into()));
            }
        }
        // Validate tree: every child exists, every layer reachable exactly once.
        let mut seen = FxHashSet::default();
        let mut stack: Vec<LayerId> = root.clone();
        while let Some(id) = stack.pop() {
            let l = map
                .get(&id)
                .ok_or_else(|| EngineError::Project(format!("missing layer {id}")))?;
            if !seen.insert(id) {
                return Err(EngineError::Project(
                    "layer referenced twice (cycle)".into(),
                ));
            }
            stack.extend_from_slice(l.children());
        }
        if seen.len() != map.len() {
            return Err(EngineError::Project("unreachable layers".into()));
        }
        for l in map.values_mut() {
            l.revision = self.next_revision;
            self.next_revision += 1;
        }
        self.layers = map;
        self.root = root;
        self.structure_revision += 1;
        self.mark_all_dirty();
        Ok(())
    }

    /// Updates derived, cached layer data (text/shape/smart-object
    /// rasterizations) without recording history. Marks the affected area
    /// dirty so the composite refreshes.
    pub fn update_derived(&mut self, id: LayerId, f: impl FnOnce(&mut Layer)) -> EngineResult<()> {
        let canvas = self.canvas_rect();
        let rev = self.next_revision();
        let l = self
            .layers
            .get_mut(&id)
            .ok_or(EngineError::LayerNotFound(id.0))?;
        let before = l.affected_bounds(canvas);
        f(l);
        l.revision = rev;
        let after = l.affected_bounds(canvas);
        self.mark_dirty(before.union(&after).intersect(&canvas));
        Ok(())
    }

    /// Layers whose derived cache must be rebuilt.
    pub fn stale_layers(&self) -> Vec<LayerId> {
        let mut v: Vec<LayerId> = self
            .layers
            .values()
            .filter(|l| match &l.kind {
                LayerKind::Text(t) => !t.cache_valid || t.layout.is_none(),
                LayerKind::Shape(s) => !s.cache_valid,
                LayerKind::SmartObject(s) => !s.cache_valid,
                _ => false,
            })
            .map(|l| l.id)
            .collect();
        v.sort();
        v
    }

    /// Internal: replaces the selection without history (project loading).
    pub fn load_selection(&mut self, sel: Selection) {
        self.selection = sel;
        self.selection_revision += 1;
    }

    // ------------------------------------------------------------------ history

    fn apply_snapshot(&mut self, snap: &Snapshot) {
        let canvas = self.canvas_rect();
        for (id, layer) in &snap.layers {
            if let Some(old) = self.layers.get(id) {
                let b = old.affected_bounds(canvas);
                self.dirty.add(b.intersect(&canvas));
            }
            match layer {
                Some(l) => {
                    let b = l.affected_bounds(canvas);
                    self.dirty.add(b.intersect(&canvas));
                    self.layers.insert(*id, l.clone());
                }
                None => {
                    self.layers.remove(id);
                }
            }
            // Group membership or kind changes can affect clipping/structure.
            if layer.as_ref().is_some_and(|l| l.is_group()) {
                self.structure_revision += 1;
            }
        }
        if let Some(root) = &snap.root {
            self.root = root.clone();
            self.structure_revision += 1;
            self.dirty.add_full();
        }
        if let Some(sel) = &snap.selection {
            self.selection = sel.clone();
            self.selection_revision += 1;
        }
        if let Some(ch) = &snap.channels {
            self.channels = ch.clone();
            self.channels_revision += 1;
        }
        if let Some(p) = &snap.paths {
            self.paths = p.clone();
            self.paths_revision += 1;
        }
        if let Some(c) = &snap.comps {
            self.comps = c.clone();
            self.comps_revision += 1;
        }
        if let Some(t) = &snap.timeline {
            self.timeline = t.clone();
            self.timeline_revision += 1;
        }
        if let Some(c) = &snap.canvas {
            self.width = c.width;
            self.height = c.height;
            self.dpi = c.dpi;
            self.depth = c.depth;
            self.color_space = c.color_space;
            self.metadata.icc_profile = c.icc_profile.clone();
            self.mode = c.mode.clone();
            self.dirty.add_full();
        }
        if !snap.layers.is_empty() {
            self.structure_revision += 1;
        }
        if self
            .active_layer
            .is_some_and(|a| !self.layers.contains_key(&a))
        {
            self.active_layer = self.root.last().copied();
        }
        self.selected_layers.retain(|s| self.layers.contains_key(s));
    }

    pub fn undo(&mut self) -> bool {
        if self.tx.is_some() {
            self.commit_all();
        }
        if !self.history.can_undo() {
            return false;
        }
        self.history.cursor -= 1;
        let snap = self.history.entries[self.history.cursor].before.clone();
        self.apply_snapshot(&snap);
        true
    }

    pub fn redo(&mut self) -> bool {
        if self.tx.is_some() {
            self.commit_all();
        }
        if !self.history.can_redo() {
            return false;
        }
        let snap = self.history.entries[self.history.cursor].after.clone();
        self.history.cursor += 1;
        self.apply_snapshot(&snap);
        true
    }

    /// The layer `id` as it was in the history state `serial` (the oldest
    /// retained state when `None`), without changing the document. Used by
    /// the History Brush. `Ok(None)` means the layer did not exist then.
    /// Fails when the state is gone or had another canvas size.
    pub fn layer_at_state(&self, serial: Option<u64>, id: LayerId) -> EngineResult<Option<Layer>> {
        let h = &self.history;
        let k = match serial {
            None => 0,
            Some(s) => h.state_index(s).ok_or(EngineError::InvalidParameter(
                "the history state is no longer available".into(),
            ))?,
        };
        let c = h.cursor;
        // Each entry stores the before and after state of what it touched:
        // walking from the current state towards `k`, the first entry that
        // touched an item holds its value at `k`.
        let (range, before): (Vec<usize>, bool) = if k <= c {
            ((k..c).collect(), true)
        } else {
            ((c..k).rev().collect(), false)
        };
        let snap = |i: usize| {
            if before {
                &h.entries[i].before
            } else {
                &h.entries[i].after
            }
        };
        let canvas = range.iter().find_map(|&i| snap(i).canvas.as_ref());
        if canvas.is_some_and(|c| (c.width, c.height) != (self.width, self.height)) {
            return Err(EngineError::InvalidParameter(
                "the history state has another canvas size".into(),
            ));
        }
        let layer = range
            .iter()
            .find_map(|&i| snap(i).layers.iter().find(|(l, _)| *l == id))
            .map(|(_, l)| l.clone());
        Ok(match layer {
            Some(l) => l,
            None => self.layers.get(&id).cloned(),
        })
    }

    /// Moves to the state after `n` applied entries.
    pub fn jump_to(&mut self, n: usize) {
        let n = n.min(self.history.len());
        while self.history.cursor > n {
            if !self.undo() {
                break;
            }
        }
        while self.history.cursor < n {
            if !self.redo() {
                break;
            }
        }
    }

    fn commit_all(&mut self) {
        while self.tx.is_some() {
            if let Some(tx) = &mut self.tx {
                tx.depth = 1;
            }
            self.commit();
        }
    }

    pub fn clear_history(&mut self) {
        self.history.clear();
    }

    fn live_tile_ptrs(&self) -> FxHashSet<usize> {
        let mut live = FxHashSet::default();
        for l in self.layers.values() {
            visit_layer_tiles(l, &mut |p, _| {
                live.insert(p);
            });
        }
        if let Some(m) = &self.selection.mask {
            for (p, _) in m.tile_ptrs() {
                live.insert(p);
            }
        }
        for c in &self.channels {
            for (p, _) in c.mask.tile_ptrs() {
                live.insert(p);
            }
        }
        live
    }

    /// Memory (bytes) retained only by undo history.
    pub fn history_bytes(&self) -> usize {
        self.history.exclusive_bytes(&self.live_tile_ptrs())
    }

    fn enforce_history_budget(&mut self) {
        while self.history.cursor > 1 && self.history.len() > self.history.max_entries {
            self.history.drop_oldest();
        }
        if self.history.memory_budget > 0 {
            let live = self.live_tile_ptrs();
            while self.history.cursor > 1
                && self.history.exclusive_bytes(&live) > self.history.memory_budget
            {
                self.history.drop_oldest();
            }
        }
    }

    // -------------------------------------------------------------- save state

    pub fn mark_saved(&mut self) {
        self.saved_state = Some(self.history.state_id());
    }

    pub fn is_modified(&self) -> bool {
        self.saved_state != Some(self.history.state_id()) || self.tx.is_some()
    }

    /// Forces the document to be considered modified (e.g. after import
    /// into an untitled document).
    pub fn mark_unsaved(&mut self) {
        self.saved_state = None;
    }
}

fn color_err(e: engine_color::icc::IccError) -> EngineError {
    EngineError::InvalidParameter(e.to_string())
}

/// Converts a tile grid's pixels (premultiplied) through `conv`, which
/// works on straight alpha. Tiles are converted in parallel, a batch at a
/// time, so the working copies stay bounded.
pub fn convert_grid(
    grid: &mut engine_core::tile::TileGrid,
    conv: &dyn engine_color::PixelConverter,
) -> EngineResult<()> {
    use engine_core::par::{IntoParallelIterator, ParallelIterator};
    /// 32 tiles of 256² f32 RGBA: 32 MiB of working copies.
    const BATCH: usize = 32;
    for batch in grid.coords().chunks(BATCH) {
        let grid_ref: &engine_core::tile::TileGrid = grid;
        let done = batch
            .to_vec()
            .into_par_iter()
            .map(|c| -> EngineResult<engine_core::buffer::ImageBuf> {
                let mut buf = engine_core::buffer::ImageBuf::new(c.rect())?;
                grid_ref.read_into(&mut buf, (0, 0));
                for p in buf.data.chunks_exact_mut(4) {
                    let a = p[3];
                    if a > 0.0 {
                        for v in &mut p[..3] {
                            *v /= a;
                        }
                    }
                }
                conv.convert_straight(&mut buf.data).map_err(color_err)?;
                for p in buf.data.chunks_exact_mut(4) {
                    let a = p[3];
                    for v in &mut p[..3] {
                        *v *= a;
                    }
                }
                Ok(buf)
            })
            .collect::<EngineResult<Vec<_>>>()?;
        for buf in done {
            grid.write_from(&buf, buf.rect, (0, 0));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use engine_core::buffer::ImageBuf;

    fn paint(doc: &mut Document, id: LayerId, rect: IRect, px: [f32; 4]) {
        let mut b = ImageBuf::new(rect).expect("alloc");
        b.fill(px);
        let l = doc.layer_mut(id).expect("layer");
        let r = l.raster_mut().expect("raster");
        let off = r.offset;
        r.pixels.write_from(&b, rect, off);
        doc.mark_dirty(rect);
    }

    #[test]
    fn color_space_conversion_is_undoable_and_assign_keeps_values() {
        let mut doc = Document::new("c", 8, 8, BitDepth::U16).expect("doc");
        doc.metadata.icc_profile = Some(std::sync::Arc::new(vec![1, 2, 3]));
        doc.begin("setup");
        let id = doc.new_raster_layer("L", None).expect("layer");
        // Opaque pure sRGB red, half-transparent green.
        paint(&mut doc, id, IRect::new(0, 0, 4, 8), [1.0, 0.0, 0.0, 1.0]);
        paint(&mut doc, id, IRect::new(4, 0, 4, 8), [0.0, 0.5, 0.0, 0.5]);
        doc.commit();
        let px = |d: &Document, x| {
            d.layer(id)
                .expect("l")
                .raster()
                .expect("r")
                .pixels
                .pixel(x, 0)
        };

        doc.transact("Convert", |d| d.convert_color_space(ColorSpace::DisplayP3))
            .expect("convert");
        assert_eq!(doc.color_space, ColorSpace::DisplayP3);
        assert!(doc.metadata.icc_profile.is_none());
        let red = px(&doc, 0);
        // sRGB red in Display P3 ≈ (0.9175, 0.2003, 0.1386).
        assert!(
            (red.r - 0.9175).abs() < 3e-3
                && (red.g - 0.2003).abs() < 3e-3
                && (red.b - 0.1386).abs() < 3e-3,
            "{red:?}"
        );
        assert!((px(&doc, 5).a - 0.5).abs() < 1e-3, "alpha kept");

        assert!(doc.undo());
        assert_eq!(doc.color_space, ColorSpace::Srgb);
        assert_eq!(doc.metadata.icc_profile.as_deref(), Some(&vec![1, 2, 3]));
        assert!((px(&doc, 0).r - 1.0).abs() < 1e-4 && px(&doc, 0).g.abs() < 1e-4);

        doc.transact("Assign", |d| d.assign_color_space(ColorSpace::AdobeRgb))
            .expect("assign");
        assert_eq!(doc.color_space, ColorSpace::AdobeRgb);
        assert!(
            (px(&doc, 0).r - 1.0).abs() < 1e-4,
            "assign keeps pixel values"
        );
    }

    #[test]
    fn create_paint_undo_redo() {
        let mut doc = Document::new("t", 512, 512, BitDepth::U8).expect("doc");
        let id = doc
            .transact("New Layer", |d| d.new_raster_layer("L1", None))
            .expect("layer");
        assert!(doc.is_modified());
        doc.transact("Paint", |d| {
            paint(d, id, IRect::new(10, 10, 300, 20), [1.0, 0.0, 0.0, 1.0]);
            Ok(())
        })
        .expect("paint");
        let px = |d: &Document| {
            d.layer(id)
                .and_then(|l| l.raster())
                .map(|r| r.pixels.pixel(20, 15).to_u8())
        };
        assert_eq!(px(&doc), Some([255, 0, 0, 255]));
        assert!(doc.undo());
        assert_eq!(px(&doc), Some([0, 0, 0, 0]));
        assert!(doc.undo());
        assert!(doc.layer(id).is_none());
        assert!(!doc.is_modified());
        assert!(doc.redo());
        assert!(doc.redo());
        assert_eq!(px(&doc), Some([255, 0, 0, 255]));
        assert!(!doc.redo());
    }

    #[test]
    fn rollback_restores_state() {
        let mut doc = Document::new("t", 64, 64, BitDepth::U8).expect("doc");
        let id = doc
            .transact("New", |d| d.new_raster_layer("L", None))
            .expect("layer");
        let r: EngineResult<()> = doc.transact("Fail", |d| {
            paint(d, id, IRect::new(0, 0, 10, 10), [0.0, 1.0, 0.0, 1.0]);
            Err(EngineError::Cancelled)
        });
        assert!(r.is_err());
        assert_eq!(
            doc.layer(id)
                .and_then(|l| l.raster())
                .map(|r| r.pixels.tile_count()),
            Some(0)
        );
        assert_eq!(doc.history().len(), 1);
    }

    #[test]
    fn groups_and_moves() {
        let mut doc = Document::new("t", 64, 64, BitDepth::U8).expect("doc");
        let a = doc
            .transact("a", |d| d.new_raster_layer("A", None))
            .expect("a");
        let b = doc
            .transact("b", |d| d.new_raster_layer("B", Some(a)))
            .expect("b");
        let c = doc
            .transact("c", |d| d.new_raster_layer("C", Some(b)))
            .expect("c");
        assert_eq!(doc.root(), &[a, b, c]);
        let g = doc
            .transact("group", |d| d.group_layers(&[a, c], "G"))
            .expect("group");
        assert_eq!(doc.root(), &[b, g]);
        assert_eq!(doc.children_of(Some(g)), &[a, c]);
        // Cannot move a group into itself.
        assert!(
            doc.transact("bad", |d| d.move_layer(g, Some(g), 0))
                .is_err()
        );
        doc.transact("move", |d| d.move_layer(b, Some(g), 1))
            .expect("move");
        assert_eq!(doc.children_of(Some(g)), &[a, b, c]);
        let dup = doc.transact("dup", |d| d.duplicate_layer(g)).expect("dup");
        assert_eq!(doc.children_of(Some(dup)).len(), 3);
        assert_eq!(doc.layer_count(), 8);
        doc.transact("ungroup", |d| d.ungroup(g).map(|_| ()))
            .expect("ungroup");
        assert_eq!(doc.root(), &[a, b, c, dup]);
        doc.undo();
        assert_eq!(doc.root(), &[g, dup]);
        doc.jump_to(0);
        assert_eq!(doc.layer_count(), 0);
        doc.jump_to(doc.history().len());
        assert_eq!(doc.root(), &[a, b, c, dup]);
    }

    #[test]
    fn history_retains_only_modified_tiles() {
        let mut doc = Document::new("t", 1024, 1024, BitDepth::U8).expect("doc");
        let id = doc
            .transact("New", |d| d.new_raster_layer("L", None))
            .expect("layer");
        doc.transact("Fill", |d| {
            paint(d, id, IRect::new(0, 0, 1024, 1024), [0.5, 0.5, 0.5, 1.0]);
            Ok(())
        })
        .expect("fill");
        // Before-state of fill is an empty layer, after-state is shared with live doc.
        assert_eq!(doc.history_bytes(), 0);
        doc.transact("Dot", |d| {
            paint(d, id, IRect::new(5, 5, 2, 2), [1.0, 0.0, 0.0, 1.0]);
            Ok(())
        })
        .expect("dot");
        // Exactly one 256x256 RGBA8 tile is retained for undo.
        assert_eq!(doc.history_bytes(), 256 * 256 * 4);
    }

    #[test]
    fn mutation_requires_transaction() {
        let mut doc = Document::new("t", 8, 8, BitDepth::U8).expect("doc");
        assert!(doc.new_raster_layer("x", None).is_err());
        assert!(Document::new("bad", 0, 10, BitDepth::U8).is_err());
        assert!(Document::new("bad", 200_000, 10, BitDepth::U8).is_err());
    }

    #[test]
    fn saved_state_tracking() {
        let mut doc = Document::new("t", 8, 8, BitDepth::U8).expect("doc");
        let _ = doc.transact("a", |d| d.new_raster_layer("A", None));
        doc.mark_saved();
        assert!(!doc.is_modified());
        doc.undo();
        assert!(doc.is_modified());
        // New branch after undo must not be confused with the saved state.
        let _ = doc.transact("b", |d| d.new_raster_layer("B", None));
        assert!(doc.is_modified());
    }
}
