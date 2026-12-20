//! Photoshop `TySh` (Type Tool Object Setting) layer blocks: editable text
//! layer import and export, including the `EngineData` dictionary stream
//! (runs, fonts, character/paragraph formatting, point vs. box geometry) and
//! Warp Text descriptors.
//!
//! Input is treated as untrusted: every length, string, array and nesting
//! level is bounded so damaged files fall back cleanly to the layer's pixels.

use crate::common::Cur;
use crate::descriptor::{self, Descriptor, Value};
use engine_core::geom::IRect;
use engine_core::pixel::Rgba;
use engine_document::layer::{
    OpenTypeFeatures, RasterContent, TextAlign, TextCaps, TextContent, TextKerning, TextPosition,
    TextRun, TextStyle, TextWarp, WarpStyle,
};

const MAX_COS_DEPTH: usize = 48;
const MAX_COS_ITEMS: usize = 65_536;
/// Approximate ascender fraction used to map between Photoshop's baseline
/// anchor for point text and RasterVeil's top-left box anchor.
const POINT_BASELINE_RATIO: f32 = 0.8;

// ------------------------------------------------------------------ EngineData COS AST

#[derive(Clone, Debug, PartialEq)]
enum Cos {
    Dict(Vec<(String, Cos)>),
    Array(Vec<Cos>),
    String(String),
    Number(f64),
    Bool(bool),
    Name(String),
}

impl Cos {
    fn as_dict(&self) -> Option<&[(String, Cos)]> {
        match self {
            Cos::Dict(d) => Some(d),
            _ => None,
        }
    }

    fn get(&self, key: &str) -> Option<&Cos> {
        self.as_dict()?
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v)
    }

    fn as_array(&self) -> Option<&[Cos]> {
        match self {
            Cos::Array(a) => Some(a),
            _ => None,
        }
    }

    fn as_str(&self) -> Option<&str> {
        match self {
            Cos::String(s) | Cos::Name(s) => Some(s),
            _ => None,
        }
    }

    fn as_f64(&self) -> Option<f64> {
        match self {
            Cos::Number(n) if n.is_finite() => Some(*n),
            _ => None,
        }
    }

    fn as_i64(&self) -> Option<i64> {
        self.as_f64().map(|n| n.round() as i64)
    }

    fn as_bool(&self) -> Option<bool> {
        match self {
            Cos::Bool(b) => Some(*b),
            _ => None,
        }
    }
}

struct CosParser<'a> {
    b: &'a [u8],
    p: usize,
    items: usize,
}

impl<'a> CosParser<'a> {
    fn new(b: &'a [u8]) -> Self {
        Self { b, p: 0, items: 0 }
    }

    fn bump(&mut self) -> Option<()> {
        self.items += 1;
        (self.items <= MAX_COS_ITEMS).then_some(())
    }

    fn skip_ws(&mut self) {
        while self.p < self.b.len() {
            let c = self.b[self.p];
            if c.is_ascii_whitespace() || c == 0 {
                self.p += 1;
            } else if c == b'%' {
                while self.p < self.b.len() && self.b[self.p] != b'\n' && self.b[self.p] != b'\r' {
                    self.p += 1;
                }
            } else {
                break;
            }
        }
    }

    fn parse(&mut self, depth: usize) -> Option<Cos> {
        if depth > MAX_COS_DEPTH {
            return None;
        }
        self.bump()?;
        self.skip_ws();
        let &c = self.b.get(self.p)?;
        if c == b'<' && self.b.get(self.p + 1) == Some(&b'<') {
            self.p += 2;
            let mut entries = Vec::new();
            loop {
                self.skip_ws();
                if self.b.get(self.p..self.p + 2) == Some(b">>") {
                    self.p += 2;
                    break;
                }
                if self.p >= self.b.len() {
                    return None;
                }
                let key = self.parse_name()?;
                let val = self.parse(depth + 1)?;
                entries.push((key, val));
            }
            Some(Cos::Dict(entries))
        } else if c == b'[' {
            self.p += 1;
            let mut items = Vec::new();
            loop {
                self.skip_ws();
                if self.b.get(self.p) == Some(&b']') {
                    self.p += 1;
                    break;
                }
                if self.p >= self.b.len() {
                    return None;
                }
                items.push(self.parse(depth + 1)?);
            }
            Some(Cos::Array(items))
        } else if c == b'(' {
            Some(Cos::String(self.parse_string()?))
        } else if c == b'/' {
            Some(Cos::Name(self.parse_name()?))
        } else {
            let start = self.p;
            while self.p < self.b.len() {
                let ch = self.b[self.p];
                if ch.is_ascii_whitespace()
                    || matches!(ch, b'<' | b'>' | b'[' | b']' | b'(' | b')' | b'/' | b'%')
                {
                    break;
                }
                self.p += 1;
            }
            let tok = std::str::from_utf8(&self.b[start..self.p]).ok()?;
            if tok == "true" {
                Some(Cos::Bool(true))
            } else if tok == "false" {
                Some(Cos::Bool(false))
            } else if let Ok(v) = tok.parse::<f64>()
                && v.is_finite()
            {
                Some(Cos::Number(v))
            } else {
                Some(Cos::Name(tok.to_string()))
            }
        }
    }

