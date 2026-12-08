//! Composite tile cache with a mip pyramid.
//!
//! Level 0 stores the full-resolution composite of the visible document as
//! premultiplied RGBA8 tiles (display precision). Level `k` tiles cover
//! `256·2^k` document pixels and are 2×2 box-filtered from level `k−1`.
//!
//! Small dirty rectangles are *patched* into existing level-0 tiles (only the
//! dirty pixels are recomposited), which keeps brush latency proportional to
//! the brush footprint. Large invalidations drop tiles, which are recomputed
//! lazily when they become visible. Memory is bounded with LRU eviction.

use crate::composite::{CompositeOptions, composite_region};
use engine_core::error::EngineResult;
use engine_core::geom::IRect;
use engine_core::memory::{MemCategory, MemoryTracker};
use engine_core::par::*;
use engine_core::pixel::f32_to_u8;
use engine_core::tile::{TILE_PIXELS, TILE_SIZE, TileCoord, tiles_in_rect};
use engine_document::Document;
use engine_document::dirty::DirtyRegion;
use rustc_hash::FxHashMap;

pub const MAX_LEVELS: usize = 12;
const TILE_BYTES: usize = TILE_PIXELS * 4;

pub struct CacheTile {
    pub data: Box<[u8]>,
    last_used: u64,
}

impl CacheTile {
    fn new(data: Box<[u8]>, frame: u64) -> Self {
        MemoryTracker::alloc(MemCategory::CompositeCache, TILE_BYTES);
        CacheTile {
            data,
            last_used: frame,
        }
    }
}

impl Drop for CacheTile {
    fn drop(&mut self) {
        MemoryTracker::free(MemCategory::CompositeCache, TILE_BYTES);
    }
}

pub struct CompositeCache {
    levels: Vec<FxHashMap<TileCoord, CacheTile>>,
    frame: u64,
    pub budget_bytes: usize,
    pub tiles_composited: u64,
}

impl Default for CompositeCache {
    fn default() -> Self {
        Self::new(384 * 1024 * 1024)
    }
}

/// Document-space rectangle covered by a tile at `level`.
pub fn level_tile_rect(level: usize, c: TileCoord) -> IRect {
    let s = TILE_SIZE << level;
    IRect::new(c.tx * s, c.ty * s, s, s)
}

impl CompositeCache {
    pub fn new(budget_bytes: usize) -> Self {
        CompositeCache {
            levels: (0..MAX_LEVELS).map(|_| FxHashMap::default()).collect(),
            frame: 0,
            budget_bytes,
            tiles_composited: 0,
        }
    }

    pub fn clear(&mut self) {
        for l in self.levels.iter_mut() {
            l.clear();
        }
    }

    pub fn tile_count(&self) -> usize {
        self.levels.iter().map(|l| l.len()).sum()
    }

    pub fn bytes(&self) -> usize {
        self.tile_count() * TILE_BYTES
    }

    pub fn begin_frame(&mut self) {
        self.frame += 1;
    }

    /// Applies invalidation. Small rects are patched immediately into cached
    /// level-0 tiles; everything else is dropped for lazy recomputation.
    pub fn invalidate(&mut self, doc: &Document, dirty: &DirtyRegion) -> EngineResult<()> {
        if dirty.is_empty() {
            return Ok(());
        }
        if dirty.is_full() {
            self.clear();
            return Ok(());
        }
        let canvas = doc.canvas_rect();
        for r in dirty.rects() {
            let r = r.intersect(&canvas);
            if r.is_empty() {
                continue;
            }
            for c in tiles_in_rect(r) {
                let tr = c.rect();
                let part = tr.intersect(&r);
                let patchable = part.area() * 3 <= tr.area() && self.levels[0].contains_key(&c);
                if patchable {
                    let buf = composite_region(doc, part, &CompositeOptions::default())?;
                    self.tiles_composited += 1;
                    if let Some(tile) = self.levels[0].get_mut(&c) {
                        write_rgba8(&mut tile.data, tr, &buf.data, part);
                    }
                } else {
                    self.levels[0].remove(&c);
                }
            }
            // Mip levels: drop covering tiles (cheap to rebuild from level 0).
            for level in 1..MAX_LEVELS {
                let s = TILE_SIZE << level;
                let t0 = TileCoord::new(r.x.div_euclid(s), r.y.div_euclid(s));
                let t1 = TileCoord::new(
                    (r.right() - 1).div_euclid(s),
                    (r.bottom() - 1).div_euclid(s),
                );
                for ty in t0.ty..=t1.ty {
                    for tx in t0.tx..=t1.tx {
                        self.levels[level].remove(&TileCoord::new(tx, ty));
                    }
                }
            }
        }
        Ok(())
    }

