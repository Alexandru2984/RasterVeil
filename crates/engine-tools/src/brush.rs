//! Brush engine: dab placement, dynamics, stroke accumulation and the
//! brush-based tools (paint, erase, mask painting, clone stamp, healing,
//! dodge/burn/sponge, blur/sharpen, smudge).
//!
//! Accumulating tools (paint, erase, clone, heal) keep a per-stroke coverage
//! buffer: dabs build coverage up to 1 with `flow`, and the layer is always
//! recomputed as `f(base, coverage × opacity)`. This gives stroke-level
//! opacity (overlapping dabs within one stroke never exceed `opacity`) and
//! makes a whole stroke a single undo step. Build-up tools (dodge, burn,
//! sponge, blur, sharpen, smudge) modify the current pixels per dab.

use crate::region::{Target, editable_raster, read_pixels, selection_values};
use engine_core::blend::{BlendMode, composite_px};
use engine_core::buffer::{ImageBuf, MaskBuf};
use engine_core::error::{EngineError, EngineResult};
use engine_core::geom::IRect;
use engine_core::ids::LayerId;
use engine_core::pixel::{Rgba, luminosity};
use engine_core::rng::SplitMix64;
use engine_core::tile::{TILE_PIXELS, TILE_SIZE, TileCoord, tiles_in_rect};
use engine_document::Document;
use engine_document::layer::{LayerMask, Locks, RasterContent};
use engine_filters::blur::gaussian_blur;
use rustc_hash::FxHashMap;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BrushTip {
    /// Diameter in document pixels.
    pub diameter: f32,
    /// 0 = soft (fully feathered) … 1 = hard edge.
    pub hardness: f32,
    /// Ratio of minor to major axis, `(0, 1]`.
    #[serde(default = "one")]
    pub roundness: f32,
    /// Tip rotation in degrees.
    #[serde(default)]
    pub angle: f32,
    /// Dab spacing as a fraction of the diameter.
    #[serde(default = "default_spacing")]
    pub spacing: f32,
}

fn one() -> f32 {
    1.0
}
fn default_spacing() -> f32 {
    0.1
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default)]
pub struct BrushDynamics {
    #[serde(default)]
    pub pressure_size: bool,
    #[serde(default)]
    pub pressure_opacity: bool,
    #[serde(default)]
    pub pressure_flow: bool,
    /// Minimum diameter fraction when pressure controls size.
    #[serde(default)]
    pub min_size: f32,
    #[serde(default)]
    pub size_jitter: f32,
    #[serde(default)]
    pub angle_jitter: f32,
    #[serde(default)]
    pub opacity_jitter: f32,
    /// Random offset perpendicular to the stroke, in diameters.
    #[serde(default)]
    pub scatter: f32,
    /// Use pen tilt (azimuth) as tip angle.
    #[serde(default)]
    pub tilt_angle: bool,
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
    Erase,
    /// Copies pixels from `source = position + offset`.
    Clone {
        offset: [f64; 2],
        #[serde(default)]
        sample_merged: bool,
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
}

impl StrokeKind {
    pub fn label(&self) -> &'static str {
        match self {
            StrokeKind::Paint => "Brush Tool",
            StrokeKind::Erase => "Eraser",
            StrokeKind::Clone { .. } => "Clone Stamp",
            StrokeKind::Heal { .. } => "Healing Brush",
            StrokeKind::SpotHeal { .. } => "Spot Healing Brush",
            StrokeKind::Dodge { .. } => "Dodge",
            StrokeKind::Burn { .. } => "Burn",
            StrokeKind::Sponge { .. } => "Sponge",
            StrokeKind::Blur { .. } => "Blur Tool",
            StrokeKind::Sharpen { .. } => "Sharpen Tool",
            StrokeKind::Smudge { .. } => "Smudge",
        }
    }

