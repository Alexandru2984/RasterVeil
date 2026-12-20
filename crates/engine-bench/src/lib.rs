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

/// Deterministic full-precision RGBA `f32` photo-like gradient + noise buffer,
/// exercising full 16-bit/32-bit precision without 8-bit quantization steps.
pub fn noise_f32_buf(w: u32, h: u32, seed: u32) -> ImageBuf {
    let rect = IRect::new(0, 0, w as i32, h as i32);
    let mut buf = ImageBuf::new(rect).expect("buffer");
    let mut s = seed.max(1);
    let inv_w = 1.0 / w.max(1) as f32;
    let inv_h = 1.0 / h.max(1) as f32;
    let inv_u16 = 1.0 / 65535.0;
    for y in 0..h {
        let fy = y as f32 * inv_h;
        let row = buf.row_mut(y as i32);
        for x in 0..w {
            s ^= s << 13;
            s ^= s >> 17;
            s ^= s << 5;
            let n = (s & 0x0fff) as f32 * inv_u16;
            let r = (x as f32 * inv_w + n).clamp(0.0, 1.0);
            let g = (fy + ((s >> 12) & 0x07ff) as f32 * inv_u16).clamp(0.0, 1.0);
            let b = ((s >> 16) & 0x7fff) as f32 * inv_u16;
            let a = (0.78 + ((s >> 24) & 0xff) as f32 / (255.0 * 4.5)).min(1.0);
            let o = x as usize * 4;
            row[o] = r * a;
            row[o + 1] = g * a;
            row[o + 2] = b * a;
            row[o + 3] = a;
        }
    }
    buf
}

/// A document with `layers` full-canvas raster layers using different blend modes.
pub fn layered_document(w: u32, h: u32, layers: usize) -> Document {
    layered_document_depth(w, h, layers, BitDepth::U8)
}

/// A document at a chosen bit depth with `layers` full-canvas raster layers
/// using varied blend modes.
pub fn layered_document_depth(w: u32, h: u32, layers: usize, depth: BitDepth) -> Document {
    let mut doc = Document::new("bench", w, h, depth).expect("document");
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
        let buf = if depth == BitDepth::U8 {
            ImageBuf::from_rgba8(rect, &noise_rgba8(w, h, 7 + i as u32)).expect("buffer")
        } else {
            noise_f32_buf(w, h, 7 + i as u32)
        };
        let mut rc = RasterContent::new(depth);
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
