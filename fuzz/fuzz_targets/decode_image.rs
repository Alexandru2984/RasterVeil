//! Raster decoders (PNG, JPEG, WebP, GIF, BMP, TIFF, EXR, …) with tight limits:
//! must return Ok or Err, never panic, hang or over-allocate.
#![no_main]
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let limits = engine_codecs::DecodeLimits { max_width: 2048, max_height: 2048, max_pixels: 2048 * 2048, max_alloc: 128 * 1024 * 1024 };
    let _ = engine_codecs::decode(data, &limits);
});
