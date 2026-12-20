//! DNG (Adobe Digital Negative, specification 1.7.1) import: the raw image
//! is decoded, developed with the file's camera profile and rendered to
//! 16-bit Adobe RGB (1998), ready for the Camera Raw filter.
//!
//! See `docs/algorithms/camera-raw.md` for the pipeline and its limits.

pub(crate) mod develop;
pub(crate) mod ljpeg;
pub(crate) mod opcodes;
pub(crate) mod raw;
pub(crate) mod tiff;

use crate::{DecodeLimits, DecodedImage, Format, Pixels};
use develop::{Tags, bad};
use engine_color::ColorSpace;
use engine_core::error::EngineResult;
use std::collections::HashSet;
use tiff::{Ifd, Tiff};

const DNG_VERSION: u16 = 50706;
const MAX_IFDS: usize = 64;

/// Whether `bytes` is a TIFF whose first IFD carries a DNG version.
pub fn is_dng(bytes: &[u8]) -> bool {
    let Ok((t, first)) = Tiff::new(bytes) else {
        return false;
    };
    t.ifd(first)
        .is_ok_and(|(ifd, _)| ifd.get(DNG_VERSION).is_some())
}

/// Whether a TIFF-structured file is a proprietary camera raw (raw sensor
/// data without a DNG version), which only DNG conversion makes readable.
pub fn is_proprietary_raw(bytes: &[u8]) -> bool {
    // Canon CR2 marks itself after the TIFF header.
    if bytes.len() > 10 && &bytes[8..10] == b"CR" {
        return true;
    }
    let Ok((t, first)) = Tiff::new(bytes) else {
        return false;
    };
    let ifds = collect(&t, first);
    if ifds.first().is_none_or(|i| i.get(DNG_VERSION).is_some()) {
        return false;
    }
    ifds.iter().any(|ifd| {
        let get = |tag| ifd.get(tag).and_then(|e| t.uint(e).ok());
        get(262) == Some(32803)
            || matches!(
                get(259),
                Some(32767 | 32769 | 32770 | 34713 | 65000 | 65535)
            )
    })
}

/// IFD 0, the rest of its chain and the SubIFDs below them (two levels),
/// at most `MAX_IFDS` and each offset once.
pub(crate) fn collect(t: &Tiff, first: usize) -> Vec<Ifd> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    let mut queue = vec![(first, 0usize, true)];
    while let Some((offset, depth, chain)) = queue.pop() {
        if offset == 0 || out.len() >= MAX_IFDS || !seen.insert(offset) {
            continue;
        }
        let Ok((ifd, next)) = t.ifd(offset) else {
            continue;
        };
        if depth < 2
            && let Some(subs) = ifd.get(330).and_then(|e| t.uints(e).ok())
        {
            for s in subs.into_iter().rev().take(MAX_IFDS) {
                queue.push((s as usize, depth + 1, false));
            }
        }
        if chain {
            queue.insert(0, (next, depth, true));
        }
        out.push(ifd);
    }
    out
}

/// The full-resolution raw image: NewSubfileType 0 with CFA or LinearRaw
/// data, the largest if there are several.
fn select<'b>(t: &Tiff, ifds: &'b [Ifd]) -> Option<&'b Ifd> {
    let get = |ifd: &Ifd, tag| ifd.get(tag).and_then(|e| t.uint(e).ok());
    ifds.iter()
        .filter(|ifd| {
            get(ifd, 254).unwrap_or(0) == 0 && matches!(get(ifd, 262), Some(32803 | 34892))
        })
        .max_by_key(|ifd| get(ifd, 256).unwrap_or(0) as u64 * get(ifd, 257).unwrap_or(0) as u64)
}

const OPCODE_LISTS: [(u16, &str); 3] = [(51008, "1"), (51009, "2"), (51022, "3")];

