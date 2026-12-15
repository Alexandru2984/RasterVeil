//! Quick Selection (a brush session that grows the selection into the
//! regions it paints) and Select and Mask (edge refinement by matting,
//! global refinements, color decontamination and outputs).

use crate::apply::CHUNK;
use engine_core::buffer::{ImageBuf, MaskBuf};
use engine_core::error::{EngineError, EngineResult};
use engine_core::geom::{IRect, Point};
use engine_core::ids::LayerId;
use engine_core::mask::MaskGrid;
use engine_document::layer::{Layer, LayerKind, LayerMask, RasterContent};
use engine_document::{Document, Selection};
use engine_filters::morph::distance_transform;
use engine_render::composite::{CompositeOptions, composite_region};
use engine_selection::quick::{QuickRegion, grow};
use engine_selection::{CombineMode, bounded, feather, matting};
use serde::{Deserialize, Serialize};

fn tiles_of(r: IRect, size: i32) -> Vec<IRect> {
    let mut v = Vec::new();
    let mut y = r.y;
    while y < r.bottom() {
        let mut x = r.x;
        while x < r.right() {
            v.push(IRect::new(
                x,
                y,
                size.min(r.right() - x),
                size.min(r.bottom() - y),
            ));
            x += size;
        }
        y += size;
    }
    v
}

fn chunks_of(r: IRect) -> Vec<IRect> {
    tiles_of(r, CHUNK)
}

/// Tile size for color decontamination, whose working set per pixel of
/// tile and halo is large.
const DECONTAMINATE_TILE: i32 = 256;

/// The image whose colors guide a selection.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Guide {
    Layer(LayerId),
    Composite,
}

impl Guide {
    fn resolve(doc: &Document, layer: Option<LayerId>, sample_all: bool) -> EngineResult<Guide> {
        match (sample_all, layer) {
            (false, Some(id)) => {
                let l = doc.layer(id).ok_or(EngineError::LayerNotFound(id.0))?;
                if l.pixel_content().is_none() {
                    return Err(EngineError::UnsupportedLayerKind("layer has no pixels"));
                }
                Ok(Guide::Layer(id))
            }
            _ => Ok(Guide::Composite),
        }
    }

    /// Straight RGB of `rect`, flattened over white, row-major.
    fn read(&self, doc: &Document, rect: IRect) -> EngineResult<Vec<[f32; 3]>> {
        let buf = match self {
            Guide::Layer(id) => {
                let mut b = ImageBuf::new(rect)?;
                if let Some(r) = doc.layer(*id).and_then(|l| l.pixel_content()) {
                    r.pixels.read_into(&mut b, r.offset);
                }
                b
            }
            Guide::Composite => composite_region(doc, rect, &CompositeOptions::default())?,
        };
        Ok(buf
            .data
            .chunks_exact(4)
            .map(|p| {
                let white = 1.0 - p[3].clamp(0.0, 1.0);
                [p[0] + white, p[1] + white, p[2] + white].map(|v| v.clamp(0.0, 1.0))
            })
            .collect())
    }
}

// ---------------------------------------------------------------- Quick Selection

/// Largest brush diameter of the Quick Selection tool.
pub const MAX_QUICK_SIZE: f32 = 1000.0;
/// Graph cuts run on at most this many pixels; larger regions are reduced.
const MAX_CUT_PIXELS: i64 = 512 * 512;
/// When newly selected pixels reach the region's border, the margin around
/// the stroke doubles, up to this size.
const MAX_MARGIN: i32 = 1024;

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QuickSelectOptions {
    /// `replace` starts a new selection, `add` and `subtract` change it.
    #[serde(default)]
    pub mode: CombineMode,
    /// Brush diameter in pixels.
    pub size: f32,
    #[serde(default)]
    pub sample_all_layers: bool,
    /// Refines the edges of the brushed area when the stroke ends.
    #[serde(default)]
    pub auto_enhance: bool,
}

/// One Quick Selection drag: a single undo step.
pub struct QuickSelect {
    guide: Guide,
    opts: QuickSelectOptions,
    /// Pixels painted during this drag.
    brushed: MaskGrid,
    last: Option<(f64, f64)>,
    cuts: u64,
    changed: IRect,
}

impl QuickSelect {
    pub fn begin(
        doc: &mut Document,
        layer: Option<LayerId>,
        opts: QuickSelectOptions,
    ) -> EngineResult<QuickSelect> {
        if !opts.size.is_finite() || !(1.0..=MAX_QUICK_SIZE).contains(&opts.size) {
            return Err(EngineError::InvalidParameter(format!(
                "brush size must be between 1 and {MAX_QUICK_SIZE} px"
            )));
        }
        if opts.mode == CombineMode::Intersect {
            return Err(EngineError::InvalidParameter(
                "Quick Selection adds to or subtracts from the selection".into(),
            ));
        }
        let guide = Guide::resolve(doc, layer, opts.sample_all_layers)?;
        doc.begin("Quick Selection");
        if opts.mode == CombineMode::Replace
            && doc.selection().is_active()
            && let Err(e) = doc.set_selection(Selection::none())
        {
            doc.rollback();
            return Err(e);
        }
        Ok(QuickSelect {
            guide,
            opts,
            brushed: MaskGrid::new(0),
            last: None,
            cuts: 0,
            changed: IRect::EMPTY,
        })
    }

    fn subtract(&self) -> bool {
        self.opts.mode == CombineMode::Subtract
    }

