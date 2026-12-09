//! ICC profile reader and transform builder (profiles embedded in opened
//! images): parsing, validation, built-in space matching, conversion.
#![no_main]
use engine_color::ColorSpace;
use engine_color::icc::Profile;
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let Ok(p) = Profile::parse(data) else { return };
    let _ = p.info();
    let Ok(space) = p.suggested_space() else { return };
    if let Ok(conv) = p.converter(space) {
        let mut px = [0.0, 0.5, 1.0, 1.0, 0.25, 0.75, 0.1, 0.5];
        let _ = conv.convert(&mut px);
    }
    let _ = p.converter(ColorSpace::Srgb);
});
