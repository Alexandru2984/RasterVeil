//! Image ▸ Apply Image and Image ▸ Calculations: channel arithmetic between
//! layers, channels and documents of the same pixel size.
//!
//! Sources are resolved into owned, copy-on-write planes before the target
//! changes, so a source may be the target itself (or the merged image that
//! contains it) and still reads the state before the operation, as in
//! Photoshop.

use crate::apply::process_region;
use crate::channels::{CompositeChannel, extract_composite_channel, new_channel};
use crate::region::{Target, write_mask_plane};
use crate::select::apply_selection;
use engine_color::ColorSpace;
use engine_color::lab::LabConverter;
use engine_core::blend::{BlendMode, composite_px};
use engine_core::buffer::{ImageBuf, MaskBuf};
use engine_core::error::{EngineError, EngineResult};
use engine_core::geom::IRect;
use engine_core::ids::LayerId;
use engine_core::mask::MaskGrid;
use engine_core::tile::TileGrid;
use engine_document::Document;
use engine_document::layer::LayerKind;
use engine_document::mode::{CmykSettings, ImageMode};
use engine_filters::Halo;
use engine_selection::CombineMode;
use serde::{Deserialize, Serialize};

/// A channel of a source.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SourceChannel {
    /// The color image (Apply Image only; single-channel targets take its gray).
    Rgb,
    Red,
    Green,
    Blue,
    /// CIE L* lightness.
    Lightness,
    /// CIE a* axis.
    LabA,
    /// CIE b* axis.
    LabB,
    /// CMYK cyan ink.
    Cyan,
    /// CMYK magenta ink.
    Magenta,
    /// CMYK yellow ink.
    Yellow,
    /// CMYK black ink.
    Black,
    /// Luminosity of the color image.
    Gray,
    /// The layer's transparency.
    Transparency,
    /// The document's selection.
    Selection,
    /// The layer's mask.
    Mask,
    /// An alpha channel, by id.
    Alpha(u32),
}

/// Where a source comes from inside its document.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct SourceSpec {
    /// A layer; `None` for the merged image.
    #[serde(default)]
    pub layer: Option<LayerId>,
    pub channel: SourceChannel,
    #[serde(default)]
    pub invert: bool,
}

/// How a source combines with what is under it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum CalcBlend {
    /// `(base + source) / scale + offset`.
    Add,
    /// `(base − source) / scale + offset`.
    Subtract,
    #[serde(untagged)]
    Mode(BlendMode),
}

/// Blending options shared by Apply Image and Calculations.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct CalcOptions {
    pub blend: CalcBlend,
    pub opacity: f32,
    /// Add and Subtract: divisor, 1–2.
    #[serde(default = "one")]
    pub scale: f32,
    /// Add and Subtract: added after scaling, in levels (−255–255).
    #[serde(default)]
    pub offset: f32,
}

fn one() -> f32 {
    1.0
}

impl CalcOptions {
    fn validate(&self) -> EngineResult<()> {
        if !(0.0..=1.0).contains(&self.opacity)
            || !(1.0..=2.0).contains(&self.scale)
            || !(-255.0..=255.0).contains(&self.offset)
        {
            return Err(EngineError::InvalidParameter(
                "opacity must be 0–100 %, scale 1–2 and offset −255–255".into(),
            ));
        }
        Ok(())
    }

    /// Blends `src` (premultiplied) over `base` (premultiplied), with the
    /// source's alpha already scaled by opacity and mask.
    fn blend(&self, base: [f32; 4], src: [f32; 4]) -> [f32; 4] {
        match self.blend {
            CalcBlend::Mode(mode) => composite_px(mode, base, src),
            CalcBlend::Add | CalcBlend::Subtract => {
                // Separable blend with the W3C compositing formula:
                // co = cs·αs·(1 − αb) + αs·αb·B(cb, cs) + cb·αb·(1 − αs).
                let (k, a) = (src[3], base[3]);
                if k <= 0.0 {
                    return base;
                }
                let off = self.offset / 255.0;
                let mut out = [0.0; 4];
                for i in 0..3 {
                    let sv = src[i] / k;
                    let bv = if a > 0.0 { base[i] / a } else { 0.0 };
                    let r = match self.blend {
                        CalcBlend::Add => (bv + sv) / self.scale + off,
                        _ => (bv - sv) / self.scale + off,
                    }
                    .clamp(0.0, 1.0);
                    out[i] = sv * k * (1.0 - a) + k * a * r + base[i] * (1.0 - k);
                }
                out[3] = k + a * (1.0 - k);
                out
            }
        }
    }
}

