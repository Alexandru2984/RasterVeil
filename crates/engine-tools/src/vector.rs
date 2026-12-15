//! Text, shape and smart-object layers: creation, editing and refreshing
//! their derived rasterizations.

use crate::transform::warp_chunk;
use engine_core::blend::BlendMode;
use engine_core::buffer::ImageBuf;
use engine_core::error::{EngineError, EngineResult};
use engine_core::geom::{Affine, Homography, IRect};
use engine_core::ids::LayerId;
use engine_document::Document;
use engine_document::layer::{
    FillRule, Interpolation, Layer, LayerKind, PathCmd, RasterContent, ShapeContent, SmartFilter,
    SmartObjectContent, SmartSource, StrokeStyle, TextContent, TextStyle,
};
use engine_filters::Halo;
use engine_filters::resample::Filter;
use engine_text::FontRegistry;
use std::sync::Arc;

/// Region derived content may cover (canvas plus a margin so moving a
/// layer back into view does not need a re-render).
fn render_clip(doc: &Document) -> IRect {
    let c = doc.canvas_rect();
    c.inflate(c.w.max(c.h) / 2 + 256)
}

fn interp_filter(i: Interpolation) -> Filter {
    match i {
        Interpolation::Nearest => Filter::Nearest,
        Interpolation::Bilinear => Filter::Bilinear,
        Interpolation::Bicubic => Filter::Bicubic,
        Interpolation::Lanczos3 => Filter::Lanczos3,
    }
}

/// Renders a smart object: transformed source, then smart filters.
pub fn render_smart(
    so: &SmartObjectContent,
    depth: engine_core::pixel::BitDepth,
    space: engine_color::spaces::ColorSpace,
    clip: IRect,
) -> EngineResult<RasterContent> {
    let h = Homography::from_affine(&so.transform);
    let inv = h.invert().ok_or(EngineError::InvalidParameter(
        "smart object transform is not invertible".into(),
    ))?;
    let src_rect = IRect::new(0, 0, so.source.width as i32, so.source.height as i32);
    let dst = crate::transform::map_bounds(&h, src_rect)?
        .inflate(1)
        .intersect(&clip);
    let src = &so.source.pixels;
    let read = |r: IRect| -> EngineResult<ImageBuf> {
        let mut b = ImageBuf::new(r)?;
        src.read_into(&mut b, (0, 0));
        Ok(b)
    };
    let mut rc = RasterContent::new(depth);
    if dst.is_empty() {
        return Ok(rc);
    }
    let active: Vec<&SmartFilter> = so.filters.iter().filter(|f| f.enabled).collect();
    if active.is_empty() {
        let mut y = dst.y;
        while y < dst.bottom() {
            let mut x = dst.x;
            while x < dst.right() {
                let chunk = IRect::new(x, y, 1024.min(dst.right() - x), 1024.min(dst.bottom() - y));
                let out = warp_chunk(
                    &read,
                    &h,
                    &inv,
                    chunk,
                    src_rect,
                    interp_filter(so.interpolation),
                )?;
                rc.pixels.write_from(&out, chunk, (0, 0));
                x += 1024;
            }
            y += 1024;
        }
        return Ok(rc);
    }
    // With filters the transformed result is filtered as a whole (filters
    // may be global); the extent grows by each filter's halo.
    let mut grow = 0;
    for f in &active {
        f.filter.validate()?;
        if let Halo::Pixels(p) = f.filter.halo() {
            grow += p.max(0);
        }
    }
    let area = dst.inflate(grow).intersect(&clip);
    let mut cur = warp_chunk(
        &read,
        &h,
        &inv,
        area,
        src_rect,
        interp_filter(so.interpolation),
    )?;
    for f in active {
        // Camera Raw develops in the document's color space; its frame is
        // the filtered area (a global filter here).
        let filtered = match &f.filter {
            engine_filters::Filter::CameraRaw(c) => {
                let mut c = c.clone();
                c.space = space;
                c.frame = None;
                c.haze = None;
                c.apply(&cur, area)?
            }
            other => {
                let mut other = other.clone();
                other.set_space(space);
                other.apply(&cur, area)?
            }
        };
        let mut next = cur.clone();
        let opacity = f.opacity.clamp(0.0, 1.0);
        if f.blend_mode == BlendMode::Normal {
            // Normal: the filter result replaces the input, faded by opacity.
            engine_core::blend::lerp_row(&mut next.data, &filtered.data, opacity, None);
        } else {
            // Other modes blend the filter result onto its unfiltered input.
            engine_core::blend::composite_row(
                f.blend_mode,
                &mut next.data,
                &filtered.data,
                opacity,
                None,
                area.x,
                area.y,
                0,
            );
        }
        cur = next;
    }
    rc.pixels.write_from(&cur, area, (0, 0));
    Ok(rc)
}

