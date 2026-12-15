//! Alpha channels: selections saved with the document.
//!
//! An alpha channel is an 8-bit grayscale plane the size of the canvas,
//! where white is selected and black is not, as in Photoshop. Channels are
//! document state: they take part in undo, canvas transforms, project files
//! and PSD interchange.

use engine_core::mask::MaskGrid;

#[derive(Clone, Debug)]
pub struct AlphaChannel {
    /// Stable within the document; never reused after deletion.
    pub id: u32,
    pub name: String,
    pub mask: MaskGrid,
    /// Overlay tint of masked (unselected) areas when the channel is shown
    /// over the image. Showing it is a view setting of the editor.
    pub color: [u8; 3],
    /// Overlay opacity, 0–1.
    pub opacity: f32,
}

impl AlphaChannel {
    /// Photoshop's default overlay: red at 50 %.
    pub const DEFAULT_COLOR: [u8; 3] = [255, 0, 0];
    pub const DEFAULT_OPACITY: f32 = 0.5;

    pub fn new(id: u32, name: impl Into<String>, mask: MaskGrid) -> Self {
        AlphaChannel {
            id,
            name: name.into(),
            mask,
            color: Self::DEFAULT_COLOR,
            opacity: Self::DEFAULT_OPACITY,
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::{Document, Selection};
    use engine_core::geom::IRect;
    use engine_core::mask::MaskGrid;
    use engine_core::pixel::BitDepth;

    fn doc() -> Document {
        Document::new("c", 64, 64, BitDepth::U8).expect("doc")
    }

    fn square() -> MaskGrid {
        let mut m = MaskGrid::new(0);
        m.fill_rect(IRect::new(8, 8, 16, 16), 255);
        m
    }

    #[test]
    fn channels_are_undoable_document_state() {
        let mut d = doc();
        let id = d
            .transact("Save Selection", |d| d.add_channel("Alpha 1", square()))
            .expect("add");
        assert_eq!(d.channels().len(), 1);
        d.transact("Rename", |d| {
            d.channel_mut(id)?.name = "Sky".into();
            Ok(())
        })
        .expect("rename");
        d.undo();
        assert_eq!(d.channel(id).map(|c| c.name.as_str()), Some("Alpha 1"));
        d.undo();
        assert!(d.channels().is_empty());
        d.redo();
        assert_eq!(d.channel(id).map(|c| c.mask.get(10, 10)), Some(255));
        d.transact("Delete", |d| d.remove_channel(id).map(|_| ()))
            .expect("delete");
        assert!(d.channel(id).is_none());
        d.undo();
        assert!(d.channel(id).is_some());
    }

    #[test]
    fn ids_are_not_reused_and_order_can_change() {
        let mut d = doc();
        let a = d
            .transact("a", |d| d.add_channel("A", MaskGrid::new(0)))
            .expect("a");
        let b = d
            .transact("b", |d| d.add_channel("B", MaskGrid::new(0)))
            .expect("b");
        d.transact("del", |d| d.remove_channel(b).map(|_| ()))
            .expect("del");
        let c = d
            .transact("c", |d| d.add_channel("C", MaskGrid::new(0)))
            .expect("c");
        assert!(c > b);
        d.transact("move", |d| d.move_channel(c, 0)).expect("move");
        let order: Vec<u32> = d.channels().iter().map(|ch| ch.id).collect();
        assert_eq!(order, vec![c, a]);
        assert!(d.channel_mut(a).is_err(), "edits need a transaction");
    }

    #[test]
    fn editing_the_selection_mask_keeps_reselect() {
        let mut d = doc();
        d.transact("sel", |d| {
            d.set_selection(Selection {
                mask: Some(square()),
            })
        })
        .expect("select");
        d.transact("Quick Mask", |d| {
            d.selection_mask_mut()?
                .fill_rect(IRect::new(30, 30, 4, 4), 255);
            Ok(())
        })
        .expect("edit");
        assert_eq!(
            d.selection().mask.as_ref().map(|m| m.get(31, 31)),
            Some(255)
        );
        assert!(d.last_selection.is_none());
        d.undo();
        assert_eq!(d.selection().mask.as_ref().map(|m| m.get(31, 31)), Some(0));
        // With nothing selected, editing starts from "all selected".
        d.transact("none", |d| d.set_selection(Selection::none()))
            .expect("deselect");
        d.transact("qm", |d| {
            d.selection_mask_mut()?.fill_rect(IRect::new(0, 0, 4, 4), 0);
            Ok(())
        })
        .expect("edit");
        let m = d.selection().mask.as_ref().expect("mask");
        assert_eq!((m.get(1, 1), m.get(40, 40)), (0, 255));
    }

    #[test]
    fn history_counts_channel_tiles() {
        let mut d = doc();
        let id = d
            .transact("a", |d| d.add_channel("A", square()))
            .expect("a");
        d.transact("del", |d| d.remove_channel(id).map(|_| ()))
            .expect("del");
        assert!(
            d.history_bytes() > 0,
            "the deleted channel lives in history"
        );
    }
}
