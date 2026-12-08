//! GPU storage arena: one read-only storage buffer holding every resource the
//! compositor reads (layer tiles, mask tiles, lookup tables, CPU-provided
//! content), allocated in 64 KiB units with first-fit and LRU eviction.
//!
//! Raster and mask tiles are keyed by the address of their `Arc`, and the
//! entry keeps a clone of that `Arc`: the address cannot be reused while the
//! entry exists, and because tiles are copy-on-write (`Arc::make_mut`), any
//! edit to a tile the arena still references produces a new tile at a new
//! address. A cached tile therefore never goes stale.

use engine_core::ids::LayerId;
use engine_core::mask::MaskTile;
use engine_core::tile::{Tile, TileCoord};
use rustc_hash::FxHashMap;
use std::collections::BTreeMap;
use std::sync::Arc;

/// Allocation unit in 32-bit words (64 KiB).
pub const UNIT_WORDS: u32 = 16384;
pub const NONE: u32 = u32::MAX;

/// First-fit allocator over `total` units with coalescing.
#[derive(Debug)]
pub struct UnitAllocator {
    free: BTreeMap<u32, u32>,
    total: u32,
    used: u32,
}

impl UnitAllocator {
    pub fn new(total: u32) -> Self {
        let mut free = BTreeMap::new();
        if total > 0 {
            free.insert(0, total);
        }
        UnitAllocator {
            free,
            total,
            used: 0,
        }
    }

    pub fn alloc(&mut self, units: u32) -> Option<u32> {
        let (&start, &len) = self.free.iter().find(|(_, l)| **l >= units)?;
        self.free.remove(&start);
        if len > units {
            self.free.insert(start + units, len - units);
        }
        self.used += units;
        Some(start)
    }

    pub fn release(&mut self, start: u32, units: u32) {
        let mut s = start;
        let mut l = units;
        if let Some((&ps, &pl)) = self.free.range(..start).next_back()
            && ps + pl == start
        {
            self.free.remove(&ps);
            s = ps;
            l += pl;
        }
        if let Some(&nl) = self.free.get(&(start + units)) {
            self.free.remove(&(start + units));
            l += nl;
        }
        self.free.insert(s, l);
        self.used -= units;
    }

    pub fn used(&self) -> u32 {
        self.used
    }

