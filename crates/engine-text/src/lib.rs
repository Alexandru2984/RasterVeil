//! Text layers: font registry, shaping, line layout and rendering.
//!
//! * Fonts are supplied as bytes (bundled open-licensed fonts or files the
//!   user picks); nothing is fetched from the network by the engine.
//! * Paragraphs are shaped with rustybuzz (OpenType kerning, ligatures,
//!   complex scripts) and wrapped greedily at whitespace for paragraph
//!   text boxes. Line breaking is simplified for right-to-left scripts.
//! * Glyph outlines are filled with tiny-skia's anti-aliased rasterizer.
//!   Missing bold/italic faces are synthesized (outline stroke / skew).

use engine_core::error::{EngineError, EngineResult};
use engine_core::geom::IRect;
use engine_core::pixel::BitDepth;
use engine_document::layer::{RasterContent, TextAlign, TextContent};
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use tiny_skia::PathBuilder;

pub const MAX_TEXT_CHARS: usize = 100_000;

#[derive(Clone, Debug)]
struct Face {
    family: String,
    style: String,
    weight: u16,
    italic: bool,
    data: Arc<Vec<u8>>,
    index: u32,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct FaceInfo {
    pub family: String,
    pub style: String,
    pub weight: u16,
    pub italic: bool,
}

#[derive(Default, Clone)]
pub struct FontRegistry {
    faces: Vec<Face>,
}

fn face_name(face: &rustybuzz::ttf_parser::Face, ids: &[u16]) -> Option<String> {
    for id in ids {
        for n in face.names() {
            if n.name_id == *id
                && let Some(s) = n.to_string()
                && !s.trim().is_empty()
            {
                return Some(s);
            }
        }
    }
    None
}

impl FontRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    /// Registers a TrueType/OpenType font or collection; returns the faces
    /// it contains. Duplicate faces (same family/style) are replaced.
    pub fn register(&mut self, data: Vec<u8>) -> EngineResult<Vec<FaceInfo>> {
        if data.len() > 64 * 1024 * 1024 {
            return Err(EngineError::InvalidParameter(
                "font file is too large".into(),
            ));
        }
        let data = Arc::new(data);
        let count = rustybuzz::ttf_parser::fonts_in_collection(&data)
            .unwrap_or(1)
            .min(64);
        let mut added = Vec::new();
        for index in 0..count {
            let Ok(face) = rustybuzz::ttf_parser::Face::parse(&data, index) else {
                continue;
            };
            let family = face_name(&face, &[16, 1]).unwrap_or_else(|| "Unknown".into());
            let style = face_name(&face, &[17, 2]).unwrap_or_else(|| "Regular".into());
            let info = FaceInfo {
                family: family.clone(),
                style: style.clone(),
                weight: face.weight().to_number(),
                italic: face.is_italic(),
            };
            self.faces
                .retain(|f| !(f.family == family && f.style == style));
            self.faces.push(Face {
                family,
                style,
                weight: info.weight,
                italic: info.italic,
                data: data.clone(),
                index,
            });
            added.push(info);
        }
        if added.is_empty() {
            return Err(EngineError::InvalidParameter(
                "not a supported font file".into(),
            ));
        }
        Ok(added)
    }

    pub fn faces(&self) -> Vec<FaceInfo> {
        let mut v: Vec<FaceInfo> = self
            .faces
            .iter()
            .map(|f| FaceInfo {
                family: f.family.clone(),
                style: f.style.clone(),
                weight: f.weight,
                italic: f.italic,
            })
            .collect();
        v.sort_by(|a, b| (&a.family, a.weight, a.italic).cmp(&(&b.family, b.weight, b.italic)));
        v
    }

    pub fn is_empty(&self) -> bool {
        self.faces.is_empty()
    }

