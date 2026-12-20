//! Adobe Photoshop documents.
//!
//! Import: PSD and PSB, RGB and grayscale, 8/16/32 bits per channel, raw,
//! RLE (PackBits) and ZIP (with or without prediction) channel data, layer
//! groups, user masks (with density and feather), blend modes, opacity,
//! fill opacity, clipping, visibility and locks. Documents without layers
//! are read from the flattened image data. Text, smart objects and layer
//! styles arrive as their rendered pixels; adjustment and fill layers
//! without pixels are skipped. Each case is reported as a warning. Alpha
//! channels (the named extra channels of the image data) become document
//! alpha channels, with their names and display color.
//!
//! Export: layered PSD (8 or 16 bits per channel) with groups, masks
//! (density and feather applied), blend modes, opacity, fill opacity,
//! clipping, visibility, locks and Unicode names, plus the flattened
//! composite (with alpha) that other readers display, followed by the
//! document's alpha channels.

use crate::common::{
    self, Canvas, Cur, Exported, Imported, Limits, Node, NodeKind, OutKind, OutLayer, Props,
    Warnings,
};
use crate::packbits;
use engine_color::ColorSpace;
use engine_color::cmyk::{CmykProfile, ProofIntent};
use engine_color::lab::LabConverter;
use engine_core::blend::BlendMode;
use engine_core::error::{EngineError, EngineResult};
use engine_core::geom::IRect;
use engine_core::mask::MaskGrid;
use engine_core::pixel::{BitDepth, f32_to_u8, f32_to_u16};
use engine_document::layer::{Layer, LayerKind, LayerMask, Locks};
use engine_document::mode::{CmykSettings, ImageMode, IndexedColors, cmyk_to_rgb, rgb_to_cmyk};
use engine_document::paths::{DocPath, MAX_DOC_PATHS, VectorMask};
use engine_document::{AlphaChannel, Document};
use engine_render::composite::{CompositeOptions, composite_region};

fn err(msg: impl std::fmt::Display) -> EngineError {
    EngineError::Decode(format!("PSD: {msg}"))
}

const BLEND_KEYS: [(BlendMode, &[u8; 4]); 27] = [
    (BlendMode::Normal, b"norm"),
    (BlendMode::Dissolve, b"diss"),
    (BlendMode::Darken, b"dark"),
    (BlendMode::Multiply, b"mul "),
    (BlendMode::ColorBurn, b"idiv"),
    (BlendMode::LinearBurn, b"lbrn"),
    (BlendMode::DarkerColor, b"dkCl"),
    (BlendMode::Lighten, b"lite"),
    (BlendMode::Screen, b"scrn"),
    (BlendMode::ColorDodge, b"div "),
    (BlendMode::LinearDodge, b"lddg"),
    (BlendMode::LighterColor, b"lgCl"),
    (BlendMode::Overlay, b"over"),
    (BlendMode::SoftLight, b"sLit"),
    (BlendMode::HardLight, b"hLit"),
    (BlendMode::VividLight, b"vLit"),
    (BlendMode::LinearLight, b"lLit"),
    (BlendMode::PinLight, b"pLit"),
    (BlendMode::HardMix, b"hMix"),
    (BlendMode::Difference, b"diff"),
    (BlendMode::Exclusion, b"smud"),
    (BlendMode::Subtract, b"fsub"),
    (BlendMode::Divide, b"fdiv"),
    (BlendMode::Hue, b"hue "),
    (BlendMode::Saturation, b"sat "),
    (BlendMode::Color, b"colr"),
    (BlendMode::Luminosity, b"lum "),
];

fn blend_key(mode: BlendMode) -> [u8; 4] {
    BLEND_KEYS
        .iter()
        .find(|(m, _)| *m == mode)
        .map_or(*b"norm", |(_, k)| **k)
}

fn blend_from_key(key: &[u8]) -> Option<BlendMode> {
    BLEND_KEYS
        .iter()
        .find(|(_, k)| &k[..] == key)
        .map(|(m, _)| *m)
}

/// Additional-layer-information keys whose length field is 8 bytes in PSB.
const LONG_KEYS: [&[u8; 4]; 13] = [
    b"LMsk", b"Lr16", b"Lr32", b"Layr", b"Mt16", b"Mt32", b"Mtrn", b"Alph", b"FMsk", b"lnk2",
    b"FEid", b"FXid", b"PxSD",
];

const ADJUSTMENT_KEYS: [&[u8; 4]; 22] = [
    b"SoCo", b"GdFl", b"PtFl", b"brit", b"levl", b"curv", b"expA", b"vibA", b"hue ", b"hue2",
    b"blnc", b"blwh", b"phfl", b"mixr", b"clrL", b"nvrt", b"post", b"thrs", b"grdm", b"selc",
    b"CgEd", b"lrFX",
];

// ---------------------------------------------------------------- reading

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PsdMode {
    Gray,
    Indexed,
    Rgb,
    Cmyk,
    Lab,
}

impl PsdMode {
    fn color_channels(self) -> usize {
        match self {
            PsdMode::Gray | PsdMode::Indexed => 1,
            PsdMode::Rgb | PsdMode::Lab => 3,
            PsdMode::Cmyk => 4,
        }
    }

    fn header_code(self) -> u16 {
        match self {
            PsdMode::Gray => 1,
            PsdMode::Indexed => 2,
            PsdMode::Rgb => 3,
            PsdMode::Cmyk => 4,
            PsdMode::Lab => 9,
        }
    }
}

struct Ctx {
    psb: bool,
    /// Document size: path coordinates are fractions of it.
    size: (u32, u32),
    /// Bytes per channel sample: 1, 2 or 4.
    bpc: usize,
    mode: PsdMode,
    lab: LabConverter,
    cmyk_profile: Option<CmykProfile>,
    depth: BitDepth,
    limits: Limits,
    warnings: Warnings,
}