    /// Paints along `points` and grows the selection; returns the region
    /// whose selection may have changed.
    pub fn add_points(&mut self, doc: &mut Document, points: &[Point]) -> EngineResult<IRect> {
        let r = (self.opts.size as f64 / 2.0).max(0.5);
        let spacing = (r / 2.0).max(1.0);
        let mut stamps = Vec::new();
        for p in points {
            if !p.x.is_finite() || !p.y.is_finite() || p.x.abs() > 1e7 || p.y.abs() > 1e7 {
                return Err(EngineError::InvalidParameter("invalid point".into()));
            }
            match self.last {
                Some((lx, ly)) => {
                    let n = ((p.x - lx).hypot(p.y - ly) / spacing)
                        .ceil()
                        .clamp(1.0, 4096.0) as usize;
                    for k in 1..=n {
                        let t = k as f64 / n as f64;
                        stamps.push((lx + (p.x - lx) * t, ly + (p.y - ly) * t));
                    }
                }
                None => stamps.push((p.x, p.y)),
            }
            self.last = Some((p.x, p.y));
        }
        // Each graph cut covers a short piece of the stroke.
        let extent = (4.0 * r).max(96.0);
        let mut dirty = IRect::EMPTY;
        let mut start = 0;
        while start < stamps.len() {
            let (mut x0, mut y0) = stamps[start];
            let (mut x1, mut y1) = (x0, y0);
            let mut end = start + 1;
            while end < stamps.len() {
                let (x, y) = stamps[end];
                let (nx0, ny0, nx1, ny1) = (x0.min(x), y0.min(y), x1.max(x), y1.max(y));
                if nx1 - nx0 > extent || ny1 - ny0 > extent {
                    break;
                }
                (x0, y0, x1, y1) = (nx0, ny0, nx1, ny1);
                end += 1;
            }
            dirty = dirty.union(&self.cut(doc, &stamps[start..end], r)?);
            start = end;
        }
        self.changed = self.changed.union(&dirty);
        Ok(dirty)
    }

    fn cut(&mut self, doc: &mut Document, stamps: &[(f64, f64)], r: f64) -> EngineResult<IRect> {
        let canvas = doc.canvas_rect();
        // Paint the stamps.
        let (mut x0, mut y0, mut x1, mut y1) = (f64::MAX, f64::MAX, f64::MIN, f64::MIN);
        for &(x, y) in stamps {
            (x0, y0, x1, y1) = (x0.min(x), y0.min(y), x1.max(x), y1.max(y));
        }
        let bx = (x0 - r).floor() as i32;
        let by = (y0 - r).floor() as i32;
        let brush_rect = IRect::new(
            bx,
            by,
            (x1 + r).ceil() as i32 - bx + 1,
            (y1 + r).ceil() as i32 - by + 1,
        )
        .intersect(&canvas);
        if brush_rect.is_empty() {
            return Ok(IRect::EMPTY);
        }
        let bw = brush_rect.w as usize;
        let mut paint = vec![0u8; bw * brush_rect.h as usize];
        for &(sx, sy) in stamps {
            let sr = IRect::new(
                (sx - r).floor() as i32,
                (sy - r).floor() as i32,
                (2.0 * r).ceil() as i32 + 2,
                (2.0 * r).ceil() as i32 + 2,
            )
            .intersect(&brush_rect);
            for y in sr.y..sr.bottom() {
                for x in sr.x..sr.right() {
                    let (dx, dy) = (x as f64 + 0.5 - sx, y as f64 + 0.5 - sy);
                    if dx * dx + dy * dy <= r * r {
                        paint[(y - brush_rect.y) as usize * bw + (x - brush_rect.x) as usize] = 255;
                    }
                }
            }
        }
        self.brushed.write_u8(brush_rect, &paint, |o, n| o.max(n));
        if self.subtract() && !doc.selection().is_active() {
            return Ok(IRect::EMPTY);
        }
        if !doc.selection().is_active() {
            doc.set_selection(Selection {
                mask: Some(MaskGrid::new(0)),
            })?;
        }

        // The click that starts a drag takes the whole region it lands in:
        // its region of interest widens while the result reaches the border.
        // Later pieces of the stroke keep the base margin, so dragging stays
        // responsive.
        let first = self.cuts == 0;
        let mut margin = ((self.opts.size * 1.5 + 24.0) as i32).clamp(32, 256);
        loop {
            let may_widen = first && margin < MAX_MARGIN;
            let (roi, deferred) = self.cut_in(
                doc,
                brush_rect.inflate(margin).intersect(&canvas),
                may_widen,
            )?;
            if !deferred {
                return Ok(roi);
            }
            margin = (margin * 2).min(MAX_MARGIN);
        }
    }

