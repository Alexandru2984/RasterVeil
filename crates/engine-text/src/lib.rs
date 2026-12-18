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
use engine_document::layer::{
    PathCmd, RasterContent, TextAlign, TextCaps, TextContent, TextKerning, TextPath, TextPosition,
    TextRun, TextStyle,
};
use engine_document::paths::{PathOp, VectorPath};
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use tiny_skia::PathBuilder;

pub mod warp;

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

    /// Picks the closest face; returns (face index, synthesize bold,
    /// synthesize italic, exact family).
    fn select(&self, family: &str, bold: bool, italic: bool) -> Option<(usize, bool, bool, bool)> {
        let exact_family = self
            .faces
            .iter()
            .any(|f| f.family.eq_ignore_ascii_case(family));
        let want_w: i32 = if bold { 700 } else { 400 };
        let (i, best) = self
            .faces
            .iter()
            .enumerate()
            .filter(|(_, f)| !exact_family || f.family.eq_ignore_ascii_case(family))
            .min_by_key(|(_, f)| {
                let italic_penalty = if f.italic == italic { 0 } else { 1000 };
                italic_penalty + (f.weight as i32 - want_w).abs()
            })?;
        let synth_bold = bold && best.weight < 600;
        let synth_italic = italic && !best.italic;
        Some((i, synth_bold, synth_italic, exact_family))
    }
}

/// Size of synthesized superscript and subscript, as a fraction of the font size.
const SYNTH_SCRIPT_SIZE: f32 = 0.583;
/// Baseline shift of synthesized superscript and subscript, in font sizes.
const SYNTH_SCRIPT_SHIFT: f32 = 0.333;
/// Size of synthesized small capitals, as a fraction of the font size.
const SYNTH_SMALL_CAPS: f32 = 0.7;
/// Faux bold stroke width, in font sizes.
const SYNTH_BOLD: f32 = 0.035;
/// Faux italic slant.
const SYNTH_ITALIC: f32 = 0.2;
/// Most points a flattened type path may have.
const MAX_PATH_POINTS: usize = 200_000;

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
pub struct TextMetrics {
    /// Layout box in document coordinates (x, y, w, h).
    pub bounds: [f32; 4],
    pub lines: usize,
    pub font_family: String,
    pub font_style: String,
    /// Lines below the paragraph box's height are hidden.
    pub overset: bool,
}

pub struct RenderedText {
    pub content: RasterContent,
    pub metrics: TextMetrics,
    pub warnings: Vec<String>,
}

/// Parsed faces of one layout, by registry index.
struct Faces<'a> {
    reg: &'a FontRegistry,
    parsed: Vec<Option<rustybuzz::Face<'a>>>,
}

impl<'a> Faces<'a> {
    fn new(reg: &'a FontRegistry) -> Self {
        Faces {
            reg,
            parsed: (0..reg.faces.len()).map(|_| None).collect(),
        }
    }

    fn get(&mut self, i: usize) -> EngineResult<&rustybuzz::Face<'a>> {
        if self.parsed[i].is_none() {
            let f = &self.reg.faces[i];
            let face = rustybuzz::Face::from_slice(&f.data, f.index).ok_or(
                EngineError::InvalidParameter("font could not be parsed".into()),
            )?;
            self.parsed[i] = Some(face);
        }
        self.parsed[i].as_ref().ok_or(EngineError::InvalidParameter(
            "font could not be parsed".into(),
        ))
    }
}

fn has_feature(face: &rustybuzz::Face, tag: &[u8; 4]) -> bool {
    let tag = rustybuzz::ttf_parser::Tag::from_bytes(tag);
    face.tables().gsub.is_some_and(|t| {
        (0..t.features.len()).any(|i| t.features.get(i).is_some_and(|f| f.tag == tag))
    })
}

/// A positioned glyph of a line.
#[derive(Clone)]
struct Glyph {
    face: usize,
    id: u16,
    advance: f32,
    x_offset: f32,
    y_offset: f32,
    /// Font units to pixels, horizontally and vertically.
    sx: f32,
    sy: f32,
    /// Baseline shift (up).
    rise: f32,
    skew: f32,
    /// Faux bold stroke width (0 = none).
    bold: f32,
    color: engine_core::pixel::Rgba,
    underline: bool,
    strike: bool,
    space: bool,
    /// Effective font size (after superscript and small caps).
    size: f32,
    /// Baseline-to-baseline distance asked for by this glyph's style.
    leading: f32,
    ascent: f32,
    descent: f32,
}

/// Paragraph settings, from the style of the paragraph's first character.
#[derive(Clone, Copy)]
struct Para {
    align: TextAlign,
    indent_left: f32,
    indent_right: f32,
    indent_first: f32,
    space_before: f32,
    space_after: f32,
}

impl Para {
    fn of(st: &TextStyle) -> Self {
        Para {
            align: st.align,
            indent_left: st.indent_left,
            indent_right: st.indent_right,
            indent_first: st.indent_first,
            space_before: st.space_before,
            space_after: st.space_after,
        }
    }
}

struct Line {
    glyphs: Vec<Glyph>,
    para: Para,
    first: bool,
    last: bool,
    /// Index of the paragraph.
    index: usize,
    /// Ascent, descent and leading when the line has no glyphs.
    empty: (f32, f32, f32),
}

/// The styled pieces of a paragraph: byte ranges (relative to the whole
/// text) and their styles.
fn segments<'a>(
    text: &str,
    runs: &'a [TextRun],
    base: &'a TextStyle,
) -> Vec<(usize, usize, &'a TextStyle)> {
    // UTF-16 offset → byte offset, snapped to the character's start.
    let mut starts: Vec<(u32, usize)> = Vec::with_capacity(text.len() + 1);
    let mut u = 0u32;
    for (b, c) in text.char_indices() {
        starts.push((u, b));
        u += c.len_utf16() as u32;
    }
    starts.push((u, text.len()));
    let byte = |off: u32| -> usize {
        match starts.binary_search_by_key(&off, |p| p.0) {
            Ok(i) => starts[i].1,
            Err(i) => starts[i.saturating_sub(1)].1,
        }
    };
    let mut out = Vec::new();
    let mut at = 0usize;
    for r in runs {
        let (s, e) = (byte(r.start), byte(r.end));
        if s < at || e <= s {
            continue;
        }
        if s > at {
            out.push((at, s, base));
        }
        out.push((s, e, &r.style));
        at = e;
    }
    if at < text.len() || out.is_empty() {
        out.push((at, text.len(), base));
    }
    out
}

