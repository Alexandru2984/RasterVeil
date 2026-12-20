//! Shared import/export plumbing: the layer tree produced by readers, the
//! document builder, the export walker and warning collection.

use engine_core::buffer::ImageBuf;
use engine_core::error::{EngineError, EngineResult};
use engine_core::geom::IRect;
use engine_core::ids::LayerId;
use engine_core::pixel::BitDepth;
use engine_document::Document;
use engine_document::layer::{Layer, LayerKind, LayerMask, Locks, RasterContent, TextContent};
use engine_render::composite::{CompositeOptions, layer_content, raster_mask_values};
use std::sync::Arc;

/// A document read from an interchange file.
pub struct Imported {
    pub document: Document,
    pub warnings: Vec<String>,
}

/// An encoded interchange file.
pub struct Exported {
    pub bytes: Vec<u8>,
    pub warnings: Vec<String>,
}

/// Bounds applied to untrusted input.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    pub max_dimension: u32,
    pub max_layers: usize,
    /// Largest single layer (including off-canvas parts), in pixels.
    pub max_layer_pixels: u64,
    /// Largest single decompressed entry or channel, in bytes.
    pub max_entry_bytes: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Limits {
            max_dimension: 30_000,
            max_layers: 8_000,
            max_layer_pixels: 400_000_000,
            max_entry_bytes: 1 << 30,
        }
    }
}

/// Layer properties shared by both formats.
pub(crate) struct Props {
    pub name: String,
    pub visible: bool,
    pub opacity: f32,
    pub fill_opacity: f32,
    pub blend: engine_core::blend::BlendMode,
    pub clipped: bool,
    pub locks: Locks,
    pub mask: Option<LayerMask>,
    pub vector_mask: Option<engine_document::VectorMask>,
    /// Kept for top-level groups.
    pub artboard: Option<engine_document::layer::Artboard>,
}

impl Props {
    pub(crate) fn named(name: impl Into<String>) -> Self {
        Props {
            name: name.into(),
            visible: true,
            opacity: 1.0,
            fill_opacity: 1.0,
            blend: engine_core::blend::BlendMode::Normal,
            clipped: false,
            locks: Locks::default(),
            mask: None,
            vector_mask: None,
            artboard: None,
        }
    }
}

pub(crate) enum NodeKind {
    Pixels(RasterContent),
    Text(Box<TextContent>),
    Group {
        children: Vec<Node>,
        pass_through: bool,
        expanded: bool,
    },
}

/// Imported layer tree node. Sibling lists are ordered bottom to top.
pub(crate) struct Node {
    pub props: Props,
    pub kind: NodeKind,
}

/// Builds tiles for `rect` (document coordinates) from straight RGBA
/// samples produced by `px(index)` in row-major order over `rect`.
pub(crate) fn raster_from_straight(
    rect: IRect,
    depth: BitDepth,
    px: impl Fn(usize) -> [f32; 4],
) -> EngineResult<RasterContent> {
    let mut rc = RasterContent::new(depth);
    for band in bands(rect) {
        let mut b = ImageBuf::new(band)?;
        let skip = (band.y - rect.y) as usize * rect.w as usize;
        for (i, out) in b.data.chunks_exact_mut(4).enumerate() {
            let p = px(skip + i);
            let a = if p[3].is_finite() {
                p[3].clamp(0.0, 1.0)
            } else {
                0.0
            };
            let c = |v: f32| if v.is_finite() { v } else { 0.0 };
            out.copy_from_slice(&[c(p[0]) * a, c(p[1]) * a, c(p[2]) * a, a]);
        }
        rc.pixels.write_from(&b, band, (0, 0));
    }
    Ok(rc)
}

/// Row bands of at most 64 rows covering `rect`.
pub(crate) fn bands(rect: IRect) -> impl Iterator<Item = IRect> {
    let step = 64;
    let n = if rect.is_empty() {
        0
    } else {
        (rect.h + step - 1) / step
    };
    (0..n).map(move |i| {
        let y = rect.y + i * step;
        IRect::new(rect.x, y, rect.w, step.min(rect.bottom() - y))
    })
}

/// Canvas properties of an imported document.
pub(crate) struct Canvas<'a> {
    pub name: &'a str,
    pub width: u32,
    pub height: u32,
    pub depth: BitDepth,
    pub dpi: Option<f64>,
    pub icc: Option<Vec<u8>>,
}

pub(crate) fn build_document(canvas: Canvas<'_>, nodes: Vec<Node>) -> EngineResult<Document> {
    let Canvas {
        name,
        width,
        height,
        depth,
        dpi,
        icc,
    } = canvas;
    let mut doc = Document::new(name, width, height, depth)?;
    doc.metadata.icc_profile = icc.map(Arc::new);
    doc.transact("Open", |d| {
        if let Some(dpi) = dpi.filter(|v| v.is_finite() && (1.0..=100_000.0).contains(v)) {
            d.set_dpi(dpi)?;
        }
        insert_nodes(d, nodes, None)?;
        d.active_layer = d.root().last().copied();
        Ok(())
    })?;
    doc.clear_history();
    doc.mark_saved();
    Ok(doc)
}