/// Rebuilds stale text/shape/smart-object caches. Returns warnings (e.g.
/// font substitutions) keyed by layer.
pub fn refresh_derived(doc: &mut Document, fonts: &FontRegistry) -> Vec<(LayerId, String)> {
    let clip = render_clip(doc);
    let depth = doc.depth();
    let space = doc.color_space;
    let mut warnings = Vec::new();
    for id in doc.stale_layers() {
        let Some(layer) = doc.layer(id) else { continue };
        let result: EngineResult<RasterContent> = match &layer.kind {
            LayerKind::Text(t) => match engine_text::render_text(t, fonts, depth, clip) {
                Ok(r) => {
                    warnings.extend(r.warnings.into_iter().map(|w| (id, w)));
                    Ok(r.content)
                }
                Err(e) => Err(e),
            },
            LayerKind::Shape(s) => engine_vector::render_shape(s, depth, clip),
            LayerKind::SmartObject(s) => render_smart(s, depth, space, clip),
            _ => continue,
        };
        let content = match result {
            Ok(c) => c,
            Err(e) => {
                warnings.push((id, e.to_string()));
                RasterContent::new(depth)
            }
        };
        let _ = doc.update_derived(id, |l| match &mut l.kind {
            LayerKind::Text(t) => {
                t.cache = content;
                t.cache_valid = true;
            }
            LayerKind::Shape(s) => {
                s.cache = content;
                s.cache_valid = true;
            }
            LayerKind::SmartObject(s) => {
                s.cache = content;
                s.cache_valid = true;
            }
            _ => {}
        });
    }
    warnings
}

fn validate_style(st: &TextStyle) -> EngineResult<()> {
    let ok = st.font_size.is_finite()
        && (0.5..=5000.0).contains(&st.font_size)
        && st.line_height.is_finite()
        && (0.1..=10.0).contains(&st.line_height)
        && st.letter_spacing.is_finite()
        && st.letter_spacing.abs() <= 1000.0
        && st.baseline_shift.is_finite()
        && st.font_family.len() <= 256;
    if ok {
        Ok(())
    } else {
        Err(EngineError::InvalidParameter(
            "text style out of range".into(),
        ))
    }
}

pub fn add_text_layer(
    doc: &mut Document,
    text: &str,
    style: TextStyle,
    origin: (f32, f32),
    box_width: Option<f32>,
    above: Option<LayerId>,
) -> EngineResult<LayerId> {
    validate_style(&style)?;
    if text.chars().count() > engine_text::MAX_TEXT_CHARS {
        return Err(EngineError::InvalidParameter("text is too long".into()));
    }
    let name: String = text
        .lines()
        .next()
        .unwrap_or("Text")
        .chars()
        .take(40)
        .collect();
    let depth = doc.depth();
    doc.transact("Type Tool", |d| {
        let id = d.alloc_id();
        let content = TextContent {
            style,
            text: text.to_string(),
            origin,
            box_width,
            cache: RasterContent::new(depth),
            cache_valid: false,
        };
        let name = if name.trim().is_empty() {
            "Text".to_string()
        } else {
            name
        };
        d.insert_above(Layer::new(id, name, LayerKind::Text(content)), above)?;
        d.active_layer = Some(id);
        Ok(id)
    })
}

