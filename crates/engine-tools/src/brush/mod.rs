//! Brush engine: dab placement, dynamics, stroke accumulation and the
//! brush-based tools (brush, pencil, erasers, mask painting, clone and
//! pattern stamp, history brush, healing, dodge/burn/sponge, blur/sharpen,
//! smudge, mixer brush, color replacement).
//!
//! Accumulating tools (paint, pencil, erase, clone, pattern stamp, history
//! brush, heal) keep a per-stroke coverage buffer: dabs build coverage up to
//! 1 with `flow`, and the layer is always recomputed as
//! `f(base, coverage × opacity)`. This gives stroke-level opacity
//! (overlapping dabs within one stroke never exceed `opacity`) and makes a
//! whole stroke a single undo step. Build-up tools (dodge, burn, sponge,
//! blur, sharpen, smudge, mixer brush, background eraser, color
//! replacement) modify the current pixels per dab.
//!
//! Tips are computed or sampled ([`SampledTip`]). The coverage can be
//! textured with a pattern and combined with a dual brush; color dynamics
//! give each dab its own color through a per-stroke color buffer.

mod color;
mod smart;
mod texture;
mod tip;

pub use color::{ColorDynamics, hsv_to_rgb, rgb_to_hsv};
pub use smart::{ReplaceMode, Sampling};
pub use texture::{BrushTexture, DualBrush, DualMode, TextureMode};
pub use tip::{MAX_TIP_SIDE, SampledTip};

use crate::fill::Pattern;
use crate::region::{
    Target, editable_raster, read_mask_plane, read_pixels, selection_values, write_mask_plane,
};
use engine_core::blend::{BlendMode, composite_px};
use engine_core::buffer::{ImageBuf, MaskBuf};
use engine_core::error::{EngineError, EngineResult};
use engine_core::geom::IRect;
use engine_core::ids::LayerId;
use engine_core::mask::MaskGrid;
use engine_core::pixel::{Rgba, luminosity};
use engine_core::rng::SplitMix64;
use engine_core::tile::{TILE_PIXELS, TILE_SIZE, TileCoord, tiles_in_rect};
use engine_document::Document;
use engine_document::layer::{Locks, RasterContent};
use engine_filters::blur::gaussian_blur;
use rustc_hash::FxHashMap;
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use texture::Texture;
use tip::{Dab, TipShape};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BrushTip {
    /// Diameter in document pixels. A sampled tip's longer side.
    pub diameter: f32,
    /// 0 = soft (fully feathered) … 1 = hard edge. Computed tips only.
    pub hardness: f32,
    /// Ratio of minor to major axis, `(0, 1]`.
    #[serde(default = "one")]
    pub roundness: f32,
    /// Tip rotation in degrees, counterclockwise.
    #[serde(default)]
    pub angle: f32,
    /// Dab spacing as a fraction of the diameter.
    #[serde(default = "default_spacing")]
    pub spacing: f32,
    /// Key of a registered sampled tip; `None` is the computed round tip.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sampled: Option<String>,
    #[serde(default)]
    pub flip_x: bool,
    #[serde(default)]
    pub flip_y: bool,
}

impl Default for BrushTip {
    fn default() -> Self {
        BrushTip {
            diameter: 10.0,
            hardness: 1.0,
            roundness: 1.0,
            angle: 0.0,
            spacing: 0.25,
            sampled: None,
            flip_x: false,
            flip_y: false,
        }
    }
}

impl BrushTip {
    fn is_valid(&self) -> bool {
        self.diameter.is_finite()
            && (0.5..=5000.0).contains(&self.diameter)
            && (0.0..=1.0).contains(&self.hardness)
            && (0.01..=1.0).contains(&self.roundness)
            && self.angle.is_finite()
            && (0.01..=10.0).contains(&self.spacing)
            && self
                .sampled
                .as_ref()
                .is_none_or(|k| !k.is_empty() && k.len() <= 256)
    }
}

fn one() -> f32 {
    1.0
}
fn yes() -> bool {
    true
}
fn default_spacing() -> f32 {
    0.1
}

/// What turns the tip.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AngleControl {
    #[default]
    Off,
    /// The stroke direction.
    Direction,
    /// The direction the stroke started in.
    InitialDirection,
    /// The pen's tilt direction.
    Tilt,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default)]
pub struct BrushDynamics {
    #[serde(default)]
    pub pressure_size: bool,
    #[serde(default)]
    pub pressure_opacity: bool,
    #[serde(default)]
    pub pressure_flow: bool,
    /// Minimum diameter fraction when pressure or fade controls size.
    #[serde(default)]
    pub min_size: f32,
    #[serde(default)]
    pub size_jitter: f32,
    /// Dabs over which the size fades to `min_size` (0: off).
    #[serde(default)]
    pub size_fade: u32,
    #[serde(default)]
    pub angle_jitter: f32,
    #[serde(default)]
    pub angle_control: AngleControl,
    /// Legacy form of `angle_control: tilt`.
    #[serde(default)]
    pub tilt_angle: bool,
    #[serde(default)]
    pub roundness_jitter: f32,
    /// Smallest roundness the jitter reaches.
    #[serde(default)]
    pub min_roundness: f32,
    #[serde(default)]
    pub flip_x_jitter: bool,
    #[serde(default)]
    pub flip_y_jitter: bool,
    /// Random offset perpendicular to the stroke, in diameters.
    #[serde(default)]
    pub scatter: f32,
    /// Scatter along the stroke too.
    #[serde(default)]
    pub scatter_both_axes: bool,
    /// Dabs per spacing step, 1–16 (0 counts as 1).
    #[serde(default)]
    pub count: u32,
    #[serde(default)]
    pub count_jitter: f32,
    #[serde(default)]
    pub opacity_jitter: f32,
    /// Dabs over which the opacity fades out (0: off).
    #[serde(default)]
    pub opacity_fade: u32,
    #[serde(default)]
    pub flow_jitter: f32,
    /// Dabs over which the flow fades out (0: off).
    #[serde(default)]
    pub flow_fade: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<ColorDynamics>,
}

impl BrushDynamics {
    fn is_valid(&self) -> bool {
        let unit = [
            self.min_size,
            self.size_jitter,
            self.angle_jitter,
            self.roundness_jitter,
            self.min_roundness,
            self.count_jitter,
            self.opacity_jitter,
            self.flow_jitter,
        ];
        unit.iter().all(|v| (0.0..=1.0).contains(v))
            && (0.0..=10.0).contains(&self.scatter)
            && self.count <= 16
            && [self.size_fade, self.opacity_fade, self.flow_fade]
                .iter()
                .all(|&f| f <= 100_000)
            && self.color.as_ref().is_none_or(ColorDynamics::is_valid)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum ToneRange {
    Shadows,
    #[default]
    Midtones,
    Highlights,
}

/// How the Spot Healing Brush repairs the painted area.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SpotHealMode {
    /// Synthesizes texture from patches around the area
    /// ([`crate::content_aware`]).
    #[default]
    ContentAware,
    /// Heals with the nearby area whose border matches best.
    ProximityMatch,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "kebab-case")]
pub enum StrokeKind {
    Paint,
    /// Hard-edged painting: pixels are painted fully or not at all.
    Pencil {
        /// Paint the background color when the stroke starts on the
        /// foreground color.
        #[serde(default)]
        auto_erase: bool,
    },
    Erase,
    /// Copies pixels from `source = position + offset`.
    Clone {
        offset: [f64; 2],
        #[serde(default)]
        sample_merged: bool,
    },
    /// Paints a registered pattern.
    PatternStamp {
        pattern: String,
        /// Keep the pattern anchored to the document between strokes;
        /// otherwise each stroke starts it at its first dab.
        #[serde(default = "yes")]
        aligned: bool,
    },
    /// Paints the layer as it was in a history state (the oldest
    /// retained state when `None`).
    HistoryBrush {
        #[serde(default)]
        state: Option<u64>,
    },
    /// Clone + low-frequency matching to the destination.
    Heal {
        offset: [f64; 2],
        #[serde(default)]
        sample_merged: bool,
    },
    /// Automatic repair of the painted area, applied when the stroke ends.
    SpotHeal {
        #[serde(default)]
        mode: SpotHealMode,
    },
    Dodge {
        range: ToneRange,
        exposure: f32,
    },
    Burn {
        range: ToneRange,
        exposure: f32,
    },
    Sponge {
        saturate: bool,
    },
    Blur {
        strength: f32,
    },
    Sharpen {
        strength: f32,
    },
    Smudge {
        strength: f32,
    },
    /// Paint mixed with the colors the brush picks up from the canvas.
    Mixer {
        /// How much canvas paint the brush picks up, `0–1`.
        wet: f32,
        /// How slowly the reservoir runs dry, `0–1` (1 never does).
        load: f32,
        /// Share of picked-up paint in what the brush deposits, `0–1`.
        mix: f32,
    },
    /// Erases the sampled color under the brush.
    BackgroundEraser {
        /// Largest channel difference erased, `0–1`.
        tolerance: f32,
        #[serde(default)]
        sampling: Sampling,
        /// Only pixels connected to the brush center.
        #[serde(default = "yes")]
        contiguous: bool,
        /// Never erase the foreground color.
        #[serde(default)]
        protect_foreground: bool,
    },
    /// Replaces the sampled color with the foreground color.
    ColorReplace {
        tolerance: f32,
        #[serde(default)]
        mode: ReplaceMode,
        #[serde(default)]
        sampling: Sampling,
        #[serde(default = "yes")]
        contiguous: bool,
    },
}