    /// One graph cut over `roi`. With `may_widen`, when newly selected
    /// pixels touch a side of the region that is not on the canvas edge,
    /// nothing is changed and `true` is returned: the object may continue
    /// past the region. Otherwise the result is written to the selection.
    fn cut_in(
        &mut self,
        doc: &mut Document,
        roi: IRect,
        may_widen: bool,
    ) -> EngineResult<(IRect, bool)> {
        let canvas = doc.canvas_rect();
        let mut s = 1i32;
        while ((roi.w + s - 1) / s) as i64 * ((roi.h + s - 1) / s) as i64 > MAX_CUT_PIXELS {
            s += 1;
        }
        let (w, h) = (
            ((roi.w + s - 1) / s) as usize,
            ((roi.h + s - 1) / s) as usize,
        );
        let mut sum = vec![[0.0f32; 4]; w * h];
        let mut sel_sum = vec![0.0f32; w * h];
        let mut brush = vec![false; w * h];
        let sel = doc
            .selection()
            .mask
            .clone()
            .unwrap_or_else(|| MaskGrid::new(0));
        for chunk in chunks_of(roi) {
            let rgb = self.guide.read(doc, chunk)?;
            let sv = sel.read_u8(chunk);
            let bv = self.brushed.read_u8(chunk);
            for y in 0..chunk.h {
                for x in 0..chunk.w {
                    let i = (y * chunk.w + x) as usize;
                    let li = ((chunk.y + y - roi.y) / s) as usize * w
                        + ((chunk.x + x - roi.x) / s) as usize;
                    let c = rgb[i];
                    sum[li][0] += c[0];
                    sum[li][1] += c[1];
                    sum[li][2] += c[2];
                    sum[li][3] += 1.0;
                    sel_sum[li] += sv[i] as f32 / 255.0;
                    brush[li] |= bv[i] > 0;
                }
            }
        }
        let rgb: Vec<[f32; 3]> = sum
            .iter()
            .map(|v| [v[0] / v[3], v[1] / v[3], v[2] / v[3]])
            .collect();
        let subtract = self.subtract();
        let selected: Vec<bool> = sel_sum
            .iter()
            .zip(&sum)
            .map(|(v, n)| (v / n[3] >= 0.5) != subtract)
            .collect();
        let region = QuickRegion {
            w,
            h,
            rgb: &rgb,
            selected: &selected,
            brush: &brush,
        };
        let grown = grow(&region, 0x9E37 ^ self.cuts);
        self.cuts += 1;
        let new = |x: usize, y: usize| grown[y * w + x] && !selected[y * w + x];
        let at_border = (roi.x > canvas.x && (0..h).any(|y| new(0, y)))
            || (roi.right() < canvas.right() && (0..h).any(|y| new(w - 1, y)))
            || (roi.y > canvas.y && (0..w).any(|x| new(x, 0)))
            || (roi.bottom() < canvas.bottom() && (0..w).any(|x| new(x, h - 1)));
        if at_border && may_widen {
            return Ok((roi, true));
        }

        // Write back: newly grown pixels and painted pixels change; the rest
        // (including soft edges) is kept.
        let value = if subtract { 0 } else { 255 };
        let m = doc.selection_mask_mut()?;
        for chunk in chunks_of(roi) {
            let mut data = m.read_u8(chunk);
            let bv = self.brushed.read_u8(chunk);
            for y in 0..chunk.h {
                for x in 0..chunk.w {
                    let i = (y * chunk.w + x) as usize;
                    let li = ((chunk.y + y - roi.y) / s) as usize * w
                        + ((chunk.x + x - roi.x) / s) as usize;
                    if (grown[li] && !selected[li]) || bv[i] > 0 {
                        data[i] = value;
                    }
                }
            }
            m.write_u8(chunk, &data, |_, n| n);
        }
        if s > 1 {
            // The cut ran on blocks of s × s pixels: snap the new edges to
            // the image at full resolution.
            if let Some(mask) = doc.selection().mask.clone() {
                let refined = refine_edges(doc, self.guide, &mask, roi, s as f32 + 1.0)?;
                *doc.selection_mask_mut()? = refined;
            }
        }
        Ok((roi, false))
    }

    /// Ends the drag; returns the changed region.
    pub fn end(self, doc: &mut Document) -> EngineResult<IRect> {
        let result = (|| {
            if self.opts.auto_enhance
                && !self.changed.is_empty()
                && let Some(mask) = doc.selection().mask.clone()
            {
                let area = self.changed.intersect(&doc.canvas_rect());
                let refined = refine_edges(doc, self.guide, &mask, area, 2.0)?;
                doc.set_selection(Selection {
                    mask: Some(refined),
                })?;
            }
            if doc
                .selection()
                .mask
                .as_ref()
                .is_some_and(|m| m.default_value() == 0 && m.nonzero_bounds().is_none())
            {
                doc.set_selection(Selection::none())?;
            }
            Ok(())
        })();
        match result {
            Ok(()) => {
                doc.commit();
                Ok(self.changed)
            }
            Err(e) => {
                doc.rollback();
                Err(e)
            }
        }
    }

    pub fn cancel(self, doc: &mut Document) {
        doc.rollback();
    }
}

// ---------------------------------------------------------------- Select and Mask

/// Where Select and Mask puts its result.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum RefineOutput {
    #[default]
    Selection,
    LayerMask,
    NewLayer,
    NewLayerWithMask,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct RefineOptions {
    /// Edge detection radius in pixels (0–250).
    pub radius: f32,
    /// 0–100.
    pub smooth: f32,
    /// Gaussian feather radius in pixels (0–250).
    pub feather: f32,
    /// 0–100 %.
    pub contrast: f32,
    /// −100–100 %.
    pub shift_edge: f32,
    pub decontaminate: bool,
    /// 0–100 %.
    pub decontaminate_amount: f32,
    pub sample_all_layers: bool,
    pub output: RefineOutput,
}

impl Default for RefineOptions {
    fn default() -> Self {
        RefineOptions {
            radius: 0.0,
            smooth: 0.0,
            feather: 0.0,
            contrast: 0.0,
            shift_edge: 0.0,
            decontaminate: false,
            decontaminate_amount: 100.0,
            sample_all_layers: false,
            output: RefineOutput::Selection,
        }
    }
}

impl RefineOptions {
    fn validate(&self) -> EngineResult<()> {
        let check = |v: f32, lo: f32, hi: f32, name: &str| {
            if v.is_finite() && (lo..=hi).contains(&v) {
                Ok(())
            } else {
                Err(EngineError::InvalidParameter(format!(
                    "{name} must be between {lo} and {hi}"
                )))
            }
        };
        check(self.radius, 0.0, 250.0, "radius")?;
        check(self.smooth, 0.0, 100.0, "smooth")?;
        check(self.feather, 0.0, 250.0, "feather")?;
        check(self.contrast, 0.0, 100.0, "contrast")?;
        check(self.shift_edge, -100.0, 100.0, "shift edge")?;
        check(
            self.decontaminate_amount,
            0.0,
            100.0,
            "decontamination amount",
        )?;
        if self.decontaminate
            && matches!(
                self.output,
                RefineOutput::Selection | RefineOutput::LayerMask
            )
        {
            return Err(EngineError::InvalidParameter(
                "decontaminated colors are output to a new layer".into(),
            ));
        }
        Ok(())
    }
}

/// Band of pixels within `r` of the mask's 50 % boundary.
fn edge_band(mask: &[f32], rect: IRect, r: usize) -> Vec<bool> {
    let buf = MaskBuf {
        rect,
        data: mask.to_vec(),
    };
    let to_inside = distance_transform(&buf, |v| v >= 0.5);
    let to_outside = distance_transform(&buf, |v| v < 0.5);
    let r = r as f32;
    mask.iter()
        .enumerate()
        .map(|(i, &v)| {
            if v >= 0.5 {
                to_outside[i] <= r
            } else {
                to_inside[i] <= r
            }
        })
        .collect()
}

