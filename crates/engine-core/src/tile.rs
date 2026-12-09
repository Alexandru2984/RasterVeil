//! Sparse, copy-on-write tiled raster storage.
//!
//! A [`TileGrid`] maps tile coordinates to reference-counted [`Tile`]s.
//! Missing tiles are fully transparent and cost nothing. Tiles are shared via
//! `Arc` between the live document and history snapshots; the first write to a
//! shared tile clones it (`Arc::make_mut`), so an undo step only retains the
//! tiles that were actually modified.

use crate::buffer::ImageBuf;
use crate::geom::IRect;
use crate::memory::{MemCategory, MemoryTracker};
use crate::par::{self, IntoParallelIterator, ParallelIterator};
use crate::pixel::{BitDepth, Rgba, U8_TO_F32, clamp01, f32_to_u8, f32_to_u16};
use rustc_hash::FxHashMap;
use serde::{Deserialize, Serialize};
use std::sync::Arc;

/// Edge length of a tile in pixels. See ADR-0002 for the rationale.
pub const TILE_SIZE: i32 = 256;
pub const TILE_SHIFT: u32 = 8;
pub const TILE_PIXELS: usize = (TILE_SIZE * TILE_SIZE) as usize;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct TileCoord {
    pub tx: i32,
    pub ty: i32,
}

impl TileCoord {
    pub const fn new(tx: i32, ty: i32) -> Self {
        TileCoord { tx, ty }
    }

    /// Tile containing pixel `(x, y)` (floor division, works for negatives).
    #[inline]
    pub fn containing(x: i32, y: i32) -> Self {
        TileCoord {
            tx: x >> TILE_SHIFT,
            ty: y >> TILE_SHIFT,
        }
    }

    pub fn rect(&self) -> IRect {
        IRect::new(
            self.tx << TILE_SHIFT,
            self.ty << TILE_SHIFT,
            TILE_SIZE,
            TILE_SIZE,
        )
    }
}

/// All tile coordinates overlapping `r`, in row-major order.
pub fn tiles_in_rect(r: IRect) -> impl Iterator<Item = TileCoord> {
    let (t0, t1) = if r.is_empty() {
        (TileCoord::new(0, 0), TileCoord::new(-1, -1))
    } else {
        (
            TileCoord::containing(r.x, r.y),
            TileCoord::containing(r.right() - 1, r.bottom() - 1),
        )
    };
    (t0.ty..=t1.ty).flat_map(move |ty| (t0.tx..=t1.tx).map(move |tx| TileCoord::new(tx, ty)))
}

/// Channel storage of one tile: straight-alpha RGBA, row-major.
#[derive(Debug)]
pub enum TileData {
    U8(Box<[u8]>),
    U16(Box<[u16]>),
    F32(Box<[f32]>),
}

#[derive(Debug)]
pub struct Tile {
    data: TileData,
}

impl Tile {
    pub fn new(depth: BitDepth) -> Self {
        let n = TILE_PIXELS * 4;
        let data = match depth {
            BitDepth::U8 => TileData::U8(vec![0u8; n].into_boxed_slice()),
            BitDepth::U16 => TileData::U16(vec![0u16; n].into_boxed_slice()),
            BitDepth::F32 => TileData::F32(vec![0f32; n].into_boxed_slice()),
        };
        let t = Tile { data };
        MemoryTracker::alloc(MemCategory::RasterTiles, t.byte_size());
        t
    }

    /// Builds a tile from raw straight-alpha RGBA8 data (length must be
    /// `TILE_PIXELS * 4`).
    pub fn from_u8(data: Vec<u8>) -> Option<Self> {
        if data.len() != TILE_PIXELS * 4 {
            return None;
        }
        let t = Tile {
            data: TileData::U8(data.into_boxed_slice()),
        };
        MemoryTracker::alloc(MemCategory::RasterTiles, t.byte_size());
        Some(t)
    }