/// Reads a PSD or PSB file into a new document named `name`.
pub fn read(bytes: &[u8], name: &str, limits: &Limits) -> EngineResult<Imported> {
    let mut c = Cur::new("PSD", bytes);
    if c.take(4)? != b"8BPS" {
        return Err(err("not a Photoshop document"));
    }
    let psb = match c.u16()? {
        1 => false,
        2 => true,
        v => return Err(err(format!("unsupported version {v}"))),
    };
    c.skip(6)?;
    let channels = c.u16()? as usize;
    let height = c.u32()?;
    let width = c.u32()?;
    let bits = c.u16()?;
    let mode = c.u16()?;
    if !(1..=56).contains(&channels) {
        return Err(err("invalid channel count"));
    }
    if width == 0 || height == 0 || width > limits.max_dimension || height > limits.max_dimension {
        return Err(EngineError::InvalidDimensions {
            width: width as u64,
            height: height as u64,
        });
    }
    let depth = match bits {
        8 => BitDepth::U8,
        16 => BitDepth::U16,
        32 => BitDepth::F32,
        1 => return Err(err("1-bit bitmap documents are not supported")),
        b => return Err(err(format!("{b}-bit channels are not supported"))),
    };
    let psd_mode = match mode {
        1 => PsdMode::Gray,
        2 => PsdMode::Indexed,
        3 => PsdMode::Rgb,
        4 => PsdMode::Cmyk,
        9 => PsdMode::Lab,
        m => {
            let what = match m {
                0 => "Bitmap",
                7 => "Multichannel",
                8 => "Duotone",
                _ => "This",
            };
            return Err(err(format!(
                "{what} color mode is not supported; convert the document to RGB, Lab, CMYK or grayscale first"
            )));
        }
    };
    let indexed = psd_mode == PsdMode::Indexed;
    if indexed && bits != 8 {
        return Err(err("indexed color documents must be 8 bits per channel"));
    }
    let color = psd_mode.color_channels();
    if channels < color {
        return Err(err("missing color channels"));
    }
    // Color mode data: the color table of indexed documents (256 reds,
    // then greens, then blues).
    let n = c.u32()? as usize;
    let mode_data = c.take(n)?;
    if indexed && n != 768 {
        return Err(err(
            "the color table of an indexed color document is missing",
        ));
    }

    // Image resources: resolution and ICC profile.
    let n = c.u32()? as usize;
    let mut res = Cur::new("PSD", c.take(n)?);
    let (mut dpi, mut icc) = (None, None);
    let (mut table_count, mut transparent_index) = (256usize, None);
    let (mut pascal_names, mut unicode_names, mut display) = (None, None, None);
    // Saved paths (2000–2997, named by the resource) and the work path.
    let (mut saved_paths, mut work_path) = (Vec::new(), None);
    while res.left() >= 12 {
        res.skip(4)?;
        let id = res.u16()?;
        let name_len = res.u8()? as usize;
        let res_name: String = res.take(name_len)?.iter().map(|b| *b as char).collect();
        res.skip((name_len + 1) % 2)?;
        let size = res.u32()? as usize;
        let data = res.take(size)?;
        if size % 2 == 1 && res.left() > 0 {
            res.skip(1)?;
        }
        match id {
            1005 if data.len() >= 16 => {
                let fixed = u32::from_be_bytes([data[0], data[1], data[2], data[3]]);
                let unit = u16::from_be_bytes([data[4], data[5]]);
                let v = fixed as f64 / 65536.0;
                dpi = Some(if unit == 2 { v * 2.54 } else { v });
            }
            1039 if !data.is_empty() => icc = Some(data.to_vec()),
            1046 if data.len() >= 2 => {
                table_count = (u16::from_be_bytes([data[0], data[1]]) as usize).clamp(1, 256)
            }
            1047 if data.len() >= 2 => {
                transparent_index = Some(u16::from_be_bytes([data[0], data[1]]) as usize)
            }
            1006 => pascal_names = Some(read_pascal_names(data)),
            1045 => unicode_names = read_unicode_names(data),
            1077 => display = Some(read_display_info(data)),
            2000..=2997 if saved_paths.len() < MAX_DOC_PATHS - 1 => {
                saved_paths.push((res_name, data))
            }
            1025 => work_path = Some(data),
            _ => {}
        }
    }

    let cmyk_profile = if psd_mode == PsdMode::Cmyk {
        icc.as_deref().and_then(|b| CmykProfile::parse(b).ok())
    } else {
        None
    };
    // CMYK and Lab channels are converted to sRGB as they are decoded; keep
    // embedded ICC profiles only for RGB/Gray/Indexed documents.
    let doc_icc = match psd_mode {
        PsdMode::Cmyk | PsdMode::Lab => None,
        _ => icc,
    };

    let mut ctx = Ctx {
        psb,
        size: (width, height),
        bpc: bits as usize / 8,
        mode: psd_mode,
        lab: LabConverter::new(ColorSpace::Srgb),
        cmyk_profile,
        depth,
        limits: *limits,
        warnings: Warnings::default(),
    };

    let mut nodes = Vec::new();
    let n = c.len(psb)?;
    let mut lm = Cur::new("PSD", c.take(n)?);
    if lm.left() > 0 {
        let n = lm.len(psb)?;
        if n > 0 {
            nodes = read_layer_info(&mut Cur::new("PSD", lm.take(n)?), &mut ctx)?;
        }
        if lm.left() >= 4 {
            let g = lm.u32()? as usize;
            lm.skip(g.min(lm.left()))?;
        }
        // 16- and 32-bit documents keep their layers in a tagged block.
        while nodes.is_empty() && lm.left() >= 12 {
            let sig = lm.take(4)?;
            if sig != b"8BIM" && sig != b"8B64" {
                break;
            }
            let key = lm.key()?;
            let n = lm.len(psb && LONG_KEYS.contains(&&key))?;
            let data = lm.take(n)?;
            if matches!(&key, b"Lr16" | b"Lr32" | b"Layr") {
                nodes = read_layer_info(&mut Cur::new("PSD", data), &mut ctx)?;
            }
            while lm.left() > 0 && !lm.p.is_multiple_of(4) && lm.d[lm.p] == 0 {
                lm.p += 1;
            }
        }
    }
    // Extra channels of the image data: alpha and spot channels, after the
    // transparency of the composite in layered files. Their names come
    // last-to-last from the name resources; unnamed extras are not alpha
    // channels Photoshop would show.
    let names = unicode_names.or(pascal_names).unwrap_or_default();
    let alpha = names.len().min(channels - color);
    let layered = !nodes.is_empty();
    let unnamed = channels - color - alpha;
    let alpha_range = channels - alpha..channels;
    let mut alpha_planes = Vec::new();
    let mut palette = None;
    if layered {
        if alpha > 0 {
            match read_planes(&mut c, width, height, channels, alpha_range, &ctx) {
                Ok(p) => alpha_planes = p,
                Err(_) => ctx
                    .warnings
                    .note("The alpha channels could not be read and were dropped."),
            }
        }
    } else {
        if unnamed > 0 {
            ctx.warnings.note(
                "Unnamed extra channels (transparency or spot channels) of the flattened image were ignored.",
            );
        }
        let wanted: Vec<usize> = (0..color).chain(alpha_range).collect();
        let mut planes = read_planes(&mut c, width, height, channels, wanted, &ctx)?;
        alpha_planes = planes.split_off(color);
        if indexed {
            let table: Vec<[u8; 3]> = (0..256)
                .map(|i| [mode_data[i], mode_data[256 + i], mode_data[512 + i]])
                .collect();
            let transparent = transparent_index.filter(|t| *t < table_count);
            let index = &planes[0];
            let rect = IRect::new(0, 0, width as i32, height as i32);
            let rc = common::raster_from_straight(rect, ctx.depth, |i| {
                let k = index[i] as usize;
                if Some(k) == transparent {
                    return [0.0; 4];
                }
                let e = table[k];
                [
                    e[0] as f32 / 255.0,
                    e[1] as f32 / 255.0,
                    e[2] as f32 / 255.0,
                    1.0,
                ]
            })?;
            nodes.push(Node {
                props: Props::named(if transparent.is_some() {
                    "Index"
                } else {
                    "Background"
                }),
                kind: NodeKind::Pixels(rc),
            });
            palette = Some((
                (0..table_count)
                    .filter(|i| Some(*i) != transparent)
                    .map(|i| table[i])
                    .collect::<Vec<_>>(),
                transparent.is_some(),
            ));
        } else {
            nodes.push(merged_node(width, height, planes, &ctx)?);
        }
    }
    let mut document = common::build_document(
        Canvas {
            name,
            width,
            height,
            depth,
            dpi,
            icc: doc_icc,
        },
        nodes,
    )?;
    let display = display.unwrap_or_default();
    let mut list = Vec::with_capacity(alpha_planes.len());
    for (i, plane) in alpha_planes.iter().enumerate() {
        let name = names
            .get(i)
            .cloned()
            .unwrap_or_else(|| format!("Alpha {}", i + 1));
        let mask = plane_to_mask(plane, width, height, ctx.bpc)?;
        let mut ch = AlphaChannel::new(i as u32 + 1, name, mask);
        if let Some(d) = display.get(i) {
            if let Some(c) = d.color {
                ch.color = c;
            }
            ch.opacity = d.opacity;
            if d.kind == 2 {
                ctx.warnings.note(format!(
                    "Spot channel \"{}\" was imported as an alpha channel.",
                    ch.name
                ));
            }
        }
        list.push(ch);
    }
    document.load_channels(list);
    // Saved paths in resource order, then the work path.
    let mut paths: Vec<DocPath> = Vec::new();
    let mut dropped = false;
    let found = saved_paths
        .into_iter()
        .map(|(n, d)| (n, d, false))
        .chain(work_path.map(|d| ("Work Path".to_string(), d, true)));
    for (i, (name, data, work)) in found.enumerate() {
        let read = crate::psd_paths::read(data, width, height);
        dropped |= read.dropped;
        let name = name.trim().to_string();
        paths.push(DocPath {
            id: i as u32 + 1,
            name: if name.is_empty() {
                format!("Path {}", i + 1)
            } else {
                name
            },
            work,
            path: std::sync::Arc::new(read.path),
        });
    }
    if dropped {
        ctx.warnings
            .note("Parts of the document's paths could not be read.");
    }
    document.load_paths(paths);
    // Photoshop's own modes; images stay RGBA (see `engine_document::mode`).
    match ctx.mode {
        PsdMode::Indexed => {
            if let Some((palette, transparency)) = palette {
                document.load_mode(ImageMode::Indexed(IndexedColors {
                    palette,
                    transparency,
                }))?;
            }
        }
        PsdMode::Gray => document.load_mode(ImageMode::Grayscale)?,
        PsdMode::Lab => document.load_mode(ImageMode::Lab)?,
        PsdMode::Cmyk => document.load_mode(ImageMode::Cmyk(CmykSettings::default()))?,
        PsdMode::Rgb => {}
    }
    Ok(Imported {
        document,
        warnings: ctx.warnings.finish(),
    })
}

/// Resource 1006: Pascal strings (Mac Roman; non-ASCII bytes are kept as
/// Latin-1, the closest Unicode reading).
fn read_pascal_names(data: &[u8]) -> Vec<String> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < data.len() {
        let n = data[i] as usize;
        let end = (i + 1 + n).min(data.len());
        out.push(data[i + 1..end].iter().map(|&b| b as char).collect());
        i = end;
    }
    out
}

/// Resource 1045: Unicode strings (u32 length in UTF-16 units, then the
/// units, usually including a trailing NUL).
fn read_unicode_names(data: &[u8]) -> Option<Vec<String>> {
    let mut c = Cur::new("PSD", data);
    let mut out = Vec::new();
    while c.left() >= 4 {
        let n = c.u32().ok()? as usize;
        let units: Vec<u16> = c
            .take(n.checked_mul(2)?)
            .ok()?
            .chunks_exact(2)
            .map(|b| u16::from_be_bytes([b[0], b[1]]))
            .collect();
        let s = String::from_utf16_lossy(&units);
        out.push(s.trim_end_matches('\0').to_string());
    }
    Some(out)
}

struct DisplayInfo {
    color: Option<[u8; 3]>,
    opacity: f32,
    /// 0: alpha channel (the color shows masked areas), 1: inverted alpha
    /// (selected areas), 2: spot channel.
    kind: u8,
}

/// Resource 1077: version (u32), then per alpha or spot channel a color
/// space, four color components, opacity (0–100) and kind.
fn read_display_info(data: &[u8]) -> Vec<DisplayInfo> {
    let mut out = Vec::new();
    let Some(body) = data.get(4..) else {
        return out;
    };
    for e in body.chunks_exact(13) {
        let space = u16::from_be_bytes([e[0], e[1]]);
        let comp = |k: usize| (u16::from_be_bytes([e[2 + 2 * k], e[3 + 2 * k]]) >> 8) as u8;
        out.push(DisplayInfo {
            color: (space == 0).then(|| [comp(0), comp(1), comp(2)]),
            opacity: u16::from_be_bytes([e[10], e[11]]).min(100) as f32 / 100.0,
            kind: e[12],
        });
    }
    out
}

