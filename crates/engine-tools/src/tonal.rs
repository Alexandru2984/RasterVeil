//! Commands that measure the image before changing it: Auto Tone, Auto
//! Contrast, Auto Color, Equalize and the statistics of Match Color; and
//! Desaturate.

use crate::apply::{PlaneSnapshot, default_region, process_region};
use crate::region::{Target, selection_values};
use engine_core::error::{EngineError, EngineResult};
use engine_core::geom::IRect;
use engine_core::ids::LayerId;
use engine_document::Document;
use engine_filters::curves::LUT_SIZE;
use engine_filters::tonal::{self, AutoOptions, ColorStats};
use engine_filters::{Adjustment, Halo, PreparedAdjustment};
use engine_render::composite::{CompositeOptions, composite_region};

/// Samples taken at most: every pixel up to about a megapixel, a regular
/// grid of them beyond.
const MAX_SAMPLES: i64 = 1 << 20;

/// Grid step that keeps `region` under [`MAX_SAMPLES`].
fn step(region: IRect) -> i32 {
    let area = region.w as i64 * region.h as i64;
    ((area as f64 / MAX_SAMPLES as f64).sqrt().ceil() as i32).max(1)
}

/// The region whose pixels are measured: the selection (when `use_selection`
/// and one is active) or the plane's content.
fn measured_region(
    doc: &Document,
    id: LayerId,
    target: Target,
    use_selection: bool,
) -> EngineResult<(IRect, bool)> {
    let selected = use_selection && doc.selection().is_active() && target.limited_by_selection();
    let region = if selected {
        default_region(doc, id, target)?
    } else {
        let (snap, _) = PlaneSnapshot::take(doc, id, target)?;
        snap.content_bounds(doc.canvas_rect())
            .intersect(&doc.canvas_rect())
    };
    Ok((region, selected))
}

/// Straight colors of `rows` (each a one-pixel-high strip) read by `read`,
/// keeping visible pixels that are at least half selected.
fn collect(
    doc: &Document,
    region: IRect,
    selected: bool,
    read: &dyn Fn(IRect) -> EngineResult<engine_core::buffer::ImageBuf>,
) -> EngineResult<Vec<[f32; 3]>> {
    let s = step(region);
    let mut out = Vec::new();
    let mut y = region.y;
    while y < region.bottom() {
        let row = IRect::new(region.x, y, region.w, 1);
        let buf = read(row)?;
        let sel = if selected {
            selection_values(doc.selection(), row)?
        } else {
            None
        };
        for (i, p) in buf.data.chunks_exact(4).enumerate().step_by(s as usize) {
            if p[3] <= 0.0 || sel.as_ref().is_some_and(|v| v[i] < 0.5) {
                continue;
            }
            out.push([0, 1, 2].map(|k| (p[k] / p[3]).clamp(0.0, 1.0)));
        }
        y += s;
    }
    Ok(out)
}

/// Samples of a layer's plane (pixels or a mask), in the selection when
/// `use_selection`.
pub fn plane_samples(
    doc: &Document,
    id: LayerId,
    target: Target,
    use_selection: bool,
) -> EngineResult<Vec<[f32; 3]>> {
    let (region, selected) = measured_region(doc, id, target, use_selection)?;
    let (snap, _) = PlaneSnapshot::take(doc, id, target)?;
    collect(doc, region, selected, &|r| snap.read(r))
}

/// Samples of the visible image (all layers merged).
pub fn composite_samples(doc: &Document, use_selection: bool) -> EngineResult<Vec<[f32; 3]>> {
    let canvas = doc.canvas_rect();
    let selected = use_selection && doc.selection().is_active();
    let region = if selected {
        doc.selection().bounds(canvas).intersect(&canvas)
    } else {
        canvas
    };
    collect(doc, region, selected, &|r| {
        composite_region(doc, r, &CompositeOptions::default())
    })
}

/// Lab statistics for Match Color: of one layer, or of the merged image
/// when `layer` is `None`.
pub fn color_stats(
    doc: &Document,
    layer: Option<LayerId>,
    use_selection: bool,
) -> EngineResult<ColorStats> {
    let samples = match layer {
        Some(id) => plane_samples(doc, id, Target::Pixels, use_selection)?,
        None => composite_samples(doc, use_selection)?,
    };
    tonal::color_stats(&samples, doc.color_space)
        .ok_or_else(|| EngineError::InvalidParameter("there are no pixels to measure".into()))
}

