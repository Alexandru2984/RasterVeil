//! Explicit memory accounting.
//!
//! Large allocations (tiles, masks, working buffers, history payloads, caches)
//! register themselves with a process-wide [`MemoryTracker`]. The counters are
//! global because allocations are owned by many independent structures
//! (documents, history stacks, caches) and every one of them must contribute
//! to a single budget; this is the one intentional piece of global state in
//! the engine and it holds only counters, never data.
//!
//! The tracker is advisory: it never aborts. Callers use [`check_budget`]
//! before large operations and receive a typed error instead of letting the
//! WebAssembly heap grow until the browser kills the tab.

use crate::error::{EngineError, EngineResult};
use serde::Serialize;
use std::sync::atomic::{AtomicI64, AtomicU64, Ordering};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(usize)]
pub enum MemCategory {
    RasterTiles = 0,
    MaskTiles = 1,
    WorkingBuffers = 2,
    CompositeCache = 3,
    Decoded = 4,
}

const CATEGORIES: usize = 5;

static COUNTERS: [AtomicI64; CATEGORIES] = [
    AtomicI64::new(0),
    AtomicI64::new(0),
    AtomicI64::new(0),
    AtomicI64::new(0),
    AtomicI64::new(0),
];
static PEAK: AtomicI64 = AtomicI64::new(0);
/// Budget in bytes; 0 means "unlimited".
static BUDGET: AtomicU64 = AtomicU64::new(0);

pub struct MemoryTracker;

impl MemoryTracker {
    #[inline]
    pub fn alloc(cat: MemCategory, bytes: usize) {
        COUNTERS[cat as usize].fetch_add(bytes as i64, Ordering::Relaxed);
        let total = Self::total();
        PEAK.fetch_max(total, Ordering::Relaxed);
    }

    #[inline]
    pub fn free(cat: MemCategory, bytes: usize) {
        COUNTERS[cat as usize].fetch_sub(bytes as i64, Ordering::Relaxed);
    }

    pub fn get(cat: MemCategory) -> i64 {
        COUNTERS[cat as usize].load(Ordering::Relaxed)
    }

    pub fn total() -> i64 {
        COUNTERS.iter().map(|c| c.load(Ordering::Relaxed)).sum()
    }

    pub fn set_budget(bytes: u64) {
        BUDGET.store(bytes, Ordering::Relaxed);
    }

    pub fn budget() -> u64 {
        BUDGET.load(Ordering::Relaxed)
    }

    pub fn stats() -> MemoryStats {
        MemoryStats {
            raster_tiles: Self::get(MemCategory::RasterTiles).max(0) as u64,
            mask_tiles: Self::get(MemCategory::MaskTiles).max(0) as u64,
            working_buffers: Self::get(MemCategory::WorkingBuffers).max(0) as u64,
            composite_cache: Self::get(MemCategory::CompositeCache).max(0) as u64,
            decoded: Self::get(MemCategory::Decoded).max(0) as u64,
            total: Self::total().max(0) as u64,
            peak: PEAK.load(Ordering::Relaxed).max(0) as u64,
            budget: Self::budget(),
        }
    }
}

/// Fails with [`EngineError::MemoryBudgetExceeded`] if allocating `bytes`
/// more would exceed the configured budget.
pub fn check_budget(bytes: u64) -> EngineResult<()> {
    let budget = MemoryTracker::budget();
    if budget == 0 {
        return Ok(());
    }
    let used = MemoryTracker::total().max(0) as u64;
    let available = budget.saturating_sub(used);
    if bytes > available {
        return Err(EngineError::MemoryBudgetExceeded {
            requested: bytes,
            available,
        });
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, Serialize, Default)]
pub struct MemoryStats {
    pub raster_tiles: u64,
    pub mask_tiles: u64,
    pub working_buffers: u64,
    pub composite_cache: u64,
    pub decoded: u64,
    pub total: u64,
    pub peak: u64,
    pub budget: u64,
}