    /// Returns the tile at `level`, computing it (and dependencies) if needed.
    pub fn tile(&mut self, doc: &Document, level: usize, c: TileCoord) -> EngineResult<&CacheTile> {
        self.ensure(doc, level, c)?;
        let frame = self.frame;
        let t = self.levels[level]
            .get_mut(&c)
            .ok_or(engine_core::error::EngineError::Noop("tile missing"))?;
        t.last_used = frame;
        Ok(t)
    }

    pub fn get(&self, level: usize, c: TileCoord) -> Option<&CacheTile> {
        self.levels.get(level).and_then(|l| l.get(&c))
    }

    pub fn ensure(&mut self, doc: &Document, level: usize, c: TileCoord) -> EngineResult<()> {
        let level = level.min(MAX_LEVELS - 1);
        if let Some(t) = self.levels[level].get_mut(&c) {
            t.last_used = self.frame;
            return Ok(());
        }
        let canvas = doc.canvas_rect();
        let data = if level == 0 {
            let (data, composited) = composite_tile(doc, c)?;
            self.tiles_composited += u64::from(composited);
            data
        } else {
            let mut data = vec![0u8; TILE_BYTES].into_boxed_slice();
            let half = (TILE_SIZE / 2) as usize;
            for (qy, qx) in [(0, 0), (0, 1), (1, 0), (1, 1)] {
                let child = TileCoord::new(c.tx * 2 + qx, c.ty * 2 + qy);
                if !level_tile_rect(level - 1, child).intersects(&canvas) {
                    continue;
                }
                self.ensure(doc, level - 1, child)?;
                let Some(ct) = self.levels[level - 1].get(&child) else {
                    continue;
                };
                downsample_into(&ct.data, &mut data, qx as usize * half, qy as usize * half);
            }
            data
        };
        let frame = self.frame;
        self.levels[level].insert(c, CacheTile::new(data, frame));
        Ok(())
    }

    /// Ensures all `coords` at `level`. The missing level-0 tiles they depend
    /// on are composited in parallel first; the mip levels are then built
    /// from them (cheap box filters).
    pub fn ensure_all(
        &mut self,
        doc: &Document,
        level: usize,
        coords: &[TileCoord],
    ) -> EngineResult<()> {
        let level = level.min(MAX_LEVELS - 1);
        let canvas = doc.canvas_rect();
        let mut base = Vec::new();
        for &c in coords {
            self.missing_base(level, c, &canvas, &mut base);
        }
        base.sort_unstable();
        base.dedup();
        let tiles = base
            .into_par_iter()
            .map(|c| composite_tile(doc, c).map(|t| (c, t)))
            .collect::<EngineResult<Vec<_>>>()?;
        let frame = self.frame;
        for (c, (data, composited)) in tiles {
            self.tiles_composited += u64::from(composited);
            self.levels[0].insert(c, CacheTile::new(data, frame));
        }
        for &c in coords {
            self.ensure(doc, level, c)?;
        }
        Ok(())
    }

    /// Collects the level-0 tiles `ensure(level, c)` would composite.
    fn missing_base(&self, level: usize, c: TileCoord, canvas: &IRect, out: &mut Vec<TileCoord>) {
        if self.levels[level].contains_key(&c) {
            return;
        }
        if level == 0 {
            out.push(c);
            return;
        }
        for (qy, qx) in [(0, 0), (0, 1), (1, 0), (1, 1)] {
            let child = TileCoord::new(c.tx * 2 + qx, c.ty * 2 + qy);
            if level_tile_rect(level - 1, child).intersects(canvas) {
                self.missing_base(level - 1, child, canvas, out);
            }
        }
    }