/// The Levels adjustment Auto Tone, Auto Contrast or Auto Color would
/// apply (the Auto button of Levels).
pub fn auto_levels(
    doc: &Document,
    id: LayerId,
    target: Target,
    options: &AutoOptions,
) -> EngineResult<Adjustment> {
    options.validate().map_err(EngineError::InvalidParameter)?;
    let samples = plane_samples(doc, id, target, true)?;
    Ok(tonal::auto_levels(&samples, options))
}

/// Applies a prepared adjustment over `region` as one undo step.
fn apply_prepared(
    doc: &mut Document,
    id: LayerId,
    target: Target,
    name: &str,
    prepared: &PreparedAdjustment,
    region: IRect,
    use_selection: bool,
) -> EngineResult<IRect> {
    doc.transact(name, |d| {
        process_region(
            d,
            id,
            target,
            region,
            Halo::Pixels(0),
            use_selection,
            &|input, out| {
                let mut b = if input.rect == out {
                    input.clone()
                } else {
                    input.crop(out)?
                };
                prepared.apply(&mut b);
                Ok(b)
            },
        )
    })
}

/// Image ▸ Auto Tone, Auto Contrast, Auto Color: measures the plane (in
/// the selection, if any) and applies the resulting Levels there.
pub fn auto_adjust(
    doc: &mut Document,
    id: LayerId,
    target: Target,
    options: &AutoOptions,
) -> EngineResult<IRect> {
    let adj = auto_levels(doc, id, target, options)?;
    let region = default_region(doc, id, target)?;
    apply_prepared(
        doc,
        id,
        target,
        options.name(),
        &PreparedAdjustment::new(&adj),
        region,
        true,
    )
}

/// Image ▸ Adjustments ▸ Equalize. The histogram comes from the selection
/// when there is one; `selection_only` limits the change to it, otherwise
/// the whole plane is remapped.
pub fn equalize(
    doc: &mut Document,
    id: LayerId,
    target: Target,
    selection_only: bool,
) -> EngineResult<IRect> {
    let samples = plane_samples(doc, id, target, true)?;
    let table = tonal::equalize_table(&samples).unwrap_or_else(|| {
        (0..LUT_SIZE)
            .map(|i| i as f32 / (LUT_SIZE - 1) as f32)
            .collect()
    });
    let (region, selected) = measured_region(doc, id, target, selection_only)?;
    let prepared = PreparedAdjustment::from_table(table);
    apply_prepared(doc, id, target, "Equalize", &prepared, region, selected)
}

