//! Reads the raw IFD's image data: strips or tiles, uncompressed, lossless
//! JPEG, Deflate (with the TIFF and DNG predictors) or lossy JPEG.

use super::ljpeg;
use super::tiff::{Ifd, Tiff};
use engine_core::error::{EngineError, EngineResult};
use engine_core::par::*;

fn bad(msg: impl std::fmt::Display) -> EngineError {
    EngineError::Decode(format!("DNG: {msg}"))
}

/// Stored samples, row-major, `spp` per pixel.
pub enum Samples {
    U16(Vec<u16>),
    F32(Vec<f32>),
}

pub struct RawImage {
    pub width: usize,
    pub height: usize,
    pub spp: usize,
    pub bits: u32,
    pub float: bool,
    pub samples: Samples,
}

struct Layout {
    tiled: bool,
    /// Size of each block (tile, or strip of full width).
    bw: usize,
    bh: usize,
    across: usize,
    offsets: Vec<u32>,
    counts: Vec<u32>,
}

fn layout(t: &Tiff, ifd: &Ifd, w: usize, h: usize) -> EngineResult<Layout> {
    let get = |tag| ifd.get(tag).map(|e| t.uints(e)).transpose();
    if let (Some(tw), Some(th)) = (get(322)?, get(323)?) {
        let (bw, bh) = (
            *tw.first().ok_or_else(|| bad("bad tile width"))? as usize,
            *th.first().ok_or_else(|| bad("bad tile length"))? as usize,
        );
        if bw == 0 || bh == 0 || bw > 65536 || bh > 65536 {
            return Err(bad("bad tile size"));
        }
        let offsets = get(324)?.ok_or_else(|| bad("missing tile offsets"))?;
        let counts = get(325)?.ok_or_else(|| bad("missing tile byte counts"))?;
        Ok(Layout {
            tiled: true,
            bw,
            bh,
            across: w.div_ceil(bw),
            offsets,
            counts,
        })
    } else {
        let rows = get(278)?
            .and_then(|v| v.first().copied())
            .map(|r| (r as usize).clamp(1, h))
            .unwrap_or(h);
        let offsets = get(273)?.ok_or_else(|| bad("missing strip offsets"))?;
        let counts = get(279)?.ok_or_else(|| bad("missing strip byte counts"))?;
        Ok(Layout {
            tiled: false,
            bw: w,
            bh: rows,
            across: 1,
            offsets,
            counts,
        })
    }
}