fn insert_nodes(d: &mut Document, nodes: Vec<Node>, parent: Option<LayerId>) -> EngineResult<()> {
    for (index, node) in nodes.into_iter().enumerate() {
        let id = d.alloc_id();
        let (kind, children) = match node.kind {
            NodeKind::Pixels(mut rc) => {
                if rc.pixels.depth() != d.depth() {
                    rc.pixels = rc.pixels.converted(d.depth());
                }
                (LayerKind::Raster(rc), None)
            }
            NodeKind::Text(mut tc) => {
                if tc.cache.pixels.depth() != d.depth() {
                    tc.cache.pixels = tc.cache.pixels.converted(d.depth());
                }
                (LayerKind::Text(*tc), None)
            }
            NodeKind::Group {
                children,
                pass_through,
                expanded,
            } => (
                LayerKind::Group {
                    children: Vec::new(),
                    pass_through,
                    expanded,
                },
                Some(children),
            ),
        };
        let p = node.props;
        let mut layer = Layer::new(id, p.name, kind);
        layer.visible = p.visible;
        layer.opacity = p.opacity.clamp(0.0, 1.0);
        layer.fill_opacity = p.fill_opacity.clamp(0.0, 1.0);
        layer.blend_mode = p.blend;
        layer.clipped = p.clipped;
        layer.locks = p.locks;
        layer.mask = p.mask;
        layer.vector_mask = p.vector_mask;
        if parent.is_none() && layer.is_group() {
            layer.artboard = p.artboard;
        }
        d.insert_layer(layer, parent, index)?;
        if let Some(children) = children {
            insert_nodes(d, children, Some(id))?;
        }
    }
    Ok(())
}

/// Exported layer tree node, bottom to top. Pixels are extracted lazily,
/// one layer at a time, to bound memory.
pub(crate) struct OutLayer {
    pub id: LayerId,
    pub kind: OutKind,
}

pub(crate) enum OutKind {
    /// Straight pixels over `rect` (document coordinates; may be empty).
    Pixels {
        rect: IRect,
    },
    Group {
        children: Vec<OutLayer>,
    },
}

pub(crate) fn collect(doc: &Document, w: &mut Warnings, keep_text: bool) -> Vec<OutLayer> {
    collect_list(doc, doc.root(), w, keep_text)
}

fn collect_list(
    doc: &Document,
    ids: &[LayerId],
    w: &mut Warnings,
    keep_text: bool,
) -> Vec<OutLayer> {
    let mut out = Vec::new();
    for &id in ids {
        let Some(l) = doc.layer(id) else { continue };
        if l.has_active_effects() {
            w.layer(EFFECTS, &l.name);
        }
        let pixels = |l: &Layer| OutKind::Pixels {
            rect: l
                .pixel_content()
                .map(|rc| {
                    rc.pixels
                        .content_bounds()
                        .translate(rc.offset.0, rc.offset.1)
                })
                .unwrap_or(IRect::EMPTY),
        };
        match &l.kind {
            LayerKind::Group { children, .. } => out.push(OutLayer {
                id,
                kind: OutKind::Group {
                    children: collect_list(doc, children, w, keep_text),
                },
            }),
            LayerKind::Adjustment(_) => w.layer(ADJUSTMENTS, &l.name),
            LayerKind::Fill(_) => {
                w.layer(FILLS, &l.name);
                out.push(OutLayer {
                    id,
                    kind: OutKind::Pixels {
                        rect: doc.canvas_rect(),
                    },
                });
            }
            LayerKind::Raster(_) => out.push(OutLayer {
                id,
                kind: pixels(l),
            }),
            LayerKind::Text(t) => {
                if !keep_text {
                    w.layer(RASTERIZED, &l.name);
                } else if t.path.is_some() {
                    w.layer(PATH_TEXT_RASTERIZED, &l.name);
                }
                out.push(OutLayer {
                    id,
                    kind: pixels(l),
                });
            }
            LayerKind::Shape(_) | LayerKind::SmartObject(_) => {
                w.layer(RASTERIZED, &l.name);
                out.push(OutLayer {
                    id,
                    kind: pixels(l),
                });
            }
        }
    }
    out
}

const EFFECTS: &str = "Layer styles are not exported; they are visible only in the flattened image";
const ADJUSTMENTS: &str =
    "Adjustment layers are not exported; they are visible only in the flattened image";
const FILLS: &str = "Fill layers were exported as pixels";
const RASTERIZED: &str = "Text, shape and smart object layers were exported as pixels";
const PATH_TEXT_RASTERIZED: &str =
    "Type-on-a-path layout is not preserved in PSD; its rendered pixels were kept";