fn style_at<'a>(
    segs: &[(usize, usize, &'a TextStyle)],
    byte: usize,
    base: &'a TextStyle,
) -> &'a TextStyle {
    segs.iter()
        .find(|(s, e, _)| *s <= byte && byte < *e)
        .map_or(base, |x| x.2)
}

struct Shaper<'a, 'b> {
    faces: &'b mut Faces<'a>,
    warnings: Vec<String>,
}

impl Shaper<'_, '_> {
    fn resolve(&mut self, st: &TextStyle) -> EngineResult<(usize, bool, bool)> {
        let (i, sb, si, exact) = self
            .faces
            .reg
            .select(&st.font_family, st.bold, st.italic)
            .ok_or(EngineError::InvalidParameter(
                "no fonts are available".into(),
            ))?;
        if !exact {
            let w = format!(
                "Font “{}” is not available; using “{}”.",
                st.font_family, self.faces.reg.faces[i].family
            );
            if !self.warnings.contains(&w) {
                self.warnings.push(w);
            }
        }
        Ok((i, sb, si))
    }

    /// Ascent, descent and leading of a style's font.
    fn line_metrics(&mut self, st: &TextStyle) -> EngineResult<(f32, f32, f32)> {
        let (i, _, _) = self.resolve(st)?;
        let face = self.faces.get(i)?;
        let s = st.font_size / face.units_per_em() as f32 * st.vertical_scale;
        Ok((
            face.ascender() as f32 * s,
            -(face.descender() as f32) * s,
            st.font_size * st.line_height,
        ))
    }

    /// Shapes `text` (one style) and appends its glyphs.
    fn shape(&mut self, out: &mut Vec<Glyph>, text: &str, st: &TextStyle) -> EngineResult<()> {
        if text.is_empty() {
            return Ok(());
        }
        let (fi, synth_bold, synth_italic) = self.resolve(st)?;
        let face = self.faces.get(fi)?;
        let mut feats: Vec<rustybuzz::Feature> = Vec::new();
        let mut set = |tag: &[u8; 4], on: bool| {
            feats.push(rustybuzz::Feature::new(
                rustybuzz::ttf_parser::Tag::from_bytes(tag),
                on as u32,
                ..,
            ));
        };
        let f = &st.features;
        set(b"kern", st.kerning == TextKerning::Metrics);
        set(b"liga", f.ligatures);
        set(b"clig", f.ligatures);
        set(b"calt", f.contextual);
        for (tag, on) in [
            (b"dlig", f.discretionary),
            (b"swsh", f.swash),
            (b"salt", f.stylistic),
            (b"titl", f.titling),
            (b"ordn", f.ordinals),
            (b"frac", f.fractions),
            (b"onum", f.oldstyle),
            (b"tnum", f.tabular),
        ] {
            if on {
                set(tag, true);
            }
        }
        for n in 0..20 {
            if f.stylistic_sets & (1 << n) != 0 {
                let tag = format!("ss{:02}", n + 1);
                let b = tag.as_bytes();
                set(&[b[0], b[1], b[2], b[3]], true);
            }
        }
        // Small caps and scripts: the font's own glyphs, or synthesized.
        let mut size = st.font_size;
        let mut rise = st.baseline_shift;
        // Superscript and subscript are synthesized (Photoshop's faux
        // scripts): the fonts' `sups`/`subs` glyphs often cover digits only.
        if st.position != TextPosition::Normal {
            let shift = SYNTH_SCRIPT_SHIFT * st.font_size;
            rise += if st.position == TextPosition::Superscript {
                shift
            } else {
                -shift
            };
            size *= SYNTH_SCRIPT_SIZE;
        }
        let mut pieces: Vec<(String, f32)> = Vec::new();
        match st.caps {
            TextCaps::Normal => pieces.push((text.to_string(), 1.0)),
            TextCaps::All => pieces.push((text.to_uppercase(), 1.0)),
            TextCaps::Small if has_feature(face, b"smcp") => {
                set(b"smcp", true);
                pieces.push((text.to_string(), 1.0));
            }
            TextCaps::Small => {
                // Lowercase letters become smaller capitals.
                let mut cur = String::new();
                let mut lower = false;
                for c in text.chars() {
                    if c.is_lowercase() != lower && !cur.is_empty() {
                        let s = std::mem::take(&mut cur);
                        pieces.push(if lower {
                            (s.to_uppercase(), SYNTH_SMALL_CAPS)
                        } else {
                            (s, 1.0)
                        });
                    }
                    lower = c.is_lowercase();
                    cur.push(c);
                }
                if !cur.is_empty() {
                    pieces.push(if lower {
                        (cur.to_uppercase(), SYNTH_SMALL_CAPS)
                    } else {
                        (cur, 1.0)
                    });
                }
            }
        }
        let upem = face.units_per_em() as f32;
        let spacing = st.letter_spacing + st.tracking / 1000.0 * st.font_size;
        let leading = st.font_size * st.line_height;
        let line_scale = st.font_size / upem * st.vertical_scale;
        for (piece, k) in pieces {
            let size = size * k;
            let scale = size / upem;
            let (sx, sy) = (scale * st.horizontal_scale, scale * st.vertical_scale);
            let mut buf = rustybuzz::UnicodeBuffer::new();
            buf.push_str(&piece);
            buf.guess_segment_properties();
            let shaped = rustybuzz::shape(face, &feats, buf);
            for (i, p) in shaped.glyph_infos().iter().zip(shaped.glyph_positions()) {
                let space = piece[i.cluster as usize..]
                    .chars()
                    .next()
                    .is_some_and(char::is_whitespace);
                out.push(Glyph {
                    face: fi,
                    id: i.glyph_id as u16,
                    advance: p.x_advance as f32 * sx + spacing,
                    x_offset: p.x_offset as f32 * sx,
                    y_offset: p.y_offset as f32 * sy,
                    sx,
                    sy,
                    rise,
                    skew: if synth_italic { SYNTH_ITALIC } else { 0.0 },
                    bold: if synth_bold { size * SYNTH_BOLD } else { 0.0 },
                    color: st.color,
                    underline: st.underline,
                    strike: st.strikethrough,
                    space,
                    size,
                    leading,
                    // Line spacing ignores baseline shift and script or
                    // small-caps reduction, as in Photoshop.
                    ascent: face.ascender() as f32 * line_scale,
                    descent: -(face.descender() as f32) * line_scale,
                });
            }
        }
        Ok(())
    }
}

