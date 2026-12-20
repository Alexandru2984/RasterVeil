//! Proprietary camera RAW decoding: Canon CR2, Nikon NEF, Sony ARW,
//! Olympus ORF, Pentax PEF, Panasonic RW2, Samsung SRW and Fujifilm RAF.
//!
//! Decodes raw sensor data (uncompressed packed 8–16 bit, Lossless JPEG
//! including CR2 slice unscrambling, Deflate, and Sony ARW2 delta blocks)
//! and develops it through the DNG demosaic and Adobe RGB 16-bit rendering
//! pipeline so every supported camera raw opens straight into Camera Raw.

use crate::dng::develop::{self, Cfa, Render};
use crate::dng::ljpeg;
use crate::dng::opcodes::Image;
use crate::dng::raw::{self as dng_raw, Block};
use crate::dng::tiff::{Ifd, Tiff};
use crate::{DecodeLimits, DecodedImage, Format, Pixels};
use engine_color::ColorSpace;
use engine_color::adapt;
use engine_core::error::{EngineError, EngineResult};

const DNG_VERSION: u16 = 50706;
const CR2_SLICES: u16 = 0xC640; // 50752
const SONY_TONE_CURVE: u16 = 0x7010; // 28688

fn bad(msg: impl std::fmt::Display) -> EngineError {
    EngineError::Decode(format!("RAW: {msg}"))
}

/// Whether `bytes` begins with a known proprietary camera RAW container
/// signature (CR2, ORF, RW2, RAF) or is a TIFF with raw CFA sensor data
/// without a DNG version tag (NEF, ARW, PEF, SRW).
pub fn is_proprietary_raw(bytes: &[u8]) -> bool {
    if is_raf(bytes) || is_orf(bytes) || is_rw2(bytes) || is_cr2(bytes) {
        return true;
    }
    crate::dng::is_proprietary_raw(bytes)
}

fn is_raf(b: &[u8]) -> bool {
    b.len() >= 108 && b.starts_with(b"FUJIFILMCCD-RAW ")
}

fn is_orf(b: &[u8]) -> bool {
    b.len() >= 8 && (b.starts_with(b"IIRO") || b.starts_with(b"IIRS"))
}

fn is_rw2(b: &[u8]) -> bool {
    b.len() >= 8 && b.starts_with(b"II\x55\x00")
}

fn is_cr2(b: &[u8]) -> bool {
    b.len() >= 12 && b.starts_with(b"II*\0") && &b[8..10] == b"CR"
}

/// Decodes a proprietary camera RAW file into 16-bit Adobe RGB (1998).
pub fn decode(bytes: &[u8], limits: &DecodeLimits) -> EngineResult<DecodedImage> {
    if is_raf(bytes) {
        decode_raf(bytes, limits)
    } else if is_rw2(bytes) {
        decode_rw2(bytes, limits)
    } else if is_cr2(bytes) {
        decode_cr2(bytes, limits)
    } else if is_orf(bytes) {
        decode_tiff_raw(bytes, Some(true), "Olympus ORF", limits)
    } else {
        decode_tiff_raw(bytes, None, "Camera RAW", limits)
    }
}

struct SensorRaw {
    width: usize,
    height: usize,
    samples: Vec<u16>,
    /// Active crop `[top, left, bottom, right]` in sensor pixels.
    active: [usize; 4],
    /// Per-CFA-color black level `[R, G, B]` (or uniform).
    black: [f32; 3],
    white: f32,
    as_shot_neutral: Option<[f64; 3]>,
    orientation: u8,
    make: String,
    model: String,
    warnings: Vec<String>,
}

fn check_limits(w: usize, h: usize, limits: &DecodeLimits) -> EngineResult<()> {
    let (wu, hu) = (w as u64, h as u64);
    if w == 0
        || h == 0
        || wu > limits.max_width as u64
        || hu > limits.max_height as u64
        || wu.saturating_mul(hu) > limits.max_pixels
    {
        return Err(bad(format!("image is too large ({w}×{h})")));
    }
    // Raw u16 + linear f32 + demosaiced 3×f32 + output u16 RGBA.
    if wu.saturating_mul(hu).saturating_mul(26) > limits.max_alloc {
        return Err(bad(format!("image is too large to develop ({w}×{h})")));
    }
    Ok(())
}

fn build_shifted_cfa(
    rows: usize,
    cols: usize,
    pattern: &[u8],
    top: usize,
    left: usize,
) -> EngineResult<Cfa> {
    if rows == 0 || cols == 0 || pattern.len() < rows * cols {
        return Err(bad("invalid CFA pattern"));
    }
    let mut shifted = Vec::with_capacity(rows * cols);
    for y in 0..rows {
        for x in 0..cols {
            shifted.push(pattern[((y + top) % rows) * cols + ((x + left) % cols)]);
        }
    }
    Cfa::from_pattern(rows, cols, &shifted)
}

/// Linearizes and develops directly with exact CFA pattern shifting.
fn develop_with_pattern(
    mut s: SensorRaw,
    pat_rows: usize,
    pat_cols: usize,
    pat: &[u8],
) -> EngineResult<DecodedImage> {
    let [top, left, bottom, right] = s.active;
    if !(top < bottom && left < right && bottom <= s.height && right <= s.width) {
        return Err(bad("invalid active sensor area"));
    }
    let (aw, ah) = (right - left, bottom - top);
    if s.samples.len() < s.width * s.height {
        return Err(bad("truncated sensor image"));
    }
    let cfa = build_shifted_cfa(pat_rows, pat_cols, pat, top, left)?;
    let mut data = vec![0f32; aw * ah];
    for y in 0..ah {
        let sy = top + y;
        let src_row = &s.samples[sy * s.width + left..][..aw];
        let dst_row = &mut data[y * aw..(y + 1) * aw];
        let py = (sy % pat_rows) * pat_cols;
        for x in 0..aw {
            let color = pat[py + ((left + x) % pat_cols)] as usize;
            let blk = s.black[color.min(2)];
            let range = (s.white - blk).max(1.0);
            dst_row[x] = ((src_row[x] as f32 - blk) / range).clamp(0.0, 1.0);
        }
    }
    let linear = Image {
        w: aw,
        h: ah,
        planes: 1,
        data,
    };
    let demosaiced = develop::demosaic(&linear, &cfa);
    let (cm, known) = lookup_color_matrix(&s.make, &s.model);
    if !known {
        let label = format!("{} {}", s.make, s.model).trim().to_string();
        if label.is_empty() {
            s.warnings.push(
                "No built-in camera profile found; neutral daylight calibration was used.".into(),
            );
        } else {
            s.warnings.push(format!(
                "No built-in camera profile for {label}; neutral daylight calibration was used."
            ));
        }
    }
    let render = Render::from_matrix(cm, s.as_shot_neutral, &mut s.warnings)?;
    let orientation = if (1..=8).contains(&s.orientation) {
        s.orientation
    } else {
        1
    };
    let (ow, oh, pixels) = develop::finish(&demosaiced, None, [0, 0, aw, ah], orientation, &render);
    Ok(DecodedImage {
        width: ow as u32,
        height: oh as u32,
        pixels: Pixels::U16(pixels),
        format: Format::Raw,
        icc_profile: engine_color::icc::profile_bytes(ColorSpace::AdobeRgb).ok(),
        exif: None,
        orientation,
        has_alpha: false,
        gray: false,
        palette: None,
        warnings: s.warnings,
    })
}

