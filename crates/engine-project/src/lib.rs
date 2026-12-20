//! RasterVeil native project format (`.rvl`).
//!
//! A project is a [`container`] whose resource 0 is a JSON manifest
//! describing the document and layer tree. Pixel data lives in separate
//! resources (one per 256×256 tile), so layers, masks, the thumbnail or a
//! single tile can be located and verified independently.
//!
//! Compatibility rules (see `docs/file-formats/rvl.md`):
//! * unknown JSON fields are ignored;
//! * unknown layer kinds load as empty placeholder layers with a warning;
//! * a newer *minor* version opens with a warning, a newer *major* version
//!   is rejected.

pub mod container;

use container::{Reader, Writer};
use engine_color::spaces::ColorSpace;
use engine_core::blend::BlendMode;
use engine_core::error::{EngineError, EngineResult};
use engine_core::geom::Affine;
use engine_core::ids::LayerId;
use engine_core::mask::{MaskGrid, MaskTile};
use engine_core::pixel::{BitDepth, Rgba};
use engine_core::tile::{TILE_PIXELS, Tile, TileCoord, TileData, TileGrid};
use engine_document::comps::{
    LayerComp, MAX_COMP_LAYERS, MAX_LAYER_COMPS, validate_comp_comment, validate_comp_name,
};
use engine_document::document::MAX_ALPHA_CHANNELS;
use engine_document::effects::LayerEffect;
use engine_document::layer::{
    Artboard, FillContent, FillRule, Interpolation, Layer, LayerKind, LayerMask, Locks,
    MAX_ARTBOARDS, MAX_TEXT_RUNS, PathCmd, RasterContent, ShapeContent, SmartFilter,
    SmartObjectContent, SmartSource, StrokeStyle, TextContent, TextPath, TextRun, TextStyle,
    TextWarp,
};
use engine_document::paths::{
    DocPath, MAX_DOC_PATHS, MAX_PATH_COMMANDS, VectorMask, VectorPath, validate_path_name,
};
use engine_document::timeline::{
    DEFAULT_FRAME_DELAY_MS, MAX_ANIMATION_FRAMES, MAX_FRAME_DELAY_MS, MAX_FRAME_LAYERS,
    MIN_FRAME_DELAY_MS, Timeline,
};
use engine_document::{AlphaChannel, Document, Guide, Selection};
use engine_filters::Adjustment;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::Arc;

