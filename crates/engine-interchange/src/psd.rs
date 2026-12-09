//! Adobe Photoshop documents.
//!
//! Import: PSD and PSB, RGB and grayscale, 8/16/32 bits per channel, raw,
//! RLE (PackBits) and ZIP (with or without prediction) channel data, layer
//! groups, user masks (with density and feather), blend modes, opacity,
//! fill opacity, clipping, visibility and locks. Documents without layers
//! are read from the flattened image data. Text, smart objects and layer
//! styles arrive as their rendered pixels; adjustment and fill layers
//! without pixels are skipped. Each case is reported as a warning.
//!
//! Export: layered PSD (8 or 16 bits per channel) with groups, masks
//! (density and feather applied), blend modes, opacity, fill opacity,
//! clipping, visibility, locks and Unicode names, plus the flattened
//! composite (with alpha) that other readers display.

use crate::common::{
    self, Canvas, Exported, Imported, Limits, Node, NodeKind, OutKind, OutLayer, Props, Warnings,
};
use crate::packbits;
use engine_core::blend::BlendMode;
use engine_core::error::{EngineError, EngineResult};
use engine_core::geom::IRect;
use engine_core::mask::MaskGrid;
use engine_core::pixel::{BitDepth, f32_to_u8, f32_to_u16};
use engine_document::Document;
use engine_document::layer::{Layer, LayerKind, LayerMask, Locks};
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

struct Cur<'a> {
    d: &'a [u8],
    p: usize,
}

impl<'a> Cur<'a> {
    fn new(d: &'a [u8]) -> Self {
        Cur { d, p: 0 }
    }
    fn left(&self) -> usize {
        self.d.len() - self.p
    }
    fn take(&mut self, n: usize) -> EngineResult<&'a [u8]> {
        if n > self.left() {
            return Err(err("the file is truncated"));
        }
        let s = &self.d[self.p..self.p + n];
        self.p += n;
        Ok(s)
    }
    fn skip(&mut self, n: usize) -> EngineResult<()> {
        self.take(n).map(|_| ())
    }
    fn u8(&mut self) -> EngineResult<u8> {
        Ok(self.take(1)?[0])
    }
    fn u16(&mut self) -> EngineResult<u16> {
        let b = self.take(2)?;
        Ok(u16::from_be_bytes([b[0], b[1]]))
    }
    fn i16(&mut self) -> EngineResult<i16> {
        Ok(self.u16()? as i16)
    }
    fn u32(&mut self) -> EngineResult<u32> {
        let b = self.take(4)?;
        Ok(u32::from_be_bytes([b[0], b[1], b[2], b[3]]))
    }
    fn i32(&mut self) -> EngineResult<i32> {
        Ok(self.u32()? as i32)
    }
    fn f64(&mut self) -> EngineResult<f64> {
        let hi = self.u32()? as u64;
        let lo = self.u32()? as u64;
        Ok(f64::from_bits((hi << 32) | lo))
    }
    /// A 4-byte length, or 8 bytes when `long`.
    fn len(&mut self, long: bool) -> EngineResult<usize> {
        let v = if long {
            ((self.u32()? as u64) << 32) | self.u32()? as u64
        } else {
            self.u32()? as u64
        };
        usize::try_from(v).map_err(|_| err("length out of range"))
    }
    fn key(&mut self) -> EngineResult<[u8; 4]> {
        let b = self.take(4)?;
        Ok([b[0], b[1], b[2], b[3]])
    }
}

struct Ctx {
    psb: bool,
    /// Bytes per channel sample: 1, 2 or 4.
    bpc: usize,
    gray: bool,
    depth: BitDepth,
    limits: Limits,
    warnings: Warnings,
}