fn plane_to_mask(plane: &[u8], width: u32, height: u32, bpc: usize) -> EngineResult<MaskGrid> {
    let rect = IRect::new(0, 0, width as i32, height as i32);
    let mut grid = MaskGrid::new(0);
    let w = width as usize;
    for band in common::bands(rect) {
        let mut b = engine_core::buffer::MaskBuf::new(band, 0.0)?;
        let first = band.y as usize * w;
        for (k, v) in b.data.iter_mut().enumerate() {
            *v = sample(plane, first + k, bpc).clamp(0.0, 1.0);
        }
        grid.write_from(&b, band, (0, 0));
    }
    Ok(grid)
}

struct MaskInfo {
    rect: IRect,
    default: u8,
    flags: u8,
    /// The real user mask (channel −3): rectangle, default and flags.
    real: Option<(IRect, u8, u8)>,
    density: Option<u8>,
    feather: Option<f64>,
    vector_density: Option<u8>,
    vector_feather: Option<f64>,
}

struct Record {
    rect: IRect,
    channels: Vec<(i16, usize)>,
    blend: Option<BlendMode>,
    pass_through: bool,
    opacity: u8,
    clipping: u8,
    flags: u8,
    mask: Option<MaskInfo>,
    name: String,
    section: Option<u32>,
    fill: Option<u8>,
    locks: u32,
    keys: Vec<[u8; 4]>,
    /// `vmsk` / `vsms` data: version, flags, path records.
    vmsk: Option<Vec<u8>>,
    /// From `artb` / `artd` / `abdd` (the last one read wins); `Err` when
    /// a block could not be read.
    artboard: Option<Result<engine_document::layer::Artboard, ()>>,
    /// `TySh` type tool object setting block (editable text metadata).
    tysh: Option<Vec<u8>>,
}

fn read_rect(c: &mut Cur, ctx: &Ctx) -> EngineResult<IRect> {
    let (top, left, bottom, right) = (c.i32()?, c.i32()?, c.i32()?, c.i32()?);
    let (w, h) = (right as i64 - left as i64, bottom as i64 - top as i64);
    const COORD: i64 = 1 << 24;
    if w < 0
        || h < 0
        || [top, left, bottom, right]
            .iter()
            .any(|v| (*v as i64).abs() > COORD)
        || (w as u64) * (h as u64) > ctx.limits.max_layer_pixels
    {
        return Err(err("invalid layer bounds"));
    }
    Ok(IRect::new(left, top, w as i32, h as i32))
}

fn read_record(c: &mut Cur, ctx: &Ctx) -> EngineResult<Record> {
    let rect = read_rect(c, ctx)?;
    let n = c.u16()? as usize;
    if n > 56 {
        return Err(err("invalid channel count in layer"));
    }
    let mut channels = Vec::with_capacity(n);
    for _ in 0..n {
        let id = c.i16()?;
        let len = c.len(ctx.psb)?;
        channels.push((id, len));
    }
    if c.take(4)? != b"8BIM" {
        return Err(err("invalid blend mode signature"));
    }
    let key = c.key()?;
    let opacity = c.u8()?;
    let clipping = c.u8()?;
    let flags = c.u8()?;
    c.skip(1)?;
    let extra = c.u32()? as usize;
    let mut x = Cur::new("PSD", c.take(extra)?);

    let mask_len = x.u32()? as usize;
    let mut m = Cur::new("PSD", x.take(mask_len)?);
    let mask = if mask_len >= 20 {
        let rect = read_rect(&mut m, ctx)?;
        let default = m.u8()?;
        let mflags = m.u8()?;
        // The real user mask header comes only with a real user mask
        // channel, and before the parameters (as psd-tools reads Photoshop
        // files; the specification's order differs).
        let has_real = channels.iter().any(|(id, _)| *id == -3);
        let real = if has_real && mask_len >= 36 {
            let rflags = m.u8()?;
            let rdefault = m.u8()?;
            Some((read_rect(&mut m, ctx)?, rdefault, rflags))
        } else {
            None
        };
        let (mut density, mut feather) = (None, None);
        let (mut vector_density, mut vector_feather) = (None, None);
        if mflags & 0x10 != 0 && m.left() > 0 {
            let p = m.u8()?;
            if p & 1 != 0 {
                density = Some(m.u8()?);
            }
            if p & 2 != 0 {
                feather = Some(m.f64()?);
            }
            if p & 4 != 0 {
                vector_density = Some(m.u8()?);
            }
            if p & 8 != 0 {
                vector_feather = Some(m.f64()?);
            }
        }
        Some(MaskInfo {
            rect,
            default,
            flags: mflags,
            real,
            density,
            feather,
            vector_density,
            vector_feather,
        })
    } else {
        None
    };
    let ranges = x.u32()? as usize;
    x.skip(ranges)?;
    let name_len = x.u8()? as usize;
    let mut name: String = x.take(name_len)?.iter().map(|b| *b as char).collect();
    let pad = (4 - (name_len + 1) % 4) % 4;
    x.skip(pad.min(x.left()))?;

    let mut rec = Record {
        rect,
        channels,
        blend: blend_from_key(&key),
        pass_through: &key == b"pass",
        opacity,
        clipping,
        flags,
        mask,
        name: String::new(),
        section: None,
        fill: None,
        locks: 0,
        keys: Vec::new(),
        vmsk: None,
        artboard: None,
        tysh: None,
    };
    while x.left() >= 12 {
        let sig = x.take(4)?;
        if sig != b"8BIM" && sig != b"8B64" {
            break;
        }
        let key = x.key()?;
        let n = x.len(ctx.psb && LONG_KEYS.contains(&&key))?;
        let data = x.take(n)?;
        if n % 2 == 1 && x.left() > 0 && x.d[x.p] == 0 {
            x.skip(1)?;
        }
        match &key {
            b"luni" if data.len() >= 4 => {
                let count = u32::from_be_bytes([data[0], data[1], data[2], data[3]]) as usize;
                let units: Vec<u16> = data[4..]
                    .chunks_exact(2)
                    .take(count)
                    .map(|b| u16::from_be_bytes([b[0], b[1]]))
                    .collect();
                name = String::from_utf16_lossy(&units)
                    .trim_end_matches('\0')
                    .to_string();
            }
            b"lsct" if data.len() >= 4 => {
                rec.section = Some(u32::from_be_bytes([data[0], data[1], data[2], data[3]]));
                if data.len() >= 12 && &data[4..8] == b"8BIM" {
                    let k = &data[8..12];
                    rec.pass_through = k == b"pass";
                    if let Some(b) = blend_from_key(k) {
                        rec.blend = Some(b);
                    }
                }
            }
            b"iOpa" if !data.is_empty() => rec.fill = Some(data[0]),
            b"vmsk" | b"vsms" if data.len() >= 8 => rec.vmsk = Some(data.to_vec()),
            b"artb" | b"artd" | b"abdd" => {
                rec.artboard = Some(crate::psd_artboards::read(data).ok_or(()));
            }
            b"TySh" => {
                rec.tysh = Some(data.to_vec());
            }
            b"lspf" if data.len() >= 4 => {
                rec.locks = u32::from_be_bytes([data[0], data[1], data[2], data[3]]);
            }
            _ => rec.keys.push(key),
        }
    }
    rec.name = name;
    Ok(rec)
}

enum Flat {
    Layer(Node),
    Divider,
    GroupEnd(Props, bool, bool),
}

fn read_layer_info(c: &mut Cur, ctx: &mut Ctx) -> EngineResult<Vec<Node>> {
    let count = c.i16()?.unsigned_abs() as usize;
    if count > ctx.limits.max_layers {
        return Err(err(format!("too many layers ({count})")));
    }
    let mut records = Vec::with_capacity(count);
    for _ in 0..count {
        records.push(read_record(c, ctx)?);
    }
    let color_channels = ctx.mode.color_channels() as i16;
    let mut flat = Vec::with_capacity(count);
    for rec in records {
        let has_real = rec.channels.iter().any(|(id, _)| *id == -3);
        let mut planes: Vec<(i16, IRect, Vec<u8>)> = Vec::new();
        for &(id, len) in &rec.channels {
            let data = c.take(len)?;
            let rect = match id {
                -1 => Some(rec.rect),
                0.. if id < color_channels => Some(rec.rect),
                -2 if !has_real => rec.mask.as_ref().map(|m| m.rect),
                -3 => rec.mask.as_ref().and_then(|m| m.real.map(|r| r.0)),
                _ => None,
            };
            if let Some(rect) = rect {
                let plane = decode_channel(data, rect.w as usize, rect.h as usize, ctx)?;
                planes.push((id, rect, plane));
            }
        }
        if let Some(item) = make_item(rec, planes, ctx)? {
            flat.push(item);
        }
    }
    Ok(build_tree(flat, &mut ctx.warnings))
}