    fn parse_name(&mut self) -> Option<String> {
        self.skip_ws();
        if self.b.get(self.p) != Some(&b'/') {
            return None;
        }
        self.p += 1;
        let start = self.p;
        while self.p < self.b.len() {
            let ch = self.b[self.p];
            if ch.is_ascii_whitespace()
                || matches!(ch, b'<' | b'>' | b'[' | b']' | b'(' | b')' | b'/' | b'%')
            {
                break;
            }
            self.p += 1;
        }
        std::str::from_utf8(&self.b[start..self.p])
            .ok()
            .map(str::to_string)
    }

    fn parse_string(&mut self) -> Option<String> {
        if self.b.get(self.p) != Some(&b'(') {
            return None;
        }
        self.p += 1;
        let mut raw = Vec::new();
        let mut parens = 1usize;
        while self.p < self.b.len() && parens > 0 {
            let ch = self.b[self.p];
            self.p += 1;
            match ch {
                b'\\' => {
                    let esc = *self.b.get(self.p)?;
                    self.p += 1;
                    match esc {
                        b'n' => raw.push(b'\n'),
                        b'r' => raw.push(b'\r'),
                        b't' => raw.push(b'\t'),
                        b'(' | b')' | b'\\' => raw.push(esc),
                        other => raw.push(other),
                    }
                }
                b'(' => {
                    parens += 1;
                    raw.push(b'(');
                }
                b')' => {
                    parens -= 1;
                    if parens > 0 {
                        raw.push(b')');
                    }
                }
                other => raw.push(other),
            }
        }
        if parens != 0 {
            return None;
        }
        // Adobe EngineData encodes Unicode strings with a UTF-16BE BOM (\xFE\xFF).
        if raw.starts_with(&[0xFE, 0xFF]) && raw.len() >= 2 {
            let units: Vec<u16> = raw[2..]
                .chunks_exact(2)
                .map(|c| u16::from_be_bytes([c[0], c[1]]))
                .collect();
            Some(String::from_utf16_lossy(&units))
        } else {
            Some(raw.into_iter().map(|b| b as char).collect())
        }
    }
}

fn write_cos_utf16_string(out: &mut Vec<u8>, s: &str) {
    out.push(b'(');
    let mut raw = Vec::with_capacity(2 + s.len() * 2);
    raw.extend_from_slice(&[0xFE, 0xFF]);
    for u in s.encode_utf16() {
        raw.extend_from_slice(&u.to_be_bytes());
    }
    for byte in raw {
        if matches!(byte, b'(' | b')' | b'\\') {
            out.push(b'\\');
        }
        out.push(byte);
    }
    out.push(b')');
}

// ------------------------------------------------------------------ Warp mapping

fn warp_from_key(k: &str) -> Option<WarpStyle> {
    Some(match k {
        "warpArc" => WarpStyle::Arc,
        "warpArcLower" => WarpStyle::ArcLower,
        "warpArcUpper" => WarpStyle::ArcUpper,
        "warpArch" => WarpStyle::Arch,
        "warpBulge" => WarpStyle::Bulge,
        "warpShellLower" => WarpStyle::ShellLower,
        "warpShellUpper" => WarpStyle::ShellUpper,
        "warpFlag" => WarpStyle::Flag,
        "warpWave" => WarpStyle::Wave,
        "warpFish" => WarpStyle::Fish,
        "warpRise" => WarpStyle::Rise,
        "warpFisheye" => WarpStyle::Fisheye,
        "warpInflate" => WarpStyle::Inflate,
        "warpSqueeze" => WarpStyle::Squeeze,
        "warpTwist" => WarpStyle::Twist,
        _ => return None,
    })
}

fn warp_to_key(s: WarpStyle) -> &'static str {
    match s {
        WarpStyle::Arc => "warpArc",
        WarpStyle::ArcLower => "warpArcLower",
        WarpStyle::ArcUpper => "warpArcUpper",
        WarpStyle::Arch => "warpArch",
        WarpStyle::Bulge => "warpBulge",
        WarpStyle::ShellLower => "warpShellLower",
        WarpStyle::ShellUpper => "warpShellUpper",
        WarpStyle::Flag => "warpFlag",
        WarpStyle::Wave => "warpWave",
        WarpStyle::Fish => "warpFish",
        WarpStyle::Rise => "warpRise",
        WarpStyle::Fisheye => "warpFisheye",
        WarpStyle::Inflate => "warpInflate",
        WarpStyle::Squeeze => "warpSqueeze",
        WarpStyle::Twist => "warpTwist",
    }
}

