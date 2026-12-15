//! Destructive application of filters, adjustments and generated content to
//! a layer's pixels or mask, respecting selection and locks.
//!
//! Work is done in chunks of [`CHUNK`]² document pixels. Each chunk reads
//! its input (chunk + halo) from an immutable copy-on-write snapshot of the
//! layer taken before the operation starts, so results are independent of
//! chunk order and identical to processing the whole region at once.

use crate::region::{Target, finish, read_mask_plane, selection_values, write_mask_plane};
use engine_core::buffer::{ImageBuf, MaskBuf};
use engine_core::error::{EngineError, EngineResult};
use engine_core::geom::IRect;
use engine_core::ids::LayerId;
use engine_core::mask::MaskGrid;
use engine_document::Document;
use engine_document::layer::{LayerKind, Locks, RasterContent};
use engine_filters::bokeh::{DepthMap, DepthSource};
use engine_filters::{Adjustment, Filter, Halo, PreparedAdjustment, camera_raw};
use std::sync::Arc;

pub const CHUNK: i32 = 1024;

/// Source the operation reads from (snapshot taken before modification).
#[derive(Clone)]
pub enum PlaneSnapshot {
    Pixels(RasterContent),
    Mask { grid: MaskGrid, offset: (i32, i32) },
}

impl PlaneSnapshot {
    pub fn take(
        doc: &Document,
        id: LayerId,
        target: Target,
    ) -> EngineResult<(PlaneSnapshot, Locks)> {
        match target {
            Target::Pixels => {
                let l = doc.layer(id).ok_or(EngineError::LayerNotFound(id.0))?;
                if l.locks.pixels_locked() {
                    return Err(EngineError::LayerLocked);
                }
                match &l.kind {
                    LayerKind::Raster(r) => Ok((PlaneSnapshot::Pixels(r.clone()), l.locks)),
                    LayerKind::Text(_) | LayerKind::Shape(_) | LayerKind::SmartObject(_) => {
                        Err(EngineError::UnsupportedLayerKind(
                            "rasterize this layer before editing its pixels",
                        ))
                    }
                    _ => Err(EngineError::UnsupportedLayerKind("layer has no pixels")),
                }
            }
            _ => {
                let (grid, offset) = read_mask_plane(doc, id, target)?;
                Ok((PlaneSnapshot::Mask { grid, offset }, Locks::default()))
            }
        }
    }

    /// Reads `rect` as premultiplied RGBA (masks as opaque gray).
    pub fn read(&self, rect: IRect) -> EngineResult<ImageBuf> {
        let mut b = ImageBuf::new(rect)?;
        match self {
            PlaneSnapshot::Pixels(r) => r.pixels.read_into(&mut b, r.offset),
            PlaneSnapshot::Mask { grid, offset } => {
                let mut m = MaskBuf::new(rect, 0.0)?;
                grid.read_into(&mut m, *offset);
                for (p, v) in b.data.chunks_exact_mut(4).zip(m.data.iter()) {
                    p.copy_from_slice(&[*v, *v, *v, 1.0]);
                }
            }
        }
        Ok(b)
    }

    /// Document-space bounds of existing content (masks: the canvas when
    /// the default value is non-zero).
    pub fn content_bounds(&self, canvas: IRect) -> IRect {
        match self {
            PlaneSnapshot::Pixels(r) => r.pixels.content_bounds().translate(r.offset.0, r.offset.1),
            PlaneSnapshot::Mask { .. } => canvas,
        }
    }
}

/// Writes a processed chunk back into the layer plane.
fn write_plane(
    doc: &mut Document,
    id: LayerId,
    target: Target,
    buf: &ImageBuf,
) -> EngineResult<()> {
    let rect = buf.rect;
    match target {
        Target::Pixels => {
            let r = doc
                .layer_mut(id)?
                .raster_mut()
                .ok_or(EngineError::UnsupportedLayerKind("layer has no pixels"))?;
            let off = r.offset;
            r.pixels.write_from(buf, rect, off);
            doc.mark_dirty(rect);
            Ok(())
        }
        _ => {
            // Gray value (un-premultiplied luminance of the result).
            let data = buf
                .data
                .chunks_exact(4)
                .map(|p| {
                    if p[3] > 0.0 {
                        (0.299 * p[0] + 0.587 * p[1] + 0.114 * p[2]) / p[3]
                    } else {
                        0.0
                    }
                })
                .collect();
            write_mask_plane(doc, id, target, &MaskBuf { rect, data })
        }
    }
}

