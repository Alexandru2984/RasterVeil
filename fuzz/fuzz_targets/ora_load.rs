//! OpenRaster reader: ZIP directory, inflate, stack.xml parsing and the
//! layer PNGs.
#![no_main]
use engine_interchange::{Limits, ora};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let limits = Limits {
        max_dimension: 2048,
        max_layers: 256,
        max_layer_pixels: 4_000_000,
        max_entry_bytes: 64 << 20,
    };
    let _ = ora::read(data, "fuzz", &limits);
});
