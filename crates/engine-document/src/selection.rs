//! Document selection state.

use engine_core::geom::IRect;
use engine_core::mask::MaskGrid;

/// Pixel selection as 8-bit coverage. `mask == None` means "no selection":
/// operations apply to the whole layer, as in every mainstream editor.
#[derive(Clone, Debug, Default)]
pub struct Selection {
    pub mask: Option<MaskGrid>,
}

impl Selection {
    pub fn none() -> Self {
        Selection { mask: None }
    }

    pub fn is_active(&self) -> bool {
        self.mask.is_some()
    }

    /// Coverage at a document pixel (1.0 when nothing is selected).
    #[inline]
    pub fn coverage(&self, x: i32, y: i32) -> f32 {
        match &self.mask {
            Some(m) => m.coverage(x, y),
            None => 1.0,
        }
    }

    /// Bounding box of the selection clipped to the canvas, or the canvas
    /// when nothing is selected. Empty if the selection is empty.
    pub fn bounds(&self, canvas: IRect) -> IRect {
        match &self.mask {
            None => canvas,
            Some(m) => match m.nonzero_bounds() {
                Some(b) => b.intersect(&canvas),
                None => canvas,
            },
        }
    }
}
