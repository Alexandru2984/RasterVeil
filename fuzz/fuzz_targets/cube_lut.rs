//! Adobe/Resolve .cube 3D LUT text parser.
#![no_main]
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Ok(text) = std::str::from_utf8(data) {
        let _ = engine_filters::adjust::parse_cube(text);
    }
});