/// Reads the image data of `ifd`, `width × height × spp` samples, at most
/// `max_samples`.
pub fn read(t: &Tiff, ifd: &Ifd, max_samples: usize) -> EngineResult<RawImage> {
    let uint = |tag, default: u32| -> EngineResult<u32> {
        ifd.get(tag).map(|e| t.uint(e)).unwrap_or(Ok(default))
    };
    let width = uint(256, 0)? as usize;
    let height = uint(257, 0)? as usize;
    let spp = uint(277, 1)? as usize;
    let bits = ifd
        .get(258)
        .map(|e| t.uints(e))
        .transpose()?
        .and_then(|v| v.first().copied())
        .unwrap_or(1);
    let compression = uint(259, 1)?;
    let predictor = uint(317, 1)?;
    let float = uint(339, 1)? == 3;
    if uint(284, 1)? != 1 && spp > 1 {
        return Err(bad("planar sample layout is not supported"));
    }
    if width == 0 || height == 0 || !(1..=4).contains(&spp) {
        return Err(bad("bad image size"));
    }
    let total = width
        .checked_mul(height)
        .and_then(|v| v.checked_mul(spp))
        .filter(|v| *v <= max_samples)
        .ok_or_else(|| bad("image is too large"))?;
    match (float, bits) {
        (false, 1..=16 | 32) | (true, 16 | 24 | 32) => {}
        _ => return Err(bad(format!("{bits}-bit samples are not supported"))),
    }
    let lay = layout(t, ifd, width, height)?;
    let down = height.div_ceil(lay.bh);
    let blocks = lay.across * down;
    if lay.offsets.len() < blocks || lay.counts.len() < blocks {
        return Err(bad("missing tiles or strips"));
    }
    let block_samples = lay.bw * lay.bh * spp;
    let decode_block = |b: usize| -> EngineResult<Block> {
        let data = t.bytes(lay.offsets[b] as usize, lay.counts[b] as usize)?;
        // Rows stored in this block: tiles are whole, the last strip may
        // be shorter.
        let rows = if lay.tiled {
            lay.bh
        } else {
            lay.bh.min(height - b * lay.bh)
        };
        let n = lay.bw * rows * spp;
        match compression {
            1 => unpack(data, lay.bw * spp, rows, bits, float, t.le),
            7 => {
                let d = ljpeg::decode(data, block_samples.max(n))?;
                if d.samples.len() < n {
                    return Err(bad("lossless JPEG tile is too small"));
                }
                Ok(Block::U16(d.samples))
            }
            8 => {
                let row_bytes = (lay.bw * spp * bits as usize).div_ceil(8);
                let raw =
                    miniz_oxide::inflate::decompress_to_vec_zlib_with_limit(data, row_bytes * rows)
                        .map_err(|e| bad(format!("deflate: {e:?}")))?;
                let raw = unpredict(raw, lay.bw, spp, rows, bits, float, predictor, t.le)?;
                // The floating point predictor leaves big-endian samples.
                let be = float && matches!(predictor, 3 | 34894 | 34895);
                unpack(&raw, lay.bw * spp, rows, bits, float, t.le && !be)
            }
            34892 => lossy_jpeg(data, n, spp),
            52546 => Err(bad("JPEG XL compressed DNG files are not supported")),
            c => Err(bad(format!("compression {c} is not supported"))),
        }
    };
    let ids: Vec<usize> = (0..blocks).collect();
    let decoded: Vec<EngineResult<Block>> = if blocks > 1 && threads() > 1 {
        ids.par_iter().map(|&b| decode_block(b)).collect()
    } else {
        ids.iter().map(|&b| decode_block(b)).collect()
    };
    // Every block decoded before the image is allocated: a damaged file
    // fails here without claiming the memory its header asks for.
    let decoded = decoded.into_iter().collect::<EngineResult<Vec<Block>>>()?;
    let use_float = float || bits == 32;
    let mut out_u16 = if use_float {
        Vec::new()
    } else {
        vec![0u16; total]
    };
    let mut out_f32 = if use_float {
        vec![0f32; total]
    } else {
        Vec::new()
    };
    for (b, block) in decoded.into_iter().enumerate() {
        let (bx, by) = ((b % lay.across) * lay.bw, (b / lay.across) * lay.bh);
        let cw = lay.bw.min(width.saturating_sub(bx)) * spp;
        let rows = lay.bh.min(height.saturating_sub(by));
        let stride = lay.bw * spp;
        for r in 0..rows {
            let dst = (by + r) * width * spp + bx * spp;
            let src = r * stride;
            match &block {
                Block::U16(v) => {
                    let s = v.get(src..src + cw).ok_or_else(|| bad("short tile"))?;
                    if use_float {
                        for (d, x) in out_f32[dst..dst + cw].iter_mut().zip(s) {
                            *d = *x as f32;
                        }
                    } else {
                        out_u16[dst..dst + cw].copy_from_slice(s);
                    }
                }
                Block::F32(v) => {
                    let s = v.get(src..src + cw).ok_or_else(|| bad("short tile"))?;
                    out_f32[dst..dst + cw].copy_from_slice(s);
                }
            }
        }
    }
    Ok(RawImage {
        width,
        height,
        spp,
        bits,
        float,
        samples: if use_float {
            Samples::F32(out_f32)
        } else {
            Samples::U16(out_u16)
        },
    })
}

pub(crate) enum Block {
    U16(Vec<u16>),
    F32(Vec<f32>),
}