    /// Picks the closest face; returns (face, synthesize bold, synthesize italic, exact family).
    fn select(&self, family: &str, bold: bool, italic: bool) -> Option<(&Face, bool, bool, bool)> {
        let fam: Vec<&Face> = self
            .faces
            .iter()
            .filter(|f| f.family.eq_ignore_ascii_case(family))
            .collect();
        let exact_family = !fam.is_empty();
        let pool: Vec<&Face> = if exact_family {
            fam
        } else {
            self.faces.iter().collect()
        };
        let want_w: i32 = if bold { 700 } else { 400 };
        let best = pool.into_iter().min_by_key(|f| {
            let italic_penalty = if f.italic == italic { 0 } else { 1000 };
            italic_penalty + (f.weight as i32 - want_w).abs()
        })?;
        let synth_bold = bold && best.weight < 600;
        let synth_italic = italic && !best.italic;
        Some((best, synth_bold, synth_italic, exact_family))
    }
}

struct OutlineSink<'a> {
    pb: &'a mut PathBuilder,
    x: f32,
    y: f32,
    scale: f32,
    skew: f32,
}

impl OutlineSink<'_> {
    fn map(&self, fx: f32, fy: f32) -> (f32, f32) {
        let sx = self.x + fx * self.scale + fy * self.scale * self.skew;
        let sy = self.y - fy * self.scale;
        (sx, sy)
    }
}