    /// Evicts least-recently-used tiles until under budget, never evicting
    /// tiles used in the current frame.
    pub fn evict(&mut self) {
        let max_tiles = self.budget_bytes / TILE_BYTES;
        let total = self.tile_count();
        if total <= max_tiles {
            return;
        }
        let mut all: Vec<(u64, usize, TileCoord)> = Vec::with_capacity(total);
        for (lvl, map) in self.levels.iter().enumerate() {
            for (c, t) in map {
                if t.last_used < self.frame {
                    all.push((t.last_used, lvl, *c));
                }
            }
        }
        all.sort_by_key(|(u, _, _)| *u);
        let mut excess = total - max_tiles;
        for (_, lvl, c) in all {
            if excess == 0 {
                break;
            }
            self.levels[lvl].remove(&c);
            excess -= 1;
        }
    }
}

/// Composites one level-0 tile; the flag tells whether it overlaps the canvas
/// (tiles beyond it stay transparent).
fn composite_tile(doc: &Document, c: TileCoord) -> EngineResult<(Box<[u8]>, bool)> {
    let tr = c.rect();
    let part = tr.intersect(&doc.canvas_rect());
    let mut data = vec![0u8; TILE_BYTES].into_boxed_slice();
    if part.is_empty() {
        return Ok((data, false));
    }
    let buf = composite_region(doc, part, &CompositeOptions::default())?;
    write_rgba8(&mut data, tr, &buf.data, part);
    Ok((data, true))
}

/// Writes premultiplied f32 pixels of `part` into an RGBA8 tile covering `tile_rect`.
fn write_rgba8(tile: &mut [u8], tile_rect: IRect, src: &[f32], part: IRect) {
    let pw = part.w as usize;
    for y in 0..part.h as usize {
        let ty = (part.y - tile_rect.y) as usize + y;
        let tx = (part.x - tile_rect.x) as usize;
        let to = (ty * TILE_SIZE as usize + tx) * 4;
        let so = y * pw * 4;
        for i in 0..pw * 4 {
            tile[to + i] = f32_to_u8(src[so + i]);
        }
    }
}

