//! Photoshop PSD/PSB reader: header, resources, layer records, tagged
//! blocks, RLE/ZIP channel data and the flattened image.
#![no_main]
use engine_interchange::{Limits, psd};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    // Small limits keep each iteration fast and memory-bounded.
    let limits = Limits {
        max_dimension: 2048,
        max_layers: 256,
        max_layer_pixels: 4_000_000,
        max_entry_bytes: 64 << 20,
    };
    let _ = psd::read(data, "fuzz", &limits);
});