    pub fn from_u16(data: Vec<u16>) -> Option<Self> {
        if data.len() != TILE_PIXELS * 4 {
            return None;
        }
        let t = Tile {
            data: TileData::U16(data.into_boxed_slice()),
        };
        MemoryTracker::alloc(MemCategory::RasterTiles, t.byte_size());
        Some(t)
    }

    pub fn from_f32(data: Vec<f32>) -> Option<Self> {
        if data.len() != TILE_PIXELS * 4 {
            return None;
        }
        let t = Tile {
            data: TileData::F32(data.into_boxed_slice()),
        };
        MemoryTracker::alloc(MemCategory::RasterTiles, t.byte_size());
        Some(t)
    }

    pub fn data(&self) -> &TileData {
        &self.data
    }

    pub fn depth(&self) -> BitDepth {
        match self.data {
            TileData::U8(_) => BitDepth::U8,
            TileData::U16(_) => BitDepth::U16,
            TileData::F32(_) => BitDepth::F32,
        }
    }

    pub fn byte_size(&self) -> usize {
        TILE_PIXELS * 4 * self.depth().bytes_per_channel()
    }

    /// True if every pixel has zero alpha.
    pub fn is_transparent(&self) -> bool {
        match &self.data {
            TileData::U8(d) => d.chunks_exact(4).all(|p| p[3] == 0),
            TileData::U16(d) => d.chunks_exact(4).all(|p| p[3] == 0),
            TileData::F32(d) => d.chunks_exact(4).all(|p| p[3] <= 0.0),
        }
    }

    /// Straight-alpha pixel at local index `i` (0..TILE_PIXELS).
    #[inline]
    pub fn pixel(&self, i: usize) -> Rgba {
        let o = i * 4;
        match &self.data {
            TileData::U8(d) => Rgba::new(
                U8_TO_F32[d[o] as usize],
                U8_TO_F32[d[o + 1] as usize],
                U8_TO_F32[d[o + 2] as usize],
                U8_TO_F32[d[o + 3] as usize],
            ),
            TileData::U16(d) => {
                let k = 1.0 / 65535.0;
                Rgba::new(
                    d[o] as f32 * k,
                    d[o + 1] as f32 * k,
                    d[o + 2] as f32 * k,
                    d[o + 3] as f32 * k,
                )
            }
            TileData::F32(d) => Rgba::new(d[o], d[o + 1], d[o + 2], d[o + 3]),
        }
    }

    /// Reads `n` pixels starting at local `(lx, ly)` as premultiplied f32.
    #[inline]
    pub fn read_premul(&self, lx: usize, ly: usize, n: usize, out: &mut [f32]) {
        let start = (ly * TILE_SIZE as usize + lx) * 4;
        let out = &mut out[..n * 4];
        match &self.data {
            TileData::U8(d) => {
                for (o, p) in out
                    .chunks_exact_mut(4)
                    .zip(d[start..start + n * 4].chunks_exact(4))
                {
                    let a = U8_TO_F32[p[3] as usize];
                    o[0] = U8_TO_F32[p[0] as usize] * a;
                    o[1] = U8_TO_F32[p[1] as usize] * a;
                    o[2] = U8_TO_F32[p[2] as usize] * a;
                    o[3] = a;
                }
            }
            TileData::U16(d) => {
                let k = 1.0 / 65535.0;
                for (o, p) in out
                    .chunks_exact_mut(4)
                    .zip(d[start..start + n * 4].chunks_exact(4))
                {
                    let a = p[3] as f32 * k;
                    o[0] = p[0] as f32 * k * a;
                    o[1] = p[1] as f32 * k * a;
                    o[2] = p[2] as f32 * k * a;
                    o[3] = a;
                }
            }
            TileData::F32(d) => {
                for (o, p) in out
                    .chunks_exact_mut(4)
                    .zip(d[start..start + n * 4].chunks_exact(4))
                {
                    let a = clamp01(p[3]);
                    o[0] = p[0] * a;
                    o[1] = p[1] * a;
                    o[2] = p[2] * a;
                    o[3] = a;
                }
            }
        }
    }