// ------------------------------------------------------------------ Canon CR2

fn decode_cr2(bytes: &[u8], limits: &DecodeLimits) -> EngineResult<DecodedImage> {
    let (t, first) = Tiff::new(bytes)?;
    let ifds = crate::dng::collect(&t, first);
    let main = ifds.first().ok_or_else(|| bad("CR2 has no IFDs"))?;

    // Canon CR2 places the full-resolution Lossless JPEG RAW strip in IFD 3
    // (or the IFD carrying tag 0xC640 CR2Slices / compression 6).
    let raw_ifd = ifds
        .iter()
        .find(|ifd| ifd.get(CR2_SLICES).is_some())
        .or_else(|| {
            ifds.iter()
                .skip(1)
                .filter(|ifd| {
                    ifd.get(273).is_some()
                        && ifd.get(279).is_some()
                        && matches!(ifd.get(259).and_then(|e| t.uint(e).ok()), Some(6 | 7 | 1))
                })
                .max_by_key(|ifd| ifd.get(279).and_then(|e| t.uint(e).ok()).unwrap_or(0))
        })
        .ok_or_else(|| bad("CR2 raw image IFD not found"))?;

    let offset = raw_ifd
        .get(273)
        .and_then(|e| t.uint(e).ok())
        .ok_or_else(|| bad("CR2 missing StripOffsets"))? as usize;
    let count = raw_ifd
        .get(279)
        .and_then(|e| t.uint(e).ok())
        .ok_or_else(|| bad("CR2 missing StripByteCounts"))? as usize;
    let strip = t.bytes(offset, count)?;

    // Decode the lossless JPEG bitstream.
    let max_samples = limits.max_pixels.min(usize::MAX as u64) as usize;
    let ljpg = ljpeg::decode(strip, max_samples)?;
    let total = ljpg.samples.len();

    let (width, height, samples) = if let Some(slices) =
        raw_ifd.get(CR2_SLICES).and_then(|e| t.uints(e).ok())
        && slices.len() >= 3
        && slices[1] > 0
        && slices[2] > 0
    {
        let n_slices = slices[0] as usize;
        let slice_w = slices[1] as usize;
        let last_w = slices[2] as usize;
        let w = n_slices
            .checked_mul(slice_w)
            .and_then(|v| v.checked_add(last_w))
            .ok_or_else(|| bad("CR2 slice width overflow"))?;
        if w == 0 || !total.is_multiple_of(w) {
            return Err(bad("CR2 slice geometry does not match decoded samples"));
        }
        let h = total / w;
        check_limits(w, h, limits)?;
        (
            w,
            h,
            unscramble_cr2_slices(&ljpg.samples, w, h, n_slices, slice_w, last_w)?,
        )
    } else {
        let w = ljpg.width * ljpg.components;
        let h = ljpg.height;
        check_limits(w, h, limits)?;
        (w, h, ljpg.samples)
    };

    let (pat_rows, pat_cols, pat) = read_cfa_pattern(&t, raw_ifd, main);
    let bits = ljpg.bits.clamp(8, 16);
    let black = read_black(&t, raw_ifd, main);
    let white = read_white(&t, raw_ifd, main, bits);
    let active = read_active_area(&t, raw_ifd, main, width, height);
    let (make, model) = read_camera_name(&t, main);
    let orientation = main.get(274).and_then(|e| t.uint(e).ok()).unwrap_or(1) as u8;
    let as_shot_neutral = read_as_shot_neutral(&t, raw_ifd, main);

    let sensor = SensorRaw {
        width,
        height,
        samples,
        active,
        black,
        white,
        as_shot_neutral,
        orientation,
        make,
        model,
        warnings: Vec::new(),
    };
    develop_with_pattern(sensor, pat_rows, pat_cols, &pat)
}

/// Unscrambles Canon CR2 vertical slices stored end-to-end in the LJPEG stream.
fn unscramble_cr2_slices(
    src: &[u16],
    width: usize,
    height: usize,
    n_slices: usize,
    slice_w: usize,
    last_w: usize,
) -> EngineResult<Vec<u16>> {
    let total = width
        .checked_mul(height)
        .ok_or_else(|| bad("CR2 dimensions overflow"))?;
    if src.len() < total {
        return Err(bad("truncated CR2 slices"));
    }
    let mut out = vec![0u16; total];
    let mut pos = 0usize;
    for s in 0..=n_slices {
        let sw = if s < n_slices { slice_w } else { last_w };
        let x0 = s * slice_w;
        for y in 0..height {
            let dst = y * width + x0;
            out[dst..dst + sw].copy_from_slice(&src[pos..pos + sw]);
            pos += sw;
        }
    }
    Ok(out)
}

// ------------------------------------------------------------------ Panasonic RW2

fn decode_rw2(bytes: &[u8], limits: &DecodeLimits) -> EngineResult<DecodedImage> {
    let (t, first) = Tiff::with_endian(bytes, true)?;
    let ifds = crate::dng::collect(&t, first);
    let main = ifds.first().ok_or_else(|| bad("RW2 has no IFDs"))?;
    let get_u = |tag: u16| main.get(tag).and_then(|e| t.uint(e).ok());

    let width = get_u(0x0002).or_else(|| get_u(256)).unwrap_or(0) as usize;
    let height = get_u(0x0003).or_else(|| get_u(257)).unwrap_or(0) as usize;
    check_limits(width, height, limits)?;

    let bits = get_u(0x0008)
        .or_else(|| get_u(258))
        .unwrap_or(12)
        .clamp(8, 16);
    let top = get_u(0x0004).unwrap_or(0) as usize;
    let left = get_u(0x0005).unwrap_or(0) as usize;
    let bottom = get_u(0x0006)
        .map(|v| v as usize)
        .filter(|&v| v > top && v <= height)
        .unwrap_or(height);
    let right = get_u(0x0007)
        .map(|v| v as usize)
        .filter(|&v| v > left && v <= width)
        .unwrap_or(width);

    let pat: [u8; 4] = match get_u(0x0009).unwrap_or(1) {
        2 => [1, 0, 2, 1], // GRBG
        3 => [1, 2, 0, 1], // GBRG
        4 => [2, 1, 1, 0], // BGGR
        _ => [0, 1, 1, 2], // RGGB
    };

    let raw_off = get_u(0x0118)
        .or_else(|| get_u(273))
        .ok_or_else(|| bad("RW2 missing raw data offset"))? as usize;
    let raw_len = get_u(279)
        .map(|v| v as usize)
        .unwrap_or_else(|| bytes.len().saturating_sub(raw_off));
    let raw_data = t.bytes(raw_off, raw_len)?;

    let samples = if raw_data.starts_with(&[0xFF, 0xD8]) {
        ljpeg::decode(raw_data, width * height)?.samples
    } else {
        unpack_raw_bytes(raw_data, width, height, bits, true)?
    };

    let blk_r = get_u(0x001C).unwrap_or(0) as f32;
    let blk_g = get_u(0x001D).unwrap_or(0) as f32;
    let blk_b = get_u(0x001E).unwrap_or(0) as f32;
    let black = [blk_r, blk_g, blk_b];
    let white = ((1u64 << bits) - 1) as f32;

    let as_shot_neutral = match (get_u(0x0024), get_u(0x0025), get_u(0x0026)) {
        (Some(r), Some(g), Some(b)) if r > 0 && g > 0 && b > 0 => {
            Some([g as f64 / r as f64, 1.0, g as f64 / b as f64])
        }
        _ => read_as_shot_neutral(&t, main, main),
    };

    let (make, model) = read_camera_name(&t, main);
    let orientation = get_u(274).unwrap_or(1) as u8;
    let sensor = SensorRaw {
        width,
        height,
        samples,
        active: [top, left, bottom, right],
        black,
        white,
        as_shot_neutral,
        orientation,
        make: if make.is_empty() {
            "Panasonic".into()
        } else {
            make
        },
        model,
        warnings: Vec::new(),
    };
    develop_with_pattern(sensor, 2, 2, &pat)
}

