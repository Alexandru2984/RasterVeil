//! OpenRaster (`.ora`): a ZIP archive with `stack.xml`, one PNG per layer,
//! `mergedimage.png` and a thumbnail. See <https://www.openraster.org/>.
//!
//! Import reads nested stacks (groups), layer offsets, opacity, visibility
//! and composite operations (the `svg:` set plus RasterVeil's own names).
//! Export writes 8- or 16-bit PNG layers. OpenRaster has no masks, clipping
//! or fill opacity, so masks and fill opacity are applied to the layer
//! pixels, and clipping is reported.

use crate::common::{
    self, Canvas, Exported, Imported, Limits, Node, NodeKind, OutKind, OutLayer, Props, Warnings,
};
use crate::xml::{self, Element};
use crate::zip::{ZipReader, ZipWriter};
use engine_codecs::{DecodeLimits, EncodeOptions, Format, Pixels};
use engine_core::blend::BlendMode;
use engine_core::error::{EngineError, EngineResult};
use engine_core::geom::IRect;
use engine_core::pixel::{BitDepth, f32_to_u8, f32_to_u16};
use engine_document::Document;
use engine_document::layer::LayerKind;
use engine_render::composite::{CompositeOptions, composite_region};

fn err(msg: impl std::fmt::Display) -> EngineError {
    EngineError::Decode(format!("OpenRaster: {msg}"))
}

/// Composite operations defined by OpenRaster (W3C compositing names).
const STANDARD_OPS: [(BlendMode, &str); 16] = [
    (BlendMode::Normal, "svg:src-over"),
    (BlendMode::Multiply, "svg:multiply"),
    (BlendMode::Screen, "svg:screen"),
    (BlendMode::Overlay, "svg:overlay"),
    (BlendMode::Darken, "svg:darken"),
    (BlendMode::Lighten, "svg:lighten"),
    (BlendMode::ColorDodge, "svg:color-dodge"),
    (BlendMode::ColorBurn, "svg:color-burn"),
    (BlendMode::HardLight, "svg:hard-light"),
    (BlendMode::SoftLight, "svg:soft-light"),
    (BlendMode::Difference, "svg:difference"),
    (BlendMode::Exclusion, "svg:exclusion"),
    (BlendMode::Color, "svg:color"),
    (BlendMode::Luminosity, "svg:luminosity"),
    (BlendMode::Hue, "svg:hue"),
    (BlendMode::Saturation, "svg:saturation"),
];

/// Modes OpenRaster does not define, written under RasterVeil's prefix.
const EXTENDED_OPS: [(BlendMode, &str); 11] = [
    (BlendMode::LinearDodge, "svg:plus"),
    (BlendMode::Dissolve, "rasterveil:dissolve"),
    (BlendMode::LinearBurn, "rasterveil:linear-burn"),
    (BlendMode::DarkerColor, "rasterveil:darker-color"),
    (BlendMode::LighterColor, "rasterveil:lighter-color"),
    (BlendMode::VividLight, "rasterveil:vivid-light"),
    (BlendMode::LinearLight, "rasterveil:linear-light"),
    (BlendMode::PinLight, "rasterveil:pin-light"),
    (BlendMode::HardMix, "rasterveil:hard-mix"),
    (BlendMode::Subtract, "rasterveil:subtract"),
    (BlendMode::Divide, "rasterveil:divide"),
];

fn op_name(mode: BlendMode) -> (&'static str, bool) {
    if let Some((_, n)) = STANDARD_OPS.iter().find(|(m, _)| *m == mode) {
        return (n, true);
    }
    match EXTENDED_OPS.iter().find(|(m, _)| *m == mode) {
        // `svg:plus` is standard OpenRaster.
        Some((_, n)) => (n, n.starts_with("svg:")),
        None => ("svg:src-over", true),
    }
}

fn op_mode(name: &str) -> Option<BlendMode> {
    let name = name.trim();
    STANDARD_OPS
        .iter()
        .chain(EXTENDED_OPS.iter())
        .find(|(_, n)| n.eq_ignore_ascii_case(name))
        .map(|(m, _)| *m)
}

// ---------------------------------------------------------------- reading

struct Ctx<'a> {
    zip: ZipReader<'a>,
    limits: Limits,
    depth: BitDepth,
    layers: usize,
    warnings: Warnings,
}

