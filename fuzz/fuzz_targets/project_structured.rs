//! Project manifest and resource decoding behind valid checksums.
//!
//! `project_load` mostly exercises the container checks, because random
//! mutations break the CRCs. This target rebuilds a well-formed container
//! from length-prefixed chunks (`u32 LE length` + bytes; the first chunk is
//! the manifest), so the manifest parser and the tile, mask and effect
//! decoders are reached.
#![no_main]
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let mut w = engine_project::container::Writer::new();
    let mut rest = data;
    let mut n = 0;
    while rest.len() >= 4 && n < 64 {
        let len = u32::from_le_bytes([rest[0], rest[1], rest[2], rest[3]]) as usize;
        rest = &rest[4..];
        let take = len.min(rest.len());
        let kind = if n == 0 { "manifest" } else { "tile" };
        w.add(kind, &rest[..take], n % 2 == 1);
        rest = &rest[take..];
        n += 1;
    }
    if n == 0 {
        return;
    }
    if let Ok(bytes) = w.finish() {
        let _ = engine_project::load(&bytes);
    }
});
