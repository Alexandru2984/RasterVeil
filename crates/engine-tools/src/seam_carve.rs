//! Content-Aware Scale: forward-energy seam carving (Avidan & Shamir 2007;
//! Rubinstein, Shamir & Avidan 2008).
//!
//! Resizes a layer's content while preserving salient structures, optional
//! alpha-channel protection masks, and optional skin-tone protection. An
//! `amount` parameter blends between uniform scaling (0) and full seam
//! carving (1).

use crate::region::editable_raster;
use engine_core::buffer::{ImageBuf, MaskBuf};
use engine_core::error::{EngineError, EngineResult};
use engine_core::geom::IRect;
use engine_core::ids::LayerId;
use engine_document::Document;
use engine_document::layer::RasterContent;
use engine_filters::resample::{Filter, sample};
use serde::{Deserialize, Serialize};

/// Largest source or target working area (pixels) accepted for seam carving.
pub const MAX_SEAM_PIXELS: u64 = 4_000_000;
/// Largest single dimension (pixels).
pub const MAX_SEAM_DIM: u32 = 8192;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ContentAwareScaleOptions {
    /// Target width of the layer's content bounds, in pixels.
    pub width: u32,
    /// Target height of the layer's content bounds, in pixels.
    pub height: u32,
    /// Blend between uniform scaling (0) and full seam carving (1).
    #[serde(default = "one")]
    pub amount: f32,
    /// Optional document alpha channel whose white pixels protect subjects.
    #[serde(default)]
    pub protect_channel: Option<u32>,
    /// Adds protection energy to human skin tones (YCbCr detector).
    #[serde(default)]
    pub protect_skin: bool,
    #[serde(default = "default_filter")]
    pub filter: Filter,
}

fn one() -> f32 {
    1.0
}

fn default_filter() -> Filter {
    Filter::Bicubic
}

/// Premultiplied RGBA luminance scaled by alpha (so transparent areas carve first).
#[inline]
fn luma(px: [f32; 4]) -> f32 {
    0.299 * px[0] + 0.587 * px[1] + 0.114 * px[2]
}

/// Classical YCbCr skin-tone likelihood in `0..=1` (no ML).
fn skin_likelihood(px: [f32; 4]) -> f32 {
    let a = px[3];
    if a < 0.2 {
        return 0.0;
    }
    let inv = 1.0 / a;
    let r = (px[0] * inv).clamp(0.0, 1.0);
    let g = (px[1] * inv).clamp(0.0, 1.0);
    let b = (px[2] * inv).clamp(0.0, 1.0);
    let y = 0.299 * r + 0.587 * g + 0.114 * b;
    if y < 0.15 {
        return 0.0;
    }
    let cb = 128.0 - 37.797 * r - 74.203 * g + 112.0 * b;
    let cr = 128.0 + 112.0 * r - 93.786 * g - 18.214 * b;
    let dcb = (cb - 102.0) / 22.0;
    let dcr = (cr - 153.0) / 20.0;
    let d2 = dcb * dcb + dcr * dcr;
    if d2 > 6.0 { 0.0 } else { (-0.5 * d2).exp() * a }
}

struct Plane {
    w: usize,
    h: usize,
    px: Vec<[f32; 4]>,
    prot: Vec<f32>,
}

impl Plane {
    fn transpose(&self) -> Plane {
        let mut px = vec![[0.0; 4]; self.w * self.h];
        let mut prot = vec![0.0; self.w * self.h];
        for y in 0..self.h {
            for x in 0..self.w {
                let s = y * self.w + x;
                let d = x * self.h + y;
                px[d] = self.px[s];
                prot[d] = self.prot[s];
            }
        }
        Plane {
            w: self.h,
            h: self.w,
            px,
            prot,
        }
    }