/// A resolved source: owned, so the target can change while it is read.
#[derive(Clone, Debug)]
pub enum SourcePlane {
    Pixels {
        grid: TileGrid,
        offset: (i32, i32),
        channel: SourceChannel,
        space: ColorSpace,
        cmyk: CmykSettings,
        invert: bool,
    },
    Plane {
        grid: MaskGrid,
        offset: (i32, i32),
        invert: bool,
    },
}

/// Size a source must have: the target document's canvas.
pub fn check_size(source: &Document, target: &Document) -> EngineResult<()> {
    if (source.width(), source.height()) != (target.width(), target.height()) {
        return Err(EngineError::InvalidParameter(format!(
            "the source document is {}×{} pixels; it must be the same size as the target ({}×{})",
            source.width(),
            source.height(),
            target.width(),
            target.height()
        )));
    }
    Ok(())
}

/// Renders `doc`'s merged image (or a layer without stored pixels) into a
/// tile grid at the document's depth.
fn render_grid(doc: &Document, layer: Option<LayerId>) -> EngineResult<TileGrid> {
    let canvas = doc.canvas_rect();
    let mut grid = TileGrid::new(doc.depth());
    let step = 1024;
    let mut y = 0;
    while y < canvas.h {
        let mut x = 0;
        while x < canvas.w {
            let r = IRect::new(x, y, step.min(canvas.w - x), step.min(canvas.h - y));
            let buf = match layer {
                None => engine_render::composite_region(
                    doc,
                    r,
                    &engine_render::CompositeOptions::default(),
                )?,
                Some(id) => {
                    let l = doc.layer(id).ok_or(EngineError::LayerNotFound(id.0))?;
                    engine_render::composite::layer_content(
                        doc,
                        l,
                        r,
                        &engine_render::CompositeOptions::default(),
                    )?
                    .ok_or_else(|| {
                        EngineError::InvalidParameter(
                            "an adjustment layer has no pixels to use as a source".into(),
                        )
                    })?
                }
            };
            grid.write_from(&buf, r, (0, 0));
            x += step;
        }
        y += step;
    }
    Ok(grid)
}

impl SourcePlane {
    /// Resolves `spec` in `doc` (the source document).
    pub fn resolve(doc: &Document, spec: &SourceSpec) -> EngineResult<SourcePlane> {
        let layer = match spec.layer {
            Some(id) => Some(doc.layer(id).ok_or(EngineError::LayerNotFound(id.0))?),
            None => None,
        };
        let plane = |grid: MaskGrid, offset| SourcePlane::Plane {
            grid,
            offset,
            invert: spec.invert,
        };
        match spec.channel {
            SourceChannel::Selection => {
                let grid = doc
                    .selection()
                    .mask
                    .clone()
                    .unwrap_or_else(|| MaskGrid::new(0));
                Ok(plane(grid, (0, 0)))
            }
            SourceChannel::Alpha(id) => {
                let ch = doc.channel(id).ok_or_else(|| {
                    EngineError::InvalidParameter("the alpha channel no longer exists".into())
                })?;
                Ok(plane(ch.mask.clone(), (0, 0)))
            }
            SourceChannel::Mask => {
                let m = layer.and_then(|l| l.mask.as_ref()).ok_or_else(|| {
                    EngineError::InvalidParameter("the source layer has no layer mask".into())
                })?;
                Ok(plane(m.grid.clone(), m.offset))
            }
            channel => {
                if channel == SourceChannel::Transparency && layer.is_none() {
                    return Err(EngineError::InvalidParameter(
                        "Transparency needs a source layer, not the merged image".into(),
                    ));
                }
                let (grid, offset) = match layer {
                    Some(l) => match (&l.kind, l.pixel_content()) {
                        (LayerKind::Raster(_), Some(r))
                        | (LayerKind::Text(_), Some(r))
                        | (LayerKind::Shape(_), Some(r))
                        | (LayerKind::SmartObject(_), Some(r)) => (r.pixels.clone(), r.offset),
                        _ => (render_grid(doc, Some(l.id))?, (0, 0)),
                    },
                    None => (render_grid(doc, None)?, (0, 0)),
                };
                let cmyk = match doc.mode() {
                    ImageMode::Cmyk(s) => *s,
                    _ => CmykSettings::default(),
                };
                Ok(SourcePlane::Pixels {
                    grid,
                    offset,
                    channel,
                    space: doc.color_space,
                    cmyk,
                    invert: spec.invert,
                })
            }
        }
    }