/// Greedy line breaking at whitespace; the first line of a paragraph can
/// have its own width.
fn break_lines(glyphs: Vec<Glyph>, first_w: Option<f32>, rest_w: Option<f32>) -> Vec<Vec<Glyph>> {
    let mut lines = Vec::new();
    let mut line: Vec<Glyph> = Vec::new();
    let mut width = 0f32;
    let mut last_break: Option<usize> = None;
    for g in glyphs {
        let maxw = if lines.is_empty() { first_w } else { rest_w };
        if let Some(maxw) = maxw
            && width + g.advance > maxw
            && !g.space
            && !line.is_empty()
        {
            match last_break {
                Some(b) => {
                    let rest = line.split_off(b + 1);
                    lines.push(std::mem::take(&mut line));
                    line = rest;
                    width = line.iter().map(|g| g.advance).sum();
                }
                None => {
                    lines.push(std::mem::take(&mut line));
                    width = 0.0;
                }
            }
            last_break = None;
        }
        if g.space {
            last_break = Some(line.len());
        }
        width += g.advance;
        line.push(g);
    }
    lines.push(line);
    lines
}

/// Width without trailing spaces.
fn visible_width(l: &[Glyph]) -> f32 {
    let n = l.iter().rposition(|g| !g.space).map_or(0, |i| i + 1);
    l[..n].iter().map(|g| g.advance).sum()
}

/// Maps font units of a glyph to document space: `x = a·fx + c·fy + e`,
/// `y = b·fx + d·fy + f`.
type Affine = [f32; 6];

struct Sink<'a> {
    pb: &'a mut PathBuilder,
    m: Affine,
    warp: Option<&'a dyn Fn(f32, f32) -> (f32, f32)>,
    /// Last point, before the warp.
    last: (f32, f32),
}

impl Sink<'_> {
    fn map(&self, fx: f32, fy: f32) -> (f32, f32) {
        let m = &self.m;
        (m[0] * fx + m[2] * fy + m[4], m[1] * fx + m[3] * fy + m[5])
    }

    fn warped(&self, p: (f32, f32)) -> (f32, f32) {
        match self.warp {
            Some(w) => w(p.0, p.1),
            None => p,
        }
    }

    /// Steps for a curve through these points (warp only).
    fn steps(pts: &[(f32, f32)]) -> usize {
        let len: f32 = pts
            .windows(2)
            .map(|w| (w[1].0 - w[0].0).hypot(w[1].1 - w[0].1))
            .sum();
        ((len / 2.0).ceil() as usize).clamp(1, 64)
    }

    fn line(&mut self, p: (f32, f32)) {
        if self.warp.is_some() {
            let a = self.last;
            let n = Self::steps(&[a, p]);
            for i in 1..=n {
                let t = i as f32 / n as f32;
                let q = self.warped((a.0 + (p.0 - a.0) * t, a.1 + (p.1 - a.1) * t));
                self.pb.line_to(q.0, q.1);
            }
        } else {
            self.pb.line_to(p.0, p.1);
        }
        self.last = p;
    }
}

impl rustybuzz::ttf_parser::OutlineBuilder for Sink<'_> {
    fn move_to(&mut self, x: f32, y: f32) {
        let p = self.map(x, y);
        let q = self.warped(p);
        self.pb.move_to(q.0, q.1);
        self.last = p;
    }
    fn line_to(&mut self, x: f32, y: f32) {
        let p = self.map(x, y);
        self.line(p);
    }
    fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
        let (c, p) = (self.map(x1, y1), self.map(x, y));
        if self.warp.is_none() {
            self.pb.quad_to(c.0, c.1, p.0, p.1);
            self.last = p;
            return;
        }
        let a = self.last;
        let n = Self::steps(&[a, c, p]);
        for i in 1..=n {
            let t = i as f32 / n as f32;
            let u = 1.0 - t;
            let q = (
                u * u * a.0 + 2.0 * u * t * c.0 + t * t * p.0,
                u * u * a.1 + 2.0 * u * t * c.1 + t * t * p.1,
            );
            let w = self.warped(q);
            self.pb.line_to(w.0, w.1);
        }
        self.last = p;
    }
    fn curve_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
        let (c1, c2, p) = (self.map(x1, y1), self.map(x2, y2), self.map(x, y));
        if self.warp.is_none() {
            self.pb.cubic_to(c1.0, c1.1, c2.0, c2.1, p.0, p.1);
            self.last = p;
            return;
        }
        let a = self.last;
        let n = Self::steps(&[a, c1, c2, p]);
        for i in 1..=n {
            let t = i as f32 / n as f32;
            let u = 1.0 - t;
            let (b0, b1, b2, b3) = (u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t);
            let q = (
                b0 * a.0 + b1 * c1.0 + b2 * c2.0 + b3 * p.0,
                b0 * a.1 + b1 * c1.1 + b2 * c2.1 + b3 * p.1,
            );
            let w = self.warped(q);
            self.pb.line_to(w.0, w.1);
        }
        self.last = p;
    }
    fn close(&mut self) {
        self.pb.close();
    }
}