    /// Finds one lowest forward-energy vertical seam (one column index per row).
    fn find_vertical_seam(
        &self,
        luma_buf: &mut [f32],
        dp: &mut [f32],
        back: &mut [i8],
    ) -> Vec<usize> {
        let w = self.w;
        let h = self.h;
        for i in 0..w * h {
            luma_buf[i] = luma(self.px[i]);
        }
        for x in 0..w {
            let xl = x.saturating_sub(1);
            let xr = (x + 1).min(w - 1);
            let cu = (luma_buf[xr] - luma_buf[xl]).abs();
            // Slight preference to carve transparent edges first.
            let alpha_cost = self.px[x][3] * 0.05;
            dp[x] = cu + self.prot[x] + alpha_cost;
            back[x] = 0;
        }
        for y in 1..h {
            let row = y * w;
            let prev = (y - 1) * w;
            for x in 0..w {
                let xl = x.saturating_sub(1);
                let xr = (x + 1).min(w - 1);
                let up = luma_buf[prev + x];
                let left = luma_buf[row + xl];
                let right = luma_buf[row + xr];
                let cu = (right - left).abs();
                let mut best = dp[prev + x] + cu;
                let mut dir = 0i8;
                if x > 0 {
                    let cl = cu + (up - left).abs();
                    let cand = dp[prev + x - 1] + cl;
                    if cand < best {
                        best = cand;
                        dir = -1;
                    }
                }
                if x + 1 < w {
                    let cr = cu + (up - right).abs();
                    let cand = dp[prev + x + 1] + cr;
                    if cand < best {
                        best = cand;
                        dir = 1;
                    }
                }
                let grad = 0.25 * (cu + (luma_buf[row + x] - up).abs());
                let alpha_cost = self.px[row + x][3] * 0.05;
                dp[row + x] = best + grad + self.prot[row + x] + alpha_cost;
                back[row + x] = dir;
            }
        }
        let last_row = (h - 1) * w;
        let mut best_x = 0;
        let mut best_v = dp[last_row];
        for x in 1..w {
            if dp[last_row + x] < best_v {
                best_v = dp[last_row + x];
                best_x = x;
            }
        }
        let mut seam = vec![0usize; h];
        let mut cx = best_x;
        for y in (0..h).rev() {
            seam[y] = cx;
            let d = back[y * w + cx];
            cx = (cx as isize + d as isize).clamp(0, (w - 1) as isize) as usize;
        }
        seam
    }

    /// Removes one vertical seam in place, reducing `self.w` by 1.
    fn remove_vertical_seam(&mut self, seam: &[usize]) {
        let old_w = self.w;
        let new_w = old_w - 1;
        for y in 0..self.h {
            let sx = seam[y];
            let src_row = y * old_w;
            let dst_row = y * new_w;
            for x in 0..sx {
                self.px[dst_row + x] = self.px[src_row + x];
                self.prot[dst_row + x] = self.prot[src_row + x];
            }
            for x in sx..new_w {
                self.px[dst_row + x] = self.px[src_row + x + 1];
                self.prot[dst_row + x] = self.prot[src_row + x + 1];
            }
        }
        self.w = new_w;
        self.px.truncate(new_w * self.h);
        self.prot.truncate(new_w * self.h);
    }

    /// Shrinks width to `target_w` (< `self.w`).
    fn shrink_width(&mut self, target_w: usize) {
        let mut luma_buf = vec![0.0f32; self.w * self.h];
        let mut dp = vec![0.0f32; self.w * self.h];
        let mut back = vec![0i8; self.w * self.h];
        while self.w > target_w && self.w > 1 {
            let n = self.w * self.h;
            let seam = self.find_vertical_seam(&mut luma_buf[..n], &mut dp[..n], &mut back[..n]);
            self.remove_vertical_seam(&seam);
        }
    }