// ------------------------------------------------------------------ Fujifilm RAF

fn decode_raf(bytes: &[u8], limits: &DecodeLimits) -> EngineResult<DecodedImage> {
    let be_u32 = |o: usize| -> EngineResult<usize> {
        let s = bytes
            .get(o..o + 4)
            .ok_or_else(|| bad("truncated RAF header"))?;
        Ok(u32::from_be_bytes([s[0], s[1], s[2], s[3]]) as usize)
    };
    let be_u16 = |slice: &[u8], o: usize| -> EngineResult<u16> {
        let s = slice
            .get(o..o + 2)
            .ok_or_else(|| bad("truncated RAF tag"))?;
        Ok(u16::from_be_bytes([s[0], s[1]]))
    };

    let model_raw = bytes.get(28..60).unwrap_or(&[]);
    let model_end = model_raw
        .iter()
        .position(|&b| b == 0)
        .unwrap_or(model_raw.len());
    let model = std::str::from_utf8(&model_raw[..model_end])
        .unwrap_or("")
        .trim()
        .to_string();

    let meta_off = be_u32(92)?;
    let meta_len = be_u32(96)?;
    let cfa_off = be_u32(100)?;
    let cfa_len = be_u32(104)?;

    let mut width = 0usize;
    let mut height = 0usize;
    let mut top = 0usize;
    let mut left = 0usize;
    let mut crop_w = 0usize;
    let mut crop_h = 0usize;
    let mut pat_rows = 2usize;
    let mut pat_cols = 2usize;
    let mut pat: Vec<u8> = vec![0, 1, 1, 2];
    let mut as_shot_neutral: Option<[f64; 3]> = None;

    if meta_len >= 4
        && let Some(meta) = bytes.get(meta_off..meta_off.saturating_add(meta_len))
    {
        let count = u32::from_be_bytes([meta[0], meta[1], meta[2], meta[3]]) as usize;
        let mut p = 4usize;
        for _ in 0..count.min(4096) {
            if p + 4 > meta.len() {
                break;
            }
            let tag = be_u16(meta, p)?;
            let len = be_u16(meta, p + 2)? as usize;
            p += 4;
            let Some(val) = meta.get(p..p + len) else {
                break;
            };
            p += len;
            match tag {
                0x0100 if len >= 4 => {
                    height = be_u16(val, 0)? as usize;
                    width = be_u16(val, 2)? as usize;
                }
                0x0110 if len >= 4 => {
                    top = be_u16(val, 0)? as usize;
                    left = be_u16(val, 2)? as usize;
                }
                0x0111 if len >= 4 => {
                    crop_h = be_u16(val, 0)? as usize;
                    crop_w = be_u16(val, 2)? as usize;
                }
                0x0131 if len >= 36 => {
                    // Fujifilm 6×6 X-Trans CFA pattern (0=R, 1=G, 2=B).
                    if val[..36].iter().all(|&c| c < 3) {
                        pat_rows = 6;
                        pat_cols = 6;
                        pat = val[..36].to_vec();
                    }
                }
                0x2FF0 if len >= 6 => {
                    let g = be_u16(val, 0)? as f64;
                    let r = be_u16(val, 2)? as f64;
                    let b = be_u16(val, 4)? as f64;
                    if g > 0.0 && r > 0.0 && b > 0.0 {
                        as_shot_neutral = Some([g / r, 1.0, g / b]);
                    }
                }
                _ => {}
            }
        }
    }

    let cfa_block = bytes
        .get(cfa_off..cfa_off.saturating_add(cfa_len))
        .ok_or_else(|| bad("truncated RAF CFA section"))?;

    let mut bits = 14u32;
    let mut black = [0.0f32; 3];
    let raw_slice: &[u8];
    let mut raw_le = true;

    // Newer Fujifilm RAF embeds a TIFF container inside the CFA section.
    if cfa_block.starts_with(b"II*\0") || cfa_block.starts_with(b"MM\0*") {
        let (t, first) = Tiff::new(cfa_block)?;
        raw_le = t.le;
        let ifds = crate::dng::collect(&t, first);
        let mut strip_off = None;
        let mut strip_len = None;
        for ifd in &ifds {
            if let Some(v) = ifd.get(0xF001).and_then(|e| t.uint(e).ok()) {
                width = v as usize;
            }
            if let Some(v) = ifd.get(0xF002).and_then(|e| t.uint(e).ok()) {
                height = v as usize;
            }
            if let Some(v) = ifd.get(0xF003).and_then(|e| t.uint(e).ok()) {
                bits = v.clamp(8, 16);
            }
            if let Some(v) = ifd.get(0xF007).and_then(|e| t.uint(e).ok()) {
                strip_off = Some(v as usize);
            }
            if let Some(v) = ifd.get(0xF008).and_then(|e| t.uint(e).ok()) {
                strip_len = Some(v as usize);
            }
            if let Some(bl) = ifd.get(0xF00A).and_then(|e| t.uints(e).ok())
                && !bl.is_empty()
            {
                let avg = bl.iter().map(|&v| v as f32).sum::<f32>() / bl.len() as f32;
                black = [avg; 3];
            }
            if let Some(wb) = ifd.get(0xF00E).and_then(|e| t.uints(e).ok())
                && wb.len() >= 3
                && wb[0] > 0
                && wb[1] > 0
                && wb[2] > 0
            {
                as_shot_neutral = Some([
                    wb[0] as f64 / wb[1] as f64,
                    1.0,
                    wb[0] as f64 / wb[2] as f64,
                ]);
            }
        }
        let off = strip_off.ok_or_else(|| bad("RAF TIFF section missing strip offset"))?;
        let len = strip_len.unwrap_or_else(|| cfa_block.len().saturating_sub(off));
        raw_slice = cfa_block
            .get(off..off.saturating_add(len))
            .ok_or_else(|| bad("truncated RAF strip"))?;
    } else {
        raw_slice = cfa_block;
        // Infer bit depth from payload size for bare RAF blocks.
        if width > 0 && height > 0 {
            let px = width * height;
            if raw_slice.len() >= px * 2 {
                bits = 16;
                raw_le = true;
            } else if raw_slice.len() >= (px * 14).div_ceil(8) {
                bits = 14;
            } else {
                bits = 12;
            }
        }
    }

    check_limits(width, height, limits)?;
    let samples = unpack_raw_bytes(raw_slice, width, height, bits, raw_le)?;
    let bottom = if crop_h > 0 && top + crop_h <= height {
        top + crop_h
    } else {
        height
    };
    let right = if crop_w > 0 && left + crop_w <= width {
        left + crop_w
    } else {
        width
    };
    let white = ((1u64 << bits) - 1) as f32;
    let sensor = SensorRaw {
        width,
        height,
        samples,
        active: [top, left, bottom, right],
        black,
        white,
        as_shot_neutral,
        orientation: 1,
        make: "FUJIFILM".into(),
        model,
        warnings: Vec::new(),
    };
    develop_with_pattern(sensor, pat_rows, pat_cols, &pat)
}