fn read_warp(d: &Descriptor) -> Option<TextWarp> {
    let style_key = d.enumerated("warpStyle")?;
    let style = warp_from_key(style_key)?;
    let bend = (d.number("warpValue").unwrap_or(0.0) as f32 / 100.0).clamp(-1.0, 1.0);
    let horizontal_distortion =
        (d.number("warpPerspective").unwrap_or(0.0) as f32 / 100.0).clamp(-1.0, 1.0);
    let vertical_distortion =
        (d.number("warpPerspectiveOther").unwrap_or(0.0) as f32 / 100.0).clamp(-1.0, 1.0);
    let vertical = d.enumerated("warpRotate") == Some("Vrtc");
    Some(TextWarp {
        style,
        vertical,
        bend,
        horizontal_distortion,
        vertical_distortion,
    })
}

// ------------------------------------------------------------------ Font & Style helpers

/// Splits a PostScript-style font name (e.g. `Roboto-BoldItalic`) into a
/// clean family name and optional `(bold, italic)` hints.
fn split_ps_font(name: &str) -> (String, bool, bool) {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return ("Roboto".into(), false, false);
    }
    let Some((base, suffix)) = trimmed.rsplit_once('-') else {
        return (trimmed.to_string(), false, false);
    };
    let s = suffix.to_ascii_lowercase();
    let known_style = matches!(
        s.as_str(),
        "regular"
            | "roman"
            | "book"
            | "normal"
            | "bold"
            | "semibold"
            | "demibold"
            | "extrabold"
            | "black"
            | "heavy"
            | "italic"
            | "oblique"
            | "bolditalic"
            | "boldoblique"
            | "semibolditalic"
            | "light"
            | "medium"
            | "thin"
            | "mediumitalic"
            | "lightitalic"
    );
    if !known_style || base.is_empty() {
        return (trimmed.to_string(), false, false);
    }
    let bold = s.contains("bold") || s == "black" || s == "heavy";
    let italic = s.contains("italic") || s.contains("oblique");
    (base.to_string(), bold, italic)
}

fn apply_style_sheet(sheet: &Cos, fonts: &[String], scale: f32, st: &mut TextStyle) {
    if let Some(idx) = sheet.get("Font").and_then(Cos::as_i64)
        && let Some(raw_name) = fonts.get(idx.max(0) as usize)
    {
        let (fam, bold_hint, italic_hint) = split_ps_font(raw_name);
        st.font_family = fam;
        if bold_hint {
            st.bold = true;
        }
        if italic_hint {
            st.italic = true;
        }
    }
    if let Some(sz) = sheet.get("FontSize").and_then(Cos::as_f64) {
        let px = (sz as f32 * scale).clamp(0.5, 5000.0);
        if px.is_finite() {
            st.font_size = px;
        }
    }
    if let Some(b) = sheet.get("FauxBold").and_then(Cos::as_bool) {
        st.bold = b;
    }
    if let Some(i) = sheet.get("FauxItalic").and_then(Cos::as_bool) {
        st.italic = i;
    }
    let auto_leading = sheet
        .get("AutoLeading")
        .and_then(Cos::as_bool)
        .unwrap_or(true);
    if !auto_leading
        && let Some(lead) = sheet.get("Leading").and_then(Cos::as_f64)
        && lead > 0.0
    {
        let lh = ((lead as f32 * scale) / st.font_size.max(0.5)).clamp(0.1, 10.0);
        if lh.is_finite() {
            st.line_height = lh;
        }
    }
    if let Some(tr) = sheet.get("Tracking").and_then(Cos::as_f64) {
        st.tracking = (tr as f32).clamp(-1000.0, 10_000.0);
    }
    if let Some(hs) = sheet.get("HorizontalScale").and_then(Cos::as_f64)
        && hs > 0.0
    {
        st.horizontal_scale = (hs as f32).clamp(0.01, 10.0);
    }
    if let Some(vs) = sheet.get("VerticalScale").and_then(Cos::as_f64)
        && vs > 0.0
    {
        st.vertical_scale = (vs as f32).clamp(0.01, 10.0);
    }
    if let Some(bs) = sheet.get("BaselineShift").and_then(Cos::as_f64) {
        st.baseline_shift = (bs as f32 * scale).clamp(-10_000.0, 10_000.0);
    }
    if let Some(u) = sheet.get("Underline").and_then(Cos::as_bool) {
        st.underline = u;
    }
    if let Some(s) = sheet.get("Strikethrough").and_then(Cos::as_bool) {
        st.strikethrough = s;
    }
    if let Some(caps) = sheet.get("FontCaps").and_then(Cos::as_i64) {
        st.caps = match caps {
            1 => TextCaps::Small,
            2 => TextCaps::All,
            _ => TextCaps::Normal,
        };
    }
    if let Some(pos) = sheet.get("FontBaseline").and_then(Cos::as_i64) {
        st.position = match pos {
            1 => TextPosition::Superscript,
            2 => TextPosition::Subscript,
            _ => TextPosition::Normal,
        };
    }
    if let Some(kern) = sheet.get("AutoKerning").and_then(Cos::as_bool) {
        st.kerning = if kern {
            TextKerning::Metrics
        } else {
            TextKerning::None
        };
    }
    if let Some(vals) = sheet
        .get("FillColor")
        .and_then(|c| c.get("Values"))
        .and_then(Cos::as_array)
        && vals.len() >= 4
    {
        let a = vals[0].as_f64().unwrap_or(1.0).clamp(0.0, 1.0) as f32;
        let r = vals[1].as_f64().unwrap_or(0.0).clamp(0.0, 1.0) as f32;
        let g = vals[2].as_f64().unwrap_or(0.0).clamp(0.0, 1.0) as f32;
        let b = vals[3].as_f64().unwrap_or(0.0).clamp(0.0, 1.0) as f32;
        st.color = Rgba::new(r, g, b, a);
    }
    if let Some(lig) = sheet.get("Ligatures").and_then(Cos::as_bool) {
        st.features.ligatures = lig;
    }
}