    /// Enlarges width to `target_w` (> `self.w`) in bounded passes so no
    /// single low-energy column gets stretched excessively.
    fn enlarge_width(&mut self, target_w: usize) {
        while self.w < target_w {
            let k = (target_w - self.w).min((self.w / 2).max(1));
            let orig_w = self.w;
            let h = self.h;
            // Track original x indices while carving `k` seams on a scratch copy.
            let mut work = Plane {
                w: orig_w,
                h,
                px: self.px.clone(),
                prot: self.prot.clone(),
            };
            let mut orig_x: Vec<usize> = (0..h).flat_map(|_| 0..orig_w).collect();
            let mut per_row: Vec<Vec<usize>> = vec![Vec::with_capacity(k); h];
            let mut luma_buf = vec![0.0f32; orig_w * h];
            let mut dp = vec![0.0f32; orig_w * h];
            let mut back = vec![0i8; orig_w * h];

            for _ in 0..k {
                if work.w <= 1 {
                    break;
                }
                let n = work.w * h;
                let seam =
                    work.find_vertical_seam(&mut luma_buf[..n], &mut dp[..n], &mut back[..n]);
                let old_w = work.w;
                let new_w = old_w - 1;
                for y in 0..h {
                    let sx = seam[y];
                    per_row[y].push(orig_x[y * old_w + sx]);
                    let src_row = y * old_w;
                    let dst_row = y * new_w;
                    for x in 0..sx {
                        orig_x[dst_row + x] = orig_x[src_row + x];
                    }
                    for x in sx..new_w {
                        orig_x[dst_row + x] = orig_x[src_row + x + 1];
                    }
                }
                orig_x.truncate(new_w * h);
                work.remove_vertical_seam(&seam);
            }

            let actual_k = per_row.first().map_or(0, |r| r.len());
            if actual_k == 0 {
                break;
            }
            let new_w = orig_w + actual_k;
            let mut new_px = vec![[0.0; 4]; new_w * h];
            let mut new_prot = vec![0.0; new_w * h];
            for (y, seams) in per_row.iter_mut().enumerate() {
                seams.sort_unstable();
                let mut si = 0usize;
                let mut dx = 0usize;
                for x in 0..orig_w {
                    let cur = self.px[y * orig_w + x];
                    let cur_p = self.prot[y * orig_w + x];
                    new_px[y * new_w + dx] = cur;
                    new_prot[y * new_w + dx] = cur_p;
                    dx += 1;
                    while si < seams.len() && seams[si] == x {
                        let next = self.px[y * orig_w + (x + 1).min(orig_w - 1)];
                        let next_p = self.prot[y * orig_w + (x + 1).min(orig_w - 1)];
                        let mut avg = [0.0f32; 4];
                        for c in 0..4 {
                            avg[c] = 0.5 * (cur[c] + next[c]);
                        }
                        new_px[y * new_w + dx] = avg;
                        new_prot[y * new_w + dx] = 0.5 * (cur_p + next_p);
                        dx += 1;
                        si += 1;
                    }
                }
            }
            self.w = new_w;
            self.px = new_px;
            self.prot = new_prot;
        }
    }

    fn resize_width(&mut self, target_w: usize) {
        if target_w < self.w {
            self.shrink_width(target_w);
        } else if target_w > self.w {
            self.enlarge_width(target_w);
        }
    }
}

/// Uniformly resamples `src` to `dst_rect`.
fn resample_buf(src: &ImageBuf, dst_rect: IRect, filter: Filter) -> EngineResult<ImageBuf> {
    let mut out = ImageBuf::new(dst_rect)?;
    let sx = src.rect.w as f32 / dst_rect.w as f32;
    let sy = src.rect.h as f32 / dst_rect.h as f32;
    for y in dst_rect.y..dst_rect.bottom() {
        let qy = src.rect.y as f32 + ((y - dst_rect.y) as f32 + 0.5) * sy;
        let row = out.row_mut(y);
        for (rx, px) in row.chunks_exact_mut(4).enumerate() {
            let qx = src.rect.x as f32 + (rx as f32 + 0.5) * sx;
            px.copy_from_slice(&sample(src, qx, qy, filter));
        }
    }
    Ok(out)
}