/// Refines the edges of `mask` within `area` by matting against the guide
/// image. Large radii are processed on a reduced grid whose guided-filter
/// coefficients are interpolated back to full resolution.
fn refine_edges(
    doc: &Document,
    guide: Guide,
    mask: &MaskGrid,
    area: IRect,
    radius: f32,
) -> EngineResult<MaskGrid> {
    let area = area.intersect(&doc.canvas_rect());
    let Some(bounds) = mask.nonzero_bounds() else {
        return Ok(mask.clone());
    };
    let reach = radius.ceil() as i32 + 1;
    let bounds = bounds.inflate(reach).intersect(&area);
    if bounds.is_empty() || radius <= 0.0 {
        return Ok(mask.clone());
    }
    let f = ((radius / 16.0).ceil() as i32).max(1);
    let r_low = ((radius / f as f32).round() as usize).max(1);
    let halo = (r_low + matting::matte_reach(r_low) + 1) as i32;
    const TILE: i32 = 256;
    // The reduced grid covers `area`; tiles are visited only near `bounds`.
    let grid = IRect::new(0, 0, (area.w + f - 1) / f, (area.h + f - 1) / f);
    let near = IRect::new(
        (bounds.x - area.x) / f,
        (bounds.y - area.y) / f,
        (bounds.right() - area.x + f - 1) / f - (bounds.x - area.x) / f,
        (bounds.bottom() - area.y + f - 1) / f - (bounds.y - area.y) / f,
    );
    let full_of = |r: IRect| {
        IRect::new(area.x + r.x * f, area.y + r.y * f, r.w * f, r.h * f).intersect(&area)
    };
    let mut out = mask.clone();
    let mut ty = near.y - near.y.rem_euclid(TILE);
    while ty < near.bottom() {
        let mut tx = near.x - near.x.rem_euclid(TILE);
        while tx < near.right() {
            let tile = IRect::new(tx, ty, TILE, TILE).intersect(&grid);
            tx += TILE;
            if tile.is_empty() {
                continue;
            }
            let reg = tile.inflate(halo).intersect(&grid);
            let (w, h) = (reg.w as usize, reg.h as usize);
            // Reduced mask.
            let full = full_of(reg);
            let mut msum = vec![0.0f32; w * h];
            let mut count = vec![0.0f32; w * h];
            for chunk in chunks_of(full) {
                let v = mask.read_u8(chunk);
                for y in 0..chunk.h {
                    for x in 0..chunk.w {
                        let li = ((chunk.y + y - area.y) / f - reg.y) as usize * w
                            + ((chunk.x + x - area.x) / f - reg.x) as usize;
                        msum[li] += v[(y * chunk.w + x) as usize] as f32 / 255.0;
                        count[li] += 1.0;
                    }
                }
            }
            let mlow: Vec<f32> = msum
                .iter()
                .zip(&count)
                .map(|(s, n)| s / n.max(1.0))
                .collect();
            let band = edge_band(&mlow, IRect::new(0, 0, reg.w, reg.h), r_low);
            let local = IRect::new(tile.x - reg.x, tile.y - reg.y, tile.w, tile.h);
            let any = (local.y..local.bottom())
                .any(|y| (local.x..local.right()).any(|x| band[y as usize * w + x as usize]));
            if !any {
                continue;
            }
            // Reduced guide.
            let mut csum = vec![[0.0f32; 3]; w * h];
            for chunk in chunks_of(full) {
                let rgb = guide.read(doc, chunk)?;
                for y in 0..chunk.h {
                    for x in 0..chunk.w {
                        let li = ((chunk.y + y - area.y) / f - reg.y) as usize * w
                            + ((chunk.x + x - area.x) / f - reg.x) as usize;
                        let c = rgb[(y * chunk.w + x) as usize];
                        for k in 0..3 {
                            csum[li][k] += c[k];
                        }
                    }
                }
            }
            let glow: Vec<[f32; 3]> = csum
                .iter()
                .zip(&count)
                .map(|(c, n)| c.map(|v| v / n.max(1.0)))
                .collect();
            let coef = matting::matte_coefficients(&glow, w, h, &mlow, &band, r_low);
            // Apply at full resolution.
            let sample = |fx: f32, fy: f32| -> ([f32; 4], f32) {
                let fx = fx.clamp(0.0, (w - 1) as f32);
                let fy = fy.clamp(0.0, (h - 1) as f32);
                let (ix, iy) = (fx.floor() as usize, fy.floor() as usize);
                let (jx, jy) = ((ix + 1).min(w - 1), (iy + 1).min(h - 1));
                let (ax, ay) = (fx - ix as f32, fy - iy as f32);
                let mut c = [0.0f32; 4];
                let mut b = 0.0f32;
                for (i, k) in [
                    (iy * w + ix, (1.0 - ax) * (1.0 - ay)),
                    (iy * w + jx, ax * (1.0 - ay)),
                    (jy * w + ix, (1.0 - ax) * ay),
                    (jy * w + jx, ax * ay),
                ] {
                    for (cc, v) in c.iter_mut().zip(coef[i]) {
                        *cc += v * k;
                    }
                    if band[i] {
                        b += k;
                    }
                }
                (c, b)
            };
            for chunk in chunks_of(full_of(tile)) {
                let rgb = guide.read(doc, chunk)?;
                let mut data = mask.read_u8(chunk);
                for y in 0..chunk.h {
                    for x in 0..chunk.w {
                        let i = (y * chunk.w + x) as usize;
                        let fx =
                            ((chunk.x + x - area.x) as f32 + 0.5) / f as f32 - 0.5 - reg.x as f32;
                        let fy =
                            ((chunk.y + y - area.y) as f32 + 0.5) / f as f32 - 0.5 - reg.y as f32;
                        let (c, bw) = sample(fx, fy);
                        if bw <= 0.0 {
                            continue;
                        }
                        let g = rgb[i];
                        let q = (c[0] * g[0] + c[1] * g[1] + c[2] * g[2] + c[3]).clamp(0.0, 1.0);
                        let m = data[i] as f32 / 255.0;
                        data[i] = ((m + (q - m) * bw) * 255.0).round() as u8;
                    }
                }
                out.write_u8(chunk, &data, |_, n| n);
            }
        }
        ty += TILE;
    }
    Ok(out)
}

