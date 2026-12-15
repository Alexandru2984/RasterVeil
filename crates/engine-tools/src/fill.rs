//! Fill, clear, stroke, bucket fill and gradient operations.

use crate::apply::{PlaneSnapshot, process_region};
use crate::region::Target;
use engine_core::blend::{BlendMode, composite_px};
use engine_core::buffer::{ImageBuf, MaskBuf};
use engine_core::error::{EngineError, EngineResult};
use engine_core::geom::IRect;
use engine_core::ids::LayerId;
use engine_core::mask::MaskGrid;
use engine_core::pixel::{Rgba, f32_to_u8};
use engine_core::tile::{TILE_SIZE, TileCoord};
use engine_document::Document;
use engine_filters::{GradientFill, Halo};
use engine_render::{CompositeOptions, composite_region};
use engine_selection::wand::{PixelSource, WandOptions, magic_wand};
use rustc_hash::FxHashMap;
use serde::{Deserialize, Serialize};
use std::sync::Arc;

/// A repeating RGBA8 (straight alpha) pattern.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Pattern {
    pub width: u32,
    pub height: u32,
    #[serde(skip)]
    pub data: Arc<Vec<u8>>,
    #[serde(default)]
    pub offset: (i32, i32),
}

impl Pattern {
    pub fn new(width: u32, height: u32, data: Vec<u8>) -> EngineResult<Pattern> {
        if width == 0
            || height == 0
            || width > 4096
            || height > 4096
            || data.len() != (width * height * 4) as usize
        {
            return Err(EngineError::InvalidParameter("invalid pattern".into()));
        }
        Ok(Pattern {
            width,
            height,
            data: Arc::new(data),
            offset: (0, 0),
        })
    }

