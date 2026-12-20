//! Alpha channel operations: Select ▸ Save Selection and Load Selection,
//! and the Channels panel (new, duplicate, delete, properties, order,
//! selections from the composite's channels).

use crate::select::apply_selection;
use engine_color::lab::LabConverter;
use engine_core::buffer::MaskBuf;
use engine_core::error::{EngineError, EngineResult};
use engine_core::geom::IRect;
use engine_core::mask::MaskGrid;
use engine_document::Document;
use engine_document::mode::{CmykSettings, ImageMode, rgb_to_cmyk};
use engine_selection::{CombineMode, combine};
use serde::{Deserialize, Serialize};

/// First unused "Alpha N" name.
fn next_name(doc: &Document) -> String {
    (1..)
        .map(|n| format!("Alpha {n}"))
        .find(|n| doc.channels().iter().all(|c| &c.name != n))
        .unwrap_or_else(|| "Alpha".into())
}

fn channel_mask(doc: &Document, id: u32) -> EngineResult<MaskGrid> {
    let c = doc
        .channel(id)
        .ok_or_else(|| EngineError::InvalidParameter(format!("alpha channel {id} not found")))?;
    Ok(engine_selection::bounded(&c.mask, doc.canvas_rect()))
}

/// Select ▸ Save Selection: stores the selection in a new channel, or
/// combines it with an existing channel. Returns the channel's id.
pub fn save_selection(
    doc: &mut Document,
    channel: Option<u32>,
    name: Option<&str>,
    mode: CombineMode,
) -> EngineResult<u32> {
    let sel = doc
        .selection()
        .mask
        .clone()
        .ok_or(EngineError::Noop("nothing selected"))?;
    let sel = engine_selection::bounded(&sel, doc.canvas_rect());
    match channel {
        None => {
            let name = match name {
                Some(n) if !n.trim().is_empty() => n.trim().to_string(),
                _ => next_name(doc),
            };
            doc.transact("Save Selection", |d| d.add_channel(&name, sel))
        }
        Some(id) => {
            let current = channel_mask(doc, id)?;
            let combined = combine(Some(&current), sel, mode);
            doc.transact("Save Selection", |d| {
                d.channel_mut(id)?.mask = combined;
                Ok(id)
            })
        }
    }
}

/// Select ▸ Load Selection: the channel (inverted if asked) becomes the
/// selection, or is combined with it.
pub fn load_channel(
    doc: &mut Document,
    id: u32,
    invert: bool,
    mode: CombineMode,
) -> EngineResult<()> {
    let mut m = channel_mask(doc, id)?;
    if invert {
        m.invert();
        m = engine_selection::bounded(&m, doc.canvas_rect());
    }
    apply_selection(doc, "Load Selection", m, mode, 0.0)
}

/// A new black (empty) channel.
pub fn new_channel(doc: &mut Document, name: Option<&str>) -> EngineResult<u32> {
    let name = name
        .map(str::trim)
        .filter(|n| !n.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| next_name(doc));
    doc.transact("New Channel", |d| d.add_channel(&name, MaskGrid::new(0)))
}

pub fn duplicate_channel(doc: &mut Document, id: u32) -> EngineResult<u32> {
    let c = doc
        .channel(id)
        .cloned()
        .ok_or_else(|| EngineError::InvalidParameter(format!("alpha channel {id} not found")))?;
    doc.transact("Duplicate Channel", |d| {
        let new = d.add_channel(&format!("{} copy", c.name), c.mask.clone())?;
        let n = d.channel_mut(new)?;
        n.color = c.color;
        n.opacity = c.opacity;
        Ok(new)
    })
}

pub fn delete_channel(doc: &mut Document, id: u32) -> EngineResult<()> {
    doc.transact("Delete Channel", |d| d.remove_channel(id).map(|_| ()))
}

pub fn move_channel(doc: &mut Document, id: u32, index: usize) -> EngineResult<()> {
    doc.transact("Move Channel", |d| d.move_channel(id, index))
}

/// Channel Options: changes only the given properties.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ChannelProps {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub color: Option<[u8; 3]>,
    #[serde(default)]
    pub opacity: Option<f32>,
}

pub fn set_channel_props(doc: &mut Document, id: u32, props: &ChannelProps) -> EngineResult<()> {
    if let Some(o) = props.opacity
        && !(0.0..=1.0).contains(&o)
    {
        return Err(EngineError::InvalidParameter(
            "opacity must be between 0 and 1".into(),
        ));
    }
    if props.name.as_ref().is_some_and(|n| n.trim().is_empty()) {
        return Err(EngineError::InvalidParameter("the name is empty".into()));
    }
    if props.name.is_none() && props.color.is_none() && props.opacity.is_none() {
        return Err(EngineError::Noop("nothing to change"));
    }
    doc.transact("Channel Options", |d| {
        let c = d.channel_mut(id)?;
        if let Some(n) = &props.name {
            c.name = n.trim().to_string();
        }
        if let Some(col) = props.color {
            c.color = col;
        }
        if let Some(o) = props.opacity {
            c.opacity = o;
        }
        Ok(())
    })
}