/// Applies a 256-entry lookup table to every value of the mask.
fn map_mask(m: &MaskGrid, canvas: IRect, lut: &[u8; 256]) -> MaskGrid {
    let mut out = m.clone();
    let Some(b) = m.nonzero_bounds() else {
        return out;
    };
    for chunk in chunks_of(b.intersect(&canvas)) {
        let data: Vec<u8> = m.read_u8(chunk).iter().map(|&v| lut[v as usize]).collect();
        out.write_u8(chunk, &data, |_, n| n);
    }
    out
}

fn lut(f: impl Fn(f32) -> f32) -> [u8; 256] {
    std::array::from_fn(|i| (f(i as f32 / 255.0).clamp(0.0, 1.0) * 255.0).round() as u8)
}

/// The refined selection mask (bounded to the canvas).
fn refined_mask(doc: &Document, guide: Guide, opts: &RefineOptions) -> EngineResult<MaskGrid> {
    let canvas = doc.canvas_rect();
    let sel = doc
        .selection()
        .mask
        .as_ref()
        .ok_or(EngineError::Noop("make a selection first"))?;
    let mut m = bounded(sel, canvas);
    if opts.radius > 0.0 {
        m = refine_edges(doc, guide, &m, canvas, opts.radius)?;
    }
    if opts.smooth > 0.0 {
        // Blur the outline, then restore a crisp transition.
        let sigma = opts.smooth / 20.0;
        let k = (2.5 * sigma).max(1.0);
        m = feather(&m, 2.0 * sigma, canvas)?;
        m = map_mask(&m, canvas, &lut(|v| (v - 0.5) * k + 0.5));
    }
    if opts.feather > 0.0 {
        m = feather(&m, opts.feather, canvas)?;
    }
    if opts.contrast > 0.0 {
        let c = (opts.contrast / 100.0).min(0.999);
        m = map_mask(&m, canvas, &lut(|v| (v - 0.5) / (1.0 - c) + 0.5));
    }
    if opts.shift_edge != 0.0 {
        let k = (opts.shift_edge.abs() / 100.0).min(0.999);
        m = if opts.shift_edge > 0.0 {
            map_mask(&m, canvas, &lut(|v| v / (1.0 - k)))
        } else {
            map_mask(&m, canvas, &lut(|v| (v - k) / (1.0 - k)))
        };
    }
    Ok(m)
}

/// The pixels of a new layer made from `src` and the refined mask `m`:
/// colors are decontaminated when requested, and multiplied by the mask
/// unless the mask goes on the layer.
fn output_pixels(
    doc: &Document,
    src: &RasterContent,
    m: &MaskGrid,
    opts: &RefineOptions,
    apply_mask: bool,
) -> EngineResult<RasterContent> {
    let canvas = doc.canvas_rect();
    let area = if apply_mask {
        m.nonzero_bounds()
            .unwrap_or(IRect::EMPTY)
            .intersect(&src.bounds())
    } else {
        src.bounds()
    }
    .intersect(&canvas);
    let mut out = RasterContent::new(doc.depth());
    let (r_large, r_small) = ((2.0 * opts.radius + 8.0).clamp(16.0, 64.0) as usize, 3usize);
    let halo = (r_large + r_small + 1) as i32;
    let amount = opts.decontaminate_amount / 100.0;
    // Only pixels near soft or unselected parts of the mask are decontaminated.
    let soft = |r: IRect| m.read_u8(r).iter().any(|&v| v < 255);
    let tiles = if opts.decontaminate && amount > 0.0 {
        tiles_of(area, DECONTAMINATE_TILE)
    } else {
        chunks_of(area)
    };
    for chunk in tiles {
        let mut b = ImageBuf::new(chunk)?;
        src.pixels.read_into(&mut b, src.offset);
        let mv = m.read_u8(chunk);
        if opts.decontaminate && amount > 0.0 && soft(chunk) {
            let reg = chunk.inflate(halo).intersect(&canvas);
            let mut rb = ImageBuf::new(reg)?;
            src.pixels.read_into(&mut rb, src.offset);
            let rgb: Vec<[f32; 3]> = rb
                .data
                .chunks_exact(4)
                .map(|p| {
                    if p[3] > 0.0 {
                        [p[0] / p[3], p[1] / p[3], p[2] / p[3]]
                    } else {
                        [0.0; 3]
                    }
                })
                .collect();
            let alpha: Vec<f32> = m.read_u8(reg).iter().map(|&v| v as f32 / 255.0).collect();
            let fg = matting::estimate_foreground(
                &rgb,
                &alpha,
                reg.w as usize,
                reg.h as usize,
                r_large,
                r_small,
            );
            for y in 0..chunk.h {
                for x in 0..chunk.w {
                    let i = (y * chunk.w + x) as usize;
                    let ri = ((chunk.y + y - reg.y) * reg.w + (chunk.x + x - reg.x)) as usize;
                    if mv[i] == 255 {
                        continue;
                    }
                    let p = &mut b.data[i * 4..i * 4 + 4];
                    let a = p[3];
                    for k in 0..3 {
                        let c = rgb[ri][k];
                        p[k] = (c + (fg[ri][k] - c) * amount) * a;
                    }
                }
            }
        }
        if apply_mask {
            for (p, &v) in b.data.chunks_exact_mut(4).zip(&mv) {
                let k = v as f32 / 255.0;
                p.iter_mut().for_each(|c| *c *= k);
            }
        }
        out.pixels.write_from(&b, chunk, (0, 0));
    }
    Ok(out)
}