    /// Whether the source is a color image (and not one channel).
    fn is_color(&self) -> bool {
        matches!(
            self,
            SourcePlane::Pixels {
                channel: SourceChannel::Rgb,
                ..
            }
        )
    }

    /// Premultiplied RGBA for `rect`. Single channels come back as an
    /// opaque gray. Transparent areas of color sources count as black in
    /// channel values, as in Load Selection from a channel.
    fn read(&self, rect: IRect) -> EngineResult<ImageBuf> {
        let mut b = ImageBuf::new(rect)?;
        match self {
            SourcePlane::Plane {
                grid,
                offset,
                invert,
            } => {
                let mut m = MaskBuf::new(rect, 0.0)?;
                grid.read_into(&mut m, *offset);
                for (p, v) in b.data.chunks_exact_mut(4).zip(m.data) {
                    let v = if *invert { 1.0 - v } else { v };
                    p.copy_from_slice(&[v, v, v, 1.0]);
                }
            }
            SourcePlane::Pixels {
                grid,
                offset,
                channel,
                space,
                cmyk,
                invert,
            } => {
                let lab = LabConverter::new(*space);
                grid.read_into(&mut b, *offset);
                for p in b.data.chunks_exact_mut(4) {
                    if *channel == SourceChannel::Rgb {
                        if *invert {
                            // Invert the straight color, keep the alpha.
                            for i in 0..3 {
                                p[i] = p[3] - p[i];
                            }
                        }
                        continue;
                    }
                    let v = match channel {
                        SourceChannel::Red => p[0],
                        SourceChannel::Green => p[1],
                        SourceChannel::Blue => p[2],
                        SourceChannel::Lightness => {
                            extract_composite_channel(p, CompositeChannel::Lightness, &lab, *cmyk)
                        }
                        SourceChannel::LabA => {
                            extract_composite_channel(p, CompositeChannel::LabA, &lab, *cmyk)
                        }
                        SourceChannel::LabB => {
                            extract_composite_channel(p, CompositeChannel::LabB, &lab, *cmyk)
                        }
                        SourceChannel::Cyan => {
                            extract_composite_channel(p, CompositeChannel::Cyan, &lab, *cmyk)
                        }
                        SourceChannel::Magenta => {
                            extract_composite_channel(p, CompositeChannel::Magenta, &lab, *cmyk)
                        }
                        SourceChannel::Yellow => {
                            extract_composite_channel(p, CompositeChannel::Yellow, &lab, *cmyk)
                        }
                        SourceChannel::Black => {
                            extract_composite_channel(p, CompositeChannel::Black, &lab, *cmyk)
                        }
                        SourceChannel::Transparency => p[3],
                        _ => 0.299 * p[0] + 0.587 * p[1] + 0.114 * p[2],
                    }
                    .clamp(0.0, 1.0);
                    let v = if *invert { 1.0 - v } else { v };
                    p.copy_from_slice(&[v, v, v, 1.0]);
                }
            }
        }
        Ok(b)
    }

    /// One gray value a pixel (luminosity for color sources).
    fn read_gray(&self, rect: IRect) -> EngineResult<Vec<f32>> {
        let b = self.read(rect)?;
        Ok(b.data
            .chunks_exact(4)
            .map(|p| {
                if self.is_color() {
                    (0.299 * p[0] + 0.587 * p[1] + 0.114 * p[2]).clamp(0.0, 1.0)
                } else {
                    p[0]
                }
            })
            .collect())
    }
}