    /// Writes `n` premultiplied pixels to local `(lx, ly)`, converting to
    /// straight alpha in the tile's storage precision.
    #[inline]
    pub fn write_premul(&mut self, lx: usize, ly: usize, n: usize, src: &[f32]) {
        let start = (ly * TILE_SIZE as usize + lx) * 4;
        let src = &src[..n * 4];
        match &mut self.data {
            TileData::U8(d) => {
                for (o, p) in d[start..start + n * 4]
                    .chunks_exact_mut(4)
                    .zip(src.chunks_exact(4))
                {
                    let a = clamp01(p[3]);
                    let a8 = f32_to_u8(a);
                    if a8 == 0 {
                        o.copy_from_slice(&[0, 0, 0, 0]);
                        continue;
                    }
                    let inv = 1.0 / a;
                    o[0] = f32_to_u8(p[0] * inv);
                    o[1] = f32_to_u8(p[1] * inv);
                    o[2] = f32_to_u8(p[2] * inv);
                    o[3] = a8;
                }
            }
            TileData::U16(d) => {
                for (o, p) in d[start..start + n * 4]
                    .chunks_exact_mut(4)
                    .zip(src.chunks_exact(4))
                {
                    let a = clamp01(p[3]);
                    let a16 = f32_to_u16(a);
                    if a16 == 0 {
                        o.copy_from_slice(&[0, 0, 0, 0]);
                        continue;
                    }
                    let inv = 1.0 / a;
                    o[0] = f32_to_u16(p[0] * inv);
                    o[1] = f32_to_u16(p[1] * inv);
                    o[2] = f32_to_u16(p[2] * inv);
                    o[3] = a16;
                }
            }
            TileData::F32(d) => {
                for (o, p) in d[start..start + n * 4]
                    .chunks_exact_mut(4)
                    .zip(src.chunks_exact(4))
                {
                    let a = clamp01(p[3]);
                    if a <= 0.0 {
                        o.copy_from_slice(&[0.0; 4]);
                        continue;
                    }
                    let inv = 1.0 / a;
                    o[0] = p[0] * inv;
                    o[1] = p[1] * inv;
                    o[2] = p[2] * inv;
                    o[3] = a;
                }
            }
        }
    }

    /// Converts this tile to another bit depth.
    pub fn converted(&self, depth: BitDepth) -> Tile {
        let mut t = Tile::new(depth);
        let mut row = vec![0f32; TILE_SIZE as usize * 4];
        for ly in 0..TILE_SIZE as usize {
            self.read_premul(0, ly, TILE_SIZE as usize, &mut row);
            t.write_premul(0, ly, TILE_SIZE as usize, &row);
        }
        t
    }
}

impl Clone for Tile {
    fn clone(&self) -> Self {
        let data = match &self.data {
            TileData::U8(d) => TileData::U8(d.clone()),
            TileData::U16(d) => TileData::U16(d.clone()),
            TileData::F32(d) => TileData::F32(d.clone()),
        };
        let t = Tile { data };
        MemoryTracker::alloc(MemCategory::RasterTiles, t.byte_size());
        t
    }
}

impl Drop for Tile {
    fn drop(&mut self) {
        MemoryTracker::free(MemCategory::RasterTiles, self.byte_size());
    }
}

/// Sparse grid of tiles in a layer-local coordinate space.
#[derive(Clone, Debug)]
pub struct TileGrid {
    depth: BitDepth,
    tiles: FxHashMap<TileCoord, Arc<Tile>>,
}

impl TileGrid {
    pub fn new(depth: BitDepth) -> Self {
        TileGrid {
            depth,
            tiles: FxHashMap::default(),
        }
    }

    pub fn depth(&self) -> BitDepth {
        self.depth
    }

    pub fn is_empty(&self) -> bool {
        self.tiles.is_empty()
    }

    pub fn tile_count(&self) -> usize {
        self.tiles.len()
    }

