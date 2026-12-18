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
    FillRule, Interpolation, Layer, LayerKind, MAX_TEXT_RUNS, PathCmd, RasterContent, ShapeContent,
    SmartFilter, SmartObjectContent, SmartSource, StrokeStyle, TextContent, TextLayout, TextPath,
    TextRun, TextStyle, TextWarp,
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

fn text_layout(m: &engine_text::TextMetrics) -> TextLayout {
    TextLayout {
        bounds: m.bounds,
        lines: m.lines as u32,
        overset: m.overset,
    }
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
        let mut layout = TextLayout::default();
        let result: EngineResult<RasterContent> = match &layer.kind {
            // A loaded cache stays (it may show fonts that are missing
            // here); only the layout facts are computed.
            LayerKind::Text(t) if t.cache_valid => {
                let layout = engine_text::text_metrics(t, fonts)
                    .map(|m| text_layout(&m))
                    .unwrap_or_default();
                let _ = doc.update_derived(id, |l| {
                    if let LayerKind::Text(t) = &mut l.kind {
                        t.layout = Some(layout);
                    }
                });
                continue;
            }
            LayerKind::Text(t) => match engine_text::render_text(t, fonts, depth, clip) {
                Ok(r) => {
                    warnings.extend(r.warnings.into_iter().map(|w| (id, w)));
                    layout = text_layout(&r.metrics);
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
                t.layout = Some(layout);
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

/// Most a paragraph box, indent or spacing may measure, in pixels.
const MAX_TEXT_EXTENT: f32 = 1.0e6;

fn validate_style(st: &TextStyle) -> EngineResult<()> {
    let within = |v: f32, lo: f32, hi: f32| v.is_finite() && (lo..=hi).contains(&v);
    let c = &st.color;
    let ok = within(st.font_size, 0.5, 5000.0)
        && within(st.line_height, 0.1, 10.0)
        && within(st.letter_spacing, -1000.0, 1000.0)
        && within(st.baseline_shift, -10_000.0, 10_000.0)
        && within(st.tracking, -1000.0, 10_000.0)
        && within(st.horizontal_scale, 0.01, 10.0)
        && within(st.vertical_scale, 0.01, 10.0)
        && [st.indent_left, st.indent_right, st.indent_first]
            .iter()
            .all(|v| within(*v, -MAX_TEXT_EXTENT, MAX_TEXT_EXTENT))
        && [st.space_before, st.space_after]
            .iter()
            .all(|v| within(*v, 0.0, MAX_TEXT_EXTENT))
        && [c.r, c.g, c.b, c.a].iter().all(|v| within(*v, 0.0, 1.0))
        && st.features.stylistic_sets < 1 << 20
        && st.font_family.len() <= 256;
    if ok {
        Ok(())
    } else {
        Err(EngineError::InvalidParameter(
            "text style out of range".into(),
        ))
    }
}

/// Checks a text layer's source; merges adjacent runs with equal styles.
fn validate_text(t: &mut TextContent) -> EngineResult<()> {
    let bad = |m: &str| Err(EngineError::InvalidParameter(m.into()));
    if t.text.chars().count() > engine_text::MAX_TEXT_CHARS {
        return bad("text is too long");
    }
    validate_style(&t.style)?;
    if !(t.origin.0.is_finite() && t.origin.1.is_finite())
        || t.origin.0.abs() > 1.0e7
        || t.origin.1.abs() > 1.0e7
    {
        return bad("text position out of range");
    }
    let dim = |v: Option<f32>| v.is_none_or(|v| v.is_finite() && v > 0.0 && v <= MAX_TEXT_EXTENT);
    if !dim(t.box_width) || !dim(t.box_height) {
        return bad("paragraph box out of range");
    }
    if t.box_height.is_some() && t.box_width.is_none() {
        return bad("a paragraph box height needs a width");
    }
    if t.runs.len() > MAX_TEXT_RUNS {
        return bad("too many text runs");
    }
    let len = t.text.encode_utf16().count() as u32;
    let mut at = 0u32;
    for r in &t.runs {
        if r.start < at || r.end <= r.start || r.end > len {
            return bad("text runs must be sorted, disjoint and inside the text");
        }
        validate_style(&r.style)?;
        at = r.end;
    }
    let mut runs: Vec<TextRun> = Vec::with_capacity(t.runs.len());
    for r in t.runs.drain(..) {
        match runs.last_mut() {
            Some(p) if p.end == r.start && p.style == r.style => p.end = r.end,
            _ => runs.push(r),
        }
    }
    t.runs = runs;
    if let Some(p) = &t.path {
        p.path.validate(engine_vector::MAX_PATH_COMMANDS)?;
        if !matches!(p.path.commands.first(), Some(PathCmd::MoveTo { .. }))
            || p.path.commands.len() < 2
        {
            return bad("type on a path needs a path with a segment");
        }
        if !(p.offset.is_finite() && p.offset.abs() <= 1.0e7) {
            return bad("path offset out of range");
        }
    }
    if let Some(w) = &t.warp {
        let ok = [w.bend, w.horizontal_distortion, w.vertical_distortion]
            .iter()
            .all(|v| v.is_finite() && (-1.0..=1.0).contains(v));
        if !ok {
            return bad("warp values must be between -100% and 100%");
        }
    }
    Ok(())
}

/// Keeps runs inside a text of `len` UTF-16 units.
fn clamp_runs(runs: &mut Vec<TextRun>, len: u32) {
    runs.retain_mut(|r| {
        r.end = r.end.min(len);
        r.start < r.end
    });
}

/// Scales a text layer's measurements (a uniform transform).
pub(crate) fn scale_text(t: &mut TextContent, k: f32) {
    let scale = |st: &mut TextStyle| {
        st.font_size *= k;
        st.letter_spacing *= k;
        st.baseline_shift *= k;
        st.indent_left *= k;
        st.indent_right *= k;
        st.indent_first *= k;
        st.space_before *= k;
        st.space_after *= k;
    };
    scale(&mut t.style);
    for r in &mut t.runs {
        scale(&mut r.style);
    }
    for v in [&mut t.box_width, &mut t.box_height].into_iter().flatten() {
        *v *= k;
    }
    if let Some(p) = &mut t.path {
        p.offset *= k;
    }
}

/// A new text layer's source.
#[derive(Clone, Debug)]
pub struct NewText {
    pub text: String,
    pub style: TextStyle,
    pub origin: (f32, f32),
    pub box_width: Option<f32>,
    pub box_height: Option<f32>,
    pub runs: Vec<TextRun>,
    pub path: Option<TextPath>,
    pub warp: Option<TextWarp>,
}

pub fn add_text_layer(
    doc: &mut Document,
    spec: NewText,
    above: Option<LayerId>,
) -> EngineResult<LayerId> {
    let depth = doc.depth();
    let mut content = TextContent {
        style: spec.style,
        text: spec.text,
        origin: spec.origin,
        box_width: spec.box_width,
        box_height: spec.box_height,
        runs: spec.runs,
        path: spec.path,
        warp: spec.warp,
        cache: RasterContent::new(depth),
        cache_valid: false,
        layout: None,
    };
    validate_text(&mut content)?;
    let name: String = content
        .text
        .lines()
        .next()
        .unwrap_or("Text")
        .chars()
        .take(40)
        .collect();
    doc.transact("Type Tool", |d| {
        let id = d.alloc_id();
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

/// Changes to a text layer; `None` keeps a field.
#[derive(Clone, Debug, Default)]
pub struct TextEdit {
    pub text: Option<String>,
    pub style: Option<TextStyle>,
    pub origin: Option<(f32, f32)>,
    pub box_width: Option<Option<f32>>,
    pub box_height: Option<Option<f32>>,
    pub runs: Option<Vec<TextRun>>,
    pub path: Option<Option<TextPath>>,
    pub warp: Option<Option<TextWarp>>,
}

/// Edits a text layer (one undo step). When the text changes without new
/// runs, the runs are cut to the new length.
pub fn edit_text(doc: &mut Document, id: LayerId, edit: TextEdit, label: &str) -> EngineResult<()> {
    let l = doc.layer(id).ok_or(EngineError::LayerNotFound(id.0))?;
    if l.locks.pixels_locked() {
        return Err(EngineError::LayerLocked);
    }
    let LayerKind::Text(t) = &l.kind else {
        return Err(EngineError::UnsupportedLayerKind("not a text layer"));
    };
    let mut t = t.clone();
    let text_changed = edit.text.is_some();
    if let Some(s) = edit.text {
        t.text = s;
    }
    if let Some(s) = edit.style {
        t.style = s;
    }
    if let Some(o) = edit.origin {
        t.origin = o;
    }
    if let Some(b) = edit.box_width {
        t.box_width = b;
    }
    if let Some(b) = edit.box_height {
        t.box_height = b;
    }
    if t.box_width.is_none() {
        t.box_height = None;
    }
    match edit.runs {
        Some(r) => t.runs = r,
        None if text_changed => clamp_runs(&mut t.runs, t.text.encode_utf16().count() as u32),
        None => {}
    }
    if let Some(p) = edit.path {
        t.path = p;
    }
    if let Some(w) = edit.warp {
        t.warp = w;
    }
    validate_text(&mut t)?;
    t.cache_valid = false;
    t.layout = None;
    doc.transact(label, |d| {
        let l = d.layer_mut(id)?;
        l.kind = LayerKind::Text(t);
        Ok(())
    })
}

/// Replaces a text layer with a shape layer of its outlines, filled with
/// the text's color (Convert to Shape). Other layer settings stay.
pub fn text_to_shape(
    doc: &mut Document,
    id: LayerId,
    fonts: &FontRegistry,
) -> EngineResult<Vec<String>> {
    let (path, warnings) = text_outlines(doc, id, fonts)?;
    let color = match &doc.layer(id).ok_or(EngineError::LayerNotFound(id.0))?.kind {
        LayerKind::Text(t) => t.style.color,
        _ => return Err(EngineError::UnsupportedLayerKind("not a text layer")),
    };
    if doc.layer(id).is_some_and(|l| l.locks.pixels_locked()) {
        return Err(EngineError::LayerLocked);
    }
    let depth = doc.depth();
    doc.transact("Convert to Shape", |d| {
        let l = d.layer_mut(id)?;
        l.kind = LayerKind::Shape(ShapeContent {
            path: path.commands,
            fill: Some(color),
            fill_rule: FillRule::NonZero,
            stroke: None,
            cache: RasterContent::new(depth),
            cache_valid: false,
        });
        Ok(())
    })?;
    Ok(warnings)
}

/// Turns a text layer's glyph outlines into a path (Create Work Path).
pub fn text_outlines(
    doc: &Document,
    id: LayerId,
    fonts: &FontRegistry,
) -> EngineResult<(engine_document::VectorPath, Vec<String>)> {
    let l = doc.layer(id).ok_or(EngineError::LayerNotFound(id.0))?;
    let LayerKind::Text(t) = &l.kind else {
        return Err(EngineError::UnsupportedLayerKind("not a text layer"));
    };
    let (path, warnings) = engine_text::text_outlines(t, fonts)?;
    if path.commands.is_empty() {
        return Err(EngineError::InvalidParameter(
            "the text has no outlines".into(),
        ));
    }
    if path.commands.len() > engine_vector::MAX_PATH_COMMANDS {
        return Err(EngineError::InvalidParameter(
            "the text has too many outlines".into(),
        ));
    }
    Ok((path, warnings))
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
