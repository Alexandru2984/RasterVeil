//! Sparse single-channel 8-bit coverage storage for selections and layer masks.
//!
//! Missing tiles take the grid's `default` value (0 for selections, 255 for a
//! "reveal all" layer mask), so a fresh mask or an inverted selection costs no
//! memory until it is painted.

use crate::buffer::MaskBuf;
use crate::geom::IRect;
use crate::memory::{MemCategory, MemoryTracker};
use crate::tile::{TILE_PIXELS, TILE_SHIFT, TILE_SIZE, TileCoord, tiles_in_rect};
use rustc_hash::FxHashMap;
use std::sync::Arc;

#[derive(Debug)]
pub struct MaskTile {
    pub data: Box<[u8]>,
}

impl MaskTile {
    pub fn filled(v: u8) -> Self {
        MemoryTracker::alloc(MemCategory::MaskTiles, TILE_PIXELS);
        MaskTile {
            data: vec![v; TILE_PIXELS].into_boxed_slice(),
        }
    }

    pub fn from_vec(data: Vec<u8>) -> Option<Self> {
        if data.len() != TILE_PIXELS {
            return None;
        }
        MemoryTracker::alloc(MemCategory::MaskTiles, TILE_PIXELS);
        Some(MaskTile {
            data: data.into_boxed_slice(),
        })
    }

    pub fn is_uniform(&self, v: u8) -> bool {
        self.data.iter().all(|x| *x == v)
    }
}

impl Clone for MaskTile {
    fn clone(&self) -> Self {
        MemoryTracker::alloc(MemCategory::MaskTiles, TILE_PIXELS);
        MaskTile {
            data: self.data.clone(),
        }
    }
}

impl Drop for MaskTile {
    fn drop(&mut self) {
        MemoryTracker::free(MemCategory::MaskTiles, TILE_PIXELS);
    }
}

#[derive(Clone, Debug)]
pub struct MaskGrid {
    default: u8,
    tiles: FxHashMap<TileCoord, Arc<MaskTile>>,
}

impl MaskGrid {
    pub fn new(default: u8) -> Self {
        MaskGrid {
            default,
            tiles: FxHashMap::default(),
        }
    }

    pub fn default_value(&self) -> u8 {
        self.default
    }

    pub fn tile(&self, c: TileCoord) -> Option<&Arc<MaskTile>> {
        self.tiles.get(&c)
    }

    pub fn insert(&mut self, c: TileCoord, t: Arc<MaskTile>) {
        self.tiles.insert(c, t);
    }

    pub fn coords(&self) -> Vec<TileCoord> {
        let mut v: Vec<TileCoord> = self.tiles.keys().copied().collect();
        v.sort_by_key(|c| (c.ty, c.tx));
        v
    }

    pub fn tile_count(&self) -> usize {
        self.tiles.len()
    }

    /// True when the mask is uniformly `v` everywhere.
    pub fn is_uniform(&self, v: u8) -> bool {
        self.default == v && self.tiles.is_empty()
    }

    #[inline]
    pub fn get(&self, x: i32, y: i32) -> u8 {
        let c = TileCoord::containing(x, y);
        match self.tiles.get(&c) {
            Some(t) => {
                let lx = (x - (c.tx << TILE_SHIFT)) as usize;
                let ly = (y - (c.ty << TILE_SHIFT)) as usize;
                t.data[ly * TILE_SIZE as usize + lx]
            }
            None => self.default,
        }
    }

    /// Coverage in `[0, 1]`.
    #[inline]
    pub fn coverage(&self, x: i32, y: i32) -> f32 {
        self.get(x, y) as f32 / 255.0
    }

    /// Reads mask values (as `[0,1]`) into `buf`, sampling at buffer
    /// coordinates minus `offset`.
    pub fn read_into(&self, buf: &mut MaskBuf, offset: (i32, i32)) {
        let target = buf.rect;
        if target.is_empty() {
            return;
        }
        let dv = self.default as f32 / 255.0;
        buf.data.fill(dv);
        let local = target.translate(-offset.0, -offset.1);
        let bw = buf.width();
        for c in tiles_in_rect(local) {
            let Some(tile) = self.tiles.get(&c) else {
                continue;
            };
            let tr = c.rect();
            let r = tr.intersect(&local);
            for y in r.y..r.bottom() {
                let lo = (y - tr.y) as usize * TILE_SIZE as usize + (r.x - tr.x) as usize;
                let bo = (y - local.y) as usize * bw + (r.x - local.x) as usize;
                for i in 0..r.w as usize {
                    buf.data[bo + i] = tile.data[lo + i] as f32 * (1.0 / 255.0);
                }
            }
        }
    }