fn decode_channel(data: &[u8], w: usize, h: usize, ctx: &Ctx) -> EngineResult<Vec<u8>> {
    let row = w * ctx.bpc;
    let size = row
        .checked_mul(h)
        .filter(|s| *s <= ctx.limits.max_entry_bytes)
        .ok_or_else(|| err("channel is too large"))?;
    if data.len() < 2 {
        return if size == 0 {
            Ok(Vec::new())
        } else {
            Err(err("missing channel data"))
        };
    }
    let compression = u16::from_be_bytes([data[0], data[1]]);
    let body = &data[2..];
    match compression {
        0 => body
            .get(..size)
            .map(<[u8]>::to_vec)
            .ok_or_else(|| err("channel data is truncated")),
        1 => {
            let mut c = Cur::new("PSD", body);
            let mut counts = Vec::with_capacity(h);
            for _ in 0..h {
                counts.push(if ctx.psb {
                    c.u32()? as usize
                } else {
                    c.u16()? as usize
                });
            }
            let mut out = Vec::with_capacity(size);
            for n in counts {
                let packed = c.take(n)?;
                out.extend(packbits::unpack(packed, row).ok_or_else(|| err("corrupt RLE data"))?);
            }
            Ok(out)
        }
        2 | 3 => {
            let mut out = miniz_oxide::inflate::decompress_to_vec_zlib_with_limit(body, size)
                .map_err(|_| err("corrupt ZIP channel data"))?;
            if out.len() != size {
                return Err(err("ZIP channel has the wrong size"));
            }
            if compression == 3 {
                unpredict(&mut out, w, ctx.bpc);
            }
            Ok(out)
        }
        n => Err(err(format!("unknown channel compression {n}"))),
    }
}

/// Undoes Photoshop's "ZIP with prediction" row deltas.
fn unpredict(data: &mut [u8], w: usize, bpc: usize) {
    let row = w * bpc;
    if row == 0 {
        return;
    }
    for r in data.chunks_exact_mut(row) {
        match bpc {
            1 => {
                for x in 1..w {
                    r[x] = r[x].wrapping_add(r[x - 1]);
                }
            }
            2 => {
                for x in 1..w {
                    let prev = u16::from_be_bytes([r[2 * x - 2], r[2 * x - 1]]);
                    let cur = u16::from_be_bytes([r[2 * x], r[2 * x + 1]]);
                    r[2 * x..2 * x + 2].copy_from_slice(&cur.wrapping_add(prev).to_be_bytes());
                }
            }
            _ => {
                // 32-bit: byte deltas across the row, stored as four byte planes.
                for x in 1..row {
                    r[x] = r[x].wrapping_add(r[x - 1]);
                }
                let planar = r.to_vec();
                for x in 0..w {
                    for k in 0..4 {
                        r[x * 4 + k] = planar[k * w + x];
                    }
                }
            }
        }
    }
}

fn sample(plane: &[u8], i: usize, bpc: usize) -> f32 {
    match bpc {
        1 => plane[i] as f32 / 255.0,
        2 => u16::from_be_bytes([plane[2 * i], plane[2 * i + 1]]) as f32 / 65535.0,
        _ => {
            let v = f32::from_be_bytes([
                plane[4 * i],
                plane[4 * i + 1],
                plane[4 * i + 2],
                plane[4 * i + 3],
            ]);
            if v.is_finite() { v } else { 0.0 }
        }
    }
}

fn sample_lab_ab(plane: &[u8], i: usize, bpc: usize) -> f32 {
    match bpc {
        1 => plane[i] as f32 - 128.0,
        2 => (u16::from_be_bytes([plane[2 * i], plane[2 * i + 1]]) as f32 - 32768.0) / 256.0,
        _ => sample(plane, i, bpc),
    }
}

/// Converts decoded PSD color channel planes (and optional alpha plane) into
/// a straight-alpha [`RasterContent`] in sRGB working space.
fn planes_to_raster(
    rect: IRect,
    color: &[&[u8]],
    alpha: Option<&[u8]>,
    ctx: &Ctx,
) -> EngineResult<engine_document::layer::RasterContent> {
    let bpc = ctx.bpc;
    let n = rect.area() as usize;
    if ctx.mode == PsdMode::Cmyk
        && color.len() == 4
        && let Some(profile) = &ctx.cmyk_profile
    {
        let mut ink = Vec::with_capacity(n * 4);
        for i in 0..n {
            for ch in color {
                ink.push(1.0 - sample(ch, i, bpc));
            }
        }
        if let Ok(rgb) = profile.to_rgb(ColorSpace::Srgb, ProofIntent::RelativeColorimetric, &ink) {
            return common::raster_from_straight(rect, ctx.depth, |i| {
                let a = alpha.map_or(1.0, |p| sample(p, i, bpc));
                [rgb[i * 3], rgb[i * 3 + 1], rgb[i * 3 + 2], a]
            });
        }
    }
    common::raster_from_straight(rect, ctx.depth, |i| {
        let a = alpha.map_or(1.0, |p| sample(p, i, bpc));
        match ctx.mode {
            PsdMode::Gray | PsdMode::Indexed => {
                let g = sample(color[0], i, bpc);
                [g, g, g, a]
            }
            PsdMode::Rgb => [
                sample(color[0], i, bpc),
                sample(color[1], i, bpc),
                sample(color[2], i, bpc),
                a,
            ],
            PsdMode::Lab => {
                let l = match bpc {
                    1 | 2 => sample(color[0], i, bpc) * 100.0,
                    _ => sample(color[0], i, bpc),
                };
                let lab_a = sample_lab_ab(color[1], i, bpc);
                let lab_b = sample_lab_ab(color[2], i, bpc);
                let rgb = ctx.lab.from_lab([l, lab_a, lab_b]);
                [rgb[0], rgb[1], rgb[2], a]
            }
            PsdMode::Cmyk => {
                // PSD stores CMYK channels inverted (0 = full ink, 1 = no ink).
                let ink = [
                    1.0 - sample(color[0], i, bpc),
                    1.0 - sample(color[1], i, bpc),
                    1.0 - sample(color[2], i, bpc),
                    1.0 - sample(color[3], i, bpc),
                ];
                let rgb = cmyk_to_rgb(ink);
                [rgb[0], rgb[1], rgb[2], a]
            }
        }
    })
}

fn make_item(
    rec: Record,
    planes: Vec<(i16, IRect, Vec<u8>)>,
    ctx: &mut Ctx,
) -> EngineResult<Option<Flat>> {
    let mut props = Props::named(if rec.name.is_empty() {
        "Layer"
    } else {
        rec.name.as_str()
    });
    props.visible = rec.flags & 2 == 0;
    props.opacity = rec.opacity as f32 / 255.0;
    props.fill_opacity = rec.fill.map_or(1.0, |f| f as f32 / 255.0);
    props.blend = rec.blend.unwrap_or(BlendMode::Normal);
    props.clipped = rec.clipping != 0;
    props.locks = Locks {
        transparency: rec.locks & 1 != 0 || rec.flags & 1 != 0,
        pixels: rec.locks & 2 != 0,
        position: rec.locks & 4 != 0,
        all: rec.locks & 0x8000_0000 != 0,
    };
    if rec.blend.is_none() && !rec.pass_through {
        ctx.warnings
            .layer("Unknown blend modes were replaced by Normal", &props.name);
    }
    let bpc = ctx.bpc;
    if let Some(info) = &rec.mask {
        let real = planes.iter().any(|(i, _, _)| *i == -3);
        // A mask Photoshop rendered from the vector mask is not a user mask.
        let rendered = !real && info.flags & 8 != 0 && rec.vmsk.is_some();
        let (id, default, mflags) = match info.real {
            Some((_, d, f)) if real => (-3, d, f),
            _ => (-2, info.default, info.flags),
        };
        if let Some((_, rect, plane)) = planes
            .iter()
            .find(|(i, _, _)| *i == id)
            .filter(|_| !rendered)
        {
            let mut grid = MaskGrid::new(if default >= 128 { 255 } else { 0 });
            let values: Vec<u8> = (0..rect.area() as usize)
                .map(|i| (sample(plane, i, bpc).clamp(0.0, 1.0) * 255.0).round() as u8)
                .collect();
            grid.write_u8(*rect, &values, |_, v| v);
            props.mask = Some(LayerMask {
                grid,
                offset: (0, 0),
                enabled: mflags & 2 == 0,
                linked: true,
                density: info.density.map_or(1.0, |d| d as f32 / 255.0),
                feather: info
                    .feather
                    .filter(|f| f.is_finite())
                    .map_or(0.0, |f| f.clamp(0.0, 1000.0) as f32),
            });
        }
    }
    if let Some(v) = &rec.vmsk {
        let flags = u32::from_be_bytes([v[4], v[5], v[6], v[7]]);
        let read = crate::psd_paths::read(&v[8..], ctx.size.0, ctx.size.1);
        if read.dropped {
            ctx.warnings
                .layer("Parts of vector masks could not be read", &props.name);
        }
        // An empty path whose initial fill covers everything reveals all.
        let invert = (flags & 1 != 0) ^ (read.fill_all && read.path.is_empty());
        let mut vm = VectorMask::new(read.path, invert);
        vm.linked = flags & 2 == 0;
        vm.enabled = flags & 4 == 0;
        if let Some(info) = &rec.mask {
            vm.density = info.vector_density.map_or(1.0, |d| d as f32 / 255.0);
            vm.feather = info
                .vector_feather
                .filter(|f| f.is_finite())
                .map_or(0.0, |f| f.clamp(0.0, 1000.0) as f32);
        }
        props.vector_mask = Some(vm);
    }
    match rec.artboard {
        Some(Ok(a)) => props.artboard = Some(a),
        Some(Err(())) => ctx.warnings.layer(
            "An artboard could not be read and was opened as a group",
            &props.name,
        ),
        None => {}
    }
    match rec.section {
        Some(3) => return Ok(Some(Flat::Divider)),
        Some(1 | 2) => {
            return Ok(Some(Flat::GroupEnd(
                props,
                rec.section == Some(1),
                rec.pass_through,
            )));
        }
        _ => {}
    }
    for key in &rec.keys {
        match key {
            b"tySh" => ctx
                .warnings
                .layer("Text layers were imported as pixels", &props.name),
            b"SoLd" | b"PlLd" | b"SoLE" => ctx
                .warnings
                .layer("Smart objects were imported as pixels", &props.name),
            b"lfx2" | b"lrFX" | b"lmfx" => ctx.warnings.layer(
                "Layer styles were not imported (only their effect on the flattened image is lost)",
                &props.name,
            ),
            _ => {}
        }
    }
    let need = ctx.mode.color_channels();
    let color: Vec<&[u8]> = (0..need as i16)
        .filter_map(|c| {
            planes
                .iter()
                .find(|(i, _, _)| *i == c)
                .map(|(_, _, p)| p.as_slice())
        })
        .collect();
    let alpha = planes
        .iter()
        .find(|(i, _, _)| *i == -1)
        .map(|(_, _, p)| p.as_slice());
    let adjustment = rec.keys.iter().any(|k| ADJUSTMENT_KEYS.contains(&k));
    if adjustment && (rec.rect.is_empty() || color.is_empty()) {
        ctx.warnings
            .layer("Adjustment and fill layers are not imported", &props.name);
        return Ok(None);
    }
    let rc = if rec.rect.is_empty() || color.len() < need {
        engine_document::layer::RasterContent::new(ctx.depth)
    } else {
        planes_to_raster(rec.rect, &color, alpha, ctx)?
    };
    let kind = if let Some(tysh) = &rec.tysh {
        match crate::psd_text::read(tysh, rc) {
            Some(tc) => NodeKind::Text(Box::new(tc)),
            None => {
                ctx.warnings
                    .layer("Text layers were imported as pixels", &props.name);
                let fallback = if rec.rect.is_empty() || color.len() < need {
                    engine_document::layer::RasterContent::new(ctx.depth)
                } else {
                    planes_to_raster(rec.rect, &color, alpha, ctx)?
                };
                NodeKind::Pixels(fallback)
            }
        }
    } else {
        NodeKind::Pixels(rc)
    };
    Ok(Some(Flat::Layer(Node { props, kind })))
}