/// Apply Image: blends `source` into a layer's pixels or a mask, alpha
/// channel or Quick Mask, limited by the selection and by `mask`.
pub fn apply_image(
    doc: &mut Document,
    id: LayerId,
    target: Target,
    source: &SourcePlane,
    mask: Option<&SourcePlane>,
    opts: CalcOptions,
    preserve_transparency: bool,
) -> EngineResult<IRect> {
    opts.validate()?;
    let canvas = doc.canvas_rect();
    let region = if doc.selection().is_active() && target.limited_by_selection() {
        doc.selection().bounds(canvas).intersect(&canvas)
    } else {
        canvas
    };
    if region.is_empty() {
        return Err(EngineError::Noop("the selection is empty"));
    }
    let plane = target != Target::Pixels;
    doc.transact("Apply Image", |d| {
        process_region(
            d,
            id,
            target,
            region,
            Halo::Pixels(0),
            true,
            &|input, out| {
                let base = input.crop(out)?;
                let src = source.read(out)?;
                let gray = if plane && source.is_color() {
                    Some(source.read_gray(out)?)
                } else {
                    None
                };
                let m = match mask {
                    Some(m) => Some(m.read_gray(out)?),
                    None => None,
                };
                let mut res = base.clone();
                for (i, (r, (b, s))) in res
                    .data
                    .chunks_exact_mut(4)
                    .zip(base.data.chunks_exact(4).zip(src.data.chunks_exact(4)))
                    .enumerate()
                {
                    let k = opts.opacity * m.as_ref().map_or(1.0, |m| m[i]);
                    let mut s = [s[0], s[1], s[2], s[3]];
                    if let Some(g) = &gray {
                        s = [g[i], g[i], g[i], 1.0];
                    }
                    let s = [s[0] * k, s[1] * k, s[2] * k, s[3] * k];
                    let b = [b[0], b[1], b[2], b[3]];
                    let mut o = opts.blend(b, s);
                    if plane {
                        // Masks and channels are one gray plane.
                        o = [o[0], o[0], o[0], 1.0];
                    } else if preserve_transparency {
                        let a = b[3];
                        let na = o[3];
                        for v in o.iter_mut().take(3) {
                            *v = if na > 0.0 { *v / na * a } else { 0.0 };
                        }
                        o[3] = a;
                    }
                    r.copy_from_slice(&o);
                }
                Ok(res)
            },
        )
    })
}

/// Where Calculations puts its result.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum CalcResult {
    NewChannel,
    Selection,
}

/// Calculations: `source1` blended over `source2`, both as gray channels,
/// into a mask of the canvas.
pub fn calculate(
    canvas: IRect,
    source1: &SourcePlane,
    source2: &SourcePlane,
    mask: Option<&SourcePlane>,
    opts: CalcOptions,
) -> EngineResult<MaskGrid> {
    opts.validate()?;
    let mut grid = MaskGrid::new(0);
    let step = 1024;
    let mut y = 0;
    while y < canvas.h {
        let mut x = 0;
        while x < canvas.w {
            let r = IRect::new(x, y, step.min(canvas.w - x), step.min(canvas.h - y));
            let top = source1.read_gray(r)?;
            let bottom = source2.read_gray(r)?;
            let m = match mask {
                Some(m) => Some(m.read_gray(r)?),
                None => None,
            };
            let mut out = MaskBuf::new(r, 0.0)?;
            for (i, v) in out.data.iter_mut().enumerate() {
                let k = opts.opacity * m.as_ref().map_or(1.0, |m| m[i]);
                let o = opts.blend(
                    [bottom[i], bottom[i], bottom[i], 1.0],
                    [top[i] * k, top[i] * k, top[i] * k, k],
                );
                *v = o[0].clamp(0.0, 1.0);
            }
            grid.write_from(&out, r, (0, 0));
            x += step;
        }
        y += step;
    }
    Ok(grid)
}

