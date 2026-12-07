//! Accumulated invalidation regions consumed by the renderer.

use engine_core::geom::IRect;

/// Set of document-space rectangles that need recompositing.
#[derive(Clone, Debug, Default)]
pub struct DirtyRegion {
    rects: Vec<IRect>,
    full: bool,
}

const MAX_RECTS: usize = 64;

impl DirtyRegion {
    pub fn add(&mut self, r: IRect) {
        if self.full || r.is_empty() {
            return;
        }
        if let Some(last) = self.rects.last_mut() {
            if last.contains_rect(&r) {
                return;
            }
        }
        self.rects.push(r);
        if self.rects.len() > MAX_RECTS {
            let u = self.rects.iter().fold(IRect::EMPTY, |a, b| a.union(b));
            self.rects.clear();
            self.rects.push(u);
        }
    }

    pub fn add_full(&mut self) {
        self.full = true;
        self.rects.clear();
    }

    pub fn merge(&mut self, other: &DirtyRegion) {
        if other.full {
            self.add_full();
        } else {
            for r in &other.rects {
                self.add(*r);
            }
        }
    }

    pub fn is_full(&self) -> bool {
        self.full
    }

    pub fn is_empty(&self) -> bool {
        !self.full && self.rects.is_empty()
    }

    pub fn rects(&self) -> &[IRect] {
        &self.rects
    }

    /// Bounding box (or `canvas` when full).
    pub fn bounds(&self, canvas: IRect) -> IRect {
        if self.full {
            canvas
        } else {
            self.rects
                .iter()
                .fold(IRect::EMPTY, |a, b| a.union(b))
                .intersect(&canvas)
        }
    }

    pub fn take(&mut self) -> DirtyRegion {
        std::mem::take(self)
    }
}