/// Rebuilds the group hierarchy from the bottom-to-top record list, where a
/// group is a divider record, its children, then the group record itself.
fn build_tree(flat: Vec<Flat>, warnings: &mut Warnings) -> Vec<Node> {
    let mut stack: Vec<Vec<Node>> = vec![Vec::new()];
    for item in flat {
        match item {
            Flat::Divider => stack.push(Vec::new()),
            Flat::GroupEnd(props, expanded, pass_through) => {
                let children = if stack.len() > 1 {
                    stack.pop().unwrap_or_default()
                } else {
                    Vec::new()
                };
                if let Some(top) = stack.last_mut() {
                    top.push(Node {
                        props,
                        kind: NodeKind::Group {
                            children,
                            pass_through,
                            expanded,
                        },
                    });
                }
            }
            Flat::Layer(node) => {
                if let Some(top) = stack.last_mut() {
                    top.push(node);
                }
            }
        }
    }
    while stack.len() > 1 {
        let orphans = stack.pop().unwrap_or_default();
        warnings.note(
            "The layer group structure was incomplete; some layers were moved out of their group.",
        );
        if let Some(top) = stack.last_mut() {
            top.extend(orphans);
        }
    }
    stack.pop().unwrap_or_default()
}

/// Decodes the planes `wanted` (ascending channel indices) of the image
/// data section.
fn read_planes(
    c: &mut Cur,
    width: u32,
    height: u32,
    channels: usize,
    wanted: impl IntoIterator<Item = usize>,
    ctx: &Ctx,
) -> EngineResult<Vec<Vec<u8>>> {
    let wanted: Vec<usize> = wanted.into_iter().collect();
    let (w, h) = (width as usize, height as usize);
    let row = w * ctx.bpc;
    let plane = row * h;
    if plane > ctx.limits.max_entry_bytes {
        return Err(err("image is too large"));
    }
    if wanted.iter().any(|&i| i >= channels) || !wanted.is_sorted() {
        return Err(err("invalid channel index"));
    }
    let compression = c.u16()?;
    let mut planes: Vec<Vec<u8>> = Vec::with_capacity(wanted.len());
    match compression {
        0 => {
            let mut next = 0;
            for &i in &wanted {
                c.skip((i - next) * plane)?;
                planes.push(c.take(plane)?.to_vec());
                next = i + 1;
            }
        }
        1 => {
            let mut counts = Vec::with_capacity(channels * h);
            for _ in 0..channels * h {
                counts.push(if ctx.psb {
                    c.u32()? as usize
                } else {
                    c.u16()? as usize
                });
            }
            let mut next = 0;
            for &ch in &wanted {
                let skip: usize = counts[next * h..ch * h].iter().sum();
                c.skip(skip)?;
                let mut out = Vec::with_capacity(plane);
                for n in &counts[ch * h..(ch + 1) * h] {
                    let packed = c.take(*n)?;
                    out.extend(
                        packbits::unpack(packed, row).ok_or_else(|| err("corrupt RLE data"))?,
                    );
                }
                planes.push(out);
                next = ch + 1;
            }
        }
        2 | 3 => {
            let last = wanted.last().map_or(0, |i| i + 1);
            let all = miniz_oxide::inflate::decompress_to_vec_zlib_with_limit(
                &c.d[c.p..],
                plane * channels,
            )
            .map_err(|_| err("corrupt ZIP image data"))?;
            if all.len() < plane * last {
                return Err(err("ZIP image data is truncated"));
            }
            for &ch in &wanted {
                let mut p = all[ch * plane..(ch + 1) * plane].to_vec();
                if compression == 3 {
                    unpredict(&mut p, w, ctx.bpc);
                }
                planes.push(p);
            }
        }
        n => return Err(err(format!("unknown image compression {n}"))),
    }
    Ok(planes)
}

/// The flattened image as an opaque "Background" layer.
fn merged_node(width: u32, height: u32, planes: Vec<Vec<u8>>, ctx: &Ctx) -> EngineResult<Node> {
    let rect = IRect::new(0, 0, width as i32, height as i32);
    let slices: Vec<&[u8]> = planes.iter().map(Vec::as_slice).collect();
    let rc = planes_to_raster(rect, &slices, None, ctx)?;
    Ok(Node {
        props: Props::named("Background"),
        kind: NodeKind::Pixels(rc),
    })
}

// ---------------------------------------------------------------- writing

/// One channel being encoded row by row: RLE for 8-bit, raw for 16-bit.
struct ChannelEnc {
    rle: bool,
    counts: Vec<u16>,
    data: Vec<u8>,
}

impl ChannelEnc {
    fn new(rle: bool) -> Self {
        ChannelEnc {
            rle,
            counts: Vec::new(),
            data: Vec::new(),
        }
    }
    fn push_row(&mut self, row: &[u8]) {
        if self.rle {
            let before = self.data.len();
            packbits::pack(row, &mut self.data);
            self.counts.push((self.data.len() - before) as u16);
        } else {
            self.data.extend_from_slice(row);
        }
    }
    /// Layer channel data: compression, row counts (RLE) and data.
    fn finish(self) -> Vec<u8> {
        if self.counts.is_empty() && self.data.is_empty() {
            return vec![0, 0];
        }
        let mut out = Vec::with_capacity(2 + self.counts.len() * 2 + self.data.len());
        out.extend_from_slice(&(self.rle as u16).to_be_bytes());
        for n in &self.counts {
            out.extend_from_slice(&n.to_be_bytes());
        }
        out.extend_from_slice(&self.data);
        out
    }
}

fn put_sample(row: &mut Vec<u8>, v: f32, bpc: usize) {
    if bpc == 1 {
        row.push(f32_to_u8(v));
    } else {
        row.extend_from_slice(&f32_to_u16(v).to_be_bytes());
    }
}

fn put_lab_ab(row: &mut Vec<u8>, v: f32, bpc: usize) {
    if bpc == 1 {
        row.push((v + 128.0).clamp(0.0, 255.0).round() as u8);
    } else {
        let u = ((v + 128.0) * 256.0).clamp(0.0, 65535.0).round() as u16;
        row.extend_from_slice(&u.to_be_bytes());
    }
}

/// Encodes color channels (per `out_mode`) and alpha of `rect`, rendered band
/// by band by `render` as straight RGBA (`rect.w` pixels per row).
fn encode_planes(
    rect: IRect,
    bpc: usize,
    out_mode: PsdMode,
    space: ColorSpace,
    cmyk: CmykSettings,
    mut render: impl FnMut(IRect) -> EngineResult<engine_core::buffer::ImageBuf>,
) -> EngineResult<(Vec<ChannelEnc>, ChannelEnc)> {
    let ncolor = out_mode.color_channels();
    let mut color: Vec<ChannelEnc> = (0..ncolor).map(|_| ChannelEnc::new(bpc == 1)).collect();
    let mut alpha = ChannelEnc::new(bpc == 1);
    let lab = LabConverter::new(space);
    let w = rect.w as usize;
    let mut rows: Vec<Vec<u8>> = (0..ncolor).map(|_| Vec::with_capacity(w * bpc)).collect();
    let mut arow = Vec::with_capacity(w * bpc);
    for band in common::bands(rect) {
        let buf = render(band)?;
        for r in buf.data.chunks_exact(w * 4) {
            for row in &mut rows {
                row.clear();
            }
            arow.clear();
            for px in r.chunks_exact(4) {
                match out_mode {
                    PsdMode::Gray | PsdMode::Indexed => {
                        put_sample(&mut rows[0], px[0], bpc);
                    }
                    PsdMode::Rgb => {
                        put_sample(&mut rows[0], px[0], bpc);
                        put_sample(&mut rows[1], px[1], bpc);
                        put_sample(&mut rows[2], px[2], bpc);
                    }
                    PsdMode::Lab => {
                        let v = lab.to_lab([px[0], px[1], px[2]]);
                        put_sample(&mut rows[0], (v[0] / 100.0).clamp(0.0, 1.0), bpc);
                        put_lab_ab(&mut rows[1], v[1], bpc);
                        put_lab_ab(&mut rows[2], v[2], bpc);
                    }
                    PsdMode::Cmyk => {
                        let ink = rgb_to_cmyk([px[0], px[1], px[2]], cmyk);
                        for (c, row) in rows.iter_mut().enumerate() {
                            put_sample(row, 1.0 - ink[c], bpc);
                        }
                    }
                }
                put_sample(&mut arow, px[3], bpc);
            }
            for (enc, row) in color.iter_mut().zip(&rows) {
                enc.push_row(row);
            }
            alpha.push_row(&arow);
        }
    }
    Ok((color, alpha))
}