impl StrokeKind {
    pub fn label(&self) -> &'static str {
        match self {
            StrokeKind::Paint => "Brush Tool",
            StrokeKind::Pencil { .. } => "Pencil",
            StrokeKind::Erase => "Eraser",
            StrokeKind::Clone { .. } => "Clone Stamp",
            StrokeKind::PatternStamp { .. } => "Pattern Stamp",
            StrokeKind::HistoryBrush { .. } => "History Brush",
            StrokeKind::Heal { .. } => "Healing Brush",
            StrokeKind::SpotHeal { .. } => "Spot Healing Brush",
            StrokeKind::Dodge { .. } => "Dodge",
            StrokeKind::Burn { .. } => "Burn",
            StrokeKind::Sponge { .. } => "Sponge",
            StrokeKind::Blur { .. } => "Blur Tool",
            StrokeKind::Sharpen { .. } => "Sharpen Tool",
            StrokeKind::Smudge { .. } => "Smudge",
            StrokeKind::Mixer { .. } => "Mixer Brush",
            StrokeKind::BackgroundEraser { .. } => "Background Eraser",
            StrokeKind::ColorReplace { .. } => "Color Replacement",
        }
    }

    fn accumulates(&self) -> bool {
        matches!(
            self,
            StrokeKind::Paint
                | StrokeKind::Pencil { .. }
                | StrokeKind::Erase
                | StrokeKind::Clone { .. }
                | StrokeKind::PatternStamp { .. }
                | StrokeKind::HistoryBrush { .. }
                | StrokeKind::Heal { .. }
                | StrokeKind::SpotHeal { .. }
        )
    }

    /// Tools that paint the color (and so take color dynamics).
    fn paints_color(&self) -> bool {
        matches!(self, StrokeKind::Paint | StrokeKind::Pencil { .. })
    }

    /// Tools that only work on a layer's pixels.
    fn pixels_only(&self) -> bool {
        matches!(
            self,
            StrokeKind::PatternStamp { .. }
                | StrokeKind::HistoryBrush { .. }
                | StrokeKind::Mixer { .. }
                | StrokeKind::BackgroundEraser { .. }
                | StrokeKind::ColorReplace { .. }
        )
    }

    fn is_valid(&self) -> bool {
        let unit = |v: &f32| (0.0..=1.0).contains(v);
        match self {
            StrokeKind::PatternStamp { pattern, .. } => !pattern.is_empty() && pattern.len() <= 256,
            StrokeKind::Mixer { wet, load, mix } => [wet, load, mix].into_iter().all(unit),
            StrokeKind::BackgroundEraser { tolerance, .. }
            | StrokeKind::ColorReplace { tolerance, .. } => unit(tolerance),
            _ => true,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StrokeParams {
    pub tip: BrushTip,
    #[serde(default)]
    pub dynamics: BrushDynamics,
    pub opacity: f32,
    pub flow: f32,
    pub color: Rgba,
    /// Color used by the eraser on transparency-locked layers / masks.
    #[serde(default = "white")]
    pub background: Rgba,
    #[serde(default)]
    pub blend_mode: BlendMode,
    pub kind: StrokeKind,
    #[serde(default)]
    pub target: Target,
    /// Exponential smoothing of input positions, `[0, 0.95]`.
    #[serde(default)]
    pub smoothing: f32,
    #[serde(default)]
    pub seed: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub texture: Option<BrushTexture>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dual: Option<DualBrush>,
}

fn white() -> Rgba {
    Rgba::WHITE
}

impl StrokeParams {
    pub fn validate(&self) -> EngineResult<()> {
        let ok = self.tip.is_valid()
            && self.dynamics.is_valid()
            && self.kind.is_valid()
            && (0.0..=1.0).contains(&self.opacity)
            && (0.0..=1.0).contains(&self.flow)
            && (0.0..=0.95).contains(&self.smoothing)
            && self.texture.as_ref().is_none_or(BrushTexture::is_valid)
            && self.dual.as_ref().is_none_or(|d| {
                d.tip.is_valid() && (0.0..=10.0).contains(&d.scatter) && d.count <= 16
            });
        if !ok {
            return Err(EngineError::InvalidParameter(
                "brush parameters out of range".into(),
            ));
        }
        Ok(())
    }
}

/// Registered images a stroke uses, resolved from the keys in its
/// parameters by the caller.
#[derive(Clone, Debug, Default)]
pub struct StrokeAssets {
    pub tip: Option<Arc<SampledTip>>,
    pub dual_tip: Option<Arc<SampledTip>>,
    pub texture: Option<Pattern>,
    pub pattern: Option<Pattern>,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct StrokePoint {
    pub x: f64,
    pub y: f64,
    #[serde(default = "one")]
    pub pressure: f32,
    #[serde(default)]
    pub tilt_x: f32,
    #[serde(default)]
    pub tilt_y: f32,
}

type Tiles = FxHashMap<TileCoord, Box<[f32]>>;

#[inline]
fn tile_index(x: i32, y: i32) -> (TileCoord, usize) {
    let c = TileCoord::containing(x, y);
    let lx = (x - c.tx * TILE_SIZE) as usize;
    let ly = (y - c.ty * TILE_SIZE) as usize;
    (c, ly * TILE_SIZE as usize + lx)
}

fn tile_get(tiles: &Tiles, x: i32, y: i32) -> f32 {
    let (c, i) = tile_index(x, y);
    tiles.get(&c).map_or(0.0, |t| t[i])
}

/// Accumulates `cov` (one value per pixel of `rect`, row-major) into
/// `tiles` with "over": `a' = a + (1 − a)·cov`. With `colors`, also
/// composites `color` over the stroke's straight colors.
fn accumulate(tiles: &mut Tiles, colors: Option<(&mut Tiles, [f32; 3])>, rect: IRect, cov: &[f32]) {
    let mut colors = colors;
    let w = rect.w as usize;
    for c in tiles_in_rect(rect) {
        let tr = c.rect();
        let part = tr.intersect(&rect);
        let tile = tiles
            .entry(c)
            .or_insert_with(|| vec![0f32; TILE_PIXELS].into_boxed_slice());
        let mut ctile = colors.as_mut().map(|(t, col)| {
            (
                t.entry(c)
                    .or_insert_with(|| vec![0f32; TILE_PIXELS * 3].into_boxed_slice()),
                *col,
            )
        });
        for y in part.y..part.bottom() {
            for x in part.x..part.right() {
                let a = cov[(y - rect.y) as usize * w + (x - rect.x) as usize];
                if a <= 0.0 {
                    continue;
                }
                let idx = (y - tr.y) as usize * TILE_SIZE as usize + (x - tr.x) as usize;
                let old = tile[idx];
                let new = old + (1.0 - old) * a;
                if let Some((ct, col)) = ctile.as_mut() {
                    for k in 0..3 {
                        let o = &mut ct[idx * 3 + k];
                        *o = (*o * old * (1.0 - a) + col[k] * a) / new;
                    }
                }
                tile[idx] = new;
            }
        }
    }
}

/// An in-progress stroke. Holds an open document transaction until
/// [`Stroke::end`] or [`Stroke::cancel`].
pub struct Stroke {
    params: StrokeParams,
    layer: LayerId,
    base: Option<RasterContent>,
    /// Mask-like targets: the plane before the stroke and its offset.
    base_mask: Option<(MaskGrid, (i32, i32))>,
    locks: Locks,
    /// Per-stroke coverage, f32 tiles (accumulating tools).
    accum: Tiles,
    /// Per-stroke straight colors (color dynamics per tip), 3 f32 a pixel.
    colors: Tiles,
    /// Coverage of the dual brush's stroke.
    dual_accum: Tiles,
    tip: Option<Arc<SampledTip>>,
    dual_tip: Option<Arc<SampledTip>>,
    texture: Option<Texture>,
    pattern: Option<Pattern>,
    /// History Brush source: the layer in the chosen state.
    history: Option<RasterContent>,
    last: Option<StrokePoint>,
    smoothed: Option<(f64, f64)>,
    carry: f64,
    dual_last: Option<StrokePoint>,
    dual_carry: f64,
    /// Direction of the first segment, radians (y down).
    initial_dir: Option<f64>,
    rng: SplitMix64,
    pub dirty: IRect,
    smudge: Option<ImageBuf>,
    /// Mixer Brush: canvas paint picked up, relative to the brush center.
    pickup: Option<ImageBuf>,
    /// Mixer Brush: paint left in the reservoir, `0–1`.
    reservoir: f32,
    /// Mixer Brush: the reservoir's straight color, which takes on the
    /// canvas paint the brush mixes in.
    reservoir_color: [f32; 3],
    /// Background Eraser and Color Replacement sampled once.
    sample: Option<[f32; 3]>,
    /// Content-aware spot healing result for the stroke's area.
    healed: Option<ImageBuf>,
    dabs: u64,
}

impl Stroke {
    pub fn begin(doc: &mut Document, layer: LayerId, params: StrokeParams) -> EngineResult<Stroke> {
        Self::begin_with(doc, layer, params, StrokeAssets::default())
    }

    /// Starts a stroke whose sampled tips, texture or pattern come from
    /// `assets`.
    pub fn begin_with(
        doc: &mut Document,
        layer: LayerId,
        mut params: StrokeParams,
        assets: StrokeAssets,
    ) -> EngineResult<Stroke> {
        params.validate()?;
        let missing = |what: &str| EngineError::InvalidParameter(format!("unknown {what}"));
        if params.tip.sampled.is_some() && assets.tip.is_none() {
            return Err(missing("brush tip"));
        }
        if params
            .dual
            .as_ref()
            .is_some_and(|d| d.tip.sampled.is_some())
            && assets.dual_tip.is_none()
        {
            return Err(missing("brush tip"));
        }
        let texture = match &params.texture {
            Some(t) => Some(Texture {
                opts: t.clone(),
                pattern: assets.texture.clone().ok_or_else(|| missing("pattern"))?,
            }),
            None => None,
        };
        let pattern = match &params.kind {
            StrokeKind::PatternStamp { .. } => {
                Some(assets.pattern.clone().ok_or_else(|| missing("pattern"))?)
            }
            _ => None,
        };
        if params.kind.pixels_only() && params.target != Target::Pixels {
            return Err(EngineError::UnsupportedLayerKind(
                "this tool edits pixels only",
            ));
        }
        let locks = doc.layer(layer).map(|l| l.locks).unwrap_or_default();
        if matches!(params.kind, StrokeKind::BackgroundEraser { .. }) && locks.transparency_locked()
        {
            return Err(EngineError::InvalidParameter(
                "the Background Eraser needs a layer whose transparency is not locked".into(),
            ));
        }
        let history = match params.kind {
            StrokeKind::HistoryBrush { state } => {
                let l = doc.layer_at_state(state, layer)?.ok_or_else(|| {
                    EngineError::InvalidParameter(
                        "the layer does not exist in the History Brush's source state".into(),
                    )
                })?;
                Some(
                    l.raster()
                        .cloned()
                        .ok_or(EngineError::UnsupportedLayerKind(
                            "the layer has no pixels in the History Brush's source state",
                        ))?,
                )
            }
            _ => None,
        };
        let (base, base_mask) = match params.target {
            Target::Pixels => (Some(editable_raster(doc, layer)?.clone()), None),
            target => (None, Some(read_mask_plane(doc, layer, target)?)),
        };
        let mut rng = SplitMix64::new(params.seed ^ 0xB5);
        if params.kind.paints_color()
            && let Some(cd) = params.dynamics.color.as_ref().filter(|c| !c.per_tip)
        {
            // One color for the whole stroke.
            let (fg, bg) = (params.color, params.background);
            let c = cd.color([fg.r, fg.g, fg.b], [bg.r, bg.g, bg.b], 1.0, &mut rng);
            params.color = Rgba::new(c[0], c[1], c[2], fg.a);
            params.dynamics.color = None;
        }
        let reservoir_color = [params.color.r, params.color.g, params.color.b];
        doc.begin(params.kind.label());
        Ok(Stroke {
            params,
            layer,
            base,
            base_mask,
            locks,
            accum: Tiles::default(),
            colors: Tiles::default(),
            dual_accum: Tiles::default(),
            tip: assets.tip,
            dual_tip: assets.dual_tip,
            texture,
            pattern,
            history,
            last: None,
            smoothed: None,
            carry: 0.0,
            dual_last: None,
            dual_carry: 0.0,
            initial_dir: None,
            rng,
            dirty: IRect::EMPTY,
            smudge: None,
            pickup: None,
            reservoir: 1.0,
            reservoir_color,
            sample: None,
            healed: None,
            dabs: 0,
        })
    }

    pub fn layer(&self) -> LayerId {
        self.layer
    }

    pub fn dab_count(&self) -> u64 {
        self.dabs
    }

    fn shape(&self) -> TipShape<'_> {
        TipShape {
            hardness: self.params.tip.hardness,
            sampled: self.tip.as_deref(),
            aliased: matches!(self.params.kind, StrokeKind::Pencil { .. }),
        }
    }

    fn dual_shape(&self) -> Option<TipShape<'_>> {
        self.params.dual.as_ref().map(|d| TipShape {
            hardness: d.tip.hardness,
            sampled: self.dual_tip.as_deref(),
            aliased: false,
        })
    }

    fn accum_get(&self, x: i32, y: i32) -> f32 {
        tile_get(&self.accum, x, y)
    }

    /// The stroke's coverage at `(x, y)` with the dual brush and a
    /// per-stroke texture applied.
    fn coverage_at(&self, x: i32, y: i32) -> f32 {
        let mut c = self.accum_get(x, y);
        if c <= 0.0 {
            return 0.0;
        }
        if let Some(d) = &self.params.dual {
            c = d.mode.combine(c, tile_get(&self.dual_accum, x, y));
        }
        if let Some(t) = self.texture.as_ref().filter(|t| !t.opts.each_tip) {
            c = t.apply(c, x, y, t.opts.depth);
        }
        c
    }

    /// The stroke's straight color at `(x, y)`.
    fn color_at(&self, x: i32, y: i32) -> [f32; 3] {
        let (c, i) = tile_index(x, y);
        match self.colors.get(&c) {
            Some(t) => [t[i * 3], t[i * 3 + 1], t[i * 3 + 2]],
            None => [
                self.params.color.r,
                self.params.color.g,
                self.params.color.b,
            ],
        }
    }

    /// Adds input points; returns the region modified by this call.
    pub fn add_points(&mut self, doc: &mut Document, pts: &[StrokePoint]) -> EngineResult<IRect> {
        let mut dabs = Vec::new();
        let mut duals = Vec::new();
        for p in pts {
            if !(p.x.is_finite() && p.y.is_finite()) {
                continue;
            }
            let mut p = *p;
            p.pressure = if p.pressure.is_finite() {
                p.pressure.clamp(0.0, 1.0)
            } else {
                1.0
            };
            // Smoothing (lazy stabilizer).
            let s = self.params.smoothing as f64;
            let (sx, sy) = match self.smoothed {
                Some((ox, oy)) if s > 0.0 => {
                    (ox + (p.x - ox) * (1.0 - s), oy + (p.y - oy) * (1.0 - s))
                }
                _ => (p.x, p.y),
            };
            self.smoothed = Some((sx, sy));
            p.x = sx;
            p.y = sy;
            if self.last.is_none() {
                self.start(p);
            }
            self.place_duals(p, &mut duals);
            self.place_dabs(p, &mut dabs);
        }
        self.apply_dabs(doc, &dabs, &duals)
    }

    /// First point of the stroke: Pencil auto erase and the pattern origin.
    fn start(&mut self, p: StrokePoint) {
        let (x, y) = (p.x.floor() as i32, p.y.floor() as i32);
        if let StrokeKind::Pencil { auto_erase: true } = self.params.kind {
            let c = self.params.color;
            let on_fg = match (&self.base, &self.base_mask) {
                (Some(base), _) => {
                    read_pixels(base, IRect::new(x, y, 1, 1))
                        .ok()
                        .is_some_and(|b| {
                            let q = b.get(x, y);
                            q[3] > 0.0
                                && [c.r, c.g, c.b]
                                    .iter()
                                    .enumerate()
                                    .all(|(k, v)| (q[k] / q[3] - v).abs() <= 0.5 / 255.0)
                        })
                }
                (None, Some((grid, offset))) => MaskBuf::new(IRect::new(x, y, 1, 1), 0.0)
                    .ok()
                    .is_some_and(|mut m| {
                        grid.read_into(&mut m, *offset);
                        (m.data[0] - luminosity(c.r, c.g, c.b)).abs() <= 0.5 / 255.0
                    }),
                _ => false,
            };
            if on_fg {
                self.params.color = self.params.background;
            }
        }
        if let (StrokeKind::PatternStamp { aligned: false, .. }, Some(p)) =
            (&self.params.kind, self.pattern.as_mut())
        {
            p.offset = (x, y);
        }
    }

    fn place_dabs(&mut self, p: StrokePoint, out: &mut Vec<Dab>) {
        let Some(prev) = self.last else {
            self.emit(p, None, out);
            self.last = Some(p);
            return;
        };
        let dx = p.x - prev.x;
        let dy = p.y - prev.y;
        let len = (dx * dx + dy * dy).sqrt();
        if len < 1e-9 {
            return;
        }
        let dir = dy.atan2(dx);
        self.initial_dir.get_or_insert(dir);
        let mut t = self.carry;
        loop {
            let pr =
                prev.pressure + (p.pressure - prev.pressure) * (t / len).clamp(0.0, 1.0) as f32;
            let diam = self.diameter_at(pr);
            let step = (self.params.tip.spacing as f64 * diam as f64).max(0.5);
            if t > len {
                self.carry = t - len;
                break;
            }
            if t > 0.0 || self.dabs == 0 {
                let f = t / len;
                let q = StrokePoint {
                    x: prev.x + dx * f,
                    y: prev.y + dy * f,
                    pressure: pr,
                    tilt_x: prev.tilt_x + (p.tilt_x - prev.tilt_x) * f as f32,
                    tilt_y: prev.tilt_y + (p.tilt_y - prev.tilt_y) * f as f32,
                };
                self.emit(q, Some(dir), out);
            }
            t += step;
            if out.len() > 100_000 {
                self.carry = 0.0;
                break;
            }
        }
        self.last = Some(p);
    }

    /// The dabs of one spacing step (`count` of them).
    fn emit(&mut self, p: StrokePoint, dir: Option<f64>, out: &mut Vec<Dab>) {
        let d = &self.params.dynamics;
        let count = d.count.clamp(1, 16);
        let jitter = d.count_jitter;
        let n = if jitter > 0.0 {
            let drop = (self.rng.next_f32() * jitter * count as f32).floor() as u32;
            count.saturating_sub(drop).max(1)
        } else {
            count
        };
        for _ in 0..n {
            let dab = self.make_dab(p, dir);
            out.push(dab);
        }
    }

    /// Dual brush dabs along the segment to `p`, at the dual tip's spacing.
    fn place_duals(&mut self, p: StrokePoint, out: &mut Vec<Dab>) {
        let Some(dual) = self.params.dual.clone() else {
            return;
        };
        let step = (dual.tip.spacing as f64 * dual.tip.diameter as f64).max(0.5);
        let Some(prev) = self.dual_last else {
            self.dual_dabs(&dual, p.x, p.y, 0.0, out);
            self.dual_last = Some(p);
            self.dual_carry = step;
            return;
        };
        let (dx, dy) = (p.x - prev.x, p.y - prev.y);
        let len = (dx * dx + dy * dy).sqrt();
        if len < 1e-9 {
            return;
        }
        let dir = dy.atan2(dx);
        let mut t = self.dual_carry;
        while t <= len && out.len() <= 100_000 {
            let f = t / len;
            self.dual_dabs(&dual, prev.x + dx * f, prev.y + dy * f, dir, out);
            t += step;
        }
        self.dual_carry = (t - len).max(0.0);
        self.dual_last = Some(p);
    }

    fn dual_dabs(&mut self, dual: &DualBrush, x: f64, y: f64, dir: f64, out: &mut Vec<Dab>) {
        let d = dual.tip.diameter as f64;
        for _ in 0..dual.count.clamp(1, 16) {
            let (mut px, mut py) = (x, y);
            if dual.scatter > 0.0 {
                let off = (self.rng.next_f32() as f64 - 0.5) * 2.0 * dual.scatter as f64 * d;
                px += -dir.sin() * off;
                py += dir.cos() * off;
                if dual.both_axes {
                    let along = (self.rng.next_f32() as f64 - 0.5) * 2.0 * dual.scatter as f64 * d;
                    px += dir.cos() * along;
                    py += dir.sin() * along;
                }
            }
            out.push(Dab {
                x: px,
                y: py,
                diameter: dual.tip.diameter,
                angle: dual.tip.angle,
                roundness: dual.tip.roundness,
                flip_x: dual.tip.flip_x,
                flip_y: dual.tip.flip_y,
                flow: 1.0,
                opacity: 1.0,
                color: None,
                depth: 0.0,
            });
        }
    }

    fn diameter_at(&self, pressure: f32) -> f32 {
        let d = self.params.tip.diameter;
        if self.params.dynamics.pressure_size {
            let min = self.params.dynamics.min_size.clamp(0.0, 1.0);
            (d * (min + (1.0 - min) * pressure)).max(0.5)
        } else {
            d
        }
    }

    fn make_dab(&mut self, p: StrokePoint, dir: Option<f64>) -> Dab {
        let dynm = self.params.dynamics.clone();
        let tip = &self.params.tip;
        // Fades run from full strength at the first dab to nothing (or
        // the minimum size) after `steps` dabs.
        let index = self.dabs as f32;
        let fade = |steps: u32| {
            if steps == 0 {
                1.0
            } else {
                (1.0 - index / steps as f32).max(0.0)
            }
        };
        let mut diameter = self.diameter_at(p.pressure);
        if dynm.size_fade > 0 {
            let min = dynm.min_size;
            diameter *= min + (1.0 - min) * fade(dynm.size_fade);
        }
        let mut angle = tip.angle;
        let mut roundness = tip.roundness;
        let (mut flip_x, mut flip_y) = (tip.flip_x, tip.flip_y);
        if dynm.size_jitter > 0.0 {
            diameter *= 1.0 - dynm.size_jitter * self.rng.next_f32();
        }
        // Dabs below half a pixel fade instead of staying half a pixel wide,
        // so strokes taper to nothing.
        let tiny = (diameter / 0.5).min(1.0);
        diameter = diameter.max(0.5);
        let tilted = p.tilt_x != 0.0 || p.tilt_y != 0.0;
        // Angles are counterclockwise; directions are measured with y down.
        match dynm.angle_control {
            AngleControl::Tilt if tilted => {
                angle += -p.tilt_y.atan2(p.tilt_x).to_degrees();
            }
            AngleControl::Direction => {
                angle += -dir.unwrap_or(0.0).to_degrees() as f32;
            }
            AngleControl::InitialDirection => {
                angle += -self.initial_dir.unwrap_or(0.0).to_degrees() as f32;
            }
            _ if dynm.tilt_angle && tilted => {
                angle += -p.tilt_y.atan2(p.tilt_x).to_degrees();
            }
            _ => {}
        }
        if dynm.angle_jitter > 0.0 {
            angle += (self.rng.next_f32() - 0.5) * 360.0 * dynm.angle_jitter;
        }
        let direction = dir.unwrap_or(0.0);
        let (mut x, mut y) = (p.x, p.y);
        if dynm.scatter > 0.0 {
            let off =
                (self.rng.next_f32() as f64 - 0.5) * 2.0 * dynm.scatter as f64 * diameter as f64;
            x += -direction.sin() * off;
            y += direction.cos() * off;
        }
        let mut flow = self.params.flow;
        if dynm.pressure_flow {
            flow *= p.pressure;
        }
        let mut opacity = tiny;
        if dynm.pressure_opacity {
            opacity *= p.pressure;
        }
        if dynm.opacity_jitter > 0.0 {
            opacity *= 1.0 - dynm.opacity_jitter * self.rng.next_f32();
        }
        // Dynamics added after the first release draw their random numbers
        // last, so older settings reproduce the same strokes.
        if dynm.scatter > 0.0 && dynm.scatter_both_axes {
            let along =
                (self.rng.next_f32() as f64 - 0.5) * 2.0 * dynm.scatter as f64 * diameter as f64;
            x += direction.cos() * along;
            y += direction.sin() * along;
        }
        if dynm.roundness_jitter > 0.0 {
            roundness = (roundness * (1.0 - dynm.roundness_jitter * self.rng.next_f32()))
                .max(dynm.min_roundness)
                .max(0.01);
        }
        if dynm.flip_x_jitter && self.rng.next_f32() < 0.5 {
            flip_x = !flip_x;
        }
        if dynm.flip_y_jitter && self.rng.next_f32() < 0.5 {
            flip_y = !flip_y;
        }
        if dynm.flow_jitter > 0.0 {
            flow *= 1.0 - dynm.flow_jitter * self.rng.next_f32();
        }
        opacity *= fade(dynm.opacity_fade);
        flow *= fade(dynm.flow_fade);
        let color = match &dynm.color {
            Some(cd) if self.params.kind.paints_color() => {
                let (fg, bg) = (self.params.color, self.params.background);
                Some(cd.color(
                    [fg.r, fg.g, fg.b],
                    [bg.r, bg.g, bg.b],
                    p.pressure,
                    &mut self.rng,
                ))
            }
            _ => None,
        };
        let depth = match &self.texture {
            Some(t) if t.opts.depth_jitter > 0.0 => {
                t.opts.depth * (1.0 - t.opts.depth_jitter * self.rng.next_f32())
            }
            Some(t) => t.opts.depth,
            None => 0.0,
        };
        self.dabs += 1;
        Dab {
            x,
            y,
            diameter,
            angle,
            roundness,
            flip_x,
            flip_y,
            flow,
            opacity,
            color,
            depth,
        }
    }

    /// Coverage of a placed dab over `rect` (row-major), times flow and
    /// opacity, with a per-tip texture.
    fn dab_coverage(&self, dab: &Dab, rect: IRect) -> Vec<f32> {
        let shape = self.shape();
        let tex = self.texture.as_ref().filter(|t| t.opts.each_tip);
        let mut covs = Vec::with_capacity(rect.area() as usize);
        for y in rect.y..rect.bottom() {
            for x in rect.x..rect.right() {
                let mut c =
                    shape.coverage(dab, x as f64 + 0.5, y as f64 + 0.5) * dab.flow * dab.opacity;
                if let Some(t) = tex {
                    c = t.apply(c, x, y, dab.depth);
                }
                covs.push(c);
            }
        }
        covs
    }

    fn stamp(&mut self, dab: &Dab, canvas: IRect) -> IRect {
        let rect = self.shape().rect(dab).intersect(&canvas);
        if rect.is_empty() {
            return rect;
        }
        let covs = self.dab_coverage(dab, rect);
        let colors = dab.color.map(|c| (&mut self.colors, c));
        accumulate(&mut self.accum, colors, rect, &covs);
        rect
    }

    fn stamp_dual(&mut self, dab: &Dab, canvas: IRect) -> IRect {
        let Some(shape) = self.dual_shape() else {
            return IRect::EMPTY;
        };
        let rect = shape.rect(dab).intersect(&canvas);
        if rect.is_empty() {
            return rect;
        }
        let mut covs = Vec::with_capacity(rect.area() as usize);
        for y in rect.y..rect.bottom() {
            for x in rect.x..rect.right() {
                covs.push(shape.coverage(dab, x as f64 + 0.5, y as f64 + 0.5));
            }
        }
        accumulate(&mut self.dual_accum, None, rect, &covs);
        rect
    }

    fn apply_dabs(
        &mut self,
        doc: &mut Document,
        dabs: &[Dab],
        duals: &[Dab],
    ) -> EngineResult<IRect> {
        if dabs.is_empty() && duals.is_empty() {
            return Ok(IRect::EMPTY);
        }
        let canvas = doc.canvas_rect();
        let mut region = IRect::EMPTY;
        for d in duals {
            let r = self.stamp_dual(d, canvas);
            // Only pixels the main stroke already covers can change.
            if self.params.kind.accumulates() && !self.accum.is_empty() {
                region = region.union(&r);
            }
        }
        if self.params.kind.accumulates() {
            for d in dabs {
                region = region.union(&self.stamp(d, canvas));
            }
            if region.is_empty() {
                return Ok(region);
            }
            if !matches!(self.params.kind, StrokeKind::SpotHeal { .. }) {
                self.recompute(doc, region)?;
            }
        } else {
            for d in dabs {
                let r = self.shape().rect(d).intersect(&canvas);
                if r.is_empty() {
                    continue;
                }
                self.buildup_dab(doc, d, r)?;
                region = region.union(&r);
            }
        }
        self.dirty = self.dirty.union(&region);
        Ok(region)
    }

    /// Recomputes `region` of the layer as `f(base, accum)`.
    fn recompute(&mut self, doc: &mut Document, region: IRect) -> EngineResult<()> {
        let sel = if self.params.target.limited_by_selection() {
            selection_values(doc.selection(), region)?
        } else {
            None
        };
        let opacity = self.params.opacity;
        let w = region.w as usize;
        let per_tip_color = !self.colors.is_empty();
        match self.params.target {
            Target::Mask | Target::Selection | Target::Channel(_) => {
                let (grid, offset) = self
                    .base_mask
                    .as_ref()
                    .ok_or(EngineError::Noop("no mask"))?;
                let mut mb = MaskBuf::new(region, 0.0)?;
                grid.read_into(&mut mb, *offset);
                let bg = self.params.background;
                let erase = matches!(self.params.kind, StrokeKind::Erase);
                for (i, v) in mb.data.iter_mut().enumerate() {
                    let (x, y) = (region.x + (i % w) as i32, region.y + (i / w) as i32);
                    let cov = self.coverage_at(x, y) * opacity * sel.as_ref().map_or(1.0, |s| s[i]);
                    if cov <= 0.0 {
                        continue;
                    }
                    let paint = if erase {
                        luminosity(bg.r, bg.g, bg.b)
                    } else {
                        let c = self.color_at(x, y);
                        luminosity(c[0], c[1], c[2])
                    };
                    *v += (paint - *v) * cov;
                }
                write_mask_plane(doc, self.layer, self.params.target, &mb)?;
            }
            Target::Pixels => {
                let base = self.base.as_ref().ok_or(EngineError::Noop("no base"))?;
                let orig = read_pixels(base, region)?;
                let mut out = orig.clone();
                let source = self.source_pixels(doc, region)?;
                let color = self.params.color.premultiplied();
                let alpha = self.params.color.a;
                let bg = self.params.background.premultiplied();
                let erase_to_bg = self.locks.transparency_locked();
                for i in 0..(region.area() as usize) {
                    let (x, y) = (region.x + (i % w) as i32, region.y + (i / w) as i32);
                    let cov = self.coverage_at(x, y) * opacity * sel.as_ref().map_or(1.0, |s| s[i]);
                    if cov <= 0.0 {
                        continue;
                    }
                    let o = i * 4;
                    let b = [
                        orig.data[o],
                        orig.data[o + 1],
                        orig.data[o + 2],
                        orig.data[o + 3],
                    ];
                    let r = match &self.params.kind {
                        StrokeKind::Paint | StrokeKind::Pencil { .. } => {
                            let c = if per_tip_color {
                                let s = self.color_at(x, y);
                                [s[0] * alpha, s[1] * alpha, s[2] * alpha, alpha]
                            } else {
                                color
                            };
                            let src = [c[0] * cov, c[1] * cov, c[2] * cov, c[3] * cov];
                            composite_px(self.params.blend_mode, b, src)
                        }
                        StrokeKind::Erase => {
                            if erase_to_bg {
                                let src = [bg[0] * cov, bg[1] * cov, bg[2] * cov, bg[3] * cov];
                                composite_px(BlendMode::Normal, b, src)
                            } else {
                                let k = 1.0 - cov;
                                [b[0] * k, b[1] * k, b[2] * k, b[3] * k]
                            }
                        }
                        StrokeKind::Clone { .. }
                        | StrokeKind::Heal { .. }
                        | StrokeKind::SpotHeal { .. }
                        | StrokeKind::PatternStamp { .. }
                        | StrokeKind::HistoryBrush { .. } => {
                            let s = match &source {
                                Some(src) => [
                                    src.data[o],
                                    src.data[o + 1],
                                    src.data[o + 2],
                                    src.data[o + 3],
                                ],
                                None => b,
                            };
                            [
                                b[0] + (s[0] - b[0]) * cov,
                                b[1] + (s[1] - b[1]) * cov,
                                b[2] + (s[2] - b[2]) * cov,
                                b[3] + (s[3] - b[3]) * cov,
                            ]
                        }
                        _ => b,
                    };
                    out.data[o..o + 4].copy_from_slice(&r);
                }
                if self.locks.transparency_locked() {
                    crate::region::finish(&orig, &mut out, None, self.locks);
                }
                let l = doc.layer_mut(self.layer)?;
                if let Some(rc) = l.raster_mut() {
                    let off = rc.offset;
                    rc.pixels.write_from(&out, region, off);
                }
                doc.mark_dirty(region);
            }
        }
        Ok(())
    }

    /// Source pixels for clone, heal, pattern stamp and history brush,
    /// aligned to `region`.
    fn source_pixels(&self, doc: &Document, region: IRect) -> EngineResult<Option<ImageBuf>> {
        match &self.params.kind {
            StrokeKind::SpotHeal { .. } => {
                return self.healed.as_ref().map(|h| h.crop(region)).transpose();
            }
            StrokeKind::PatternStamp { .. } => {
                let p = self
                    .pattern
                    .as_ref()
                    .ok_or(EngineError::Noop("no pattern"))?;
                let mut b = ImageBuf::new(region)?;
                for y in region.y..region.bottom() {
                    for x in region.x..region.right() {
                        b.set(x, y, p.premul(x, y));
                    }
                }
                return Ok(Some(b));
            }
            StrokeKind::HistoryBrush { .. } => {
                let h = self
                    .history
                    .as_ref()
                    .ok_or(EngineError::Noop("no source"))?;
                return read_pixels(h, region).map(Some);
            }
            _ => {}
        }
        let (offset, merged, heal) = match &self.params.kind {
            StrokeKind::Clone {
                offset,
                sample_merged,
            } => (*offset, *sample_merged, false),
            StrokeKind::Heal {
                offset,
                sample_merged,
            } => (*offset, *sample_merged, true),
            _ => return Ok(None),
        };
        let (ox, oy) = (offset[0].round() as i32, offset[1].round() as i32);
        let sigma = (self.params.tip.diameter / 6.0).clamp(1.5, 40.0);
        let halo = if heal {
            engine_filters::blur::gaussian_halo(sigma)
        } else {
            0
        };
        let big = region.inflate(halo);
        let src_rect = big.translate(ox, oy);
        let mut src = if merged {
            engine_render::composite_region(
                doc,
                src_rect,
                &engine_render::CompositeOptions::default(),
            )?
        } else {
            let base = self.base.as_ref().ok_or(EngineError::Noop("no base"))?;
            read_pixels(base, src_rect)?
        };
        // Re-express in destination coordinates.
        src.rect = big;
        if !heal {
            return Ok(Some(src.crop(region)?));
        }
        // Healing: keep source texture, take low frequencies from the destination.
        let base = self.base.as_ref().ok_or(EngineError::Noop("no base"))?;
        let dst = read_pixels(base, big)?;
        let lo_src = gaussian_blur(&src, sigma, region)?;
        let lo_dst = gaussian_blur(&dst, sigma, region)?;
        let mut out = src.crop(region)?;
        for ((o, ls), ld) in out
            .data
            .chunks_exact_mut(4)
            .zip(lo_src.data.chunks_exact(4))
            .zip(lo_dst.data.chunks_exact(4))
        {
            o[3] = (o[3] + ld[3] - ls[3]).clamp(0.0, 1.0);
            for k in 0..3 {
                o[k] = (o[k] + ld[k] - ls[k]).clamp(0.0, o[3]);
            }
        }
        Ok(Some(out))
    }

    fn buildup_dab(&mut self, doc: &mut Document, dab: &Dab, rect: IRect) -> EngineResult<()> {
        if self.params.target != Target::Pixels {
            return Err(EngineError::UnsupportedLayerKind(
                "this tool edits pixels only",
            ));
        }
        let sel = selection_values(doc.selection(), rect)?;
        let layer = doc
            .layer(self.layer)
            .ok_or(EngineError::LayerNotFound(self.layer.0))?;
        let rc = layer
            .raster()
            .ok_or(EngineError::UnsupportedLayerKind("layer has no pixels"))?;
        let halo = 3;
        let big = rect.inflate(halo);
        let cur_big = read_pixels(rc, big)?;
        let cur = cur_big.crop(rect)?;
        let mut out = cur.clone();
        // Per-pixel strength of this dab: tip, flow, opacity, selection,
        // dual brush and texture.
        let mut covs = self.dab_coverage(dab, rect);
        let w = rect.w as usize;
        for (i, c) in covs.iter_mut().enumerate() {
            if *c <= 0.0 {
                continue;
            }
            let (x, y) = (rect.x + (i % w) as i32, rect.y + (i / w) as i32);
            *c *= self.params.opacity * sel.as_ref().map_or(1.0, |s| s[i]);
            if let Some(d) = &self.params.dual {
                *c = d.mode.combine(*c, tile_get(&self.dual_accum, x, y));
            }
        }
        match &self.params.kind {
            StrokeKind::Mixer { .. }
            | StrokeKind::BackgroundEraser { .. }
            | StrokeKind::ColorReplace { .. } => self.smart_dab(dab, &cur, &mut out, &covs)?,
            _ => self.classic_dab(dab, rect, &cur, &cur_big, &mut out, &covs)?,
        }
        crate::region::finish(&cur, &mut out, None, self.locks);
        let l = doc.layer_mut(self.layer)?;
        if let Some(rc) = l.raster_mut() {
            let off = rc.offset;
            rc.pixels.write_from(&out, rect, off);
        }
        doc.mark_dirty(rect);
        Ok(())
    }

    /// Dodge, burn, sponge, blur, sharpen and smudge.
    fn classic_dab(
        &mut self,
        dab: &Dab,
        rect: IRect,
        cur: &ImageBuf,
        cur_big: &ImageBuf,
        out: &mut ImageBuf,
        covs: &[f32],
    ) -> EngineResult<()> {
        let strength = match &self.params.kind {
            StrokeKind::Blur { strength }
            | StrokeKind::Sharpen { strength }
            | StrokeKind::Smudge { strength } => strength.clamp(0.0, 1.0),
            _ => 1.0,
        };
        let processed: Option<ImageBuf> = match &self.params.kind {
            StrokeKind::Blur { .. } => Some(gaussian_blur(cur_big, 1.2, rect)?),
            StrokeKind::Sharpen { .. } => Some(engine_filters::stylize::unsharp_mask(
                cur_big, 0.8, 1.0, 0.0, rect,
            )?),
            _ => None,
        };
        let relative = |rect: IRect| {
            IRect::new(
                rect.x - dab.x.floor() as i32,
                rect.y - dab.y.floor() as i32,
                rect.w,
                rect.h,
            )
        };
        if let StrokeKind::Smudge { .. } = self.params.kind
            && self.smudge.is_none()
        {
            let mut s = cur.clone();
            s.rect = relative(rect);
            self.smudge = Some(s);
        }
        let w = rect.w as usize;
        for (i, &cov) in covs.iter().enumerate() {
            if cov <= 0.0 {
                continue;
            }
            let (x, y) = (rect.x + (i % w) as i32, rect.y + (i / w) as i32);
            let o = i * 4;
            let p = [
                cur.data[o],
                cur.data[o + 1],
                cur.data[o + 2],
                cur.data[o + 3],
            ];
            if p[3] <= 0.0 && !matches!(self.params.kind, StrokeKind::Smudge { .. }) {
                continue;
            }
            let r = match &self.params.kind {
                StrokeKind::Dodge { range, exposure } | StrokeKind::Burn { range, exposure } => {
                    let dodge = matches!(self.params.kind, StrokeKind::Dodge { .. });
                    let a = p[3];
                    let c = [p[0] / a, p[1] / a, p[2] / a];
                    let l = luminosity(c[0], c[1], c[2]).clamp(0.0, 1.0);
                    let wgt = match range {
                        ToneRange::Shadows => (1.0 - l).powi(2),
                        ToneRange::Midtones => 4.0 * l * (1.0 - l),
                        ToneRange::Highlights => l * l,
                    };
                    let k = exposure.clamp(0.0, 1.0) * cov * wgt * 0.5;
                    let mut n = c;
                    for v in n.iter_mut() {
                        *v = if dodge {
                            *v + (1.0 - *v) * k
                        } else {
                            *v - *v * k
                        };
                    }
                    [n[0] * a, n[1] * a, n[2] * a, a]
                }
                StrokeKind::Sponge { saturate } => {
                    let a = p[3];
                    let c = [p[0] / a, p[1] / a, p[2] / a];
                    let l = luminosity(c[0], c[1], c[2]);
                    let f = if *saturate {
                        1.0 + cov * 0.5
                    } else {
                        1.0 - cov * 0.5
                    };
                    let mut n = [0f32; 3];
                    for k in 0..3 {
                        n[k] = (l + (c[k] - l) * f).clamp(0.0, 1.0);
                    }
                    [n[0] * a, n[1] * a, n[2] * a, a]
                }
                StrokeKind::Blur { .. } | StrokeKind::Sharpen { .. } => {
                    let q = processed.as_ref().map(|b| b.get(x, y)).unwrap_or(p);
                    let t = cov * strength;
                    [0, 1, 2, 3].map(|k| p[k] + (q[k] - p[k]) * t)
                }
                StrokeKind::Smudge { .. } => {
                    let pick = self
                        .smudge
                        .as_ref()
                        .map(|s| s.get_clamped(x - dab.x.floor() as i32, y - dab.y.floor() as i32))
                        .unwrap_or(p);
                    let t = cov * strength;
                    [0, 1, 2, 3].map(|k| p[k] + (pick[k] - p[k]) * t)
                }
                _ => p,
            };
            out.data[o..o + 4].copy_from_slice(&r);
        }
        if let StrokeKind::Smudge { .. } = self.params.kind {
            // The picked-up color becomes the freshly smudged pixels.
            let mut s = out.clone();
            s.rect = relative(rect);
            self.smudge = Some(s);
        }
        Ok(())
    }

    /// Mixer brush, background eraser and color replacement.
    fn smart_dab(
        &mut self,
        dab: &Dab,
        cur: &ImageBuf,
        out: &mut ImageBuf,
        covs: &[f32],
    ) -> EngineResult<()> {
        let rect = cur.rect;
        let (w, h) = (rect.w as usize, rect.h as usize);
        let straight = |p: [f32; 4]| [p[0] / p[3], p[1] / p[3], p[2] / p[3]];
        let fg = self.params.color;
        let (cx, cy) = (dab.x.floor() as i32, dab.y.floor() as i32);
        let center = cur.get(cx, cy);
        let (tolerance, sampling, contiguous, protect, replace) = match self.params.kind.clone() {
            StrokeKind::Mixer { wet, load, mix } => {
                let r = self.reservoir;
                let rc = self.reservoir_color;
                let paint = [
                    rc[0] * fg.a * r,
                    rc[1] * fg.a * r,
                    rc[2] * fg.a * r,
                    fg.a * r,
                ];
                let mut mixed_in = [0.0f32; 4];
                // The brush first picks up the canvas under it, then
                // deposits its paint mixed with what it holds.
                let old = self.pickup.take();
                let mut held = ImageBuf::new(IRect::new(rect.x - cx, rect.y - cy, rect.w, rect.h))?;
                for (i, &cov) in covs.iter().enumerate() {
                    let (x, y) = (rect.x + (i % w) as i32, rect.y + (i / w) as i32);
                    let before = old.as_ref().map_or([0.0; 4], |b| b.get(x - cx, y - cy));
                    let t = if cov > 0.0 { wet } else { 0.0 };
                    let o = i * 4;
                    for k in 0..4 {
                        held.data[o + k] = before[k] + (cur.data[o + k] - before[k]) * t;
                    }
                    if cov <= 0.0 {
                        continue;
                    }
                    let h = [
                        held.data[o],
                        held.data[o + 1],
                        held.data[o + 2],
                        held.data[o + 3],
                    ];
                    for k in 0..4 {
                        mixed_in[k] += h[k] * cov;
                    }
                    let b = smart::mixer_paint(paint, h, mix);
                    for k in 0..4 {
                        out.data[o + k] = b[k] * cov + cur.data[o + k] * (1.0 - b[3] * cov);
                    }
                }
                self.pickup = Some(held);
                // Wet paint mixes on the brush: the reservoir takes on the
                // color it picked up, in proportion to the mix.
                if mixed_in[3] > 0.0 {
                    let k = wet * mix;
                    for (c, m) in self.reservoir_color.iter_mut().zip(mixed_in) {
                        *c += (m / mixed_in[3] - *c) * k;
                    }
                }
                self.reservoir = r * (1.0 - 0.05 * (1.0 - load) * dab.flow);
                return Ok(());
            }
            StrokeKind::BackgroundEraser {
                tolerance,
                sampling,
                contiguous,
                protect_foreground,
            } => (tolerance, sampling, contiguous, protect_foreground, None),
            StrokeKind::ColorReplace {
                tolerance,
                mode,
                sampling,
                contiguous,
            } => (tolerance, sampling, contiguous, false, Some(mode)),
            _ => return Ok(()),
        };
        let sample = match sampling {
            Sampling::BackgroundSwatch => {
                let b = self.params.background;
                Some([b.r, b.g, b.b])
            }
            Sampling::Once => {
                if self.sample.is_none() && center[3] > 0.0 {
                    self.sample = Some(straight(center));
                }
                self.sample
            }
            Sampling::Continuous => (center[3] > 0.0).then(|| straight(center)),
        };
        // Nothing under the hotspot to sample: the dab does nothing.
        let Some(sample) = sample else {
            return Ok(());
        };
        let fg3 = [fg.r, fg.g, fg.b];
        let mut weights: Vec<f32> = cur
            .data
            .chunks_exact(4)
            .zip(covs)
            .map(|(p, &cov)| {
                if p[3] <= 0.0 || cov <= 0.0 {
                    return 0.0;
                }
                let c = straight([p[0], p[1], p[2], p[3]]);
                if protect && smart::match_weight(c, fg3, tolerance) > 0.0 {
                    return 0.0;
                }
                smart::match_weight(c, sample, tolerance)
            })
            .collect();
        if contiguous {
            let seed = ((cx - rect.x).max(0) as usize, (cy - rect.y).max(0) as usize);
            smart::keep_contiguous(&mut weights, w, h, seed);
        }
        for (i, (&wgt, &cov)) in weights.iter().zip(covs).enumerate() {
            if wgt <= 0.0 {
                continue;
            }
            let o = i * 4;
            let p = [
                cur.data[o],
                cur.data[o + 1],
                cur.data[o + 2],
                cur.data[o + 3],
            ];
            let r = match replace {
                Some(mode) => smart::replace_color(p, fg3, mode, cov * wgt),
                None => smart::background_erase(p, sample, cov * wgt),
            };
            out.data[o..o + 4].copy_from_slice(&r);
        }
        Ok(())
    }

    /// Finishes the stroke (one undo step). Spot healing runs here.
    pub fn end(mut self, doc: &mut Document) -> EngineResult<IRect> {
        if matches!(self.params.kind, StrokeKind::SpotHeal { .. })
            && !self.dirty.is_empty()
            && let Err(e) = self.spot_heal(doc)
        {
            doc.rollback();
            return Err(e);
        }
        doc.commit();
        Ok(self.dirty)
    }

    pub fn cancel(self, doc: &mut Document) {
        doc.rollback();
    }

    fn spot_heal(&mut self, doc: &mut Document) -> EngineResult<()> {
        let region = self.dirty.intersect(&doc.canvas_rect());
        match self.params.kind {
            StrokeKind::SpotHeal {
                mode: SpotHealMode::ContentAware,
            } => self.spot_heal_content_aware(doc, region),
            _ => self.spot_heal_proximity(doc, region),
        }
    }

    /// Content-aware spot healing: synthesizes the painted area from
    /// patches in a band around it.
    fn spot_heal_content_aware(&mut self, doc: &mut Document, region: IRect) -> EngineResult<()> {
        let canvas = doc.canvas_rect();
        let base = self.base.as_ref().ok_or(EngineError::Noop("no base"))?;
        let band = (2.0 * self.params.tip.diameter).ceil() as i32;
        let band = band.max(region.w.max(region.h)).max(24);
        let rect = region.inflate(band).intersect(&canvas);
        if rect.area() as usize > crate::content_aware::MAX_PIXELS {
            return Err(EngineError::InvalidParameter(
                "area too large for content-aware healing".into(),
            ));
        }
        let mut buf = read_pixels(base, rect)?;
        let w = rect.w as usize;
        let hole: Vec<bool> = (0..rect.area() as usize)
            .map(|i| self.accum_get(rect.x + (i % w) as i32, rect.y + (i / w) as i32) > 0.0)
            .collect();
        let mut px: Vec<[f32; 4]> = buf
            .data
            .chunks_exact(4)
            .map(|c| [c[0], c[1], c[2], c[3]])
            .collect();
        let source = vec![true; px.len()];
        crate::content_aware::complete(
            &mut px,
            w,
            rect.h as usize,
            &hole,
            &source,
            self.params.seed,
        )?;
        for (d, p) in buf.data.chunks_exact_mut(4).zip(&px) {
            d.copy_from_slice(p);
        }
        self.healed = Some(buf.crop(region)?);
        self.recompute(doc, region)
    }

    /// Proximity match: searches a ring of candidate offsets for the source
    /// patch whose border best matches the destination border, then heals.
    fn spot_heal_proximity(&mut self, doc: &mut Document, region: IRect) -> EngineResult<()> {
        let canvas = doc.canvas_rect();
        let base = self
            .base
            .as_ref()
            .ok_or(EngineError::Noop("no base"))?
            .clone();
        let size = region.w.max(region.h).max(4);
        let ring = region.inflate(2);
        let dst = read_pixels(&base, ring)?;
        let mut best: Option<((i32, i32), f32)> = None;
        for dist in [1.2f64, 1.6, 2.2] {
            for k in 0..16 {
                let a = k as f64 / 16.0 * std::f64::consts::TAU;
                let ox = (a.cos() * dist * size as f64).round() as i32;
                let oy = (a.sin() * dist * size as f64).round() as i32;
                let src_rect = ring.translate(ox, oy);
                if !canvas.contains_rect(&src_rect) {
                    continue;
                }
                let src = read_pixels(&base, src_rect)?;
                // Compare only the border ring (outside the painted area).
                let mut err = 0f32;
                let mut n = 0f32;
                let w = ring.w as usize;
                for i in 0..(ring.area() as usize) {
                    let (x, y) = (ring.x + (i % w) as i32, ring.y + (i / w) as i32);
                    if self.accum_get(x, y) > 0.0 {
                        continue;
                    }
                    for c in 0..4 {
                        let d = dst.data[i * 4 + c] - src.data[i * 4 + c];
                        err += d * d;
                    }
                    n += 1.0;
                }
                let score = if n > 0.0 { err / n } else { f32::MAX };
                if best.is_none_or(|(_, s)| score < s) {
                    best = Some(((ox, oy), score));
                }
            }
        }
        let Some(((ox, oy), _)) = best else {
            return Ok(());
        };
        self.params.kind = StrokeKind::Heal {
            offset: [ox as f64, oy as f64],
            sample_merged: false,
        };
        self.recompute(doc, region)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use engine_core::pixel::BitDepth;

    fn params(kind: StrokeKind) -> StrokeParams {
        StrokeParams {
            tip: BrushTip {
                diameter: 10.0,
                hardness: 1.0,
                roundness: 1.0,
                angle: 0.0,
                spacing: 0.1,
                ..BrushTip::default()
            },
            dynamics: BrushDynamics::default(),
            opacity: 1.0,
            flow: 1.0,
            color: Rgba::new(1.0, 0.0, 0.0, 1.0),
            background: Rgba::WHITE,
            blend_mode: BlendMode::Normal,
            kind,
            target: Target::Pixels,
            smoothing: 0.0,
            seed: 1,
            texture: None,
            dual: None,
        }
    }

    fn doc_with_layer() -> (Document, LayerId) {
        let mut doc = Document::new("t", 200, 100, BitDepth::U8).expect("doc");
        let id = doc
            .transact("l", |d| d.new_raster_layer("L", None))
            .expect("layer");
        (doc, id)
    }

    fn pt(x: f64, y: f64) -> StrokePoint {
        StrokePoint {
            x,
            y,
            pressure: 1.0,
            tilt_x: 0.0,
            tilt_y: 0.0,
        }
    }

    fn px(doc: &Document, id: LayerId, x: i32, y: i32) -> [u8; 4] {
        doc.layer(id)
            .and_then(|l| l.raster())
            .map(|r| r.pixels.pixel(x, y).to_u8())
            .unwrap_or([0; 4])
    }

    #[test]
    fn content_aware_spot_heal_removes_a_blemish() {
        let (mut doc, id) = doc_with_layer();
        let mut b = ImageBuf::new(IRect::new(0, 0, 200, 100)).expect("buf");
        for y in 0..100 {
            for x in 0..200 {
                let v = if (y / 4) % 2 == 0 { 0.8 } else { 0.3 };
                b.set(x, y, [v, v, v, 1.0]);
            }
        }
        for y in 47..54 {
            for x in 97..104 {
                b.set(x, y, [1.0, 0.0, 0.0, 1.0]);
            }
        }
        doc.transact("px", |d| {
            d.layer_mut(id)?
                .raster_mut()
                .expect("raster")
                .pixels
                .write_from(&b, b.rect, (0, 0));
            Ok(())
        })
        .expect("setup");
        let kind = StrokeKind::SpotHeal {
            mode: SpotHealMode::ContentAware,
        };
        // A brush comfortably larger than the blemish, as one would use.
        let mut p = params(kind);
        p.tip.diameter = 16.0;
        let mut s = Stroke::begin(&mut doc, id, p).expect("begin");
        s.add_points(&mut doc, &[pt(100.0, 50.0), pt(100.5, 50.0)])
            .expect("points");
        s.end(&mut doc).expect("end");
        for y in 47..54 {
            for x in 97..104 {
                let p = px(&doc, id, x, y);
                assert_eq!(p[0], p[1], "blemish left at {x},{y}: {p:?}");
                let want = if (y / 4) % 2 == 0 { 204 } else { 77 };
                assert!((i32::from(p[0]) - want).abs() <= 4, "{x},{y}: {p:?}");
            }
        }
    }

    #[test]
    fn stroke_paints_continuous_line_and_is_one_undo_step() {
        let (mut doc, id) = doc_with_layer();
        let mut s = Stroke::begin(&mut doc, id, params(StrokeKind::Paint)).expect("begin");
        // Fast movement: two far-apart points must still produce a gapless line.
        s.add_points(&mut doc, &[pt(10.0, 50.0), pt(190.0, 50.0)])
            .expect("points");
        s.end(&mut doc).expect("end");
        for x in 10..190 {
            assert_eq!(px(&doc, id, x, 50), [255, 0, 0, 255], "gap at {x}");
        }
        assert_eq!(px(&doc, id, 100, 40), [0, 0, 0, 0]);
        assert_eq!(doc.history().len(), 2);
        doc.undo();
        assert_eq!(px(&doc, id, 100, 50), [0, 0, 0, 0]);
    }

    #[test]
    fn stroke_opacity_is_not_exceeded_by_overlap() {
        let (mut doc, id) = doc_with_layer();
        let mut p = params(StrokeKind::Paint);
        p.opacity = 0.5;
        p.tip.spacing = 0.02;
        let mut s = Stroke::begin(&mut doc, id, p).expect("begin");
        s.add_points(
            &mut doc,
            &[
                pt(50.0, 50.0),
                pt(52.0, 50.0),
                pt(50.0, 50.0),
                pt(52.0, 50.0),
            ],
        )
        .expect("points");
        s.end(&mut doc).expect("end");
        let a = px(&doc, id, 51, 50)[3];
        assert!((126..=129).contains(&a), "{a}");
    }

    #[test]
    fn eraser_and_soft_brush() {
        let (mut doc, id) = doc_with_layer();
        let mut s = Stroke::begin(&mut doc, id, params(StrokeKind::Paint)).expect("begin");
        s.add_points(&mut doc, &[pt(20.0, 50.0), pt(180.0, 50.0)])
            .expect("pts");
        s.end(&mut doc).expect("end");
        let mut s = Stroke::begin(&mut doc, id, params(StrokeKind::Erase)).expect("begin");
        s.add_points(&mut doc, &[pt(100.0, 50.0)]).expect("pts");
        s.end(&mut doc).expect("end");
        assert_eq!(px(&doc, id, 100, 50)[3], 0);
        assert_eq!(px(&doc, id, 30, 50)[3], 255);
        // Soft brush: center opaque, falloff towards the edge.
        let mut p = params(StrokeKind::Paint);
        p.tip.hardness = 0.0;
        p.tip.diameter = 40.0;
        let mut s = Stroke::begin(&mut doc, id, p).expect("begin");
        s.add_points(&mut doc, &[pt(60.0, 20.0)]).expect("pts");
        s.end(&mut doc).expect("end");
        let center = px(&doc, id, 60, 20)[3];
        let mid = px(&doc, id, 70, 20)[3];
        assert!(center > 240 && mid > 40 && mid < 220, "{center} {mid}");
    }

    #[test]
    fn selection_restricts_painting() {
        let (mut doc, id) = doc_with_layer();
        doc.transact("sel", |d| {
            let mut m = engine_core::mask::MaskGrid::new(0);
            m.fill_rect(IRect::new(0, 0, 100, 100), 255);
            d.set_selection(engine_document::Selection { mask: Some(m) })
        })
        .expect("sel");
        let mut s = Stroke::begin(&mut doc, id, params(StrokeKind::Paint)).expect("begin");
        s.add_points(&mut doc, &[pt(20.0, 50.0), pt(180.0, 50.0)])
            .expect("pts");
        s.end(&mut doc).expect("end");
        assert_eq!(px(&doc, id, 50, 50)[3], 255);
        assert_eq!(px(&doc, id, 150, 50)[3], 0);
    }

    #[test]
    fn clone_stamp_copies_source() {
        let (mut doc, id) = doc_with_layer();
        let mut s = Stroke::begin(&mut doc, id, params(StrokeKind::Paint)).expect("begin");
        s.add_points(&mut doc, &[pt(20.0, 20.0)]).expect("pts");
        s.end(&mut doc).expect("end");
        let mut p = params(StrokeKind::Clone {
            offset: [-80.0, -30.0],
            sample_merged: false,
        });
        p.tip.diameter = 20.0;
        let mut s = Stroke::begin(&mut doc, id, p).expect("begin");
        s.add_points(&mut doc, &[pt(100.0, 50.0)]).expect("pts");
        s.end(&mut doc).expect("end");
        assert_eq!(px(&doc, id, 100, 50), [255, 0, 0, 255]);
    }

    #[test]
    fn invalid_params_rejected() {
        let (mut doc, id) = doc_with_layer();
        let mut p = params(StrokeKind::Paint);
        p.tip.diameter = f32::NAN;
        assert!(Stroke::begin(&mut doc, id, p).is_err());
        assert!(!doc.in_transaction());
    }

    /// Fills `rect` of the layer with an opaque color, as one history step.
    fn fill(doc: &mut Document, id: LayerId, rect: IRect, c: [f32; 3]) {
        doc.transact("fill", |d| {
            let mut b = ImageBuf::new(rect)?;
            b.fill([c[0], c[1], c[2], 1.0]);
            let rc = d
                .layer_mut(id)?
                .raster_mut()
                .ok_or(EngineError::Noop("no pixels"))?;
            let off = rc.offset;
            rc.pixels.write_from(&b, rect, off);
            d.mark_dirty(rect);
            Ok(())
        })
        .expect("fill");
    }

    fn stroke(
        doc: &mut Document,
        id: LayerId,
        p: StrokeParams,
        assets: StrokeAssets,
        pts: &[StrokePoint],
    ) {
        let mut s = Stroke::begin_with(doc, id, p, assets).expect("begin");
        s.add_points(doc, pts).expect("points");
        s.end(doc).expect("end");
    }

    #[test]
    fn sampled_tips_paint_their_shape() {
        let (mut doc, id) = doc_with_layer();
        // A ring: painted border, empty center.
        let n = 20usize;
        let ring = (0..n * n)
            .map(|i| {
                let (x, y) = ((i % n) as f32 - 9.5, (i / n) as f32 - 9.5);
                let d = (x * x + y * y).sqrt();
                if (6.0..9.5).contains(&d) { 255 } else { 0 }
            })
            .collect();
        let tip = Arc::new(SampledTip::new(n as u32, n as u32, ring).expect("tip"));
        let mut p = params(StrokeKind::Paint);
        p.tip.diameter = 40.0;
        p.tip.sampled = Some("ring".into());
        let assets = StrokeAssets {
            tip: Some(tip),
            ..StrokeAssets::default()
        };
        assert!(
            Stroke::begin(&mut doc, id, p.clone()).is_err(),
            "the tip must be resolved"
        );
        stroke(&mut doc, id, p, assets, &[pt(100.0, 50.0)]);
        assert_eq!(px(&doc, id, 100, 50)[3], 0, "center stays empty");
        assert_eq!(
            px(&doc, id, 100, 34),
            [255, 0, 0, 255],
            "the ring is painted"
        );
        assert_eq!(px(&doc, id, 100, 28)[3], 0);
    }

    #[test]
    fn pencil_is_aliased_and_auto_erases() {
        let (mut doc, id) = doc_with_layer();
        let mut p = params(StrokeKind::Pencil { auto_erase: true });
        p.tip.diameter = 9.0;
        p.background = Rgba::new(0.0, 0.0, 1.0, 1.0);
        stroke(
            &mut doc,
            id,
            p.clone(),
            StrokeAssets::default(),
            &[pt(50.0, 50.0), pt(80.0, 50.0)],
        );
        for x in 40..90 {
            for y in 40..60 {
                let a = px(&doc, id, x, y)[3];
                assert!(a == 0 || a == 255, "({x}, {y}) has alpha {a}");
            }
        }
        assert_eq!(px(&doc, id, 60, 50), [255, 0, 0, 255]);
        // Starting on the foreground color paints the background color.
        stroke(
            &mut doc,
            id,
            p,
            StrokeAssets::default(),
            &[pt(60.0, 50.0), pt(60.0, 60.0)],
        );
        assert_eq!(px(&doc, id, 60, 55), [0, 0, 255, 255]);
    }

    #[test]
    fn color_dynamics_vary_per_tip_or_per_stroke() {
        let hue = |per_tip| ColorDynamics {
            per_tip,
            fg_bg_jitter: 0.0,
            fg_bg_pressure: false,
            hue_jitter: 1.0,
            saturation_jitter: 0.0,
            brightness_jitter: 0.0,
            purity: 0.0,
        };
        let colors = |per_tip: bool| {
            let (mut doc, id) = doc_with_layer();
            let mut p = params(StrokeKind::Paint);
            p.tip.spacing = 1.0;
            p.dynamics.color = Some(hue(per_tip));
            stroke(
                &mut doc,
                id,
                p,
                StrokeAssets::default(),
                &[pt(10.0, 50.0), pt(190.0, 50.0)],
            );
            let mut set: Vec<[u8; 4]> =
                (10..190).step_by(10).map(|x| px(&doc, id, x, 50)).collect();
            set.sort();
            set.dedup();
            set
        };
        assert!(colors(true).len() > 5);
        let one = colors(false);
        assert_eq!(one.len(), 1);
        assert_ne!(one[0], [255, 0, 0, 255]);
    }

    #[test]
    fn dual_brush_and_texture_shape_the_stroke() {
        let line = [pt(20.0, 50.0), pt(180.0, 50.0)];
        let painted = |doc: &Document, id| {
            (20..180)
                .flat_map(|x| (40..60).map(move |y| (x, y)))
                .filter(|&(x, y)| px(doc, id, x, y)[3] > 0)
                .count()
        };
        let (mut plain, id) = doc_with_layer();
        stroke(
            &mut plain,
            id,
            params(StrokeKind::Paint),
            StrokeAssets::default(),
            &line,
        );
        let full = painted(&plain, id);

        // A small, sparse dual tip leaves gaps in the main stroke.
        let (mut dual, id) = doc_with_layer();
        let mut p = params(StrokeKind::Paint);
        p.dual = Some(DualBrush {
            tip: BrushTip {
                diameter: 3.0,
                spacing: 4.0,
                ..BrushTip::default()
            },
            mode: DualMode::Multiply,
            scatter: 0.0,
            both_axes: false,
            count: 1,
        });
        stroke(&mut dual, id, p, StrokeAssets::default(), &line);
        let with_dual = painted(&dual, id);
        assert!(
            with_dual > 0 && with_dual < full / 2,
            "{with_dual} of {full}"
        );

        // Vertical stripes: paint only shows on the white columns.
        let stripes = Pattern::new(2, 1, vec![0, 0, 0, 255, 255, 255, 255, 255]).expect("pattern");
        let (mut tex, id) = doc_with_layer();
        let mut p = params(StrokeKind::Paint);
        p.texture = Some(BrushTexture {
            pattern: "stripes".into(),
            scale: 1.0,
            brightness: 0.0,
            contrast: 0.0,
            mode: TextureMode::Multiply,
            depth: 1.0,
            depth_jitter: 0.0,
            invert: false,
            each_tip: false,
        });
        let assets = StrokeAssets {
            texture: Some(stripes),
            ..StrokeAssets::default()
        };
        assert!(Stroke::begin(&mut tex, id, p.clone()).is_err());
        stroke(&mut tex, id, p, assets, &line);
        assert_eq!(px(&tex, id, 100, 50)[3], 0);
        assert_eq!(px(&tex, id, 101, 50), [255, 0, 0, 255]);
    }

    #[test]
    fn pattern_stamp_and_history_brush() {
        let (mut doc, id) = doc_with_layer();
        let checker = Pattern::new(
            2,
            2,
            vec![
                255, 255, 255, 255, 0, 0, 0, 255, //
                0, 0, 0, 255, 255, 255, 255, 255,
            ],
        )
        .expect("pattern");
        let mut p = params(StrokeKind::PatternStamp {
            pattern: "checker".into(),
            aligned: true,
        });
        p.tip.diameter = 20.0;
        let assets = StrokeAssets {
            pattern: Some(checker),
            ..StrokeAssets::default()
        };
        stroke(&mut doc, id, p, assets, &[pt(50.0, 50.0)]);
        assert_eq!(px(&doc, id, 50, 50), [255, 255, 255, 255]);
        assert_eq!(px(&doc, id, 51, 50), [0, 0, 0, 255]);

        // The History Brush paints the layer back to an earlier state.
        let painted = doc.history().state_id();
        fill(&mut doc, id, IRect::new(0, 0, 200, 100), [0.0, 1.0, 0.0]);
        let mut h = params(StrokeKind::HistoryBrush {
            state: Some(painted),
        });
        h.tip.diameter = 20.0;
        stroke(&mut doc, id, h, StrokeAssets::default(), &[pt(50.0, 50.0)]);
        assert_eq!(px(&doc, id, 50, 50), [255, 255, 255, 255]);
        assert_eq!(px(&doc, id, 51, 50), [0, 0, 0, 255]);
        assert_eq!(px(&doc, id, 150, 50), [0, 255, 0, 255]);
        // Right after it was created, the layer was empty.
        let created = doc.history().state_ids()[1];
        let mut empty = params(StrokeKind::HistoryBrush {
            state: Some(created),
        });
        empty.tip.diameter = 20.0;
        stroke(
            &mut doc,
            id,
            empty,
            StrokeAssets::default(),
            &[pt(150.0, 50.0)],
        );
        assert_eq!(px(&doc, id, 150, 50)[3], 0);
        // The oldest state comes before the layer existed.
        let oldest = params(StrokeKind::HistoryBrush { state: None });
        assert!(Stroke::begin(&mut doc, id, oldest).is_err());
        let gone = params(StrokeKind::HistoryBrush { state: Some(9999) });
        assert!(Stroke::begin(&mut doc, id, gone).is_err());
        // Pixel-only tools refuse masks and channels.
        let mut on_mask = params(StrokeKind::HistoryBrush { state: None });
        on_mask.target = Target::Selection;
        assert!(Stroke::begin(&mut doc, id, on_mask).is_err());
    }

    #[test]
    fn mixer_brush_blends_with_the_canvas() {
        let (mut doc, id) = doc_with_layer();
        fill(&mut doc, id, IRect::new(0, 0, 100, 100), [0.0, 0.0, 1.0]);
        let mut p = params(StrokeKind::Mixer {
            wet: 1.0,
            load: 1.0,
            mix: 0.5,
        });
        p.tip.diameter = 20.0;
        stroke(
            &mut doc,
            id,
            p,
            StrokeAssets::default(),
            &[pt(20.0, 50.0), pt(80.0, 50.0)],
        );
        let start = px(&doc, id, 22, 50);
        assert!(
            start[0] > 60 && start[2] > 60,
            "red mixed with blue: {start:?}"
        );
        // Further on, the brush carries more and more of the blue it mixed in.
        let end = px(&doc, id, 75, 50);
        assert!(end[2] > start[2], "{start:?} then {end:?}");
        // Dry brush (no pickup): plain paint.
        let mut dry = params(StrokeKind::Mixer {
            wet: 0.0,
            load: 1.0,
            mix: 0.5,
        });
        dry.tip.diameter = 20.0;
        stroke(
            &mut doc,
            id,
            dry,
            StrokeAssets::default(),
            &[pt(20.0, 20.0), pt(80.0, 20.0)],
        );
        assert_eq!(px(&doc, id, 50, 20), [255, 0, 0, 255]);
        // A small load runs dry along the stroke.
        let mut thin = params(StrokeKind::Mixer {
            wet: 0.0,
            load: 0.0,
            mix: 0.0,
        });
        thin.tip.diameter = 10.0;
        stroke(
            &mut doc,
            id,
            thin,
            StrokeAssets::default(),
            &[pt(110.0, 80.0), pt(190.0, 80.0)],
        );
        assert!(px(&doc, id, 112, 80)[3] > px(&doc, id, 185, 80)[3]);
    }

    #[test]
    fn background_eraser_and_color_replacement_follow_the_sample() {
        let (mut doc, id) = doc_with_layer();
        // Blue background, a red bar at x 100..110.
        fill(&mut doc, id, IRect::new(0, 0, 200, 100), [0.0, 0.0, 1.0]);
        fill(&mut doc, id, IRect::new(100, 0, 10, 100), [1.0, 0.0, 0.0]);
        let mut p = params(StrokeKind::BackgroundEraser {
            tolerance: 0.2,
            sampling: Sampling::Once,
            contiguous: false,
            protect_foreground: false,
        });
        p.tip.diameter = 40.0;
        stroke(
            &mut doc,
            id,
            p,
            StrokeAssets::default(),
            &[pt(90.0, 50.0), pt(120.0, 50.0)],
        );
        assert_eq!(px(&doc, id, 95, 50)[3], 0, "blue erased");
        assert_eq!(px(&doc, id, 105, 50), [255, 0, 0, 255], "red kept");
        assert_eq!(px(&doc, id, 50, 50), [0, 0, 255, 255], "outside the brush");

        // Contiguous erasing stops at the red bar.
        let (mut doc, id) = doc_with_layer();
        fill(&mut doc, id, IRect::new(0, 0, 200, 100), [0.0, 0.0, 1.0]);
        fill(&mut doc, id, IRect::new(100, 0, 4, 100), [1.0, 0.0, 0.0]);
        let mut p = params(StrokeKind::BackgroundEraser {
            tolerance: 0.2,
            sampling: Sampling::Continuous,
            contiguous: true,
            protect_foreground: false,
        });
        p.tip.diameter = 30.0;
        stroke(&mut doc, id, p, StrokeAssets::default(), &[pt(95.0, 50.0)]);
        assert_eq!(px(&doc, id, 95, 50)[3], 0);
        assert_eq!(px(&doc, id, 106, 50), [0, 0, 255, 255]);

        // Color Replacement turns the red bar green and leaves blue alone.
        let (mut doc, id) = doc_with_layer();
        fill(&mut doc, id, IRect::new(0, 0, 200, 100), [0.0, 0.0, 1.0]);
        fill(&mut doc, id, IRect::new(100, 0, 10, 100), [1.0, 0.0, 0.0]);
        let mut p = params(StrokeKind::ColorReplace {
            tolerance: 0.3,
            mode: ReplaceMode::Color,
            sampling: Sampling::BackgroundSwatch,
            contiguous: false,
        });
        p.color = Rgba::new(0.0, 1.0, 0.0, 1.0);
        p.background = Rgba::new(1.0, 0.0, 0.0, 1.0);
        p.tip.diameter = 40.0;
        stroke(&mut doc, id, p, StrokeAssets::default(), &[pt(105.0, 50.0)]);
        let c = px(&doc, id, 105, 50);
        assert!(c[1] > c[0] && c[1] > c[2], "{c:?}");
        assert_eq!(px(&doc, id, 95, 50), [0, 0, 255, 255]);
    }

    #[test]
    fn count_and_fade_shape_the_dabs() {
        let (mut doc, id) = doc_with_layer();
        let mut p = params(StrokeKind::Paint);
        p.dynamics.count = 3;
        let mut s = Stroke::begin(&mut doc, id, p).expect("begin");
        s.add_points(&mut doc, &[pt(20.0, 50.0), pt(30.0, 50.0)])
            .expect("pts");
        assert_eq!(s.dab_count() % 3, 0);
        s.end(&mut doc).expect("end");

        let (mut doc, id) = doc_with_layer();
        let mut p = params(StrokeKind::Paint);
        p.dynamics.size_fade = 40;
        stroke(
            &mut doc,
            id,
            p,
            StrokeAssets::default(),
            &[pt(20.0, 50.0), pt(180.0, 50.0)],
        );
        assert_eq!(px(&doc, id, 22, 53)[3], 255, "full size at the start");
        assert_eq!(px(&doc, id, 150, 50)[3], 0, "faded out");
        assert!(
            StrokeParams {
                dynamics: BrushDynamics {
                    count: 17,
                    ..BrushDynamics::default()
                },
                ..params(StrokeKind::Paint)
            }
            .validate()
            .is_err()
        );
    }
}