/// Image ▸ Adjustments ▸ Desaturate: every color becomes the gray of its
/// HSL lightness, as Hue/Saturation at −100 saturation.
pub fn desaturate(doc: &mut Document, id: LayerId, target: Target) -> EngineResult<IRect> {
    let region = default_region(doc, id, target)?;
    let prepared = PreparedAdjustment::new(&Adjustment::HueSaturation {
        hue: 0.0,
        saturation: -1.0,
        lightness: 0.0,
        colorize: false,
    });
    apply_prepared(doc, id, target, "Desaturate", &prepared, region, true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::apply::apply_filter;
    use engine_core::buffer::ImageBuf;
    use engine_core::pixel::BitDepth;
    use engine_filters::Filter;
    use engine_filters::tonal::{AutoMethod, MatchColor};
    use engine_selection::CombineMode;

    /// A 40×20 layer: left half dark and blue-tinted, right half a gray ramp
    /// from 0.4 to 0.6.
    fn doc() -> (Document, LayerId) {
        let mut d = Document::new("t", 40, 20, BitDepth::U16).expect("doc");
        let id = d
            .transact("l", |d| {
                let id = d.new_raster_layer("L", None)?;
                let r = IRect::new(0, 0, 40, 20);
                let mut b = ImageBuf::new(r)?;
                for y in 0..20 {
                    for x in 0..40 {
                        let p = if x < 20 {
                            [0.1, 0.1, 0.2, 1.0]
                        } else {
                            let v = 0.4 + 0.2 * (x - 20) as f32 / 19.0;
                            [v, v, v, 1.0]
                        };
                        b.set(x, y, p);
                    }
                }
                d.layer_mut(id)?
                    .raster_mut()
                    .expect("raster")
                    .pixels
                    .write_from(&b, r, (0, 0));
                Ok(id)
            })
            .expect("layer");
        (d, id)
    }

    fn px(d: &Document, id: LayerId, x: i32, y: i32) -> [f32; 4] {
        let (snap, _) = PlaneSnapshot::take(d, id, Target::Pixels).expect("snap");
        snap.read(IRect::new(x, y, 1, 1)).expect("read").get(x, y)
    }

    fn select_right(d: &mut Document) {
        crate::select::select_shape(
            d,
            &crate::select::SelectShape::Rect {
                x: 20.0,
                y: 0.0,
                w: 20.0,
                h: 20.0,
            },
            CombineMode::Replace,
            false,
            0.0,
        )
        .expect("select");
    }

    #[test]
    fn auto_contrast_measures_and_changes_the_selection() {
        let (mut d, id) = doc();
        select_right(&mut d);
        auto_adjust(
            &mut d,
            id,
            Target::Pixels,
            &AutoOptions::for_method(AutoMethod::Contrast),
        )
        .expect("auto");
        // The selected ramp now spans black to white; the rest is unchanged.
        assert!(px(&d, id, 20, 5)[0] < 0.01);
        assert!(px(&d, id, 39, 5)[0] > 0.99);
        assert!((px(&d, id, 5, 5)[2] - 0.2).abs() < 1e-3);
        assert_eq!(d.history().labels().last().copied(), Some("Auto Contrast"));
    }

    #[test]
    fn equalize_selection_or_whole_layer() {
        let (mut d, id) = doc();
        select_right(&mut d);
        let (mut whole, _) = doc();
        select_right(&mut whole);
        equalize(&mut d, id, Target::Pixels, true).expect("equalize");
        assert!((px(&d, id, 5, 5)[2] - 0.2).abs() < 1e-3, "outside kept");
        assert!(px(&d, id, 39, 5)[0] > 0.99);
        equalize(&mut whole, id, Target::Pixels, false).expect("equalize");
        // Based on the ramp, everything below 0.4 becomes black.
        assert!(px(&whole, id, 5, 5)[2] < 1e-3, "{:?}", px(&whole, id, 5, 5));
    }

    #[test]
    fn desaturate_uses_hsl_lightness() {
        let (mut d, id) = doc();
        desaturate(&mut d, id, Target::Pixels).expect("desaturate");
        let p = px(&d, id, 5, 5);
        assert!(
            (p[0] - 0.15).abs() < 1e-3 && (p[2] - 0.15).abs() < 1e-3,
            "{p:?}"
        );
        assert_eq!(d.history().labels().last().copied(), Some("Desaturate"));
    }

    #[test]
    fn match_color_measures_the_target() {
        let (mut d, id) = doc();
        let source = color_stats(&d, Some(id), false).expect("stats");
        // Neutralizing with the layer's own statistics removes the blue tint
        // on average.
        let f = Filter::MatchColor(Box::new(MatchColor {
            source: None,
            neutralize: true,
            ..MatchColor::default()
        }));
        apply_filter(&mut d, id, Target::Pixels, &f).expect("match");
        let after = color_stats(&d, Some(id), false).expect("stats");
        assert!(source.mean[2] < -3.0, "{source:?}");
        assert!(
            after.mean[2].abs() < 1.0 && after.mean[1].abs() < 1.0,
            "{after:?}"
        );
        // The merged image has the same statistics as its only layer.
        let merged = color_stats(&d, None, false).expect("stats");
        for k in 0..3 {
            assert!((merged.mean[k] - after.mean[k]).abs() < 0.5);
        }
    }

    #[test]
    fn samples_are_capped() {
        let region = IRect::new(0, 0, 10_000, 8_000);
        let s = step(region);
        let cells = |v: i32| (v + s - 1) / s;
        let n = cells(region.w) as i64 * cells(region.h) as i64;
        assert!(n <= MAX_SAMPLES && n > MAX_SAMPLES / 4, "{s} {n}");
    }
}