fn encode_mask(layer: &Layer, rect: IRect, bpc: usize) -> EngineResult<Vec<u8>> {
    let mut enc = ChannelEnc::new(bpc == 1);
    let mut row = Vec::new();
    for band in common::bands(rect) {
        let values =
            common::mask_coverage(layer, band)?.unwrap_or_else(|| vec![1.0; band.area() as usize]);
        for r in values.chunks_exact(rect.w as usize) {
            row.clear();
            for v in r {
                put_sample(&mut row, *v, bpc);
            }
            enc.push_row(&row);
        }
    }
    Ok(enc.finish())
}

/// Encodes a document-space mask over `rect`, row by row.
fn encode_grid(grid: &MaskGrid, rect: IRect, bpc: usize) -> EngineResult<ChannelEnc> {
    let mut enc = ChannelEnc::new(bpc == 1);
    let mut row = Vec::with_capacity(rect.w as usize * bpc);
    for band in common::bands(rect) {
        let mut b = engine_core::buffer::MaskBuf::new(band, 0.0)?;
        grid.read_into(&mut b, (0, 0));
        for r in b.data.chunks_exact(rect.w as usize) {
            row.clear();
            for v in r {
                put_sample(&mut row, *v, bpc);
            }
            enc.push_row(&row);
        }
    }
    Ok(enc)
}

/// Name (1006 and 1045) and display (1077) resources of the alpha channels.
fn channel_resources(alphas: &[AlphaChannel]) -> (Vec<u8>, Vec<u8>, Vec<u8>) {
    let mut pascal = Vec::new();
    let mut unicode = Vec::new();
    let mut display = 1u32.to_be_bytes().to_vec();
    for a in alphas {
        let bytes: Vec<u8> = a
            .name
            .chars()
            .map(|c| if c.is_ascii() { c as u8 } else { b'?' })
            .take(255)
            .collect();
        pascal.push(bytes.len() as u8);
        pascal.extend_from_slice(&bytes);
        let units: Vec<u16> = a.name.encode_utf16().chain([0]).collect();
        unicode.extend_from_slice(&(units.len() as u32).to_be_bytes());
        for u in units {
            unicode.extend_from_slice(&u.to_be_bytes());
        }
        display.extend_from_slice(&0u16.to_be_bytes()); // RGB
        for c in a.color {
            display.extend_from_slice(&(c as u16 * 257).to_be_bytes());
        }
        display.extend_from_slice(&0u16.to_be_bytes());
        display
            .extend_from_slice(&((a.opacity.clamp(0.0, 1.0) * 100.0).round() as u16).to_be_bytes());
        display.push(0); // a plain alpha channel: the color shows masked areas
    }
    (pascal, unicode, display)
}

struct Rec {
    rect: IRect,
    channels: Vec<(i16, Vec<u8>)>,
    key: [u8; 4],
    opacity: u8,
    clipping: u8,
    flags: u8,
    mask: Option<(IRect, u8, u8)>,
    /// Mask parameters (flag byte and values); empty without any.
    mask_params: Vec<u8>,
    name: String,
    blocks: Vec<([u8; 4], Vec<u8>)>,
}

fn empty_channels(color_count: usize) -> Vec<(i16, Vec<u8>)> {
    (-1..color_count as i16)
        .map(|id| (id, vec![0, 0]))
        .collect()
}

fn unicode_name(name: &str) -> Vec<u8> {
    let units: Vec<u16> = name.encode_utf16().collect();
    let mut v = Vec::with_capacity(4 + units.len() * 2);
    v.extend_from_slice(&(units.len() as u32).to_be_bytes());
    for u in units {
        v.extend_from_slice(&u.to_be_bytes());
    }
    v
}

fn base_record(layer: &Layer, rect: IRect, key: [u8; 4], color_count: usize) -> Rec {
    let mut blocks = vec![(*b"luni", unicode_name(&layer.name))];
    if layer.fill_opacity < 1.0 {
        let v = (layer.fill_opacity.clamp(0.0, 1.0) * 255.0).round() as u8;
        blocks.push((*b"iOpa", vec![v, 0, 0, 0]));
    }
    let l = &layer.locks;
    let locks = (l.transparency as u32)
        | (l.pixels as u32) << 1
        | (l.position as u32) << 2
        | if l.all { 0x8000_0000 } else { 0 };
    if locks != 0 {
        blocks.push((*b"lspf", locks.to_be_bytes().to_vec()));
    }
    Rec {
        rect,
        channels: empty_channels(color_count),
        key,
        opacity: (layer.opacity.clamp(0.0, 1.0) * 255.0).round() as u8,
        clipping: layer.clipped as u8,
        flags: 0x08 | (l.transparency as u8) | if layer.visible { 0 } else { 2 },
        mask: None,
        mask_params: Vec::new(),
        name: layer.name.clone(),
        blocks,
    }
}

/// Saved paths as resources 2000–2997 named after them, and the work path
/// as resource 1025.
fn put_path_resources(res: &mut Vec<u8>, doc: &Document) {
    let (w, h) = (doc.width(), doc.height());
    let mut next = 2000u16;
    for p in doc.paths() {
        let id = if p.work {
            1025
        } else if next <= 2997 {
            next += 1;
            next - 1
        } else {
            continue;
        };
        let data = crate::psd_paths::write(&p.path, w, h, false);
        res.extend_from_slice(b"8BIM");
        res.extend_from_slice(&id.to_be_bytes());
        let name: Vec<u8> = if p.work {
            Vec::new()
        } else {
            p.name
                .chars()
                .map(|c| {
                    if c.is_ascii() && !c.is_ascii_control() {
                        c as u8
                    } else {
                        b'?'
                    }
                })
                .take(255)
                .collect()
        };
        res.push(name.len() as u8);
        res.extend_from_slice(&name);
        if name.len().is_multiple_of(2) {
            res.push(0);
        }
        res.extend_from_slice(&(data.len() as u32).to_be_bytes());
        res.extend_from_slice(&data);
        if data.len() % 2 == 1 {
            res.push(0);
        }
    }
}

fn section_block(kind: u32, key: Option<[u8; 4]>) -> ([u8; 4], Vec<u8>) {
    let mut v = kind.to_be_bytes().to_vec();
    if let Some(k) = key {
        v.extend_from_slice(b"8BIM");
        v.extend_from_slice(&k);
    }
    (*b"lsct", v)
}

/// The layer mask (channel −2) and the vector mask (`vmsk`, with its
/// density and feather as mask parameters).
fn add_mask(
    rec: &mut Rec,
    layer: &Layer,
    rect: IRect,
    bpc: usize,
    size: (u32, u32),
) -> EngineResult<()> {
    if let Some(vm) = &layer.vector_mask {
        // An empty path that reveals all is written as Photoshop does:
        // an initial fill of everything.
        let reveal = vm.invert && vm.path.is_empty();
        let flags =
            (vm.invert && !reveal) as u32 | (!vm.linked as u32) << 1 | (!vm.enabled as u32) << 2;
        let mut v = 3u32.to_be_bytes().to_vec();
        v.extend_from_slice(&flags.to_be_bytes());
        v.extend(crate::psd_paths::write(&vm.path, size.0, size.1, reveal));
        rec.blocks.push((*b"vmsk", v));
        let mut p = vec![0u8];
        if vm.density < 1.0 {
            p[0] |= 4;
            p.push((vm.density.clamp(0.0, 1.0) * 255.0).round() as u8);
        }
        if vm.feather > 0.0 {
            p[0] |= 8;
            p.extend_from_slice(&(vm.feather as f64).to_be_bytes());
        }
        if p[0] != 0 {
            rec.mask_params = p;
        }
    }
    let Some(mask) = &layer.mask else {
        return Ok(());
    };
    let default = if common::mask_default(mask) >= 128 {
        255
    } else {
        0
    };
    rec.channels.push((-2, encode_mask(layer, rect, bpc)?));
    rec.mask = Some((rect, default, if mask.enabled { 0 } else { 2 }));
    Ok(())
}

