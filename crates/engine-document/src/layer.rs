//! Layer model.

use crate::effects::LayerEffect;
use engine_core::blend::BlendMode;
use engine_core::geom::{Affine, IRect};
use engine_core::ids::LayerId;
use engine_core::mask::MaskGrid;
use engine_core::pixel::{BitDepth, Rgba};
use engine_core::tile::TileGrid;
use engine_filters::adjust::Adjustment;
use engine_filters::filter::Filter;
use engine_filters::generate::GradientFill;
use serde::{Deserialize, Serialize};
use std::sync::Arc;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Locks {
    #[serde(default)]
    pub transparency: bool,
    #[serde(default)]
    pub pixels: bool,
    #[serde(default)]
    pub position: bool,
    #[serde(default)]
    pub all: bool,
}

impl Locks {
    pub fn pixels_locked(&self) -> bool {
        self.all || self.pixels
    }
    pub fn position_locked(&self) -> bool {
        self.all || self.position
    }
    pub fn transparency_locked(&self) -> bool {
        self.all || self.transparency
    }
}

/// Raster layer mask: 8-bit coverage in its own space positioned at `offset`.
#[derive(Clone, Debug)]
pub struct LayerMask {
    pub grid: MaskGrid,
    pub offset: (i32, i32),
    pub enabled: bool,
    /// When linked, moving the layer moves the mask with it.
    pub linked: bool,
    /// Mask density in `[0,1]`: 1 = full effect, 0 = mask has no effect.
    pub density: f32,
    /// Non-destructive feather (Gaussian sigma in pixels).
    pub feather: f32,
}

impl LayerMask {
    pub fn reveal_all() -> Self {
        LayerMask {
            grid: MaskGrid::new(255),
            offset: (0, 0),
            enabled: true,
            linked: true,
            density: 1.0,
            feather: 0.0,
        }
    }

    pub fn hide_all() -> Self {
        LayerMask {
            grid: MaskGrid::new(0),
            ..LayerMask::reveal_all()
        }
    }

    /// Effective mask value at a document pixel, including density.
    #[inline]
    pub fn value(&self, x: i32, y: i32) -> f32 {
        let v = self.grid.coverage(x - self.offset.0, y - self.offset.1);
        1.0 - self.density * (1.0 - v)
    }
}

/// Raster pixels placed at an integer `offset` in document space.
#[derive(Clone, Debug)]
pub struct RasterContent {
    pub pixels: TileGrid,
    pub offset: (i32, i32),
}

impl RasterContent {
    pub fn new(depth: BitDepth) -> Self {
        RasterContent {
            pixels: TileGrid::new(depth),
            offset: (0, 0),
        }
    }

    /// Document-space upper bound of the content (tile aligned).
    pub fn bounds(&self) -> IRect {
        self.pixels
            .tile_bounds()
            .translate(self.offset.0, self.offset.1)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "kebab-case")]
pub enum FillContent {
    Solid { color: Rgba },
    Gradient(GradientFill),
}

/// Text layer source. `cache` holds the rasterization produced by
/// `engine-text`; it is derived data and rebuilt after load.
#[derive(Clone, Debug)]
pub struct TextContent {
    pub style: TextStyle,
    pub text: String,
    /// Top-left anchor of the text box in document space.
    pub origin: (f32, f32),
    /// Optional paragraph box width (word wrapping); `None` = point text.
    pub box_width: Option<f32>,
    /// Paragraph box height: lines that do not fit are hidden (overset).
    pub box_height: Option<f32>,
    /// Styled ranges of `text` (UTF-16 offsets, sorted, disjoint); the
    /// rest uses `style`. A paragraph's settings come from the style of
    /// its first character.
    pub runs: Vec<TextRun>,
    /// Type on a path: the text follows the path's first subpath.
    pub path: Option<TextPath>,
    /// Warp Text envelope.
    pub warp: Option<TextWarp>,
    pub cache: RasterContent,
    pub cache_valid: bool,
    /// Derived layout facts, set with the cache (`None` until laid out).
    pub layout: Option<TextLayout>,
}

/// Where a text layer's lines went, as laid out by `engine-text`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize)]
pub struct TextLayout {
    /// Layout box (x, y, w, h) in document space.
    pub bounds: [f32; 4],
    pub lines: u32,
    /// Lines are hidden below the paragraph box.
    pub overset: bool,
}