    /// Writes `region` of `buf` into the mask (values clamped to `[0,1]`).
    pub fn write_from(&mut self, buf: &MaskBuf, region: IRect, offset: (i32, i32)) {
        let region = region.intersect(&buf.rect);
        if region.is_empty() {
            return;
        }
        let local = region.translate(-offset.0, -offset.1);
        let bw = buf.width();
        let default = self.default;
        let mut touched = Vec::new();
        for c in tiles_in_rect(local) {
            let tr = c.rect();
            let r = tr.intersect(&local);
            if r.is_empty() {
                continue;
            }
            let tile = Arc::make_mut(
                self.tiles
                    .entry(c)
                    .or_insert_with(|| Arc::new(MaskTile::filled(default))),
            );
            for y in r.y..r.bottom() {
                let lo = (y - tr.y) as usize * TILE_SIZE as usize + (r.x - tr.x) as usize;
                let bo = (y + offset.1 - buf.rect.y) as usize * bw
                    + (r.x + offset.0 - buf.rect.x) as usize;
                for i in 0..r.w as usize {
                    let v = buf.data[bo + i];
                    tile.data[lo + i] = if v.is_nan() {
                        0
                    } else {
                        (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8
                    };
                }
            }
            touched.push(c);
        }
        for c in touched {
            if self.tiles.get(&c).is_some_and(|t| t.is_uniform(default)) {
                self.tiles.remove(&c);
            }
        }
    }

    /// Writes raw 8-bit values for `rect` (row-major, `rect.w` per row),
    /// combining with existing values through `op(old, new)`.
    pub fn write_u8(&mut self, rect: IRect, data: &[u8], op: impl Fn(u8, u8) -> u8) {
        if rect.is_empty() || data.len() < rect.area() as usize {
            return;
        }
        let default = self.default;
        let rw = rect.w as usize;
        let mut touched = Vec::new();
        for c in tiles_in_rect(rect) {
            let tr = c.rect();
            let r = tr.intersect(&rect);
            if r.is_empty() {
                continue;
            }
            if !self.tiles.contains_key(&c) {
                // Avoid allocating when the result stays uniform default.
                let mut changes = false;
                'scan: for y in r.y..r.bottom() {
                    let so = (y - rect.y) as usize * rw + (r.x - rect.x) as usize;
                    for v in &data[so..so + r.w as usize] {
                        if op(default, *v) != default {
                            changes = true;
                            break 'scan;
                        }
                    }
                }
                if !changes {
                    continue;
                }
            }
            let tile = Arc::make_mut(
                self.tiles
                    .entry(c)
                    .or_insert_with(|| Arc::new(MaskTile::filled(default))),
            );
            for y in r.y..r.bottom() {
                let so = (y - rect.y) as usize * rw + (r.x - rect.x) as usize;
                let to = (y - tr.y) as usize * TILE_SIZE as usize + (r.x - tr.x) as usize;
                for i in 0..r.w as usize {
                    tile.data[to + i] = op(tile.data[to + i], data[so + i]);
                }
            }
            touched.push(c);
        }
        for c in touched {
            if self.tiles.get(&c).is_some_and(|t| t.is_uniform(default)) {
                self.tiles.remove(&c);
            }
        }
    }

    /// Reads raw 8-bit values for `rect` (row-major).
    pub fn read_u8(&self, rect: IRect) -> Vec<u8> {
        let mut out = vec![self.default; rect.area() as usize];
        let rw = rect.w as usize;
        for c in tiles_in_rect(rect) {
            let Some(tile) = self.tiles.get(&c) else {
                continue;
            };
            let tr = c.rect();
            let r = tr.intersect(&rect);
            for y in r.y..r.bottom() {
                let so = (y - tr.y) as usize * TILE_SIZE as usize + (r.x - tr.x) as usize;
                let o = (y - rect.y) as usize * rw + (r.x - rect.x) as usize;
                out[o..o + r.w as usize].copy_from_slice(&tile.data[so..so + r.w as usize]);
            }
        }
        out
    }

    /// Combines two masks pixel-wise: `op(self, other)`.
    pub fn combine(&self, other: &MaskGrid, op: impl Fn(u8, u8) -> u8) -> MaskGrid {
        let default = op(self.default, other.default);
        let mut out = MaskGrid::new(default);
        let mut coords: Vec<TileCoord> = self
            .tiles
            .keys()
            .chain(other.tiles.keys())
            .copied()
            .collect();
        coords.sort_by_key(|c| (c.ty, c.tx));
        coords.dedup();
        for c in coords {
            let r = c.rect();
            let a = self.read_u8(r);
            let b = other.read_u8(r);
            let data: Vec<u8> = a.iter().zip(b.iter()).map(|(x, y)| op(*x, *y)).collect();
            if data.iter().all(|v| *v == default) {
                continue;
            }
            if let Some(t) = MaskTile::from_vec(data) {
                out.tiles.insert(c, Arc::new(t));
            }
        }
        out
    }