/// Edits a text layer's content and style (one undo step).
pub fn edit_text(
    doc: &mut Document,
    id: LayerId,
    text: Option<&str>,
    style: Option<TextStyle>,
    origin: Option<(f32, f32)>,
    box_width: Option<Option<f32>>,
) -> EngineResult<()> {
    if let Some(st) = &style {
        validate_style(st)?;
    }
    if text.is_some_and(|t| t.chars().count() > engine_text::MAX_TEXT_CHARS) {
        return Err(EngineError::InvalidParameter("text is too long".into()));
    }
    doc.transact("Edit Type", |d| {
        let l = d.layer_mut(id)?;
        if l.locks.pixels_locked() {
            return Err(EngineError::LayerLocked);
        }
        let LayerKind::Text(t) = &mut l.kind else {
            return Err(EngineError::UnsupportedLayerKind("not a text layer"));
        };
        if let Some(s) = text {
            t.text = s.to_string();
        }
        if let Some(s) = style {
            t.style = s;
        }
        if let Some(o) = origin {
            t.origin = o;
        }
        if let Some(b) = box_width {
            t.box_width = b;
        }
        t.cache_valid = false;
        Ok(())
    })
}

pub fn add_shape_layer(
    doc: &mut Document,
    name: &str,
    path: Vec<PathCmd>,
    fill: Option<engine_core::pixel::Rgba>,
    stroke: Option<StrokeStyle>,
    above: Option<LayerId>,
) -> EngineResult<LayerId> {
    engine_vector::validate_path(&path)?;
    if let Some(s) = &stroke
        && !(s.width.is_finite() && (0.0..=1000.0).contains(&s.width))
    {
        return Err(EngineError::InvalidParameter(
            "stroke width out of range".into(),
        ));
    }
    let depth = doc.depth();
    doc.transact("Shape", |d| {
        let id = d.alloc_id();
        let content = ShapeContent {
            path,
            fill,
            fill_rule: FillRule::NonZero,
            stroke,
            cache: RasterContent::new(depth),
            cache_valid: false,
        };
        d.insert_above(Layer::new(id, name, LayerKind::Shape(content)), above)?;
        d.active_layer = Some(id);
        Ok(id)
    })
}

pub fn edit_shape(
    doc: &mut Document,
    id: LayerId,
    path: Option<Vec<PathCmd>>,
    fill: Option<Option<engine_core::pixel::Rgba>>,
    stroke: Option<Option<StrokeStyle>>,
) -> EngineResult<()> {
    if let Some(p) = &path {
        engine_vector::validate_path(p)?;
    }
    doc.transact("Edit Shape", |d| {
        let l = d.layer_mut(id)?;
        let LayerKind::Shape(s) = &mut l.kind else {
            return Err(EngineError::UnsupportedLayerKind("not a shape layer"));
        };
        if let Some(p) = path {
            s.path = p;
        }
        if let Some(f) = fill {
            s.fill = f;
        }
        if let Some(st) = stroke {
            s.stroke = st;
        }
        s.cache_valid = false;
        Ok(())
    })
}