/// Applies Content-Aware Scale to a raster layer as one undoable transaction.
pub fn content_aware_scale(
    doc: &mut Document,
    id: LayerId,
    opts: &ContentAwareScaleOptions,
) -> EngineResult<()> {
    if opts.width == 0
        || opts.height == 0
        || opts.width > MAX_SEAM_DIM
        || opts.height > MAX_SEAM_DIM
    {
        return Err(EngineError::InvalidParameter(format!(
            "target size must be between 1 and {MAX_SEAM_DIM} px"
        )));
    }
    if !(opts.amount.is_finite() && (0.0..=1.0).contains(&opts.amount)) {
        return Err(EngineError::InvalidParameter(
            "amount must be within 0–1".into(),
        ));
    }
    if (opts.width as u64) * (opts.height as u64) > MAX_SEAM_PIXELS {
        return Err(EngineError::InvalidParameter(
            "target size too large for Content-Aware Scale (4 MP max)".into(),
        ));
    }

    let rc = editable_raster(doc, id)?.clone();
    let src_bounds = rc
        .pixels
        .content_bounds()
        .translate(rc.offset.0, rc.offset.1);
    if src_bounds.is_empty() {
        return Err(EngineError::Noop("the layer is empty"));
    }
    if src_bounds.area() > MAX_SEAM_PIXELS {
        return Err(EngineError::InvalidParameter(
            "layer is too large for Content-Aware Scale (4 MP max)".into(),
        ));
    }

    let w0 = src_bounds.w as usize;
    let h0 = src_bounds.h as usize;
    let target_w = opts.width as usize;
    let target_h = opts.height as usize;
    if w0 == target_w && h0 == target_h {
        return Err(EngineError::Noop("size is unchanged"));
    }

    let mut src_buf = ImageBuf::new(src_bounds)?;
    rc.pixels.read_into(&mut src_buf, rc.offset);

    // Split resize between seam carving (proportional to `amount`) and uniform resampling.
    let ca_w = ((w0 as f32 + (target_w as f32 - w0 as f32) * opts.amount).round() as usize)
        .clamp(1, MAX_SEAM_DIM as usize);
    let ca_h = ((h0 as f32 + (target_h as f32 - h0 as f32) * opts.amount).round() as usize)
        .clamp(1, MAX_SEAM_DIM as usize);

    let carved_buf = if ca_w == w0 && ca_h == h0 {
        src_buf
    } else {
        let mut prot = vec![0.0f32; w0 * h0];
        if let Some(cid) = opts.protect_channel {
            let ch = doc
                .channel(cid)
                .ok_or_else(|| EngineError::InvalidParameter(format!("no alpha channel {cid}")))?;
            let mut mb = MaskBuf::new(src_bounds, 0.0)?;
            ch.mask.read_into(&mut mb, (0, 0));
            for (p, &m) in prot.iter_mut().zip(&mb.data) {
                *p += m * 1000.0;
            }
        }
        let px: Vec<[f32; 4]> = src_buf
            .data
            .chunks_exact(4)
            .map(|c| [c[0], c[1], c[2], c[3]])
            .collect();
        if opts.protect_skin {
            for (p, &c) in prot.iter_mut().zip(&px) {
                *p += skin_likelihood(c) * 250.0;
            }
        }
        let mut plane = Plane {
            w: w0,
            h: h0,
            px,
            prot,
        };
        if ca_w != w0 {
            plane.resize_width(ca_w);
        }
        if ca_h != h0 {
            let mut t = plane.transpose();
            t.resize_width(ca_h);
            plane = t.transpose();
        }
        let rect = IRect::new(src_bounds.x, src_bounds.y, plane.w as i32, plane.h as i32);
        let mut buf = ImageBuf::new(rect)?;
        for (dst, src) in buf.data.chunks_exact_mut(4).zip(&plane.px) {
            dst.copy_from_slice(src);
        }
        buf
    };

    let dst_rect = IRect::new(src_bounds.x, src_bounds.y, target_w as i32, target_h as i32);
    let final_buf = if carved_buf.rect == dst_rect {
        carved_buf
    } else {
        resample_buf(&carved_buf, dst_rect, opts.filter)?
    };

    let depth = doc.depth();
    let canvas = doc.canvas_rect();
    let mut new_rc = RasterContent::new(depth);
    new_rc.pixels.write_from(&final_buf, dst_rect, (0, 0));

    doc.transact("Content-Aware Scale", |d| {
        let l = d.layer_mut(id)?;
        let before = l.affected_bounds(canvas);
        if let Some(r) = l.raster_mut() {
            *r = new_rc;
        }
        let after = l.affected_bounds(canvas);
        d.mark_dirty(before.union(&after).intersect(&canvas));
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use engine_core::mask::MaskGrid;
    use engine_core::pixel::BitDepth;

    /// A 120×60 image with flat gray background and a high-contrast 20px
    /// red pillar at x = 50..70.
    fn pillar_doc() -> (Document, LayerId) {
        let mut doc = Document::new("Carve", 120, 60, BitDepth::U8).expect("doc");
        let rect = IRect::new(0, 0, 120, 60);
        let mut buf = ImageBuf::new(rect).expect("buf");
        for y in 0..60 {
            let row = buf.row_mut(y);
            for x in 0..120 {
                let i = x as usize * 4;
                if (50..70).contains(&x) {
                    // Checkerboard pillar so interior has strong gradient energy too.
                    let v = if ((x + y) % 2) == 0 { 1.0 } else { 0.1 };
                    row[i..i + 4].copy_from_slice(&[v, 0.0, 0.0, 1.0]);
                } else {
                    row[i..i + 4].copy_from_slice(&[0.5, 0.5, 0.5, 1.0]);
                }
            }
        }
        let id = doc
            .transact("draw", |d| {
                let id = d.new_raster_layer("L", None)?;
                d.layer_mut(id)?
                    .raster_mut()
                    .expect("r")
                    .pixels
                    .write_from(&buf, rect, (0, 0));
                Ok(id)
            })
            .expect("draw");
        (doc, id)
    }

    #[test]
    fn shrinking_carves_flat_background_and_preserves_subject_width() {
        let (mut doc, id) = pillar_doc();
        content_aware_scale(
            &mut doc,
            id,
            &ContentAwareScaleOptions {
                width: 80,
                height: 60,
                amount: 1.0,
                protect_channel: None,
                protect_skin: false,
                filter: Filter::Bicubic,
            },
        )
        .expect("scale");
        let rc = doc.layer(id).expect("l").raster().expect("r");
        let b = rc.pixels.content_bounds();
        assert_eq!((b.w, b.h), (80, 60));
        // Count red-channel dominant pixels on row 30: should stay ~20 px wide.
        let red_cols = (0..80)
            .filter(|&x| {
                let p = rc.pixels.pixel(x, 30);
                p.r > 0.05 && p.g < 0.05
            })
            .count();
        assert!((18..=21).contains(&red_cols), "pillar width was {red_cols}");
    }

    #[test]
    fn enlarging_and_protect_channel_work_with_undo() {
        let (mut doc, id) = pillar_doc();
        let mut mask = MaskGrid::new(0);
        mask.fill_rect(IRect::new(50, 0, 20, 60), 255);
        let ch_id = doc
            .transact("ch", |d| d.add_channel("Protect", mask))
            .expect("ch");
        content_aware_scale(
            &mut doc,
            id,
            &ContentAwareScaleOptions {
                width: 150,
                height: 75,
                amount: 1.0,
                protect_channel: Some(ch_id),
                protect_skin: true,
                filter: Filter::Bicubic,
            },
        )
        .expect("enlarge");
        let b = doc
            .layer(id)
            .expect("l")
            .raster()
            .expect("r")
            .pixels
            .content_bounds();
        assert_eq!((b.w, b.h), (150, 75));
        assert!(doc.undo());
        let b2 = doc
            .layer(id)
            .expect("l")
            .raster()
            .expect("r")
            .pixels
            .content_bounds();
        assert_eq!((b2.w, b2.h), (120, 60));
    }
}