/// A channel of the composite image.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum CompositeChannel {
    /// Luminosity of the composite (Rec. 601 weights, as Photoshop).
    Rgb,
    Red,
    Green,
    Blue,
    /// CIE L* lightness (0–100 mapped to 0–1).
    Lightness,
    /// CIE a* green–red axis (−128..127 mapped to 0–1).
    LabA,
    /// CIE b* blue–yellow axis (−128..127 mapped to 0–1).
    LabB,
    /// Cyan ink coverage (0 = no ink, 1 = full ink).
    Cyan,
    /// Magenta ink coverage (0 = no ink, 1 = full ink).
    Magenta,
    /// Yellow ink coverage (0 = no ink, 1 = full ink).
    Yellow,
    /// Black (key) ink coverage (0 = no ink, 1 = full ink).
    Black,
}

/// Extracts one composite channel value in 0–1 from a premultiplied pixel.
pub(crate) fn extract_composite_channel(
    p: &[f32],
    channel: CompositeChannel,
    lab: &LabConverter,
    cmyk: CmykSettings,
) -> f32 {
    match channel {
        CompositeChannel::Rgb => 0.299 * p[0] + 0.587 * p[1] + 0.114 * p[2],
        CompositeChannel::Red => p[0],
        CompositeChannel::Green => p[1],
        CompositeChannel::Blue => p[2],
        CompositeChannel::Lightness | CompositeChannel::LabA | CompositeChannel::LabB => {
            let a = p[3].clamp(0.0, 1.0);
            if a <= 0.0 {
                return if channel == CompositeChannel::Lightness {
                    0.0
                } else {
                    0.5
                };
            }
            let l = lab.to_lab([p[0] / a, p[1] / a, p[2] / a]);
            match channel {
                CompositeChannel::Lightness => (l[0] / 100.0).clamp(0.0, 1.0) * a,
                CompositeChannel::LabA => {
                    ((l[1] + 128.0) / 255.0).clamp(0.0, 1.0) * a + 0.5 * (1.0 - a)
                }
                _ => ((l[2] + 128.0) / 255.0).clamp(0.0, 1.0) * a + 0.5 * (1.0 - a),
            }
        }
        CompositeChannel::Cyan
        | CompositeChannel::Magenta
        | CompositeChannel::Yellow
        | CompositeChannel::Black => {
            let a = p[3].clamp(0.0, 1.0);
            if a <= 0.0 {
                return 0.0;
            }
            let ink = rgb_to_cmyk([p[0] / a, p[1] / a, p[2] / a], cmyk);
            let idx = match channel {
                CompositeChannel::Cyan => 0,
                CompositeChannel::Magenta => 1,
                CompositeChannel::Yellow => 2,
                _ => 3,
            };
            ink[idx] * a
        }
    }
    .clamp(0.0, 1.0)
}