/// Unpacks `rows` rows of `row_samples` samples; packed bit depths are
/// MSB first with every row starting on a byte.
pub(crate) fn unpack(
    data: &[u8],
    row_samples: usize,
    rows: usize,
    bits: u32,
    float: bool,
    le: bool,
) -> EngineResult<Block> {
    let row_bytes = (row_samples * bits as usize).div_ceil(8);
    if data.len() < row_bytes * rows {
        return Err(bad("truncated image data"));
    }
    let n = row_samples * rows;
    if float {
        let mut out = Vec::with_capacity(n);
        for r in 0..rows {
            let row = &data[r * row_bytes..(r + 1) * row_bytes];
            match bits {
                16 => out.extend(row.chunks_exact(2).map(|b| {
                    half(if le {
                        u16::from_le_bytes([b[0], b[1]])
                    } else {
                        u16::from_be_bytes([b[0], b[1]])
                    })
                })),
                24 => out.extend(row.chunks_exact(3).map(|b| {
                    let v = if le {
                        [b[2], b[1], b[0]]
                    } else {
                        [b[0], b[1], b[2]]
                    };
                    fp24(((v[0] as u32) << 16) | ((v[1] as u32) << 8) | v[2] as u32)
                })),
                _ => out.extend(row.chunks_exact(4).map(|b| {
                    let a = [b[0], b[1], b[2], b[3]];
                    f32::from_bits(if le {
                        u32::from_le_bytes(a)
                    } else {
                        u32::from_be_bytes(a)
                    })
                })),
            }
        }
        return Ok(Block::F32(out));
    }
    match bits {
        8 => Ok(Block::U16(
            (0..rows)
                .flat_map(|r| {
                    data[r * row_bytes..r * row_bytes + row_samples]
                        .iter()
                        .map(|v| *v as u16)
                })
                .collect(),
        )),
        16 => {
            let mut out = Vec::with_capacity(n);
            for r in 0..rows {
                let row = &data[r * row_bytes..(r + 1) * row_bytes];
                out.extend(row.chunks_exact(2).map(|b| {
                    if le {
                        u16::from_le_bytes([b[0], b[1]])
                    } else {
                        u16::from_be_bytes([b[0], b[1]])
                    }
                }));
            }
            Ok(Block::U16(out))
        }
        32 => {
            let mut out = Vec::with_capacity(n);
            for r in 0..rows {
                let row = &data[r * row_bytes..(r + 1) * row_bytes];
                out.extend(row.chunks_exact(4).map(|b| {
                    let a = [b[0], b[1], b[2], b[3]];
                    (if le {
                        u32::from_le_bytes(a)
                    } else {
                        u32::from_be_bytes(a)
                    }) as f32
                }));
            }
            Ok(Block::F32(out))
        }
        _ => {
            let mut out = Vec::with_capacity(n);
            for r in 0..rows {
                let row = &data[r * row_bytes..(r + 1) * row_bytes];
                let (mut acc, mut have, mut p) = (0u64, 0u32, 0usize);
                for _ in 0..row_samples {
                    while have < bits {
                        acc = (acc << 8) | row[p] as u64;
                        p += 1;
                        have += 8;
                    }
                    have -= bits;
                    out.push(((acc >> have) & ((1u64 << bits) - 1)) as u16);
                }
            }
            Ok(Block::U16(out))
        }
    }
}

/// Undoes horizontal differencing (TIFF predictor 2 and DNG's 34892/34893)
/// or the floating-point predictor (TIFF 3 and DNG's 34894/34895). Float
/// rows come back as big-endian bytes.
#[allow(clippy::too_many_arguments)]
fn unpredict(
    mut raw: Vec<u8>,
    w: usize,
    spp: usize,
    rows: usize,
    bits: u32,
    float: bool,
    predictor: u32,
    le: bool,
) -> EngineResult<Vec<u8>> {
    if predictor == 1 {
        return Ok(raw);
    }
    let bytes = bits as usize / 8;
    let row_bytes = w * spp * bytes;
    if raw.len() < row_bytes * rows || !bits.is_multiple_of(8) {
        return Err(bad("truncated image data"));
    }
    let stride = match predictor {
        2 | 3 => 1,
        34892 | 34894 => 2,
        34893 | 34895 => 4,
        p => return Err(bad(format!("predictor {p} is not supported"))),
    };
    let floating = matches!(predictor, 3 | 34894 | 34895);
    if floating != float {
        return Err(bad("predictor does not match the sample format"));
    }
    let step = spp * stride;
    for r in 0..rows {
        let row = &mut raw[r * row_bytes..(r + 1) * row_bytes];
        if floating {
            // Bytes were split into planes (most significant first), then
            // differenced across the whole row.
            let n = w * spp;
            for i in step..row.len() {
                row[i] = row[i].wrapping_add(row[i - step]);
            }
            let planes = row.to_vec();
            for s in 0..n {
                for b in 0..bytes {
                    row[s * bytes + b] = planes[b * n + s];
                }
            }
        } else {
            let n = w * spp;
            match bytes {
                1 => {
                    for i in step..n {
                        row[i] = row[i].wrapping_add(row[i - step]);
                    }
                }
                2 => {
                    let get = |row: &[u8], i: usize| {
                        let b = [row[i * 2], row[i * 2 + 1]];
                        if le {
                            u16::from_le_bytes(b)
                        } else {
                            u16::from_be_bytes(b)
                        }
                    };
                    for i in step..n {
                        let v = get(row, i).wrapping_add(get(row, i - step));
                        let b = if le { v.to_le_bytes() } else { v.to_be_bytes() };
                        row[i * 2..i * 2 + 2].copy_from_slice(&b);
                    }
                }
                _ => {
                    let get = |row: &[u8], i: usize| {
                        let b = [row[i * 4], row[i * 4 + 1], row[i * 4 + 2], row[i * 4 + 3]];
                        if le {
                            u32::from_le_bytes(b)
                        } else {
                            u32::from_be_bytes(b)
                        }
                    };
                    for i in step..n {
                        let v = get(row, i).wrapping_add(get(row, i - step));
                        let b = if le { v.to_le_bytes() } else { v.to_be_bytes() };
                        row[i * 4..i * 4 + 4].copy_from_slice(&b);
                    }
                }
            }
        }
    }
    Ok(raw)
}