/// A region operation split into chunks: the snapshot, chunk list and the
/// per-chunk completion (selection, locks, write-back). Chunk outputs may be
/// computed by any executor (the CPU here, the GPU in `engine-gpu`), in any
/// order and at different times, as long as the document stays inside the
/// transaction that was open when the job was created.
pub struct RegionJob {
    snap: PlaneSnapshot,
    locks: Locks,
    pub id: LayerId,
    pub target: Target,
    pub region: IRect,
    pub halo: Halo,
    use_selection: bool,
    pub chunks: Vec<IRect>,
}

impl RegionJob {
    pub fn new(
        doc: &Document,
        id: LayerId,
        target: Target,
        region: IRect,
        halo: Halo,
        use_selection: bool,
    ) -> EngineResult<RegionJob> {
        let (snap, locks) = PlaneSnapshot::take(doc, id, target)?;
        let region = region.intersect(&doc.canvas_rect());
        let chunks: Vec<IRect> = if region.is_empty() {
            Vec::new()
        } else {
            match halo {
                Halo::Global => vec![region],
                Halo::Pixels(_) => {
                    let mut v = Vec::new();
                    let mut y = region.y;
                    while y < region.bottom() {
                        let mut x = region.x;
                        while x < region.right() {
                            v.push(IRect::new(
                                x,
                                y,
                                CHUNK.min(region.right() - x),
                                CHUNK.min(region.bottom() - y),
                            ));
                            x += CHUNK;
                        }
                        y += CHUNK;
                    }
                    v
                }
            }
        };
        Ok(RegionJob {
            snap,
            locks,
            id,
            target,
            region,
            halo,
            use_selection,
            chunks,
        })
    }

    /// The source plane, as it was when the job was created.
    pub fn snapshot(&self) -> &PlaneSnapshot {
        &self.snap
    }

    /// Input rectangle (chunk plus halo) the operation reads for `chunk`.
    pub fn input_rect(&self, chunk: IRect) -> IRect {
        match self.halo {
            Halo::Global => self.region,
            Halo::Pixels(h) => chunk.inflate(h.max(0)),
        }
    }

    pub fn read_input(&self, chunk: IRect) -> EngineResult<ImageBuf> {
        self.snap.read(self.input_rect(chunk))
    }

    /// Applies selection and locks to a chunk's output and writes it into
    /// the layer. `orig` is the unprocessed chunk (read from the snapshot
    /// when `None`).
    pub fn complete(
        &self,
        doc: &mut Document,
        chunk: IRect,
        orig: Option<ImageBuf>,
        mut out: ImageBuf,
    ) -> EngineResult<()> {
        if out.rect != chunk {
            return Err(EngineError::InvalidParameter(
                "operation returned wrong region".into(),
            ));
        }
        let orig = match orig {
            Some(o) => o,
            None => self.snap.read(chunk)?,
        };
        let sel = if self.use_selection && self.target.limited_by_selection() {
            selection_values(doc.selection(), chunk)?
        } else {
            None
        };
        finish(
            &orig,
            &mut out,
            sel.as_deref(),
            if self.target == Target::Pixels {
                self.locks
            } else {
                Locks::default()
            },
        );
        write_plane(doc, self.id, self.target, &out)
    }
}

/// Runs `op(input, out_rect) -> output` over `region` chunk-by-chunk inside
/// an already-open transaction.
pub fn process_region(
    doc: &mut Document,
    id: LayerId,
    target: Target,
    region: IRect,
    halo: Halo,
    use_selection: bool,
    op: &dyn Fn(&ImageBuf, IRect) -> EngineResult<ImageBuf>,
) -> EngineResult<IRect> {
    let job = RegionJob::new(doc, id, target, region, halo, use_selection)?;
    for &chunk in &job.chunks {
        let input = job.read_input(chunk)?;
        let orig = if input.rect == chunk {
            input.clone()
        } else {
            input.crop(chunk)?
        };
        let out = op(&input, chunk)?;
        job.complete(doc, chunk, Some(orig), out)?;
    }
    Ok(job.region)
}