    #[inline]
    pub(crate) fn premul(&self, x: i32, y: i32) -> [f32; 4] {
        let px = (x - self.offset.0).rem_euclid(self.width as i32) as usize;
        let py = (y - self.offset.1).rem_euclid(self.height as i32) as usize;
        let i = (py * self.width as usize + px) * 4;
        let a = self.data[i + 3] as f32 / 255.0;
        [
            self.data[i] as f32 / 255.0 * a,
            self.data[i + 1] as f32 / 255.0 * a,
            self.data[i + 2] as f32 / 255.0 * a,
            a,
        ]
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum FillSource {
    Color(Rgba),
    Pattern(Pattern),
    Gradient(GradientFill),
}

impl FillSource {
    fn render(&self, rect: IRect) -> EngineResult<ImageBuf> {
        let mut b = ImageBuf::new(rect)?;
        match self {
            FillSource::Color(c) => b.fill(c.premultiplied()),
            FillSource::Gradient(g) => g.render(&mut b),
            FillSource::Pattern(p) => {
                for y in rect.y..rect.bottom() {
                    let row = b.row_mut(y);
                    for (i, px) in row.chunks_exact_mut(4).enumerate() {
                        px.copy_from_slice(&p.premul(rect.x + i as i32, y));
                    }
                }
            }
        }
        Ok(b)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct FillOptions {
    pub opacity: f32,
    pub blend_mode: BlendMode,
    /// Only change existing pixels' color (alpha unchanged).
    #[serde(default)]
    pub preserve_transparency: bool,
}

impl Default for FillOptions {
    fn default() -> Self {
        FillOptions {
            opacity: 1.0,
            blend_mode: BlendMode::Normal,
            preserve_transparency: false,
        }
    }
}

/// Composites `src` scaled by `cov` onto `dst` with `mode`.
fn paint_over(
    dst: &mut ImageBuf,
    src: &ImageBuf,
    mode: BlendMode,
    coverage: impl Fn(usize) -> f32,
    preserve: bool,
) {
    for (i, (d, s)) in dst
        .data
        .chunks_exact_mut(4)
        .zip(src.data.chunks_exact(4))
        .enumerate()
    {
        let c = coverage(i);
        if c <= 0.0 {
            continue;
        }
        let a0 = d[3];
        let r = composite_px(
            mode,
            [d[0], d[1], d[2], d[3]],
            [s[0] * c, s[1] * c, s[2] * c, s[3] * c],
        );
        d.copy_from_slice(&r);
        if preserve {
            if d[3] > 0.0 {
                let f = a0 / d[3];
                for v in d.iter_mut().take(3) {
                    *v *= f;
                }
            }
            d[3] = a0;
        }
    }
}

fn fill_target_region(doc: &Document, target: Target) -> IRect {
    let canvas = doc.canvas_rect();
    if doc.selection().is_active() && target.limited_by_selection() {
        doc.selection().bounds(canvas)
    } else {
        canvas
    }
}

/// Edit ▸ Fill: fills the selection (or the whole canvas) of a layer.
pub fn fill(
    doc: &mut Document,
    id: LayerId,
    target: Target,
    source: &FillSource,
    opts: FillOptions,
) -> EngineResult<IRect> {
    validate_opacity(opts.opacity)?;
    let region = fill_target_region(doc, target);
    doc.transact("Fill", |d| {
        process_region(
            d,
            id,
            target,
            region,
            Halo::Pixels(0),
            true,
            &|input, out| {
                let mut b = input.crop(out)?;
                let src = source.render(out)?;
                paint_over(
                    &mut b,
                    &src,
                    opts.blend_mode,
                    |_| opts.opacity,
                    opts.preserve_transparency,
                );
                Ok(b)
            },
        )
    })
}

/// Edit ▸ Clear: makes selected pixels transparent. On transparency-locked
/// layers (and masks) the selection is filled with `background` instead.
pub fn clear(
    doc: &mut Document,
    id: LayerId,
    target: Target,
    background: Rgba,
) -> EngineResult<IRect> {
    let locked = doc.layer(id).is_some_and(|l| l.locks.transparency_locked());
    let region = fill_target_region(doc, target);
    doc.transact("Clear", |d| {
        process_region(
            d,
            id,
            target,
            region,
            Halo::Pixels(0),
            true,
            &|input, out| {
                let mut b = input.crop(out)?;
                if locked || target != Target::Pixels {
                    let c = background.premultiplied();
                    b.fill(c);
                } else {
                    b.fill([0.0; 4]);
                }
                Ok(b)
            },
        )
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum StrokeLocation {
    Inside,
    #[default]
    Center,
    Outside,
}

/// Edit ▸ Stroke: strokes the selection edge.
pub fn stroke_selection(
    doc: &mut Document,
    id: LayerId,
    width: u32,
    color: Rgba,
    location: StrokeLocation,
    opts: FillOptions,
) -> EngineResult<IRect> {
    validate_opacity(opts.opacity)?;
    if width == 0 || width > 1000 {
        return Err(EngineError::InvalidParameter(
            "stroke width must be 1–1000".into(),
        ));
    }
    let canvas = doc.canvas_rect();
    let sel = doc
        .selection()
        .mask
        .clone()
        .ok_or(EngineError::Noop("no selection"))?;
    let sel = engine_selection::bounded(&sel, canvas);
    let w = width as i32;
    let ring = match location {
        StrokeLocation::Outside => {
            let e = engine_selection::expand(&sel, w, canvas)?;
            e.combine(&sel, |a, b| a.saturating_sub(b))
        }
        StrokeLocation::Inside => {
            let c = engine_selection::expand(&sel, -w, canvas)?;
            sel.combine(&c, |a, b| a.saturating_sub(b))
        }
        StrokeLocation::Center => {
            let e = engine_selection::expand(&sel, (w + 1) / 2, canvas)?;
            let c = engine_selection::expand(&sel, -(w / 2), canvas)?;
            e.combine(&c, |a, b| a.saturating_sub(b))
        }
    };
    let Some(region) = ring.nonzero_bounds() else {
        return Err(EngineError::Noop("empty stroke"));
    };
    fill_with_mask(
        doc,
        id,
        Target::Pixels,
        "Stroke",
        &ring,
        &FillSource::Color(color),
        opts,
        region,
    )
}

/// Fills where `mask` is set (selection ignored; the caller already
/// combined it into the mask).
pub fn fill_with_mask(
    doc: &mut Document,
    id: LayerId,
    target: Target,
    label: &str,
    mask: &MaskGrid,
    source: &FillSource,
    opts: FillOptions,
    region: IRect,
) -> EngineResult<IRect> {
    let region = region.intersect(&doc.canvas_rect());
    doc.transact(label, |d| {
        process_region(
            d,
            id,
            target,
            region,
            Halo::Pixels(0),
            false,
            &|input, out| {
                let mut b = input.crop(out)?;
                let src = source.render(out)?;
                let mut m = MaskBuf::new(out, 0.0)?;
                mask.read_into(&mut m, (0, 0));
                paint_over(
                    &mut b,
                    &src,
                    opts.blend_mode,
                    |i| m.data[i] * opts.opacity,
                    opts.preserve_transparency,
                );
                Ok(b)
            },
        )
    })
}

/// Gradient tool: renders a gradient into the selection (or canvas).
pub fn gradient(
    doc: &mut Document,
    id: LayerId,
    target: Target,
    g: &GradientFill,
    opts: FillOptions,
) -> EngineResult<IRect> {
    validate_opacity(opts.opacity)?;
    let region = fill_target_region(doc, target);
    let src = FillSource::Gradient(g.clone());
    doc.transact("Gradient", |d| {
        process_region(
            d,
            id,
            target,
            region,
            Halo::Pixels(0),
            true,
            &|input, out| {
                let mut b = input.crop(out)?;
                let s = src.render(out)?;
                paint_over(
                    &mut b,
                    &s,
                    opts.blend_mode,
                    |_| opts.opacity,
                    opts.preserve_transparency,
                );
                Ok(b)
            },
        )
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct BucketOptions {
    pub tolerance: u8,
    pub contiguous: bool,
    pub anti_alias: bool,
    pub sample_merged: bool,
    #[serde(flatten)]
    pub fill: FillOptions,
    /// The plane filled; its own content decides the area unless
    /// `sample_merged` is set.
    #[serde(default)]
    pub target: Target,
}

/// Paint bucket at `(x, y)`.
pub fn bucket_fill(
    doc: &mut Document,
    id: LayerId,
    x: i32,
    y: i32,
    source: &FillSource,
    opts: BucketOptions,
) -> EngineResult<IRect> {
    validate_opacity(opts.fill.opacity)?;
    let canvas = doc.canvas_rect();
    if !canvas.contains(x, y) {
        return Err(EngineError::Noop("outside canvas"));
    }
    let wand = WandOptions {
        tolerance: opts.tolerance,
        contiguous: opts.contiguous,
        anti_alias: opts.anti_alias,
    };
    let mut region_mask = if opts.sample_merged {
        let mut src = CompositeSource::new(doc);
        magic_wand(&mut src, x, y, wand)
    } else {
        let (snap, _) = PlaneSnapshot::take(doc, id, opts.target)?;
        let mut src = SnapshotSource::new(&snap, canvas);
        magic_wand(&mut src, x, y, wand)
    };
    if let Some(sel) = doc
        .selection()
        .mask
        .as_ref()
        .filter(|_| opts.target.limited_by_selection())
    {
        region_mask = region_mask.combine(sel, |a, b| ((a as u32 * b as u32 + 127) / 255) as u8);
    }
    let Some(region) = region_mask.nonzero_bounds() else {
        return Err(EngineError::Noop("nothing to fill"));
    };
    fill_with_mask(
        doc,
        id,
        opts.target,
        "Paint Bucket",
        &region_mask,
        source,
        opts.fill,
        region,
    )
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct MagicEraseOptions {
    pub tolerance: u8,
    pub contiguous: bool,
    pub anti_alias: bool,
    pub sample_merged: bool,
    pub opacity: f32,
    /// Painted instead of erasing on layers whose transparency is locked.
    pub background: Rgba,
}

/// Magic Eraser at `(x, y)`: erases the pixels the magic wand would
/// select there (within the selection, if any).
pub fn magic_erase(
    doc: &mut Document,
    id: LayerId,
    x: i32,
    y: i32,
    opts: MagicEraseOptions,
) -> EngineResult<IRect> {
    validate_opacity(opts.opacity)?;
    let canvas = doc.canvas_rect();
    if !canvas.contains(x, y) {
        return Err(EngineError::Noop("outside canvas"));
    }
    let locked = crate::region::editable_raster(doc, id)
        .map(|_| doc.layer(id).is_some_and(|l| l.locks.transparency_locked()))?;
    let wand = WandOptions {
        tolerance: opts.tolerance,
        contiguous: opts.contiguous,
        anti_alias: opts.anti_alias,
    };
    let mut mask = if opts.sample_merged {
        let mut src = CompositeSource::new(doc);
        magic_wand(&mut src, x, y, wand)
    } else {
        let (snap, _) = PlaneSnapshot::take(doc, id, Target::Pixels)?;
        let mut src = SnapshotSource::new(&snap, canvas);
        magic_wand(&mut src, x, y, wand)
    };
    if let Some(sel) = doc.selection().mask.as_ref() {
        mask = mask.combine(sel, |a, b| ((a as u32 * b as u32 + 127) / 255) as u8);
    }
    let Some(region) = mask.nonzero_bounds() else {
        return Err(EngineError::Noop("nothing to erase"));
    };
    if locked {
        let fill = FillOptions {
            opacity: opts.opacity,
            blend_mode: BlendMode::Normal,
            preserve_transparency: true,
        };
        let src = FillSource::Color(opts.background);
        return fill_with_mask(
            doc,
            id,
            Target::Pixels,
            "Magic Eraser",
            &mask,
            &src,
            fill,
            region,
        );
    }
    let region = region.intersect(&canvas);
    doc.transact("Magic Eraser", |d| {
        process_region(
            d,
            id,
            Target::Pixels,
            region,
            Halo::Pixels(0),
            false,
            &|input, out| {
                let mut b = input.crop(out)?;
                let mut m = MaskBuf::new(out, 0.0)?;
                mask.read_into(&mut m, (0, 0));
                for (p, v) in b.data.chunks_exact_mut(4).zip(&m.data) {
                    let k = 1.0 - v * opts.opacity;
                    for c in p.iter_mut() {
                        *c *= k;
                    }
                }
                Ok(b)
            },
        )
    })
}

fn validate_opacity(o: f32) -> EngineResult<()> {
    if !(0.0..=1.0).contains(&o) {
        return Err(EngineError::InvalidParameter(
            "opacity must be within 0–1".into(),
        ));
    }
    Ok(())
}

/// Lazily tiled RGBA8 view over a layer snapshot.
pub struct SnapshotSource<'a> {
    snap: &'a PlaneSnapshot,
    rect: IRect,
    tiles: FxHashMap<TileCoord, Vec<u8>>,
}

impl<'a> SnapshotSource<'a> {
    pub fn new(snap: &'a PlaneSnapshot, rect: IRect) -> Self {
        SnapshotSource {
            snap,
            rect,
            tiles: FxHashMap::default(),
        }
    }
}

fn to_rgba8(b: &ImageBuf) -> Vec<u8> {
    let mut out = Vec::with_capacity(b.data.len());
    for p in b.data.chunks_exact(4) {
        if p[3] <= 0.0 {
            out.extend_from_slice(&[0, 0, 0, 0]);
        } else {
            out.extend_from_slice(&[
                f32_to_u8(p[0] / p[3]),
                f32_to_u8(p[1] / p[3]),
                f32_to_u8(p[2] / p[3]),
                f32_to_u8(p[3]),
            ]);
        }
    }
    out
}

fn tiled_get(
    tiles: &mut FxHashMap<TileCoord, Vec<u8>>,
    x: i32,
    y: i32,
    load: impl FnOnce(IRect) -> Vec<u8>,
) -> [u8; 4] {
    let c = TileCoord::containing(x, y);
    let t = tiles.entry(c).or_insert_with(|| load(c.rect()));
    let i = (((y - c.ty * TILE_SIZE) * TILE_SIZE + (x - c.tx * TILE_SIZE)) * 4) as usize;
    if t.len() < i + 4 {
        return [0; 4];
    }
    [t[i], t[i + 1], t[i + 2], t[i + 3]]
}

impl PixelSource for SnapshotSource<'_> {
    fn rect(&self) -> IRect {
        self.rect
    }
    fn get(&mut self, x: i32, y: i32) -> [u8; 4] {
        let snap = self.snap;
        tiled_get(&mut self.tiles, x, y, |r| {
            snap.read(r).map(|b| to_rgba8(&b)).unwrap_or_default()
        })
    }
}

/// Lazily tiled RGBA8 view over the document composite.
pub struct CompositeSource<'a> {
    doc: &'a Document,
    tiles: FxHashMap<TileCoord, Vec<u8>>,
}

impl<'a> CompositeSource<'a> {
    pub fn new(doc: &'a Document) -> Self {
        CompositeSource {
            doc,
            tiles: FxHashMap::default(),
        }
    }
}

impl PixelSource for CompositeSource<'_> {
    fn rect(&self) -> IRect {
        self.doc.canvas_rect()
    }
    fn get(&mut self, x: i32, y: i32) -> [u8; 4] {
        let doc = self.doc;
        tiled_get(&mut self.tiles, x, y, |r| {
            composite_region(doc, r, &CompositeOptions::default())
                .map(|b| to_rgba8(&b))
                .unwrap_or_default()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use engine_core::pixel::BitDepth;
    use engine_document::Selection;

    fn setup() -> (Document, LayerId) {
        let mut doc = Document::new("t", 100, 100, BitDepth::U8).expect("doc");
        let id = doc
            .transact("l", |d| d.new_raster_layer("L", None))
            .expect("layer");
        (doc, id)
    }

    fn px(doc: &Document, id: LayerId, x: i32, y: i32) -> [u8; 4] {
        doc.layer(id)
            .and_then(|l| l.raster())
            .map(|r| r.pixels.pixel(x, y).to_u8())
            .unwrap_or([0; 4])
    }

    #[test]
    fn fill_selection_and_clear() {
        let (mut doc, id) = setup();
        doc.transact("s", |d| {
            let mut m = MaskGrid::new(0);
            m.fill_rect(IRect::new(10, 10, 20, 20), 255);
            d.set_selection(Selection { mask: Some(m) })
        })
        .expect("sel");
        fill(
            &mut doc,
            id,
            Target::Pixels,
            &FillSource::Color(Rgba::new(0.0, 0.0, 1.0, 1.0)),
            FillOptions::default(),
        )
        .expect("fill");
        assert_eq!(px(&doc, id, 15, 15), [0, 0, 255, 255]);
        assert_eq!(px(&doc, id, 50, 50), [0, 0, 0, 0]);
        clear(&mut doc, id, Target::Pixels, Rgba::WHITE).expect("clear");
        assert_eq!(px(&doc, id, 15, 15), [0, 0, 0, 0]);
    }

    #[test]
    fn bucket_fill_respects_boundaries() {
        let (mut doc, id) = setup();
        // Vertical red wall at x = 50.
        doc.transact("s", |d| {
            let mut m = MaskGrid::new(0);
            m.fill_rect(IRect::new(50, 0, 2, 100), 255);
            d.set_selection(Selection { mask: Some(m) })
        })
        .expect("sel");
        fill(
            &mut doc,
            id,
            Target::Pixels,
            &FillSource::Color(Rgba::new(1.0, 0.0, 0.0, 1.0)),
            FillOptions::default(),
        )
        .expect("wall");
        doc.transact("d", |d| d.set_selection(Selection::none()))
            .expect("deselect");
        let opts = BucketOptions {
            tolerance: 10,
            contiguous: true,
            anti_alias: false,
            sample_merged: false,
            fill: FillOptions::default(),
            target: Target::Pixels,
        };
        bucket_fill(
            &mut doc,
            id,
            10,
            10,
            &FillSource::Color(Rgba::new(0.0, 1.0, 0.0, 1.0)),
            opts,
        )
        .expect("bucket");
        assert_eq!(px(&doc, id, 0, 99), [0, 255, 0, 255]);
        assert_eq!(px(&doc, id, 51, 50), [255, 0, 0, 255]);
        assert_eq!(px(&doc, id, 70, 50), [0, 0, 0, 0]);
    }

    #[test]
    fn stroke_outside() {
        let (mut doc, id) = setup();
        doc.transact("s", |d| {
            let mut m = MaskGrid::new(0);
            m.fill_rect(IRect::new(20, 20, 40, 40), 255);
            d.set_selection(Selection { mask: Some(m) })
        })
        .expect("sel");
        stroke_selection(
            &mut doc,
            id,
            3,
            Rgba::BLACK,
            StrokeLocation::Outside,
            FillOptions::default(),
        )
        .expect("stroke");
        assert_eq!(px(&doc, id, 18, 30)[3], 255);
        assert_eq!(px(&doc, id, 21, 30)[3], 0);
        assert_eq!(px(&doc, id, 15, 30)[3], 0);
    }

    #[test]
    fn pattern_tiles() {
        let p = Pattern::new(2, 1, vec![255, 0, 0, 255, 0, 0, 255, 255]).expect("pattern");
        let b = FillSource::Pattern(p)
            .render(IRect::new(0, 0, 4, 1))
            .expect("render");
        assert_eq!(b.get(2, 0), [1.0, 0.0, 0.0, 1.0]);
        assert_eq!(b.get(3, 0), [0.0, 0.0, 1.0, 1.0]);
    }

    #[test]
    fn magic_eraser_erases_the_matching_area() {
        let (mut doc, id) = setup();
        let fill_rect = |doc: &mut Document, r: IRect, c: Rgba| {
            doc.transact("s", |d| {
                let mut m = MaskGrid::new(0);
                m.fill_rect(r, 255);
                d.set_selection(Selection { mask: Some(m) })
            })
            .expect("sel");
            fill(
                doc,
                id,
                Target::Pixels,
                &FillSource::Color(c),
                FillOptions::default(),
            )
            .expect("fill");
            doc.transact("d", |d| d.set_selection(Selection::none()))
                .expect("deselect");
        };
        let white = Rgba::new(1.0, 1.0, 1.0, 1.0);
        let red = Rgba::new(1.0, 0.0, 0.0, 1.0);
        fill_rect(&mut doc, IRect::new(0, 0, 100, 100), white);
        fill_rect(&mut doc, IRect::new(50, 0, 2, 100), red);
        let opts = MagicEraseOptions {
            tolerance: 10,
            contiguous: true,
            anti_alias: false,
            sample_merged: false,
            opacity: 1.0,
            background: Rgba::new(0.0, 0.0, 1.0, 1.0),
        };
        magic_erase(&mut doc, id, 10, 10, opts).expect("erase");
        assert_eq!(px(&doc, id, 10, 10)[3], 0);
        assert_eq!(px(&doc, id, 50, 10), [255, 0, 0, 255]);
        assert_eq!(px(&doc, id, 80, 10), [255, 255, 255, 255], "not contiguous");
        assert_eq!(doc.history().labels().last(), Some(&"Magic Eraser"));
        // Not contiguous, half opacity.
        let half = MagicEraseOptions {
            contiguous: false,
            opacity: 0.5,
            ..opts
        };
        magic_erase(&mut doc, id, 80, 10, half).expect("erase");
        assert_eq!(px(&doc, id, 80, 10)[3], 128);
        // Locked transparency: painted with the background color instead.
        doc.transact("lock", |d| {
            d.layer_mut(id)?.locks.transparency = true;
            Ok(())
        })
        .expect("lock");
        magic_erase(&mut doc, id, 51, 50, opts).expect("erase");
        assert_eq!(px(&doc, id, 51, 50), [0, 0, 255, 255]);
    }
}
