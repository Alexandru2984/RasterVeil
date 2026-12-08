//! Deterministic fixtures shared by the engine benchmarks.

use engine_core::blend::BlendMode;
use engine_core::buffer::ImageBuf;
use engine_core::geom::IRect;
use engine_core::pixel::BitDepth;
use engine_document::Document;
use engine_document::layer::{Layer, LayerKind, RasterContent};

/// Pseudo-random but deterministic RGBA8 content (xorshift), so blending and
/// compression work on realistic, non-uniform data.
pub fn noise_rgba8(w: u32, h: u32, seed: u32) -> Vec<u8> {
    let mut s = seed.max(1);
    let mut out = Vec::with_capacity(w as usize * h as usize * 4);
    for y in 0..h {
        for x in 0..w {
            s ^= s << 13;
            s ^= s >> 17;
            s ^= s << 5;
            // Smooth gradient plus a little noise, like a photo.
            let base = ((x * 255) / w.max(1)) as u8;
            let n = (s & 0x1f) as u8;
            out.extend_from_slice(&[
                base.wrapping_add(n),
                ((y * 255) / h.max(1)) as u8,
                (s >> 8) as u8 & 0x7f,
                200 + (s >> 24) as u8 % 56,
            ]);
        }
    }
    out
}

/// A document with `layers` full-canvas raster layers using different blend modes.
pub fn layered_document(w: u32, h: u32, layers: usize) -> Document {
    let mut doc = Document::new("bench", w, h, BitDepth::U8).expect("document");
    let modes = [
        BlendMode::Normal,
        BlendMode::Multiply,
        BlendMode::Screen,
        BlendMode::Overlay,
        BlendMode::SoftLight,
        BlendMode::Color,
    ];
    doc.begin("setup");
    let rect = IRect::new(0, 0, w as i32, h as i32);
    for i in 0..layers {
        let buf = ImageBuf::from_rgba8(rect, &noise_rgba8(w, h, 7 + i as u32)).expect("buffer");
        let mut rc = RasterContent::new(BitDepth::U8);
        rc.pixels.write_from(&buf, rect, (0, 0));
        let id = doc.alloc_id();
        let mut layer = Layer::new(id, format!("Layer {i}"), LayerKind::Raster(rc));
        layer.blend_mode = modes[i % modes.len()];
        layer.opacity = if i == 0 { 1.0 } else { 0.8 };
        doc.insert_above(layer, None).expect("insert");
    }
    doc.commit();
    doc
}