    pub fn tile(&self, c: TileCoord) -> Option<&Arc<Tile>> {
        self.tiles.get(&c)
    }

    /// Mutable access to a tile, allocating it if absent and cloning it if it
    /// is shared with a history snapshot (copy-on-write).
    pub fn tile_mut(&mut self, c: TileCoord) -> &mut Tile {
        let depth = self.depth;
        let arc = self
            .tiles
            .entry(c)
            .or_insert_with(|| Arc::new(Tile::new(depth)));
        Arc::make_mut(arc)
    }

    pub fn insert(&mut self, c: TileCoord, tile: Arc<Tile>) {
        self.tiles.insert(c, tile);
    }

    pub fn remove(&mut self, c: TileCoord) -> Option<Arc<Tile>> {
        self.tiles.remove(&c)
    }

    pub fn clear(&mut self) {
        self.tiles.clear();
    }

    /// Tile coordinates in deterministic (row-major) order.
    pub fn coords(&self) -> Vec<TileCoord> {
        let mut v: Vec<TileCoord> = self.tiles.keys().copied().collect();
        v.sort_by_key(|c| (c.ty, c.tx));
        v
    }

    pub fn iter(&self) -> impl Iterator<Item = (&TileCoord, &Arc<Tile>)> {
        self.tiles.iter()
    }

    /// Union of allocated tile rectangles (an upper bound of content).
    pub fn tile_bounds(&self) -> IRect {
        self.tiles
            .keys()
            .fold(IRect::EMPTY, |acc, c| acc.union(&c.rect()))
    }

    /// Exact bounding box of pixels with non-zero alpha.
    pub fn content_bounds(&self) -> IRect {
        let mut out = IRect::EMPTY;
        for (c, t) in &self.tiles {
            let r = c.rect();
            let (mut l, mut tp, mut rr, mut b) = (i32::MAX, i32::MAX, i32::MIN, i32::MIN);
            for i in 0..TILE_PIXELS {
                let alpha_nonzero = match t.data() {
                    TileData::U8(d) => d[i * 4 + 3] != 0,
                    TileData::U16(d) => d[i * 4 + 3] != 0,
                    TileData::F32(d) => d[i * 4 + 3] > 0.0,
                };
                if alpha_nonzero {
                    let x = (i % TILE_SIZE as usize) as i32;
                    let y = (i / TILE_SIZE as usize) as i32;
                    l = l.min(x);
                    rr = rr.max(x + 1);
                    tp = tp.min(y);
                    b = b.max(y + 1);
                }
            }
            if l != i32::MAX {
                out = out.union(&IRect::from_ltrb(r.x + l, r.y + tp, r.x + rr, r.y + b));
            }
        }
        out
    }

    /// Bytes of tile storage referenced by this grid (shared tiles counted once per grid).
    pub fn memory_bytes(&self) -> usize {
        self.tiles.values().map(|t| t.byte_size()).sum()
    }

    /// Straight-alpha pixel at layer-local coordinates.
    pub fn pixel(&self, x: i32, y: i32) -> Rgba {
        let c = TileCoord::containing(x, y);
        match self.tiles.get(&c) {
            Some(t) => {
                let lx = (x - (c.tx << TILE_SHIFT)) as usize;
                let ly = (y - (c.ty << TILE_SHIFT)) as usize;
                t.pixel(ly * TILE_SIZE as usize + lx)
            }
            None => Rgba::TRANSPARENT,
        }
    }