/// Calculations into the document: a new alpha channel or the selection.
pub fn calculations(
    doc: &mut Document,
    source1: &SourcePlane,
    source2: &SourcePlane,
    mask: Option<&SourcePlane>,
    opts: CalcOptions,
    result: CalcResult,
) -> EngineResult<Option<u32>> {
    let canvas = doc.canvas_rect();
    let grid = calculate(canvas, source1, source2, mask, opts)?;
    match result {
        CalcResult::Selection => {
            apply_selection(doc, "Calculations", grid, CombineMode::Replace, 0.0)?;
            Ok(None)
        }
        CalcResult::NewChannel => doc.transact("Calculations", |d| {
            let ch = new_channel(d, None)?;
            let mut buf = MaskBuf::new(canvas, 0.0)?;
            grid.read_into(&mut buf, (0, 0));
            let layer = d.active_layer.unwrap_or(LayerId(0));
            write_mask_plane(d, layer, Target::Channel(ch), &buf)?;
            Ok(Some(ch))
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use engine_core::pixel::BitDepth;

    /// 8 × 4 document: the left half of layer "A" is red, the right half
    /// blue; layer "B" is half-transparent green everywhere.
    fn doc() -> (Document, LayerId, LayerId) {
        let mut d = Document::new("c", 8, 4, BitDepth::F32).expect("doc");
        let (a, b) = d
            .transact("setup", |d| {
                let a = d.new_raster_layer("A", None)?;
                let mut buf = ImageBuf::new(IRect::new(0, 0, 8, 4))?;
                for y in 0..4 {
                    for x in 0..8 {
                        let c = if x < 4 {
                            [1.0, 0.0, 0.0, 1.0]
                        } else {
                            [0.0, 0.0, 1.0, 1.0]
                        };
                        buf.set(x, y, c);
                    }
                }
                d.layer_mut(a)?
                    .raster_mut()
                    .expect("raster")
                    .pixels
                    .write_from(&buf, buf.rect, (0, 0));
                let b = d.new_raster_layer("B", None)?;
                buf.fill([0.0, 0.5, 0.0, 0.5]);
                d.layer_mut(b)?
                    .raster_mut()
                    .expect("raster")
                    .pixels
                    .write_from(&buf, buf.rect, (0, 0));
                Ok((a, b))
            })
            .expect("setup");
        (d, a, b)
    }

    fn px(d: &Document, id: LayerId, x: i32, y: i32) -> [f32; 4] {
        let p = d
            .layer(id)
            .expect("ok")
            .raster()
            .expect("ok")
            .pixels
            .pixel(x, y);
        [p.r, p.g, p.b, p.a]
    }

    fn opts(blend: CalcBlend) -> CalcOptions {
        CalcOptions {
            blend,
            opacity: 1.0,
            scale: 1.0,
            offset: 0.0,
        }
    }

    #[test]
    fn apply_image_blends_a_channel_into_a_layer() {
        let (mut d, a, _) = doc();
        // The red channel of A, multiplied into A: red stays, blue goes black.
        let src = SourcePlane::resolve(
            &d,
            &SourceSpec {
                layer: Some(a),
                channel: SourceChannel::Red,
                invert: false,
            },
        )
        .expect("ok");
        apply_image(
            &mut d,
            a,
            Target::Pixels,
            &src,
            None,
            opts(CalcBlend::Mode(BlendMode::Multiply)),
            false,
        )
        .expect("ok");
        assert_eq!(px(&d, a, 1, 1), [1.0, 0.0, 0.0, 1.0]);
        assert_eq!(px(&d, a, 6, 1), [0.0, 0.0, 0.0, 1.0]);
        assert_eq!(d.history().labels().last().copied(), Some("Apply Image"));
    }

    #[test]
    fn apply_image_reads_the_merged_image_before_the_change() {
        let (mut d, a, _) = doc();
        // Merged: B (half green) over A. Normal at 100 % replaces A with it.
        let src = SourcePlane::resolve(
            &d,
            &SourceSpec {
                layer: None,
                channel: SourceChannel::Rgb,
                invert: false,
            },
        )
        .expect("ok");
        apply_image(
            &mut d,
            a,
            Target::Pixels,
            &src,
            None,
            opts(CalcBlend::Mode(BlendMode::Normal)),
            false,
        )
        .expect("ok");
        let p = px(&d, a, 1, 1);
        assert!((p[0] - 0.5).abs() < 1e-5 && (p[1] - 0.5).abs() < 1e-5 && p[2] == 0.0);
    }

    #[test]
    fn add_and_subtract_use_scale_and_offset() {
        let (mut d, a, _) = doc();
        let blue = SourcePlane::resolve(
            &d,
            &SourceSpec {
                layer: Some(a),
                channel: SourceChannel::Blue,
                invert: false,
            },
        )
        .expect("ok");
        let mut o = opts(CalcBlend::Subtract);
        o.offset = 128.0;
        apply_image(&mut d, a, Target::Pixels, &blue, None, o, false).expect("ok");
        // Left: (1, 0, 0) − 0 + 128/255; right: (0, 0, 1) − 1 + 128/255.
        let l = px(&d, a, 1, 1);
        assert_eq!(l[0], 1.0);
        assert!((l[1] - 128.0 / 255.0).abs() < 1e-5);
        let r = px(&d, a, 6, 1);
        assert!((r[2] - 128.0 / 255.0).abs() < 1e-5);
        // Red: 0 − 1 + 128/255 clips to 0.
        assert_eq!(r[0], 0.0);
        // Add with scale 2 averages.
        let (mut d, a, _) = doc();
        let red = SourcePlane::resolve(
            &d,
            &SourceSpec {
                layer: Some(a),
                channel: SourceChannel::Red,
                invert: true,
            },
        )
        .expect("ok");
        let mut o = opts(CalcBlend::Add);
        o.scale = 2.0;
        apply_image(&mut d, a, Target::Pixels, &red, None, o, false).expect("ok");
        // Right half: inverted red is 1; (0 + 1) / 2 in red and green, (1 + 1) / 2 in blue.
        assert_eq!(px(&d, a, 6, 1), [0.5, 0.5, 1.0, 1.0]);
    }

    #[test]
    fn apply_image_respects_the_mask_and_preserve_transparency() {
        let (mut d, _, b) = doc();
        let white = SourcePlane::Plane {
            grid: MaskGrid::new(255),
            offset: (0, 0),
            invert: false,
        };
        let mut m = MaskGrid::new(0);
        let mut half = MaskBuf::new(IRect::new(0, 0, 4, 4), 1.0).expect("ok");
        half.data.fill(1.0);
        m.write_from(&half, half.rect, (0, 0));
        let mask = SourcePlane::Plane {
            grid: m,
            offset: (0, 0),
            invert: false,
        };
        apply_image(
            &mut d,
            b,
            Target::Pixels,
            &white,
            Some(&mask),
            opts(CalcBlend::Mode(BlendMode::Normal)),
            true,
        )
        .expect("ok");
        // Masked in: white at B's own alpha; masked out: unchanged
        // (tiles hold straight colors).
        let l = px(&d, b, 1, 1);
        assert!(
            (l[0] - 1.0).abs() < 1e-5 && (l[3] - 0.5).abs() < 1e-5,
            "{l:?}"
        );
        assert_eq!(px(&d, b, 6, 1), [0.0, 1.0, 0.0, 0.5]);
    }

    #[test]
    fn calculations_make_a_channel_or_a_selection() {
        let (mut d, a, _) = doc();
        let red = SourcePlane::resolve(
            &d,
            &SourceSpec {
                layer: Some(a),
                channel: SourceChannel::Red,
                invert: false,
            },
        )
        .expect("ok");
        let blue = SourcePlane::resolve(
            &d,
            &SourceSpec {
                layer: Some(a),
                channel: SourceChannel::Blue,
                invert: false,
            },
        )
        .expect("ok");
        // Red screen blue = white everywhere; multiply = black everywhere.
        let ch = calculations(
            &mut d,
            &red,
            &blue,
            None,
            opts(CalcBlend::Mode(BlendMode::Screen)),
            CalcResult::NewChannel,
        )
        .expect("ok")
        .expect("channel");
        let c = d.channel(ch).expect("channel");
        let mut b = MaskBuf::new(IRect::new(0, 0, 8, 4), 0.0).expect("ok");
        c.mask.read_into(&mut b, (0, 0));
        assert!(b.data.iter().all(|v| (*v - 1.0).abs() < 1e-2));
        calculations(
            &mut d,
            &red,
            &blue,
            None,
            opts(CalcBlend::Mode(BlendMode::Lighten)),
            CalcResult::Selection,
        )
        .expect("ok");
        assert!(d.selection().is_active());
        let g = calculate(
            d.canvas_rect(),
            &red,
            &blue,
            None,
            opts(CalcBlend::Mode(BlendMode::Multiply)),
        )
        .expect("ok");
        let mut b = MaskBuf::new(IRect::new(0, 0, 8, 4), 0.0).expect("ok");
        g.read_into(&mut b, (0, 0));
        assert!(b.data.iter().all(|v| *v < 1e-2));
    }

    #[test]
    fn options_and_sources_are_checked() {
        let (d, a, _) = doc();
        let mut o = opts(CalcBlend::Add);
        o.scale = 3.0;
        assert!(o.validate().is_err());
        assert!(
            SourcePlane::resolve(
                &d,
                &SourceSpec {
                    layer: None,
                    channel: SourceChannel::Transparency,
                    invert: false
                }
            )
            .is_err()
        );
        assert!(
            SourcePlane::resolve(
                &d,
                &SourceSpec {
                    layer: Some(a),
                    channel: SourceChannel::Mask,
                    invert: false
                }
            )
            .is_err()
        );
        let other = Document::new("o", 9, 4, BitDepth::U8).expect("ok");
        assert!(check_size(&other, &d).is_err());
    }
}