/// A polyline along a type path, with cumulative lengths.
struct Track {
    pts: Vec<(f32, f32)>,
    acc: Vec<f32>,
    closed: bool,
}

impl Track {
    fn new(path: &TextPath) -> Option<Track> {
        let mut pts: Vec<(f32, f32)> = Vec::new();
        let mut closed = false;
        let mut cur = (0.0f32, 0.0f32);
        let push = |pts: &mut Vec<(f32, f32)>, p: (f32, f32)| {
            if pts.last() != Some(&p) && pts.len() < MAX_PATH_POINTS {
                pts.push(p);
            }
        };
        for cmd in &path.path.commands {
            match *cmd {
                PathCmd::MoveTo { x, y } => {
                    if !pts.is_empty() {
                        break;
                    }
                    cur = (x, y);
                    push(&mut pts, cur);
                }
                PathCmd::LineTo { x, y } => {
                    cur = (x, y);
                    push(&mut pts, cur);
                }
                PathCmd::QuadTo { x1, y1, x, y } => {
                    let len = (x1 - cur.0).hypot(y1 - cur.1) + (x - x1).hypot(y - y1);
                    let n = ((len / 2.0).ceil() as usize).clamp(1, 256);
                    for i in 1..=n {
                        let t = i as f32 / n as f32;
                        let u = 1.0 - t;
                        push(
                            &mut pts,
                            (
                                u * u * cur.0 + 2.0 * u * t * x1 + t * t * x,
                                u * u * cur.1 + 2.0 * u * t * y1 + t * t * y,
                            ),
                        );
                    }
                    cur = (x, y);
                }
                PathCmd::CubicTo {
                    x1,
                    y1,
                    x2,
                    y2,
                    x,
                    y,
                } => {
                    let len = (x1 - cur.0).hypot(y1 - cur.1)
                        + (x2 - x1).hypot(y2 - y1)
                        + (x - x2).hypot(y - y2);
                    let n = ((len / 2.0).ceil() as usize).clamp(1, 256);
                    for i in 1..=n {
                        let t = i as f32 / n as f32;
                        let u = 1.0 - t;
                        let (b0, b1, b2, b3) =
                            (u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t);
                        push(
                            &mut pts,
                            (
                                b0 * cur.0 + b1 * x1 + b2 * x2 + b3 * x,
                                b0 * cur.1 + b1 * y1 + b2 * y2 + b3 * y,
                            ),
                        );
                    }
                    cur = (x, y);
                }
                PathCmd::Close => {
                    closed = true;
                    break;
                }
            }
        }
        if closed && let Some(&p0) = pts.first() {
            push(&mut pts, p0);
        }
        if path.flip {
            pts.reverse();
        }
        if pts.len() < 2 {
            return None;
        }
        let mut acc = vec![0.0f32];
        for w in pts.windows(2) {
            let l = acc[acc.len() - 1] + (w[1].0 - w[0].0).hypot(w[1].1 - w[0].1);
            acc.push(l);
        }
        let total = acc[acc.len() - 1];
        (total > 0.0).then_some(Track { pts, acc, closed })
    }

    fn length(&self) -> f32 {
        self.acc[self.acc.len() - 1]
    }

    /// Point and unit tangent at arc length `s` (`None` past an open path's ends).
    fn at(&self, s: f32) -> Option<((f32, f32), (f32, f32))> {
        let l = self.length();
        let s = if self.closed {
            s.rem_euclid(l)
        } else if (0.0..=l).contains(&s) {
            s
        } else {
            return None;
        };
        let i = match self.acc.binary_search_by(|v| v.total_cmp(&s)) {
            Ok(i) => i.min(self.pts.len() - 2),
            Err(i) => i.saturating_sub(1).min(self.pts.len() - 2),
        };
        let (a, b) = (self.pts[i], self.pts[i + 1]);
        let seg = (self.acc[i + 1] - self.acc[i]).max(1e-6);
        let t = ((s - self.acc[i]) / seg).clamp(0.0, 1.0);
        let tan = ((b.0 - a.0) / seg, (b.1 - a.1) / seg);
        Some(((a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t), tan))
    }
}

/// Glyph outlines of a laid-out layer, grouped by paint.
struct Painted {
    /// (color, faux bold stroke width, outlines)
    groups: Vec<(engine_core::pixel::Rgba, f32, PathBuilder)>,
    /// Each glyph's contours, and each underline or strikethrough bar,
    /// for Create Work Path.
    shapes: Vec<tiny_skia::Path>,
    faux_bold: bool,
    metrics: TextMetrics,
    warnings: Vec<String>,
}

impl Painted {
    fn add(&mut self, color: engine_core::pixel::Rgba, bold: f32, path: tiny_skia::Path) {
        let i = match self
            .groups
            .iter()
            .position(|(c, b, _)| *c == color && (*b - bold).abs() < 1e-6)
        {
            Some(i) => i,
            None => {
                self.groups.push((color, bold, PathBuilder::new()));
                self.groups.len() - 1
            }
        };
        self.groups[i].2.push_path(&path);
        self.faux_bold |= bold > 0.0;
        self.shapes.push(path);
    }
}

fn line_extent(line: &Line) -> (f32, f32, f32) {
    if line.glyphs.is_empty() {
        return line.empty;
    }
    line.glyphs
        .iter()
        .fold((0.0f32, 0.0f32, 0.0f32), |(a, d, l), g| {
            (a.max(g.ascent), d.max(g.descent), l.max(g.leading))
        })
}

fn emit_glyph(
    faces: &mut Faces,
    painted: &mut Painted,
    g: &Glyph,
    m: Affine,
    warp: Option<&dyn Fn(f32, f32) -> (f32, f32)>,
) -> EngineResult<()> {
    let face = faces.get(g.face)?;
    let mut pb = PathBuilder::new();
    let mut sink = Sink {
        pb: &mut pb,
        m,
        warp,
        last: (0.0, 0.0),
    };
    face.outline_glyph(rustybuzz::ttf_parser::GlyphId(g.id), &mut sink);
    if let Some(path) = pb.finish() {
        painted.add(g.color, g.bold, path);
    }
    Ok(())
}