/// Loads a channel of the visible composite as a selection: bright areas
/// are selected (Photoshop's luminosity selection).
pub fn load_composite_channel(
    doc: &mut Document,
    channel: CompositeChannel,
    invert: bool,
    mode: CombineMode,
) -> EngineResult<()> {
    let canvas = doc.canvas_rect();
    let lab = LabConverter::new(doc.color_space);
    let cmyk = match doc.mode() {
        ImageMode::Cmyk(s) => *s,
        _ => CmykSettings::default(),
    };
    let mut m = MaskGrid::new(0);
    let step = 1024;
    let mut y = 0;
    while y < canvas.h {
        let mut x = 0;
        while x < canvas.w {
            let r = IRect::new(x, y, step.min(canvas.w - x), step.min(canvas.h - y));
            let px = engine_render::composite_region(
                doc,
                r,
                &engine_render::CompositeOptions::default(),
            )?;
            let mut b = MaskBuf::new(r, 0.0)?;
            for (v, p) in b.data.iter_mut().zip(px.data.chunks_exact(4)) {
                let l = extract_composite_channel(p, channel, &lab, cmyk);
                *v = if invert { 1.0 - l } else { l };
            }
            m.write_from(&b, r, (0, 0));
            x += step;
        }
        y += step;
    }
    let label = match channel {
        CompositeChannel::Rgb | CompositeChannel::Lightness => "Load Luminosity",
        _ => "Load Channel",
    };
    apply_selection(doc, label, m, mode, 0.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::region::Target;
    use engine_core::buffer::ImageBuf;
    use engine_core::pixel::BitDepth;
    use engine_document::Selection;

    fn doc() -> Document {
        let mut d = Document::new("c", 64, 48, BitDepth::U8).expect("doc");
        d.transact("bg", |d| {
            let id = d.new_raster_layer("L", None)?;
            let mut b = ImageBuf::new(IRect::new(0, 0, 64, 48))?;
            // Left half white, right half black.
            for y in 0..48 {
                for x in 0..64 {
                    let v = if x < 32 { 1.0 } else { 0.0 };
                    b.set(x, y, [v, v, v, 1.0]);
                }
            }
            d.layer_mut(id)?
                .raster_mut()
                .expect("raster")
                .pixels
                .write_from(&b, b.rect, (0, 0));
            Ok(())
        })
        .expect("layer");
        d
    }

    fn select(d: &mut Document, r: IRect) {
        let mut m = MaskGrid::new(0);
        m.fill_rect(r, 255);
        d.transact("sel", |d| d.set_selection(Selection { mask: Some(m) }))
            .expect("select");
    }

    fn selected(d: &Document, x: i32, y: i32) -> u8 {
        d.selection().mask.as_ref().map_or(0, |m| m.get(x, y))
    }

    #[test]
    fn saved_selections_load_back_and_combine() {
        let mut d = doc();
        select(&mut d, IRect::new(0, 0, 10, 10));
        let a = save_selection(&mut d, None, None, CombineMode::Replace).expect("save");
        assert_eq!(d.channel(a).map(|c| c.name.as_str()), Some("Alpha 1"));
        select(&mut d, IRect::new(20, 20, 10, 10));
        save_selection(&mut d, Some(a), None, CombineMode::Add).expect("add");
        crate::select::deselect(&mut d).expect("deselect");
        load_channel(&mut d, a, false, CombineMode::Replace).expect("load");
        assert_eq!(
            (
                selected(&d, 5, 5),
                selected(&d, 25, 25),
                selected(&d, 15, 15)
            ),
            (255, 255, 0)
        );
        load_channel(&mut d, a, true, CombineMode::Replace).expect("load inverted");
        assert_eq!((selected(&d, 5, 5), selected(&d, 15, 15)), (0, 255));
        let b =
            save_selection(&mut d, None, Some("Background"), CombineMode::Replace).expect("save");
        assert_eq!(d.channel(b).map(|c| c.name.as_str()), Some("Background"));
        assert!(
            save_selection(
                &mut Document::new("e", 4, 4, BitDepth::U8).expect("doc"),
                None,
                None,
                CombineMode::Replace
            )
            .is_err()
        );
    }

    #[test]
    fn channel_panel_operations() {
        let mut d = doc();
        let a = new_channel(&mut d, None).expect("new");
        let b = duplicate_channel(&mut d, a).expect("dup");
        assert_eq!(d.channel(b).map(|c| c.name.as_str()), Some("Alpha 1 copy"));
        set_channel_props(
            &mut d,
            b,
            &ChannelProps {
                name: Some("Hair".into()),
                opacity: Some(0.3),
                ..Default::default()
            },
        )
        .expect("props");
        assert_eq!(
            d.channel(b).map(|c| (c.name.as_str(), c.opacity)),
            Some(("Hair", 0.3))
        );
        assert!(
            set_channel_props(
                &mut d,
                b,
                &ChannelProps {
                    opacity: Some(2.0),
                    ..Default::default()
                }
            )
            .is_err()
        );
        move_channel(&mut d, b, 0).expect("move");
        assert_eq!(d.channels()[0].id, b);
        delete_channel(&mut d, a).expect("delete");
        assert_eq!(d.channels().len(), 1);
        // A deleted name is free again.
        assert_eq!(next_name(&d), "Alpha 1");
    }

    #[test]
    fn luminosity_selects_bright_areas() {
        let mut d = doc();
        load_composite_channel(&mut d, CompositeChannel::Rgb, false, CombineMode::Replace)
            .expect("luminosity");
        assert_eq!((selected(&d, 5, 5), selected(&d, 50, 5)), (255, 0));
        load_composite_channel(&mut d, CompositeChannel::Red, true, CombineMode::Replace)
            .expect("red inverted");
        assert_eq!((selected(&d, 5, 5), selected(&d, 50, 5)), (0, 255));
        // Lab Lightness selects white, leaves black unselected; CMYK Black
        // selects black ink and leaves white paper unselected.
        load_composite_channel(
            &mut d,
            CompositeChannel::Lightness,
            false,
            CombineMode::Replace,
        )
        .expect("lightness");
        assert_eq!((selected(&d, 5, 5), selected(&d, 50, 5)), (255, 0));
        load_composite_channel(&mut d, CompositeChannel::Black, false, CombineMode::Replace)
            .expect("black");
        assert_eq!(selected(&d, 5, 5), 0);
        assert!(selected(&d, 50, 5) > 100);
    }

    #[test]
    fn filters_and_brushes_edit_channels_and_the_quick_mask() {
        let mut d = doc();
        let layer = d.root()[0];
        let ch = new_channel(&mut d, None).expect("new");
        // A selection limits edits of a channel…
        select(&mut d, IRect::new(0, 0, 8, 8));
        crate::apply::apply_adjustment(
            &mut d,
            layer,
            Target::Channel(ch),
            &engine_filters::Adjustment::Invert,
        )
        .expect("invert channel");
        let m = &d.channel(ch).expect("channel").mask;
        assert_eq!((m.get(2, 2), m.get(20, 20)), (255, 0));
        // …but not edits of the selection itself (Quick Mask).
        crate::apply::apply_adjustment(
            &mut d,
            layer,
            Target::Selection,
            &engine_filters::Adjustment::Invert,
        )
        .expect("invert quick mask");
        assert_eq!((selected(&d, 2, 2), selected(&d, 20, 20)), (0, 255));
        d.undo();
        assert_eq!((selected(&d, 2, 2), selected(&d, 20, 20)), (255, 0));
    }

    #[test]
    fn the_paint_bucket_fills_a_channel_region() {
        let mut d = doc();
        let layer = d.root()[0];
        let mut m = MaskGrid::new(0);
        m.fill_rect(IRect::new(0, 0, 20, 48), 255);
        let ch = d.transact("c", |d| d.add_channel("C", m)).expect("channel");
        crate::fill::bucket_fill(
            &mut d,
            layer,
            40,
            10,
            &crate::fill::FillSource::Color(engine_core::pixel::Rgba::WHITE),
            crate::fill::BucketOptions {
                tolerance: 10,
                contiguous: true,
                anti_alias: false,
                sample_merged: false,
                fill: crate::fill::FillOptions::default(),
                target: Target::Channel(ch),
            },
        )
        .expect("bucket");
        let m = &d.channel(ch).expect("channel").mask;
        // The black area of the channel was filled; the layer is unchanged.
        assert_eq!((m.get(40, 10), m.get(5, 5)), (255, 255));
        assert_eq!(d.history().labels().last().copied(), Some("Paint Bucket"));
    }

    #[test]
    fn brushes_paint_the_quick_mask_and_channels() {
        use crate::brush::{
            BrushDynamics, BrushTip, Stroke, StrokeKind, StrokeParams, StrokePoint,
        };
        use engine_core::blend::BlendMode;
        use engine_core::pixel::Rgba;
        let mut d = doc();
        let layer = d.root()[0];
        let ch = new_channel(&mut d, None).expect("new");
        let paint = |d: &mut Document, target: Target, color: Rgba, x: f64| {
            let params = StrokeParams {
                tip: BrushTip {
                    diameter: 6.0,
                    hardness: 1.0,
                    roundness: 1.0,
                    angle: 0.0,
                    spacing: 0.1,
                    ..BrushTip::default()
                },
                dynamics: BrushDynamics::default(),
                opacity: 1.0,
                flow: 1.0,
                color,
                background: Rgba::WHITE,
                blend_mode: BlendMode::Normal,
                kind: StrokeKind::Paint,
                target,
                smoothing: 0.0,
                seed: 1,
                texture: None,
                dual: None,
            };
            let pt = |x: f64| StrokePoint {
                x,
                y: 20.0,
                pressure: 1.0,
                tilt_x: 0.0,
                tilt_y: 0.0,
            };
            let mut s = Stroke::begin(d, layer, params).expect("begin");
            s.add_points(d, &[pt(x), pt(x + 1.0)]).expect("points");
            s.end(d).expect("end");
        };
        // Quick Mask with nothing selected: everything starts selected and
        // black paint deselects.
        paint(
            &mut d,
            Target::Selection,
            Rgba::new(0.0, 0.0, 0.0, 1.0),
            10.0,
        );
        assert_eq!((selected(&d, 10, 20), selected(&d, 40, 20)), (0, 255));
        // White paint in a channel selects.
        paint(&mut d, Target::Channel(ch), Rgba::WHITE, 40.0);
        let m = &d.channel(ch).expect("channel").mask;
        assert_eq!((m.get(40, 20), m.get(10, 20)), (255, 0));
        assert_eq!(d.history().labels().last().copied(), Some("Brush Tool"));
    }
}