// ------------------------------------------------ TIFF-based RAWs (NEF/ARW/ORF/PEF/SRW)

fn decode_tiff_raw(
    bytes: &[u8],
    forced_le: Option<bool>,
    label: &str,
    limits: &DecodeLimits,
) -> EngineResult<DecodedImage> {
    let (t, first) = match forced_le {
        Some(le) => Tiff::with_endian(bytes, le)?,
        None => Tiff::new(bytes)?,
    };
    let ifds = crate::dng::collect(&t, first);
    let main = ifds
        .first()
        .ok_or_else(|| bad(format!("{label}: no IFDs")))?;
    if main.get(DNG_VERSION).is_some() {
        return crate::dng::decode(bytes, limits);
    }

    let raw_ifd = select_raw_ifd(&t, &ifds)
        .ok_or_else(|| bad(format!("{label}: no raw sensor image found")))?;
    let uint = |ifd: &Ifd, tag: u16| ifd.get(tag).and_then(|e| t.uint(e).ok());

    let width = uint(raw_ifd, 256).ok_or_else(|| bad("missing ImageWidth"))? as usize;
    let height = uint(raw_ifd, 257).ok_or_else(|| bad("missing ImageLength"))? as usize;
    check_limits(width, height, limits)?;

    let bits = raw_ifd
        .get(258)
        .and_then(|e| t.uints(e).ok())
        .and_then(|v| v.first().copied())
        .unwrap_or(14)
        .clamp(8, 16);
    let compression = uint(raw_ifd, 259).unwrap_or(1);
    let (make, model) = read_camera_name(&t, main);

    let (samples, effective_bits) = match compression {
        1 => {
            let raw = dng_raw::read(&t, raw_ifd, width * height)?;
            match raw.samples {
                dng_raw::Samples::U16(v) => (v, bits),
                dng_raw::Samples::F32(v) => {
                    let u: Vec<u16> = v
                        .into_iter()
                        .map(|x| (x.clamp(0.0, 1.0) * 65535.0).round() as u16)
                        .collect();
                    (u, 16)
                }
            }
        }
        6 | 7 | 65535 => decode_ljpeg_strips(&t, raw_ifd, width, height)?,
        8 => {
            let raw = dng_raw::read(&t, raw_ifd, width * height)?;
            match raw.samples {
                dng_raw::Samples::U16(v) => (v, bits),
                dng_raw::Samples::F32(_) => return Err(bad("unexpected float RAW samples")),
            }
        }
        32767 => {
            // Sony ARW2 (8-bit-per-pixel 16-sample delta blocks) or uncompressed ARW.
            let offsets = raw_ifd
                .get(273)
                .and_then(|e| t.uints(e).ok())
                .ok_or_else(|| bad("ARW missing StripOffsets"))?;
            let counts = raw_ifd
                .get(279)
                .and_then(|e| t.uints(e).ok())
                .ok_or_else(|| bad("ARW missing StripByteCounts"))?;
            let mut joined = Vec::new();
            for (&o, &c) in offsets.iter().zip(&counts) {
                joined.extend_from_slice(t.bytes(o as usize, c as usize)?);
            }
            if bits == 8 && joined.len() >= width * height {
                let curve = raw_ifd
                    .get(SONY_TONE_CURVE)
                    .or_else(|| main.get(SONY_TONE_CURVE))
                    .and_then(|e| t.uints(e).ok());
                let decoded = decode_sony_arw2(&joined, width, height, curve.as_deref())?;
                let eff_bits = if curve.is_some() { 14 } else { 11 };
                (decoded, eff_bits)
            } else if joined.len() >= (width * height * bits as usize).div_ceil(8) {
                (unpack_raw_bytes(&joined, width, height, bits, t.le)?, bits)
            } else {
                return Err(bad(
                    "this Sony ARW compression variant is not supported; convert to DNG to open it",
                ));
            }
        }
        34713 => {
            return Err(bad(
                "Nikon NEF proprietary Huffman compression (34713) is not supported; use uncompressed NEF or convert to DNG",
            ));
        }
        c => {
            return Err(bad(format!(
                "proprietary RAW compression {c} is not supported; convert the file to DNG to open it"
            )));
        }
    };

    let (pat_rows, pat_cols, pat) = read_cfa_pattern(&t, raw_ifd, main);
    let black = read_black(&t, raw_ifd, main);
    let white = read_white(&t, raw_ifd, main, effective_bits);
    let active = read_active_area(&t, raw_ifd, main, width, height);
    let as_shot_neutral = read_as_shot_neutral(&t, raw_ifd, main);
    let orientation = main.get(274).and_then(|e| t.uint(e).ok()).unwrap_or(1) as u8;

    let sensor = SensorRaw {
        width,
        height,
        samples,
        active,
        black,
        white,
        as_shot_neutral,
        orientation,
        make,
        model,
        warnings: Vec::new(),
    };
    develop_with_pattern(sensor, pat_rows, pat_cols, &pat)
}

fn select_raw_ifd<'a>(t: &Tiff, ifds: &'a [Ifd]) -> Option<&'a Ifd> {
    let get = |ifd: &Ifd, tag: u16| ifd.get(tag).and_then(|e| t.uint(e).ok());
    let is_raw_ifd = |ifd: &Ifd| {
        matches!(get(ifd, 262), Some(32803 | 34892))
            || matches!(
                get(ifd, 259),
                Some(32767 | 32769 | 32770 | 34713 | 65000 | 65535)
            )
    };
    ifds.iter()
        .filter(|ifd| get(ifd, 254).unwrap_or(0) == 0 && is_raw_ifd(ifd))
        .max_by_key(|ifd| get(ifd, 256).unwrap_or(0) as u64 * get(ifd, 257).unwrap_or(0) as u64)
        .or_else(|| {
            ifds.iter().filter(|ifd| is_raw_ifd(ifd)).max_by_key(|ifd| {
                get(ifd, 256).unwrap_or(0) as u64 * get(ifd, 257).unwrap_or(0) as u64
            })
        })
        .or_else(|| {
            // Olympus ORF often omits Photometric 32803 on IFD 0 and uses raw uncompressed strips.
            ifds.iter()
                .filter(|ifd| {
                    get(ifd, 273).is_some()
                        && get(ifd, 279).is_some()
                        && get(ifd, 277).unwrap_or(1) == 1
                })
                .max_by_key(|ifd| {
                    get(ifd, 256).unwrap_or(0) as u64 * get(ifd, 257).unwrap_or(0) as u64
                })
        })
}