pub fn decode(bytes: &[u8], limits: &DecodeLimits) -> EngineResult<DecodedImage> {
    let (t, first) = Tiff::new(bytes)?;
    let ifds = collect(&t, first);
    let main = ifds
        .first()
        .filter(|i| i.get(DNG_VERSION).is_some())
        .ok_or_else(|| bad("not a DNG file"))?;
    if let Some(v) = main.get(50707).and_then(|e| t.uints(e).ok())
        && v.first().is_some_and(|major| *major > 1)
    {
        return Err(bad("the file needs a newer DNG reader"));
    }
    let raw_ifd = select(&t, &ifds).ok_or_else(|| bad("no raw image found"))?;
    let tags = Tags {
        t: &t,
        raw: raw_ifd,
        main,
    };
    let dim = |tag| -> EngineResult<u64> {
        Ok(t.uint(raw_ifd.get(tag).ok_or_else(|| bad("missing image size"))?)? as u64)
    };
    let (w, h) = (dim(256)?, dim(257)?);
    if w == 0
        || h == 0
        || w > limits.max_width as u64
        || h > limits.max_height as u64
        || w * h > limits.max_pixels
    {
        return Err(bad(format!("image is too large ({w}×{h})")));
    }
    // Stored samples, the linear and the demosaiced planes, and the output.
    let spp = tags.uint(277)?.unwrap_or(1).clamp(1, 4) as u64;
    if w * h * (spp * 6 + 12 + 8) > limits.max_alloc {
        return Err(bad(format!("image is too large to develop ({w}×{h})")));
    }
    let photometric = tags.uint(262)?.unwrap_or(0);
    let mut warnings = Vec::new();
    let raw = raw::read(&t, raw_ifd, (w * h * spp) as usize)?;
    let mut img = develop::linearize(&raw, &tags, &mut warnings)?;
    drop(raw);
    for (tag, n) in OPCODE_LISTS {
        let Some(list) = tags.bytes(tag)? else {
            continue;
        };
        let ops = match opcodes::parse(list) {
            Ok(ops) => ops,
            Err(_) => {
                warnings.push(format!("Opcode list {n} is damaged and was not applied."));
                continue;
            }
        };
        if tag == 51008 {
            for op in &ops {
                warnings.push(format!(
                    "The {} correction ({}) of opcode list 1 was not applied.",
                    opcodes::name(op.id),
                    op.id
                ));
            }
        }
    }
    let list = |tag: u16| -> EngineResult<Vec<opcodes::Opcode>> {
        Ok(tags
            .bytes(tag)?
            .and_then(|l| opcodes::parse(l).ok())
            .unwrap_or_default())
    };
    let list2 = list(51009)?;
    if let Some(warp) = run(&list2, &mut img, &mut warnings, "2") {
        img = opcodes::warped(&img, &warp);
    }
    match photometric {
        32803 => {
            if img.planes != 1 {
                return Err(bad("CFA images must have one sample per pixel"));
            }
            let cfa = develop::Cfa::read(&tags)?;
            img = develop::demosaic(&img, &cfa);
        }
        _ if img.planes == 2 || img.planes == 4 => {
            return Err(bad(format!(
                "linear raw images with {} samples are not supported",
                img.planes
            )));
        }
        _ => {}
    }
    let list3 = list(51022)?;
    let warp = run(&list3, &mut img, &mut warnings, "3");
    let render = develop::Render::new(&tags, img.planes, &mut warnings)?;
    let crop = develop::crop(&tags, img.w, img.h, &mut warnings)?;
    let orientation = main
        .get(274)
        .and_then(|e| t.uint(e).ok())
        .filter(|o| (1..=8).contains(o))
        .unwrap_or(1) as u8;
    let (ow, oh, pixels) = develop::finish(&img, warp.as_ref(), crop, orientation, &render);
    Ok(DecodedImage {
        width: ow as u32,
        height: oh as u32,
        pixels: Pixels::U16(pixels),
        format: Format::Dng,
        icc_profile: engine_color::icc::profile_bytes(ColorSpace::AdobeRgb).ok(),
        exif: None,
        orientation,
        has_alpha: false,
        gray: false,
        palette: None,
        warnings,
    })
}

/// Applies an opcode list; a damaged opcode stops the list with a warning.
fn run(
    ops: &[opcodes::Opcode],
    img: &mut opcodes::Image,
    warnings: &mut Vec<String>,
    n: &str,
) -> Option<opcodes::Warp> {
    match opcodes::apply(ops, img, warnings) {
        Ok(warp) => warp,
        Err(_) => {
            warnings.push(format!(
                "Opcode list {n} has a damaged entry; the rest of the list was not applied."
            ));
            None
        }
    }
}

#[cfg(test)]
mod tests;