/// Region a filter/adjustment should cover by default.
pub fn default_region(doc: &Document, id: LayerId, target: Target) -> EngineResult<IRect> {
    let canvas = doc.canvas_rect();
    let (snap, _) = PlaneSnapshot::take(doc, id, target)?;
    let content = snap.content_bounds(canvas).intersect(&canvas);
    Ok(
        if doc.selection().is_active() && target.limited_by_selection() {
            doc.selection().bounds(canvas).intersect(&content)
        } else {
            content
        },
    )
}

/// Applies a filter as one undo step.
pub fn apply_filter(
    doc: &mut Document,
    id: LayerId,
    target: Target,
    filter: &Filter,
) -> EngineResult<IRect> {
    filter.validate()?;
    let region = default_region(doc, id, target)?;
    let filter = &with_context(doc, id, target, region, filter)?;
    let halo = filter.halo();
    doc.transact(filter.name(), |d| {
        process_region(d, id, target, region, halo, true, &|input, out| {
            filter.apply(input, out)
        })
    })
}

/// What filters take from the document: the color space (filters that work
/// in linear light), Lens Blur's depth map, and Camera Raw's frame and, for
/// Dehaze, the atmospheric light of the whole region, so that every chunk
/// is developed alike.
fn with_context(
    doc: &Document,
    id: LayerId,
    target: Target,
    region: IRect,
    filter: &Filter,
) -> EngineResult<Filter> {
    let mut filter = filter.clone();
    filter.set_space(doc.color_space);
    match &mut filter {
        Filter::CameraRaw(c) => {
            c.frame = Some(region);
            c.haze = None;
            if c.dehaze > 0.0 && !region.is_empty() {
                c.haze = Some(camera_raw::estimate_haze(
                    &reduced(doc, id, target, region, 1 << 20)?,
                    c.space,
                ));
            }
        }
        Filter::LensBlur(l) => {
            l.depth = match l.depth_source {
                DepthSource::LayerMask => {
                    let mask = doc
                        .layer(id)
                        .and_then(|l| l.mask.as_ref())
                        .filter(|_| target == Target::Pixels)
                        .ok_or_else(|| {
                            EngineError::InvalidParameter(
                                "Lens Blur: the layer has no mask to read depth from".into(),
                            )
                        })?;
                    DepthMap(Some((Arc::new(mask.grid.clone()), mask.offset)))
                }
                DepthSource::Channel => {
                    let ch = doc.channel(l.depth_channel).ok_or_else(|| {
                        EngineError::InvalidParameter(
                            "Lens Blur: the depth channel does not exist".into(),
                        )
                    })?;
                    DepthMap(Some((Arc::new(ch.mask.clone()), (0, 0))))
                }
                DepthSource::None | DepthSource::Transparency => DepthMap::default(),
            };
        }
        Filter::MatchColor(m) => {
            let samples = crate::tonal::plane_samples(doc, id, target, m.use_target_selection)?;
            m.target = Some(
                engine_filters::tonal::color_stats(&samples, doc.color_space).ok_or_else(|| {
                    EngineError::InvalidParameter(
                        "Match Color: there are no pixels to measure".into(),
                    )
                })?,
            );
        }
        _ => {}
    }
    Ok(filter)
}

/// `region` of a plane box-averaged down to about `max_pixels`.
fn reduced(
    doc: &Document,
    id: LayerId,
    target: Target,
    region: IRect,
    max_pixels: i64,
) -> EngineResult<ImageBuf> {
    let (snap, _) = PlaneSnapshot::take(doc, id, target)?;
    let area = region.w as i64 * region.h as i64;
    let s = ((area as f64 / max_pixels as f64).sqrt().ceil() as i32).max(1);
    let (w, h) = ((region.w + s - 1) / s, (region.h + s - 1) / s);
    let mut out = ImageBuf::new(IRect::new(0, 0, w, h))?;
    let mut counts = vec![0u32; (w * h) as usize];
    let band = (CHUNK / s).max(1) * s;
    let mut y0 = region.y;
    while y0 < region.bottom() {
        let rect = IRect::new(region.x, y0, region.w, band.min(region.bottom() - y0));
        let buf = snap.read(rect)?;
        for y in 0..rect.h {
            let ry = ((y0 - region.y + y) / s) as usize;
            for x in 0..rect.w {
                let i = ry * w as usize + (x / s) as usize;
                let src = &buf.data[((y * rect.w + x) * 4) as usize..][..4];
                for (d, v) in out.data[i * 4..i * 4 + 4].iter_mut().zip(src) {
                    *d += v;
                }
                counts[i] += 1;
            }
        }
        y0 += band;
    }
    for (p, n) in out.data.chunks_exact_mut(4).zip(&counts) {
        let k = 1.0 / (*n).max(1) as f32;
        p.iter_mut().for_each(|v| *v *= k);
    }
    Ok(out)
}