fn apply_paragraph_props(props: &Cos, scale: f32, st: &mut TextStyle) {
    if let Some(j) = props.get("Justification").and_then(Cos::as_i64) {
        st.align = match j {
            1 => TextAlign::Right,
            2 => TextAlign::Center,
            3 => TextAlign::JustifyLeft,
            4 => TextAlign::JustifyRight,
            5 => TextAlign::JustifyCenter,
            6 => TextAlign::JustifyAll,
            _ => TextAlign::Left,
        };
    }
    if let Some(v) = props.get("StartIndent").and_then(Cos::as_f64) {
        st.indent_left = (v as f32 * scale).clamp(-1.0e5, 1.0e5);
    }
    if let Some(v) = props.get("EndIndent").and_then(Cos::as_f64) {
        st.indent_right = (v as f32 * scale).clamp(-1.0e5, 1.0e5);
    }
    if let Some(v) = props.get("FirstLineIndent").and_then(Cos::as_f64) {
        st.indent_first = (v as f32 * scale).clamp(-1.0e5, 1.0e5);
    }
    if let Some(v) = props.get("SpaceBefore").and_then(Cos::as_f64) {
        st.space_before = (v as f32 * scale).clamp(0.0, 1.0e5);
    }
    if let Some(v) = props.get("SpaceAfter").and_then(Cos::as_f64) {
        st.space_after = (v as f32 * scale).clamp(0.0, 1.0e5);
    }
}

fn align_to_psd(a: TextAlign) -> i32 {
    match a {
        TextAlign::Left => 0,
        TextAlign::Right => 1,
        TextAlign::Center => 2,
        TextAlign::JustifyLeft => 3,
        TextAlign::JustifyRight => 4,
        TextAlign::JustifyCenter => 5,
        TextAlign::JustifyAll => 6,
    }
}

// ------------------------------------------------------------------ Public read/write

