//! Image file detection, decoding and encoding.
//!
//! * Formats are identified from file signatures ([`sniff`]); extensions and
//!   MIME types supplied by the browser are never trusted.
//! * Decoding enforces dimension and allocation limits before pixel data is
//!   allocated, applies EXIF orientation and extracts ICC/EXIF blocks.
//! * Encoding reports every lossy conversion (bit depth reduction, alpha
//!   flattening, palette quantization) as a warning for the user.
//!
//! Supported natively: PNG, JPEG, WebP (lossless encode), BMP, GIF (first
//! frame), TIFF, OpenEXR and DNG camera raw ([`dng`]). AVIF/HEIF/JPEG XL
//! are detected so the frontend can fall back to the browser's decoder
//! where available.

pub mod dng;
mod exr_header;
pub mod raw;

use engine_core::error::{EngineError, EngineResult};
use engine_core::pixel::{BitDepth, Rgba};
use image::{DynamicImage, ImageDecoder, ImageEncoder, ImageReader, Limits};
use serde::{Deserialize, Serialize};
use std::io::Cursor;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Format {
    Png,
    Jpeg,
    Webp,
    Bmp,
    Gif,
    Tiff,
    Exr,
    Psd,
    Rvl,
    Avif,
    Heif,
    Jxl,
    Svg,
    Ora,
    Dng,
    Raw,
    Unknown,
}

impl Format {
    pub fn mime(self) -> &'static str {
        match self {
            Format::Png => "image/png",
            Format::Jpeg => "image/jpeg",
            Format::Webp => "image/webp",
            Format::Bmp => "image/bmp",
            Format::Gif => "image/gif",
            Format::Tiff => "image/tiff",
            Format::Exr => "image/x-exr",
            Format::Psd => "image/vnd.adobe.photoshop",
            Format::Rvl => "application/x-rasterveil",
            Format::Avif => "image/avif",
            Format::Heif => "image/heif",
            Format::Jxl => "image/jxl",
            Format::Svg => "image/svg+xml",
            Format::Ora => "image/openraster",
            Format::Dng => "image/x-adobe-dng",
            Format::Raw => "image/x-raw",
            Format::Unknown => "application/octet-stream",
        }
    }

    /// Whether exported files of this format can embed an ICC profile.
    pub fn carries_icc(self) -> bool {
        matches!(
            self,
            Format::Png | Format::Jpeg | Format::Webp | Format::Tiff
        )
    }

    pub fn extension(self) -> &'static str {
        match self {
            Format::Png => "png",
            Format::Jpeg => "jpg",
            Format::Webp => "webp",
            Format::Bmp => "bmp",
            Format::Gif => "gif",
            Format::Tiff => "tif",
            Format::Exr => "exr",
            Format::Psd => "psd",
            Format::Rvl => "rvl",
            Format::Avif => "avif",
            Format::Heif => "heic",
            Format::Jxl => "jxl",
            Format::Svg => "svg",
            Format::Ora => "ora",
            Format::Dng => "dng",
            Format::Raw => "raw",
            Format::Unknown => "bin",
        }
    }

    /// Whether [`decode`] can read this format.
    pub fn decodable(self) -> bool {
        matches!(
            self,
            Format::Png
                | Format::Jpeg
                | Format::Webp
                | Format::Bmp
                | Format::Gif
                | Format::Tiff
                | Format::Exr
                | Format::Dng
                | Format::Raw
        )
    }
}

/// Native project magic (see `docs/file-formats/rvl.md`).
pub const RVL_MAGIC: &[u8; 8] = b"RVLPROJ\0";

/// Identifies a file by its leading bytes.
pub fn sniff(b: &[u8]) -> Format {
    let starts = |p: &[u8]| b.len() >= p.len() && &b[..p.len()] == p;
    if starts(b"\x89PNG\r\n\x1a\n") {
        Format::Png
    } else if starts(&[0xFF, 0xD8, 0xFF]) {
        Format::Jpeg
    } else if b.len() >= 12 && &b[0..4] == b"RIFF" && &b[8..12] == b"WEBP" {
        Format::Webp
    } else if starts(b"BM") && b.len() >= 26 {
        Format::Bmp
    } else if starts(b"GIF87a") || starts(b"GIF89a") {
        Format::Gif
    } else if starts(b"FUJIFILMCCD-RAW ")
        || starts(b"IIRO")
        || starts(b"IIRS")
        || starts(b"II\x55\x00")
    {
        Format::Raw
    } else if starts(b"II*\0") || starts(b"MM\0*") {
        if dng::is_dng(b) {
            Format::Dng
        } else if raw::is_proprietary_raw(b) {
            Format::Raw
        } else {
            Format::Tiff
        }
    } else if starts(&[0x76, 0x2F, 0x31, 0x01]) {
        Format::Exr
    } else if starts(b"8BPS") {
        Format::Psd
    } else if starts(RVL_MAGIC) {
        Format::Rvl
    } else if starts(&[0xFF, 0x0A]) || starts(b"\0\0\0\x0CJXL \r\n\x87\n") {
        Format::Jxl
    } else if b.len() >= 12 && &b[4..8] == b"ftyp" {
        let brand = &b[8..12];
        match brand {
            b"avif" | b"avis" => Format::Avif,
            b"heic" | b"heix" | b"hevc" | b"heim" | b"heis" | b"mif1" | b"msf1" => Format::Heif,
            _ => Format::Unknown,
        }
    } else if starts(b"PK\x03\x04")
        && b.len() > 54
        && &b[30..38] == b"mimetype"
        && b[38..].starts_with(b"image/openraster")
    {
        Format::Ora
    } else if looks_like_svg(b) {
        Format::Svg
    } else {
        Format::Unknown
    }
}