fn decode_ljpeg_strips(
    t: &Tiff,
    ifd: &Ifd,
    width: usize,
    height: usize,
) -> EngineResult<(Vec<u16>, u32)> {
    let offsets = ifd
        .get(273)
        .and_then(|e| t.uints(e).ok())
        .ok_or_else(|| bad("missing StripOffsets"))?;
    let counts = ifd
        .get(279)
        .and_then(|e| t.uints(e).ok())
        .ok_or_else(|| bad("missing StripByteCounts"))?;
    let total = width * height;
    if offsets.len() == 1 && counts.len() == 1 {
        let data = t.bytes(offsets[0] as usize, counts[0] as usize)?;
        let dec = ljpeg::decode(data, total)?;
        if dec.samples.len() < total {
            return Err(bad("lossless JPEG raw strip is too short"));
        }
        return Ok((dec.samples[..total].to_vec(), dec.bits.clamp(8, 16)));
    }
    let mut out = Vec::with_capacity(total);
    let mut bits = 14u32;
    for (&o, &c) in offsets.iter().zip(&counts) {
        let data = t.bytes(o as usize, c as usize)?;
        let dec = ljpeg::decode(data, total.saturating_sub(out.len()).max(width))?;
        bits = dec.bits.clamp(8, 16);
        out.extend_from_slice(&dec.samples);
    }
    if out.len() < total {
        return Err(bad("lossless JPEG raw strips are incomplete"));
    }
    out.truncate(total);
    Ok((out, bits))
}

/// Decodes Sony ARW2 11-bit lossy delta blocks (16 pixels per 16-byte block).
///
/// Each 16-byte block stores 4 little-endian `u32` words holding:
/// - bits 0..11: `max` (11-bit)
/// - bits 11..22: `min` (11-bit)
/// - bits 22..26: `imax` (index 0..15 of maximum sample)
/// - bits 26..30: `imin` (index 0..15 of minimum sample)
/// - remaining 14 × 7-bit deltas for the other 14 samples in block order,
///   scaled by `sh` = smallest shift in `0..=4` such that `((max - min) >> sh) < 128`.
fn decode_sony_arw2(
    data: &[u8],
    width: usize,
    height: usize,
    curve: Option<&[u32]>,
) -> EngineResult<Vec<u16>> {
    if !width.is_multiple_of(16) || data.len() < width * height {
        return Err(bad("invalid Sony ARW2 block geometry"));
    }
    let lut = build_sony_curve(curve);
    let mut out = vec![0u16; width * height];
    for y in 0..height {
        let row_bytes = &data[y * width..(y + 1) * width];
        let row_out = &mut out[y * width..(y + 1) * width];
        for blk in 0..(width / 16) {
            let b = &row_bytes[blk * 16..(blk + 1) * 16];
            let mut bits = u128::from_le_bytes([
                b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7], b[8], b[9], b[10], b[11], b[12],
                b[13], b[14], b[15],
            ]);
            let max = (bits & 0x7FF) as u32;
            bits >>= 11;
            let min = (bits & 0x7FF) as u32;
            bits >>= 11;
            let imax = (bits & 0xF) as usize;
            bits >>= 4;
            let imin = (bits & 0xF) as usize;
            bits >>= 4;
            let diff = max.saturating_sub(min);
            let mut sh = 0u32;
            while sh < 4 && (diff >> sh) >= 128 {
                sh += 1;
            }
            for i in 0..16 {
                let raw11 = if i == imax {
                    max
                } else if i == imin {
                    min
                } else {
                    let delta = (bits & 0x7F) as u32;
                    bits >>= 7;
                    (min + (delta << sh)).min(2047)
                };
                row_out[blk * 16 + i] = lut[raw11 as usize];
            }
        }
    }
    Ok(out)
}

/// Maps 11-bit Sony ARW2 values (0..2047) through the 4-knee Sony tone curve
/// when present, or identity when absent.
fn build_sony_curve(curve: Option<&[u32]>) -> [u16; 2048] {
    let mut lut = [0u16; 2048];
    let Some(c) = curve.filter(|c| c.len() >= 4) else {
        for (i, v) in lut.iter_mut().enumerate() {
            *v = i as u16;
        }
        return lut;
    };
    let knees = [
        0usize,
        c[0] as usize,
        c[1] as usize,
        c[2] as usize,
        c[3] as usize,
        2048,
    ];
    let mut val = 0u32;
    for seg in 0..5 {
        let start = knees[seg].min(2048);
        let end = knees[seg + 1].min(2048);
        let step = 1u32 << seg;
        for slot in lut.iter_mut().take(end).skip(start) {
            *slot = val.min(16383) as u16;
            val += step;
        }
    }
    lut
}

fn unpack_raw_bytes(
    data: &[u8],
    width: usize,
    height: usize,
    bits: u32,
    le: bool,
) -> EngineResult<Vec<u16>> {
    match dng_raw::unpack(data, width, height, bits, false, le)? {
        Block::U16(v) => Ok(v),
        Block::F32(_) => Err(bad("unexpected float samples")),
    }
}

// ------------------------------------------------------------------ Tag helpers

fn read_camera_name(t: &Tiff, main: &Ifd) -> (String, String) {
    let make = main.get(271).and_then(|e| t.ascii(e)).unwrap_or_default();
    let model = main.get(272).and_then(|e| t.ascii(e)).unwrap_or_default();
    (make, model)
}

fn read_cfa_pattern(t: &Tiff, raw: &Ifd, main: &Ifd) -> (usize, usize, Vec<u8>) {
    let get_dims = |ifd: &Ifd| ifd.get(33421).and_then(|e| t.uints(e).ok());
    let get_pat = |ifd: &Ifd| ifd.get(33422).and_then(|e| t.raw(e).ok());
    if let (Some(dims), Some(pat)) = (
        get_dims(raw).or_else(|| get_dims(main)),
        get_pat(raw).or_else(|| get_pat(main)),
    ) && dims.len() >= 2
    {
        let (r, c) = (dims[0] as usize, dims[1] as usize);
        if (1..=16).contains(&r)
            && (1..=16).contains(&c)
            && pat.len() >= r * c
            && pat[..r * c].iter().all(|&v| v < 3)
        {
            return (r, c, pat[..r * c].to_vec());
        }
    }
    (2, 2, vec![0, 1, 1, 2])
}

fn read_black(t: &Tiff, raw: &Ifd, main: &Ifd) -> [f32; 3] {
    let v = raw
        .get(50714)
        .or_else(|| main.get(50714))
        .and_then(|e| t.reals(e).ok());
    match v {
        Some(b) if b.len() >= 4 => [b[0] as f32, ((b[1] + b[2]) * 0.5) as f32, b[3] as f32],
        Some(b) if b.len() == 3 => [b[0] as f32, b[1] as f32, b[2] as f32],
        Some(b) if !b.is_empty() => [b[0] as f32; 3],
        _ => [0.0; 3],
    }
}

fn read_white(t: &Tiff, raw: &Ifd, main: &Ifd, bits: u32) -> f32 {
    raw.get(50717)
        .or_else(|| main.get(50717))
        .and_then(|e| t.reals(e).ok())
        .and_then(|v| v.first().copied())
        .filter(|&w| w.is_finite() && w > 0.0)
        .map(|w| w as f32)
        .unwrap_or_else(|| ((1u64 << bits) - 1) as f32)
}

fn read_active_area(t: &Tiff, raw: &Ifd, main: &Ifd, w: usize, h: usize) -> [usize; 4] {
    if let Some(a) = raw
        .get(50829)
        .or_else(|| main.get(50829))
        .and_then(|e| t.uints(e).ok())
        && a.len() >= 4
    {
        let (top, left, bottom, right) =
            (a[0] as usize, a[1] as usize, a[2] as usize, a[3] as usize);
        if top < bottom && left < right && bottom <= h && right <= w {
            return [top, left, bottom, right];
        }
    }
    [0, 0, h, w]
}