/// Reads a `TySh` tagged block into an editable [`TextContent`], attaching
/// `cache` as the initial rendered pixels (`cache_valid = true`).
/// Returns `None` if the block is malformed or unsupported.
pub(crate) fn read(data: &[u8], cache: RasterContent) -> Option<TextContent> {
    let mut c = Cur::new("TySh", data);
    let version = c.u16().ok()?;
    if version != 1 {
        return None;
    }
    let xx = c.f64().ok()?;
    let xy = c.f64().ok()?;
    let yx = c.f64().ok()?;
    let yy = c.f64().ok()?;
    let tx = c.f64().ok()?;
    let ty = c.f64().ok()?;
    if ![xx, xy, yx, yy, tx, ty].iter().all(|v| v.is_finite()) {
        return None;
    }
    let scale_x = xx.hypot(xy) as f32;
    let scale_y = yx.hypot(yy) as f32;
    let scale = if scale_y > 1e-4 { scale_y } else { 1.0 };
    let sx = if scale_x > 1e-4 { scale_x } else { 1.0 };

    let text_version = c.u16().ok()?;
    if text_version != 50 {
        return None;
    }
    let _desc_version = c.u32().ok()?;
    let text_desc = descriptor::read(&mut c).ok()?;

    // Normalize Photoshop's CR line breaks into LF.
    let mut text = text_desc
        .text("Txt ")
        .unwrap_or("")
        .replace("\r\n", "\n")
        .replace('\r', "\n");

    let mut base_style = TextStyle::new("Roboto", 24.0);
    let mut runs: Vec<TextRun> = Vec::new();
    let mut box_width: Option<f32> = None;
    let mut box_height: Option<f32> = None;
    let mut origin = (tx as f32, ty as f32);
    let mut is_box = false;

    if let Some(Value::Data(engine_bytes)) = text_desc.get("EngineData")
        && let Some(root) = CosParser::new(engine_bytes).parse(0)
    {
        // Font table from ResourceDict /FontSet.
        let fonts: Vec<String> = root
            .get("ResourceDict")
            .and_then(|r| r.get("FontSet"))
            .and_then(Cos::as_array)
            .map(|arr| {
                arr.iter()
                    .map(|f| {
                        f.get("Name")
                            .and_then(Cos::as_str)
                            .unwrap_or("Roboto")
                            .to_string()
                    })
                    .collect()
            })
            .unwrap_or_default();

        if let Some(ed) = root.get("EngineDict") {
            if text.is_empty()
                && let Some(raw_txt) = ed
                    .get("Editor")
                    .and_then(|e| e.get("Text"))
                    .and_then(Cos::as_str)
            {
                let mut norm = raw_txt.replace("\r\n", "\n").replace('\r', "\n");
                if norm.ends_with('\n') {
                    norm.pop();
                }
                text = norm;
            }
            let total_utf16 = text.encode_utf16().count() as u32;

            // Default paragraph formatting from first ParagraphRun.
            let para_runs = parse_paragraph_runs(ed, scale, total_utf16);
            if let Some((_, _, first_p)) = para_runs.first() {
                apply_paragraph_props(first_p, scale, &mut base_style);
            }

            // StyleRun entries.
            if let Some(sr) = ed.get("StyleRun")
                && let (Some(lens), Some(arr)) = (
                    sr.get("RunLengthArray").and_then(Cos::as_array),
                    sr.get("RunArray").and_then(Cos::as_array),
                )
            {
                let mut parsed: Vec<(u32, u32, TextStyle)> = Vec::new();
                let mut pos = 0u32;
                for (len_v, run_v) in lens.iter().zip(arr.iter()) {
                    let len = len_v.as_i64().unwrap_or(0).max(0) as u32;
                    let start = pos.min(total_utf16);
                    let end = pos.saturating_add(len).min(total_utf16);
                    pos = pos.saturating_add(len);
                    if start >= end {
                        continue;
                    }
                    let mut st = base_style.clone();
                    if let Some(sheet) = run_v
                        .get("StyleSheet")
                        .and_then(|s| s.get("StyleSheetData"))
                    {
                        apply_style_sheet(sheet, &fonts, scale, &mut st);
                    }
                    // Apply matching paragraph formatting at run start.
                    if let Some((_, _, props)) = para_runs
                        .iter()
                        .find(|(ps, pe, _)| start >= *ps && start < *pe)
                    {
                        apply_paragraph_props(props, scale, &mut st);
                    }
                    parsed.push((start, end, st));
                }
                if let Some((_, _, first)) = parsed.first() {
                    base_style = first.clone();
                }
                // Keep runs that differ from `base_style` (or all runs when
                // multiple styles exist so paragraph overrides are preserved).
                if parsed.len() > 1 {
                    for (start, end, st) in parsed {
                        if st != base_style {
                            runs.push(TextRun {
                                start,
                                end,
                                style: st,
                            });
                        }
                    }
                }
            }

            // Shape type: Point (0) vs Paragraph Box (1).
            if let Some(children) = ed
                .get("Rendered")
                .and_then(|r| r.get("Shapes"))
                .and_then(|s| s.get("Children"))
                .and_then(Cos::as_array)
                && let Some(ps) = children
                    .first()
                    .and_then(|c| c.get("Cookie"))
                    .and_then(|c| c.get("Photoshop"))
            {
                let shape_type = ps.get("ShapeType").and_then(Cos::as_i64).unwrap_or(0);
                if shape_type == 1
                    && let Some(bb) = ps.get("BoxBounds").and_then(Cos::as_array)
                    && bb.len() >= 4
                {
                    let top = bb[0].as_f64().unwrap_or(0.0) as f32;
                    let left = bb[1].as_f64().unwrap_or(0.0) as f32;
                    let bottom = bb[2].as_f64().unwrap_or(0.0) as f32;
                    let right = bb[3].as_f64().unwrap_or(0.0) as f32;
                    let w = (right - left).abs() * sx;
                    let h = (bottom - top).abs() * scale;
                    if (1.0..=1.0e6).contains(&w) {
                        box_width = Some(w);
                        if (1.0..=1.0e6).contains(&h) {
                            box_height = Some(h);
                        }
                        origin = (tx as f32 + left * sx, ty as f32 + top * scale);
                        is_box = true;
                    }
                }
            }
        }
    }

    if !is_box {
        // Point text in Photoshop places `ty` on the first line's baseline;
        // shift up by the approximate ascender to match RasterVeil's top-left origin.
        origin = (
            tx as f32,
            ty as f32 - base_style.font_size * POINT_BASELINE_RATIO,
        );
    }

    // Optional warp descriptor follows text_desc.
    let warp = if c.left() >= 6 {
        let warp_ver = c.u16().ok();
        let _warp_desc_ver = c.u32().ok();
        if warp_ver == Some(1) {
            descriptor::read(&mut c).ok().and_then(|wd| read_warp(&wd))
        } else {
            None
        }
    } else {
        None
    };

    Some(TextContent {
        style: base_style,
        text,
        origin,
        box_width,
        box_height,
        runs,
        path: None,
        warp,
        cache,
        cache_valid: true,
        layout: None,
    })
}