/// Reads an OpenRaster file into a new document named `name`.
pub fn read(bytes: &[u8], name: &str, limits: &Limits) -> EngineResult<Imported> {
    let zip = ZipReader::new(bytes, 20_000)?;
    if zip.contains("mimetype") {
        let mime = zip.read("mimetype", 256)?;
        if mime.trim_ascii() != b"image/openraster" {
            return Err(err("not an OpenRaster file"));
        }
    }
    let text = zip.read("stack.xml", 16 << 20)?;
    let text = String::from_utf8(text).map_err(|_| err("stack.xml is not UTF-8"))?;
    let root = xml::parse(&text).map_err(|e| err(format!("stack.xml: {e}")))?;
    if root.name != "image" {
        return Err(err("stack.xml has no <image> root"));
    }
    let dim = |k: &str| -> EngineResult<u32> {
        root.attr(k)
            .and_then(|v| v.trim().parse::<u32>().ok())
            .ok_or_else(|| err(format!("missing image {k}")))
    };
    let (width, height) = (dim("w")?, dim("h")?);
    if width == 0 || height == 0 || width > limits.max_dimension || height > limits.max_dimension {
        return Err(EngineError::InvalidDimensions {
            width: width as u64,
            height: height as u64,
        });
    }
    let dpi = root.attr("xres").and_then(|v| v.trim().parse::<f64>().ok());
    let stack = root
        .children
        .iter()
        .find(|e| e.name == "stack")
        .ok_or_else(|| err("stack.xml has no root stack"))?;
    let mut ctx = Ctx {
        zip,
        limits: *limits,
        depth: BitDepth::U8,
        layers: 0,
        warnings: Warnings::default(),
    };
    let nodes = read_children(stack, &mut ctx)?;
    let depth = ctx.depth;
    let document = common::build_document(
        Canvas {
            name,
            width,
            height,
            depth,
            dpi,
            icc: None,
        },
        nodes,
    )?;
    Ok(Imported {
        document,
        warnings: ctx.warnings.finish(),
    })
}

fn props_of(el: &Element, ctx: &mut Ctx, default_name: &str) -> Props {
    let mut p = Props::named(
        el.attr("name")
            .filter(|n| !n.is_empty())
            .unwrap_or(default_name),
    );
    p.visible = el.attr("visibility") != Some("hidden");
    p.opacity = el
        .attr("opacity")
        .and_then(|v| v.trim().parse::<f32>().ok())
        .filter(|v| v.is_finite())
        .map_or(1.0, |v| v.clamp(0.0, 1.0));
    if let Some(op) = el.attr("composite-op") {
        match op_mode(op) {
            Some(m) => p.blend = m,
            None => ctx.warnings.layer(
                "Unknown composite operations were replaced by Normal",
                &p.name,
            ),
        }
    }
    p
}

/// Children are listed top first; returns them bottom to top.
fn read_children(el: &Element, ctx: &mut Ctx) -> EngineResult<Vec<Node>> {
    let mut out = Vec::new();
    for child in &el.children {
        ctx.layers += 1;
        if ctx.layers > ctx.limits.max_layers {
            return Err(err("too many layers"));
        }
        match child.name.as_str() {
            "layer" => {
                if let Some(node) = read_layer(child, ctx)? {
                    out.push(node);
                }
            }
            "stack" => {
                let props = props_of(child, ctx, "Group");
                let isolate = child.attr("isolation") == Some("isolate");
                let pass_through =
                    !isolate && props.opacity >= 1.0 && props.blend == BlendMode::Normal;
                let children = read_children(child, ctx)?;
                out.push(Node {
                    props,
                    kind: NodeKind::Group {
                        children,
                        pass_through,
                        expanded: true,
                    },
                });
            }
            other => ctx
                .warnings
                .layer("Unsupported elements were skipped", other),
        }
    }
    out.reverse();
    Ok(out)
}

fn read_layer(el: &Element, ctx: &mut Ctx) -> EngineResult<Option<Node>> {
    let props = props_of(el, ctx, "Layer");
    let Some(src) = el.attr("src") else {
        ctx.warnings
            .layer("Layers without image data were skipped", &props.name);
        return Ok(None);
    };
    let coord = |k: &str| -> EngineResult<i32> {
        let v = el
            .attr(k)
            .map_or(Ok(0.0), |v| v.trim().parse::<f64>())
            .map_err(|_| err(format!("invalid layer {k}")))?;
        if !(v.is_finite() && v.abs() <= 1_000_000.0) {
            return Err(err(format!("invalid layer {k}")));
        }
        Ok(v.round() as i32)
    };
    let (x, y) = (coord("x")?, coord("y")?);
    let png = ctx.zip.read(src, ctx.limits.max_entry_bytes)?;
    let limits = DecodeLimits {
        max_width: ctx.limits.max_dimension,
        max_height: ctx.limits.max_dimension,
        ..DecodeLimits::default()
    };
    let img = engine_codecs::decode(&png, &limits)
        .map_err(|e| err(format!("layer “{}”: {e}", props.name)))?;
    let depth = img.pixels.depth();
    if depth != BitDepth::U8 && ctx.depth == BitDepth::U8 || depth == BitDepth::F32 {
        ctx.depth = depth;
    }
    let rect = IRect::new(x, y, img.width as i32, img.height as i32);
    let rc = common::raster_from_straight(rect, depth, |i| img.pixels.get(i))?;
    Ok(Some(Node {
        props,
        kind: NodeKind::Pixels(rc),
    }))
}