    /// Reads premultiplied pixels into `buf`. The grid is sampled at
    /// `buf` coordinates minus `offset` (layer position in buffer space).
    /// Pixels outside allocated tiles are written as transparent.
    pub fn read_into(&self, buf: &mut ImageBuf, offset: (i32, i32)) {
        let target = buf.rect;
        if target.is_empty() {
            return;
        }
        let local = target.translate(-offset.0, -offset.1);
        let pixels = buf.data.len() / 4;
        // Rows are independent; each walks the tiles it crosses.
        par::rows_mut(&mut buf.data, buf.rect.w as usize * 4, pixels, |i, row| {
            row.fill(0.0);
            let y = local.y + i as i32;
            let mut x = local.x;
            while x < local.right() {
                let c = TileCoord::containing(x, y);
                let tr = c.rect();
                let end = tr.right().min(local.right());
                let n = (end - x) as usize;
                if let Some(tile) = self.tiles.get(&c) {
                    let o = (x - local.x) as usize * 4;
                    let (lx, ly) = ((x - tr.x) as usize, (y - tr.y) as usize);
                    tile.read_premul(lx, ly, n, &mut row[o..o + n * 4]);
                }
                x = end;
            }
        });
    }

    /// Writes the `region` (in buffer space) of `buf` back into the grid.
    /// Tiles that end up fully transparent are released.
    pub fn write_from(&mut self, buf: &ImageBuf, region: IRect, offset: (i32, i32)) {
        let region = region.intersect(&buf.rect);
        if region.is_empty() {
            return;
        }
        let local = region.translate(-offset.0, -offset.1);
        let bw = buf.width();
        // Tile parts to write. A missing tile is not allocated for an
        // all-transparent write.
        let mut parts: Vec<(TileCoord, IRect)> = Vec::new();
        for c in tiles_in_rect(local) {
            let r = c.rect().intersect(&local);
            if r.is_empty() {
                continue;
            }
            if !self.tiles.contains_key(&c) {
                let any = (r.y..r.bottom()).any(|y| {
                    let by = (y + offset.1 - buf.rect.y) as usize;
                    let bx = (r.x + offset.0 - buf.rect.x) as usize;
                    let o = (by * bw + bx) * 4;
                    buf.data[o..o + r.w as usize * 4]
                        .chunks_exact(4)
                        .any(|px| px[3] > 0.5 / 65535.0)
                });
                if !any {
                    continue;
                }
                self.tiles.insert(c, Arc::new(Tile::new(self.depth)));
            }
            parts.push((c, r));
        }
        // Each tile is written by one task (copy-on-write included), and
        // reports whether it ended up fully transparent.
        let write = |c: TileCoord, r: IRect, arc: &mut Arc<Tile>| -> Option<TileCoord> {
            let tile = Arc::make_mut(arc);
            let tr = c.rect();
            let n = r.w as usize;
            for y in r.y..r.bottom() {
                let lx = (r.x - tr.x) as usize;
                let ly = (y - tr.y) as usize;
                let by = (y + offset.1 - buf.rect.y) as usize;
                let bx = (r.x + offset.0 - buf.rect.x) as usize;
                let o = (by * bw + bx) * 4;
                tile.write_premul(lx, ly, n, &buf.data[o..o + n * 4]);
            }
            tile.is_transparent().then_some(c)
        };
        let written = parts.iter().map(|(_, r)| r.area() as usize).sum();
        let empty: Vec<TileCoord> = if parts.len() > 1 && par::worth_it(written) {
            let wanted: FxHashMap<TileCoord, IRect> = parts.into_iter().collect();
            let targets: Vec<(TileCoord, IRect, &mut Arc<Tile>)> = self
                .tiles
                .iter_mut()
                .filter_map(|(c, t)| wanted.get(c).map(|r| (*c, *r, t)))
                .collect();
            targets
                .into_par_iter()
                .filter_map(|(c, r, t)| write(c, r, t))
                .collect()
        } else {
            parts
                .into_iter()
                .filter_map(|(c, r)| self.tiles.get_mut(&c).and_then(|t| write(c, r, t)))
                .collect()
        };
        for c in empty {
            self.tiles.remove(&c);
        }
    }

    /// Returns a copy of this grid converted to `depth`.
    pub fn converted(&self, depth: BitDepth) -> TileGrid {
        if depth == self.depth {
            return self.clone();
        }
        let tiles = self
            .tiles
            .iter()
            .map(|(c, t)| (*c, Arc::new(t.converted(depth))))
            .collect();
        TileGrid { depth, tiles }
    }