fn parse_paragraph_runs(ed: &Cos, _scale: f32, total_utf16: u32) -> Vec<(u32, u32, &Cos)> {
    let mut out = Vec::new();
    let Some(pr) = ed.get("ParagraphRun") else {
        return out;
    };
    let (Some(lens), Some(arr)) = (
        pr.get("RunLengthArray").and_then(Cos::as_array),
        pr.get("RunArray").and_then(Cos::as_array),
    ) else {
        return out;
    };
    let mut pos = 0u32;
    for (len_v, run_v) in lens.iter().zip(arr.iter()) {
        let len = len_v.as_i64().unwrap_or(0).max(0) as u32;
        let start = pos.min(total_utf16);
        let end = pos.saturating_add(len).min(total_utf16);
        pos = pos.saturating_add(len);
        if let Some(props) = run_v
            .get("ParagraphSheet")
            .and_then(|s| s.get("Properties"))
        {
            out.push((start, end.max(start + 1), props));
        }
    }
    out
}

/// Writes a `TySh` tagged block encoding `t` and its rendered bounds `rect`.
pub(crate) fn write(t: &TextContent, rect: IRect) -> Vec<u8> {
    let mut out = Vec::new();
    // Version 1
    out.extend_from_slice(&1u16.to_be_bytes());
    // Affine transform [xx, xy, yx, yy, tx, ty]
    let (tx, ty) = if t.box_width.is_some() {
        (f64::from(t.origin.0), f64::from(t.origin.1))
    } else {
        (
            f64::from(t.origin.0),
            f64::from(t.origin.1 + t.style.font_size * POINT_BASELINE_RATIO),
        )
    };
    for v in [1.0f64, 0.0, 0.0, 1.0, tx, ty] {
        out.extend_from_slice(&v.to_be_bytes());
    }
    // Text version 50 + descriptor version 16
    out.extend_from_slice(&50u16.to_be_bytes());
    out.extend_from_slice(&16u32.to_be_bytes());

    let psd_text = t.text.replace('\n', "\r");
    let engine_data = build_engine_data(t, &psd_text);
    let bounds_desc = Descriptor {
        class: "Rctn".into(),
        items: vec![
            (
                "Left".into(),
                Value::UnitFloat {
                    unit: "#Pnt".into(),
                    value: 0.0,
                },
            ),
            (
                "Top ".into(),
                Value::UnitFloat {
                    unit: "#Pnt".into(),
                    value: 0.0,
                },
            ),
            (
                "Rght".into(),
                Value::UnitFloat {
                    unit: "#Pnt".into(),
                    value: f64::from(rect.w.max(1)),
                },
            ),
            (
                "Btom".into(),
                Value::UnitFloat {
                    unit: "#Pnt".into(),
                    value: f64::from(rect.h.max(1)),
                },
            ),
        ],
    };
    descriptor::write::descriptor(
        &mut out,
        "TxLr",
        &[
            ("Txt ", Value::Text(psd_text)),
            (
                "textGridding",
                Value::Enum {
                    type_id: "textGridding".into(),
                    value: "None".into(),
                },
            ),
            (
                "Ornt",
                Value::Enum {
                    type_id: "Ornt".into(),
                    value: "Hrzn".into(),
                },
            ),
            (
                "AntA",
                Value::Enum {
                    type_id: "Annt".into(),
                    value: "antiAliasSmooth".into(),
                },
            ),
            ("bounds", Value::Descriptor(bounds_desc)),
            ("EngineData", Value::Data(engine_data)),
        ],
    );

    // Warp version 1 + descriptor version 16
    out.extend_from_slice(&1u16.to_be_bytes());
    out.extend_from_slice(&16u32.to_be_bytes());
    let (warp_key, bend, hdist, vdist, orient) = match t.warp {
        Some(w) => (
            warp_to_key(w.style),
            f64::from(w.bend) * 100.0,
            f64::from(w.horizontal_distortion) * 100.0,
            f64::from(w.vertical_distortion) * 100.0,
            if w.vertical { "Vrtc" } else { "Hrzn" },
        ),
        None => ("warpNone", 0.0, 0.0, 0.0, "Hrzn"),
    };
    descriptor::write::descriptor(
        &mut out,
        "warp",
        &[
            (
                "warpStyle",
                Value::Enum {
                    type_id: "warpStyle".into(),
                    value: warp_key.into(),
                },
            ),
            ("warpValue", Value::Double(bend)),
            ("warpPerspective", Value::Double(hdist)),
            ("warpPerspectiveOther", Value::Double(vdist)),
            (
                "warpRotate",
                Value::Enum {
                    type_id: "Ornt".into(),
                    value: orient.into(),
                },
            ),
        ],
    );

    // Trailing 4×f64 bounding box [left, top, right, bottom].
    let bbox = [
        f64::from(rect.x),
        f64::from(rect.y),
        f64::from(rect.right()),
        f64::from(rect.bottom()),
    ];
    for v in bbox {
        out.extend_from_slice(&v.to_be_bytes());
    }
    out
}

