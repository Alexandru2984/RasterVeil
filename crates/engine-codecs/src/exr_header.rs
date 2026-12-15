//! OpenEXR header check before decoding.
//!
//! The `image` crate sizes its output by the display window but the `exr`
//! crate walks every line and block of the data window. A header of a few
//! hundred bytes can declare a data window of millions of lines, which costs
//! seconds of CPU before the missing data is noticed. The data windows of all
//! parts are therefore checked against the limits first.

use crate::DecodeLimits;
use engine_core::error::{EngineError, EngineResult};

const MAGIC: [u8; 4] = [0x76, 0x2f, 0x31, 0x01];
const MULTIPART: u32 = 0x1000;

fn damaged() -> EngineError {
    EngineError::Decode("damaged OpenEXR header".into())
}

/// Reads a null-terminated string of at most 255 bytes.
fn name<'a>(b: &'a [u8], at: &mut usize) -> EngineResult<&'a [u8]> {
    let rest = b.get(*at..).ok_or_else(damaged)?;
    let end = rest
        .iter()
        .take(256)
        .position(|&c| c == 0)
        .ok_or_else(damaged)?;
    *at += end + 1;
    Ok(&rest[..end])
}

/// Data window sizes (width, height) of every part, in file order.
fn data_windows(b: &[u8]) -> EngineResult<Vec<(i64, i64)>> {
    if b.len() < 8 || b[..4] != MAGIC {
        return Err(damaged());
    }
    let version = u32::from_le_bytes([b[4], b[5], b[6], b[7]]);
    let multipart = version & MULTIPART != 0;
    let mut at = 8;
    let mut windows = Vec::new();
    loop {
        // A multipart file ends its header list with an empty header.
        if multipart && b.get(at) == Some(&0) && !windows.is_empty() {
            break;
        }
        let mut window = None;
        loop {
            let n = name(b, &mut at)?;
            if n.is_empty() {
                break;
            }
            let typ = name(b, &mut at)?;
            let size = b.get(at..at + 4).ok_or_else(damaged)?;
            let size = i32::from_le_bytes([size[0], size[1], size[2], size[3]]);
            at += 4;
            let size = usize::try_from(size).map_err(|_| damaged())?;
            let value = b.get(at..at + size).ok_or_else(damaged)?;
            at += size;
            if n == b"dataWindow" {
                if typ != b"box2i" || size != 16 {
                    return Err(damaged());
                }
                let v: Vec<i64> = value
                    .chunks_exact(4)
                    .map(|c| i32::from_le_bytes([c[0], c[1], c[2], c[3]]) as i64)
                    .collect();
                window = Some((v[2] - v[0] + 1, v[3] - v[1] + 1));
            }
        }
        windows.push(window.ok_or_else(damaged)?);
        if !multipart {
            break;
        }
    }
    Ok(windows)
}

/// Rejects files whose data windows exceed `limits` (all parts together for
/// the pixel count).
pub(crate) fn check(b: &[u8], limits: &DecodeLimits) -> EngineResult<()> {
    let mut total = 0i64;
    for (w, h) in data_windows(b)? {
        if w <= 0 || h <= 0 {
            return Err(EngineError::Decode("OpenEXR data window is empty".into()));
        }
        total = total.saturating_add(w.saturating_mul(h));
        if w > limits.max_width as i64
            || h > limits.max_height as i64
            || total > limits.max_pixels as i64
        {
            return Err(EngineError::Decode(format!(
                "image is too large (OpenEXR data window {w}×{h})"
            )));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn attr(out: &mut Vec<u8>, name: &str, typ: &str, value: &[u8]) {
        out.extend_from_slice(name.as_bytes());
        out.push(0);
        out.extend_from_slice(typ.as_bytes());
        out.push(0);
        out.extend_from_slice(&(value.len() as i32).to_le_bytes());
        out.extend_from_slice(value);
    }

    fn box2i(v: [i32; 4]) -> Vec<u8> {
        v.iter().flat_map(|x| x.to_le_bytes()).collect()
    }

    fn header(version: u32, windows: &[[i32; 4]]) -> Vec<u8> {
        let mut b = MAGIC.to_vec();
        b.extend_from_slice(&version.to_le_bytes());
        for w in windows {
            attr(&mut b, "compression", "compression", &[0]);
            attr(&mut b, "dataWindow", "box2i", &box2i(*w));
            attr(&mut b, "displayWindow", "box2i", &box2i([0, 0, 9, 9]));
            b.push(0);
        }
        if version & MULTIPART != 0 {
            b.push(0);
        }
        b
    }

    #[test]
    fn data_windows_are_checked_against_the_limits() {
        let limits = DecodeLimits {
            max_width: 2048,
            max_height: 2048,
            max_pixels: 2048 * 2048,
            max_alloc: 1 << 27,
        };
        assert!(check(&header(2, &[[0, 0, 99, 49]]), &limits).is_ok());
        assert!(check(&header(2, &[[-10, -10, 99, 49]]), &limits).is_ok());
        // The fuzzed file: a small display window, 33 million lines of data.
        let err = check(&header(2, &[[0, 0, 16, 0x0200_000a]]), &limits).expect_err("too large");
        assert!(err.to_string().contains("too large"), "{err}");
        assert!(check(&header(2, &[[0, 0, -5, 3]]), &limits).is_err());
        // Multipart: each part, and their sum.
        let two = header(2 | MULTIPART, &[[0, 0, 1999, 999], [0, 0, 1999, 999]]);
        assert!(check(&two, &limits).is_ok());
        let three = header(
            2 | MULTIPART,
            &[[0, 0, 1999, 999], [0, 0, 1999, 999], [0, 0, 1999, 999]],
        );
        assert!(check(&three, &limits).is_err());
        // Truncated headers and headers without a data window.
        let good = header(2, &[[0, 0, 99, 49]]);
        for cut in 0..good.len() - 1 {
            assert!(check(&good[..cut], &limits).is_err(), "cut at {cut}");
        }
        let mut none = MAGIC.to_vec();
        none.extend_from_slice(&2u32.to_le_bytes());
        attr(&mut none, "compression", "compression", &[0]);
        none.push(0);
        assert!(check(&none, &limits).is_err());
    }

    #[test]
    fn images_written_by_the_encoder_pass() {
        let img = image::Rgba32FImage::from_pixel(37, 21, image::Rgba([0.5, 0.25, 1.0, 1.0]));
        let mut out = std::io::Cursor::new(Vec::new());
        image::DynamicImage::ImageRgba32F(img)
            .write_to(&mut out, image::ImageFormat::OpenExr)
            .expect("encode");
        assert_eq!(data_windows(out.get_ref()).expect("header"), vec![(37, 21)]);
    }
}