/// Type on a path: glyphs follow the track, rotated to its direction,
/// their baseline on the path. Glyphs past an open path's ends are hidden.
fn place_on_path(
    t: &TextContent,
    lines: &[Line],
    track: &Track,
    faces: &mut Faces,
    painted: &mut Painted,
) -> EngineResult<()> {
    let glyphs: Vec<&Glyph> = lines.iter().flat_map(|l| l.glyphs.iter()).collect();
    let w: f32 = glyphs.iter().map(|g| g.advance).sum();
    let l = track.length();
    let align = lines.first().map_or(t.style.align, |l| l.para.align);
    let offset = t.path.as_ref().map_or(0.0, |p| p.offset);
    let start = offset
        + match align {
            TextAlign::Center | TextAlign::JustifyCenter => (l - w) / 2.0,
            TextAlign::Right | TextAlign::JustifyRight => l - w,
            _ => 0.0,
        };
    let mut pen = 0.0;
    for g in glyphs {
        if let Some((p, tan)) = track.at(start + pen + g.advance / 2.0) {
            // Up from the baseline, for a path running left to right.
            let n = (tan.1, -tan.0);
            let (ox, oy) = (g.x_offset - g.advance / 2.0, g.rise + g.y_offset);
            let m: Affine = [
                tan.0 * g.sx,
                tan.1 * g.sx,
                tan.0 * g.sy * g.skew + n.0 * g.sy,
                tan.1 * g.sy * g.skew + n.1 * g.sy,
                p.0 + tan.0 * ox + n.0 * oy,
                p.1 + tan.1 * ox + n.1 * oy,
            ];
            emit_glyph(faces, painted, g, m, None)?;
        }
        pen += g.advance;
    }
    let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
    for p in &track.pts {
        x0 = x0.min(p.0);
        y0 = y0.min(p.1);
        x1 = x1.max(p.0);
        y1 = y1.max(p.1);
    }
    painted.metrics.bounds = [x0, y0, x1 - x0, y1 - y0];
    painted.metrics.lines = 1;
    Ok(())
}

fn validate(t: &TextContent) -> EngineResult<()> {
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
    Ok(())
}