impl rustybuzz::ttf_parser::OutlineBuilder for OutlineSink<'_> {
    fn move_to(&mut self, x: f32, y: f32) {
        let (a, b) = self.map(x, y);
        self.pb.move_to(a, b);
    }
    fn line_to(&mut self, x: f32, y: f32) {
        let (a, b) = self.map(x, y);
        self.pb.line_to(a, b);
    }
    fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
        let (a, b) = self.map(x1, y1);
        let (c, d) = self.map(x, y);
        self.pb.quad_to(a, b, c, d);
    }
    fn curve_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
        let (a, b) = self.map(x1, y1);
        let (c, d) = self.map(x2, y2);
        let (e, f) = self.map(x, y);
        self.pb.cubic_to(a, b, c, d, e, f);
    }
    fn close(&mut self) {
        self.pb.close();
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
pub struct TextMetrics {
    /// Layout box in document coordinates (x, y, w, h).
    pub bounds: [f32; 4],
    pub lines: usize,
    pub font_family: String,
    pub font_style: String,
}

pub struct RenderedText {
    pub content: RasterContent,
    pub metrics: TextMetrics,
    pub warnings: Vec<String>,
}

struct ShapedGlyph {
    id: u16,
    x_advance: f32,
    x_offset: f32,
    y_offset: f32,
    /// Byte index in the paragraph of the glyph's cluster.
    cluster: usize,
}

/// Lays out and rasterizes a text layer.
pub fn render_text(
    t: &TextContent,
    fonts: &FontRegistry,
    depth: BitDepth,
    clip: IRect,
) -> EngineResult<RenderedText> {
    let st = &t.style;
    if t.text.chars().count() > MAX_TEXT_CHARS {
        return Err(EngineError::InvalidParameter("text is too long".into()));
    }
    if !(st.font_size.is_finite() && (0.5..=5000.0).contains(&st.font_size)) {
        return Err(EngineError::InvalidParameter(
            "font size out of range".into(),
        ));
    }
    if !(t.origin.0.is_finite() && t.origin.1.is_finite())
        || !st.line_height.is_finite()
        || !st.letter_spacing.is_finite()
    {
        return Err(EngineError::InvalidParameter(
            "invalid text geometry".into(),
        ));
    }
    let mut warnings = Vec::new();
    let (face_def, synth_bold, synth_italic, exact) = fonts
        .select(&st.font_family, st.bold, st.italic)
        .ok_or(EngineError::InvalidParameter(
            "no fonts are available".into(),
        ))?;
    if !exact {
        warnings.push(format!(
            "Font “{}” is not available; using “{}”.",
            st.font_family, face_def.family
        ));
    }
    let face = rustybuzz::Face::from_slice(&face_def.data, face_def.index).ok_or(
        EngineError::InvalidParameter("font could not be parsed".into()),
    )?;
    let upem = face.units_per_em() as f32;
    let scale = st.font_size / upem;
    let ascender = face.ascender() as f32 * scale;
    let line_advance = st.font_size * st.line_height.clamp(0.1, 10.0);
    let box_w = t.box_width.filter(|w| w.is_finite() && *w > 0.0);
    // Shape paragraphs and break into lines.
    let mut lines: Vec<Vec<ShapedGlyph>> = Vec::new();
    for para in t.text.split('\n') {
        let para = para.trim_end_matches('\r');
        let mut buf = rustybuzz::UnicodeBuffer::new();
        buf.push_str(para);
        buf.guess_segment_properties();
        let out = rustybuzz::shape(&face, &[], buf);
        let glyphs: Vec<ShapedGlyph> = out
            .glyph_infos()
            .iter()
            .zip(out.glyph_positions())
            .map(|(i, p)| ShapedGlyph {
                id: i.glyph_id as u16,
                x_advance: p.x_advance as f32 * scale + st.letter_spacing,
                x_offset: p.x_offset as f32 * scale,
                y_offset: p.y_offset as f32 * scale,
                cluster: i.cluster as usize,
            })
            .collect();
        let Some(maxw) = box_w else {
            lines.push(glyphs);
            continue;
        };
        // Greedy wrapping at whitespace clusters.
        let is_space = |g: &ShapedGlyph| {
            para[g.cluster..]
                .chars()
                .next()
                .is_some_and(char::is_whitespace)
        };
        let mut line: Vec<ShapedGlyph> = Vec::new();
        let mut width = 0f32;
        let mut last_break: Option<usize> = None;
        for g in glyphs {
            let adv = g.x_advance;
            let space = is_space(&g);
            if width + adv > maxw && !space && !line.is_empty() {
                match last_break {
                    Some(b) => {
                        let rest = line.split_off(b + 1);
                        lines.push(std::mem::take(&mut line));
                        line = rest;
                        width = line.iter().map(|g| g.x_advance).sum();
                    }
                    None => {
                        lines.push(std::mem::take(&mut line));
                        width = 0.0;
                    }
                }
                last_break = None;
            }
            if space {
                last_break = Some(line.len());
            }
            width += adv;
            line.push(g);
        }
        lines.push(line);
    }
    // Build one path for all glyphs.
    let mut pb = PathBuilder::new();
    let line_width = |l: &[ShapedGlyph]| -> f32 {
        // Trailing spaces do not count for alignment.
        l.iter().map(|g| g.x_advance).sum::<f32>()
    };
    let widths: Vec<f32> = lines.iter().map(|l| line_width(l)).collect();
    let block_w = box_w.unwrap_or_else(|| widths.iter().cloned().fold(0.0, f32::max));
    let skew = if synth_italic { 0.2 } else { 0.0 };
    for (li, line) in lines.iter().enumerate() {
        let lw = widths[li];
        let mut x = t.origin.0
            + match st.align {
                TextAlign::Left => 0.0,
                TextAlign::Center => (block_w - lw) / 2.0,
                TextAlign::Right => block_w - lw,
            };
        let baseline = t.origin.1 + ascender + li as f32 * line_advance - st.baseline_shift;
        for g in line {
            let mut sink = OutlineSink {
                pb: &mut pb,
                x: x + g.x_offset,
                y: baseline - g.y_offset,
                scale,
                skew,
            };
            face.outline_glyph(rustybuzz::ttf_parser::GlyphId(g.id), &mut sink);
            x += g.x_advance;
        }
    }
    let height = if lines.is_empty() {
        0.0
    } else {
        (lines.len() - 1) as f32 * line_advance + st.font_size * st.line_height.max(1.0)
    };
    let metrics = TextMetrics {
        bounds: [t.origin.0, t.origin.1, block_w, height],
        lines: lines.len(),
        font_family: face_def.family.clone(),
        font_style: face_def.style.clone(),
    };
    let Some(path) = pb.finish() else {
        return Ok(RenderedText {
            content: RasterContent::new(depth),
            metrics,
            warnings,
        });
    };
    let bold_outline = if synth_bold {
        let s = tiny_skia::Stroke {
            width: st.font_size * 0.035,
            line_join: tiny_skia::LineJoin::Round,
            ..Default::default()
        };
        path.stroke(&s, 1.0)
    } else {
        None
    };
    let mut passes = vec![engine_vector::PaintPass {
        path: &path,
        rule: tiny_skia::FillRule::Winding,
        color: st.color,
    }];
    if let Some(b) = &bold_outline {
        passes.push(engine_vector::PaintPass {
            path: b,
            rule: tiny_skia::FillRule::Winding,
            color: st.color,
        });
    }
    let content = engine_vector::rasterize(&passes, depth, clip)?;
    Ok(RenderedText {
        content,
        metrics,
        warnings,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use engine_core::pixel::Rgba;
    use engine_document::layer::TextStyle;

    fn test_font() -> Option<Vec<u8>> {
        // Use a system font when available (tests skip otherwise); the web
        // app bundles its own fonts.
        for p in [
            "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
            "/usr/share/fonts/truetype/roboto/unhinted/RobotoTTF/Roboto-Regular.ttf",
            "/usr/share/fonts/TTF/DejaVuSans.ttf",
        ] {
            if let Ok(b) = std::fs::read(p) {
                return Some(b);
            }
        }
        None
    }

    fn content(text: &str, box_width: Option<f32>) -> TextContent {
        TextContent {
            style: TextStyle {
                font_family: "DejaVu Sans".into(),
                font_size: 32.0,
                color: Rgba::BLACK,
                line_height: 1.2,
                letter_spacing: 0.0,
                align: TextAlign::Left,
                bold: false,
                italic: false,
                baseline_shift: 0.0,
            },
            text: text.into(),
            origin: (10.0, 10.0),
            box_width,
            cache: RasterContent::new(BitDepth::U8),
            cache_valid: false,
        }
    }

    #[test]
    fn renders_and_wraps() {
        let Some(font) = test_font() else { return };
        let mut reg = FontRegistry::new();
        let faces = reg.register(font).expect("register");
        assert!(!faces.is_empty());
        let mut c = content("Hello world", None);
        c.style.font_family = faces[0].family.clone();
        let r = render_text(&c, &reg, BitDepth::U8, IRect::new(0, 0, 1000, 1000)).expect("render");
        assert!(r.warnings.is_empty(), "{:?}", r.warnings);
        assert_eq!(r.metrics.lines, 1);
        let b = r.content.pixels.content_bounds();
        assert!(b.w > 100 && b.h > 15 && b.x >= 10, "{b:?}");
        let mut c2 = c.clone();
        c2.box_width = Some(100.0);
        let r2 =
            render_text(&c2, &reg, BitDepth::U8, IRect::new(0, 0, 1000, 1000)).expect("render");
        assert_eq!(r2.metrics.lines, 2);
        // Missing family falls back with a warning.
        let mut c3 = c.clone();
        c3.style.font_family = "Nonexistent Sans".into();
        c3.style.bold = true;
        let r3 =
            render_text(&c3, &reg, BitDepth::U8, IRect::new(0, 0, 1000, 1000)).expect("render");
        assert_eq!(r3.warnings.len(), 1);
    }

    #[test]
    fn rejects_bad_input() {
        let reg = FontRegistry::new();
        assert!(
            render_text(
                &content("x", None),
                &reg,
                BitDepth::U8,
                IRect::new(0, 0, 10, 10)
            )
            .is_err()
        );
        let mut r = FontRegistry::new();
        assert!(r.register(b"definitely not a font".to_vec()).is_err());
    }
}