/// Converts layer content into a smart object (pixels are embedded and the
/// layer keeps rendering through the smart object's transform and filters).
pub fn convert_to_smart_object(doc: &mut Document, id: LayerId) -> EngineResult<()> {
    let layer = doc.layer(id).ok_or(EngineError::LayerNotFound(id.0))?;
    if matches!(layer.kind, LayerKind::SmartObject(_)) {
        return Err(EngineError::Noop("already a smart object"));
    }
    let rc = layer
        .pixel_content()
        .ok_or(EngineError::UnsupportedLayerKind(
            "layer has no pixels to embed",
        ))?;
    let bounds = rc
        .pixels
        .content_bounds()
        .translate(rc.offset.0, rc.offset.1);
    if bounds.is_empty() {
        return Err(EngineError::Noop("layer is empty"));
    }
    let mut buf = ImageBuf::new(bounds)?;
    rc.pixels.read_into(&mut buf, rc.offset);
    buf.rect = IRect::new(0, 0, bounds.w, bounds.h);
    let mut pixels = engine_core::tile::TileGrid::new(doc.depth());
    pixels.write_from(&buf, buf.rect, (0, 0));
    let source = Arc::new(SmartSource {
        width: bounds.w as u32,
        height: bounds.h as u32,
        pixels,
        name: layer.name.clone(),
    });
    let content = SmartObjectContent {
        source,
        transform: Affine::translate(bounds.x as f64, bounds.y as f64),
        interpolation: Interpolation::Bicubic,
        filters: Vec::new(),
        cache: rc.clone(),
        cache_valid: true,
    };
    doc.transact("Convert to Smart Object", |d| {
        let l = d.layer_mut(id)?;
        l.kind = LayerKind::SmartObject(content);
        Ok(())
    })
}

/// Places decoded pixels as a new smart object layer centered on the canvas.
pub fn place_smart_object(
    doc: &mut Document,
    name: &str,
    width: u32,
    height: u32,
    pixels: engine_core::tile::TileGrid,
) -> EngineResult<LayerId> {
    let (cw, ch) = (doc.width() as f64, doc.height() as f64);
    let fit = (cw / width as f64).min(ch / height as f64).min(1.0);
    let t = Affine::scale(fit, fit).then(&Affine::translate(
        (cw - width as f64 * fit) / 2.0,
        (ch - height as f64 * fit) / 2.0,
    ));
    let depth = doc.depth();
    let source = Arc::new(SmartSource {
        width,
        height,
        pixels,
        name: name.to_string(),
    });
    let active = doc.active_layer;
    doc.transact("Place", |d| {
        let id = d.alloc_id();
        let content = SmartObjectContent {
            source,
            transform: t,
            interpolation: Interpolation::Bicubic,
            filters: Vec::new(),
            cache: RasterContent::new(depth),
            cache_valid: false,
        };
        d.insert_above(
            Layer::new(id, name, LayerKind::SmartObject(content)),
            active,
        )?;
        d.active_layer = Some(id);
        Ok(id)
    })
}

