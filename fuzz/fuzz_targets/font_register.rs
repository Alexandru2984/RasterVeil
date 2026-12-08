//! TrueType/OpenType font loading (user-supplied fonts).
#![no_main]
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let mut fonts = engine_text::FontRegistry::new();
    let _ = fonts.register(data.to_vec());
});