fn looks_like_svg(b: &[u8]) -> bool {
    let head = &b[..b.len().min(1024)];
    let Ok(s) = std::str::from_utf8(head) else {
        return false;
    };
    let s = s.trim_start_matches('\u{feff}').trim_start();
    (s.starts_with("<?xml")
        || s.starts_with("<svg")
        || s.starts_with("<!--")
        || s.starts_with("<!DOCTYPE svg"))
        && s.contains("<svg")
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub struct DecodeLimits {
    pub max_width: u32,
    pub max_height: u32,
    pub max_pixels: u64,
    /// Maximum decoder allocation in bytes.
    pub max_alloc: u64,
}

impl Default for DecodeLimits {
    fn default() -> Self {
        DecodeLimits {
            max_width: 30_000,
            max_height: 30_000,
            max_pixels: 268_435_456,
            max_alloc: 2 * 1024 * 1024 * 1024,
        }
    }
}

/// Straight-alpha RGBA pixels at the source precision.
#[derive(Clone, Debug)]
pub enum Pixels {
    U8(Vec<u8>),
    U16(Vec<u16>),
    F32(Vec<f32>),
}

impl Pixels {
    pub fn depth(&self) -> BitDepth {
        match self {
            Pixels::U8(_) => BitDepth::U8,
            Pixels::U16(_) => BitDepth::U16,
            Pixels::F32(_) => BitDepth::F32,
        }
    }

    pub fn len_pixels(&self) -> usize {
        match self {
            Pixels::U8(v) => v.len() / 4,
            Pixels::U16(v) => v.len() / 4,
            Pixels::F32(v) => v.len() / 4,
        }
    }

    /// Pixel `i` as straight f32 RGBA.
    pub fn get(&self, i: usize) -> [f32; 4] {
        let o = i * 4;
        match self {
            Pixels::U8(v) => [
                v[o] as f32 / 255.0,
                v[o + 1] as f32 / 255.0,
                v[o + 2] as f32 / 255.0,
                v[o + 3] as f32 / 255.0,
            ],
            Pixels::U16(v) => [
                v[o] as f32 / 65535.0,
                v[o + 1] as f32 / 65535.0,
                v[o + 2] as f32 / 65535.0,
                v[o + 3] as f32 / 65535.0,
            ],
            Pixels::F32(v) => [v[o], v[o + 1], v[o + 2], v[o + 3]],
        }
    }
}

#[derive(Clone, Debug)]
pub struct DecodedImage {
    pub width: u32,
    pub height: u32,
    pub pixels: Pixels,
    pub format: Format,
    pub icc_profile: Option<Vec<u8>>,
    pub exif: Option<Vec<u8>>,
    /// EXIF orientation that was applied to the pixels (1 = none).
    pub orientation: u8,
    /// True when the source had an alpha channel.
    pub has_alpha: bool,
    /// True when the source was a gray image.
    pub gray: bool,
    /// The colors of a palette-based source (GIF, palette PNG) and whether
    /// some pixels are fully transparent, when at most 256 opaque colors
    /// and no partial transparency occur.
    pub palette: Option<(Vec<[u8; 3]>, bool)>,
    pub warnings: Vec<String>,
}

fn decode_err(e: impl std::fmt::Display) -> EngineError {
    EngineError::Decode(e.to_string())
}

fn orientation_code(o: image::metadata::Orientation) -> u8 {
    use image::metadata::Orientation as O;
    match o {
        O::NoTransforms => 1,
        O::FlipHorizontal => 2,
        O::Rotate180 => 3,
        O::FlipVertical => 4,
        O::Rotate90FlipH => 5,
        O::Rotate90 => 6,
        O::Rotate270FlipH => 7,
        O::Rotate270 => 8,
    }
}

/// Decodes a supported raster format.
pub fn decode(bytes: &[u8], limits: &DecodeLimits) -> EngineResult<DecodedImage> {
    let format = sniff(bytes);
    if format == Format::Dng {
        return dng::decode(bytes, limits);
    }
    if format == Format::Raw {
        return raw::decode(bytes, limits);
    }
    let image_format = match format {
        Format::Png => image::ImageFormat::Png,
        Format::Jpeg => image::ImageFormat::Jpeg,
        Format::Webp => image::ImageFormat::WebP,
        Format::Bmp => image::ImageFormat::Bmp,
        Format::Gif => image::ImageFormat::Gif,
        Format::Tiff => image::ImageFormat::Tiff,
        Format::Exr => image::ImageFormat::OpenExr,
        Format::Unknown => return Err(EngineError::Decode("unrecognized file format".into())),
        other => {
            return Err(EngineError::Decode(format!(
                "{} files are not decoded by the engine",
                other.extension().to_uppercase()
            )));
        }
    };
    if format == Format::Exr {
        exr_header::check(bytes, limits)?;
    }
    let mut reader = ImageReader::with_format(Cursor::new(bytes), image_format);
    let mut l = Limits::default();
    l.max_image_width = Some(limits.max_width);
    l.max_image_height = Some(limits.max_height);
    l.max_alloc = Some(limits.max_alloc);
    reader.limits(l);
    let mut decoder = reader.into_decoder().map_err(decode_err)?;
    let (w, h) = decoder.dimensions();
    if w == 0 || h == 0 {
        return Err(EngineError::Decode("image has no pixels".into()));
    }
    if w as u64 * h as u64 > limits.max_pixels {
        return Err(EngineError::Decode(format!("image is too large ({w}×{h})")));
    }
    let mut warnings = Vec::new();
    let icc_profile = match format {
        // The generic reader drops TIFF profiles (image 0.25.10); the TIFF
        // decoder itself reads them.
        Format::Tiff => image::codecs::tiff::TiffDecoder::new(Cursor::new(bytes))
            .ok()
            .and_then(|mut d| d.icc_profile().ok().flatten()),
        _ => decoder.icc_profile().ok().flatten(),
    }
    .filter(|p| p.len() <= 4 * 1024 * 1024);
    let exif = decoder
        .exif_metadata()
        .ok()
        .flatten()
        .filter(|p| p.len() <= 1024 * 1024);
    let orientation = decoder
        .orientation()
        .unwrap_or(image::metadata::Orientation::NoTransforms);
    let color = decoder.color_type();
    let has_alpha = color.has_alpha();
    let gray = matches!(
        color,
        image::ColorType::L8
            | image::ColorType::La8
            | image::ColorType::L16
            | image::ColorType::La16
    );
    // PNG color type 3 (byte 25 of the IHDR chunk) is palette-based.
    let paletted = format == Format::Gif || (format == Format::Png && bytes.get(25) == Some(&3));
    let mut img = DynamicImage::from_decoder(decoder).map_err(decode_err)?;
    img.apply_orientation(orientation);
    if format == Format::Gif {
        warnings.push("Only the first frame of animated GIFs is imported.".into());
    }
    let (width, height) = (img.width(), img.height());
    let pixels = match &img {
        DynamicImage::ImageLuma8(_)
        | DynamicImage::ImageLumaA8(_)
        | DynamicImage::ImageRgb8(_)
        | DynamicImage::ImageRgba8(_) => Pixels::U8(img.into_rgba8().into_raw()),
        DynamicImage::ImageLuma16(_)
        | DynamicImage::ImageLumaA16(_)
        | DynamicImage::ImageRgb16(_)
        | DynamicImage::ImageRgba16(_) => Pixels::U16(img.into_rgba16().into_raw()),
        _ => Pixels::F32(img.into_rgba32f().into_raw()),
    };
    let palette = match &pixels {
        Pixels::U8(v) if paletted => palette_of(v),
        _ => None,
    };
    Ok(DecodedImage {
        width,
        height,
        pixels,
        format,
        icc_profile,
        exif,
        orientation: orientation_code(orientation),
        has_alpha,
        gray,
        palette,
        warnings,
    })
}

/// The distinct opaque colors of RGBA8 pixels, in order of appearance, and
/// whether some pixels are transparent. `None` with more than 256 entries
/// or partly transparent pixels.
fn palette_of(rgba: &[u8]) -> Option<(Vec<[u8; 3]>, bool)> {
    let mut seen = std::collections::HashSet::new();
    let mut colors = Vec::new();
    let mut transparent = false;
    for p in rgba.chunks_exact(4) {
        match p[3] {
            0 => transparent = true,
            255 => {
                let c = [p[0], p[1], p[2]];
                if seen.insert(c) {
                    colors.push(c);
                    if colors.len() > 256 {
                        return None;
                    }
                }
            }
            _ => return None,
        }
    }
    (!colors.is_empty() && colors.len() + usize::from(transparent) <= 256)
        .then_some((colors, transparent))
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct EncodeOptions {
    pub format: Format,
    /// JPEG quality 1–100.
    #[serde(default = "default_quality")]
    pub quality: u8,
    /// Output bit depth for formats that support several (PNG, TIFF).
    #[serde(default)]
    pub depth: Option<BitDepth>,
    /// Matte color for formats without alpha (JPEG, BMP when requested).
    #[serde(default = "white")]
    pub background: Rgba,
    /// Flatten alpha even if the format supports it.
    #[serde(default)]
    pub flatten_alpha: bool,
    /// PNG compression: 0 = fast … 2 = best.
    #[serde(default = "one_u8")]
    pub compression: u8,
    #[serde(default)]
    pub embed_icc: bool,
}

impl EncodeOptions {
    /// Options with the same defaults as the serialized form.
    pub fn new(format: Format) -> Self {
        EncodeOptions {
            format,
            quality: default_quality(),
            depth: None,
            background: white(),
            flatten_alpha: false,
            compression: one_u8(),
            embed_icc: false,
        }
    }
}

fn default_quality() -> u8 {
    90
}
fn white() -> Rgba {
    Rgba::WHITE
}
fn one_u8() -> u8 {
    1
}

pub struct Encoded {
    pub bytes: Vec<u8>,
    pub mime: &'static str,
    pub warnings: Vec<String>,
}

/// A CMYK TIFF of separated ink amounts: `ink` holds C, M, Y and K (0–1,
/// 0 is no ink) per pixel. 8 or 16 bits per channel; `icc` is the CMYK
/// profile the separations were made with.
pub fn encode_cmyk_tiff(
    width: u32,
    height: u32,
    ink: &[f32],
    sixteen: bool,
    icc: Option<&[u8]>,
) -> EngineResult<Vec<u8>> {
    use tiff::encoder::{TiffEncoder, colortype};
    use tiff::tags::Tag;
    if ink.len() != width as usize * height as usize * 4 {
        return Err(EngineError::Encode("buffer size".into()));
    }
    let mut out = Vec::new();
    let mut enc = TiffEncoder::new(Cursor::new(&mut out)).map_err(encode_err)?;
    if sixteen {
        let data: Vec<u16> = ink
            .iter()
            .map(|v| engine_core::pixel::f32_to_u16(*v))
            .collect();
        let mut img = enc
            .new_image::<colortype::CMYK16>(width, height)
            .map_err(encode_err)?;
        if let Some(icc) = icc {
            img.encoder()
                .write_tag(Tag::IccProfile, icc)
                .map_err(encode_err)?;
        }
        img.write_data(&data).map_err(encode_err)?;
    } else {
        let data: Vec<u8> = ink
            .iter()
            .map(|v| engine_core::pixel::f32_to_u8(*v))
            .collect();
        let mut img = enc
            .new_image::<colortype::CMYK8>(width, height)
            .map_err(encode_err)?;
        if let Some(icc) = icc {
            img.encoder()
                .write_tag(Tag::IccProfile, icc)
                .map_err(encode_err)?;
        }
        img.write_data(&data).map_err(encode_err)?;
    }
    Ok(out)
}

fn encode_err(e: impl std::fmt::Display) -> EngineError {
    EngineError::Encode(e.to_string())
}

/// How an encoder lays out the pixels it is given.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum Layout {
    #[default]
    Rgba,
    /// One gray channel (the pixels' red channel), with alpha when the image
    /// has transparency. PNG, JPEG and TIFF; other formats write RGB(A).
    Gray,
    /// Indices into `palette` (8-bit RGB), with one more, transparent index
    /// when `transparency`. PNG and GIF; other formats write RGB(A).
    Indexed {
        palette: Vec<[u8; 3]>,
        transparency: bool,
    },
}

/// Encodes straight-alpha RGBA pixels.
pub fn encode(
    width: u32,
    height: u32,
    pixels: &Pixels,
    icc: Option<&[u8]>,
    opts: &EncodeOptions,
) -> EngineResult<Encoded> {
    encode_with(width, height, pixels, icc, opts, &Layout::Rgba)
}

/// Index of the palette color nearest to `c` (squared distance).
fn nearest(palette: &[[u8; 3]], c: [u8; 3]) -> u8 {
    let mut best = (u32::MAX, 0usize);
    for (i, e) in palette.iter().enumerate() {
        let d: u32 = (0..3)
            .map(|k| (c[k] as i32 - e[k] as i32).pow(2) as u32)
            .sum();
        if d < best.0 {
            best = (d, i);
        }
    }
    best.1 as u8
}

/// Encodes straight-alpha RGBA pixels as `layout` where the format has it.
pub fn encode_with(
    width: u32,
    height: u32,
    pixels: &Pixels,
    icc: Option<&[u8]>,
    opts: &EncodeOptions,
    layout: &Layout,
) -> EngineResult<Encoded> {
    if width == 0 || height == 0 || pixels.len_pixels() != width as usize * height as usize {
        return Err(EngineError::Encode("invalid image buffer".into()));
    }
    let mut warnings = Vec::new();
    let src_depth = pixels.depth();
    let supports_alpha = !matches!(opts.format, Format::Jpeg);
    let flatten = opts.flatten_alpha || !supports_alpha;
    let n = width as usize * height as usize;
    let bg = opts.background;
    let has_translucency = (0..n).any(|i| pixels.get(i)[3] < 1.0);
    if flatten && has_translucency && !supports_alpha {
        warnings.push(format!(
            "{} has no transparency; transparent areas were filled with the background color.",
            opts.format.extension().to_uppercase()
        ));
    }
    let straight = |i: usize| -> [f32; 4] {
        let p = pixels.get(i);
        if flatten {
            let a = p[3].clamp(0.0, 1.0);
            [
                p[0] * a + bg.r * (1.0 - a),
                p[1] * a + bg.g * (1.0 - a),
                p[2] * a + bg.b * (1.0 - a),
                1.0,
            ]
        } else {
            p
        }
    };
    let to_u8 = || -> Vec<u8> {
        let mut v = Vec::with_capacity(n * 4);
        for i in 0..n {
            for c in straight(i) {
                v.push((c.clamp(0.0, 1.0) * 255.0 + 0.5) as u8);
            }
        }
        v
    };
    let to_u16 = || -> Vec<u16> {
        let mut v = Vec::with_capacity(n * 4);
        for i in 0..n {
            for c in straight(i) {
                v.push((c.clamp(0.0, 1.0) * 65535.0 + 0.5) as u16);
            }
        }
        v
    };
    let mut out = Vec::new();
    let icc = if opts.embed_icc {
        icc.map(|p| p.to_vec())
    } else {
        None
    };
    if icc.is_some() && !opts.format.carries_icc() {
        warnings.push(format!(
            "{} files cannot carry a color profile; readers will take the pixels as sRGB.",
            opts.format.extension().to_uppercase()
        ));
    }
    // Encoders that refuse a profile (too large for the format) report it.
    let embed = |enc: &mut dyn FnMut(Vec<u8>) -> Result<(), image::error::UnsupportedError>,
                 warnings: &mut Vec<String>| {
        if let Some(Err(e)) = icc.clone().map(enc) {
            warnings.push(format!("The color profile could not be embedded: {e}."));
        }
    };
    let reduce_warning = |from: BitDepth, to: &str, w: &mut Vec<String>| {
        if from != BitDepth::U8 {
            w.push(format!(
                "Image data was reduced from {} to {to} for this format.",
                depth_name(from)
            ));
        }
    };
    let keep_alpha = has_translucency && !flatten;
    match (layout, opts.format) {
        (Layout::Gray, Format::Png | Format::Jpeg | Format::Tiff) => {
            let deep = opts.format != Format::Jpeg
                && match opts.depth {
                    Some(BitDepth::U8) => false,
                    Some(_) => true,
                    None => src_depth != BitDepth::U8,
                };
            let alpha = keep_alpha && opts.format == Format::Png;
            if keep_alpha && opts.format == Format::Tiff {
                warnings.push("Grayscale TIFF files are written without transparency; transparent areas were filled with the background color.".into());
            }
            let ch = if alpha { 2 } else { 1 };
            // Without alpha, translucent pixels are shown over the background.
            let px = |i: usize| -> [f32; 2] {
                let p = straight(i);
                if alpha || p[3] >= 1.0 {
                    [p[0], p[3]]
                } else {
                    [p[0] * p[3] + bg.r * (1.0 - p[3]), 1.0]
                }
            };
            if deep {
                if src_depth == BitDepth::F32 {
                    warnings.push("32-bit float data was converted to 16-bit integer (values outside 0–1 are clipped).".into());
                }
                let mut bytes = Vec::with_capacity(n * ch * 2);
                for i in 0..n {
                    for c in &px(i)[..ch] {
                        bytes.extend_from_slice(
                            &((c.clamp(0.0, 1.0) * 65535.0 + 0.5) as u16).to_ne_bytes(),
                        );
                    }
                }
                let ty = if alpha {
                    image::ExtendedColorType::La16
                } else {
                    image::ExtendedColorType::L16
                };
                write_gray(
                    opts,
                    &mut out,
                    &bytes,
                    width,
                    height,
                    ty,
                    &icc,
                    &mut warnings,
                )?;
            } else {
                reduce_warning(src_depth, "8 bits per channel", &mut warnings);
                let mut bytes = Vec::with_capacity(n * ch);
                for i in 0..n {
                    for c in &px(i)[..ch] {
                        bytes.push((c.clamp(0.0, 1.0) * 255.0 + 0.5) as u8);
                    }
                }
                let ty = if alpha {
                    image::ExtendedColorType::La8
                } else {
                    image::ExtendedColorType::L8
                };
                write_gray(
                    opts,
                    &mut out,
                    &bytes,
                    width,
                    height,
                    ty,
                    &icc,
                    &mut warnings,
                )?;
            }
            return Ok(Encoded {
                bytes: out,
                mime: opts.format.mime(),
                warnings,
            });
        }
        (
            Layout::Indexed {
                palette,
                transparency,
            },
            Format::Png | Format::Gif,
        ) => {
            reduce_warning(src_depth, "8 bits per channel", &mut warnings);
            let t = palette.len();
            if palette.is_empty() || t + usize::from(*transparency) > 256 {
                return Err(EngineError::Encode("invalid color table".into()));
            }
            let rgba = to_u8();
            let mut memo: std::collections::HashMap<[u8; 3], u8> = std::collections::HashMap::new();
            let idx: Vec<u8> = rgba
                .chunks_exact(4)
                .map(|p| {
                    if *transparency && !flatten && p[3] < 128 {
                        return t as u8;
                    }
                    let c = [p[0], p[1], p[2]];
                    *memo.entry(c).or_insert_with(|| nearest(palette, c))
                })
                .collect();
            let mut table: Vec<u8> = palette.iter().flatten().copied().collect();
            if *transparency {
                table.extend_from_slice(&[0, 0, 0]);
            }
            if opts.format == Format::Png {
                let mut info = png::Info::with_size(width, height);
                info.color_type = png::ColorType::Indexed;
                info.bit_depth = png::BitDepth::Eight;
                info.palette = Some(table.into());
                if *transparency {
                    let mut trns = vec![255u8; t];
                    trns.push(0);
                    info.trns = Some(trns.into());
                }
                info.icc_profile = icc.clone().map(Into::into);
                let mut enc = png::Encoder::with_info(&mut out, info).map_err(encode_err)?;
                enc.set_compression(match opts.compression {
                    0 => png::Compression::Fast,
                    1 => png::Compression::Balanced,
                    _ => png::Compression::High,
                });
                let mut w = enc.write_header().map_err(encode_err)?;
                w.write_image_data(&idx).map_err(encode_err)?;
                w.finish().map_err(encode_err)?;
            } else {
                let (Ok(w16), Ok(h16)) = (u16::try_from(width), u16::try_from(height)) else {
                    return Err(EngineError::Encode(
                        "GIF images are at most 65535 pixels wide and high".into(),
                    ));
                };
                // GIF tables have a power-of-two size.
                let size = (table.len() / 3).next_power_of_two().max(2);
                table.resize(size * 3, 0);
                let mut enc = gif::Encoder::new(&mut out, w16, h16, &table).map_err(encode_err)?;
                let frame =
                    gif::Frame::from_indexed_pixels(w16, h16, idx, transparency.then_some(t as u8));
                enc.write_frame(&frame).map_err(encode_err)?;
            }
            return Ok(Encoded {
                bytes: out,
                mime: opts.format.mime(),
                warnings,
            });
        }
        _ => {}
    }
    match opts.format {
        Format::Png => {
            let compression = match opts.compression {
                0 => image::codecs::png::CompressionType::Fast,
                1 => image::codecs::png::CompressionType::Default,
                _ => image::codecs::png::CompressionType::Best,
            };
            let mut enc = image::codecs::png::PngEncoder::new_with_quality(
                &mut out,
                compression,
                image::codecs::png::FilterType::Adaptive,
            );
            embed(&mut |p| enc.set_icc_profile(p), &mut warnings);
            let want16 = match opts.depth {
                Some(BitDepth::U8) => false,
                Some(_) => true,
                None => src_depth != BitDepth::U8,
            };
            if want16 {
                if src_depth == BitDepth::F32 {
                    warnings.push("32-bit float data was converted to 16-bit integer (values outside 0–1 are clipped).".into());
                }
                let v = to_u16();
                let bytes: Vec<u8> = v.iter().flat_map(|x| x.to_ne_bytes()).collect();
                enc.write_image(&bytes, width, height, image::ExtendedColorType::Rgba16)
                    .map_err(encode_err)?;
            } else {
                reduce_warning(src_depth, "8 bits per channel", &mut warnings);
                enc.write_image(&to_u8(), width, height, image::ExtendedColorType::Rgba8)
                    .map_err(encode_err)?;
            }
        }
        Format::Jpeg => {
            reduce_warning(src_depth, "8 bits per channel", &mut warnings);
            let q = opts.quality.clamp(1, 100);
            let rgba = to_u8();
            let rgb: Vec<u8> = rgba
                .chunks_exact(4)
                .flat_map(|p| [p[0], p[1], p[2]])
                .collect();
            let mut enc = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, q);
            embed(&mut |p| enc.set_icc_profile(p), &mut warnings);
            enc.write_image(&rgb, width, height, image::ExtendedColorType::Rgb8)
                .map_err(encode_err)?;
        }
        Format::Webp => {
            reduce_warning(src_depth, "8 bits per channel", &mut warnings);
            let mut enc = image::codecs::webp::WebPEncoder::new_lossless(&mut out);
            embed(&mut |p| enc.set_icc_profile(p), &mut warnings);
            enc.write_image(&to_u8(), width, height, image::ExtendedColorType::Rgba8)
                .map_err(encode_err)?;
        }
        Format::Bmp => {
            reduce_warning(src_depth, "8 bits per channel", &mut warnings);
            let mut enc = image::codecs::bmp::BmpEncoder::new(&mut out);
            enc.encode(&to_u8(), width, height, image::ExtendedColorType::Rgba8)
                .map_err(encode_err)?;
        }
        Format::Gif => {
            warnings.push("GIF is limited to 256 colors; the image was quantized.".into());
            let buf = image::RgbaImage::from_raw(width, height, to_u8())
                .ok_or(EngineError::Encode("buffer size".into()))?;
            let mut enc = image::codecs::gif::GifEncoder::new_with_speed(&mut out, 10);
            enc.encode_frame(image::Frame::new(buf))
                .map_err(encode_err)?;
        }
        Format::Tiff => {
            let mut cursor = Cursor::new(&mut out);
            let mut enc = image::codecs::tiff::TiffEncoder::new(&mut cursor);
            embed(&mut |p| enc.set_icc_profile(p), &mut warnings);
            match opts.depth.unwrap_or(src_depth) {
                BitDepth::U8 => {
                    reduce_warning(src_depth, "8 bits per channel", &mut warnings);
                    enc.write_image(&to_u8(), width, height, image::ExtendedColorType::Rgba8)
                        .map_err(encode_err)?;
                }
                BitDepth::U16 => {
                    let v = to_u16();
                    let bytes: Vec<u8> = v.iter().flat_map(|x| x.to_ne_bytes()).collect();
                    enc.write_image(&bytes, width, height, image::ExtendedColorType::Rgba16)
                        .map_err(encode_err)?;
                }
                BitDepth::F32 => {
                    let mut bytes = Vec::with_capacity(n * 16);
                    for i in 0..n {
                        for c in straight(i) {
                            bytes.extend_from_slice(&c.to_ne_bytes());
                        }
                    }
                    enc.write_image(&bytes, width, height, image::ExtendedColorType::Rgba32F)
                        .map_err(encode_err)?;
                }
            }
        }
        Format::Exr => {
            let mut v = Vec::with_capacity(n * 4);
            for i in 0..n {
                v.extend_from_slice(&straight(i));
            }
            let img = image::Rgba32FImage::from_raw(width, height, v)
                .ok_or(EngineError::Encode("buffer size".into()))?;
            let mut cursor = Cursor::new(&mut out);
            DynamicImage::ImageRgba32F(img)
                .write_to(&mut cursor, image::ImageFormat::OpenExr)
                .map_err(encode_err)?;
        }
        other => {
            return Err(EngineError::Encode(format!(
                "{} export is not supported by the engine",
                other.extension().to_uppercase()
            )));
        }
    }
    Ok(Encoded {
        bytes: out,
        mime: opts.format.mime(),
        warnings,
    })
}