fn flatten(
    doc: &Document,
    list: &[OutLayer],
    bpc: usize,
    out_mode: PsdMode,
    cmyk: CmykSettings,
    recs: &mut Vec<Rec>,
) -> EngineResult<()> {
    let color_count = out_mode.color_channels();
    for item in list {
        let Some(layer) = doc.layer(item.id) else {
            continue;
        };
        match &item.kind {
            OutKind::Group { children } => {
                let mut divider = base_record(layer, IRect::EMPTY, *b"norm", color_count);
                divider.name = "</Layer group>".into();
                divider.blocks = vec![
                    (*b"luni", unicode_name("</Layer group>")),
                    section_block(3, None),
                ];
                divider.flags = 0x18 | if layer.visible { 0 } else { 2 };
                divider.opacity = 255;
                divider.clipping = 0;
                recs.push(divider);
                flatten(doc, children, bpc, out_mode, cmyk, recs)?;
                let (pass, expanded) = match layer.kind {
                    LayerKind::Group {
                        pass_through,
                        expanded,
                        ..
                    } => (pass_through, expanded),
                    _ => (false, true),
                };
                let key = if pass {
                    *b"pass"
                } else {
                    blend_key(layer.blend_mode)
                };
                let mut rec = base_record(layer, IRect::EMPTY, key, color_count);
                rec.flags |= 0x10;
                rec.blocks
                    .push(section_block(if expanded { 1 } else { 2 }, Some(key)));
                if let Some(a) = layer.artboard.filter(|_| layer.is_artboard()) {
                    rec.blocks.push((*b"artb", crate::psd_artboards::write(&a)));
                }
                add_mask(
                    &mut rec,
                    layer,
                    doc.canvas_rect(),
                    bpc,
                    (doc.width(), doc.height()),
                )?;
                recs.push(rec);
            }
            OutKind::Pixels { rect } => {
                let mut rec = base_record(layer, *rect, blend_key(layer.blend_mode), color_count);
                if !rect.is_empty() {
                    let (color, alpha) =
                        encode_planes(*rect, bpc, out_mode, doc.color_space, cmyk, |band| {
                            common::straight_pixels(doc, layer, band)
                        })?;
                    let mut ch = Vec::with_capacity(1 + color.len());
                    ch.push((-1, alpha.finish()));
                    for (idx, enc) in color.into_iter().enumerate() {
                        ch.push((idx as i16, enc.finish()));
                    }
                    rec.channels = ch;
                }
                if let LayerKind::Text(t) = &layer.kind {
                    rec.blocks
                        .push((*b"TySh", crate::psd_text::write(t, *rect)));
                }
                add_mask(&mut rec, layer, *rect, bpc, (doc.width(), doc.height()))?;
                recs.push(rec);
            }
        }
    }
    Ok(())
}

/// Writes an Indexed Color document: one channel of indices, the color
/// table in the color mode data, and no layers (Photoshop's indexed
/// documents have none). Alpha channels are not saved.
/// A flattened CMYK PSD (mode 4) of separated ink amounts: `ink` holds C,
/// M, Y and K (0–1) per pixel. PSD stores CMYK inverted (0 is full ink).
/// 8-bit channels are RLE compressed, 16-bit ones raw.
pub fn write_cmyk(
    width: u32,
    height: u32,
    dpi: f64,
    ink: &[f32],
    sixteen: bool,
    icc: Option<&[u8]>,
) -> Vec<u8> {
    let n = width as usize * height as usize;
    debug_assert_eq!(ink.len(), n * 4);
    let mut out = Vec::new();
    out.extend_from_slice(b"8BPS");
    out.extend_from_slice(&1u16.to_be_bytes());
    out.extend_from_slice(&[0; 6]);
    out.extend_from_slice(&4u16.to_be_bytes());
    out.extend_from_slice(&height.to_be_bytes());
    out.extend_from_slice(&width.to_be_bytes());
    out.extend_from_slice(&(if sixteen { 16u16 } else { 8 }).to_be_bytes());
    out.extend_from_slice(&4u16.to_be_bytes());
    out.extend_from_slice(&0u32.to_be_bytes()); // no color mode data
    let mut res = Vec::new();
    let mut resource = |id: u16, data: &[u8]| {
        res.extend_from_slice(b"8BIM");
        res.extend_from_slice(&id.to_be_bytes());
        res.extend_from_slice(&[0, 0]);
        res.extend_from_slice(&(data.len() as u32).to_be_bytes());
        res.extend_from_slice(data);
        if data.len() % 2 == 1 {
            res.push(0);
        }
    };
    let fixed = ((dpi.clamp(1.0, 30_000.0) * 65536.0).round() as u32).to_be_bytes();
    let mut resolution = Vec::with_capacity(16);
    for _ in 0..2 {
        resolution.extend_from_slice(&fixed);
        resolution.extend_from_slice(&1u16.to_be_bytes());
        resolution.extend_from_slice(&1u16.to_be_bytes());
    }
    resource(1005, &resolution);
    if let Some(icc) = icc {
        resource(1039, icc);
    }
    out.extend_from_slice(&(res.len() as u32).to_be_bytes());
    out.extend_from_slice(&res);
    out.extend_from_slice(&0u32.to_be_bytes()); // no layers
    let w = width as usize;
    if sixteen {
        out.extend_from_slice(&0u16.to_be_bytes());
        for c in 0..4 {
            for i in 0..n {
                let v = 65535 - f32_to_u16(ink[i * 4 + c]);
                out.extend_from_slice(&v.to_be_bytes());
            }
        }
    } else {
        let mut encs: Vec<ChannelEnc> = (0..4).map(|_| ChannelEnc::new(true)).collect();
        let mut row = Vec::with_capacity(w);
        for y in 0..height as usize {
            for (c, enc) in encs.iter_mut().enumerate() {
                row.clear();
                row.extend((0..w).map(|x| 255 - f32_to_u8(ink[(y * w + x) * 4 + c])));
                enc.push_row(&row);
            }
        }
        out.extend_from_slice(&1u16.to_be_bytes());
        for enc in &encs {
            for c in &enc.counts {
                out.extend_from_slice(&c.to_be_bytes());
            }
        }
        for enc in &encs {
            out.extend_from_slice(&enc.data);
        }
    }
    out
}

fn write_indexed(
    doc: &Document,
    t: &IndexedColors,
    mut warnings: Warnings,
) -> EngineResult<Exported> {
    let (w, h) = (doc.width(), doc.height());
    let n = t.palette.len();
    if n + usize::from(t.transparency) > 256 {
        return Err(EngineError::Encode("invalid color table".into()));
    }
    if !doc.channels().is_empty() {
        warnings.note("Indexed color PSD files have no alpha channels; they were not saved.");
    }
    let mut out = Vec::new();
    out.extend_from_slice(b"8BPS");
    out.extend_from_slice(&1u16.to_be_bytes());
    out.extend_from_slice(&[0; 6]);
    out.extend_from_slice(&1u16.to_be_bytes());
    out.extend_from_slice(&h.to_be_bytes());
    out.extend_from_slice(&w.to_be_bytes());
    out.extend_from_slice(&8u16.to_be_bytes());
    out.extend_from_slice(&2u16.to_be_bytes());
    // The table: unused entries are black; the transparent one follows the colors.
    let mut table = [0u8; 768];
    for (i, c) in t.palette.iter().enumerate() {
        table[i] = c[0];
        table[256 + i] = c[1];
        table[512 + i] = c[2];
    }
    out.extend_from_slice(&768u32.to_be_bytes());
    out.extend_from_slice(&table);
    let mut res = Vec::new();
    let mut resource = |id: u16, data: &[u8]| {
        res.extend_from_slice(b"8BIM");
        res.extend_from_slice(&id.to_be_bytes());
        res.extend_from_slice(&[0, 0]);
        res.extend_from_slice(&(data.len() as u32).to_be_bytes());
        res.extend_from_slice(data);
        if data.len() % 2 == 1 {
            res.push(0);
        }
    };
    let fixed = ((doc.dpi.clamp(1.0, 30_000.0) * 65536.0).round() as u32).to_be_bytes();
    let mut resolution = Vec::with_capacity(16);
    for _ in 0..2 {
        resolution.extend_from_slice(&fixed);
        resolution.extend_from_slice(&1u16.to_be_bytes());
        resolution.extend_from_slice(&1u16.to_be_bytes());
    }
    resource(1005, &resolution);
    let count = n + usize::from(t.transparency);
    resource(1046, &(count as u16).to_be_bytes());
    if t.transparency {
        resource(1047, &(n as u16).to_be_bytes());
    }
    put_path_resources(&mut res, doc);
    out.extend_from_slice(&(res.len() as u32).to_be_bytes());
    out.extend_from_slice(&res);
    out.extend_from_slice(&0u32.to_be_bytes()); // no layers
    // Indices of the composite, which the mode keeps on the table.
    let mut enc = ChannelEnc::new(true);
    let mut memo: std::collections::HashMap<[u8; 3], u8> = std::collections::HashMap::new();
    let canvas = doc.canvas_rect();
    for band in common::bands(canvas) {
        let mut b = composite_region(doc, band, &CompositeOptions::default())?;
        b.unpremultiply();
        for r in b.data.chunks_exact(canvas.w as usize * 4) {
            let row: Vec<u8> = r
                .chunks_exact(4)
                .map(|p| {
                    if t.transparency && p[3] < 0.5 {
                        return n as u8;
                    }
                    let c = [f32_to_u8(p[0]), f32_to_u8(p[1]), f32_to_u8(p[2])];
                    *memo
                        .entry(c)
                        .or_insert_with(|| engine_document::mode::nearest(&t.palette, c))
                })
                .collect();
            enc.push_row(&row);
        }
    }
    out.extend_from_slice(&1u16.to_be_bytes());
    for c in &enc.counts {
        out.extend_from_slice(&c.to_be_bytes());
    }
    out.extend_from_slice(&enc.data);
    Ok(Exported {
        bytes: out,
        warnings: warnings.finish(),
    })
}