// ---------------------------------------------------------------- writing

struct Out<'a> {
    doc: &'a Document,
    zip: ZipWriter,
    xml: String,
    depth: BitDepth,
    next: usize,
    warnings: Warnings,
}

fn png(w: u32, h: u32, pixels: &Pixels, depth: BitDepth) -> EngineResult<Vec<u8>> {
    let mut opts = EncodeOptions::new(Format::Png);
    opts.depth = Some(depth);
    Ok(engine_codecs::encode(w, h, pixels, None, &opts)?.bytes)
}

/// Converts straight f32 RGBA to PNG samples at `depth`.
fn to_pixels(data: &[f32], depth: BitDepth) -> Pixels {
    match depth {
        BitDepth::U8 => Pixels::U8(data.iter().map(|v| f32_to_u8(*v)).collect()),
        _ => Pixels::U16(data.iter().map(|v| f32_to_u16(*v)).collect()),
    }
}

fn attr(out: &mut String, k: &str, v: &str) {
    out.push_str(&format!(" {k}=\"{}\"", xml::escape(v)));
}

fn common_attrs(out: &mut String, name: &str, visible: bool, opacity: f32, op: &str) {
    attr(out, "name", name);
    attr(
        out,
        "visibility",
        if visible { "visible" } else { "hidden" },
    );
    attr(out, "opacity", &format!("{:.4}", opacity.clamp(0.0, 1.0)));
    attr(out, "composite-op", op);
}

/// Writes `list` (bottom to top) as stack children (top first).
fn write_list(o: &mut Out, list: &[OutLayer], indent: usize) -> EngineResult<()> {
    for item in list.iter().rev() {
        let Some(layer) = o.doc.layer(item.id) else {
            continue;
        };
        let (op, standard) = op_name(layer.blend_mode);
        if !standard {
            o.warnings.layer(
                "OpenRaster does not define some blend modes; other applications will show these layers as Normal",
                &layer.name,
            );
        }
        if layer.clipped {
            o.warnings.layer(
                "OpenRaster has no clipping masks; these layers were exported unclipped",
                &layer.name,
            );
        }
        let pad = "  ".repeat(indent);
        match &item.kind {
            OutKind::Group { children } => {
                let pass = matches!(
                    layer.kind,
                    LayerKind::Group {
                        pass_through: true,
                        ..
                    }
                );
                if layer.mask.as_ref().is_some_and(|m| m.enabled) {
                    o.warnings.layer(
                        "OpenRaster has no group masks; these group masks were dropped",
                        &layer.name,
                    );
                }
                let mut el = format!("{pad}<stack");
                common_attrs(
                    &mut el,
                    &layer.name,
                    layer.visible,
                    layer.opacity,
                    if pass { "svg:src-over" } else { op },
                );
                attr(&mut el, "isolation", if pass { "auto" } else { "isolate" });
                el.push_str(">\n");
                o.xml.push_str(&el);
                write_list(o, children, indent + 1)?;
                o.xml.push_str(&format!("{pad}</stack>\n"));
            }
            OutKind::Pixels { rect } => {
                o.next += 1;
                let path = format!("data/layer{}.png", o.next);
                let (rect, bytes) = if rect.is_empty() {
                    let px = to_pixels(&[0.0; 4], o.depth);
                    (IRect::new(0, 0, 1, 1), png(1, 1, &px, o.depth)?)
                } else {
                    let mut data = Vec::with_capacity(rect.area() as usize * 4);
                    for band in common::bands(*rect) {
                        let mut buf = common::straight_pixels(o.doc, layer, band)?;
                        // Enabled layer and vector masks are applied to the pixels.
                        let mask = engine_render::composite::mask_values(layer, band)?;
                        let fill = layer.fill_opacity.clamp(0.0, 1.0);
                        for (i, px) in buf.data.chunks_exact_mut(4).enumerate() {
                            px[3] *= fill * mask.as_ref().map_or(1.0, |m| m[i]);
                        }
                        data.extend_from_slice(&buf.data);
                    }
                    let px = to_pixels(&data, o.depth);
                    (*rect, png(rect.w as u32, rect.h as u32, &px, o.depth)?)
                };
                o.zip.add(&path, &bytes)?;
                let mut el = format!("{pad}<layer");
                common_attrs(&mut el, &layer.name, layer.visible, layer.opacity, op);
                attr(&mut el, "src", &path);
                attr(&mut el, "x", &rect.x.to_string());
                attr(&mut el, "y", &rect.y.to_string());
                el.push_str("/>\n");
                o.xml.push_str(&el);
            }
        }
    }
    Ok(())
}