/// Writes a gray image with the `image` encoders.
#[allow(clippy::too_many_arguments)]
fn write_gray(
    opts: &EncodeOptions,
    out: &mut Vec<u8>,
    bytes: &[u8],
    width: u32,
    height: u32,
    ty: image::ExtendedColorType,
    icc: &Option<Vec<u8>>,
    warnings: &mut Vec<String>,
) -> EngineResult<()> {
    let embed = |r: Result<(), image::error::UnsupportedError>, warnings: &mut Vec<String>| {
        if let Err(e) = r {
            warnings.push(format!("The color profile could not be embedded: {e}."));
        }
    };
    match opts.format {
        Format::Png => {
            let compression = match opts.compression {
                0 => image::codecs::png::CompressionType::Fast,
                1 => image::codecs::png::CompressionType::Default,
                _ => image::codecs::png::CompressionType::Best,
            };
            let mut enc = image::codecs::png::PngEncoder::new_with_quality(
                &mut *out,
                compression,
                image::codecs::png::FilterType::Adaptive,
            );
            if let Some(p) = icc {
                embed(enc.set_icc_profile(p.clone()), warnings);
            }
            enc.write_image(bytes, width, height, ty)
                .map_err(encode_err)
        }
        Format::Jpeg => {
            let mut enc = image::codecs::jpeg::JpegEncoder::new_with_quality(
                &mut *out,
                opts.quality.clamp(1, 100),
            );
            if let Some(p) = icc {
                embed(enc.set_icc_profile(p.clone()), warnings);
            }
            enc.write_image(bytes, width, height, ty)
                .map_err(encode_err)
        }
        _ => {
            let mut cursor = Cursor::new(&mut *out);
            let mut enc = image::codecs::tiff::TiffEncoder::new(&mut cursor);
            if let Some(p) = icc {
                embed(enc.set_icc_profile(p.clone()), warnings);
            }
            enc.write_image(bytes, width, height, ty)
                .map_err(encode_err)
        }
    }
}