/// Lays out a text layer and builds its glyph outlines.
fn lay_out(t: &TextContent, fonts: &FontRegistry) -> EngineResult<Painted> {
    validate(t)?;
    let base = &t.style;
    let mut faces = Faces::new(fonts);
    let mut shaper = Shaper {
        faces: &mut faces,
        warnings: Vec::new(),
    };
    let (base_face, _, _) = shaper.resolve(base)?;
    // Type on a path is one line: line breaks become spaces (same UTF-16
    // length, so the runs keep their places).
    let on_path = t.path.as_ref().and_then(Track::new);
    let text: std::borrow::Cow<str> = if on_path.is_some() {
        t.text.replace(['\n', '\r'], " ").into()
    } else {
        t.text.as_str().into()
    };
    let segs = segments(&text, &t.runs, base);
    let box_w = t
        .box_width
        .filter(|w| w.is_finite() && *w > 0.0 && on_path.is_none());
    let mut lines: Vec<Line> = Vec::new();
    let mut pstart = 0usize;
    for (index, para) in text.split('\n').enumerate() {
        let pend = pstart + para.len();
        let body = para.strip_suffix('\r').map_or(pend, |p| pstart + p.len());
        let pst = style_at(&segs, pstart, base);
        let p = Para::of(pst);
        let mut glyphs = Vec::new();
        for (s, e, st) in &segs {
            let (a, b) = ((*s).max(pstart), (*e).min(body));
            if a < b {
                shaper.shape(&mut glyphs, &text[a..b], st)?;
            }
        }
        let empty = shaper.line_metrics(pst)?;
        let inner = box_w.map(|w| (w - p.indent_left - p.indent_right).max(1.0));
        let broken = break_lines(glyphs, inner.map(|w| (w - p.indent_first).max(1.0)), inner);
        let n = broken.len();
        for (i, g) in broken.into_iter().enumerate() {
            lines.push(Line {
                glyphs: g,
                para: p,
                first: i == 0,
                last: i + 1 == n,
                index,
                empty,
            });
        }
        pstart = pend + 1;
    }
    let warnings = std::mem::take(&mut shaper.warnings);
    let mut painted = Painted {
        groups: Vec::new(),
        shapes: Vec::new(),
        faux_bold: false,
        warnings: Vec::new(),
        metrics: TextMetrics {
            font_family: fonts.faces[base_face].family.clone(),
            font_style: fonts.faces[base_face].style.clone(),
            ..Default::default()
        },
    };
    painted.warnings = warnings;
    if let Some(track) = &on_path {
        place_on_path(t, &lines, track, &mut faces, &mut painted)?;
        return Ok(painted);
    }
    // Vertical positions.
    let mut baselines = Vec::with_capacity(lines.len());
    let mut prev: Option<(f32, usize, f32)> = None; // baseline, paragraph, its space after
    for line in &lines {
        let (asc, _, lead) = line_extent(line);
        let b = match prev {
            None => t.origin.1 + asc,
            Some((pb, pi, after)) => {
                let gap = if pi != line.index {
                    after + line.para.space_before
                } else {
                    0.0
                };
                pb + lead + gap
            }
        };
        baselines.push(b);
        prev = Some((b, line.index, line.para.space_after));
    }
    // Overset: lines below the box are hidden.
    let mut shown = lines.len();
    if let Some(h) = t
        .box_height
        .filter(|h| h.is_finite() && *h > 0.0 && box_w.is_some())
    {
        let bottom = t.origin.1 + h + 0.5;
        shown = lines
            .iter()
            .zip(&baselines)
            .position(|(l, b)| b + line_extent(l).1 > bottom)
            .unwrap_or(lines.len());
        painted.metrics.overset = shown < lines.len();
    }
    let widths: Vec<f32> = lines.iter().map(|l| visible_width(&l.glyphs)).collect();
    let block_w = box_w.unwrap_or_else(|| {
        lines
            .iter()
            .zip(&widths)
            .map(|(l, w)| {
                w + l.para.indent_left
                    + l.para.indent_right
                    + if l.first { l.para.indent_first } else { 0.0 }
            })
            .fold(0.0, f32::max)
    });
    let height = match (
        t.box_height
            .filter(|h| h.is_finite() && *h > 0.0 && box_w.is_some()),
        shown,
    ) {
        (Some(h), _) => h,
        (None, 0) => 0.0,
        (None, n) => baselines[n - 1] + line_extent(&lines[n - 1]).1 - t.origin.1,
    };
    painted.metrics.bounds = [t.origin.0, t.origin.1, block_w, height];
    painted.metrics.lines = shown;
    // Horizontal positions, then outlines.
    let warp_box = painted.metrics.bounds;
    let warp = t.warp.filter(|w| {
        w.bend != 0.0 || w.horizontal_distortion != 0.0 || w.vertical_distortion != 0.0
    });
    let warp_fn = warp.map(|w| move |x: f32, y: f32| warp::warp_point(&w, warp_box, x, y));
    let warp_ref: Option<&dyn Fn(f32, f32) -> (f32, f32)> = warp_fn
        .as_ref()
        .map(|f| f as &dyn Fn(f32, f32) -> (f32, f32));
    for (li, line) in lines.iter().enumerate().take(shown) {
        let p = &line.para;
        let indent = p.indent_left + if line.first { p.indent_first } else { 0.0 };
        let avail = (block_w - indent - p.indent_right).max(0.0);
        let w = widths[li];
        let justify_last = match p.align {
            TextAlign::JustifyAll => Some(TextAlign::JustifyAll),
            TextAlign::JustifyLeft => Some(TextAlign::Left),
            TextAlign::JustifyCenter => Some(TextAlign::Center),
            TextAlign::JustifyRight => Some(TextAlign::Right),
            _ => None,
        };
        let align = match (justify_last, box_w.is_some()) {
            // Point text has no width to justify to.
            (Some(a), false) => {
                if a == TextAlign::JustifyAll {
                    TextAlign::Left
                } else {
                    a
                }
            }
            (Some(a), true) if line.last => a,
            (Some(_), true) => TextAlign::JustifyAll,
            (None, _) => p.align,
        };
        let visible = line
            .glyphs
            .iter()
            .rposition(|g| !g.space)
            .map_or(0, |i| i + 1);
        let spaces = line.glyphs[..visible].iter().filter(|g| g.space).count();
        let (shift, extra) = match align {
            TextAlign::Center => ((avail - w) / 2.0, 0.0),
            TextAlign::Right => (avail - w, 0.0),
            TextAlign::JustifyAll if spaces > 0 && avail > w => (0.0, (avail - w) / spaces as f32),
            _ => (0.0, 0.0),
        };
        let baseline = baselines[li];
        let mut x = t.origin.0 + indent + shift;
        let mut deco: Vec<(bool, f32, f32, &Glyph)> = Vec::new();
        for (gi, g) in line.glyphs.iter().enumerate() {
            let m: Affine = [
                g.sx,
                0.0,
                g.sy * g.skew,
                -g.sy,
                x + g.x_offset,
                baseline - g.rise - g.y_offset,
            ];
            emit_glyph(&mut faces, &mut painted, g, m, warp_ref)?;
            let adv = g.advance + if g.space && gi < visible { extra } else { 0.0 };
            if gi < visible {
                for (on, strike) in [(g.underline, false), (g.strike, true)] {
                    if !on {
                        continue;
                    }
                    match deco.iter_mut().rev().find(|d| d.0 == strike) {
                        Some(d) if (d.2 - x).abs() < 0.01 && d.3.color == g.color => d.2 = x + adv,
                        _ => deco.push((strike, x, x + adv, g)),
                    }
                }
            }
            x += adv;
        }
        for (strike, x0, x1, g) in deco {
            let face = faces.get(g.face)?;
            let s = g.size / face.units_per_em() as f32;
            let metric = if strike {
                face.strikeout_metrics()
            } else {
                face.underline_metrics()
            };
            let (pos, thick) = match metric {
                Some(m) if m.thickness > 0 => (m.position as f32 * s, m.thickness as f32 * s),
                _ if strike => (0.3 * g.size, 0.05 * g.size),
                _ => (-0.1 * g.size, 0.05 * g.size),
            };
            let y = baseline - g.rise - pos;
            let (top, bot) = (y - thick / 2.0, y + thick / 2.0);
            let mut pb = PathBuilder::new();
            let mut sink = Sink {
                pb: &mut pb,
                m: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
                warp: warp_ref,
                last: (0.0, 0.0),
            };
            use rustybuzz::ttf_parser::OutlineBuilder;
            sink.move_to(x0, top);
            sink.line_to(x1, top);
            sink.line_to(x1, bot);
            sink.line_to(x0, bot);
            sink.close();
            if let Some(path) = pb.finish() {
                painted.add(g.color, 0.0, path);
            }
        }
    }
    Ok(painted)
}