/// Reads a PSD or PSB file into a new document named `name`.
pub fn read(bytes: &[u8], name: &str, limits: &Limits) -> EngineResult<Imported> {
    let mut c = Cur::new(bytes);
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
    let gray = match mode {
        1 => true,
        3 => false,
        m => {
            let what = match m {
                0 => "Bitmap",
                2 => "Indexed color",
                4 => "CMYK",
                7 => "Multichannel",
                8 => "Duotone",
                9 => "Lab",
                _ => "This",
            };
            return Err(err(format!(
                "{what} color mode is not supported; convert the document to RGB or grayscale first"
            )));
        }
    };
    if channels < if gray { 1 } else { 3 } {
        return Err(err("missing color channels"));
    }
    let n = c.u32()? as usize;
    c.skip(n)?;

    // Image resources: resolution and ICC profile.
    let n = c.u32()? as usize;
    let mut res = Cur::new(c.take(n)?);
    let (mut dpi, mut icc) = (None, None);
    while res.left() >= 12 {
        res.skip(4)?;
        let id = res.u16()?;
        let name_len = res.u8()? as usize;
        res.skip(name_len + (name_len + 1) % 2)?;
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
            _ => {}
        }
    }

    let mut ctx = Ctx {
        psb,
        bpc: bits as usize / 8,
        gray,
        depth,
        limits: *limits,
        warnings: Warnings::default(),
    };

    let mut nodes = Vec::new();
    let n = c.len(psb)?;
    let mut lm = Cur::new(c.take(n)?);
    if lm.left() > 0 {
        let n = lm.len(psb)?;
        if n > 0 {
            nodes = read_layer_info(&mut Cur::new(lm.take(n)?), &mut ctx)?;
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
                nodes = read_layer_info(&mut Cur::new(data), &mut ctx)?;
            }
            while lm.left() > 0 && !lm.p.is_multiple_of(4) && lm.d[lm.p] == 0 {
                lm.p += 1;
            }
        }
    }
    if nodes.is_empty() {
        if channels > if gray { 1 } else { 3 } {
            ctx.warnings.note(
                "Extra channels (alpha or spot channels) of the flattened image were ignored.",
            );
        }
        nodes.push(read_merged(&mut c, width, height, channels, &ctx)?);
    }
    let document = common::build_document(
        Canvas {
            name,
            width,
            height,
            depth,
            dpi,
            icc,
        },
        nodes,
    )?;
    Ok(Imported {
        document,
        warnings: ctx.warnings.finish(),
    })
}

struct MaskInfo {
    rect: IRect,
    default: u8,
    flags: u8,
    real_rect: Option<IRect>,
    density: Option<u8>,
    feather: Option<f64>,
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
    let mut x = Cur::new(c.take(extra)?);