/// Pointer-keyed map used to store tiles shared between layers once.
type PtrMap = HashMap<usize, u32>;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TileRef {
    pub tx: i32,
    pub ty: i32,
    pub res: u32,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct GridRef {
    pub depth: BitDepth,
    pub offset: (i32, i32),
    pub tiles: Vec<TileRef>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct MaskRef {
    pub default: u8,
    pub tiles: Vec<TileRef>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct MaskManifest {
    pub grid: MaskRef,
    pub offset: (i32, i32),
    pub enabled: bool,
    pub linked: bool,
    pub density: f32,
    pub feather: f32,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "kebab-case")]
pub enum KindManifest {
    Raster {
        pixels: GridRef,
    },
    Group {
        children: Vec<u64>,
        pass_through: bool,
        expanded: bool,
    },
    Adjustment {
        adjustment: Adjustment,
    },
    Fill {
        fill: FillContent,
    },
    Text {
        style: TextStyle,
        text: String,
        origin: (f32, f32),
        box_width: Option<f32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        box_height: Option<f32>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        runs: Vec<TextRun>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        path: Option<TextPath>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        warp: Option<TextWarp>,
        cache: Option<GridRef>,
    },
    Shape {
        path: Vec<PathCmd>,
        fill: Option<Rgba>,
        fill_rule: FillRule,
        stroke: Option<StrokeStyle>,
        cache: Option<GridRef>,
    },
    SmartObject {
        source: u32,
        transform: Affine,
        interpolation: Interpolation,
        filters: Vec<SmartFilter>,
        cache: Option<GridRef>,
    },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct LayerManifest {
    pub id: u64,
    pub name: String,
    pub visible: bool,
    pub opacity: f32,
    pub fill_opacity: f32,
    pub blend_mode: BlendMode,
    #[serde(default)]
    pub locks: Locks,
    #[serde(default)]
    pub clipped: bool,
    #[serde(default)]
    pub background: bool,
    #[serde(default)]
    pub mask: Option<MaskManifest>,
    /// Vector mask (format 1.2).
    #[serde(default)]
    pub vector_mask: Option<VectorMaskManifest>,
    /// Artboard of a top-level group (format 1.2).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub artboard: Option<Artboard>,
    #[serde(default)]
    pub effects: Vec<LayerEffect>,
    #[serde(default = "yes")]
    pub effects_enabled: bool,
    #[serde(default)]
    pub seed: u64,
    pub kind: serde_json::Value,
}

fn yes() -> bool {
    true
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SmartSourceManifest {
    pub name: String,
    pub width: u32,
    pub height: u32,
    pub pixels: GridRef,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DocumentManifest {
    pub name: String,
    pub width: u32,
    pub height: u32,
    pub dpi: f64,
    pub depth: BitDepth,
    #[serde(default)]
    pub color_space: ColorSpace,
    /// Image ▸ Mode (RGB when absent).
    #[serde(default)]
    pub mode: engine_document::ImageMode,
    #[serde(default)]
    pub guides: Vec<Guide>,
    #[serde(default)]
    pub active_layer: Option<u64>,
    #[serde(default)]
    pub selected_layers: Vec<u64>,
    #[serde(default)]
    pub icc_profile: Option<u32>,
    #[serde(default)]
    pub exif: Option<u32>,
    #[serde(default)]
    pub source_format: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Manifest {
    pub format: String,
    pub version: (u16, u16),
    pub generator: String,
    pub document: DocumentManifest,
    pub root: Vec<u64>,
    pub layers: Vec<LayerManifest>,
    #[serde(default)]
    pub smart_sources: Vec<SmartSourceManifest>,
    #[serde(default)]
    pub selection: Option<MaskRef>,
    /// Alpha channels (format 1.1).
    #[serde(default)]
    pub channels: Vec<ChannelManifest>,
    /// Paths of the Paths panel (format 1.2).
    #[serde(default)]
    pub paths: Vec<PathManifest>,
    /// Layer comps (format 1.2).
    #[serde(default)]
    pub layer_comps: Vec<LayerComp>,
    /// Frame animation timeline (format 1.4).
    #[serde(default)]
    pub timeline: Timeline,
    #[serde(default)]
    pub thumbnail: Option<u32>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PathManifest {
    pub id: u32,
    pub name: String,
    #[serde(default)]
    pub work: bool,
    pub path: VectorPath,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct VectorMaskManifest {
    pub path: VectorPath,
    #[serde(default)]
    pub invert: bool,
    #[serde(default = "yes")]
    pub enabled: bool,
    #[serde(default = "yes")]
    pub linked: bool,
    #[serde(default = "one")]
    pub density: f32,
    #[serde(default)]
    pub feather: f32,
}

fn one() -> f32 {
    1.0
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ChannelManifest {
    pub id: u32,
    pub name: String,
    pub mask: MaskRef,
    pub color: [u8; 3],
    pub opacity: f32,
}

const FORMAT_NAME: &str = "rasterveil-project";

fn err(msg: impl Into<String>) -> EngineError {
    EngineError::Project(msg.into())
}

struct Saver {
    w: Writer,
    seen: PtrMap,
}

impl Saver {
    fn grid(&mut self, g: &TileGrid, offset: (i32, i32)) -> GridRef {
        let mut tiles = Vec::new();
        for c in g.coords() {
            let Some(t) = g.tile(c) else { continue };
            let key = Arc::as_ptr(t) as usize;
            let res = match self.seen.get(&key) {
                Some(r) => *r,
                None => {
                    let bytes = tile_bytes(t);
                    let r = self.w.add("tile", &bytes, true);
                    self.seen.insert(key, r);
                    r
                }
            };
            tiles.push(TileRef {
                tx: c.tx,
                ty: c.ty,
                res,
            });
        }
        GridRef {
            depth: g.depth(),
            offset,
            tiles,
        }
    }

    fn mask(&mut self, m: &MaskGrid) -> MaskRef {
        let mut tiles = Vec::new();
        for c in m.coords() {
            let Some(t) = m.tile(c) else { continue };
            let res = self.w.add("mask-tile", &t.data, true);
            tiles.push(TileRef {
                tx: c.tx,
                ty: c.ty,
                res,
            });
        }
        MaskRef {
            default: m.default_value(),
            tiles,
        }
    }
}

fn tile_bytes(t: &Tile) -> Vec<u8> {
    match t.data() {
        TileData::U8(d) => d.to_vec(),
        TileData::U16(d) => d.iter().flat_map(|v| v.to_le_bytes()).collect(),
        TileData::F32(d) => d.iter().flat_map(|v| v.to_le_bytes()).collect(),
    }
}

/// Serializes a document. `thumbnail` is an already-encoded PNG.
pub fn save(doc: &Document, thumbnail: Option<&[u8]>) -> EngineResult<Vec<u8>> {
    let mut s = Saver {
        w: Writer::new(),
        seen: PtrMap::new(),
    };
    // Resource 0 is reserved for the manifest; it is written last but its
    // id must be 0, so reserve it with a placeholder and patch the index.
    let placeholder = s.w.add("manifest", &[], false);
    debug_assert_eq!(placeholder, 0);
    let mut smart_sources: Vec<SmartSourceManifest> = Vec::new();
    let mut smart_ids: Vec<usize> = Vec::new();
    let mut layers = Vec::new();
    for l in doc.layers() {
        let kind = match &l.kind {
            LayerKind::Raster(r) => KindManifest::Raster {
                pixels: s.grid(&r.pixels, r.offset),
            },
            LayerKind::Group {
                children,
                pass_through,
                expanded,
            } => KindManifest::Group {
                children: children.iter().map(|c| c.0).collect(),
                pass_through: *pass_through,
                expanded: *expanded,
            },
            LayerKind::Adjustment(a) => KindManifest::Adjustment {
                adjustment: a.clone(),
            },
            LayerKind::Fill(f) => KindManifest::Fill { fill: f.clone() },
            LayerKind::Text(t) => KindManifest::Text {
                style: t.style.clone(),
                text: t.text.clone(),
                origin: t.origin,
                box_width: t.box_width,
                box_height: t.box_height,
                runs: t.runs.clone(),
                path: t.path.clone(),
                warp: t.warp,
                cache: t
                    .cache_valid
                    .then(|| s.grid(&t.cache.pixels, t.cache.offset)),
            },
            LayerKind::Shape(sh) => KindManifest::Shape {
                path: sh.path.clone(),
                fill: sh.fill,
                fill_rule: sh.fill_rule,
                stroke: sh.stroke.clone(),
                cache: sh
                    .cache_valid
                    .then(|| s.grid(&sh.cache.pixels, sh.cache.offset)),
            },
            LayerKind::SmartObject(so) => {
                let key = Arc::as_ptr(&so.source) as usize;
                let idx = match smart_ids.iter().position(|k| *k == key) {
                    Some(i) => i,
                    None => {
                        let pixels = s.grid(&so.source.pixels, (0, 0));
                        smart_sources.push(SmartSourceManifest {
                            name: so.source.name.clone(),
                            width: so.source.width,
                            height: so.source.height,
                            pixels,
                        });
                        smart_ids.push(key);
                        smart_sources.len() - 1
                    }
                };
                KindManifest::SmartObject {
                    source: idx as u32,
                    transform: so.transform,
                    interpolation: so.interpolation,
                    filters: so.filters.clone(),
                    cache: so
                        .cache_valid
                        .then(|| s.grid(&so.cache.pixels, so.cache.offset)),
                }
            }
        };
        let mask = l.mask.as_ref().map(|m| MaskManifest {
            grid: s.mask(&m.grid),
            offset: m.offset,
            enabled: m.enabled,
            linked: m.linked,
            density: m.density,
            feather: m.feather,
        });
        let vector_mask = l.vector_mask.as_ref().map(|m| VectorMaskManifest {
            path: (*m.path).clone(),
            invert: m.invert,
            enabled: m.enabled,
            linked: m.linked,
            density: m.density,
            feather: m.feather,
        });
        layers.push(LayerManifest {
            id: l.id.0,
            name: l.name.clone(),
            visible: l.visible,
            opacity: l.opacity,
            fill_opacity: l.fill_opacity,
            blend_mode: l.blend_mode,
            locks: l.locks,
            clipped: l.clipped,
            background: l.background,
            mask,
            vector_mask,
            artboard: l.artboard,
            effects: l.effects.clone(),
            effects_enabled: l.effects_enabled,
            seed: l.seed,
            kind: serde_json::to_value(kind).map_err(|e| err(e.to_string()))?,
        });
    }
    layers.sort_by_key(|l| l.id);
    let selection = doc.selection().mask.as_ref().map(|m| s.mask(m));
    let channels = doc
        .channels()
        .iter()
        .map(|c| ChannelManifest {
            id: c.id,
            name: c.name.clone(),
            mask: s.mask(&c.mask),
            color: c.color,
            opacity: c.opacity,
        })
        .collect();
    let paths = doc
        .paths()
        .iter()
        .map(|p| PathManifest {
            id: p.id,
            name: p.name.clone(),
            work: p.work,
            path: (*p.path).clone(),
        })
        .collect();
    let thumbnail = thumbnail.map(|t| s.w.add("thumbnail-png", t, false));
    let icc_profile = doc
        .metadata
        .icc_profile
        .as_ref()
        .map(|p| s.w.add("icc-profile", p, true));
    let exif = doc.metadata.exif.as_ref().map(|p| s.w.add("exif", p, true));
    let manifest = Manifest {
        format: FORMAT_NAME.into(),
        version: (container::MAJOR, container::MINOR),
        generator: concat!("RasterVeil ", env!("CARGO_PKG_VERSION")).into(),
        document: DocumentManifest {
            name: doc.name.clone(),
            width: doc.width(),
            height: doc.height(),
            dpi: doc.dpi,
            depth: doc.depth(),
            color_space: doc.color_space,
            mode: doc.mode().clone(),
            guides: doc.guides.clone(),
            active_layer: doc.active_layer.map(|i| i.0),
            selected_layers: doc.selected_layers.iter().map(|i| i.0).collect(),
            icc_profile,
            exif,
            source_format: doc.metadata.source_format.clone(),
        },
        root: doc.root().iter().map(|i| i.0).collect(),
        layers,
        smart_sources,
        selection,
        channels,
        paths,
        layer_comps: doc.comps().to_vec(),
        timeline: doc.timeline().clone(),
        thumbnail,
    };
    let json = serde_json::to_vec(&manifest).map_err(|e| err(e.to_string()))?;
    let manifest_id = s.w.add("manifest", &json, true);
    let mut bytes = s.w.finish()?;
    // Point resource 0 at the real manifest by rewriting the index entry.
    patch_manifest_entry(&mut bytes, manifest_id)?;
    Ok(bytes)
}

/// Rewrites the index so that id 0 refers to the manifest written as
/// `manifest_id` (keeps the format's "resource 0 = manifest" rule while
/// allowing the manifest to be produced last).
fn patch_manifest_entry(bytes: &mut Vec<u8>, manifest_id: u32) -> EngineResult<()> {
    let reader = Reader::open(bytes)?;
    let mut index = reader.index.clone();
    let real = index
        .resources
        .iter()
        .find(|e| e.id == manifest_id)
        .cloned()
        .ok_or_else(|| err("manifest missing"))?;
    index.resources.retain(|e| e.id != manifest_id);
    if let Some(e0) = index.resources.iter_mut().find(|e| e.id == 0) {
        *e0 = container::ResourceEntry { id: 0, ..real };
    }
    let json = serde_json::to_vec(&index).map_err(|e| err(e.to_string()))?;
    let comp = lz4_flex::block::compress(&json);
    let mut off_b = [0u8; 8];
    off_b.copy_from_slice(&bytes[16..24]);
    let index_offset = u64::from_le_bytes(off_b) as usize;
    bytes.truncate(index_offset);
    bytes.extend_from_slice(&comp);
    bytes[24..32].copy_from_slice(&(comp.len() as u64).to_le_bytes());
    bytes[32..40].copy_from_slice(&(json.len() as u64).to_le_bytes());
    bytes[40..44].copy_from_slice(&crc32fast::hash(&comp).to_le_bytes());
    let hcrc = crc32fast::hash(&bytes[0..44]);
    bytes[44..48].copy_from_slice(&hcrc.to_le_bytes());
    Ok(())
}

pub struct Loaded {
    pub document: Document,
    pub warnings: Vec<String>,
}

fn read_manifest(r: &Reader) -> EngineResult<Manifest> {
    let json = r.read(0)?;
    let m: Manifest =
        serde_json::from_slice(&json).map_err(|e| err(format!("invalid manifest: {e}")))?;
    if m.format != FORMAT_NAME {
        return Err(err("not a RasterVeil project manifest"));
    }
    Ok(m)
}

/// Reads only the embedded thumbnail (PNG bytes), if any.
pub fn read_thumbnail(bytes: &[u8]) -> EngineResult<Option<Vec<u8>>> {
    let r = Reader::open(bytes)?;
    let m = read_manifest(&r)?;
    match m.thumbnail {
        Some(id) => Ok(Some(r.read(id)?)),
        None => Ok(None),
    }
}

fn load_grid(r: &Reader, g: &GridRef) -> EngineResult<TileGrid> {
    let mut grid = TileGrid::new(g.depth);
    for t in &g.tiles {
        let data = r.read(t.res)?;
        let tile = match g.depth {
            BitDepth::U8 => Tile::from_u8(data),
            BitDepth::U16 => {
                if data.len() != TILE_PIXELS * 8 {
                    None
                } else {
                    Tile::from_u16(
                        data.chunks_exact(2)
                            .map(|c| u16::from_le_bytes([c[0], c[1]]))
                            .collect(),
                    )
                }
            }
            BitDepth::F32 => {
                if data.len() != TILE_PIXELS * 16 {
                    None
                } else {
                    let v: Vec<f32> = data
                        .chunks_exact(4)
                        .map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]]))
                        .collect();
                    if v.iter().any(|x| !x.is_finite()) {
                        return Err(err("tile contains invalid floating-point values"));
                    }
                    Tile::from_f32(v)
                }
            }
        }
        .ok_or_else(|| err("tile has the wrong size"))?;
        grid.insert(TileCoord::new(t.tx, t.ty), Arc::new(tile));
    }
    Ok(grid)
}

fn load_mask(r: &Reader, m: &MaskRef) -> EngineResult<MaskGrid> {
    let mut grid = MaskGrid::new(m.default);
    for t in &m.tiles {
        let tile = MaskTile::from_vec(r.read(t.res)?)
            .ok_or_else(|| err("mask tile has the wrong size"))?;
        grid.insert(TileCoord::new(t.tx, t.ty), Arc::new(tile));
    }
    Ok(grid)
}

fn valid_unit(v: f32) -> bool {
    v.is_finite() && (0.0..=1.0).contains(&v)
}

/// Parses a project file.
pub fn load(bytes: &[u8]) -> EngineResult<Loaded> {
    let r = Reader::open(bytes)?;
    let mut warnings = Vec::new();
    if r.minor > container::MINOR {
        warnings.push(format!(
            "This project was saved by a newer version (format {}.{}); features it uses may be missing.",
            r.major, r.minor
        ));
    }
    let m = read_manifest(&r)?;
    let d = &m.document;
    let mut doc = Document::new(d.name.clone(), d.width, d.height, d.depth)?;
    doc.dpi = if d.dpi.is_finite() && (1.0..=100_000.0).contains(&d.dpi) {
        d.dpi
    } else {
        72.0
    };
    doc.color_space = d.color_space;
    doc.load_mode(d.mode.clone())?;
    doc.guides = d
        .guides
        .iter()
        .filter(|g| g.position.is_finite())
        .cloned()
        .collect();
    doc.metadata.source_format = d.source_format.clone();
    if let Some(id) = d.icc_profile {
        doc.metadata.icc_profile = Some(Arc::new(r.read(id)?));
    }
    if let Some(id) = d.exif {
        doc.metadata.exif = Some(Arc::new(r.read(id)?));
    }
    let mut sources = Vec::new();
    for s in &m.smart_sources {
        sources.push(Arc::new(SmartSource {
            width: s.width,
            height: s.height,
            pixels: load_grid(&r, &s.pixels)?,
            name: s.name.clone(),
        }));
    }
    let mut layers = Vec::with_capacity(m.layers.len());
    let root_ids: std::collections::HashSet<u64> = m.root.iter().copied().collect();
    let mut artboards = 0;
    for lm in &m.layers {
        if !(valid_unit(lm.opacity) && valid_unit(lm.fill_opacity)) {
            return Err(err(format!("layer {} has invalid opacity", lm.id)));
        }
        let kind = match serde_json::from_value::<KindManifest>(lm.kind.clone()) {
            Ok(k) => match k {
                KindManifest::Raster { pixels } => LayerKind::Raster(RasterContent {
                    pixels: load_grid(&r, &pixels)?,
                    offset: pixels.offset,
                }),
                KindManifest::Group {
                    children,
                    pass_through,
                    expanded,
                } => LayerKind::Group {
                    children: children.into_iter().map(LayerId).collect(),
                    pass_through,
                    expanded,
                },
                KindManifest::Adjustment { adjustment } => {
                    adjustment
                        .validate()
                        .map_err(|e| err(format!("layer {}: {e}", lm.id)))?;
                    LayerKind::Adjustment(adjustment)
                }
                KindManifest::Fill { fill } => LayerKind::Fill(fill),
                KindManifest::Text {
                    style,
                    text,
                    origin,
                    box_width,
                    box_height,
                    runs,
                    path,
                    warp,
                    cache,
                } => {
                    if runs.len() > MAX_TEXT_RUNS {
                        return Err(err(format!("layer {} has too many text runs", lm.id)));
                    }
                    if let Some(p) = &path {
                        p.path
                            .validate(MAX_PATH_COMMANDS)
                            .map_err(|e| err(format!("layer {}: {e}", lm.id)))?;
                    }
                    let (cache, valid) = match cache {
                        Some(g) => (
                            RasterContent {
                                pixels: load_grid(&r, &g)?,
                                offset: g.offset,
                            },
                            true,
                        ),
                        None => (RasterContent::new(d.depth), false),
                    };
                    LayerKind::Text(TextContent {
                        style,
                        text,
                        origin,
                        box_width,
                        box_height,
                        runs,
                        path,
                        warp,
                        cache,
                        cache_valid: valid,
                        layout: None,
                    })
                }
                KindManifest::Shape {
                    path,
                    fill,
                    fill_rule,
                    stroke,
                    cache,
                } => {
                    let (cache, valid) = match cache {
                        Some(g) => (
                            RasterContent {
                                pixels: load_grid(&r, &g)?,
                                offset: g.offset,
                            },
                            true,
                        ),
                        None => (RasterContent::new(d.depth), false),
                    };
                    LayerKind::Shape(ShapeContent {
                        path,
                        fill,
                        fill_rule,
                        stroke,
                        cache,
                        cache_valid: valid,
                    })
                }
                KindManifest::SmartObject {
                    source,
                    transform,
                    interpolation,
                    filters,
                    cache,
                } => {
                    let src = sources
                        .get(source as usize)
                        .cloned()
                        .ok_or_else(|| err("missing smart object source"))?;
                    let (cache, valid) = match cache {
                        Some(g) => (
                            RasterContent {
                                pixels: load_grid(&r, &g)?,
                                offset: g.offset,
                            },
                            true,
                        ),
                        None => (RasterContent::new(d.depth), false),
                    };
                    LayerKind::SmartObject(SmartObjectContent {
                        source: src,
                        transform,
                        interpolation,
                        filters,
                        cache,
                        cache_valid: valid,
                    })
                }
            },
            Err(_) => {
                let t = lm
                    .kind
                    .get("type")
                    .and_then(|v| v.as_str())
                    .unwrap_or("unknown");
                warnings.push(format!(
                    "Layer “{}” uses an unsupported kind ({t}) and was replaced by an empty layer.",
                    lm.name
                ));
                LayerKind::Raster(RasterContent::new(d.depth))
            }
        };
        let mut layer = Layer::new(LayerId(lm.id), lm.name.clone(), kind);
        layer.visible = lm.visible;
        layer.opacity = lm.opacity;
        layer.fill_opacity = lm.fill_opacity;
        layer.blend_mode = lm.blend_mode;
        layer.locks = lm.locks;
        layer.clipped = lm.clipped;
        layer.background = lm.background;
        layer.effects = lm.effects.clone();
        layer.effects_enabled = lm.effects_enabled;
        layer.seed = lm.seed;
        if let Some(a) = lm.artboard {
            if !a.is_valid() {
                return Err(err("invalid artboard"));
            }
            if layer.is_group() && root_ids.contains(&lm.id) {
                artboards += 1;
                if artboards > MAX_ARTBOARDS {
                    return Err(err("too many artboards"));
                }
                layer.artboard = Some(a);
            } else {
                warnings.push(format!(
                    "“{}” is not a top-level group and was loaded without its artboard.",
                    lm.name
                ));
            }
        }
        if let Some(vm) = &lm.vector_mask {
            vm.path
                .validate(MAX_PATH_COMMANDS)
                .map_err(|e| err(format!("vector mask: {e}")))?;
            layer.vector_mask = Some(VectorMask {
                path: std::sync::Arc::new(vm.path.clone()),
                invert: vm.invert,
                enabled: vm.enabled,
                linked: vm.linked,
                density: if valid_unit(vm.density) {
                    vm.density
                } else {
                    1.0
                },
                feather: if vm.feather.is_finite() {
                    vm.feather.clamp(0.0, 1000.0)
                } else {
                    0.0
                },
            });
        }
        if let Some(mm) = &lm.mask {
            layer.mask = Some(LayerMask {
                grid: load_mask(&r, &mm.grid)?,
                offset: mm.offset,
                enabled: mm.enabled,
                linked: mm.linked,
                density: if valid_unit(mm.density) {
                    mm.density
                } else {
                    1.0
                },
                feather: if mm.feather.is_finite() {
                    mm.feather.clamp(0.0, 1000.0)
                } else {
                    0.0
                },
            });
        }
        layers.push(layer);
    }
    doc.load_layers(layers, m.root.iter().map(|i| LayerId(*i)).collect())?;
    if let Some(sel) = &m.selection {
        doc.load_selection(Selection {
            mask: Some(load_mask(&r, sel)?),
        });
    }
    if m.channels.len() > MAX_ALPHA_CHANNELS {
        return Err(err("too many alpha channels"));
    }
    let mut channels: Vec<AlphaChannel> = Vec::with_capacity(m.channels.len());
    for c in &m.channels {
        if channels.iter().any(|x| x.id == c.id) {
            return Err(err("duplicate alpha channel id"));
        }
        let mut ch = AlphaChannel::new(
            c.id,
            c.name.chars().take(255).collect::<String>(),
            load_mask(&r, &c.mask)?,
        );
        ch.color = c.color;
        ch.opacity = if c.opacity.is_finite() {
            c.opacity.clamp(0.0, 1.0)
        } else {
            AlphaChannel::DEFAULT_OPACITY
        };
        channels.push(ch);
    }
    doc.load_channels(channels);
    if m.paths.len() > MAX_DOC_PATHS {
        return Err(err("too many paths"));
    }
    let mut paths: Vec<DocPath> = Vec::with_capacity(m.paths.len());
    for p in &m.paths {
        if paths.iter().any(|x| x.id == p.id) {
            return Err(err("duplicate path id"));
        }
        p.path
            .validate(MAX_PATH_COMMANDS)
            .map_err(|e| err(format!("path: {e}")))?;
        let work = p.work && !paths.iter().any(|x| x.work);
        paths.push(DocPath {
            id: p.id,
            name: validate_path_name(&p.name).unwrap_or_else(|_| "Path".into()),
            work,
            path: std::sync::Arc::new(p.path.clone()),
        });
    }
    doc.load_paths(paths);
    if m.layer_comps.len() > MAX_LAYER_COMPS {
        return Err(err("too many layer comps"));
    }
    let mut comps: Vec<LayerComp> = Vec::with_capacity(m.layer_comps.len());
    for c in &m.layer_comps {
        if comps.iter().any(|x| x.id == c.id) {
            return Err(err("duplicate layer comp id"));
        }
        if c.layers.len() > MAX_COMP_LAYERS {
            return Err(err("layer comp with too many layers"));
        }
        if c.layers
            .values()
            .any(|l| !(valid_unit(l.opacity) && valid_unit(l.fill_opacity)))
        {
            return Err(err(format!("layer comp {} has invalid opacity", c.id)));
        }
        let mut c = c.clone();
        c.name = validate_comp_name(&c.name).unwrap_or_else(|_| "Layer Comp".into());
        c.comment = validate_comp_comment(&c.comment);
        comps.push(c);
    }
    doc.load_comps(comps);
    if m.timeline.frames.len() > MAX_ANIMATION_FRAMES {
        return Err(err("too many animation frames"));
    }
    let mut tl = m.timeline.clone();
    let mut seen_ids = std::collections::HashSet::with_capacity(tl.frames.len());
    for f in &mut tl.frames {
        if !seen_ids.insert(f.id) {
            return Err(err("duplicate animation frame id"));
        }
        if f.layers.len() > MAX_FRAME_LAYERS {
            return Err(err("animation frame has too many layers"));
        }
        if f.layers.values().any(|l| !valid_unit(l.opacity)) {
            return Err(err(format!("animation frame {} has invalid opacity", f.id)));
        }
        if !(MIN_FRAME_DELAY_MS..=MAX_FRAME_DELAY_MS).contains(&f.delay_ms) {
            f.delay_ms = DEFAULT_FRAME_DELAY_MS;
        }
    }
    if let Some(active) = tl.active_frame
        && !seen_ids.contains(&active)
    {
        tl.active_frame = tl.frames.first().map(|f| f.id);
    }
    doc.load_timeline(tl);
    doc.active_layer = d
        .active_layer
        .map(LayerId)
        .filter(|id| doc.layer(*id).is_some());
    doc.selected_layers = d
        .selected_layers
        .iter()
        .map(|i| LayerId(*i))
        .filter(|id| doc.layer(*id).is_some())
        .collect();
    doc.mark_saved();
    Ok(Loaded {
        document: doc,
        warnings,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use engine_core::buffer::ImageBuf;
    use engine_core::geom::IRect;
    use engine_document::paths::PathOp;

    fn sample_doc(depth: BitDepth) -> Document {
        let mut doc = Document::new("Sample", 600, 300, depth).expect("doc");
        doc.transact("setup", |d| {
            let a = d.new_raster_layer("Paint", None)?;
            let mut b = ImageBuf::new(IRect::new(10, 10, 400, 200))?;
            for y in 10..210 {
                for x in 10..410 {
                    b.set(
                        x,
                        y,
                        [x as f32 / 600.0 * 0.5, 0.25, y as f32 / 300.0 * 0.5, 0.5],
                    );
                }
            }
            let l = d.layer_mut(a)?;
            l.raster_mut()
                .expect("r")
                .pixels
                .write_from(&b, b.rect, (0, 0));
            l.mask = Some(LayerMask::reveal_all());
            l.blend_mode = BlendMode::Multiply;
            l.opacity = 0.75;
            let dup = d.duplicate_layer(a)?;
            let g = d.group_layers(&[dup], "Group")?;
            let adj = d.alloc_id();
            d.insert_above(
                Layer::new(adj, "Curves", LayerKind::Adjustment(Adjustment::Invert)),
                Some(g),
            )?;
            let mut m = MaskGrid::new(0);
            m.fill_rect(IRect::new(5, 5, 50, 50), 200);
            d.set_selection(Selection { mask: Some(m) })?;
            let mut c = MaskGrid::new(0);
            c.fill_rect(IRect::new(100, 20, 30, 30), 255);
            let ch = d.add_channel("Sky", c)?;
            let ch = d.channel_mut(ch)?;
            ch.color = [0, 128, 255];
            ch.opacity = 0.25;
            let tri = VectorPath {
                commands: vec![
                    PathCmd::MoveTo { x: 10.0, y: 10.0 },
                    PathCmd::CubicTo {
                        x1: 50.0,
                        y1: 0.0,
                        x2: 90.0,
                        y2: 20.0,
                        x: 100.0,
                        y: 80.0,
                    },
                    PathCmd::LineTo { x: 10.0, y: 80.0 },
                    PathCmd::Close,
                    PathCmd::MoveTo { x: 20.0, y: 40.0 },
                    PathCmd::LineTo { x: 40.0, y: 40.0 },
                    PathCmd::LineTo { x: 40.0, y: 60.0 },
                    PathCmd::Close,
                ],
                ops: vec![PathOp::Combine, PathOp::Subtract],
            };
            d.add_path("Outline", tri.clone(), false)?;
            d.add_path("Work Path", tri.clone(), true)?;
            let mut vm = VectorMask::new(tri, true);
            vm.feather = 2.5;
            vm.linked = false;
            d.layer_mut(a)?.vector_mask = Some(vm);
            let mut states = std::collections::BTreeMap::new();
            states.insert(
                a.0,
                engine_document::CompLayer {
                    visible: false,
                    position: Some((3, 4)),
                    opacity: 0.25,
                    fill_opacity: 1.0,
                    blend_mode: BlendMode::Screen,
                    effects: Vec::new(),
                    effects_enabled: true,
                },
            );
            d.add_comp(
                LayerComp {
                    id: 0,
                    name: "Hidden paint".into(),
                    comment: "for review".into(),
                    visibility: true,
                    position: false,
                    appearance: true,
                    layers: states,
                },
                None,
            )?;
            let gid = d.alloc_id();
            let mut g = Layer::new(
                gid,
                "Board",
                LayerKind::Group {
                    children: Vec::new(),
                    pass_through: false,
                    expanded: true,
                },
            );
            g.artboard = Some(Artboard {
                rect: IRect::new(20, 30, 200, 100),
                background: Some(Rgba::WHITE),
            });
            let top = d.root().len();
            d.insert_layer(g, None, top)?;
            Ok(())
        })
        .expect("setup");
        doc
    }

    fn composite_signature(doc: &Document) -> Vec<(u64, String, String, usize)> {
        let mut v: Vec<_> = doc
            .layers()
            .map(|l| {
                let tiles = l.raster().map(|r| r.pixels.tile_count()).unwrap_or(0);
                (
                    l.id.0,
                    l.name.clone(),
                    l.kind.type_name().to_string(),
                    tiles,
                )
            })
            .collect();
        v.sort();
        v
    }

    #[test]
    fn roundtrip_preserves_document() {
        for depth in [BitDepth::U8, BitDepth::U16, BitDepth::F32] {
            let doc = sample_doc(depth);
            let bytes = save(&doc, Some(b"\x89PNG fake thumbnail")).expect("save");
            assert_eq!(&bytes[..8], container::MAGIC);
            let loaded = load(&bytes).expect("load");
            let d2 = loaded.document;
            assert!(loaded.warnings.is_empty());
            assert_eq!((d2.width(), d2.height(), d2.depth()), (600, 300, depth));
            assert_eq!(composite_signature(&doc), composite_signature(&d2));
            assert_eq!(doc.root(), d2.root());
            for l in doc.layers() {
                let l2 = d2.layer(l.id).expect("layer");
                assert_eq!(l.blend_mode, l2.blend_mode);
                assert_eq!(l.opacity, l2.opacity);
                assert_eq!(l.mask.is_some(), l2.mask.is_some());
                if let (Some(a), Some(b)) = (l.raster(), l2.raster()) {
                    for (x, y) in [(10, 10), (200, 100), (409, 209), (500, 250)] {
                        assert_eq!(a.pixels.pixel(x, y), b.pixels.pixel(x, y));
                    }
                }
            }
            assert_eq!(
                d2.selection().mask.as_ref().map(|m| m.get(10, 10)),
                Some(200)
            );
            let ch = &d2.channels()[0];
            assert_eq!(
                (ch.name.as_str(), ch.color, ch.opacity),
                ("Sky", [0, 128, 255], 0.25)
            );
            assert_eq!((ch.mask.get(110, 30), ch.mask.get(10, 10)), (255, 0));
            assert_eq!(doc.paths(), d2.paths());
            assert_eq!(doc.comps(), d2.comps());
            assert_eq!(d2.comps().len(), 1);
            assert_eq!(doc.timeline(), d2.timeline());
            for l in doc.layers() {
                let l2 = d2.layer(l.id).expect("layer");
                assert_eq!(l.vector_mask, l2.vector_mask);
                assert_eq!(l.artboard, l2.artboard);
            }
            assert!(d2.layers().any(|l| l.is_artboard()));
            assert!(d2.layers().any(|l| l.vector_mask.is_some()));
            // New channels never reuse a loaded id.
            let mut d3 = load(&bytes).expect("load").document;
            let next = d3
                .transact("n", |d| d.add_channel("N", MaskGrid::new(0)))
                .expect("add");
            assert!(next > ch.id);
            assert!(!d2.is_modified());
            assert_eq!(
                read_thumbnail(&bytes).expect("thumb").as_deref(),
                Some(&b"\x89PNG fake thumbnail"[..])
            );
        }
    }

    #[test]
    fn roundtrip_preserves_the_image_mode() {
        let mut doc = sample_doc(BitDepth::U8);
        let mode = engine_document::ImageMode::Indexed(engine_document::mode::IndexedColors {
            palette: vec![[0, 0, 0], [255, 255, 255]],
            transparency: true,
        });
        doc.transact("mode", |d| d.set_mode(mode.clone()))
            .expect("mode");
        let bytes = save(&doc, None).expect("save");
        let d2 = load(&bytes).expect("load").document;
        assert_eq!(d2.mode(), &mode);
        assert_eq!(composite_signature(&doc), composite_signature(&d2));
    }

    #[test]
    fn shared_tiles_are_stored_once() {
        let doc = sample_doc(BitDepth::U8);
        let bytes = save(&doc, None).expect("save");
        let r = Reader::open(&bytes).expect("open");
        let tiles = r
            .index
            .resources
            .iter()
            .filter(|e| e.kind == "tile")
            .count();
        // Two layers share the same tiles after duplicate_layer.
        let per_layer = doc
            .layers()
            .find_map(|l| l.raster().map(|r| r.pixels.tile_count()))
            .expect("raster");
        assert_eq!(tiles, per_layer);
    }

    #[test]
    fn unknown_layer_kind_becomes_placeholder() {
        let doc = sample_doc(BitDepth::U8);
        let bytes = save(&doc, None).expect("save");
        let r = Reader::open(&bytes).expect("open");
        let mut m = read_manifest(&r).expect("manifest");
        m.layers[0].kind = serde_json::json!({"type": "hologram", "beams": 3});
        // Rebuild a container with the modified manifest.
        let mut w = Writer::new();
        w.add("manifest-placeholder", &[], false);
        let mut remap = std::collections::HashMap::new();
        for e in r.index.resources.iter().filter(|e| e.id != 0) {
            let data = r.read(e.id).expect("read");
            remap.insert(e.id, w.add(&e.kind, &data, true));
        }
        let fix = |t: &mut TileRef| t.res = remap[&t.res];
        for l in m.layers.iter_mut() {
            if let Ok(mut k) = serde_json::from_value::<KindManifest>(l.kind.clone()) {
                if let KindManifest::Raster { pixels } = &mut k {
                    pixels.tiles.iter_mut().for_each(fix);
                }
                l.kind = serde_json::to_value(k).expect("value");
            }
            if let Some(mm) = l.mask.as_mut() {
                mm.grid.tiles.iter_mut().for_each(fix);
            }
        }
        if let Some(s) = m.selection.as_mut() {
            s.tiles.iter_mut().for_each(fix);
        }
        let json = serde_json::to_vec(&m).expect("json");
        let mid = w.add("manifest", &json, true);
        let mut out = w.finish().expect("finish");
        patch_manifest_entry(&mut out, mid).expect("patch");
        let loaded = load(&out).expect("load");
        assert_eq!(loaded.warnings.len(), 1);
        assert!(loaded.warnings[0].contains("hologram"));
    }

    #[test]
    fn roundtrip_preserves_rich_text_layer() {
        use engine_document::layer::{
            OpenTypeFeatures, TextAlign, TextCaps, TextKerning, TextPosition, WarpStyle,
        };
        let mut doc = Document::new("RichType", 400, 300, BitDepth::U8).expect("doc");
        let mut style = TextStyle::new("Roboto", 36.0);
        style.tracking = 40.0;
        style.horizontal_scale = 1.1;
        style.vertical_scale = 0.9;
        style.kerning = TextKerning::None;
        style.caps = TextCaps::Small;
        style.position = TextPosition::Superscript;
        style.underline = true;
        style.strikethrough = true;
        style.align = TextAlign::JustifyCenter;
        style.indent_left = 12.0;
        style.indent_right = 8.0;
        style.indent_first = 16.0;
        style.space_before = 4.0;
        style.space_after = 10.0;
        style.features = OpenTypeFeatures {
            ligatures: false,
            discretionary: true,
            fractions: true,
            stylistic_sets: 0b101,
            ..OpenTypeFeatures::default()
        };
        let mut run_style = style.clone();
        run_style.color = Rgba::new(1.0, 0.2, 0.0, 1.0);
        run_style.bold = true;
        let tp = TextPath {
            path: VectorPath::new(vec![
                PathCmd::MoveTo { x: 10.0, y: 100.0 },
                PathCmd::LineTo { x: 300.0, y: 100.0 },
            ]),
            offset: 15.0,
            flip: true,
        };
        let tw = TextWarp {
            style: WarpStyle::Flag,
            vertical: true,
            bend: 0.4,
            horizontal_distortion: -0.2,
            vertical_distortion: 0.1,
        };
        let tid = doc
            .transact("text", |d| {
                let id = d.alloc_id();
                d.insert_above(
                    Layer::new(
                        id,
                        "Headline",
                        LayerKind::Text(TextContent {
                            style: style.clone(),
                            text: "Hello world".into(),
                            origin: (25.0, 40.0),
                            box_width: Some(240.0),
                            box_height: Some(120.0),
                            runs: vec![TextRun {
                                start: 6,
                                end: 11,
                                style: run_style.clone(),
                            }],
                            path: Some(tp.clone()),
                            warp: Some(tw),
                            cache: RasterContent::new(BitDepth::U8),
                            cache_valid: false,
                            layout: None,
                        }),
                    ),
                    None,
                )?;
                Ok(id)
            })
            .expect("add text");
        let bytes = save(&doc, None).expect("save");
        let r = Reader::open(&bytes).expect("open");
        assert_eq!((r.major, r.minor), (1, 4));
        let loaded = load(&bytes).expect("load");
        assert!(loaded.warnings.is_empty());
        let LayerKind::Text(t2) = &loaded.document.layer(tid).expect("layer").kind else {
            panic!("expected text layer");
        };
        assert_eq!(t2.text, "Hello world");
        assert_eq!(t2.style, style);
        assert_eq!(t2.origin, (25.0, 40.0));
        assert_eq!(t2.box_width, Some(240.0));
        assert_eq!(t2.box_height, Some(120.0));
        assert_eq!(
            t2.runs,
            vec![TextRun {
                start: 6,
                end: 11,
                style: run_style
            }]
        );
        assert_eq!(t2.path, Some(tp));
        assert_eq!(t2.warp, Some(tw));
    }

    #[test]
    fn garbage_is_rejected_without_panic() {
        assert!(load(b"").is_err());
        assert!(load(b"RVLPROJ\0garbage").is_err());
        let doc = sample_doc(BitDepth::U8);
        let bytes = save(&doc, None).expect("save");
        for cut in [64, 100, bytes.len() / 2, bytes.len() - 1] {
            assert!(load(&bytes[..cut]).is_err());
        }
    }
}