/// Lays out and rasterizes a text layer.
pub fn render_text(
    t: &TextContent,
    fonts: &FontRegistry,
    depth: BitDepth,
    clip: IRect,
) -> EngineResult<RenderedText> {
    let p = lay_out(t, fonts)?;
    let paths: Vec<(engine_core::pixel::Rgba, f32, tiny_skia::Path)> = p
        .groups
        .into_iter()
        .filter_map(|(c, b, pb)| pb.finish().map(|path| (c, b, path)))
        .collect();
    let strokes: Vec<Option<tiny_skia::Path>> = paths
        .iter()
        .map(|(_, bold, path)| {
            (*bold > 0.0)
                .then(|| {
                    let s = tiny_skia::Stroke {
                        width: *bold,
                        line_join: tiny_skia::LineJoin::Round,
                        ..Default::default()
                    };
                    path.stroke(&s, 1.0)
                })
                .flatten()
        })
        .collect();
    let mut passes = Vec::new();
    for ((color, _, path), stroke) in paths.iter().zip(&strokes) {
        passes.push(engine_vector::PaintPass {
            path,
            rule: tiny_skia::FillRule::Winding,
            color: *color,
        });
        if let Some(s) = stroke {
            passes.push(engine_vector::PaintPass {
                path: s,
                rule: tiny_skia::FillRule::Winding,
                color: *color,
            });
        }
    }
    let content = if passes.is_empty() {
        RasterContent::new(depth)
    } else {
        engine_vector::rasterize(&passes, depth, clip)?
    };
    Ok(RenderedText {
        content,
        metrics: p.metrics,
        warnings: p.warnings,
    })
}

/// The layer's glyph outlines (and underline bars) as a path: one
/// component per glyph, its contours merged (filled even-odd). Faux bold
/// is not part of the outlines; a warning says so.
pub fn text_outlines(
    t: &TextContent,
    fonts: &FontRegistry,
) -> EngineResult<(VectorPath, Vec<String>)> {
    let p = lay_out(t, fonts)?;
    let mut warnings = p.warnings;
    if p.faux_bold {
        warnings.push("Faux bold is not part of the outlines.".into());
    }
    let mut commands = Vec::new();
    let mut ops = Vec::new();
    for shape in &p.shapes {
        let mut first = true;
        for seg in shape.segments() {
            use tiny_skia::PathSegment as S;
            commands.push(match seg {
                S::MoveTo(a) => {
                    ops.push(if first {
                        PathOp::Combine
                    } else {
                        PathOp::Merge
                    });
                    first = false;
                    PathCmd::MoveTo { x: a.x, y: a.y }
                }
                S::LineTo(a) => PathCmd::LineTo { x: a.x, y: a.y },
                S::QuadTo(c, a) => PathCmd::QuadTo {
                    x1: c.x,
                    y1: c.y,
                    x: a.x,
                    y: a.y,
                },
                S::CubicTo(c1, c2, a) => PathCmd::CubicTo {
                    x1: c1.x,
                    y1: c1.y,
                    x2: c2.x,
                    y2: c2.y,
                    x: a.x,
                    y: a.y,
                },
                S::Close => PathCmd::Close,
            });
        }
    }
    Ok((VectorPath { commands, ops }, warnings))
}

/// The layout box of a text layer (x, y, w, h), its line count and
/// whether lines are hidden below a paragraph box.
pub fn text_metrics(t: &TextContent, fonts: &FontRegistry) -> EngineResult<TextMetrics> {
    Ok(lay_out(t, fonts)?.metrics)
}

#[cfg(test)]
mod tests {
    use super::*;
    use engine_core::pixel::Rgba;
    use engine_document::layer::{TextWarp, WarpStyle};

    /// The Roboto bundled with the web app (Apache-2.0).
    fn fonts() -> FontRegistry {
        let mut reg = FontRegistry::new();
        for f in ["Roboto-Regular", "Roboto-Bold"] {
            let path = format!(
                "{}/../../apps/web/public/fonts/{f}.ttf",
                env!("CARGO_MANIFEST_DIR")
            );
            reg.register(std::fs::read(path).expect("bundled font"))
                .expect("register");
        }
        reg
    }

    fn content(text: &str, box_width: Option<f32>) -> TextContent {
        TextContent {
            style: TextStyle::new("Roboto", 32.0),
            text: text.into(),
            origin: (10.0, 10.0),
            box_width,
            box_height: None,
            runs: Vec::new(),
            path: None,
            warp: None,
            cache: RasterContent::new(BitDepth::U8),
            cache_valid: false,
            layout: None,
        }
    }

    fn render(c: &TextContent, reg: &FontRegistry) -> RenderedText {
        render_text(c, reg, BitDepth::U8, IRect::new(0, 0, 1200, 800)).expect("render")
    }

    fn bounds(c: &TextContent, reg: &FontRegistry) -> IRect {
        let r = render(c, reg);
        r.content
            .pixels
            .content_bounds()
            .translate(r.content.offset.0, r.content.offset.1)
    }

    fn glyphs(c: &TextContent, reg: &FontRegistry) -> usize {
        let (p, _) = text_outlines(c, reg).expect("outlines");
        p.ops.iter().filter(|o| **o == PathOp::Combine).count()
    }

    #[test]
    fn renders_wraps_and_falls_back() {
        let reg = fonts();
        let c = content("Hello world", None);
        let r = render(&c, &reg);
        assert!(r.warnings.is_empty(), "{:?}", r.warnings);
        assert_eq!(r.metrics.lines, 1);
        let b = bounds(&c, &reg);
        assert!(b.w > 100 && b.h > 15 && b.x >= 10, "{b:?}");
        let r2 = render(&content("Hello world", Some(100.0)), &reg);
        assert_eq!(r2.metrics.lines, 2);
        let mut c3 = c.clone();
        c3.style.font_family = "Nonexistent Sans".into();
        c3.style.bold = true;
        assert_eq!(render(&c3, &reg).warnings.len(), 1);
    }

    #[test]
    fn runs_style_ranges_by_utf16_offsets() {
        let reg = fonts();
        // "a😀bc": the emoji is two UTF-16 units; the run covers "bc".
        let mut c = content("a\u{1F600}bc", None);
        let mut red = c.style.clone();
        red.color = Rgba {
            r: 1.0,
            g: 0.0,
            b: 0.0,
            a: 1.0,
        };
        red.font_size = 64.0;
        c.runs = vec![TextRun {
            start: 3,
            end: 5,
            style: red,
        }];
        let r = render(&c, &reg);
        let b = r.content.pixels.content_bounds();
        let mut reds = 0;
        let mut blacks = 0;
        for y in b.y..b.bottom() {
            for x in b.x..b.right() {
                let p = r.content.pixels.pixel(x, y);
                if p.a > 0.9 {
                    if p.r > 0.9 {
                        reds += 1
                    } else if p.r < 0.1 {
                        blacks += 1
                    }
                }
            }
        }
        assert!(reds > 200 && blacks > 50, "{reds} red, {blacks} black");
        // The larger run makes the line taller.
        assert!(bounds(&c, &reg).h > bounds(&content("a\u{1F600}bc", None), &reg).h);
    }