    let mask_len = x.u32()? as usize;
    let mut m = Cur::new(x.take(mask_len)?);
    let mask = if mask_len >= 20 {
        let rect = read_rect(&mut m, ctx)?;
        let default = m.u8()?;
        let mflags = m.u8()?;
        let (mut density, mut feather) = (None, None);
        if mflags & 0x10 != 0 && m.left() > 0 {
            let p = m.u8()?;
            if p & 1 != 0 {
                density = Some(m.u8()?);
            }
            if p & 2 != 0 {
                feather = Some(m.f64()?);
            }
            if p & 4 != 0 {
                m.skip(1)?;
            }
            if p & 8 != 0 {
                m.skip(8)?;
            }
        }
        let real_rect = if m.left() >= 18 {
            m.skip(2)?;
            Some(read_rect(&mut m, ctx)?)
        } else {
            None
        };
        Some(MaskInfo {
            rect,
            default,
            flags: mflags,
            real_rect,
            density,
            feather,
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
    let color_channels: i16 = if ctx.gray { 1 } else { 3 };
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
                -3 => rec.mask.as_ref().and_then(|m| m.real_rect),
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
            let mut c = Cur::new(body);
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
        let id = if planes.iter().any(|(i, _, _)| *i == -3) {
            -3
        } else {
            -2
        };
        if let Some((_, rect, plane)) = planes.iter().find(|(i, _, _)| *i == id) {
            let mut grid = MaskGrid::new(if info.default >= 128 { 255 } else { 0 });
            let values: Vec<u8> = (0..rect.area() as usize)
                .map(|i| (sample(plane, i, bpc).clamp(0.0, 1.0) * 255.0).round() as u8)
                .collect();
            grid.write_u8(*rect, &values, |_, v| v);
            props.mask = Some(LayerMask {
                grid,
                offset: (0, 0),
                enabled: info.flags & 2 == 0,
                linked: true,
                density: info.density.map_or(1.0, |d| d as f32 / 255.0),
                feather: info
                    .feather
                    .filter(|f| f.is_finite())
                    .map_or(0.0, |f| f.clamp(0.0, 1000.0) as f32),
            });
        }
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
            b"TySh" | b"tySh" => ctx
                .warnings
                .layer("Text layers were imported as pixels", &props.name),
            b"SoLd" | b"PlLd" | b"SoLE" => ctx
                .warnings
                .layer("Smart objects were imported as pixels", &props.name),
            b"lfx2" | b"lrFX" | b"lmfx" => ctx.warnings.layer(
                "Layer styles were not imported (only their effect on the flattened image is lost)",
                &props.name,
            ),
            b"vmsk" | b"vsms" => ctx.warnings.layer("Vector masks were ignored", &props.name),
            _ => {}
        }
    }
    let color: Vec<&[u8]> = if ctx.gray {
        planes
            .iter()
            .filter(|(i, _, _)| *i == 0)
            .map(|(_, _, p)| p.as_slice())
            .collect()
    } else {
        (0..3)
            .filter_map(|c| {
                planes
                    .iter()
                    .find(|(i, _, _)| *i == c)
                    .map(|(_, _, p)| p.as_slice())
            })
            .collect()
    };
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
    let rc = if rec.rect.is_empty() || color.len() < if ctx.gray { 1 } else { 3 } {
        engine_document::layer::RasterContent::new(ctx.depth)
    } else {
        common::raster_from_straight(rec.rect, ctx.depth, |i| {
            let a = alpha.map_or(1.0, |p| sample(p, i, bpc));
            if color.len() == 1 {
                let g = sample(color[0], i, bpc);
                [g, g, g, a]
            } else {
                [
                    sample(color[0], i, bpc),
                    sample(color[1], i, bpc),
                    sample(color[2], i, bpc),
                    a,
                ]
            }
        })?
    };
    Ok(Some(Flat::Layer(Node {
        props,
        kind: NodeKind::Pixels(rc),
    })))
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

fn read_merged(
    c: &mut Cur,
    width: u32,
    height: u32,
    channels: usize,
    ctx: &Ctx,
) -> EngineResult<Node> {
    let (w, h) = (width as usize, height as usize);
    let used = if ctx.gray { 1 } else { 3 };
    let row = w * ctx.bpc;
    let plane = row * h;
    if plane > ctx.limits.max_entry_bytes {
        return Err(err("image is too large"));
    }
    let compression = c.u16()?;
    let mut planes: Vec<Vec<u8>> = Vec::with_capacity(used);
    match compression {
        0 => {
            for _ in 0..used {
                planes.push(c.take(plane)?.to_vec());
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
            for ch in 0..used {
                let mut out = Vec::with_capacity(plane);
                for n in &counts[ch * h..(ch + 1) * h] {
                    let packed = c.take(*n)?;
                    out.extend(
                        packbits::unpack(packed, row).ok_or_else(|| err("corrupt RLE data"))?,
                    );
                }
                planes.push(out);
            }
        }
        2 | 3 => {
            let all = miniz_oxide::inflate::decompress_to_vec_zlib_with_limit(
                &c.d[c.p..],
                plane * channels,
            )
            .map_err(|_| err("corrupt ZIP image data"))?;
            if all.len() < plane * used {
                return Err(err("ZIP image data is truncated"));
            }
            for ch in 0..used {
                let mut p = all[ch * plane..(ch + 1) * plane].to_vec();
                if compression == 3 {
                    unpredict(&mut p, w, ctx.bpc);
                }
                planes.push(p);
            }
        }
        n => return Err(err(format!("unknown image compression {n}"))),
    }
    let bpc = ctx.bpc;
    let rect = IRect::new(0, 0, width as i32, height as i32);
    let rc = common::raster_from_straight(rect, ctx.depth, |i| {
        if planes.len() == 1 {
            let g = sample(&planes[0], i, bpc);
            [g, g, g, 1.0]
        } else {
            [
                sample(&planes[0], i, bpc),
                sample(&planes[1], i, bpc),
                sample(&planes[2], i, bpc),
                1.0,
            ]
        }
    })?;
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

/// Encodes R, G, B and A channels of `rect`, rendered band by band by
/// `render` as straight RGBA (`rect.w` pixels per row).
fn encode_rgba(
    rect: IRect,
    bpc: usize,
    mut render: impl FnMut(IRect) -> EngineResult<engine_core::buffer::ImageBuf>,
) -> EngineResult<[ChannelEnc; 4]> {
    let mut ch = [
        ChannelEnc::new(bpc == 1),
        ChannelEnc::new(bpc == 1),
        ChannelEnc::new(bpc == 1),
        ChannelEnc::new(bpc == 1),
    ];
    let w = rect.w as usize;
    let mut row = Vec::with_capacity(w * bpc);
    for band in common::bands(rect) {
        let buf = render(band)?;
        for r in buf.data.chunks_exact(w * 4) {
            for (c, enc) in ch.iter_mut().enumerate() {
                row.clear();
                for px in r.chunks_exact(4) {
                    put_sample(&mut row, px[c], bpc);
                }
                enc.push_row(&row);
            }
        }
    }
    Ok(ch)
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

struct Rec {
    rect: IRect,
    channels: Vec<(i16, Vec<u8>)>,
    key: [u8; 4],
    opacity: u8,
    clipping: u8,
    flags: u8,
    mask: Option<(IRect, u8, u8)>,
    name: String,
    blocks: Vec<([u8; 4], Vec<u8>)>,
}

fn empty_channels() -> Vec<(i16, Vec<u8>)> {
    [-1, 0, 1, 2]
        .into_iter()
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

fn base_record(layer: &Layer, rect: IRect, key: [u8; 4]) -> Rec {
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
        channels: empty_channels(),
        key,
        opacity: (layer.opacity.clamp(0.0, 1.0) * 255.0).round() as u8,
        clipping: layer.clipped as u8,
        flags: 0x08 | (l.transparency as u8) | if layer.visible { 0 } else { 2 },
        mask: None,
        name: layer.name.clone(),
        blocks,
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

fn add_mask(rec: &mut Rec, layer: &Layer, rect: IRect, bpc: usize) -> EngineResult<()> {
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

fn flatten(doc: &Document, list: &[OutLayer], bpc: usize, recs: &mut Vec<Rec>) -> EngineResult<()> {
    for item in list {
        let Some(layer) = doc.layer(item.id) else {
            continue;
        };
        match &item.kind {
            OutKind::Group { children } => {
                let mut divider = base_record(layer, IRect::EMPTY, *b"norm");
                divider.name = "</Layer group>".into();
                divider.blocks = vec![
                    (*b"luni", unicode_name("</Layer group>")),
                    section_block(3, None),
                ];
                divider.flags = 0x18 | if layer.visible { 0 } else { 2 };
                divider.opacity = 255;
                divider.clipping = 0;
                recs.push(divider);
                flatten(doc, children, bpc, recs)?;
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
                let mut rec = base_record(layer, IRect::EMPTY, key);
                rec.flags |= 0x10;
                rec.blocks
                    .push(section_block(if expanded { 1 } else { 2 }, Some(key)));
                add_mask(&mut rec, layer, doc.canvas_rect(), bpc)?;
                recs.push(rec);
            }
            OutKind::Pixels { rect } => {
                let mut rec = base_record(layer, *rect, blend_key(layer.blend_mode));
                if !rect.is_empty() {
                    let [r, g, b, a] =
                        encode_rgba(*rect, bpc, |band| common::straight_pixels(doc, layer, band))?;
                    rec.channels = vec![
                        (-1, a.finish()),
                        (0, r.finish()),
                        (1, g.finish()),
                        (2, b.finish()),
                    ];
                }
                add_mask(&mut rec, layer, *rect, bpc)?;
                recs.push(rec);
            }
        }
    }
    Ok(())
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
    match r.mask {
        Some((rect, default, flags)) => {
            extra.extend_from_slice(&20u32.to_be_bytes());
            put_rect(&mut extra, rect);
            extra.extend_from_slice(&[default, flags, 0, 0]);
        }
        None => extra.extend_from_slice(&0u32.to_be_bytes()),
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
    let bpc = match doc.depth() {
        BitDepth::U8 => 1,
        BitDepth::U16 => 2,
        BitDepth::F32 => {
            warnings.note("32-bit float data was converted to 16 bits per channel.");
            2
        }
    };
    let tree = common::collect(doc, &mut warnings);
    let mut recs = Vec::new();
    flatten(doc, &tree, bpc, &mut recs)?;
    if recs.len() > i16::MAX as usize {
        return Err(EngineError::Encode("too many layers for PSD".into()));
    }

    let mut out = Vec::new();
    out.extend_from_slice(b"8BPS");
    out.extend_from_slice(&1u16.to_be_bytes());
    out.extend_from_slice(&[0; 6]);
    out.extend_from_slice(&4u16.to_be_bytes());
    out.extend_from_slice(&h.to_be_bytes());
    out.extend_from_slice(&w.to_be_bytes());
    out.extend_from_slice(&(bpc as u16 * 8).to_be_bytes());
    out.extend_from_slice(&3u16.to_be_bytes());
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
    // without one, readers would assume their own working space.
    if let Some(icc) = &doc.metadata.icc_profile {
        resource(1039, icc);
    } else if let Ok(icc) = engine_color::icc::profile_bytes(doc.color_space) {
        resource(1039, &icc);
    }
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
    let channels = encode_rgba(canvas, bpc, |band| {
        let mut b = composite_region(doc, band, &CompositeOptions::default())?;
        for p in b.data.chunks_exact_mut(4) {
            let k = 1.0 - p[3];
            p[0] += k;
            p[1] += k;
            p[2] += k;
        }
        Ok(b)
    })?;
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