/// Select ▸ Select and Mask: refines the selection and outputs it.
/// Returns the new layer for the layer outputs.
pub fn select_and_mask(
    doc: &mut Document,
    layer: Option<LayerId>,
    opts: RefineOptions,
) -> EngineResult<Option<LayerId>> {
    opts.validate()?;
    let guide = Guide::resolve(doc, layer, opts.sample_all_layers)?;
    let m = refined_mask(doc, guide, &opts)?;
    match opts.output {
        RefineOutput::Selection => {
            doc.transact("Select and Mask", |d| {
                d.set_selection(Selection { mask: Some(m) })
            })?;
            Ok(None)
        }
        RefineOutput::LayerMask => {
            let id = layer.ok_or(EngineError::Noop("no active layer"))?;
            if doc.layer(id).is_some_and(|l| l.locks.all) {
                return Err(EngineError::LayerLocked);
            }
            doc.transact("Select and Mask", |d| {
                let l = d.layer_mut(id)?;
                if l.background {
                    // As in common editors, the background becomes a layer.
                    l.background = false;
                    l.name = "Layer 0".into();
                }
                l.mask = Some(LayerMask {
                    grid: m,
                    ..LayerMask::reveal_all()
                });
                d.set_selection(Selection::none())?;
                d.mark_all_dirty();
                Ok(None)
            })
        }
        RefineOutput::NewLayer | RefineOutput::NewLayerWithMask => {
            let id = layer.ok_or(EngineError::Noop("no active layer"))?;
            let l = doc.layer(id).ok_or(EngineError::LayerNotFound(id.0))?;
            let src = l
                .pixel_content()
                .ok_or(EngineError::UnsupportedLayerKind("layer has no pixels"))?
                .clone();
            let name = format!("{} copy", l.name);
            let with_mask = opts.output == RefineOutput::NewLayerWithMask;
            let pixels = output_pixels(doc, &src, &m, &opts, !with_mask)?;
            doc.transact("Select and Mask", |d| {
                let nid = d.alloc_id();
                let mut nl = Layer::new(nid, &name, LayerKind::Raster(pixels));
                if with_mask {
                    nl.mask = Some(LayerMask {
                        grid: m,
                        ..LayerMask::reveal_all()
                    });
                }
                d.insert_above(nl, Some(id))?;
                d.layer_mut(id)?.visible = false;
                d.active_layer = Some(nid);
                d.set_selection(Selection::none())?;
                d.mark_all_dirty();
                Ok(Some(nid))
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::select::{SelectShape, select_shape};
    use engine_core::pixel::BitDepth;

    /// An orange disc (radius 30, center 60,50) on a teal background, on a
    /// single raster layer.
    fn scene() -> (Document, LayerId) {
        let mut doc = Document::new("t", 120, 100, BitDepth::U8).expect("doc");
        let id = doc
            .transact("l", |d| d.new_raster_layer("Photo", None))
            .expect("layer");
        let rect = doc.canvas_rect();
        let mut b = ImageBuf::new(rect).expect("buf");
        for y in 0..rect.h {
            for x in 0..rect.w {
                let i = ((y * rect.w + x) * 4) as usize;
                let (dx, dy) = (x as f32 + 0.5 - 60.0, y as f32 + 0.5 - 50.0);
                // Anti-aliased edge.
                let a = (30.5 - (dx * dx + dy * dy).sqrt()).clamp(0.0, 1.0);
                let c = [0.15 + 0.75 * a, 0.5 + 0.05 * a, 0.55 - 0.35 * a];
                b.data[i..i + 4].copy_from_slice(&[c[0], c[1], c[2], 1.0]);
            }
        }
        doc.transact("p", |d| match &mut d.layer_mut(id)?.kind {
            LayerKind::Raster(r) => {
                r.pixels.write_from(&b, rect, (0, 0));
                Ok(())
            }
            _ => Err(EngineError::Noop("raster")),
        })
        .expect("paint");
        (doc, id)
    }

    fn inside(x: i32, y: i32) -> bool {
        let (dx, dy) = (x as f32 + 0.5 - 60.0, y as f32 + 0.5 - 50.0);
        dx * dx + dy * dy < 900.0
    }

    fn quick(doc: &mut Document, id: LayerId, mode: CombineMode, pts: &[(f64, f64)], size: f32) {
        let mut q = QuickSelect::begin(
            doc,
            Some(id),
            QuickSelectOptions {
                mode,
                size,
                sample_all_layers: false,
                auto_enhance: false,
            },
        )
        .expect("begin");
        let pts: Vec<Point> = pts.iter().map(|&(x, y)| Point { x, y }).collect();
        q.add_points(doc, &pts).expect("add");
        q.end(doc).expect("end");
    }

    /// Pixels on the wrong side, ignoring the disc's anti-aliased rim.
    fn mismatches(doc: &Document) -> usize {
        let m = doc.selection().mask.clone().expect("selection");
        let mut n = 0;
        for y in 0..100 {
            for x in 0..120 {
                let d = (x as f32 + 0.5 - 60.0).hypot(y as f32 + 0.5 - 50.0);
                if (29.0..31.0).contains(&d) {
                    continue;
                }
                if (m.get(x, y) >= 128) != inside(x, y) {
                    n += 1;
                }
            }
        }
        n
    }

    #[test]
    fn quick_selection_grows_into_the_object_and_is_one_undo_step() {
        let (mut doc, id) = scene();
        let before = doc.history().len();
        quick(
            &mut doc,
            id,
            CombineMode::Replace,
            &[(55.0, 50.0), (65.0, 50.0)],
            8.0,
        );
        assert_eq!(mismatches(&doc), 0);
        assert_eq!(doc.history().len(), before + 1);
        assert_eq!(
            doc.history().labels().last().copied(),
            Some("Quick Selection")
        );
    }

    #[test]
    fn a_click_selects_a_flat_object_larger_than_the_brush_region() {
        // An orange rectangle (100–300 × 75–225) on teal, much larger than
        // the region around a 30 px stroke.
        let mut doc = Document::new("t", 400, 300, BitDepth::U8).expect("doc");
        let id = doc
            .transact("l", |d| d.new_raster_layer("Photo", None))
            .expect("layer");
        let rect = doc.canvas_rect();
        let mut b = ImageBuf::new(rect).expect("buf");
        for (i, p) in b.data.chunks_exact_mut(4).enumerate() {
            let (x, y) = ((i % 400) as i32, (i / 400) as i32);
            let inside = (100..300).contains(&x) && (75..225).contains(&y);
            p.copy_from_slice(&if inside {
                [0.9, 0.55, 0.2, 1.0]
            } else {
                [0.15, 0.5, 0.55, 1.0]
            });
        }
        doc.transact("p", |d| match &mut d.layer_mut(id)?.kind {
            LayerKind::Raster(r) => {
                r.pixels.write_from(&b, rect, (0, 0));
                Ok(())
            }
            _ => Err(EngineError::Noop("raster")),
        })
        .expect("paint");
        quick(
            &mut doc,
            id,
            CombineMode::Replace,
            &[(190.0, 150.0), (210.0, 150.0)],
            30.0,
        );
        let m = doc.selection().mask.clone().expect("selection");
        for (x, y) in [(101, 76), (298, 223), (200, 150), (101, 223)] {
            assert_eq!(m.get(x, y), 255, "({x}, {y}) selected");
        }
        for (x, y) in [(99, 150), (300, 150), (200, 74), (200, 225), (10, 10)] {
            assert_eq!(m.get(x, y), 0, "({x}, {y}) not selected");
        }
    }

    #[test]
    fn regions_cut_on_a_reduced_grid_keep_pixel_accurate_edges() {
        // A 200 px brush: its region exceeds the graph cut's sample budget,
        // so the cut runs on blocks; the edges still land on the pixel grid
        // of the image (an orange square 300–700 × 300–700 on teal).
        let mut doc = Document::new("t", 1000, 1000, BitDepth::U8).expect("doc");
        let id = doc
            .transact("l", |d| d.new_raster_layer("Photo", None))
            .expect("layer");
        let rect = doc.canvas_rect();
        let mut b = ImageBuf::new(rect).expect("buf");
        for (i, p) in b.data.chunks_exact_mut(4).enumerate() {
            let (x, y) = ((i % 1000) as i32, (i / 1000) as i32);
            let inside = (301..701).contains(&x) && (301..701).contains(&y);
            p.copy_from_slice(&if inside {
                [0.9, 0.55, 0.2, 1.0]
            } else {
                [0.15, 0.5, 0.55, 1.0]
            });
        }
        doc.transact("p", |d| match &mut d.layer_mut(id)?.kind {
            LayerKind::Raster(r) => {
                r.pixels.write_from(&b, rect, (0, 0));
                Ok(())
            }
            _ => Err(EngineError::Noop("raster")),
        })
        .expect("paint");
        quick(&mut doc, id, CombineMode::Replace, &[(500.0, 500.0)], 200.0);
        let m = doc.selection().mask.clone().expect("selection");
        for x in [301, 450, 700] {
            assert!(m.get(x, 301) >= 250 && m.get(x, 700) >= 250, "x={x} inside");
            assert!(m.get(x, 300) <= 5 && m.get(x, 701) <= 5, "x={x} outside");
        }
    }

    #[test]
    fn quick_selection_subtracts_the_painted_region() {
        let (mut doc, id) = scene();
        select_shape(
            &mut doc,
            &SelectShape::Rect {
                x: 0.0,
                y: 0.0,
                w: 120.0,
                h: 100.0,
            },
            CombineMode::Replace,
            false,
            0.0,
        )
        .expect("all");
        quick(&mut doc, id, CombineMode::Subtract, &[(60.0, 50.0)], 6.0);
        // The disc is removed; the background stays selected.
        let m = doc.selection().mask.clone().expect("selection");
        assert_eq!(m.get(60, 50), 0);
        assert_eq!(m.get(5, 5), 255);
        let outside = (0..100)
            .flat_map(|y| (0..120).map(move |x| (x, y)))
            .filter(|&(x, y)| {
                let d = (x as f32 + 0.5 - 60.0).hypot(y as f32 + 0.5 - 50.0);
                !(29.0..31.0).contains(&d)
            });
        assert_eq!(
            outside.count(),
            mismatches(&doc),
            "the selection is the complement of the disc"
        );
    }

    #[test]
    fn quick_selection_in_replace_mode_drops_the_old_selection_and_keeps_reselect() {
        let (mut doc, id) = scene();
        select_shape(
            &mut doc,
            &SelectShape::Rect {
                x: 0.0,
                y: 0.0,
                w: 10.0,
                h: 10.0,
            },
            CombineMode::Replace,
            false,
            0.0,
        )
        .expect("rect");
        quick(&mut doc, id, CombineMode::Replace, &[(60.0, 50.0)], 6.0);
        assert_eq!(doc.selection().mask.as_ref().map(|m| m.get(2, 2)), Some(0));
        assert!(doc.undo());
        assert_eq!(
            doc.selection().mask.as_ref().map(|m| m.get(2, 2)),
            Some(255)
        );
    }

    #[test]
    fn select_and_mask_refines_a_rough_selection_to_the_object_edge() {
        let (mut doc, id) = scene();
        // A rough polygon inside the disc, ~4 px short of its edge.
        select_shape(
            &mut doc,
            &SelectShape::Ellipse {
                x: 34.0,
                y: 24.0,
                w: 52.0,
                h: 52.0,
            },
            CombineMode::Replace,
            false,
            0.0,
        )
        .expect("ellipse");
        let rough = mismatches(&doc);
        select_and_mask(
            &mut doc,
            Some(id),
            RefineOptions {
                radius: 8.0,
                ..Default::default()
            },
        )
        .expect("refine");
        let refined = mismatches(&doc);
        assert!(refined * 4 < rough, "{rough} → {refined}");
        // Anti-aliased edge pixels get fractional alpha.
        let m = doc.selection().mask.clone().expect("selection");
        let soft = (0..120)
            .filter(|&x| (1..255).contains(&m.get(x, 50)))
            .count();
        assert!(soft >= 1, "soft edge pixels");
    }

    #[test]
    fn large_radii_run_on_a_reduced_grid_with_the_same_result_shape() {
        let (mut doc, id) = scene();
        select_shape(
            &mut doc,
            &SelectShape::Ellipse {
                x: 34.0,
                y: 24.0,
                w: 52.0,
                h: 52.0,
            },
            CombineMode::Replace,
            false,
            0.0,
        )
        .expect("ellipse");
        select_and_mask(
            &mut doc,
            Some(id),
            RefineOptions {
                radius: 20.0,
                ..Default::default()
            },
        )
        .expect("refine");
        assert!(mismatches(&doc) < 20, "{}", mismatches(&doc));
    }

    #[test]
    fn global_refinements_feather_contrast_and_shift() {
        let (mut doc, id) = scene();
        let rect = SelectShape::Rect {
            x: 20.0,
            y: 20.0,
            w: 40.0,
            h: 40.0,
        };
        select_shape(&mut doc, &rect, CombineMode::Replace, false, 0.0).expect("rect");
        select_and_mask(
            &mut doc,
            Some(id),
            RefineOptions {
                feather: 6.0,
                ..Default::default()
            },
        )
        .expect("feather");
        let m = doc.selection().mask.clone().expect("selection");
        let edge = m.get(20, 40);
        assert!((100..160).contains(&edge), "{edge}");
        select_and_mask(
            &mut doc,
            Some(id),
            RefineOptions {
                contrast: 100.0,
                ..Default::default()
            },
        )
        .expect("contrast");
        let m = doc.selection().mask.clone().expect("selection");
        assert!(m.get(21, 40) == 255 && m.get(18, 40) == 0);
        select_shape(&mut doc, &rect, CombineMode::Replace, false, 0.0).expect("rect");
        select_and_mask(
            &mut doc,
            Some(id),
            RefineOptions {
                feather: 6.0,
                shift_edge: 50.0,
                ..Default::default()
            },
        )
        .expect("shift");
        assert!(
            doc.selection()
                .mask
                .as_ref()
                .is_some_and(|m| m.get(19, 40) > 200)
        );
    }

    #[test]
    fn outputs_to_a_layer_mask_and_new_layers() {
        let (mut doc, id) = scene();
        let ellipse = SelectShape::Ellipse {
            x: 30.0,
            y: 20.0,
            w: 60.0,
            h: 60.0,
        };
        select_shape(&mut doc, &ellipse, CombineMode::Replace, false, 0.0).expect("ellipse");
        let out = select_and_mask(
            &mut doc,
            Some(id),
            RefineOptions {
                output: RefineOutput::NewLayer,
                ..Default::default()
            },
        )
        .expect("new layer")
        .expect("id");
        let nl = doc.layer(out).expect("layer");
        assert!(nl.mask.is_none() && nl.name == "Photo copy");
        assert!(!doc.layer(id).expect("src").visible, "the source is hidden");
        assert!(!doc.selection().is_active(), "deselected");
        let px = |doc: &Document, l: LayerId, x: i32, y: i32| {
            let r = doc.layer(l).and_then(|l| l.raster()).expect("raster");
            let mut b = ImageBuf::new(IRect::new(x, y, 1, 1)).expect("px");
            r.pixels.read_into(&mut b, r.offset);
            [b.data[0], b.data[1], b.data[2], b.data[3]]
        };
        assert_eq!(px(&doc, out, 5, 5)[3], 0.0);
        assert!(px(&doc, out, 60, 50)[3] > 0.99);

        assert!(doc.undo());
        let out = select_and_mask(
            &mut doc,
            Some(id),
            RefineOptions {
                output: RefineOutput::NewLayerWithMask,
                ..Default::default()
            },
        )
        .expect("with mask")
        .expect("id");
        let nl = doc.layer(out).expect("layer");
        assert!(
            nl.mask
                .as_ref()
                .is_some_and(|m| m.grid.get(60, 50) == 255 && m.grid.get(5, 5) == 0)
        );
        assert!(
            px(&doc, out, 5, 5)[3] > 0.99,
            "the pixels are kept under the mask"
        );

        assert!(doc.undo());
        select_and_mask(
            &mut doc,
            Some(id),
            RefineOptions {
                output: RefineOutput::LayerMask,
                ..Default::default()
            },
        )
        .expect("mask");
        assert!(
            doc.layer(id)
                .and_then(|l| l.mask.as_ref())
                .is_some_and(|m| m.grid.get(60, 50) == 255)
        );
    }

    #[test]
    fn decontamination_replaces_fringe_colors_on_the_new_layer() {
        let (mut doc, id) = scene();
        let ellipse = SelectShape::Ellipse {
            x: 29.5,
            y: 19.5,
            w: 61.0,
            h: 61.0,
        };
        select_shape(&mut doc, &ellipse, CombineMode::Replace, true, 0.0).expect("ellipse");
        let opts = RefineOptions {
            decontaminate: true,
            output: RefineOutput::NewLayerWithMask,
            ..Default::default()
        };
        let out = select_and_mask(&mut doc, Some(id), opts)
            .expect("output")
            .expect("id");
        let r = doc.layer(out).and_then(|l| l.raster()).expect("raster");
        // A half-selected pixel just outside the disc: teal in the source,
        // orange after decontamination.
        let mut b = ImageBuf::new(IRect::new(29, 50, 1, 1)).expect("px");
        r.pixels.read_into(&mut b, r.offset);
        let red = b.data[0] / b.data[3];
        assert!(red > 0.6, "red {red}");
        // Decontamination needs a layer output.
        let bad = RefineOptions {
            decontaminate: true,
            ..Default::default()
        };
        assert!(select_and_mask(&mut doc, Some(id), bad).is_err());
    }
}