    #[test]
    fn paragraphs_indent_space_justify_and_overset() {
        let reg = fonts();
        let text = "The quick brown fox jumps over the lazy dog again and again\nSecond";
        let mut c = content(text, Some(300.0));
        c.style.align = TextAlign::JustifyLeft;
        let r = render(&c, &reg);
        assert!(r.metrics.lines >= 3);
        // A justified line reaches the box's right edge.
        let mut first = c.clone();
        first.box_height = Some(40.0);
        let b = bounds(&first, &reg);
        assert!((b.right() - 310).abs() <= 3, "{b:?}");
        assert!(render(&first, &reg).metrics.overset);
        // The second paragraph's settings come from its first character.
        let mut para = c.style.clone();
        para.indent_left = 80.0;
        para.space_before = 30.0;
        let start = text.find('\n').expect("two paragraphs") as u32 + 1;
        let mut c2 = content(text, Some(300.0));
        let plain = render(&c2, &reg).metrics.bounds[3];
        c2.runs = vec![TextRun {
            start,
            end: start + 6,
            style: para,
        }];
        let r2 = render(&c2, &reg);
        assert!((r2.metrics.bounds[3] - plain - 30.0).abs() < 0.01);
        let last = r2.content.pixels.content_bounds();
        // The indented last line starts past the indent.
        let row = last.bottom() - 3;
        let left = (last.x..last.right()).find(|x| r2.content.pixels.pixel(*x, row).a > 0.5);
        assert!(left.is_some_and(|x| x >= 90), "{left:?}");
    }

    #[test]
    fn features_caps_and_scripts() {
        let reg = fonts();
        let mut c = content("office", None);
        let liga = glyphs(&c, &reg);
        c.style.features.ligatures = false;
        let face = rustybuzz::Face::from_slice(&reg.faces[0].data, 0).expect("face");
        if has_feature(&face, b"liga") {
            assert!(glyphs(&c, &reg) > liga, "ligatures change the glyph count");
        }
        // All caps shapes the uppercase text.
        let mut caps = content("abc", None);
        caps.style.caps = TextCaps::All;
        let upper = content("ABC", None);
        assert_eq!(bounds(&caps, &reg), bounds(&upper, &reg));
        // Small caps are shorter than capitals.
        caps.style.caps = TextCaps::Small;
        assert!(bounds(&caps, &reg).h < bounds(&upper, &reg).h);
        // Superscript is raised; subscript lowered.
        let mut sup = content("x", None);
        let base = bounds(&sup, &reg);
        sup.style.position = TextPosition::Superscript;
        let b = bounds(&sup, &reg);
        assert!(b.y < base.y && b.h < base.h, "{b:?} vs {base:?}");
        sup.style.position = TextPosition::Subscript;
        assert!(bounds(&sup, &reg).bottom() > base.bottom());
        // Underline adds a bar below the baseline; scales stretch glyphs.
        let mut u = content("x", None);
        u.style.underline = true;
        assert!(bounds(&u, &reg).bottom() > base.bottom());
        let mut wide = content("x", None);
        wide.style.horizontal_scale = 2.0;
        assert!(bounds(&wide, &reg).w > base.w * 3 / 2);
    }

    #[test]
    fn type_on_a_path_and_warp() {
        let reg = fonts();
        let line = |flip: bool| TextPath {
            path: VectorPath::new(vec![
                PathCmd::MoveTo { x: 20.0, y: 200.0 },
                PathCmd::LineTo { x: 600.0, y: 200.0 },
            ]),
            offset: 10.0,
            flip,
        };
        let mut c = content("Along", None);
        c.path = Some(line(false));
        let b = bounds(&c, &reg);
        // Baseline on the line: only descenders go below it.
        assert!(b.bottom() <= 210 && b.y < 190 && b.x >= 28, "{b:?}");
        // Flipped: the other way along the line, below it.
        c.path = Some(line(true));
        let f = bounds(&c, &reg);
        assert!(f.y >= 190 && f.bottom() > 215 && f.right() <= 592, "{f:?}");
        // Text past an open path's end is hidden.
        c.path = Some(TextPath {
            offset: 560.0,
            ..line(false)
        });
        assert!(bounds(&c, &reg).right() <= 602);
        // Warp: zero bend changes nothing; an arc moves the ends down.
        let mut w = content("Warped text", None);
        let plain = bounds(&w, &reg);
        w.warp = Some(TextWarp {
            style: WarpStyle::Arc,
            vertical: false,
            bend: 0.0,
            horizontal_distortion: 0.0,
            vertical_distortion: 0.0,
        });
        assert_eq!(bounds(&w, &reg), plain);
        w.warp = Some(TextWarp {
            bend: 0.5,
            ..w.warp.expect("warp")
        });
        let arc = bounds(&w, &reg);
        assert!(arc.bottom() > plain.bottom() + 5, "{arc:?} vs {plain:?}");
    }

    #[test]
    fn outlines_have_one_component_per_glyph() {
        let reg = fonts();
        let c = content("Hi", None);
        let (p, warnings) = text_outlines(&c, &reg).expect("outlines");
        assert!(warnings.is_empty());
        // H has one contour; i has two (stem and dot), merged.
        assert_eq!(p.ops.iter().filter(|o| **o == PathOp::Combine).count(), 2);
        assert!(p.ops.contains(&PathOp::Merge));
        p.validate(1_000_000).expect("valid path");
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