    /// True if both grids reference exactly the same tile allocations.
    pub fn shares_all_tiles(&self, other: &TileGrid) -> bool {
        self.tiles.len() == other.tiles.len()
            && self
                .tiles
                .iter()
                .all(|(c, t)| other.tiles.get(c).is_some_and(|o| Arc::ptr_eq(t, o)))
    }

    /// Raw pointers of all tiles (used to compute memory exclusively retained by history).
    pub fn tile_ptrs(&self) -> impl Iterator<Item = (usize, usize)> + '_ {
        self.tiles
            .values()
            .map(|t| (Arc::as_ptr(t) as usize, t.byte_size()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::buffer::ImageBuf;

    fn checker(rect: IRect) -> ImageBuf {
        let mut b = ImageBuf::new(rect).expect("alloc");
        for y in rect.y..rect.bottom() {
            for x in rect.x..rect.right() {
                let a = if (x + y) % 3 == 0 {
                    0.0
                } else {
                    ((x * 7 + y * 13) % 255) as f32 / 255.0
                };
                let c = ((x * 31 + y * 17) % 255) as f32 / 255.0;
                b.set(x, y, [c * a, (1.0 - c) * a, 0.5 * a, a]);
            }
        }
        b
    }

    #[test]
    fn reads_and_writes_are_identical_with_any_thread_count() {
        for depth in [BitDepth::U8, BitDepth::U16, BitDepth::F32] {
            // Straddles tiles, with an offset and a transparent band that
            // must not allocate missing tiles.
            let rect = IRect::new(-70, 33, 900, 610);
            let mut src = checker(rect);
            for y in 400..500 {
                src.row_mut(y).fill(0.0);
            }
            let run = |n: usize| {
                crate::par::with_threads(n, || {
                    let mut g = TileGrid::new(depth);
                    g.write_from(&src, rect, (5, -9));
                    // A second write over part of it (copy-on-write of a clone).
                    let before = g.clone();
                    g.write_from(&src, IRect::new(100, 100, 600, 380), (5, -9));
                    let mut back = ImageBuf::new(IRect::new(-90, 20, 950, 640)).expect("alloc");
                    g.read_into(&mut back, (5, -9));
                    (g, before, back)
                })
                .expect("pool")
            };
            let (g1, b1, r1) = run(1);
            let (g4, b4, r4) = run(4);
            assert_eq!(r1.data, r4.data, "{depth:?} read back");
            for (a, b) in [(&g1, &g4), (&b1, &b4)] {
                let mut ka: Vec<_> = a.tiles.keys().copied().collect();
                let mut kb: Vec<_> = b.tiles.keys().copied().collect();
                ka.sort();
                kb.sort();
                assert_eq!(ka, kb, "{depth:?} tiles");
                for c in ka {
                    let mut x = vec![0f32; TILE_PIXELS * 4];
                    let mut y = vec![0f32; TILE_PIXELS * 4];
                    a.tiles[&c].read_premul(0, 0, TILE_PIXELS, &mut x);
                    b.tiles[&c].read_premul(0, 0, TILE_PIXELS, &mut y);
                    assert!(x == y, "{depth:?} tile {c:?}");
                }
            }
        }
    }

    #[test]
    fn coord_floor_division() {
        assert_eq!(TileCoord::containing(0, 0), TileCoord::new(0, 0));
        assert_eq!(TileCoord::containing(255, 256), TileCoord::new(0, 1));
        assert_eq!(TileCoord::containing(-1, -256), TileCoord::new(-1, -1));
        assert_eq!(TileCoord::containing(-257, 0), TileCoord::new(-2, 0));
        assert_eq!(tiles_in_rect(IRect::new(-10, 250, 300, 10)).count(), 3 * 2);
        assert_eq!(tiles_in_rect(IRect::EMPTY).count(), 0);
    }

    #[test]
    fn roundtrip_across_tile_boundaries_u8() {
        let rect = IRect::new(-37, 200, 600, 100);
        let src = checker(rect);
        let mut g = TileGrid::new(BitDepth::U8);
        g.write_from(&src, rect, (0, 0));
        let mut dst = ImageBuf::new(rect).expect("alloc");
        g.read_into(&mut dst, (0, 0));
        for (a, b) in src.data.chunks_exact(4).zip(dst.data.chunks_exact(4)) {
            assert!((a[3] - b[3]).abs() < 1.0 / 255.0 + 1e-6);
            for k in 0..3 {
                assert!((a[k] - b[k]).abs() < 2.0 / 255.0, "{a:?} {b:?}");
            }
        }
    }

    #[test]
    fn transparent_writes_do_not_allocate() {
        let rect = IRect::new(0, 0, 512, 512);
        let buf = ImageBuf::new(rect).expect("alloc");
        let mut g = TileGrid::new(BitDepth::U8);
        g.write_from(&buf, rect, (0, 0));
        assert!(g.is_empty());
    }

    #[test]
    fn clearing_releases_tiles() {
        let rect = IRect::new(0, 0, 10, 10);
        let mut buf = ImageBuf::new(rect).expect("alloc");
        buf.fill([1.0, 0.0, 0.0, 1.0]);
        let mut g = TileGrid::new(BitDepth::U16);
        g.write_from(&buf, rect, (0, 0));
        assert_eq!(g.tile_count(), 1);
        buf.fill([0.0; 4]);
        g.write_from(&buf, rect, (0, 0));
        assert_eq!(g.tile_count(), 0);
    }

    #[test]
    fn copy_on_write_preserves_snapshot() {
        let rect = IRect::new(0, 0, 300, 10);
        let mut buf = ImageBuf::new(rect).expect("alloc");
        buf.fill([0.0, 0.0, 1.0, 1.0]);
        let mut g = TileGrid::new(BitDepth::U8);
        g.write_from(&buf, rect, (0, 0));
        let snapshot = g.clone();
        assert!(g.shares_all_tiles(&snapshot));
        let small = IRect::new(0, 0, 5, 5);
        let mut red = ImageBuf::new(small).expect("alloc");
        red.fill([1.0, 0.0, 0.0, 1.0]);
        g.write_from(&red, small, (0, 0));
        assert_eq!(snapshot.pixel(1, 1).to_u8(), [0, 0, 255, 255]);
        assert_eq!(g.pixel(1, 1).to_u8(), [255, 0, 0, 255]);
        // The second tile is still shared.
        assert!(Arc::ptr_eq(
            g.tile(TileCoord::new(1, 0)).expect("tile"),
            snapshot.tile(TileCoord::new(1, 0)).expect("tile")
        ));
    }

    #[test]
    fn offset_reads() {
        let rect = IRect::new(0, 0, 4, 4);
        let mut buf = ImageBuf::new(rect).expect("alloc");
        buf.set(0, 0, [1.0, 1.0, 1.0, 1.0]);
        let mut g = TileGrid::new(BitDepth::U8);
        g.write_from(&buf, rect, (0, 0));
        // Layer placed at (10, 20): pixel (0,0) of the layer appears at (10, 20).
        let mut view = ImageBuf::new(IRect::new(8, 18, 4, 4)).expect("alloc");
        g.read_into(&mut view, (10, 20));
        assert_eq!(view.get(10, 20), [1.0, 1.0, 1.0, 1.0]);
        assert_eq!(view.get(9, 20), [0.0; 4]);
    }

    #[test]
    fn content_bounds_exact() {
        let mut g = TileGrid::new(BitDepth::F32);
        let r = IRect::new(250, 3, 20, 7);
        let mut b = ImageBuf::new(r).expect("alloc");
        b.fill([0.2, 0.2, 0.2, 0.5]);
        g.write_from(&b, r, (0, 0));
        assert_eq!(g.content_bounds(), r);
    }
}