/// 2×2 box filter of a full child tile into one quadrant of `dst`.
fn downsample_into(child: &[u8], dst: &mut [u8], ox: usize, oy: usize) {
    let ts = TILE_SIZE as usize;
    let half = ts / 2;
    for y in 0..half {
        for x in 0..half {
            let i0 = ((2 * y) * ts + 2 * x) * 4;
            let i1 = i0 + 4;
            let i2 = i0 + ts * 4;
            let i3 = i2 + 4;
            let d = ((oy + y) * ts + ox + x) * 4;
            for k in 0..4 {
                let s = child[i0 + k] as u32
                    + child[i1 + k] as u32
                    + child[i2 + k] as u32
                    + child[i3 + k] as u32;
                dst[d + k] = ((s + 2) / 4) as u8;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use engine_core::buffer::ImageBuf;
    use engine_core::pixel::BitDepth;
    use engine_document::layer::{Layer, LayerKind, RasterContent};

    #[test]
    fn patch_matches_recompute() {
        let mut doc = Document::new("t", 700, 300, BitDepth::U8).expect("doc");
        doc.begin("l");
        let id = doc.new_raster_layer("L", None).expect("layer");
        doc.commit();
        let mut cache = CompositeCache::default();
        cache.begin_frame();
        let c = TileCoord::new(1, 0);
        cache.ensure(&doc, 0, c).expect("ensure");
        doc.take_dirty();
        // Paint a small square inside tile (1,0).
        doc.begin("paint");
        let r = IRect::new(300, 20, 10, 10);
        let mut b = ImageBuf::new(r).expect("alloc");
        b.fill([0.0, 1.0, 0.0, 1.0]);
        doc.layer_mut(id)
            .expect("l")
            .raster_mut()
            .expect("r")
            .pixels
            .write_from(&b, r, (0, 0));
        doc.mark_dirty(r);
        doc.commit();
        let dirty = doc.take_dirty();
        cache.invalidate(&doc, &dirty).expect("invalidate");
        let patched = cache.get(0, c).expect("still cached").data.clone();
        let mut fresh = CompositeCache::default();
        fresh.ensure(&doc, 0, c).expect("ensure");
        assert_eq!(&patched[..], &fresh.get(0, c).expect("tile").data[..]);
        let i = ((25 * 256) + (305 - 256)) * 4;
        assert_eq!(&patched[i..i + 4], &[0, 255, 0, 255]);
    }

    #[test]
    fn mip_level_averages() {
        let mut doc = Document::new("t", 512, 512, BitDepth::U8).expect("doc");
        doc.begin("l");
        let id = doc.alloc_id();
        let mut rc = RasterContent::new(BitDepth::U8);
        let r = IRect::new(0, 0, 512, 512);
        let mut b = ImageBuf::new(r).expect("alloc");
        for y in 0..512 {
            for x in 0..512 {
                let v = if (x + y) % 2 == 0 { 1.0 } else { 0.0 };
                b.set(x, y, [v, v, v, 1.0]);
            }
        }
        rc.pixels.write_from(&b, r, (0, 0));
        doc.insert_above(Layer::new(id, "c", LayerKind::Raster(rc)), None)
            .expect("insert");
        doc.commit();
        let mut cache = CompositeCache::default();
        let t = cache.tile(&doc, 1, TileCoord::new(0, 0)).expect("tile");
        assert!((t.data[0] as i32 - 128).abs() <= 1);
        assert_eq!(t.data[3], 255);
    }

    #[test]
    fn ensure_all_matches_ensure() {
        let mut doc = Document::new("t", 1300, 900, BitDepth::U8).expect("doc");
        doc.begin("l");
        let id = doc.alloc_id();
        let mut rc = RasterContent::new(BitDepth::U8);
        let r = IRect::new(0, 0, 1300, 900);
        let mut b = ImageBuf::new(r).expect("alloc");
        for y in 0..900 {
            for x in 0..1300 {
                let v = ((x * 7 + y * 3) % 255) as f32 / 255.0;
                b.set(x, y, [v * 0.5, v * 0.25, v * 0.75, 0.75]);
            }
        }
        rc.pixels.write_from(&b, r, (0, 0));
        doc.insert_above(Layer::new(id, "c", LayerKind::Raster(rc)), None)
            .expect("insert");
        doc.commit();
        for level in [0usize, 1, 2] {
            let s = TILE_SIZE << level;
            let coords: Vec<TileCoord> = (0..(900 + s - 1) / s)
                .flat_map(|ty| (0..(1300 + s - 1) / s).map(move |tx| TileCoord::new(tx, ty)))
                .collect();
            let mut seq = CompositeCache::default();
            for &c in &coords {
                seq.ensure(&doc, level, c).expect("ensure");
            }
            let mut par = CompositeCache::default();
            par.ensure_all(&doc, level, &coords).expect("ensure_all");
            assert_eq!(par.tiles_composited, seq.tiles_composited);
            assert_eq!(par.tile_count(), seq.tile_count());
            for &c in &coords {
                let (a, b) = (
                    par.get(level, c).expect("par"),
                    seq.get(level, c).expect("seq"),
                );
                assert!(a.data == b.data, "level {level} tile {c:?}");
            }
        }
    }

    #[test]
    fn eviction_respects_budget() {
        let doc = Document::new("t", 2048, 2048, BitDepth::U8).expect("doc");
        let mut cache = CompositeCache::new(TILE_BYTES * 4);
        cache.begin_frame();
        for c in tiles_in_rect(IRect::new(0, 0, 2048, 512)) {
            cache.ensure(&doc, 0, c).expect("ensure");
        }
        cache.begin_frame();
        cache.evict();
        assert!(cache.tile_count() <= 4);
    }
}