    fn accumulates(&self) -> bool {
        matches!(
            self,
            StrokeKind::Paint
                | StrokeKind::Erase
                | StrokeKind::Clone { .. }
                | StrokeKind::Heal { .. }
                | StrokeKind::SpotHeal { .. }
        )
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
}

fn white() -> Rgba {
    Rgba::WHITE
}

impl StrokeParams {
    pub fn validate(&self) -> EngineResult<()> {
        let t = &self.tip;
        let ok = t.diameter.is_finite()
            && (0.5..=5000.0).contains(&t.diameter)
            && (0.0..=1.0).contains(&t.hardness)
            && t.roundness.is_finite()
            && (0.01..=1.0).contains(&t.roundness)
            && t.angle.is_finite()
            && t.spacing.is_finite()
            && (0.01..=10.0).contains(&t.spacing)
            && (0.0..=1.0).contains(&self.opacity)
            && (0.0..=1.0).contains(&self.flow)
            && (0.0..=0.95).contains(&self.smoothing);
        if !ok {
            return Err(EngineError::InvalidParameter(
                "brush parameters out of range".into(),
            ));
        }
        Ok(())
    }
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

struct Dab {
    x: f64,
    y: f64,
    diameter: f32,
    angle: f32,
    flow: f32,
    opacity: f32,
}

/// An in-progress stroke. Holds an open document transaction until
/// [`Stroke::end`] or [`Stroke::cancel`].
pub struct Stroke {
    params: StrokeParams,
    layer: LayerId,
    base: Option<RasterContent>,
    base_mask: Option<LayerMask>,
    locks: Locks,
    /// Per-stroke coverage, f32 tiles (accumulating tools).
    accum: FxHashMap<TileCoord, Box<[f32]>>,
    /// Effective opacity per stroke (pressure may lower it per dab; we keep the max).
    last: Option<StrokePoint>,
    smoothed: Option<(f64, f64)>,
    carry: f64,
    rng: SplitMix64,
    pub dirty: IRect,
    smudge: Option<ImageBuf>,
    /// Content-aware spot healing result for the stroke's area.
    healed: Option<ImageBuf>,
    dabs: u64,
}

impl Stroke {
    pub fn begin(doc: &mut Document, layer: LayerId, params: StrokeParams) -> EngineResult<Stroke> {
        params.validate()?;
        let l = doc
            .layer(layer)
            .ok_or(EngineError::LayerNotFound(layer.0))?;
        let locks = l.locks;
        let (base, base_mask) = match params.target {
            Target::Pixels => (Some(editable_raster(doc, layer)?.clone()), None),
            Target::Mask => {
                let m = l
                    .mask
                    .clone()
                    .ok_or(EngineError::InvalidParameter("layer has no mask".into()))?;
                (None, Some(m))
            }
        };
        doc.begin(params.kind.label());
        let seed = params.seed;
        Ok(Stroke {
            params,
            layer,
            base,
            base_mask,
            locks,
            accum: FxHashMap::default(),
            last: None,
            smoothed: None,
            carry: 0.0,
            rng: SplitMix64::new(seed ^ 0xB5),
            dirty: IRect::EMPTY,
            smudge: None,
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

    /// Adds input points; returns the region modified by this call.
    pub fn add_points(&mut self, doc: &mut Document, pts: &[StrokePoint]) -> EngineResult<IRect> {
        let mut dabs = Vec::new();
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
            self.place_dabs(p, &mut dabs);
        }
        self.apply_dabs(doc, &dabs)
    }

    fn place_dabs(&mut self, p: StrokePoint, out: &mut Vec<Dab>) {
        let Some(prev) = self.last else {
            out.push(self.make_dab(p, 0.0));
            self.last = Some(p);
            return;
        };
        let dx = p.x - prev.x;
        let dy = p.y - prev.y;
        let len = (dx * dx + dy * dy).sqrt();
        if len < 1e-9 {
            return;
        }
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
                let dir = dy.atan2(dx);
                out.push(self.make_dab(q, dir));
            }
            t += step;
            if out.len() > 100_000 {
                self.carry = 0.0;
                break;
            }
        }
        self.last = Some(p);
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

    fn make_dab(&mut self, p: StrokePoint, direction: f64) -> Dab {
        let dynm = self.params.dynamics.clone();
        let mut diameter = self.diameter_at(p.pressure);
        if dynm.size_jitter > 0.0 {
            diameter *= 1.0 - dynm.size_jitter.clamp(0.0, 1.0) * self.rng.next_f32();
            diameter = diameter.max(0.5);
        }
        let mut angle = self.params.tip.angle;
        if dynm.tilt_angle && (p.tilt_x != 0.0 || p.tilt_y != 0.0) {
            angle = p.tilt_y.atan2(p.tilt_x).to_degrees();
        }
        if dynm.angle_jitter > 0.0 {
            angle += (self.rng.next_f32() - 0.5) * 360.0 * dynm.angle_jitter.clamp(0.0, 1.0);
        }
        let mut x = p.x;
        let mut y = p.y;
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
        let mut opacity = 1.0;
        if dynm.pressure_opacity {
            opacity *= p.pressure;
        }
        if dynm.opacity_jitter > 0.0 {
            opacity *= 1.0 - dynm.opacity_jitter.clamp(0.0, 1.0) * self.rng.next_f32();
        }
        self.dabs += 1;
        Dab {
            x,
            y,
            diameter,
            angle,
            flow,
            opacity,
        }
    }

    /// Coverage of a dab at pixel center `(px, py)`.
    fn dab_coverage(&self, dab: &Dab, px: f64, py: f64) -> f32 {
        let r = dab.diameter as f64 / 2.0;
        let (s, c) = (dab.angle as f64).to_radians().sin_cos();
        let dx = px - dab.x;
        let dy = py - dab.y;
        let u = dx * c + dy * s;
        let v = (-dx * s + dy * c) / self.params.tip.roundness.max(0.01) as f64;
        let d = (u * u + v * v).sqrt();
        if r < 0.75 {
            // Tiny brushes: approximate area coverage.
            return (1.0 - (d / 0.75)).clamp(0.0, 1.0) as f32 * (r / 0.75).min(1.0) as f32;
        }
        let edge = (r - d + 0.5).clamp(0.0, 1.0) as f32;
        if edge <= 0.0 {
            return 0.0;
        }
        let h = self.params.tip.hardness.clamp(0.0, 1.0) as f64;
        let inner = r * h;
        let soft = if d <= inner {
            1.0
        } else {
            let t = ((d - inner) / (r - inner).max(1e-6)).clamp(0.0, 1.0);
            1.0 - t * t * (3.0 - 2.0 * t)
        };
        soft as f32 * edge
    }

    fn dab_rect(dab: &Dab) -> IRect {
        let r = dab.diameter as f64 / 2.0 + 1.0;
        IRect::from_ltrb(
            (dab.x - r).floor() as i32,
            (dab.y - r).floor() as i32,
            (dab.x + r).ceil() as i32,
            (dab.y + r).ceil() as i32,
        )
    }

    fn accum_get(&self, x: i32, y: i32) -> f32 {
        let c = TileCoord::containing(x, y);
        match self.accum.get(&c) {
            Some(t) => {
                let lx = (x - c.tx * TILE_SIZE) as usize;
                let ly = (y - c.ty * TILE_SIZE) as usize;
                t[ly * TILE_SIZE as usize + lx]
            }
            None => 0.0,
        }
    }

    fn stamp(&mut self, dab: &Dab, canvas: IRect) -> IRect {
        let rect = Self::dab_rect(dab).intersect(&canvas);
        for c in tiles_in_rect(rect) {
            let tr = c.rect();
            let part = tr.intersect(&rect);
            let mut covs = Vec::with_capacity(part.area() as usize);
            for y in part.y..part.bottom() {
                for x in part.x..part.right() {
                    covs.push(
                        self.dab_coverage(dab, x as f64 + 0.5, y as f64 + 0.5)
                            * dab.flow
                            * dab.opacity,
                    );
                }
            }
            let tile = self
                .accum
                .entry(c)
                .or_insert_with(|| vec![0f32; TILE_PIXELS].into_boxed_slice());
            let mut i = 0;
            for y in part.y..part.bottom() {
                for x in part.x..part.right() {
                    let idx = (y - tr.y) as usize * TILE_SIZE as usize + (x - tr.x) as usize;
                    let a = covs[i];
                    tile[idx] += (1.0 - tile[idx]) * a;
                    i += 1;
                }
            }
        }
        rect
    }

    fn apply_dabs(&mut self, doc: &mut Document, dabs: &[Dab]) -> EngineResult<IRect> {
        if dabs.is_empty() {
            return Ok(IRect::EMPTY);
        }
        let canvas = doc.canvas_rect();
        if self.params.kind.accumulates() {
            let mut region = IRect::EMPTY;
            for d in dabs {
                region = region.union(&self.stamp(d, canvas));
            }
            if region.is_empty() {
                return Ok(region);
            }
            if !matches!(self.params.kind, StrokeKind::SpotHeal { .. }) {
                self.recompute(doc, region)?;
            }
            self.dirty = self.dirty.union(&region);
            Ok(region)
        } else {
            let mut region = IRect::EMPTY;
            for d in dabs {
                let r = Self::dab_rect(d).intersect(&canvas);
                if r.is_empty() {
                    continue;
                }
                self.buildup_dab(doc, d, r)?;
                region = region.union(&r);
            }
            self.dirty = self.dirty.union(&region);
            Ok(region)
        }
    }

    /// Recomputes `region` of the layer as `f(base, accum)`.
    fn recompute(&mut self, doc: &mut Document, region: IRect) -> EngineResult<()> {
        let sel = selection_values(doc.selection(), region)?;
        let opacity = self.params.opacity;
        let w = region.w as usize;
        match self.params.target {
            Target::Mask => {
                let base = self
                    .base_mask
                    .as_ref()
                    .ok_or(EngineError::Noop("no mask"))?;
                let mut mb = MaskBuf::new(region, 0.0)?;
                base.grid.read_into(&mut mb, base.offset);
                let paint = match self.params.kind {
                    StrokeKind::Erase => luminosity(
                        self.params.background.r,
                        self.params.background.g,
                        self.params.background.b,
                    ),
                    _ => luminosity(
                        self.params.color.r,
                        self.params.color.g,
                        self.params.color.b,
                    ),
                };
                for (i, v) in mb.data.iter_mut().enumerate() {
                    let (x, y) = (region.x + (i % w) as i32, region.y + (i / w) as i32);
                    let cov = self.accum_get(x, y) * opacity * sel.as_ref().map_or(1.0, |s| s[i]);
                    *v += (paint - *v) * cov;
                }
                let l = doc.layer_mut(self.layer)?;
                if let Some(m) = l.mask.as_mut() {
                    let off = m.offset;
                    m.grid.write_from(&mb, region, off);
                }
                doc.mark_dirty(region);
            }
            Target::Pixels => {
                let base = self.base.as_ref().ok_or(EngineError::Noop("no base"))?;
                let orig = read_pixels(base, region)?;
                let mut out = orig.clone();
                let source = self.source_pixels(doc, region)?;
                let color = self.params.color.premultiplied();
                let bg = self.params.background.premultiplied();
                let erase_to_bg = self.locks.transparency_locked();
                for i in 0..(region.area() as usize) {
                    let (x, y) = (region.x + (i % w) as i32, region.y + (i / w) as i32);
                    let cov = self.accum_get(x, y) * opacity * sel.as_ref().map_or(1.0, |s| s[i]);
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
                        StrokeKind::Paint => {
                            let src = [
                                color[0] * cov,
                                color[1] * cov,
                                color[2] * cov,
                                color[3] * cov,
                            ];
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
                        | StrokeKind::SpotHeal { .. } => {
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

    /// Source pixels for clone/heal, aligned to `region`.
    fn source_pixels(&self, doc: &Document, region: IRect) -> EngineResult<Option<ImageBuf>> {
        if let StrokeKind::SpotHeal { .. } = self.params.kind {
            return self.healed.as_ref().map(|h| h.crop(region)).transpose();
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
        if self.params.target == Target::Mask {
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
        let strength_of = |k: &StrokeKind| match k {
            StrokeKind::Blur { strength }
            | StrokeKind::Sharpen { strength }
            | StrokeKind::Smudge { strength } => strength.clamp(0.0, 1.0),
            _ => 1.0,
        };
        let strength = strength_of(&self.params.kind);
        let processed: Option<ImageBuf> = match &self.params.kind {
            StrokeKind::Blur { .. } => Some(gaussian_blur(&cur_big, 1.2, rect)?),
            StrokeKind::Sharpen { .. } => Some(engine_filters::stylize::unsharp_mask(
                &cur_big, 0.8, 1.0, 0.0, rect,
            )?),
            _ => None,
        };
        if let StrokeKind::Smudge { .. } = self.params.kind
            && self.smudge.is_none()
        {
            let mut s = cur.clone();
            s.rect = IRect::new(
                rect.x - dab.x.floor() as i32,
                rect.y - dab.y.floor() as i32,
                rect.w,
                rect.h,
            );
            self.smudge = Some(s);
        }
        let w = rect.w as usize;
        for i in 0..rect.area() as usize {
            let (x, y) = (rect.x + (i % w) as i32, rect.y + (i / w) as i32);
            let cov = self.dab_coverage(dab, x as f64 + 0.5, y as f64 + 0.5)
                * dab.flow
                * self.params.opacity
                * dab.opacity
                * sel.as_ref().map_or(1.0, |s| s[i]);
            if cov <= 0.0 {
                continue;
            }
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
                    [
                        p[0] + (q[0] - p[0]) * t,
                        p[1] + (q[1] - p[1]) * t,
                        p[2] + (q[2] - p[2]) * t,
                        p[3] + (q[3] - p[3]) * t,
                    ]
                }
                StrokeKind::Smudge { .. } => {
                    let pick = self
                        .smudge
                        .as_ref()
                        .map(|s| s.get_clamped(x - dab.x.floor() as i32, y - dab.y.floor() as i32))
                        .unwrap_or(p);
                    let t = cov * strength;
                    [
                        p[0] + (pick[0] - p[0]) * t,
                        p[1] + (pick[1] - p[1]) * t,
                        p[2] + (pick[2] - p[2]) * t,
                        p[3] + (pick[3] - p[3]) * t,
                    ]
                }
                _ => p,
            };
            out.data[o..o + 4].copy_from_slice(&r);
        }
        if let StrokeKind::Smudge { .. } = self.params.kind {
            // The picked-up color becomes the freshly smudged pixels.
            let mut s = out.clone();
            s.rect = IRect::new(
                rect.x - dab.x.floor() as i32,
                rect.y - dab.y.floor() as i32,
                rect.w,
                rect.h,
            );
            self.smudge = Some(s);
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
}