fn build_engine_data(t: &TextContent, psd_text: &str) -> Vec<u8> {
    // Collect unique font names referenced by base style and runs.
    let mut fonts: Vec<String> = Vec::new();
    let mut font_idx = |fam: &str| -> usize {
        let name = if fam.trim().is_empty() {
            "Roboto"
        } else {
            fam.trim()
        };
        if let Some(i) = fonts.iter().position(|f| f == name) {
            i
        } else {
            fonts.push(name.to_string());
            fonts.len() - 1
        }
    };

    // Expand runs into full covering segments over `0..total_utf16` (+1 for trailing \r).
    let total_utf16 = psd_text.encode_utf16().count() as u32;
    let mut segs: Vec<(u32, &TextStyle)> = Vec::new();
    let mut cur = 0u32;
    for r in &t.runs {
        let s = r.start.min(total_utf16);
        let e = r.end.min(total_utf16);
        if s >= e {
            continue;
        }
        if s > cur {
            segs.push((s - cur, &t.style));
        }
        segs.push((e - s, &r.style));
        cur = e;
    }
    if cur < total_utf16 {
        segs.push((total_utf16 - cur, &t.style));
    }
    if segs.is_empty() {
        segs.push((1, &t.style));
    } else if let Some(last) = segs.last_mut() {
        // Include Photoshop's trailing paragraph-terminator \r in the last run.
        last.0 += 1;
    }

    // Resolve all font indices first so FontSet is complete.
    let seg_fonts: Vec<usize> = segs
        .iter()
        .map(|(_, st)| font_idx(&st.font_family))
        .collect();

    let mut out = Vec::with_capacity(1024);
    out.extend_from_slice(b"\n<<\n\t/EngineDict <<\n\t\t/Editor <<\n\t\t\t/Text ");
    write_cos_utf16_string(&mut out, &format!("{psd_text}\r"));
    out.extend_from_slice(b"\n\t\t>>\n\t\t/ParagraphRun <<\n\t\t\t/RunArray [ <<\n\t\t\t\t/ParagraphSheet <<\n\t\t\t\t\t/Properties <<\n");
    out.extend_from_slice(
        format!(
            "\t\t\t\t\t\t/Justification {}\n\t\t\t\t\t\t/FirstLineIndent {:.4}\n\t\t\t\t\t\t/StartIndent {:.4}\n\t\t\t\t\t\t/EndIndent {:.4}\n\t\t\t\t\t\t/SpaceBefore {:.4}\n\t\t\t\t\t\t/SpaceAfter {:.4}\n",
            align_to_psd(t.style.align),
            t.style.indent_first,
            t.style.indent_left,
            t.style.indent_right,
            t.style.space_before,
            t.style.space_after,
        )
        .as_bytes(),
    );
    out.extend_from_slice(
        format!(
            "\t\t\t\t\t>>\n\t\t\t\t>>\n\t\t\t>> ]\n\t\t\t/RunLengthArray [ {} ]\n\t\t>>\n",
            total_utf16 + 1
        )
        .as_bytes(),
    );

    // StyleRun
    out.extend_from_slice(b"\t\t/StyleRun <<\n\t\t\t/RunArray [\n");
    for ((_, st), fidx) in segs.iter().zip(&seg_fonts) {
        let caps = match st.caps {
            TextCaps::Normal => 0,
            TextCaps::Small => 1,
            TextCaps::All => 2,
        };
        let baseline = match st.position {
            TextPosition::Normal => 0,
            TextPosition::Superscript => 1,
            TextPosition::Subscript => 2,
        };
        let leading = st.font_size * st.line_height;
        let auto_kerning = st.kerning != TextKerning::None;
        let ligs = st.features.ligatures;
        out.extend_from_slice(
            format!(
                "\t\t\t\t<< /StyleSheet << /StyleSheetData << /Font {fidx} /FontSize {:.4} /FauxBold {} /FauxItalic {} /AutoLeading false /Leading {:.4} /Tracking {:.4} /HorizontalScale {:.4} /VerticalScale {:.4} /BaselineShift {:.4} /Underline {} /Strikethrough {} /FontCaps {caps} /FontBaseline {baseline} /AutoKerning {auto_kerning} /Ligatures {ligs} /FillColor << /Type 1 /Values [ {:.5} {:.5} {:.5} {:.5} ] >> >> >> >>\n",
                st.font_size,
                st.bold,
                st.italic,
                leading,
                st.tracking,
                st.horizontal_scale,
                st.vertical_scale,
                st.baseline_shift,
                st.underline,
                st.strikethrough,
                st.color.a,
                st.color.r,
                st.color.g,
                st.color.b,
            )
            .as_bytes(),
        );
    }
    out.extend_from_slice(b"\t\t\t]\n\t\t\t/RunLengthArray [");
    for (len, _) in &segs {
        out.extend_from_slice(format!(" {len}").as_bytes());
    }
    out.extend_from_slice(b" ]\n\t\t>>\n");

    // Rendered shape type (Point = 0, Box = 1)
    if let Some(bw) = t.box_width {
        let bh = t.box_height.unwrap_or(t.style.font_size * 4.0);
        out.extend_from_slice(
            format!(
                "\t\t/Rendered << /Shapes << /Children [ << /Cookie << /Photoshop << /ShapeType 1 /BoxBounds [ 0.0 0.0 {:.4} {:.4} ] >> >> >> ] >> >>\n",
                bh, bw
            )
            .as_bytes(),
        );
    } else {
        out.extend_from_slice(
            b"\t\t/Rendered << /Shapes << /Children [ << /Cookie << /Photoshop << /ShapeType 0 /PointBase [ 0.0 0.0 ] >> >> >> ] >> >>\n",
        );
    }
    out.extend_from_slice(b"\t>>\n\t/ResourceDict <<\n\t\t/FontSet [\n");
    for f in &fonts {
        out.extend_from_slice(b"\t\t\t<< /Name ");
        write_cos_utf16_string(&mut out, f);
        out.extend_from_slice(b" /Script 0 /FontType 1 >>\n");
    }
    out.extend_from_slice(b"\t\t]\n\t>>\n>>\n");

    let _ = OpenTypeFeatures::default();
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use engine_core::pixel::BitDepth;

    #[test]
    fn round_trips_point_paragraph_runs_and_warp() {
        let mut base = TextStyle::new("Lato", 36.0);
        base.color = Rgba::new(0.8, 0.2, 0.1, 1.0);
        base.line_height = 1.4;
        base.tracking = 50.0;
        base.align = TextAlign::Center;
        base.bold = true;
        base.underline = true;
        base.indent_left = 12.0;

        let mut accent = base.clone();
        accent.font_family = "Roboto".into();
        accent.font_size = 48.0;
        accent.italic = true;
        accent.caps = TextCaps::All;
        accent.color = Rgba::new(0.1, 0.3, 0.9, 1.0);

        let tc = TextContent {
            style: base.clone(),
            text: "Hello\nWorld!".into(),
            origin: (40.0, 60.0),
            box_width: Some(320.0),
            box_height: Some(180.0),
            runs: vec![TextRun {
                start: 6,
                end: 12,
                style: accent.clone(),
            }],
            path: None,
            warp: Some(TextWarp {
                style: WarpStyle::Flag,
                vertical: false,
                bend: 0.35,
                horizontal_distortion: -0.1,
                vertical_distortion: 0.15,
            }),
            cache: RasterContent::new(BitDepth::U8),
            cache_valid: true,
            layout: None,
        };

        let bytes = write(&tc, IRect::new(40, 60, 320, 180));
        let back = read(&bytes, RasterContent::new(BitDepth::U8)).expect("read tysh");
        assert_eq!(back.text, "Hello\nWorld!");
        assert!((back.origin.0 - 40.0).abs() < 1e-2);
        assert!((back.origin.1 - 60.0).abs() < 1e-2);
        assert_eq!(back.box_width, Some(320.0));
        assert_eq!(back.box_height, Some(180.0));
        assert_eq!(back.style.font_family, "Lato");
        assert!((back.style.font_size - 36.0).abs() < 1e-2);
        assert!((back.style.line_height - 1.4).abs() < 1e-2);
        assert!((back.style.tracking - 50.0).abs() < 1e-2);
        assert_eq!(back.style.align, TextAlign::Center);
        assert!(back.style.bold && back.style.underline);
        assert_eq!(back.runs.len(), 1);
        assert_eq!(back.runs[0].start, 6);
        assert_eq!(back.runs[0].end, 12);
        assert_eq!(back.runs[0].style.font_family, "Roboto");
        assert_eq!(back.runs[0].style.caps, TextCaps::All);
        assert!(back.runs[0].style.italic);
        let w = back.warp.expect("warp");
        assert_eq!(w.style, WarpStyle::Flag);
        assert!((w.bend - 0.35).abs() < 1e-3);
        assert!((w.horizontal_distortion - (-0.1)).abs() < 1e-3);
        assert!((w.vertical_distortion - 0.15).abs() < 1e-3);
    }

    #[test]
    fn point_text_and_malformed_tysh_are_handled_safely() {
        let tc = TextContent {
            style: TextStyle::new("Roboto", 30.0),
            text: "Hi (test)".into(),
            origin: (100.0, 80.0),
            box_width: None,
            box_height: None,
            runs: Vec::new(),
            path: None,
            warp: None,
            cache: RasterContent::new(BitDepth::U8),
            cache_valid: true,
            layout: None,
        };
        let bytes = write(&tc, IRect::new(100, 80, 120, 40));
        let back = read(&bytes, RasterContent::new(BitDepth::U8)).expect("read point");
        assert_eq!(back.text, "Hi (test)");
        assert_eq!(back.box_width, None);
        assert!((back.origin.0 - 100.0).abs() < 1e-2);
        assert!((back.origin.1 - 80.0).abs() < 1e-2);
        assert_eq!(back.warp, None);

        // Truncation never panics.
        for cut in (0..bytes.len()).step_by(19) {
            let _ = read(&bytes[..cut], RasterContent::new(BitDepth::U8));
        }
    }
}