fn read_as_shot_neutral(t: &Tiff, raw: &Ifd, main: &Ifd) -> Option<[f64; 3]> {
    let v = raw
        .get(50728)
        .or_else(|| main.get(50728))
        .and_then(|e| t.reals(e).ok())?;
    if v.len() >= 3 && v[..3].iter().all(|x| *x > 0.0 && x.is_finite()) {
        Some([v[0], v[1], v[2]])
    } else {
        None
    }
}

// -------------------------------------------------- Camera D65 Color Matrices

/// Standard D65 XYZ → Camera matrices (`ColorMatrix2 * 10000`, Adobe DNG / dcraw).
const CAMERA_MATRICES: &[(&str, &str, [i32; 9])] = &[
    // Canon
    (
        "canon",
        "eos 5d mark iv",
        [6446, -366, -864, -4436, 12204, 2513, -952, 2496, 6348],
    ),
    (
        "canon",
        "eos 5d mark iii",
        [6722, -635, -963, -4287, 12460, 2028, -908, 2162, 5668],
    ),
    (
        "canon",
        "eos 6d",
        [7034, -804, -1014, -4420, 12564, 2058, -851, 1994, 5758],
    ),
    (
        "canon",
        "eos r",
        [6446, -366, -864, -4436, 12204, 2513, -952, 2496, 6348],
    ),
    (
        "canon",
        "eos 80d",
        [7457, -671, -937, -4849, 12495, 2643, -1213, 2354, 5492],
    ),
    (
        "canon",
        "eos 7d",
        [6844, -996, -856, -3876, 11761, 2396, -593, 1772, 6198],
    ),
    (
        "canon",
        "",
        [6722, -635, -963, -4287, 12460, 2028, -908, 2162, 5668],
    ),
    // Nikon
    (
        "nikon",
        "d850",
        [6728, -1104, -679, -4550, 12548, 2234, -895, 1923, 6235],
    ),
    (
        "nikon",
        "d750",
        [7417, -1422, -737, -4599, 12476, 2380, -836, 1898, 6347],
    ),
    (
        "nikon",
        "z 6",
        [7267, -1425, -756, -4556, 12432, 2381, -839, 1824, 6226],
    ),
    (
        "nikon",
        "z 7",
        [6728, -1104, -679, -4550, 12548, 2234, -895, 1923, 6235],
    ),
    (
        "nikon",
        "d500",
        [6988, -1384, -714, -5631, 13410, 2447, -1485, 2204, 7318],
    ),
    (
        "nikon",
        "",
        [7267, -1425, -756, -4556, 12432, 2381, -839, 1824, 6226],
    ),
    // Sony
    (
        "sony",
        "ilce-7m3",
        [6756, -1877, -540, -5321, 13175, 2356, -1209, 2145, 6501],
    ),
    (
        "sony",
        "ilce-7m4",
        [6896, -1875, -523, -5142, 12961, 2401, -1149, 2088, 6391],
    ),
    (
        "sony",
        "ilce-7rm3",
        [6640, -1847, -503, -5238, 13010, 2474, -993, 1673, 6527],
    ),
    (
        "sony",
        "ilce-6400",
        [6602, -1629, -564, -5007, 12937, 2299, -1167, 2033, 6267],
    ),
    (
        "sony",
        "ilce-6000",
        [5991, -1456, -455, -4764, 12135, 2980, -707, 1425, 6701],
    ),
    (
        "sony",
        "",
        [6756, -1877, -540, -5321, 13175, 2356, -1209, 2145, 6501],
    ),
    // Fujifilm
    (
        "fujifilm",
        "x-t4",
        [11434, -4948, -1210, -3746, 12042, 1903, -666, 1479, 5235],
    ),
    (
        "fujifilm",
        "x-t3",
        [11434, -4948, -1210, -3746, 12042, 1903, -666, 1479, 5235],
    ),
    (
        "fujifilm",
        "x-t2",
        [11434, -4948, -1210, -3746, 12042, 1903, -666, 1479, 5235],
    ),
    (
        "fujifilm",
        "x100",
        [11434, -4948, -1210, -3746, 12042, 1903, -666, 1479, 5235],
    ),
    (
        "fujifilm",
        "",
        [11434, -4948, -1210, -3746, 12042, 1903, -666, 1479, 5235],
    ),
    // Olympus / OM System
    (
        "olympus",
        "e-m1",
        [7687, -1984, -606, -4327, 11928, 2721, -702, 1454, 6342],
    ),
    (
        "olympus",
        "e-m5",
        [8380, -2630, -639, -2887, 10725, 2496, -627, 1427, 5438],
    ),
    (
        "olympus",
        "",
        [7687, -1984, -606, -4327, 11928, 2721, -702, 1454, 6342],
    ),
    (
        "om digital",
        "",
        [7687, -1984, -606, -4327, 11928, 2721, -702, 1454, 6342],
    ),
    // Pentax / Ricoh
    (
        "pentax",
        "k-1",
        [7111, -1482, -771, -4362, 12361, 2231, -671, 1511, 5672],
    ),
    (
        "pentax",
        "",
        [7111, -1482, -771, -4362, 12361, 2231, -671, 1511, 5672],
    ),
    (
        "ricoh",
        "",
        [7111, -1482, -771, -4362, 12361, 2231, -671, 1511, 5672],
    ),
    // Panasonic
    (
        "panasonic",
        "dc-gh5",
        [6777, -1999, -595, -4055, 11883, 2450, -781, 1790, 5624],
    ),
    (
        "panasonic",
        "dc-s1",
        [7174, -2061, -609, -4607, 12553, 2289, -878, 1759, 6168],
    ),
    (
        "panasonic",
        "",
        [6777, -1999, -595, -4055, 11883, 2450, -781, 1790, 5624],
    ),
    // Samsung
    (
        "samsung",
        "",
        [7210, -1924, -622, -4079, 12071, 2248, -812, 1894, 5710],
    ),
];