/// Straight (non-premultiplied) pixels of a layer's own content for `rect`.
pub(crate) fn straight_pixels(
    doc: &Document,
    layer: &Layer,
    rect: IRect,
) -> EngineResult<ImageBuf> {
    let mut buf = match layer_content(doc, layer, rect, &CompositeOptions::default())? {
        Some(b) => b,
        None => ImageBuf::new(rect)?,
    };
    buf.unpremultiply();
    Ok(buf)
}

/// Effective layer mask coverage (density and feather applied) for
/// `rect`, whether or not the mask is enabled; the vector mask is not
/// included. `None` without a layer mask.
pub(crate) fn mask_coverage(layer: &Layer, rect: IRect) -> EngineResult<Option<Vec<f32>>> {
    let Some(mask) = &layer.mask else {
        return Ok(None);
    };
    if mask.enabled {
        return raster_mask_values(layer, rect);
    }
    let mut enabled = layer.clone();
    if let Some(m) = enabled.mask.as_mut() {
        m.enabled = true;
    }
    raster_mask_values(&enabled, rect)
}

/// Mask coverage outside the stored mask tiles, as 0–255.
pub(crate) fn mask_default(mask: &LayerMask) -> u8 {
    let d = mask.density.clamp(0.0, 1.0);
    let v = 1.0 - d * (1.0 - mask.grid.default_value() as f32 / 255.0);
    (v * 255.0).round() as u8
}

/// Collected warnings: free-form notes plus per-category layer name lists.
#[derive(Default)]
pub(crate) struct Warnings {
    notes: Vec<String>,
    layers: Vec<(&'static str, Vec<String>)>,
}

impl Warnings {
    pub(crate) fn note(&mut self, msg: impl Into<String>) {
        let msg = msg.into();
        if !self.notes.contains(&msg) {
            self.notes.push(msg);
        }
    }

    pub(crate) fn layer(&mut self, what: &'static str, name: &str) {
        match self.layers.iter_mut().find(|(w, _)| *w == what) {
            Some((_, names)) => names.push(name.to_string()),
            None => self.layers.push((what, vec![name.to_string()])),
        }
    }

    pub(crate) fn finish(self) -> Vec<String> {
        let mut out = self.notes;
        for (what, names) in self.layers {
            let mut list = names
                .iter()
                .take(5)
                .map(|n| format!("“{n}”"))
                .collect::<Vec<_>>()
                .join(", ");
            if names.len() > 5 {
                list.push_str(&format!(" and {} more", names.len() - 5));
            }
            out.push(format!("{what}: {list}."));
        }
        out
    }
}

/// Big-endian reader over untrusted bytes; every read is bounds-checked.
pub(crate) struct Cur<'a> {
    pub(crate) d: &'a [u8],
    pub(crate) p: usize,
    /// Format name prefixed to errors.
    label: &'static str,
}

impl<'a> Cur<'a> {
    pub(crate) fn new(label: &'static str, d: &'a [u8]) -> Self {
        Cur { d, p: 0, label }
    }
    pub(crate) fn err(&self, msg: impl std::fmt::Display) -> EngineError {
        EngineError::Decode(format!("{}: {msg}", self.label))
    }
    pub(crate) fn left(&self) -> usize {
        self.d.len() - self.p
    }
    pub(crate) fn take(&mut self, n: usize) -> EngineResult<&'a [u8]> {
        if n > self.left() {
            return Err(self.err("the file is truncated"));
        }
        let s = &self.d[self.p..self.p + n];
        self.p += n;
        Ok(s)
    }
    pub(crate) fn skip(&mut self, n: usize) -> EngineResult<()> {
        self.take(n).map(|_| ())
    }
    pub(crate) fn u8(&mut self) -> EngineResult<u8> {
        Ok(self.take(1)?[0])
    }
    pub(crate) fn u16(&mut self) -> EngineResult<u16> {
        let b = self.take(2)?;
        Ok(u16::from_be_bytes([b[0], b[1]]))
    }
    pub(crate) fn i16(&mut self) -> EngineResult<i16> {
        Ok(self.u16()? as i16)
    }
    pub(crate) fn u32(&mut self) -> EngineResult<u32> {
        let b = self.take(4)?;
        Ok(u32::from_be_bytes([b[0], b[1], b[2], b[3]]))
    }
    pub(crate) fn i32(&mut self) -> EngineResult<i32> {
        Ok(self.u32()? as i32)
    }
    pub(crate) fn f64(&mut self) -> EngineResult<f64> {
        let hi = self.u32()? as u64;
        let lo = self.u32()? as u64;
        Ok(f64::from_bits((hi << 32) | lo))
    }
    /// A 4-byte length, or 8 bytes when `long`.
    pub(crate) fn len(&mut self, long: bool) -> EngineResult<usize> {
        let v = if long {
            ((self.u32()? as u64) << 32) | self.u32()? as u64
        } else {
            self.u32()? as u64
        };
        usize::try_from(v).map_err(|_| self.err("length out of range"))
    }
    pub(crate) fn key(&mut self) -> EngineResult<[u8; 4]> {
        let b = self.take(4)?;
        Ok([b[0], b[1], b[2], b[3]])
    }
}