/// Replaces the smart filter stack of a smart object.
pub fn set_smart_filters(
    doc: &mut Document,
    id: LayerId,
    filters: Vec<SmartFilter>,
) -> EngineResult<()> {
    for f in &filters {
        f.filter.validate()?;
        if matches!(f.filter, engine_filters::Filter::MatchColor(_)) {
            return Err(EngineError::InvalidParameter(
                "Match Color cannot be a smart filter".into(),
            ));
        }
        if let engine_filters::Filter::LensBlur(l) = &f.filter
            && matches!(
                l.depth_source,
                engine_filters::bokeh::DepthSource::LayerMask
                    | engine_filters::bokeh::DepthSource::Channel
            )
        {
            return Err(EngineError::InvalidParameter(
                "Lens Blur as a smart filter reads depth only from transparency".into(),
            ));
        }
        if !(0.0..=1.0).contains(&f.opacity) {
            return Err(EngineError::InvalidParameter(
                "filter opacity out of range".into(),
            ));
        }
    }
    if filters.len() > 32 {
        return Err(EngineError::InvalidParameter(
            "too many smart filters".into(),
        ));
    }
    doc.transact("Smart Filters", |d| {
        let l = d.layer_mut(id)?;
        let LayerKind::SmartObject(s) = &mut l.kind else {
            return Err(EngineError::UnsupportedLayerKind("not a smart object"));
        };
        s.filters = filters;
        s.cache_valid = false;
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use engine_core::pixel::{BitDepth, Rgba};
    use engine_filters::Filter as F;

    #[test]
    fn shape_layer_renders_through_refresh_and_undo() {
        let mut doc = Document::new("t", 100, 100, BitDepth::U8).expect("doc");
        let path = engine_vector::shape_path(&engine_vector::ShapeSpec::Rectangle {
            x: 10.0,
            y: 10.0,
            w: 30.0,
            h: 30.0,
            radius: 0.0,
        })
        .expect("path");
        let id =
            add_shape_layer(&mut doc, "Rect", path, Some(Rgba::BLACK), None, None).expect("shape");
        assert_eq!(doc.stale_layers(), vec![id]);
        let fonts = FontRegistry::new();
        assert!(refresh_derived(&mut doc, &fonts).is_empty());
        assert!(doc.stale_layers().is_empty());
        let c =
            engine_render::composite_region(&doc, IRect::new(20, 20, 1, 1), &Default::default())
                .expect("c");
        assert_eq!(c.get(20, 20)[3], 1.0);
        let n = doc.history().len();
        edit_shape(&mut doc, id, None, Some(Some(Rgba::WHITE)), None).expect("edit");
        refresh_derived(&mut doc, &fonts);
        assert_eq!(doc.history().len(), n + 1, "refresh adds no history");
        doc.undo();
        refresh_derived(&mut doc, &fonts);
        let c =
            engine_render::composite_region(&doc, IRect::new(20, 20, 1, 1), &Default::default())
                .expect("c");
        assert_eq!(c.get(20, 20), [0.0, 0.0, 0.0, 1.0]);
    }

    #[test]
    fn smart_object_scales_nondestructively() {
        let mut doc = Document::new("t", 100, 100, BitDepth::U8).expect("doc");
        let id = doc
            .transact("l", |d| {
                let id = d.new_raster_layer("L", None)?;
                let mut b = ImageBuf::new(IRect::new(0, 0, 40, 40))?;
                for y in 0..40 {
                    for x in 0..40 {
                        let v = if (x / 4 + y / 4) % 2 == 0 { 1.0 } else { 0.0 };
                        b.set(x, y, [v, v, v, 1.0]);
                    }
                }
                d.layer_mut(id)?
                    .raster_mut()
                    .expect("r")
                    .pixels
                    .write_from(&b, b.rect, (0, 0));
                Ok(id)
            })
            .expect("layer");
        convert_to_smart_object(&mut doc, id).expect("convert");
        let fonts = FontRegistry::new();
        let h = crate::transform::numeric_transform(
            engine_core::geom::Point::new(0.0, 0.0),
            0.0,
            0.0,
            0.25,
            0.25,
            0.0,
            0.0,
            0.0,
        )
        .expect("h");
        crate::transform::transform(&mut doc, &[id], &h, Filter::Bicubic).expect("shrink");
        let h2 = crate::transform::numeric_transform(
            engine_core::geom::Point::new(0.0, 0.0),
            0.0,
            0.0,
            4.0,
            4.0,
            0.0,
            0.0,
            0.0,
        )
        .expect("h");
        crate::transform::transform(&mut doc, &[id], &h2, Filter::Bicubic).expect("grow");
        refresh_derived(&mut doc, &fonts);
        // Scaling down and back up reproduces the original checkerboard
        // because the source pixels are kept.
        let c =
            engine_render::composite_region(&doc, IRect::new(0, 0, 40, 40), &Default::default())
                .expect("c");
        assert!(c.get(1, 1)[0] > 0.95 && c.get(5, 1)[0] < 0.05);
        set_smart_filters(
            &mut doc,
            id,
            vec![SmartFilter {
                filter: F::GaussianBlur { radius: 3.0 },
                enabled: true,
                opacity: 1.0,
                blend_mode: BlendMode::Normal,
            }],
        )
        .expect("filters");
        refresh_derived(&mut doc, &fonts);
        let c =
            engine_render::composite_region(&doc, IRect::new(0, 0, 40, 40), &Default::default())
                .expect("c");
        assert!(c.get(1, 1)[0] < 0.9, "blurred");
    }
}
