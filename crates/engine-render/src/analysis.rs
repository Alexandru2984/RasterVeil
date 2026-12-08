//! Histogram and color sampling.

use crate::cache::CompositeCache;
use crate::composite::{CompositeOptions, composite_region};
use engine_core::error::{EngineError, EngineResult};
use engine_core::geom::IRect;
use engine_core::par::*;
use engine_core::pixel::luma709;
use engine_core::tile::{TILE_SIZE, TileCoord};
use engine_document::Document;
use serde::Serialize;

#[derive(Clone, Debug, Serialize)]
pub struct Histogram {
    pub red: Vec<u32>,
    pub green: Vec<u32>,
    pub blue: Vec<u32>,
    pub luminance: Vec<u32>,
    pub alpha: Vec<u32>,
    /// Pixels counted (pixels with non-zero alpha).
    pub count: u64,
    /// Mip level the histogram was computed from (0 = exact).
    pub level: u32,
}

impl Histogram {
    fn new() -> Self {
        Histogram {
            red: vec![0; 256],
            green: vec![0; 256],
            blue: vec![0; 256],
            luminance: vec![0; 256],
            alpha: vec![0; 256],
            count: 0,
            level: 0,
        }
    }

    fn merge(&mut self, o: &Histogram) {
        for (d, s) in [
            (&mut self.red, &o.red),
            (&mut self.green, &o.green),
            (&mut self.blue, &o.blue),
            (&mut self.luminance, &o.luminance),
            (&mut self.alpha, &o.alpha),
        ] {
            for (a, b) in d.iter_mut().zip(s) {
                *a += b;
            }
        }
        self.count += o.count;
    }

    fn add_premul8(&mut self, p: &[u8], coverage: f32) {
        if p[3] == 0 || coverage <= 0.0 {
            return;
        }
        let a = p[3] as f32;
        let r = (p[0] as f32 * 255.0 / a).min(255.0);
        let g = (p[1] as f32 * 255.0 / a).min(255.0);
        let b = (p[2] as f32 * 255.0 / a).min(255.0);
        self.red[r as usize] += 1;
        self.green[g as usize] += 1;
        self.blue[b as usize] += 1;
        let l = luma709(r, g, b).min(255.0);
        self.luminance[l as usize] += 1;
        self.alpha[p[3] as usize] += 1;
        self.count += 1;
    }
}

/// Composite histogram, computed from the smallest mip level that still has
/// at least ~1 MP (exact for documents up to that size). Restricted to the
/// selection when one is active.
pub fn composite_histogram(doc: &Document, cache: &mut CompositeCache) -> EngineResult<Histogram> {
    let total = doc.width() as u64 * doc.height() as u64;
    let mut level = 0usize;
    while level < 6 && (total >> (2 * (level + 1))) >= 1_000_000 {
        level += 1;
    }
    let s = TILE_SIZE << level;
    let canvas = doc.canvas_rect();
    let sel_bounds = doc.selection().bounds(canvas);
    let mut h = Histogram::new();
    h.level = level as u32;
    let lw = (doc.width() as i32 + (1 << level) - 1) >> level;
    let lh = (doc.height() as i32 + (1 << level) - 1) >> level;
    let coords: Vec<TileCoord> = (0..(doc.height() as i32 + s - 1) / s)
        .flat_map(|ty| (0..(doc.width() as i32 + s - 1) / s).map(move |tx| TileCoord::new(tx, ty)))
        .filter(|c| IRect::new(c.tx * s, c.ty * s, s, s).intersects(&sel_bounds))
        .collect();
    cache.ensure_all(doc, level, &coords)?;
    // Per-tile counts are integers, so merging them in any order is exact.
    let cache: &CompositeCache = cache;
    let parts = coords
        .par_iter()
        .map(|&c| -> EngineResult<Histogram> {
            let t = cache
                .get(level, c)
                .ok_or(EngineError::Noop("tile missing"))?;
            let mut h = Histogram::new();
            for y in 0..TILE_SIZE {
                let ly = c.ty * TILE_SIZE + y;
                if ly >= lh {
                    break;
                }
                for x in 0..TILE_SIZE {
                    let lx = c.tx * TILE_SIZE + x;
                    if lx >= lw {
                        break;
                    }
                    let cov = doc.selection().coverage(lx << level, ly << level);
                    let i = ((y * TILE_SIZE + x) * 4) as usize;
                    h.add_premul8(&t.data[i..i + 4], cov);
                }
            }
            Ok(h)
        })
        .collect::<EngineResult<Vec<Histogram>>>()?;
    for p in &parts {
        h.merge(p);
    }
    Ok(h)
}

/// Samples the composite (or a single layer when `layer` is given) at a
/// document point, averaging a `(2r+1)²` neighborhood. Returns straight RGBA.
pub fn sample_color(
    doc: &Document,
    x: i32,
    y: i32,
    radius: i32,
    merged: bool,
    layer: Option<engine_core::ids::LayerId>,
) -> EngineResult<[f32; 4]> {
    let r = radius.clamp(0, 50);
    let rect = IRect::new(x - r, y - r, 2 * r + 1, 2 * r + 1).intersect(&doc.canvas_rect());
    if rect.is_empty() {
        return Ok([0.0; 4]);
    }
    let buf = match (merged, layer) {
        (false, Some(id)) => {
            let ids = [id];
            composite_region(
                doc,
                rect,
                &CompositeOptions {
                    filter: crate::composite::LayerFilter::Only(&ids),
                    effects: false,
                },
            )?
        }
        _ => composite_region(doc, rect, &CompositeOptions::default())?,
    };
    let mut acc = [0f32; 4];
    for p in buf.data.chunks_exact(4) {
        for k in 0..4 {
            acc[k] += p[k];
        }
    }
    let n = (buf.data.len() / 4) as f32;
    let a = acc[3] / n;
    if a <= 0.0 {
        return Ok([0.0; 4]);
    }
    Ok([acc[0] / n / a, acc[1] / n / a, acc[2] / n / a, a])
}