    pub fn total(&self) -> u32 {
        self.total
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Key {
    /// Constant tables (never evicted).
    Consts,
    /// Histogram lookup tables (never evicted once uploaded).
    HistTables,
    Tile(usize),
    Mask(usize),
    /// Lookup tables of an adjustment layer at a revision.
    Adjust {
        doc: u32,
        layer: LayerId,
        rev: u64,
    },
    /// CPU-rendered layer content for one tile.
    Content {
        doc: u32,
        layer: LayerId,
        rev: u64,
        tile: TileCoord,
    },
    /// CPU-computed (feathered) mask values for one tile.
    Values {
        doc: u32,
        layer: LayerId,
        rev: u64,
        tile: TileCoord,
    },
}

impl Key {
    fn permanent(&self) -> bool {
        matches!(self, Key::Consts | Key::HistTables)
    }

    fn doc(&self) -> Option<u32> {
        match self {
            Key::Adjust { doc, .. } | Key::Content { doc, .. } | Key::Values { doc, .. } => {
                Some(*doc)
            }
            _ => None,
        }
    }
}

#[allow(dead_code)]
enum Keep {
    None,
    Tile(Arc<Tile>),
    Mask(Arc<MaskTile>),
}

struct Entry {
    start: u32,
    units: u32,
    last_used: u64,
    _keep: Keep,
}

pub struct Arena {
    pub buffer: wgpu::Buffer,
    alloc: UnitAllocator,
    map: FxHashMap<Key, Entry>,
    /// Entries used at this epoch are referenced by work being recorded and
    /// cannot be evicted.
    epoch: u64,
    pub uploads: u64,
    pub upload_bytes: u64,
}

impl Arena {
    pub fn new(device: &wgpu::Device, bytes: u64) -> Arena {
        let units = (bytes / (UNIT_WORDS as u64 * 4)).max(1) as u32;
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("rasterveil arena"),
            size: units as u64 * UNIT_WORDS as u64 * 4,
            usage: wgpu::BufferUsages::STORAGE
                | wgpu::BufferUsages::COPY_DST
                | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        Arena {
            buffer,
            alloc: UnitAllocator::new(units),
            map: FxHashMap::default(),
            epoch: 1,
            uploads: 0,
            upload_bytes: 0,
        }
    }

    pub fn bytes(&self) -> u64 {
        self.alloc.total() as u64 * UNIT_WORDS as u64 * 4
    }

    pub fn used_bytes(&self) -> u64 {
        self.alloc.used() as u64 * UNIT_WORDS as u64 * 4
    }

    /// Starts a new batch: entries used from now on are pinned until the
    /// next call.
    pub fn next_epoch(&mut self) {
        self.epoch += 1;
    }

    fn evict_one(&mut self) -> bool {
        let victim = self
            .map
            .iter()
            .filter(|(k, e)| e.last_used < self.epoch && !k.permanent())
            .min_by_key(|(_, e)| e.last_used)
            .map(|(k, _)| *k);
        match victim {
            Some(k) => {
                if let Some(e) = self.map.remove(&k) {
                    self.alloc.release(e.start, e.units);
                }
                true
            }
            None => false,
        }
    }

    fn insert(&mut self, queue: &wgpu::Queue, key: Key, bytes: &[u8], keep: Keep) -> Option<u32> {
        let words = bytes.len().div_ceil(4) as u32;
        let units = words.div_ceil(UNIT_WORDS).max(1);
        let start = loop {
            if let Some(s) = self.alloc.alloc(units) {
                break s;
            }
            if !self.evict_one() {
                return None;
            }
        };
        let offset = start as u64 * UNIT_WORDS as u64 * 4;
        if bytes.len().is_multiple_of(4) {
            queue.write_buffer(&self.buffer, offset, bytes);
        } else {
            let mut padded = bytes.to_vec();
            padded.resize(words as usize * 4, 0);
            queue.write_buffer(&self.buffer, offset, &padded);
        }
        self.uploads += 1;
        self.upload_bytes += bytes.len() as u64;
        self.map.insert(
            key,
            Entry {
                start,
                units,
                last_used: self.epoch,
                _keep: keep,
            },
        );
        Some(start * UNIT_WORDS)
    }

    fn hit(&mut self, key: &Key) -> Option<u32> {
        let epoch = self.epoch;
        self.map.get_mut(key).map(|e| {
            e.last_used = epoch;
            e.start * UNIT_WORDS
        })
    }

    /// Word offset of a raster tile, uploading it if needed.
    pub fn tile(&mut self, queue: &wgpu::Queue, tile: &Arc<Tile>) -> Option<u32> {
        let key = Key::Tile(Arc::as_ptr(tile) as usize);
        if let Some(o) = self.hit(&key) {
            return Some(o);
        }
        let bytes: &[u8] = match tile.data() {
            engine_core::tile::TileData::U8(d) => d,
            engine_core::tile::TileData::U16(d) => bytemuck::cast_slice(d),
            engine_core::tile::TileData::F32(d) => bytemuck::cast_slice(d),
        };
        self.insert(queue, key, bytes, Keep::Tile(tile.clone()))
    }

    /// Word offset of a mask tile, uploading it if needed.
    pub fn mask(&mut self, queue: &wgpu::Queue, tile: &Arc<MaskTile>) -> Option<u32> {
        let key = Key::Mask(Arc::as_ptr(tile) as usize);
        if let Some(o) = self.hit(&key) {
            return Some(o);
        }
        self.insert(queue, key, &tile.data, Keep::Mask(tile.clone()))
    }

    /// Word offset of derived data identified by `key`, produced by `make`
    /// on a miss (`None` from `make` means "no data").
    pub fn derived(
        &mut self,
        queue: &wgpu::Queue,
        key: Key,
        make: impl FnOnce() -> Option<Vec<u8>>,
    ) -> Option<u32> {
        if let Some(o) = self.hit(&key) {
            return Some(o);
        }
        let bytes = make()?;
        self.insert(queue, key, &bytes, Keep::None)
    }

    /// Drops everything derived from a closed document.
    pub fn forget_doc(&mut self, doc: u32) {
        let keys: Vec<Key> = self
            .map
            .keys()
            .filter(|k| k.doc() == Some(doc))
            .copied()
            .collect();
        for k in keys {
            if let Some(e) = self.map.remove(&k) {
                self.alloc.release(e.start, e.units);
            }
        }
    }

    /// Releases entries not used for `age` epochs (keeps CPU tiles from
    /// being retained indefinitely by the GPU mirror).
    pub fn trim(&mut self, age: u64) {
        let limit = self.epoch.saturating_sub(age);
        let keys: Vec<Key> = self
            .map
            .iter()
            .filter(|(k, e)| e.last_used < limit && !k.permanent())
            .map(|(k, _)| *k)
            .collect();
        for k in keys {
            if let Some(e) = self.map.remove(&k) {
                self.alloc.release(e.start, e.units);
            }
        }
    }

    pub fn entries(&self) -> usize {
        self.map.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn allocator_coalesces_and_reuses() {
        let mut a = UnitAllocator::new(16);
        let x = a.alloc(4).expect("x");
        let y = a.alloc(4).expect("y");
        let z = a.alloc(8).expect("z");
        assert_eq!((x, y, z), (0, 4, 8));
        assert!(a.alloc(1).is_none());
        a.release(y, 4);
        a.release(x, 4);
        // x and y coalesce into one 8-unit run.
        assert_eq!(a.alloc(8), Some(0));
        a.release(0, 8);
        a.release(z, 8);
        assert_eq!(a.used(), 0);
        assert_eq!(a.alloc(16), Some(0));
    }
}