fn put_rect(out: &mut Vec<u8>, r: IRect) {
    let (t, l, b, rt) = if r.is_empty() {
        (0, 0, 0, 0)
    } else {
        (r.y, r.x, r.bottom(), r.right())
    };
    for v in [t, l, b, rt] {
        out.extend_from_slice(&v.to_be_bytes());
    }
}

fn write_record(out: &mut Vec<u8>, r: &Rec) {
    put_rect(out, r.rect);
    out.extend_from_slice(&(r.channels.len() as u16).to_be_bytes());
    for (id, data) in &r.channels {
        out.extend_from_slice(&id.to_be_bytes());
        out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    }
    out.extend_from_slice(b"8BIM");
    out.extend_from_slice(&r.key);
    out.extend_from_slice(&[r.opacity, r.clipping, r.flags, 0]);
    let mut extra = Vec::new();
    // Mask data: rectangle, default, flags, then the parameters (bit 4),
    // padded to four bytes. Without a layer mask, only vector mask
    // parameters need it.
    let params = !r.mask_params.is_empty();
    if params || r.mask.is_some() {
        let (rect, default, flags) = r.mask.unwrap_or((IRect::EMPTY, 255, 0));
        let mut m = Vec::new();
        put_rect(&mut m, rect);
        m.extend_from_slice(&[default, flags | if params { 0x10 } else { 0 }]);
        m.extend_from_slice(&r.mask_params);
        while m.len() % 4 != 0 {
            m.push(0);
        }
        extra.extend_from_slice(&(m.len() as u32).to_be_bytes());
        extra.extend_from_slice(&m);
    } else {
        extra.extend_from_slice(&0u32.to_be_bytes());
    }
    extra.extend_from_slice(&0u32.to_be_bytes()); // blending ranges
    let pascal: Vec<u8> = r
        .name
        .chars()
        .map(|c| {
            if c.is_ascii() && !c.is_ascii_control() {
                c as u8
            } else {
                b'?'
            }
        })
        .take(255)
        .collect();
    extra.push(pascal.len() as u8);
    extra.extend_from_slice(&pascal);
    while extra.len() % 4 != 0 {
        extra.push(0);
    }
    for (key, data) in &r.blocks {
        extra.extend_from_slice(b"8BIM");
        extra.extend_from_slice(key);
        let padded = data.len() + data.len() % 2;
        extra.extend_from_slice(&(padded as u32).to_be_bytes());
        extra.extend_from_slice(data);
        if data.len() % 2 == 1 {
            extra.push(0);
        }
    }
    out.extend_from_slice(&(extra.len() as u32).to_be_bytes());
    out.extend_from_slice(&extra);
}

/// Writes the document as a layered PSD.
pub fn write(doc: &Document) -> EngineResult<Exported> {
    let (w, h) = (doc.width(), doc.height());
    if w > 30_000 || h > 30_000 {
        return Err(EngineError::Encode(
            "PSD supports at most 30 000 × 30 000 pixels; export TIFF or save a project instead"
                .into(),
        ));
    }
    let mut warnings = Warnings::default();
    if let ImageMode::Indexed(t) = doc.mode() {
        return write_indexed(doc, t, warnings);
    }
    let (out_mode, cmyk_settings) = match doc.mode() {
        ImageMode::Grayscale => (PsdMode::Gray, CmykSettings::default()),
        ImageMode::Duotone(_) => {
            warnings
                .note("Duotone inks are not saved in PSD files; the image was saved as Grayscale.");
            (PsdMode::Gray, CmykSettings::default())
        }
        ImageMode::Lab => (PsdMode::Lab, CmykSettings::default()),
        ImageMode::Cmyk(s) => (PsdMode::Cmyk, *s),
        ImageMode::Rgb | ImageMode::Indexed(_) => (PsdMode::Rgb, CmykSettings::default()),
    };
    let bpc = match doc.depth() {
        BitDepth::U8 => 1,
        BitDepth::U16 => 2,
        BitDepth::F32 => {
            warnings.note("32-bit float data was converted to 16 bits per channel.");
            2
        }
    };
    let tree = common::collect(doc, &mut warnings, true);
    let mut recs = Vec::new();
    flatten(doc, &tree, bpc, out_mode, cmyk_settings, &mut recs)?;
    if recs.len() > i16::MAX as usize {
        return Err(EngineError::Encode("too many layers for PSD".into()));
    }
    // PSD holds at most 56 channels total (color + composite transparency +
    // extra alpha channels).
    let color = out_mode.color_channels() as u16;
    let max_alphas = (56usize).saturating_sub(color as usize + 1);
    let alphas = &doc.channels()[..doc.channels().len().min(max_alphas)];
    if alphas.len() < doc.channels().len() {
        warnings.note(format!(
            "PSD holds at most {max_alphas} alpha channels in this color mode; the others were not saved."
        ));
    }

    let mut out = Vec::new();
    out.extend_from_slice(b"8BPS");
    out.extend_from_slice(&1u16.to_be_bytes());
    out.extend_from_slice(&[0; 6]);
    out.extend_from_slice(&(color + 1 + alphas.len() as u16).to_be_bytes());
    out.extend_from_slice(&h.to_be_bytes());
    out.extend_from_slice(&w.to_be_bytes());
    out.extend_from_slice(&(bpc as u16 * 8).to_be_bytes());
    out.extend_from_slice(&out_mode.header_code().to_be_bytes());
    out.extend_from_slice(&0u32.to_be_bytes()); // color mode data

    let mut res = Vec::new();
    let mut resource = |id: u16, data: &[u8]| {
        res.extend_from_slice(b"8BIM");
        res.extend_from_slice(&id.to_be_bytes());
        res.extend_from_slice(&[0, 0]);
        res.extend_from_slice(&(data.len() as u32).to_be_bytes());
        res.extend_from_slice(data);
        if data.len() % 2 == 1 {
            res.push(0);
        }
    };
    let fixed = ((doc.dpi.clamp(1.0, 30_000.0) * 65536.0).round() as u32).to_be_bytes();
    let mut resolution = Vec::with_capacity(16);
    for _ in 0..2 {
        resolution.extend_from_slice(&fixed);
        resolution.extend_from_slice(&1u16.to_be_bytes());
        resolution.extend_from_slice(&1u16.to_be_bytes());
    }
    resource(1005, &resolution);
    // The document's own profile, or one generated for its working space:
    // without one, readers would assume their own working space. Lab and
    // analytical CMYK documents omit RGB profiles.
    match out_mode {
        PsdMode::Gray => {
            let rgb = doc.metadata.icc_profile.as_deref().map(|v| v.as_slice());
            if let Ok(icc) = engine_color::icc::gray_profile_bytes(doc.color_space, rgb) {
                resource(1039, &icc);
            }
        }
        PsdMode::Rgb => {
            if let Some(icc) = &doc.metadata.icc_profile {
                resource(1039, icc);
            } else if let Ok(icc) = engine_color::icc::profile_bytes(doc.color_space) {
                resource(1039, &icc);
            }
        }
        PsdMode::Lab | PsdMode::Cmyk | PsdMode::Indexed => {}
    }
    if !alphas.is_empty() {
        let (pascal, unicode, display) = channel_resources(alphas);
        resource(1006, &pascal);
        resource(1045, &unicode);
        resource(1077, &display);
    }
    put_path_resources(&mut res, doc);
    out.extend_from_slice(&(res.len() as u32).to_be_bytes());
    out.extend_from_slice(&res);

    if recs.is_empty() {
        out.extend_from_slice(&0u32.to_be_bytes());
    } else {
        let mut info = Vec::new();
        // Negative count: the first alpha channel of the image data is the
        // transparency of the flattened composite.
        info.extend_from_slice(&(-(recs.len() as i16)).to_be_bytes());
        for r in &recs {
            write_record(&mut info, r);
        }
        for r in &recs {
            for (_, data) in &r.channels {
                info.extend_from_slice(data);
            }
        }
        if info.len() % 2 == 1 {
            info.push(0);
        }
        let section_len = 4 + info.len() + 4;
        let too_big = || {
            EngineError::Encode("the document is too large for PSD (2 GiB layer data limit); save a project instead".into())
        };
        let section_len = u32::try_from(section_len).map_err(|_| too_big())?;
        out.extend_from_slice(&section_len.to_be_bytes());
        out.extend_from_slice(&(info.len() as u32).to_be_bytes());
        out.extend_from_slice(&info);
        out.extend_from_slice(&0u32.to_be_bytes()); // global layer mask info
    }

    // Flattened composite, used by readers that ignore layers. Photoshop
    // stores its color matted against white (c·a + 1 − a); readers remove
    // the white background using the alpha channel.
    let canvas = doc.canvas_rect();
    let (mut channels, alpha_enc) = encode_planes(
        canvas,
        bpc,
        out_mode,
        doc.color_space,
        cmyk_settings,
        |band| {
            let mut b = composite_region(doc, band, &CompositeOptions::default())?;
            for p in b.data.chunks_exact_mut(4) {
                let k = 1.0 - p[3];
                p[0] += k;
                p[1] += k;
                p[2] += k;
            }
            Ok(b)
        },
    )?;
    channels.push(alpha_enc);
    for a in alphas {
        channels.push(encode_grid(&a.mask, canvas, bpc)?);
    }
    out.extend_from_slice(&((bpc == 1) as u16).to_be_bytes());
    if bpc == 1 {
        for ch in &channels {
            for n in &ch.counts {
                out.extend_from_slice(&n.to_be_bytes());
            }
        }
    }
    for ch in &channels {
        out.extend_from_slice(&ch.data);
    }
    Ok(Exported {
        bytes: out,
        warnings: warnings.finish(),
    })
}
