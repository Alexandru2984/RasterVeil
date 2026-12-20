//! Undo/redo history built on structural sharing.
//!
//! A history entry stores the *before* and *after* state of only the layers,
//! layer ordering, selection and canvas properties a transaction touched.
//! Layer clones are shallow: raster tiles are `Arc`-shared and copied on
//! write, so an entry retains exactly the tiles the operation modified
//! (see ADR-0004). Memory retained exclusively by history is measured and
//! bounded by a configurable budget.

use crate::channels::AlphaChannel;
use crate::dirty::DirtyRegion;
use crate::layer::{Layer, LayerKind};
use crate::selection::Selection;
use engine_core::ids::LayerId;
use engine_core::pixel::BitDepth;
use rustc_hash::FxHashSet;

#[derive(Clone, Debug, PartialEq)]
pub struct CanvasProps {
    pub width: u32,
    pub height: u32,
    pub dpi: f64,
    pub depth: BitDepth,
    pub color_space: engine_color::ColorSpace,
    pub icc_profile: Option<std::sync::Arc<Vec<u8>>>,
    pub mode: crate::mode::ImageMode,
}

#[derive(Clone, Debug, Default)]
pub struct Snapshot {
    pub layers: Vec<(LayerId, Option<Layer>)>,
    pub root: Option<Vec<LayerId>>,
    pub selection: Option<Selection>,
    pub canvas: Option<CanvasProps>,
    pub channels: Option<Vec<AlphaChannel>>,
    pub paths: Option<Vec<crate::paths::DocPath>>,
    pub comps: Option<Vec<crate::comps::LayerComp>>,
    pub timeline: Option<crate::timeline::Timeline>,
}

impl Snapshot {
    fn visit_tiles(&self, f: &mut impl FnMut(usize, usize)) {
        for (_, l) in &self.layers {
            if let Some(l) = l {
                visit_layer_tiles(l, f);
            }
        }
        if let Some(Selection { mask: Some(m) }) = &self.selection {
            for (p, b) in m.tile_ptrs() {
                f(p, b);
            }
        }
        for c in self.channels.iter().flatten() {
            for (p, b) in c.mask.tile_ptrs() {
                f(p, b);
            }
        }
    }
}

pub(crate) fn visit_layer_tiles(l: &Layer, f: &mut impl FnMut(usize, usize)) {
    if let Some(p) = l.pixel_content() {
        for (ptr, b) in p.pixels.tile_ptrs() {
            f(ptr, b);
        }
    }
    if let LayerKind::SmartObject(s) = &l.kind {
        for (ptr, b) in s.source.pixels.tile_ptrs() {
            f(ptr, b);
        }
    }
    if let Some(m) = &l.mask {
        for (ptr, b) in m.grid.tile_ptrs() {
            f(ptr, b);
        }
    }
}

#[derive(Clone, Debug)]
pub struct HistoryEntry {
    pub label: String,
    pub before: Snapshot,
    pub after: Snapshot,
    pub dirty: DirtyRegion,
    /// Unique identifier of the document state *after* this entry.
    pub serial: u64,
}

#[derive(Clone, Debug)]
pub struct History {
    pub(crate) entries: Vec<HistoryEntry>,
    /// Number of applied entries: `entries[..cursor]` can be undone,
    /// `entries[cursor..]` can be redone.
    pub(crate) cursor: usize,
    pub max_entries: usize,
    pub memory_budget: usize,
    /// State id of the document before the first retained entry.
    pub(crate) base_serial: u64,
    pub(crate) next_serial: u64,
}

impl Default for History {
    fn default() -> Self {
        History {
            entries: Vec::new(),
            cursor: 0,
            max_entries: 200,
            memory_budget: 768 * 1024 * 1024,
            base_serial: 0,
            next_serial: 1,
        }
    }
}

impl History {
    pub fn can_undo(&self) -> bool {
        self.cursor > 0
    }

    pub fn can_redo(&self) -> bool {
        self.cursor < self.entries.len()
    }

    pub fn labels(&self) -> Vec<&str> {
        self.entries.iter().map(|e| e.label.as_str()).collect()
    }

    pub fn cursor(&self) -> usize {
        self.cursor
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Identifier of the current document state. Two equal ids always denote
    /// identical history states (used for saved/unsaved tracking).
    pub fn state_id(&self) -> u64 {
        if self.cursor == 0 {
            self.base_serial
        } else {
            self.entries[self.cursor - 1].serial
        }
    }

    /// State ids of every retained state, oldest first: the state before
    /// the first entry, then the state after each entry. Index `n` is the
    /// state reached by [`crate::Document::jump_to`]`(n)`.
    pub fn state_ids(&self) -> Vec<u64> {
        std::iter::once(self.base_serial)
            .chain(self.entries.iter().map(|e| e.serial))
            .collect()
    }

    /// Index of the state with id `serial`, if it is still retained.
    pub fn state_index(&self, serial: u64) -> Option<usize> {
        if serial == self.base_serial {
            return Some(0);
        }
        self.entries
            .iter()
            .position(|e| e.serial == serial)
            .map(|i| i + 1)
    }

    pub(crate) fn push(&mut self, mut e: HistoryEntry) {
        e.serial = self.next_serial;
        self.next_serial += 1;
        self.entries.truncate(self.cursor);
        self.entries.push(e);
        self.cursor = self.entries.len();
    }

    /// Bytes of tile storage referenced only by history (not by the live document).
    pub fn exclusive_bytes(&self, live: &FxHashSet<usize>) -> usize {
        let mut seen: FxHashSet<usize> = FxHashSet::default();
        let mut total = 0usize;
        let mut visit = |p: usize, b: usize| {
            if !live.contains(&p) && seen.insert(p) {
                total += b;
            }
        };
        for e in &self.entries {
            e.before.visit_tiles(&mut visit);
            e.after.visit_tiles(&mut visit);
        }
        total
    }

    /// Drops the oldest undoable entry. Returns false when nothing can be dropped.
    pub(crate) fn drop_oldest(&mut self) -> bool {
        if self.cursor == 0 || self.entries.is_empty() {
            return false;
        }
        let e = self.entries.remove(0);
        self.base_serial = e.serial;
        self.cursor -= 1;
        true
    }

    pub(crate) fn clear(&mut self) {
        self.base_serial = self.state_id();
        self.entries.clear();
        self.cursor = 0;
    }
}
