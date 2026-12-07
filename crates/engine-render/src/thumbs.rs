//! Layer, mask and document thumbnails (RGBA8, straight alpha).

use crate::composite::{CompositeOptions, layer_content};
use engine_core::error::EngineResult;
use engine_core::geom::IRect;
use engine_core::pixel::f32_to_u8;
use engine_document::Document;
use engine_document::layer::Layer;

/// Thumbnail of a layer's own content scaled to fit `size×size`, framed on the
/// canvas (so thumbnails show where content sits, like mainstream editors).
pub fn layer_thumbnail(
    doc: &Document,
    layer: &Layer,
    size: u32,
) -> EngineResult<(u32, u32, Vec<u8>)> {
    let canvas = doc.canvas_rect();
    let (tw, th) = fit(canvas.w as u32, canvas.h as u32, size);
    let mut out = vec![0u8; (tw * th * 4) as usize];
    let sx = canvas.w as f64 / tw as f64;
    let sy = canvas.h as f64 / th as f64;
    let opts = CompositeOptions {
        effects: false,
        ..Default::default()
    };
    // Sample a 2×2 grid per thumbnail pixel from the layer content.
    if let Some(r) = layer.pixel_content() {
        for ty in 0..th {
            for tx in 0..tw {
                let mut acc = [0f32; 4];
                for (oy, ox) in [(0.25, 0.25), (0.25, 0.75), (0.75, 0.25), (0.75, 0.75)] {
                    let x = ((tx as f64 + ox) * sx) as i32 - r.offset.0;
                    let y = ((ty as f64 + oy) * sy) as i32 - r.offset.1;
                    let p = r.pixels.pixel(x, y);
                    acc[0] += p.r * p.a;
                    acc[1] += p.g * p.a;
                    acc[2] += p.b * p.a;
                    acc[3] += p.a;
                }
                write_px(&mut out, (ty * tw + tx) as usize, acc, 0.25);
            }
        }
    } else if !layer.is_group() {
        // Fills: render a reduced region directly.
        let small = IRect::new(0, 0, tw as i32, th as i32);
        let _ = small;
        for ty in 0..th {
            for tx in 0..tw {
                let x = ((tx as f64 + 0.5) * sx) as i32;
                let y = ((ty as f64 + 0.5) * sy) as i32;
                if let Some(buf) = layer_content(doc, layer, IRect::new(x, y, 1, 1), &opts)? {
                    write_px(&mut out, (ty * tw + tx) as usize, buf.get(x, y), 1.0);
                }
            }
        }
    }
    Ok((tw, th, out))
}

/// Grayscale thumbnail of a layer mask.
pub fn mask_thumbnail(doc: &Document, layer: &Layer, size: u32) -> Option<(u32, u32, Vec<u8>)> {
    let m = layer.mask.as_ref()?;
    let canvas = doc.canvas_rect();
    let (tw, th) = fit(canvas.w as u32, canvas.h as u32, size);
    let sx = canvas.w as f64 / tw as f64;
    let sy = canvas.h as f64 / th as f64;
    let mut out = vec![0u8; (tw * th * 4) as usize];
    for ty in 0..th {
        for tx in 0..tw {
            let x = ((tx as f64 + 0.5) * sx) as i32;
            let y = ((ty as f64 + 0.5) * sy) as i32;
            let v = m.grid.get(x - m.offset.0, y - m.offset.1);
            let i = ((ty * tw + tx) * 4) as usize;
            out[i..i + 4].copy_from_slice(&[v, v, v, 255]);
        }
    }
    Some((tw, th, out))
}

fn write_px(out: &mut [u8], i: usize, acc: [f32; 4], k: f32) {
    let a = acc[3] * k;
    if a <= 0.0 {
        return;
    }
    let o = i * 4;
    out[o] = f32_to_u8(acc[0] * k / a);
    out[o + 1] = f32_to_u8(acc[1] * k / a);
    out[o + 2] = f32_to_u8(acc[2] * k / a);
    out[o + 3] = f32_to_u8(a);
}

/// Size fitting `w×h` into a `size` square, preserving aspect ratio.
pub fn fit(w: u32, h: u32, size: u32) -> (u32, u32) {
    let size = size.max(1);
    if w >= h {
        (
            size,
            ((h as f64 * size as f64 / w as f64).round() as u32).max(1),
        )
    } else {
        (
            ((w as f64 * size as f64 / h as f64).round() as u32).max(1),
            size,
        )
    }
}
