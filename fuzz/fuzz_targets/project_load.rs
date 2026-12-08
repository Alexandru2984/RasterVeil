//! Native .rvl project container: header, index, checksums, manifest and
//! tile payloads. This is the format the server validates on upload.
#![no_main]
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Ok(r) = engine_project::container::Reader::open(data) {
        for id in 0..8 {
            let _ = r.read(id);
        }
    }
    let _ = engine_project::read_thumbnail(data);
    let _ = engine_project::load(data);
});