    /// Sets every pixel inside `rect` to `v`.
    pub fn fill_rect(&mut self, rect: IRect, v: u8) {
        let default = self.default;
        for c in tiles_in_rect(rect) {
            let tr = c.rect();
            let r = tr.intersect(&rect);
            if r == tr {
                if v == default {
                    self.tiles.remove(&c);
                } else {
                    self.tiles.insert(c, Arc::new(MaskTile::filled(v)));
                }
                continue;
            }
            let tile = Arc::make_mut(
                self.tiles
                    .entry(c)
                    .or_insert_with(|| Arc::new(MaskTile::filled(default))),
            );
            for y in r.y..r.bottom() {
                let lo = (y - tr.y) as usize * TILE_SIZE as usize + (r.x - tr.x) as usize;
                tile.data[lo..lo + r.w as usize].fill(v);
            }
            if tile.is_uniform(default) {
                self.tiles.remove(&c);
            }
        }
    }

    /// Inverts all values (`v -> 255 - v`) without touching missing tiles.
    pub fn invert(&mut self) {
        self.default = 255 - self.default;
        for t in self.tiles.values_mut() {
            let t = Arc::make_mut(t);
            for v in t.data.iter_mut() {
                *v = 255 - *v;
            }
        }
    }

    /// Bounding box of pixels that differ from zero. Returns `None` if the
    /// non-zero area is unbounded (default value is non-zero).
    pub fn nonzero_bounds(&self) -> Option<IRect> {
        if self.default != 0 {
            return None;
        }
        let mut out = IRect::EMPTY;
        for (c, t) in &self.tiles {
            let tr = c.rect();
            let (mut l, mut tp, mut r, mut b) = (i32::MAX, i32::MAX, i32::MIN, i32::MIN);
            for (i, v) in t.data.iter().enumerate() {
                if *v != 0 {
                    let x = (i % TILE_SIZE as usize) as i32;
                    let y = (i / TILE_SIZE as usize) as i32;
                    l = l.min(x);
                    r = r.max(x + 1);
                    tp = tp.min(y);
                    b = b.max(y + 1);
                }
            }
            if l != i32::MAX {
                out = out.union(&IRect::from_ltrb(tr.x + l, tr.y + tp, tr.x + r, tr.y + b));
            }
        }
        Some(out)
    }

    pub fn memory_bytes(&self) -> usize {
        self.tiles.len() * TILE_PIXELS
    }

    pub fn iter(&self) -> impl Iterator<Item = (&TileCoord, &Arc<MaskTile>)> {
        self.tiles.iter()
    }

    /// Addresses and sizes of all tiles (for history memory accounting).
    pub fn tile_ptrs(&self) -> impl Iterator<Item = (usize, usize)> + '_ {
        self.tiles
            .values()
            .map(|t| (Arc::as_ptr(t) as usize, TILE_PIXELS))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fill_and_bounds() {
        let mut m = MaskGrid::new(0);
        m.fill_rect(IRect::new(10, 10, 300, 20), 255);
        assert_eq!(m.get(10, 10), 255);
        assert_eq!(m.get(9, 10), 0);
        assert_eq!(m.nonzero_bounds(), Some(IRect::new(10, 10, 300, 20)));
        m.invert();
        assert_eq!(m.get(10, 10), 0);
        assert_eq!(m.get(5000, 5000), 255);
        assert_eq!(m.nonzero_bounds(), None);
    }

    #[test]
    fn full_tile_fill_is_shared_and_releases() {
        let mut m = MaskGrid::new(255);
        m.fill_rect(IRect::new(0, 0, 256, 256), 255);
        assert_eq!(m.tile_count(), 0);
        m.fill_rect(IRect::new(0, 0, 256, 256), 0);
        assert_eq!(m.tile_count(), 1);
    }

    #[test]
    fn buffer_roundtrip() {
        let r = IRect::new(-5, -5, 20, 20);
        let mut b = MaskBuf::new(r, 0.0).expect("alloc");
        b.set(0, 0, 0.5);
        let mut m = MaskGrid::new(0);
        m.write_from(&b, r, (0, 0));
        assert_eq!(m.get(0, 0), 128);
        let mut out = MaskBuf::new(r, 0.0).expect("alloc");
        m.read_into(&mut out, (0, 0));
        assert!((out.get(0, 0) - 128.0 / 255.0).abs() < 1e-6);
    }
}