/// Most styled runs in one text layer.
pub const MAX_TEXT_RUNS: usize = 10_000;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TextRun {
    /// UTF-16 code unit offsets into the text, `start < end`.
    pub start: u32,
    pub end: u32,
    pub style: TextStyle,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TextPath {
    pub path: crate::paths::VectorPath,
    /// Where the text starts, in pixels along the path.
    #[serde(default)]
    pub offset: f32,
    /// Runs the other way, on the other side of the path.
    #[serde(default)]
    pub flip: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum WarpStyle {
    Arc,
    ArcLower,
    ArcUpper,
    Arch,
    Bulge,
    ShellLower,
    ShellUpper,
    Flag,
    Wave,
    Fish,
    Rise,
    Fisheye,
    Inflate,
    Squeeze,
    Twist,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct TextWarp {
    pub style: WarpStyle,
    /// Bend along the vertical axis instead of the horizontal one.
    #[serde(default)]
    pub vertical: bool,
    /// −1 to 1 (Photoshop's −100 % to 100 %).
    pub bend: f32,
    #[serde(default)]
    pub horizontal_distortion: f32,
    #[serde(default)]
    pub vertical_distortion: f32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TextStyle {
    pub font_family: String,
    pub font_size: f32,
    pub color: Rgba,
    #[serde(default = "one")]
    pub line_height: f32,
    #[serde(default)]
    pub letter_spacing: f32,
    #[serde(default)]
    pub align: TextAlign,
    #[serde(default)]
    pub bold: bool,
    #[serde(default)]
    pub italic: bool,
    #[serde(default)]
    pub baseline_shift: f32,
    /// Tracking in thousandths of an em, added to `letter_spacing`.
    #[serde(default)]
    pub tracking: f32,
    #[serde(default = "unit_scale")]
    pub horizontal_scale: f32,
    #[serde(default = "unit_scale")]
    pub vertical_scale: f32,
    #[serde(default)]
    pub kerning: TextKerning,
    #[serde(default)]
    pub caps: TextCaps,
    #[serde(default)]
    pub position: TextPosition,
    #[serde(default)]
    pub underline: bool,
    #[serde(default)]
    pub strikethrough: bool,
    #[serde(default)]
    pub features: OpenTypeFeatures,
    // Paragraph settings (read from a paragraph's first character).
    #[serde(default)]
    pub indent_left: f32,
    #[serde(default)]
    pub indent_right: f32,
    #[serde(default)]
    pub indent_first: f32,
    #[serde(default)]
    pub space_before: f32,
    #[serde(default)]
    pub space_after: f32,
}

impl TextStyle {
    /// A plain style: the given font and size, black, 120 % leading.
    pub fn new(font_family: impl Into<String>, font_size: f32) -> Self {
        TextStyle {
            font_family: font_family.into(),
            font_size,
            color: Rgba::BLACK,
            line_height: one(),
            letter_spacing: 0.0,
            align: TextAlign::Left,
            bold: false,
            italic: false,
            baseline_shift: 0.0,
            tracking: 0.0,
            horizontal_scale: 1.0,
            vertical_scale: 1.0,
            kerning: TextKerning::Metrics,
            caps: TextCaps::Normal,
            position: TextPosition::Normal,
            underline: false,
            strikethrough: false,
            features: OpenTypeFeatures::default(),
            indent_left: 0.0,
            indent_right: 0.0,
            indent_first: 0.0,
            space_before: 0.0,
            space_after: 0.0,
        }
    }
}

fn one() -> f32 {
    1.2
}

fn unit_scale() -> f32 {
    1.0
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum TextKerning {
    /// The font's kerning (OpenType `kern`).
    #[default]
    Metrics,
    None,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum TextCaps {
    #[default]
    Normal,
    All,
    Small,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum TextPosition {
    #[default]
    Normal,
    Superscript,
    Subscript,
}

/// OpenType features that can be switched per character.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct OpenTypeFeatures {
    /// Standard and contextual ligatures (`liga`, `clig`).
    pub ligatures: bool,
    /// Contextual alternates (`calt`).
    pub contextual: bool,
    /// Discretionary ligatures (`dlig`).
    pub discretionary: bool,
    /// Swash (`swsh`).
    pub swash: bool,
    /// Stylistic alternates (`salt`).
    pub stylistic: bool,
    /// Titling alternates (`titl`).
    pub titling: bool,
    /// Ordinals (`ordn`).
    pub ordinals: bool,
    /// Fractions (`frac`).
    pub fractions: bool,
    /// Old-style figures (`onum`).
    pub oldstyle: bool,
    /// Tabular figures (`tnum`).
    pub tabular: bool,
    /// Stylistic sets `ss01`–`ss20` (bit 0 is `ss01`).
    pub stylistic_sets: u32,
}

impl Default for OpenTypeFeatures {
    fn default() -> Self {
        OpenTypeFeatures {
            ligatures: true,
            contextual: true,
            discretionary: false,
            swash: false,
            stylistic: false,
            titling: false,
            ordinals: false,
            fractions: false,
            oldstyle: false,
            tabular: false,
            stylistic_sets: 0,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum TextAlign {
    #[default]
    Left,
    Center,
    Right,
    /// Justified, last line aligned left (paragraph text).
    JustifyLeft,
    JustifyCenter,
    JustifyRight,
    /// Justified, last line included.
    JustifyAll,
}

/// Vector path command list (document space).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "kebab-case")]
pub enum PathCmd {
    MoveTo {
        x: f32,
        y: f32,
    },
    LineTo {
        x: f32,
        y: f32,
    },
    QuadTo {
        x1: f32,
        y1: f32,
        x: f32,
        y: f32,
    },
    CubicTo {
        x1: f32,
        y1: f32,
        x2: f32,
        y2: f32,
        x: f32,
        y: f32,
    },
    Close,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum FillRule {
    #[default]
    NonZero,
    EvenOdd,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum LineJoin {
    #[default]
    Miter,
    Round,
    Bevel,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum LineCap {
    #[default]
    Butt,
    Round,
    Square,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StrokeStyle {
    pub color: Rgba,
    pub width: f32,
    #[serde(default)]
    pub join: LineJoin,
    #[serde(default)]
    pub cap: LineCap,
    #[serde(default)]
    pub dash: Vec<f32>,
}

#[derive(Clone, Debug)]
pub struct ShapeContent {
    pub path: Vec<PathCmd>,
    pub fill: Option<Rgba>,
    pub fill_rule: FillRule,
    pub stroke: Option<StrokeStyle>,
    pub cache: RasterContent,
    pub cache_valid: bool,
}

/// Non-destructive filter attached to a smart object.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SmartFilter {
    pub filter: Filter,
    pub enabled: bool,
    pub opacity: f32,
    pub blend_mode: BlendMode,
}

/// Embedded source pixels of a smart object (immutable, shared).
#[derive(Debug)]
pub struct SmartSource {
    pub width: u32,
    pub height: u32,
    pub pixels: TileGrid,
    pub name: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum Interpolation {
    Nearest,
    #[default]
    Bilinear,
    Bicubic,
    Lanczos3,
}

#[derive(Clone, Debug)]
pub struct SmartObjectContent {
    pub source: Arc<SmartSource>,
    /// Maps source pixel space to document space.
    pub transform: Affine,
    pub interpolation: Interpolation,
    pub filters: Vec<SmartFilter>,
    pub cache: RasterContent,
    pub cache_valid: bool,
}

#[derive(Clone, Debug)]
pub enum LayerKind {
    Raster(RasterContent),
    Group {
        children: Vec<LayerId>,
        pass_through: bool,
        expanded: bool,
    },
    Adjustment(Adjustment),
    Fill(FillContent),
    Text(TextContent),
    Shape(ShapeContent),
    SmartObject(SmartObjectContent),
}

impl LayerKind {
    pub fn type_name(&self) -> &'static str {
        match self {
            LayerKind::Raster(_) => "raster",
            LayerKind::Group { .. } => "group",
            LayerKind::Adjustment(_) => "adjustment",
            LayerKind::Fill(_) => "fill",
            LayerKind::Text(_) => "text",
            LayerKind::Shape(_) => "shape",
            LayerKind::SmartObject(_) => "smart-object",
        }
    }
}

/// Most artboards a document may hold.
pub const MAX_ARTBOARDS: usize = 1000;
/// Artboard rectangles stay within ±this many pixels of the origin.
pub const MAX_ARTBOARD_COORD: i32 = 1 << 24;

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Artboard {
    /// Document-space rectangle; content outside it is not shown.
    pub rect: IRect,
    /// Fill under the content; `None` is transparent.
    #[serde(default)]
    pub background: Option<Rgba>,
}

impl Artboard {
    /// A rectangle of a supported size and position, and a valid color.
    pub fn is_valid(&self) -> bool {
        let r = self.rect;
        let size = 1..=engine_core::MAX_DIMENSION as i32;
        let coord = -MAX_ARTBOARD_COORD..=MAX_ARTBOARD_COORD;
        size.contains(&r.w)
            && size.contains(&r.h)
            && coord.contains(&r.x)
            && coord.contains(&r.y)
            // Backgrounds are opaque colors (or none).
            && self.background.is_none_or(|c| {
                c.a == 1.0 && [c.r, c.g, c.b].iter().all(|v| (0.0..=1.0).contains(v))
            })
    }

    /// Coverage of a pixel row segment: 1 inside the rectangle, 0 outside.
    pub fn coverage(&self, rect: IRect) -> Vec<f32> {
        let mut out = vec![0.0; (rect.w.max(0) * rect.h.max(0)) as usize];
        let i = self.rect.intersect(&rect);
        if i.is_empty() {
            return out;
        }
        for y in i.y..i.bottom() {
            let row = ((y - rect.y) * rect.w) as usize;
            out[row + (i.x - rect.x) as usize..row + (i.right() - rect.x) as usize].fill(1.0);
        }
        out
    }
}

#[derive(Clone, Debug)]
pub struct Layer {
    pub id: LayerId,
    pub name: String,
    pub visible: bool,
    pub opacity: f32,
    /// Fill opacity: scales layer content but not layer effects.
    pub fill_opacity: f32,
    pub blend_mode: BlendMode,
    pub locks: Locks,
    /// Clipped to the nearest non-clipped layer below (clipping mask).
    pub clipped: bool,
    pub background: bool,
    pub mask: Option<LayerMask>,
    /// Vector mask, applied together with `mask`.
    pub vector_mask: Option<crate::paths::VectorMask>,
    /// Groups at the top level can be artboards: their content is clipped
    /// to the artboard's rectangle, over its background.
    pub artboard: Option<Artboard>,
    pub effects: Vec<LayerEffect>,
    pub effects_enabled: bool,
    /// Seed for Dissolve and other per-layer deterministic randomness.
    pub seed: u64,
    /// Monotonic content revision (changes whenever visible content changes).
    pub revision: u64,
    pub kind: LayerKind,
}

impl Layer {
    /// A group with an artboard.
    pub fn is_artboard(&self) -> bool {
        self.artboard.is_some() && self.is_group()
    }

    pub fn new(id: LayerId, name: impl Into<String>, kind: LayerKind) -> Self {
        Layer {
            id,
            name: name.into(),
            visible: true,
            opacity: 1.0,
            fill_opacity: 1.0,
            blend_mode: BlendMode::Normal,
            locks: Locks::default(),
            clipped: false,
            background: false,
            mask: None,
            vector_mask: None,
            artboard: None,
            effects: Vec::new(),
            effects_enabled: true,
            seed: id.0.wrapping_mul(0x9E37_79B9_7F4A_7C15),
            revision: 0,
            kind,
        }
    }

    pub fn raster(&self) -> Option<&RasterContent> {
        match &self.kind {
            LayerKind::Raster(r) => Some(r),
            _ => None,
        }
    }

    pub fn raster_mut(&mut self) -> Option<&mut RasterContent> {
        match &mut self.kind {
            LayerKind::Raster(r) => Some(r),
            _ => None,
        }
    }

    pub fn is_group(&self) -> bool {
        matches!(self.kind, LayerKind::Group { .. })
    }

    pub fn children(&self) -> &[LayerId] {
        match &self.kind {
            LayerKind::Group { children, .. } => children,
            _ => &[],
        }
    }

    /// Pixel content that is rendered like a raster layer (raster, or the
    /// cached rasterization of text/shape/smart-object layers).
    pub fn pixel_content(&self) -> Option<&RasterContent> {
        match &self.kind {
            LayerKind::Raster(r) => Some(r),
            LayerKind::Text(t) => Some(&t.cache),
            LayerKind::Shape(s) => Some(&s.cache),
            LayerKind::SmartObject(s) => Some(&s.cache),
            _ => None,
        }
    }

    pub fn has_active_effects(&self) -> bool {
        self.effects_enabled && self.effects.iter().any(|e| e.enabled())
    }

    pub fn effects_extent(&self) -> i32 {
        if !self.has_active_effects() {
            return 0;
        }
        self.effects
            .iter()
            .filter(|e| e.enabled())
            .map(|e| e.extent())
            .max()
            .unwrap_or(0)
    }

    /// Document-space region this layer can affect (upper bound). Layers
    /// without bounded content (adjustments, fills, groups) return `canvas`.
    pub fn affected_bounds(&self, canvas: IRect) -> IRect {
        let content = match self.pixel_content() {
            Some(r) => r.bounds().inflate(self.effects_extent()),
            None => canvas,
        };
        match &self.mask {
            Some(m) if m.feather > 0.0 => content.inflate((m.feather * 3.0).ceil() as i32),
            _ => content,
        }
    }
}