/// IEEE 754 half precision to f32.
fn half(h: u16) -> f32 {
    let sign = if h & 0x8000 != 0 { -1.0 } else { 1.0 };
    let exp = ((h >> 10) & 0x1F) as i32;
    let man = (h & 0x3FF) as f32;
    sign * match exp {
        0 => man * 2f32.powi(-24),
        31 => {
            if man == 0.0 {
                f32::INFINITY
            } else {
                f32::NAN
            }
        }
        e => (1.0 + man / 1024.0) * 2f32.powi(e - 15),
    }
}

/// 24-bit float (1 sign, 7 exponent, 16 mantissa bits; bias 63) to f32.
fn fp24(v: u32) -> f32 {
    let sign = if v & 0x80_0000 != 0 { -1.0 } else { 1.0 };
    let exp = ((v >> 16) & 0x7F) as i32;
    let man = (v & 0xFFFF) as f32;
    sign * match exp {
        0 => man * 2f32.powi(-62 - 16),
        127 => {
            if man == 0.0 {
                f32::INFINITY
            } else {
                f32::NAN
            }
        }
        e => (1.0 + man / 65536.0) * 2f32.powi(e - 63),
    }
}

/// A lossy JPEG tile (8-bit samples).
fn lossy_jpeg(data: &[u8], n: usize, spp: usize) -> EngineResult<Block> {
    use image::ImageDecoder;
    let d = image::codecs::jpeg::JpegDecoder::new(std::io::Cursor::new(data)).map_err(bad)?;
    let channels = d.color_type().channel_count() as usize;
    if channels != spp {
        return Err(bad("lossy JPEG tile has the wrong number of samples"));
    }
    // A JPEG cannot hold more than a few hundred samples per byte.
    if d.total_bytes() > (data.len() as u64).saturating_mul(512).max(1 << 20) {
        return Err(bad("lossy JPEG tile is too large for its data"));
    }
    let mut buf = vec![0u8; d.total_bytes() as usize];
    d.read_image(&mut buf).map_err(bad)?;
    if buf.len() < n {
        return Err(bad("lossy JPEG tile is too small"));
    }
    Ok(Block::U16(buf.into_iter().map(u16::from).collect()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unpacks_packed_rows() {
        // Two rows of three 12-bit samples: 0xABC 0x123 0xFFF / 0x001 0x800 0x7FF.
        let data = [0xAB, 0xC1, 0x23, 0xFF, 0xF0, 0x00, 0x18, 0x00, 0x7F, 0xF0];
        let Block::U16(v) = unpack(&data, 3, 2, 12, false, true).expect("unpack") else {
            panic!("u16")
        };
        assert_eq!(v, vec![0xABC, 0x123, 0xFFF, 0x001, 0x800, 0x7FF]);
    }

    #[test]
    fn horizontal_and_float_predictors() {
        // 16-bit little-endian, stride 1: values 10, 15, 13.
        let mut raw = Vec::new();
        for d in [10u16, 5, (-2i16) as u16] {
            raw.extend_from_slice(&d.to_le_bytes());
        }
        let out = unpredict(raw, 3, 1, 1, 16, false, 2, true).expect("predictor");
        let Block::U16(v) = unpack(&out, 3, 1, 16, false, true).expect("unpack") else {
            panic!("u16")
        };
        assert_eq!(v, vec![10, 15, 13]);
        // Floating point predictor on two f32 samples.
        let vals = [1.5f32, -0.25];
        let be: Vec<[u8; 4]> = vals.iter().map(|v| v.to_bits().to_be_bytes()).collect();
        let mut planes = Vec::new();
        for b in 0..4 {
            for s in &be {
                planes.push(s[b]);
            }
        }
        let mut diff = planes.clone();
        for i in (1..diff.len()).rev() {
            diff[i] = diff[i].wrapping_sub(diff[i - 1]);
        }
        let out = unpredict(diff, 2, 1, 1, 32, true, 3, true).expect("float predictor");
        let Block::F32(v) = unpack(&out, 2, 1, 32, true, false).expect("unpack") else {
            panic!("f32")
        };
        assert_eq!(v, vals.to_vec());
    }

    #[test]
    fn half_and_fp24() {
        assert_eq!(half(0x3C00), 1.0);
        assert_eq!(half(0xC000), -2.0);
        assert!((half(0x3555) - 0.333_25).abs() < 1e-4);
        assert_eq!(fp24(0x3F_0000), 1.0);
        assert_eq!(fp24(0x40_8000), 3.0);
    }
}