/// Applies an adjustment destructively (Image ▸ Adjustments) as one undo step.
pub fn apply_adjustment(
    doc: &mut Document,
    id: LayerId,
    target: Target,
    adj: &Adjustment,
) -> EngineResult<IRect> {
    adj.validate().map_err(EngineError::InvalidParameter)?;
    let prepared = PreparedAdjustment::new(adj);
    let region = default_region(doc, id, target)?;
    doc.transact(adj.kind_name(), |d| {
        process_region(
            d,
            id,
            target,
            region,
            Halo::Pixels(0),
            true,
            &|input, out| {
                let mut b = if input.rect == out {
                    input.clone()
                } else {
                    input.crop(out)?
                };
                prepared.apply(&mut b);
                Ok(b)
            },
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use engine_core::pixel::BitDepth;
    use engine_document::Selection;

    fn doc_with_content(w: i32, h: i32) -> (Document, LayerId) {
        let mut doc = Document::new("t", w as u32, h as u32, BitDepth::F32).expect("doc");
        let id = doc
            .transact("l", |d| {
                let id = d.new_raster_layer("L", None)?;
                let r = IRect::new(0, 0, w, h);
                let mut b = ImageBuf::new(r)?;
                for y in 0..h {
                    for x in 0..w {
                        let v = ((x * 13 + y * 7) % 31) as f32 / 30.0;
                        b.set(x, y, [v, 1.0 - v, 0.5, 1.0]);
                    }
                }
                let l = d.layer_mut(id)?;
                l.raster_mut()
                    .expect("raster")
                    .pixels
                    .write_from(&b, r, (0, 0));
                Ok(id)
            })
            .expect("layer");
        (doc, id)
    }

    #[test]
    fn chunked_filter_matches_single_pass() {
        let (mut doc, id) = doc_with_content(2300, 1100);
        let snap = doc
            .layer(id)
            .and_then(|l| l.raster())
            .cloned()
            .expect("raster");
        let f = Filter::GaussianBlur { radius: 4.0 };
        apply_filter(&mut doc, id, Target::Pixels, &f).expect("apply");
        let full = IRect::new(0, 0, 2300, 1100);
        let mut input = ImageBuf::new(full.inflate(30)).expect("alloc");
        snap.pixels.read_into(&mut input, (0, 0));
        let reference = f.apply(&input, full).expect("ref");
        let r = doc.layer(id).and_then(|l| l.raster()).expect("raster");
        for (x, y) in [
            (1023, 500),
            (1024, 500),
            (1025, 1023),
            (2047, 1024),
            (5, 5),
            (2299, 1099),
        ] {
            let got = r.pixels.pixel(x, y);
            let want = reference.get(x, y);
            assert!((got.r * got.a - want[0]).abs() < 1e-4, "({x},{y})");
        }
        assert_eq!(doc.history().len(), 2);
        doc.undo();
        let r = doc.layer(id).and_then(|l| l.raster()).expect("raster");
        assert!(r.pixels.shares_all_tiles(&snap.pixels));
    }

    #[test]
    fn lens_blur_reads_depth_from_a_channel_or_the_layer_mask() {
        let (mut doc, id) = doc_with_content(200, 100);
        // Depth: black (in focus at 0) on the left half, white on the right.
        let mut depth = MaskGrid::new(0);
        depth.fill_rect(IRect::new(100, 0, 100, 100), 255);
        let ch = doc
            .transact("c", |d| d.add_channel("Depth", depth.clone()))
            .expect("channel");
        let before = doc
            .layer(id)
            .and_then(|l| l.raster())
            .cloned()
            .expect("raster");
        let blur = |source, channel| {
            Filter::LensBlur(Box::new(engine_filters::bokeh::LensBlur {
                radius: 8.0,
                depth_source: source,
                depth_channel: channel,
                ..Default::default()
            }))
        };
        apply_filter(
            &mut doc,
            id,
            Target::Pixels,
            &blur(DepthSource::Channel, ch),
        )
        .expect("apply");
        let after = doc.layer(id).and_then(|l| l.raster()).expect("raster");
        let same = |x, y| before.pixels.pixel(x, y) == after.pixels.pixel(x, y);
        assert!(same(20, 50) && same(80, 50));
        assert!(!same(150, 50));
        // Missing sources are errors.
        assert!(
            apply_filter(
                &mut doc,
                id,
                Target::Pixels,
                &blur(DepthSource::Channel, ch + 7)
            )
            .is_err()
        );
        assert!(
            apply_filter(
                &mut doc,
                id,
                Target::Pixels,
                &blur(DepthSource::LayerMask, 0)
            )
            .is_err()
        );
        // A layer mask works the same way.
        doc.transact("m", |d| {
            let mut mask = engine_document::layer::LayerMask::reveal_all();
            mask.grid = depth.clone();
            d.layer_mut(id)?.mask = Some(mask);
            Ok(())
        })
        .expect("mask");
        let ctx = with_context(
            &doc,
            id,
            Target::Pixels,
            IRect::new(0, 0, 200, 100),
            &blur(DepthSource::LayerMask, 0),
        )
        .expect("context");
        let Filter::LensBlur(l) = ctx else {
            panic!("not lens blur")
        };
        assert!(l.depth.0.is_some());
    }

    #[test]
    fn camera_raw_chunks_share_the_frame_and_haze() {
        let (mut doc, id) = doc_with_content(1300, 1100);
        let full = IRect::new(0, 0, 1300, 1100);
        let f = Filter::CameraRaw(Box::new(camera_raw::CameraRaw {
            dehaze: 40.0,
            clarity: 30.0,
            shadows: 20.0,
            vignette: camera_raw::Vignette {
                amount: -50.0,
                ..Default::default()
            },
            ..Default::default()
        }));
        let ctx = with_context(&doc, id, Target::Pixels, full, &f).expect("context");
        let Filter::CameraRaw(c) = &ctx else {
            panic!("not camera raw")
        };
        assert_eq!(c.frame, Some(full));
        assert!(c.haze.is_some());
        let snap = doc
            .layer(id)
            .and_then(|l| l.raster())
            .cloned()
            .expect("raster");
        let mut input = ImageBuf::new(full).expect("alloc");
        snap.pixels.read_into(&mut input, (0, 0));
        let reference = ctx.apply(&input, full).expect("ref");
        apply_filter(&mut doc, id, Target::Pixels, &f).expect("apply");
        let r = doc.layer(id).and_then(|l| l.raster()).expect("raster");
        for (x, y) in [(1023, 500), (1024, 500), (1025, 1023), (0, 0), (1299, 1099)] {
            let got = r.pixels.pixel(x, y);
            let want = reference.get(x, y);
            assert!(
                (got.r * got.a - want[0]).abs() < 1e-3 && (got.g * got.a - want[1]).abs() < 1e-3,
                "({x},{y})"
            );
        }
        // The vignette darkened the corner.
        assert!(reference.get(0, 0)[1] < input.get(0, 0)[1]);
    }

    #[test]
    fn selection_limits_adjustment() {
        let (mut doc, id) = doc_with_content(64, 64);
        doc.transact("sel", |d| {
            let mut m = MaskGrid::new(0);
            m.fill_rect(IRect::new(0, 0, 32, 64), 255);
            d.set_selection(Selection { mask: Some(m) })
        })
        .expect("sel");
        let before = doc
            .layer(id)
            .and_then(|l| l.raster())
            .map(|r| r.pixels.pixel(40, 10))
            .expect("px");
        apply_adjustment(&mut doc, id, Target::Pixels, &Adjustment::Invert).expect("invert");
        let r = doc.layer(id).and_then(|l| l.raster()).expect("raster");
        assert_eq!(r.pixels.pixel(40, 10), before);
        assert!((r.pixels.pixel(10, 10).b - 0.5).abs() < 1e-5);
        assert!((r.pixels.pixel(0, 0).r - 1.0).abs() < 1e-5);
    }

    #[test]
    fn locked_layer_is_rejected() {
        let (mut doc, id) = doc_with_content(16, 16);
        doc.transact("lock", |d| {
            d.layer_mut(id)?.locks.all = true;
            Ok(())
        })
        .expect("lock");
        let n = doc.history().len();
        assert!(matches!(
            apply_adjustment(&mut doc, id, Target::Pixels, &Adjustment::Invert),
            Err(EngineError::LayerLocked)
        ));
        assert_eq!(doc.history().len(), n);
    }
}