fn depth_name(d: BitDepth) -> &'static str {
    match d {
        BitDepth::U8 => "8 bits per channel",
        BitDepth::U16 => "16 bits per channel",
        BitDepth::F32 => "32-bit float",
    }
}

/// Encodes a sequence of straight-alpha RGBA8 frames as an animated GIF89a.
///
/// `frames` contains `(rgba8, delay_ms)` pairs (all `width × height × 4`
/// bytes). `loop_count`: `0` = loop forever, `1` = play once, `N >= 2` =
/// repeat `N` times.
pub fn encode_animated_gif(
    width: u32,
    height: u32,
    frames: &[(Vec<u8>, u32)],
    loop_count: u16,
) -> EngineResult<Vec<u8>> {
    if width == 0 || height == 0 {
        return Err(EngineError::Encode("empty animated GIF dimensions".into()));
    }
    let (Ok(w16), Ok(h16)) = (u16::try_from(width), u16::try_from(height)) else {
        return Err(EngineError::Encode(
            "GIF images are at most 65535 pixels wide and high".into(),
        ));
    };
    if frames.is_empty() {
        return Err(EngineError::Encode(
            "animated GIF requires at least one frame".into(),
        ));
    }
    let expected = width as usize * height as usize * 4;
    let mut out = Vec::new();
    {
        let mut enc = gif::Encoder::new(&mut out, w16, h16, &[]).map_err(encode_err)?;
        match loop_count {
            0 => enc.set_repeat(gif::Repeat::Infinite).map_err(encode_err)?,
            1 => {}
            n => enc.set_repeat(gif::Repeat::Finite(n)).map_err(encode_err)?,
        }
        for (rgba, delay_ms) in frames {
            if rgba.len() != expected {
                return Err(EngineError::Encode(
                    "animated GIF frame size mismatch".into(),
                ));
            }
            let mut px = rgba.clone();
            let mut frame = gif::Frame::from_rgba_speed(w16, h16, &mut px, 10);
            frame.delay = (*delay_ms / 10).clamp(1, u16::MAX as u32) as u16;
            frame.dispose = gif::DisposalMethod::Background;
            enc.write_frame(&frame).map_err(encode_err)?;
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gradient(w: u32, h: u32) -> Pixels {
        let mut v = Vec::new();
        for y in 0..h {
            for x in 0..w {
                v.extend_from_slice(&[
                    (x * 255 / w.max(2)) as u8,
                    (y * 255 / h.max(2)) as u8,
                    128,
                    if x < w / 2 { 255 } else { 128 },
                ]);
            }
        }
        Pixels::U8(v)
    }

    fn opts(format: Format) -> EncodeOptions {
        EncodeOptions {
            format,
            quality: 92,
            depth: None,
            background: Rgba::WHITE,
            flatten_alpha: false,
            compression: 1,
            embed_icc: false,
        }
    }

    #[test]
    fn lossless_roundtrips() {
        let px = gradient(37, 21);
        for f in [Format::Png, Format::Webp, Format::Bmp, Format::Tiff] {
            let enc = encode(37, 21, &px, None, &opts(f)).expect("encode");
            assert_eq!(sniff(&enc.bytes), f, "{f:?}");
            let dec = decode(&enc.bytes, &DecodeLimits::default()).expect("decode");
            assert_eq!((dec.width, dec.height), (37, 21));
            let (Pixels::U8(a), Pixels::U8(b)) = (&px, &dec.pixels) else {
                panic!("{f:?} depth")
            };
            assert_eq!(a, b, "{f:?}");
        }
    }

    #[test]
    fn gray_and_indexed_layouts() {
        // Gray: PNG keeps alpha, 8 and 16 bits; JPEG and TIFF are one channel.
        let mut v = Vec::new();
        for i in 0..16u8 {
            v.extend_from_slice(&[i * 16, i * 16, i * 16, if i < 8 { 255 } else { 128 }]);
        }
        let px = Pixels::U8(v.clone());
        let png = encode_with(4, 4, &px, None, &opts(Format::Png), &Layout::Gray).expect("png");
        assert_eq!(png.bytes[25], 4, "gray + alpha color type");
        let dec = decode(&png.bytes, &DecodeLimits::default()).expect("decode");
        let Pixels::U8(d) = dec.pixels else {
            panic!("depth")
        };
        assert_eq!(d, v);
        let mut o = opts(Format::Png);
        o.depth = Some(BitDepth::U16);
        let png16 = encode_with(4, 4, &px, None, &o, &Layout::Gray).expect("png16");
        assert_eq!((png16.bytes[24], png16.bytes[25]), (16, 4));
        let jpeg = encode_with(4, 4, &px, None, &opts(Format::Jpeg), &Layout::Gray).expect("jpeg");
        let img = image::load_from_memory(&jpeg.bytes).expect("jpeg decode");
        assert_eq!(img.color(), image::ColorType::L8);
        let tiff = encode_with(4, 4, &px, None, &opts(Format::Tiff), &Layout::Gray).expect("tiff");
        assert!(
            tiff.warnings
                .iter()
                .any(|w| w.contains("without transparency"))
        );
        assert_eq!(
            image::load_from_memory(&tiff.bytes)
                .expect("tiff decode")
                .color(),
            image::ColorType::L8
        );
        // Indexed: palette PNG and GIF, with a transparent index.
        let palette = vec![[255, 0, 0], [0, 0, 255]];
        let px = Pixels::U8(vec![
            255, 0, 0, 255, 0, 0, 250, 255, 9, 9, 9, 0, 255, 0, 0, 255,
        ]);
        let layout = Layout::Indexed {
            palette,
            transparency: true,
        };
        for f in [Format::Png, Format::Gif] {
            let enc = encode_with(2, 2, &px, None, &opts(f), &layout).expect("indexed");
            let dec = decode(&enc.bytes, &DecodeLimits::default()).expect("decode");
            let Pixels::U8(d) = dec.pixels else {
                panic!("depth")
            };
            assert_eq!(&d[..8], &[255, 0, 0, 255, 0, 0, 255, 255], "{f:?}");
            assert_eq!(d[11], 0, "{f:?} transparent");
        }
        let png = encode_with(2, 2, &px, None, &opts(Format::Png), &layout).expect("png");
        assert_eq!(png.bytes[25], 3, "palette color type");
        let bad = Layout::Indexed {
            palette: vec![[0, 0, 0]; 256],
            transparency: true,
        };
        assert!(encode_with(2, 2, &px, None, &opts(Format::Png), &bad).is_err());
    }

    #[test]
    fn animated_gif_encodes_multiple_frames_and_delays() {
        let f1 = [255u8, 0, 0, 255].repeat(16);
        let f2 = [0u8, 0, 255, 255].repeat(16);
        let bytes =
            encode_animated_gif(4, 4, &[(f1, 120), (f2, 250)], 0).expect("encode animated gif");
        assert!(bytes.starts_with(b"GIF89a"));
        let mut opts = gif::DecodeOptions::new();
        opts.set_color_output(gif::ColorOutput::RGBA);
        let mut dec = opts.read_info(Cursor::new(&bytes)).expect("decode gif");
        let a = dec.read_next_frame().expect("read").expect("frame 1");
        assert_eq!(a.delay, 12);
        assert!(a.buffer[0] > 200 && a.buffer[2] < 40);
        let b = dec.read_next_frame().expect("read").expect("frame 2");
        assert_eq!(b.delay, 25);
        assert!(b.buffer[2] > 200 && b.buffer[0] < 40);
        assert!(dec.read_next_frame().expect("eof").is_none());
    }

    #[test]
    fn png16_preserves_precision() {
        let v: Vec<u16> = (0..16).map(|i| (i as u16) * 4097).collect();
        let px = Pixels::U16(v.clone());
        let enc = encode(2, 2, &px, None, &opts(Format::Png)).expect("encode");
        assert!(enc.warnings.is_empty());
        let dec = decode(&enc.bytes, &DecodeLimits::default()).expect("decode");
        let Pixels::U16(d) = dec.pixels else {
            panic!("depth")
        };
        assert_eq!(d, v);
    }

    #[test]
    fn jpeg_flattens_with_warning() {
        let px = gradient(16, 16);
        let enc = encode(16, 16, &px, None, &opts(Format::Jpeg)).expect("encode");
        assert_eq!(sniff(&enc.bytes), Format::Jpeg);
        assert!(enc.warnings.iter().any(|w| w.contains("transparency")));
        let dec = decode(&enc.bytes, &DecodeLimits::default()).expect("decode");
        assert!(!dec.has_alpha);
    }

    #[test]
    fn limits_and_garbage_rejected() {
        let px = gradient(64, 64);
        let enc = encode(64, 64, &px, None, &opts(Format::Png)).expect("encode");
        let small = DecodeLimits {
            max_width: 32,
            ..Default::default()
        };
        assert!(decode(&enc.bytes, &small).is_err());
        let mut broken = enc.bytes.clone();
        broken.truncate(60);
        assert!(decode(&broken, &DecodeLimits::default()).is_err());
        assert!(decode(b"not an image at all", &DecodeLimits::default()).is_err());
        assert_eq!(
            sniff(b"<svg xmlns='http://www.w3.org/2000/svg'></svg>"),
            Format::Svg
        );
        assert_eq!(sniff(b"\0\0\0\x1cftypavif\0\0\0\0"), Format::Avif);
    }
}