fn lookup_color_matrix(make: &str, model: &str) -> ([[f64; 3]; 3], bool) {
    let mk = make.to_ascii_lowercase();
    let md = model.to_ascii_lowercase();
    let to_mat = |v: [i32; 9]| {
        [
            [
                v[0] as f64 / 10000.0,
                v[1] as f64 / 10000.0,
                v[2] as f64 / 10000.0,
            ],
            [
                v[3] as f64 / 10000.0,
                v[4] as f64 / 10000.0,
                v[5] as f64 / 10000.0,
            ],
            [
                v[6] as f64 / 10000.0,
                v[7] as f64 / 10000.0,
                v[8] as f64 / 10000.0,
            ],
        ]
    };
    // Exact make + model substring match first.
    for &(cmk, cmd, m) in CAMERA_MATRICES {
        if !cmd.is_empty() && (mk.contains(cmk) || md.contains(cmk)) && md.contains(cmd) {
            return (to_mat(m), true);
        }
    }
    // Make-level fallback.
    for &(cmk, cmd, m) in CAMERA_MATRICES {
        if cmd.is_empty() && (mk.contains(cmk) || md.contains(cmk)) {
            return (to_mat(m), true);
        }
    }
    // Neutral sRGB D65 XYZ → RGB matrix fallback.
    let srgb_inv = adapt::invert(&ColorSpace::Srgb.primaries().to_xyz).unwrap_or(adapt::IDENTITY);
    (srgb_inv, false)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Encodes a single-component lossless JPEG (SOF3, predictor 1) using a
    /// trivial fixed 4-bit Huffman table (categories 0..16).
    fn encode_ljpeg(samples: &[u16], width: usize, height: usize, bits: u8) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(&[0xFF, 0xD8]); // SOI
        // SOF3: precision, height, width, 1 component (id=1, HV=0x11, Tq=0)
        out.extend_from_slice(&[0xFF, 0xC3, 0x00, 0x0B, bits]);
        out.extend_from_slice(&(height as u16).to_be_bytes());
        out.extend_from_slice(&(width as u16).to_be_bytes());
        out.extend_from_slice(&[1, 1, 0x11, 0]);
        // DHT: table 0, 16 symbols all 4 bits long (values 0..16), plus 1 5-bit symbol (16)
        // Wait: 16 symbols of length 4 uses all 16 codes (0000..1111); to also have
        // category 16 we use 15 4-bit codes (0..14) + 2 5-bit codes (15, 16).
        let mut counts = [0u8; 16];
        counts[3] = 15; // 4-bit: 0..15 -> 0000..1110
        counts[4] = 2; // 5-bit: 15 -> 11110, 16 -> 11111
        out.extend_from_slice(&[0xFF, 0xC4, 0x00, 36, 0x00]);
        out.extend_from_slice(&counts);
        for s in 0..=16u8 {
            out.push(s);
        }
        // SOS: 1 component (id=1, td=0), predictor 1, Se=0, Pt=0
        out.extend_from_slice(&[0xFF, 0xDA, 0x00, 0x08, 1, 1, 0x00, 1, 0, 0]);

        let mut bitbuf = 0u64;
        let mut bitlen = 0u32;
        let emit = |bitbuf: &mut u64, bitlen: &mut u32, val: u32, n: u32, dst: &mut Vec<u8>| {
            if n == 0 {
                return;
            }
            *bitbuf = (*bitbuf << n) | (val as u64 & ((1u64 << n) - 1));
            *bitlen += n;
            while *bitlen >= 8 {
                *bitlen -= 8;
                let byte = ((*bitbuf >> *bitlen) & 0xFF) as u8;
                dst.push(byte);
                if byte == 0xFF {
                    dst.push(0x00);
                }
            }
        };
        let half = 1i32 << (bits - 1);
        for y in 0..height {
            for x in 0..width {
                let cur = samples[y * width + x] as i32;
                let pred = if x == 0 && y == 0 {
                    half
                } else if x == 0 {
                    samples[(y - 1) * width] as i32
                } else {
                    samples[y * width + x - 1] as i32
                };
                let diff = cur - pred;
                let (cat, code) = if diff == 0 {
                    (0u32, 0u32)
                } else {
                    let abs = diff.unsigned_abs();
                    let s = 32 - abs.leading_zeros();
                    let bits_val = if diff > 0 {
                        abs
                    } else {
                        ((1u32 << s) - 1) - abs
                    };
                    (s, bits_val)
                };
                if cat < 15 {
                    emit(&mut bitbuf, &mut bitlen, cat, 4, &mut out);
                } else if cat == 15 {
                    emit(&mut bitbuf, &mut bitlen, 0b11110, 5, &mut out);
                } else {
                    emit(&mut bitbuf, &mut bitlen, 0b11111, 5, &mut out);
                }
                if cat < 16 {
                    emit(&mut bitbuf, &mut bitlen, code, cat, &mut out);
                }
            }
        }
        if bitlen > 0 {
            let pad = 8 - bitlen;
            emit(&mut bitbuf, &mut bitlen, (1u32 << pad) - 1, pad, &mut out);
        }
        out.extend_from_slice(&[0xFF, 0xD9]); // EOI
        out
    }

    fn build_tiff_bytes(
        magic: [u8; 4],
        extra_hdr: &[u8],
        ifds: Vec<Vec<(u16, u16, Vec<u8>)>>,
    ) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(&magic);
        out.extend_from_slice(&0u32.to_le_bytes()); // IFD0 offset placeholder
        out.extend_from_slice(extra_hdr);

        let mut next_offset_pos = 4usize;
        for mut entries in ifds {
            entries.sort_by_key(|e| e.0);
            let ifd_pos = out.len() as u32;
            out[next_offset_pos..next_offset_pos + 4].copy_from_slice(&ifd_pos.to_le_bytes());
            out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
            let mut deferred: Vec<(usize, Vec<u8>)> = Vec::new();
            for (tag, typ, data) in entries {
                let elem = match typ {
                    1 | 2 | 7 => 1,
                    3 => 2,
                    4 => 4,
                    5 | 10 => 8,
                    _ => 1,
                };
                let count = (data.len() / elem) as u32;
                out.extend_from_slice(&tag.to_le_bytes());
                out.extend_from_slice(&typ.to_le_bytes());
                out.extend_from_slice(&count.to_le_bytes());
                if data.len() <= 4 {
                    let mut pad = [0u8; 4];
                    pad[..data.len()].copy_from_slice(&data);
                    out.extend_from_slice(&pad);
                } else {
                    deferred.push((out.len(), data));
                    out.extend_from_slice(&0u32.to_le_bytes());
                }
            }
            next_offset_pos = out.len();
            out.extend_from_slice(&0u32.to_le_bytes()); // next IFD placeholder
            for (pos, data) in deferred {
                let off = out.len() as u32;
                out[pos..pos + 4].copy_from_slice(&off.to_le_bytes());
                out.extend_from_slice(&data);
                if data.len() % 2 == 1 {
                    out.push(0);
                }
            }
        }
        out
    }

    fn u16_le(vals: &[u16]) -> Vec<u8> {
        vals.iter().flat_map(|v| v.to_le_bytes()).collect()
    }

    fn u32_le(vals: &[u32]) -> Vec<u8> {
        vals.iter().flat_map(|v| v.to_le_bytes()).collect()
    }

    #[test]
    fn decodes_canon_cr2_with_slices() {
        let (w, h) = (24usize, 12usize);
        // Distinct red/green/blue Bayer pattern so slice scrambling would clearly corrupt it.
        let mut orig = vec![0u16; w * h];
        for y in 0..h {
            for x in 0..w {
                let v = match (y & 1, x & 1) {
                    (0, 0) => 1500 + (x as u16) * 200, // R gradient across slices
                    (1, 1) => 3000,
                    _ => 4000,
                };
                orig[y * w + x] = v;
            }
        }
        // Pack into CR2 slices: 2 slices of width 8 + 1 last slice of width 8.
        let (n_slices, sw, lw) = (2usize, 8usize, 8usize);
        let mut sliced = Vec::with_capacity(w * h);
        for s in 0..=n_slices {
            let cur_w = if s < n_slices { sw } else { lw };
            let x0 = s * sw;
            for y in 0..h {
                sliced.extend_from_slice(&orig[y * w + x0..y * w + x0 + cur_w]);
            }
        }
        let ljpg = encode_ljpeg(&sliced, w, h, 14);
        let strip_off = 16u32;
        let mut extra = vec![b'C', b'R', 2, 0, 0, 0, 0, 0];
        extra.extend_from_slice(&ljpg);
        let cr2 = build_tiff_bytes(
            *b"II*\0",
            &extra,
            vec![
                vec![
                    (271, 2, b"Canon\0".to_vec()),
                    (272, 2, b"Canon EOS 5D Mark IV\0".to_vec()),
                    (274, 3, u16_le(&[1])),
                ],
                vec![
                    (256, 4, u32_le(&[w as u32])),
                    (257, 4, u32_le(&[h as u32])),
                    (259, 3, u16_le(&[6])),
                    (273, 4, u32_le(&[strip_off])),
                    (279, 4, u32_le(&[ljpg.len() as u32])),
                    (
                        CR2_SLICES,
                        3,
                        u16_le(&[n_slices as u16, sw as u16, lw as u16]),
                    ),
                ],
            ],
        );
        assert_eq!(crate::sniff(&cr2), Format::Raw);
        let img = crate::decode(&cr2, &DecodeLimits::default()).expect("decode cr2");
        assert_eq!(
            (img.width, img.height, img.format),
            (w as u32, h as u32, Format::Raw)
        );
        // Red channel increases left to right across slice boundaries.
        let left = img.pixels.get(6 * w + 2);
        let right = img.pixels.get(6 * w + (w - 3));
        assert!(right[0] > left[0] + 0.02, "left={left:?} right={right:?}");
    }

    #[test]
    fn decodes_sony_arw2_compressed_blocks() {
        let (w, h) = (16usize, 8usize);
        // Build 16-byte ARW2 blocks encoding constant mid-gray raw11 = 1000.
        let mut payload = Vec::with_capacity(w * h);
        for _ in 0..h {
            // max=1000, min=1000, imax=0, imin=1, deltas=0
            let bits: u128 = 1000 | (1000u128 << 11) | (1u128 << 26);
            payload.extend_from_slice(&bits.to_le_bytes());
        }
        let strip_off = 8u32;
        let arw = build_tiff_bytes(
            *b"II*\0",
            &payload,
            vec![vec![
                (254, 4, u32_le(&[0])),
                (256, 4, u32_le(&[w as u32])),
                (257, 4, u32_le(&[h as u32])),
                (258, 3, u16_le(&[8])),
                (259, 3, u16_le(&[32767])),
                (262, 3, u16_le(&[32803])),
                (271, 2, b"SONY\0".to_vec()),
                (272, 2, b"ILCE-7M3\0".to_vec()),
                (273, 4, u32_le(&[strip_off])),
                (277, 3, u16_le(&[1])),
                (279, 4, u32_le(&[payload.len() as u32])),
                (33421, 3, u16_le(&[2, 2])),
                (33422, 1, vec![0, 1, 1, 2]),
            ]],
        );
        assert_eq!(crate::sniff(&arw), Format::Raw);
        let img = crate::decode(&arw, &DecodeLimits::default()).expect("decode arw2");
        assert_eq!(
            (img.width, img.height, img.format),
            (w as u32, h as u32, Format::Raw)
        );
        let mid = img.pixels.get(4 * w + 8);
        assert!(mid[0] > 0.2 && mid[1] > 0.2 && mid[2] > 0.2, "{mid:?}");
    }

    #[test]
    fn decodes_orf_rw2_and_fujifilm_raf() {
        let (w, h) = (12usize, 12usize);
        let raw16: Vec<u8> = (0..w * h).flat_map(|_| 20000u16.to_le_bytes()).collect();

        // Olympus ORF (IIRO magic)
        let orf = build_tiff_bytes(
            *b"IIRO",
            &raw16,
            vec![vec![
                (256, 4, u32_le(&[w as u32])),
                (257, 4, u32_le(&[h as u32])),
                (258, 3, u16_le(&[16])),
                (259, 3, u16_le(&[1])),
                (262, 3, u16_le(&[32803])),
                (271, 2, b"OLYMPUS\0".to_vec()),
                (273, 4, u32_le(&[8])),
                (277, 3, u16_le(&[1])),
                (279, 4, u32_le(&[raw16.len() as u32])),
                (33421, 3, u16_le(&[2, 2])),
                (33422, 1, vec![0, 1, 1, 2]),
            ]],
        );
        assert_eq!(crate::sniff(&orf), Format::Raw);
        let img = crate::decode(&orf, &DecodeLimits::default()).expect("decode orf");
        assert_eq!((img.width, img.height, img.format), (12, 12, Format::Raw));

        // Panasonic RW2 (II\x55\x00 magic)
        let rw2 = build_tiff_bytes(
            *b"II\x55\x00",
            &raw16,
            vec![vec![
                (0x0002, 3, u16_le(&[w as u16])),
                (0x0003, 3, u16_le(&[h as u16])),
                (0x0008, 3, u16_le(&[16])),
                (0x0009, 3, u16_le(&[1])),
                (0x0118, 4, u32_le(&[8])),
                (271, 2, b"Panasonic\0".to_vec()),
                (272, 2, b"DC-GH5\0".to_vec()),
                (279, 4, u32_le(&[raw16.len() as u32])),
            ]],
        );
        assert_eq!(crate::sniff(&rw2), Format::Raw);
        let img = crate::decode(&rw2, &DecodeLimits::default()).expect("decode rw2");
        assert_eq!((img.width, img.height, img.format), (12, 12, Format::Raw));

        // Fujifilm RAF with 6×6 X-Trans CFA pattern
        #[rustfmt::skip]
        let xtrans: [u8; 36] = [
            1, 2, 0, 1, 0, 2,
            0, 1, 1, 2, 1, 1,
            2, 1, 1, 0, 1, 1,
            1, 0, 2, 1, 2, 0,
            2, 1, 1, 0, 1, 1,
            0, 1, 1, 2, 1, 1,
        ];
        let mut meta = Vec::new();
        meta.extend_from_slice(&2u32.to_be_bytes());
        // Tag 0x0100: full size [h, w]
        meta.extend_from_slice(&0x0100u16.to_be_bytes());
        meta.extend_from_slice(&4u16.to_be_bytes());
        meta.extend_from_slice(&(h as u16).to_be_bytes());
        meta.extend_from_slice(&(w as u16).to_be_bytes());
        // Tag 0x0131: 6x6 X-Trans
        meta.extend_from_slice(&0x0131u16.to_be_bytes());
        meta.extend_from_slice(&36u16.to_be_bytes());
        meta.extend_from_slice(&xtrans);

        let mut raf = vec![0u8; 108];
        raf[..16].copy_from_slice(b"FUJIFILMCCD-RAW ");
        raf[28..32].copy_from_slice(b"X-T4");
        let meta_off = raf.len() as u32;
        raf.extend_from_slice(&meta);
        let cfa_off = raf.len() as u32;
        raf.extend_from_slice(&raw16);
        raf[92..96].copy_from_slice(&meta_off.to_be_bytes());
        raf[96..100].copy_from_slice(&(meta.len() as u32).to_be_bytes());
        raf[100..104].copy_from_slice(&cfa_off.to_be_bytes());
        raf[104..108].copy_from_slice(&(raw16.len() as u32).to_be_bytes());

        assert_eq!(crate::sniff(&raf), Format::Raw);
        let img = crate::decode(&raf, &DecodeLimits::default()).expect("decode raf");
        assert_eq!((img.width, img.height, img.format), (12, 12, Format::Raw));
    }
}