/// Box-filtered thumbnail (at most 256 px on the long side) of straight
/// RGBA, averaged with alpha weighting.
fn thumbnail(data: &[f32], w: usize, h: usize) -> (u32, u32, Vec<u8>) {
    let scale = (256.0 / w.max(h) as f64).min(1.0);
    let tw = ((w as f64 * scale).round() as usize).max(1);
    let th = ((h as f64 * scale).round() as usize).max(1);
    let mut acc = vec![0f64; tw * th * 5];
    for y in 0..h {
        let ty = y * th / h;
        for x in 0..w {
            let tx = x * tw / w;
            let p = &data[(y * w + x) * 4..(y * w + x) * 4 + 4];
            let a = p[3] as f64;
            let o = (ty * tw + tx) * 5;
            acc[o] += p[0] as f64 * a;
            acc[o + 1] += p[1] as f64 * a;
            acc[o + 2] += p[2] as f64 * a;
            acc[o + 3] += a;
            acc[o + 4] += 1.0;
        }
    }
    let mut out = Vec::with_capacity(tw * th * 4);
    for c in acc.chunks_exact(5) {
        let a = if c[4] > 0.0 { c[3] / c[4] } else { 0.0 };
        let k = if c[3] > 0.0 { 1.0 / c[3] } else { 0.0 };
        for v in [c[0] * k, c[1] * k, c[2] * k, a] {
            out.push(f32_to_u8(v as f32));
        }
    }
    (tw as u32, th as u32, out)
}

/// Writes the document as OpenRaster.
pub fn write(doc: &Document) -> EngineResult<Exported> {
    let mut warnings = Warnings::default();
    let depth = match doc.depth() {
        BitDepth::U8 => BitDepth::U8,
        BitDepth::U16 => BitDepth::U16,
        BitDepth::F32 => {
            warnings.note("32-bit float data was converted to 16 bits per channel.");
            BitDepth::U16
        }
    };
    if doc.layers().any(|l| l.is_artboard()) {
        warnings.note(
            "Artboards were saved as plain groups: OpenRaster has no artboards, so their clipping and background are lost (the merged image keeps them).",
        );
    }
    let tree = common::collect(doc, &mut warnings, false);
    let mut zip = ZipWriter::default();
    zip.add("mimetype", b"image/openraster")?;
    let mut o = Out {
        doc,
        zip,
        xml: String::new(),
        depth,
        next: 0,
        warnings,
    };
    o.xml.push_str("<?xml version='1.0' encoding='UTF-8'?>\n");
    o.xml.push_str(&format!(
        "<image version=\"0.0.5\" w=\"{}\" h=\"{}\" xres=\"{}\" yres=\"{}\">\n <stack>\n",
        doc.width(),
        doc.height(),
        doc.dpi.round(),
        doc.dpi.round()
    ));
    write_list(&mut o, &tree, 2)?;
    o.xml.push_str(" </stack>\n</image>\n");
    let Out {
        mut zip,
        xml,
        mut warnings,
        ..
    } = o;
    zip.add("stack.xml", xml.as_bytes())?;

    let canvas = doc.canvas_rect();
    let mut merged = Vec::with_capacity(canvas.area() as usize * 4);
    for band in common::bands(canvas) {
        let mut b = composite_region(doc, band, &CompositeOptions::default())?;
        b.unpremultiply();
        merged.extend_from_slice(&b.data);
    }
    let (w, h) = (doc.width(), doc.height());
    zip.add(
        "mergedimage.png",
        &png(w, h, &to_pixels(&merged, depth), depth)?,
    )?;
    let (tw, th, thumb) = thumbnail(&merged, w as usize, h as usize);
    zip.add(
        "Thumbnails/thumbnail.png",
        &png(tw, th, &Pixels::U8(thumb), BitDepth::U8)?,
    )?;
    if doc.metadata.icc_profile.is_some() || doc.color_space != engine_color::ColorSpace::Srgb {
        warnings
            .note("OpenRaster cannot carry a color profile: readers will take the pixels as sRGB.");
    }
    Ok(Exported {
        bytes: zip.finish()?,
        warnings: warnings.finish(),
    })
}
