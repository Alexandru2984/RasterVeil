//! Platform-independent engine host: owns documents, caches, fonts and
//! interactive sessions, and executes [`Command`]s. The wasm-bindgen layer
//! in `lib.rs` is a thin wrapper around this type, so everything here is
//! testable natively.

use crate::color::{self, ProfilePolicy};
use crate::commands::{Command, FillSourceSpec, ImageSource};
use crate::info;
use engine_core::error::{EngineError, EngineResult};
use engine_core::geom::{Homography, IRect, Point};
use engine_core::ids::LayerId;
use engine_core::memory::MemoryTracker;
use engine_core::pixel::{BitDepth, Rgba};
use engine_document::dirty::DirtyRegion;
use engine_document::layer::{FillContent, Layer, LayerKind, RasterContent};
use engine_document::{Document, Guide};
use engine_gpu::{FilterJob, GpuRenderer};
use engine_render::{CompositeCache, ViewState};
use engine_text::FontRegistry;
use engine_tools::brush::{SampledTip, Stroke, StrokeAssets, StrokeKind, StrokeParams};
use engine_tools::calc::{self, CalcOptions, SourcePlane};
use engine_tools::fill::{FillSource, Pattern};
use engine_tools::liquify::LiquifySession;
use rustc_hash::FxHashMap;
use serde::Serialize;
use serde_json::{Value, json};
use std::sync::Arc;

enum Session {
    Stroke(Box<Stroke>),
    QuickSelect(Box<engine_tools::refine::QuickSelect>),
    Liquify(LiquifySession),
    Preview {
        label: String,
        /// Layer focus at preview-begin, restored on rollback.
        active: Option<LayerId>,
        selected: Vec<LayerId>,
    },
}

impl Session {
    fn allows(&self, cmd: &Command) -> bool {
        match self {
            Session::Stroke(_) => cmd.is_stroke_session(),
            Session::QuickSelect(_) => cmd.is_quick_select_session(),
            Session::Liquify(_) => cmd.is_liquify_session(),
            Session::Preview { .. } => cmd.is_preview_session(),
        }
    }
}

pub struct DocState {
    pub doc: Document,
    pub cache: CompositeCache,
    session: Option<Session>,
    /// Warnings produced while refreshing derived layers (font fallback…).
    pub derived_warnings: Vec<(LayerId, String)>,
    /// Invalidation not yet applied to the GPU composite cache.
    pub gpu_dirty: DirtyRegion,
    /// The embedded profile's description for document info.
    profile_info: color::ProfileInfoCache,
    /// View ▸ Proof Colors and Gamut Warning.
    pub proof: crate::proof::ProofView,
    /// The view transforms of frames and of thumbnails, with what they
    /// were built for.
    pub(crate) view_luts: crate::proof::LutCache,
}

impl DocState {
    /// Takes the document's dirty region and applies it to every composite
    /// cache. While the GPU renderer is active the CPU cache is simply
    /// dropped (it is only refilled by occasional thumbnails/histograms),
    /// which avoids patching tiles on the CPU during strokes.
    pub fn sync_dirty(&mut self, gpu_active: bool) -> EngineResult<()> {
        let d = self.doc.take_dirty();
        if d.is_empty() {
            return Ok(());
        }
        if gpu_active {
            self.cache.clear();
        } else {
            self.cache.invalidate(&self.doc, &d)?;
        }
        self.gpu_dirty.merge(&d);
        Ok(())
    }
}

/// A command computed on the GPU over several worker turns
/// ([`EngineHost::gpu_command_begin`], [`EngineHost::gpu_command_step`]).
struct GpuCommand {
    doc_id: u32,
    job: FilterJob,
    /// Part of a preview session: the preview transaction stays open.
    preview: bool,
}

#[derive(Default)]
pub struct EngineHost {
    pub(crate) docs: FxHashMap<u32, DocState>,
    next_doc: u32,
    /// Set while the GPU renderer presents the viewport.
    pub gpu_active: bool,
    gpu_command: Option<GpuCommand>,
    pub fonts: FontRegistry,
    patterns: FxHashMap<String, Pattern>,
    brush_tips: FxHashMap<String, Arc<SampledTip>>,
    /// Registered assets, oldest first, with their sizes.
    asset_order: Vec<(AssetKind, String, usize)>,
    /// The CMYK profile of View ▸ Proof Setup, and a separation made with it.
    pub(crate) proof_profile: Option<Arc<crate::proof::Loaded>>,
    pub(crate) separation: crate::proof::SeparationCache,
}

/// Bytes of registered patterns and brush tips kept; past it the oldest
/// are dropped (the app registers them again when it needs them).
const ASSET_BUDGET: usize = 256 << 20;

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AssetKind {
    Pattern,
    BrushTip,
}

/// Registered images a command uses, looked up before it runs.
#[derive(Default)]
struct Resolved {
    fill: Option<FillSource>,
    stroke: StrokeAssets,
    /// Apply Image: source, mask. Calculations: source 1, source 2, mask.
    sources: Vec<Option<SourcePlane>>,
}

#[derive(Serialize)]
pub struct CommandResult {
    pub ok: bool,
    /// Value produced by the command (e.g. a new layer id).
    pub value: Value,
    pub warnings: Vec<String>,
    /// Document rectangle that changed (for overlays); `null` if none.
    pub dirty: Option<IRect>,
}

fn depth_or_default(d: Option<BitDepth>) -> BitDepth {
    d.unwrap_or(BitDepth::U8)
}

fn to_h(m: &[f64; 9]) -> Homography {
    Homography { m: *m }
}

impl EngineHost {
    pub fn new() -> Self {
        Self::default()
    }

    fn insert_doc(&mut self, doc: Document) -> u32 {
        self.next_doc += 1;
        let id = self.next_doc;
        self.docs.insert(
            id,
            DocState {
                doc,
                cache: CompositeCache::default(),
                session: None,
                derived_warnings: Vec::new(),
                gpu_dirty: DirtyRegion::default(),
                profile_info: color::ProfileInfoCache::default(),
                proof: Default::default(),
                view_luts: Default::default(),
            },
        );
        id
    }

    pub fn doc(&self, id: u32) -> EngineResult<&DocState> {
        self.docs.get(&id).ok_or(EngineError::DocumentNotFound(id))
    }

    pub fn doc_mut(&mut self, id: u32) -> EngineResult<&mut DocState> {
        self.docs
            .get_mut(&id)
            .ok_or(EngineError::DocumentNotFound(id))
    }

    pub fn document_ids(&self) -> Vec<u32> {
        let mut v: Vec<u32> = self.docs.keys().copied().collect();
        v.sort();
        v
    }

    /// New document with a background layer (`None` = transparent).
    pub fn create_document(
        &mut self,
        name: &str,
        width: u32,
        height: u32,
        depth: Option<BitDepth>,
        background: Option<Rgba>,
    ) -> EngineResult<u32> {
        let mut doc = Document::new(name, width, height, depth_or_default(depth))?;
        doc.transact("New Document", |d| {
            let id = d.alloc_id();
            let mut rc = RasterContent::new(d.depth());
            let name = if let Some(bg) = background {
                let canvas = d.canvas_rect();
                let mut y = 0;
                while y < canvas.h {
                    let h = 1024.min(canvas.h - y);
                    let mut b = engine_core::buffer::ImageBuf::new(IRect::new(0, y, canvas.w, h))?;
                    b.fill(bg.premultiplied());
                    rc.pixels.write_from(&b, b.rect, (0, 0));
                    y += 1024;
                }
                "Background"
            } else {
                "Layer 1"
            };
            let mut l = Layer::new(id, name, LayerKind::Raster(rc));
            if background.is_some() {
                l.background = true;
                l.locks.position = true;
            }
            d.insert_above(l, None)?;
            d.active_layer = Some(id);
            Ok(())
        })?;
        doc.clear_history();
        doc.mark_saved();
        Ok(self.insert_doc(doc))
    }

    /// Opens a raster image as a new document. An embedded color profile
    /// is applied according to `profiles` (see [`color::manage_opened`]).
    pub fn open_image(
        &mut self,
        bytes: &[u8],
        name: &str,
        profiles: ProfilePolicy,
    ) -> EngineResult<(u32, Vec<String>)> {
        if let Some(imported) = read_layered(bytes, name)? {
            let mut doc = imported.document;
            let mut warnings = imported.warnings;
            doc.metadata.source_format = Some(engine_codecs::sniff(bytes).extension().to_string());
            color::manage_opened(&mut doc, profiles, &mut warnings)?;
            color::drop_gray_profile(&mut doc);
            doc.clear_history();
            doc.mark_saved();
            let id = self.insert_doc(doc);
            self.refresh(id);
            return Ok((id, warnings));
        }
        let img = engine_codecs::decode(bytes, &engine_codecs::DecodeLimits::default())?;
        let depth = img.pixels.depth();
        let mut doc = Document::new(name, img.width, img.height, depth)?;
        doc.metadata.icc_profile = img.icc_profile.clone().map(std::sync::Arc::new);
        doc.metadata.exif = img.exif.clone().map(std::sync::Arc::new);
        doc.metadata.source_format = Some(img.format.extension().to_string());
        let rc = decoded_to_raster(&img)?;
        doc.transact("Open", |d| {
            let id = d.alloc_id();
            let mut l = Layer::new(
                id,
                if img.has_alpha {
                    "Layer 0"
                } else {
                    "Background"
                },
                LayerKind::Raster(rc),
            );
            if !img.has_alpha {
                l.background = true;
                l.locks.position = true;
            }
            d.insert_above(l, None)?;
            d.active_layer = Some(id);
            Ok(())
        })?;
        let mut warnings = img.warnings.clone();
        color::manage_opened(&mut doc, profiles, &mut warnings)?;
        // Gray and palette files open in Grayscale and Indexed Color, as
        // in Photoshop.
        if let Some((palette, transparency)) = img.palette.clone() {
            doc.load_mode(engine_document::ImageMode::Indexed(
                engine_document::mode::IndexedColors {
                    palette,
                    transparency,
                },
            ))?;
        } else if img.gray {
            doc.load_mode(engine_document::ImageMode::Grayscale)?;
        }
        color::drop_gray_profile(&mut doc);
        doc.clear_history();
        doc.mark_saved();
        Ok((self.insert_doc(doc), warnings))
    }

    /// Imports a raster image into an existing document as a new layer
    /// (or a smart object when `smart` is set). Its pixels are converted
    /// into the document's working space: from the embedded profile
    /// (subject to `profiles`), or from sRGB when there is none.
    pub fn import_layer(
        &mut self,
        doc_id: u32,
        bytes: &[u8],
        name: &str,
        smart: bool,
        profiles: ProfilePolicy,
    ) -> EngineResult<(LayerId, Vec<String>)> {
        let img = match read_layered(bytes, name)? {
            Some(imported) => flatten_imported(imported, engine_codecs::sniff(bytes))?,
            None => engine_codecs::decode(bytes, &engine_codecs::DecodeLimits::default())?,
        };
        let st = self.doc_mut(doc_id)?;
        if st.session.is_some() {
            return Err(EngineError::InvalidParameter(
                "finish the current operation first".into(),
            ));
        }
        let mut warnings = img.warnings.clone();
        if img.pixels.depth() != st.doc.depth() {
            warnings.push("The image bit depth was converted to the document's bit depth.".into());
        }
        let conv = color::into_space(
            img.icc_profile.as_deref(),
            profiles,
            || decoded_is_neutral(&img),
            st.doc.color_space,
            &mut warnings,
        )?;
        let rc = decoded_to_raster(&img)?;
        let mut pixels = rc.pixels.converted(st.doc.depth());
        if let Some(conv) = conv {
            engine_document::document::convert_grid(&mut pixels, conv.as_ref())?;
        }
        let id = if smart {
            engine_tools::vector::place_smart_object(
                &mut st.doc,
                name,
                img.width,
                img.height,
                pixels,
            )?
        } else {
            let above = st.doc.active_layer;
            st.doc.transact("Place", |d| {
                let id = d.alloc_id();
                // Center the image on the canvas.
                let ox = (d.width() as i32 - img.width as i32) / 2;
                let oy = (d.height() as i32 - img.height as i32) / 2;
                let l = Layer::new(
                    id,
                    name,
                    LayerKind::Raster(RasterContent {
                        pixels,
                        offset: (ox, oy),
                    }),
                );
                d.insert_above(l, above)?;
                d.active_layer = Some(id);
                Ok(id)
            })?
        };
        self.refresh(doc_id);
        Ok((id, warnings))
    }

    pub fn open_project(&mut self, bytes: &[u8]) -> EngineResult<(u32, Vec<String>)> {
        let loaded = engine_project::load(bytes)?;
        let id = self.insert_doc(loaded.document);
        self.refresh(id);
        Ok((id, loaded.warnings))
    }

    pub fn save_project(&mut self, doc_id: u32) -> EngineResult<Vec<u8>> {
        let thumb = self.thumbnail_png(doc_id, 256).ok();
        let st = self.doc(doc_id)?;
        if st.session.is_some() {
            return Err(EngineError::InvalidParameter(
                "finish the current operation first".into(),
            ));
        }
        engine_project::save(&st.doc, thumb.as_deref())
    }

    pub fn close_document(&mut self, doc_id: u32) -> EngineResult<()> {
        if self
            .gpu_command
            .as_ref()
            .is_some_and(|c| c.doc_id == doc_id)
        {
            self.gpu_command = None;
        }
        self.docs
            .remove(&doc_id)
            .map(|_| ())
            .ok_or(EngineError::DocumentNotFound(doc_id))
    }

    pub fn register_font(&mut self, bytes: Vec<u8>) -> EngineResult<Vec<engine_text::FaceInfo>> {
        let faces = self.fonts.register(bytes)?;
        // Text layers that fell back to another font may now resolve.
        let ids: Vec<u32> = self.docs.keys().copied().collect();
        for id in ids {
            if let Some(st) = self.docs.get_mut(&id) {
                let text_ids: Vec<LayerId> = st
                    .doc
                    .layers()
                    .filter(|l| matches!(l.kind, LayerKind::Text(_)))
                    .map(|l| l.id)
                    .collect();
                for t in text_ids {
                    let _ = st.doc.update_derived(t, |l| {
                        if let LayerKind::Text(tc) = &mut l.kind {
                            tc.cache_valid = false;
                            tc.layout = None;
                        }
                    });
                }
            }
            self.refresh(id);
        }
        Ok(faces)
    }

    fn check_key(key: &str) -> EngineResult<()> {
        if key.is_empty() || key.len() > 256 {
            return Err(EngineError::InvalidParameter("invalid asset key".into()));
        }
        Ok(())
    }

    /// Registers a straight-alpha RGBA8 pattern under `key` (brush
    /// textures, Pattern Stamp, pattern fills).
    pub fn register_pattern(
        &mut self,
        key: &str,
        width: u32,
        height: u32,
        rgba: Vec<u8>,
    ) -> EngineResult<()> {
        Self::check_key(key)?;
        let p = Pattern::new(width, height, rgba)?;
        let bytes = p.data.len();
        self.patterns.insert(key.to_string(), p);
        self.track(AssetKind::Pattern, key, bytes);
        Ok(())
    }

    /// Registers a sampled brush tip (8-bit coverage) under `key`.
    pub fn register_brush_tip(
        &mut self,
        key: &str,
        width: u32,
        height: u32,
        coverage: Vec<u8>,
    ) -> EngineResult<()> {
        Self::check_key(key)?;
        let t = SampledTip::new(width, height, coverage)?;
        let bytes = t.bytes();
        self.brush_tips.insert(key.to_string(), Arc::new(t));
        self.track(AssetKind::BrushTip, key, bytes);
        Ok(())
    }

    pub fn has_asset(&self, kind: AssetKind, key: &str) -> bool {
        match kind {
            AssetKind::Pattern => self.patterns.contains_key(key),
            AssetKind::BrushTip => self.brush_tips.contains_key(key),
        }
    }

    fn track(&mut self, kind: AssetKind, key: &str, bytes: usize) {
        self.asset_order
            .retain(|(k, n, _)| !(*k == kind && n == key));
        self.asset_order.push((kind, key.to_string(), bytes));
        let mut total: usize = self.asset_order.iter().map(|a| a.2).sum();
        while total > ASSET_BUDGET && self.asset_order.len() > 1 {
            let (k, n, b) = self.asset_order.remove(0);
            match k {
                AssetKind::Pattern => {
                    self.patterns.remove(&n);
                }
                AssetKind::BrushTip => {
                    self.brush_tips.remove(&n);
                }
            }
            total -= b;
        }
    }

    fn pattern(&self, key: &str) -> EngineResult<Pattern> {
        self.patterns
            .get(key)
            .cloned()
            .ok_or_else(|| EngineError::InvalidParameter(format!("unknown pattern “{key}”")))
    }

    fn brush_tip(&self, key: &str) -> EngineResult<Arc<SampledTip>> {
        self.brush_tips
            .get(key)
            .cloned()
            .ok_or_else(|| EngineError::InvalidParameter(format!("unknown brush tip “{key}”")))
    }

    fn stroke_assets(&self, p: &StrokeParams) -> EngineResult<StrokeAssets> {
        Ok(StrokeAssets {
            tip: p
                .tip
                .sampled
                .as_deref()
                .map(|k| self.brush_tip(k))
                .transpose()?,
            dual_tip: p
                .dual
                .as_ref()
                .and_then(|d| d.tip.sampled.as_deref())
                .map(|k| self.brush_tip(k))
                .transpose()?,
            texture: p
                .texture
                .as_ref()
                .map(|t| self.pattern(&t.pattern))
                .transpose()?,
            pattern: match &p.kind {
                StrokeKind::PatternStamp { pattern, .. } => Some(self.pattern(pattern)?),
                _ => None,
            },
        })
    }

    /// Resolves an Apply Image or Calculations source against the target
    /// document `doc_id` (sources must have its pixel size).
    fn image_source(&self, doc_id: u32, s: &ImageSource) -> EngineResult<SourcePlane> {
        let target = &self.doc(doc_id)?.doc;
        let source = &self.doc(s.doc.unwrap_or(doc_id))?.doc;
        calc::check_size(source, target)?;
        SourcePlane::resolve(source, &s.spec())
    }

    /// Image ▸ Calculations with Result: New Document. The gray result is
    /// the Background of a new document the size of the sources.
    pub fn calculations_document(
        &mut self,
        doc_id: u32,
        source1: &ImageSource,
        source2: &ImageSource,
        mask: Option<&ImageSource>,
        options: CalcOptions,
    ) -> EngineResult<u32> {
        let a = self.image_source(doc_id, source1)?;
        let b = self.image_source(doc_id, source2)?;
        let m = mask.map(|m| self.image_source(doc_id, m)).transpose()?;
        let base = &self.doc(doc_id)?.doc;
        let (canvas, depth) = (base.canvas_rect(), base.depth());
        let grid = calc::calculate(canvas, &a, &b, m.as_ref(), options)?;
        let mut doc = Document::new("Calculations", canvas.w as u32, canvas.h as u32, depth)?;
        doc.color_space = base.color_space;
        doc.dpi = base.dpi;
        doc.transact("Calculations", |d| {
            let id = d.alloc_id();
            let mut rc = RasterContent::new(d.depth());
            let mut y = 0;
            while y < canvas.h {
                let r = IRect::new(0, y, canvas.w, 1024.min(canvas.h - y));
                let mut m = engine_core::buffer::MaskBuf::new(r, 0.0)?;
                grid.read_into(&mut m, (0, 0));
                let mut b = engine_core::buffer::ImageBuf::new(r)?;
                for (p, v) in b.data.chunks_exact_mut(4).zip(m.data) {
                    p.copy_from_slice(&[v, v, v, 1.0]);
                }
                rc.pixels.write_from(&b, r, (0, 0));
                y += 1024;
            }
            let mut layer = Layer::new(id, "Background", LayerKind::Raster(rc));
            layer.background = true;
            layer.locks.position = true;
            d.insert_above(layer, None)?;
            d.active_layer = Some(id);
            Ok(())
        })?;
        doc.clear_history();
        doc.mark_saved();
        Ok(self.insert_doc(doc))
    }

    fn fill_source(&self, s: &FillSourceSpec) -> EngineResult<FillSource> {
        Ok(match s {
            FillSourceSpec::Color { color } => FillSource::Color(*color),
            FillSourceSpec::Pattern { id, offset } => {
                let mut p = self.pattern(id)?;
                p.offset = *offset;
                FillSource::Pattern(p)
            }
        })
    }

    /// Rebuilds derived layer caches.
    pub fn refresh(&mut self, doc_id: u32) {
        let fonts = &self.fonts;
        if let Some(st) = self.docs.get_mut(&doc_id)
            && !st.doc.stale_layers().is_empty()
        {
            st.derived_warnings = engine_tools::vector::refresh_derived(&mut st.doc, fonts);
        }
    }

    pub fn execute(&mut self, doc_id: u32, cmd: Command) -> EngineResult<CommandResult> {
        let inner = match &cmd {
            Command::PreviewSet {
                command: Some(command),
            } => command.as_ref(),
            c => c,
        };
        // A preview is applied to the document: sources must be read from
        // the state before it, so it is rolled back first.
        if !std::ptr::eq(inner, &cmd)
            && matches!(inner, Command::ApplyImage { .. })
            && let Ok(st) = self.doc_mut(doc_id)
            && matches!(st.session, Some(Session::Preview { .. }))
        {
            preview_restart(st)?;
        }
        let mut resolved = Resolved::default();
        match inner {
            Command::Fill { source, .. } | Command::BucketFill { source, .. } => {
                resolved.fill = Some(self.fill_source(source)?);
            }
            Command::StrokeBegin { params, .. } | Command::StrokePath { params, .. } => {
                resolved.stroke = self.stroke_assets(params)?
            }
            Command::FillPath { fill, .. } => resolved.fill = Some(self.fill_source(fill)?),
            Command::ApplyImage { source, mask, .. } => {
                resolved.sources = vec![
                    Some(self.image_source(doc_id, source)?),
                    mask.as_ref()
                        .map(|m| self.image_source(doc_id, m))
                        .transpose()?,
                ];
            }
            Command::Calculations {
                source1,
                source2,
                mask,
                ..
            } => {
                resolved.sources = vec![
                    Some(self.image_source(doc_id, source1)?),
                    Some(self.image_source(doc_id, source2)?),
                    mask.as_ref()
                        .map(|m| self.image_source(doc_id, m))
                        .transpose()?,
                ];
            }
            _ => {}
        }
        self.check_session(doc_id, &cmd)?;
        let fonts = &self.fonts;
        let st = self
            .docs
            .get_mut(&doc_id)
            .ok_or(EngineError::DocumentNotFound(doc_id))?;
        let mut warnings = Vec::new();
        let value = run(st, cmd, resolved, fonts, &mut warnings);
        self.finish_command(doc_id, value, warnings)
    }

    /// Rejects commands that conflict with the document's open session or
    /// with a GPU command in progress.
    fn check_session(&self, doc_id: u32, cmd: &Command) -> EngineResult<()> {
        let st = self.doc(doc_id)?;
        if self
            .gpu_command
            .as_ref()
            .is_some_and(|c| c.doc_id == doc_id)
        {
            return Err(EngineError::InvalidParameter(
                "finish the current operation first".into(),
            ));
        }
        match &st.session {
            Some(s) if !s.allows(cmd) => Err(EngineError::InvalidParameter(
                "finish the current operation first".into(),
            )),
            None if cmd.is_stroke_session()
                || cmd.is_quick_select_session()
                || cmd.is_liquify_session()
                || cmd.is_preview_session() =>
            {
                Err(EngineError::Noop("no operation in progress"))
            }
            _ => Ok(()),
        }
    }

    /// Common completion of a command: repairs the layer focus, refreshes
    /// derived layers and reports the changed region.
    fn finish_command(
        &mut self,
        doc_id: u32,
        value: EngineResult<Value>,
        mut warnings: Vec<String>,
    ) -> EngineResult<CommandResult> {
        let st = self.doc_mut(doc_id)?;
        // Undo/redo and rollbacks can remove the focused layer.
        if st
            .doc
            .active_layer
            .is_some_and(|a| st.doc.layer(a).is_none())
        {
            st.doc.active_layer = st.doc.root().last().copied();
        }
        let doc = &st.doc;
        let selected: Vec<LayerId> = doc
            .selected_layers
            .iter()
            .copied()
            .filter(|s| doc.layer(*s).is_some())
            .collect();
        st.doc.selected_layers = selected;
        let value = value?;
        let canvas = st.doc.canvas_rect();
        let pd = st.doc.peek_dirty();
        let dirty = if pd.is_empty() {
            None
        } else {
            Some(pd.bounds(canvas))
        };
        self.refresh(doc_id);
        if let Some(st) = self.docs.get(&doc_id) {
            warnings.extend(st.derived_warnings.iter().map(|(_, w)| w.clone()));
        }
        warnings.sort();
        warnings.dedup();
        Ok(CommandResult {
            ok: true,
            value,
            warnings,
            dirty,
        })
    }

    /// Starts `cmd` as a GPU command when it has a GPU path: a filter on
    /// layer pixels, applied or previewed. Returns `false` when the command
    /// must go through [`EngineHost::execute`] instead. Session rules,
    /// validation errors and the resulting history are those of `execute`.
    pub fn gpu_command_begin(&mut self, doc_id: u32, cmd: &Command) -> EngineResult<bool> {
        let (inner, preview) = match cmd {
            Command::PreviewSet {
                command: Some(c), ..
            } => (c.as_ref(), true),
            c => (c, false),
        };
        let Command::ApplyFilter { id, target, filter } = inner else {
            return Ok(false);
        };
        if !FilterJob::eligible(*target, filter) {
            return Ok(false);
        }
        if self.gpu_command.is_some() {
            return Err(EngineError::InvalidParameter(
                "finish the current operation first".into(),
            ));
        }
        self.check_session(doc_id, cmd)?;
        let st = self.doc_mut(doc_id)?;
        let job = if preview {
            preview_restart(st)?;
            match FilterJob::new(&st.doc, *id, *target, filter) {
                Ok(Some(job)) => job,
                Ok(None) => {
                    return Err(EngineError::InvalidParameter(
                        "this filter has no GPU path".into(),
                    ));
                }
                Err(e) => {
                    preview_restart(st)?;
                    return Err(e);
                }
            }
        } else {
            let job = FilterJob::new(&st.doc, *id, *target, filter)?.ok_or_else(|| {
                EngineError::InvalidParameter("this filter has no GPU path".into())
            })?;
            st.doc.begin(filter.name());
            job
        };
        self.gpu_command = Some(GpuCommand {
            doc_id,
            job,
            preview,
        });
        Ok(true)
    }

    /// Advances the GPU command: `None` while it runs, its result once
    /// finished. Chunks the GPU cannot take (or all remaining chunks after
    /// a GPU failure, or without `gpu`) are computed on the CPU.
    pub fn gpu_command_step(
        &mut self,
        gpu: Option<&mut GpuRenderer>,
    ) -> EngineResult<Option<CommandResult>> {
        let Some(mut c) = self.gpu_command.take() else {
            return Err(EngineError::Noop("no operation in progress"));
        };
        let st = self.doc_mut(c.doc_id)?;
        match c.job.step(gpu, &mut st.doc) {
            Ok(false) => {
                self.gpu_command = Some(c);
                Ok(None)
            }
            Ok(true) => {
                if !c.preview {
                    st.doc.commit();
                }
                let value = serde_json::to_value(c.job.region())
                    .map_err(|e| EngineError::InvalidParameter(e.to_string()));
                self.finish_command(c.doc_id, value, Vec::new()).map(Some)
            }
            Err(e) => {
                if c.preview {
                    preview_restart(st)?;
                } else {
                    st.doc.rollback();
                }
                self.finish_command(c.doc_id, Err(e), Vec::new()).map(Some)
            }
        }
    }

    /// The GPU renderer went away: a command in progress continues on the
    /// CPU (its submitted GPU work belongs to the old device).
    pub fn gpu_detached(&mut self) {
        if let Some(c) = &mut self.gpu_command {
            c.job.abandon_gpu();
        }
    }

    /// Whether a GPU command is running (`gpu_command_step` must be called).
    pub fn gpu_command_pending(&self) -> bool {
        self.gpu_command.is_some()
    }

    /// Renders the view into `out` (RGBA8, `view.width × view.height`).
    pub fn render(
        &mut self,
        doc_id: u32,
        view: &ViewState,
        out: &mut [u8],
    ) -> EngineResult<RenderStats> {
        let gpu = self.gpu_active;
        let profile = self.proof_profile.clone();
        let st = self.doc_mut(doc_id)?;
        st.sync_dirty(gpu)?;
        let lut = crate::proof::view_lut(profile.as_deref(), st, false)?;
        st.cache.begin_frame();
        let before = st.cache.tiles_composited;
        engine_render::render_view_with(&st.doc, &mut st.cache, view, lut.as_deref(), out)?;
        Ok(RenderStats {
            tiles_composited: st.cache.tiles_composited - before,
            cache_tiles: st.cache.tile_count() as u64,
        })
    }

    /// Prepares a GPU frame: applies pending invalidation and returns the
    /// document with the region the GPU cache must drop.
    /// The view transform of a document's frames (`thumbnail`: of its
    /// thumbnails, which show Duotone inks but no proof).
    pub fn view_lut(
        &mut self,
        doc_id: u32,
        thumbnail: bool,
    ) -> EngineResult<Option<Arc<engine_render::display::ViewLut>>> {
        let profile = if thumbnail {
            None
        } else {
            self.proof_profile.clone()
        };
        let st = self.doc_mut(doc_id)?;
        crate::proof::view_lut(profile.as_deref(), st, thumbnail)
    }

    pub fn gpu_frame(&mut self, doc_id: u32) -> EngineResult<(&Document, DirtyRegion)> {
        let gpu = self.gpu_active;
        let st = self.doc_mut(doc_id)?;
        st.sync_dirty(gpu)?;
        let dirty = std::mem::take(&mut st.gpu_dirty);
        Ok((&st.doc, dirty))
    }

    /// Called when the GPU renderer starts with an empty cache.
    pub fn reset_gpu_dirty(&mut self) {
        for st in self.docs.values_mut() {
            st.gpu_dirty = DirtyRegion::default();
            st.cache.clear();
        }
    }

    pub fn info(&self, doc_id: u32) -> EngineResult<Value> {
        let st = self.doc(doc_id)?;
        let session = match &st.session {
            Some(Session::Stroke(_)) => "stroke",
            Some(Session::QuickSelect(_)) => "quick-select",
            Some(Session::Liquify(_)) => "liquify",
            Some(Session::Preview { .. }) => "preview",
            None => "none",
        };
        let mut v = info::document_info(&st.doc);
        v["iccProfile"] = st.profile_info.info(&st.doc);
        v["session"] = json!(session);
        v["id"] = json!(doc_id);
        v["memory"] = serde_json::to_value(MemoryTracker::stats()).unwrap_or(Value::Null);
        v["derivedWarnings"] = json!(
            st.derived_warnings
                .iter()
                .map(|(id, w)| json!({"layer": id, "message": w}))
                .collect::<Vec<_>>()
        );
        Ok(v)
    }

    pub fn layer_thumbnail(
        &self,
        doc_id: u32,
        layer: LayerId,
        size: u32,
        mask: bool,
    ) -> EngineResult<(u32, u32, Vec<u8>)> {
        let st = self.doc(doc_id)?;
        let l = st
            .doc
            .layer(layer)
            .ok_or(EngineError::LayerNotFound(layer.0))?;
        let size = size.clamp(8, 512);
        if mask {
            engine_render::thumbs::mask_thumbnail(&st.doc, l, size)
                .ok_or(EngineError::Noop("no mask"))
        } else {
            engine_render::thumbs::layer_thumbnail(&st.doc, l, size)
        }
    }

    /// PNG thumbnail of the composite.
    pub fn thumbnail_png(&mut self, doc_id: u32, size: u32) -> EngineResult<Vec<u8>> {
        let gpu = self.gpu_active;
        let view = self.thumbnail_view(doc_id, size)?;
        let st = self.doc_mut(doc_id)?;
        let mut out = vec![0u8; (view.width * view.height * 4) as usize];
        st.sync_dirty(gpu)?;
        let lut = crate::proof::view_lut(None, st, true)?;
        st.cache.begin_frame();
        engine_render::render_view_with(&st.doc, &mut st.cache, &view, lut.as_deref(), &mut out)?;
        encode_thumbnail(view.width, view.height, out)
    }

    /// The view `thumbnail_png` renders (the composite fitted in `size`).
    pub fn thumbnail_view(&self, doc_id: u32, size: u32) -> EngineResult<ViewState> {
        let st = self.doc(doc_id)?;
        let (w, h) =
            engine_render::thumbs::fit(st.doc.width(), st.doc.height(), size.clamp(16, 1024));
        Ok(ViewState::fit(st.doc.width(), st.doc.height(), w, h))
    }

    pub fn histogram(&mut self, doc_id: u32) -> EngineResult<engine_render::analysis::Histogram> {
        let gpu = self.gpu_active;
        let st = self.doc_mut(doc_id)?;
        st.sync_dirty(gpu)?;
        engine_render::analysis::composite_histogram(&st.doc, &mut st.cache)
    }

    pub fn sample_color(
        &self,
        doc_id: u32,
        x: i32,
        y: i32,
        radius: i32,
        merged: bool,
        layer: Option<LayerId>,
    ) -> EngineResult<[f32; 4]> {
        let st = self.doc(doc_id)?;
        engine_render::analysis::sample_color(&st.doc, x, y, radius, merged, layer)
    }

    /// The Levels that Auto Tone, Auto Contrast or Auto Color would apply.
    pub fn auto_levels(
        &self,
        doc_id: u32,
        id: LayerId,
        target: engine_tools::region::Target,
        options: &engine_filters::tonal::AutoOptions,
    ) -> EngineResult<engine_filters::Adjustment> {
        engine_tools::tonal::auto_levels(&self.doc(doc_id)?.doc, id, target, options)
    }

    /// The merged image inside the selection's bounds (the whole canvas
    /// without a selection) as straight RGBA8, with pixels outside the
    /// selection transparent: the source of Define Brush Preset and Define
    /// Pattern. At most `max_side` pixels on a side.
    pub fn selection_pixels(&self, doc_id: u32, max_side: u32) -> EngineResult<(IRect, Vec<u8>)> {
        let doc = &self.doc(doc_id)?.doc;
        let canvas = doc.canvas_rect();
        let sel = doc.selection();
        let rect = if sel.is_active() {
            sel.bounds(canvas).intersect(&canvas)
        } else {
            canvas
        };
        if rect.is_empty() {
            return Err(EngineError::Noop("the selection is empty"));
        }
        if rect.w as u32 > max_side || rect.h as u32 > max_side {
            return Err(EngineError::InvalidParameter(format!(
                "the area is {}×{} pixels; at most {max_side} pixels on a side can be used",
                rect.w, rect.h
            )));
        }
        let img = engine_render::composite_region(
            doc,
            rect,
            &engine_render::CompositeOptions::default(),
        )?;
        let mask = engine_tools::region::selection_values(sel, rect)?;
        let mut out = Vec::with_capacity(img.data.len());
        for (i, p) in img.data.chunks_exact(4).enumerate() {
            let a = p[3] * mask.as_ref().map_or(1.0, |m| m[i]);
            if p[3] <= 0.0 || a <= 0.0 {
                out.extend_from_slice(&[0, 0, 0, 0]);
                continue;
            }
            let to8 = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
            out.extend_from_slice(&[to8(p[0] / p[3]), to8(p[1] / p[3]), to8(p[2] / p[3]), to8(a)]);
        }
        Ok((rect, out))
    }

    /// Lab statistics of a layer, or of the merged image, for Match Color.
    pub fn color_stats(
        &self,
        doc_id: u32,
        layer: Option<LayerId>,
        use_selection: bool,
    ) -> EngineResult<engine_filters::tonal::ColorStats> {
        engine_tools::tonal::color_stats(&self.doc(doc_id)?.doc, layer, use_selection)
    }

    pub fn selection_outline(&self, doc_id: u32, region: IRect) -> EngineResult<Option<Vec<i32>>> {
        let st = self.doc(doc_id)?;
        let Some(m) = &st.doc.selection().mask else {
            return Ok(Some(Vec::new()));
        };
        Ok(
            engine_selection::outline::outline(m, region.intersect(&st.doc.canvas_rect()), 200_000)
                .map(|s| s.into_iter().flatten().collect()),
        )
    }

    /// Coverage (0–255) of the selection (`channel` = None) or of an alpha
    /// channel over document `rect`, sampled at `width` × `height` (nearest
    /// pixel): the data the editor draws as the Quick Mask and channel
    /// overlays and as channel thumbnails.
    pub fn mask_image(
        &self,
        doc_id: u32,
        channel: Option<u32>,
        rect: IRect,
        width: u32,
        height: u32,
    ) -> EngineResult<Vec<u8>> {
        let doc = &self.doc(doc_id)?.doc;
        if rect.is_empty()
            || width == 0
            || height == 0
            || width > rect.w as u32
            || height > rect.h as u32
            || width as u64 * height as u64 > 16 << 20
        {
            return Err(EngineError::InvalidParameter(
                "invalid mask image size".into(),
            ));
        }
        let grid = match channel {
            None => match &doc.selection().mask {
                Some(m) => m,
                None => return Ok(vec![255; (width * height) as usize]),
            },
            Some(id) => {
                &doc.channel(id)
                    .ok_or_else(|| {
                        EngineError::InvalidParameter(format!("alpha channel {id} not found"))
                    })?
                    .mask
            }
        };
        let (w, h) = (width as usize, height as usize);
        let xs: Vec<usize> = (0..w)
            .map(|i| ((i as f64 + 0.5) * rect.w as f64 / w as f64) as usize)
            .collect();
        let mut row = engine_core::buffer::MaskBuf::new(IRect::new(rect.x, 0, rect.w, 1), 0.0)?;
        let mut out = Vec::with_capacity(w * h);
        for j in 0..h {
            let y = rect.y + ((j as f64 + 0.5) * rect.h as f64 / h as f64) as i32;
            row.rect.y = y;
            grid.read_into(&mut row, (0, 0));
            out.extend(
                xs.iter()
                    .map(|&x| engine_core::pixel::f32_to_u8(row.data[x])),
            );
        }
        Ok(out)
    }

    /// Exports the flattened composite (or `layers` only, or `region`).
    pub fn export(
        &mut self,
        doc_id: u32,
        opts: &ExportOptions,
    ) -> EngineResult<engine_codecs::Encoded> {
        if let Some(intent) = opts.cmyk {
            return crate::proof::export_cmyk(self, doc_id, opts, intent);
        }
        let st = self.doc_mut(doc_id)?;
        if opts.animated && opts.encode.format == engine_codecs::Format::Gif {
            return export_animated_gif(&st.doc, opts);
        }
        if let Some(layered) = layered_format(opts.encode.format) {
            if opts.region.is_some()
                || opts.layers.as_ref().is_some_and(|l| !l.is_empty())
                || opts.scale.is_some_and(|s| (s - 1.0).abs() > 1e-6)
            {
                return Err(EngineError::InvalidParameter(
                    "layered formats export the whole document at full size".into(),
                ));
            }
            let mut out = match layered {
                Layered::Psd => engine_interchange::psd::write(&st.doc)?,
                Layered::Ora => engine_interchange::ora::write(&st.doc)?,
            };
            if matches!(layered, Layered::Ora) && !st.doc.channels().is_empty() {
                out.warnings.push(CHANNELS_NOT_SAVED.into());
            }
            return Ok(engine_codecs::Encoded {
                bytes: out.bytes,
                mime: opts.encode.format.mime(),
                warnings: out.warnings,
            });
        }
        let (mut buf, w, h) = export_pixels(&st.doc, opts)?;
        // Duotones are written as the colors their inks print; Grayscale
        // and Indexed Color as gray and palette files where the format can.
        let space = st.doc.color_space;
        let mut layout = match st.doc.mode() {
            engine_document::ImageMode::Duotone(d) => {
                for p in buf.data.chunks_exact_mut(4) {
                    let c = d.render(p[0]);
                    p[..3].copy_from_slice(&c);
                }
                engine_codecs::Layout::Rgba
            }
            engine_document::ImageMode::Grayscale => engine_codecs::Layout::Gray,
            engine_document::ImageMode::Indexed(t) => engine_codecs::Layout::Indexed {
                palette: t.palette.clone(),
                transparency: t.transparency,
            },
            engine_document::ImageMode::Rgb
            | engine_document::ImageMode::Lab
            | engine_document::ImageMode::Cmyk(_) => engine_codecs::Layout::Rgba,
        };
        if opts.convert_to_srgb
            && let Some(conv) = color::document_converter(&st.doc, engine_color::ColorSpace::Srgb)?
        {
            conv.convert_straight(&mut buf.data)
                .map_err(|e| EngineError::Encode(e.to_string()))?;
            // The color table is converted with the pixels.
            if let engine_codecs::Layout::Indexed { palette, .. } = &mut layout {
                let mut px: Vec<f32> = palette
                    .iter()
                    .flat_map(|c| {
                        [
                            c[0] as f32 / 255.0,
                            c[1] as f32 / 255.0,
                            c[2] as f32 / 255.0,
                            1.0,
                        ]
                    })
                    .collect();
                conv.convert_straight(&mut px)
                    .map_err(|e| EngineError::Encode(e.to_string()))?;
                for (c, p) in palette.iter_mut().zip(px.chunks_exact(4)) {
                    *c = [0, 1, 2].map(|i| engine_core::pixel::f32_to_u8(p[i]));
                }
            }
        }
        let pixels = match st.doc.depth() {
            BitDepth::U8 => engine_codecs::Pixels::U8(
                buf.data
                    .iter()
                    .map(|v| engine_core::pixel::f32_to_u8(*v))
                    .collect(),
            ),
            BitDepth::U16 => engine_codecs::Pixels::U16(
                buf.data
                    .iter()
                    .map(|v| engine_core::pixel::f32_to_u16(*v))
                    .collect(),
            ),
            BitDepth::F32 => engine_codecs::Pixels::F32(buf.data.clone()),
        };
        let icc = if !opts.encode.embed_icc {
            None
        } else if layout == engine_codecs::Layout::Gray {
            let (space, rgb) = if opts.convert_to_srgb {
                (engine_color::ColorSpace::Srgb, None)
            } else {
                (
                    space,
                    st.doc.metadata.icc_profile.as_deref().map(|v| v.as_slice()),
                )
            };
            Some(
                engine_color::icc::gray_profile_bytes(space, rgb)
                    .map_err(|e| EngineError::Encode(e.to_string()))?,
            )
        } else {
            Some(color::export_profile(&st.doc, opts.convert_to_srgb)?)
        };
        let mut out =
            engine_codecs::encode_with(w, h, &pixels, icc.as_deref(), &opts.encode, &layout)?;
        if !st.doc.channels().is_empty() {
            out.warnings.push(CHANNELS_NOT_SAVED.into());
        }
        Ok(out)
    }
}

/// The exported area of the composite (`opts.region`, `opts.layers`),
/// resampled by `opts.scale`, as straight RGBA in the document's space.
pub(crate) fn export_pixels(
    doc: &Document,
    opts: &ExportOptions,
) -> EngineResult<(engine_core::buffer::ImageBuf, u32, u32)> {
    let canvas = doc.canvas_rect();
    let region = opts.region.map(|r| r.intersect(&canvas)).unwrap_or(canvas);
    if region.is_empty() {
        return Err(EngineError::InvalidParameter("export area is empty".into()));
    }
    let filter_ids;
    let copts = match &opts.layers {
        Some(ids) if !ids.is_empty() => {
            filter_ids = ids.clone();
            engine_render::CompositeOptions {
                filter: engine_render::LayerFilter::Only(&filter_ids),
                effects: true,
            }
        }
        _ => engine_render::CompositeOptions::default(),
    };
    let mut buf = engine_render::composite_region(doc, region, &copts)?;
    let (mut w, mut h) = (region.w as u32, region.h as u32);
    if let Some(scale) = opts.scale
        && (scale - 1.0).abs() > 1e-6
    {
        if !(scale.is_finite() && (0.01..=8.0).contains(&scale)) {
            return Err(EngineError::InvalidParameter(
                "export scale out of range".into(),
            ));
        }
        w = ((w as f64 * scale).round() as u32).max(1);
        h = ((h as f64 * scale).round() as u32).max(1);
        buf = engine_filters::resample::resize(
            &buf,
            w,
            h,
            engine_filters::resample::Filter::Lanczos3,
        )?;
    }
    buf.unpremultiply();
    Ok((buf, w, h))
}

pub(crate) const CHANNELS_NOT_SAVED: &str =
    "Alpha channels are not saved in this format; save a project or PSD to keep them.";

#[derive(Serialize)]
pub struct RenderStats {
    pub tiles_composited: u64,
    pub cache_tiles: u64,
}

#[derive(Clone, Debug, serde::Deserialize)]
pub struct ExportOptions {
    #[serde(flatten)]
    pub encode: engine_codecs::EncodeOptions,
    #[serde(default)]
    pub region: Option<IRect>,
    #[serde(default)]
    pub layers: Option<Vec<LayerId>>,
    #[serde(default)]
    pub scale: Option<f64>,
    /// Convert the pixels to sRGB (from the working space, or from a kept
    /// profile); the embedded profile is then sRGB's.
    #[serde(default)]
    pub convert_to_srgb: bool,
    /// Write CMYK separations made with the Proof Setup profile and this
    /// intent (TIFF and PSD).
    #[serde(default)]
    pub cmyk: Option<engine_color::cmyk::ProofIntent>,
    /// Export all timeline frames as an animated GIF when format is `gif`.
    #[serde(default)]
    pub animated: bool,
}

fn export_animated_gif(
    doc: &Document,
    opts: &ExportOptions,
) -> EngineResult<engine_codecs::Encoded> {
    let mut scratch = doc.clone_snapshot();
    let mut tl = scratch.timeline().clone();
    if tl.frames.is_empty() {
        return Err(EngineError::InvalidParameter(
            "the document has no animation frames to export".into(),
        ));
    }
    engine_tools::timeline::sync_active(&scratch, &mut tl);
    let conv = if opts.convert_to_srgb {
        color::document_converter(&scratch, engine_color::ColorSpace::Srgb)?
    } else {
        None
    };
    let mut frames_out: Vec<(Vec<u8>, u32)> = Vec::with_capacity(tl.frames.len());
    let mut out_dims: Option<(u32, u32)> = None;
    for frame in &tl.frames {
        scratch.transact("Export Frame", |d| {
            engine_tools::timeline::apply_layers_in_tx(d, &frame.layers)
        })?;
        let (mut buf, w, h) = export_pixels(&scratch, opts)?;
        if let engine_document::ImageMode::Duotone(d) = scratch.mode() {
            for p in buf.data.chunks_exact_mut(4) {
                let c = d.render(p[0]);
                p[..3].copy_from_slice(&c);
            }
        }
        if let Some(c) = &conv {
            c.convert_straight(&mut buf.data)
                .map_err(|e| EngineError::Encode(e.to_string()))?;
        }
        let rgba: Vec<u8> = buf
            .data
            .iter()
            .map(|v| engine_core::pixel::f32_to_u8(*v))
            .collect();
        out_dims = Some((w, h));
        frames_out.push((rgba, frame.delay_ms));
    }
    let (w, h) = out_dims.ok_or_else(|| EngineError::Encode("no animation frames".into()))?;
    let bytes = engine_codecs::encode_animated_gif(w, h, &frames_out, tl.loop_count)?;
    Ok(engine_codecs::Encoded {
        bytes,
        mime: engine_codecs::Format::Gif.mime(),
        warnings: vec!["Animated GIF frames are quantized to 256 colors per frame.".into()],
    })
}

enum Layered {
    Psd,
    Ora,
}

fn layered_format(f: engine_codecs::Format) -> Option<Layered> {
    match f {
        engine_codecs::Format::Psd => Some(Layered::Psd),
        engine_codecs::Format::Ora => Some(Layered::Ora),
        _ => None,
    }
}

/// Reads PSD/PSB and OpenRaster files; `None` for other formats.
fn read_layered(bytes: &[u8], name: &str) -> EngineResult<Option<engine_interchange::Imported>> {
    let limits = engine_interchange::Limits::default();
    Ok(match layered_format(engine_codecs::sniff(bytes)) {
        Some(Layered::Psd) => Some(engine_interchange::psd::read(bytes, name, &limits)?),
        Some(Layered::Ora) => Some(engine_interchange::ora::read(bytes, name, &limits)?),
        None => None,
    })
}

/// Whether a decoded image is gray (R = G = B everywhere).
fn decoded_is_neutral(img: &engine_codecs::DecodedImage) -> bool {
    match &img.pixels {
        engine_codecs::Pixels::U8(v) => v.chunks_exact(4).all(|p| p[0] == p[1] && p[1] == p[2]),
        engine_codecs::Pixels::U16(v) => v.chunks_exact(4).all(|p| p[0] == p[1] && p[1] == p[2]),
        engine_codecs::Pixels::F32(v) => v.chunks_exact(4).all(|p| p[0] == p[1] && p[1] == p[2]),
    }
}

/// Flattens an imported layered document into a single image (for Place).
fn flatten_imported(
    imported: engine_interchange::Imported,
    format: engine_codecs::Format,
) -> EngineResult<engine_codecs::DecodedImage> {
    let doc = imported.document;
    let mut buf = engine_render::composite_region(
        &doc,
        doc.canvas_rect(),
        &engine_render::CompositeOptions::default(),
    )?;
    buf.unpremultiply();
    let pixels = match doc.depth() {
        BitDepth::U8 => engine_codecs::Pixels::U8(
            buf.data
                .iter()
                .map(|v| engine_core::pixel::f32_to_u8(*v))
                .collect(),
        ),
        BitDepth::U16 => engine_codecs::Pixels::U16(
            buf.data
                .iter()
                .map(|v| engine_core::pixel::f32_to_u16(*v))
                .collect(),
        ),
        BitDepth::F32 => engine_codecs::Pixels::F32(buf.data.clone()),
    };
    let mut warnings = imported.warnings;
    warnings.push("The layered file was flattened into one layer.".into());
    Ok(engine_codecs::DecodedImage {
        width: doc.width(),
        height: doc.height(),
        pixels,
        format,
        icc_profile: doc.metadata.icc_profile.as_deref().cloned(),
        exif: None,
        orientation: 1,
        has_alpha: true,
        gray: false,
        palette: None,
        warnings,
    })
}

fn decoded_to_raster(img: &engine_codecs::DecodedImage) -> EngineResult<RasterContent> {
    let depth = img.pixels.depth();
    let mut rc = RasterContent::new(depth);
    let (w, h) = (img.width as i32, img.height as i32);
    let mut y = 0;
    while y < h {
        let rows = 256.min(h - y);
        let rect = IRect::new(0, y, w, rows);
        let mut b = engine_core::buffer::ImageBuf::new(rect)?;
        for (i, px) in b.data.chunks_exact_mut(4).enumerate() {
            let p = img.pixels.get((y as usize) * w as usize + i);
            let a = p[3].clamp(0.0, 1.0);
            px.copy_from_slice(&[p[0] * a, p[1] * a, p[2] * a, a]);
        }
        rc.pixels.write_from(&b, rect, (0, 0));
        y += rows;
    }
    Ok(rc)
}

fn check_unit(v: Option<f32>, what: &str) -> EngineResult<()> {
    match v {
        Some(x) if !(x.is_finite() && (0.0..=1.0).contains(&x)) => Err(
            EngineError::InvalidParameter(format!("{what} must be within 0–1")),
        ),
        _ => Ok(()),
    }
}

fn run(
    st: &mut DocState,
    cmd: Command,
    resolved: Resolved,
    fonts: &FontRegistry,
    warnings: &mut Vec<String>,
) -> EngineResult<Value> {
    use engine_tools::*;
    let doc = &mut st.doc;
    let v = match cmd {
        Command::Undo => json!(doc.undo()),
        Command::Redo => json!(doc.redo()),
        Command::JumpHistory { index } => {
            doc.jump_to(index);
            Value::Null
        }
        Command::ClearHistory => {
            doc.clear_history();
            Value::Null
        }
        Command::MarkSaved => {
            doc.mark_saved();
            Value::Null
        }
        Command::RenameDocument { name } => {
            if name.trim().is_empty() || name.len() > 255 {
                return Err(EngineError::InvalidParameter("invalid name".into()));
            }
            doc.name = name;
            Value::Null
        }
        Command::SetDpi { dpi } => {
            doc.transact("Resolution", |d| d.set_dpi(dpi))?;
            Value::Null
        }
        Command::ConvertMode { mode } => {
            if matches!(mode, mode::ModeTarget::Indexed(_)) && doc.depth() != BitDepth::U8 {
                warnings.push("Indexed Color images are 8 bits per channel; the image was converted to 8 bits.".into());
            }
            if matches!(mode, mode::ModeTarget::Indexed(_)) && doc.root().len() > 1 {
                warnings
                    .push("The layers were flattened: Indexed Color images have one layer.".into());
            }
            mode::convert_mode(doc, &mode)?;
            Value::Null
        }
        Command::SetColorTable { palette } => {
            mode::set_color_table(doc, palette)?;
            Value::Null
        }
        Command::SetDepth { depth } => {
            if matches!(doc.mode(), engine_document::ImageMode::Indexed(_)) && depth != BitDepth::U8
            {
                return Err(EngineError::InvalidParameter(
                    "Indexed Color images are 8 bits per channel; convert to RGB Color first"
                        .into(),
                ));
            }
            let rank = |d: BitDepth| match d {
                BitDepth::U8 => 0,
                BitDepth::U16 => 1,
                BitDepth::F32 => 2,
            };
            if rank(depth) < rank(doc.depth()) {
                warnings.push("Reducing bit depth discards precision.".into());
            }
            doc.transact("Bit Depth", |d| d.set_depth(depth))?;
            Value::Null
        }
        Command::SetColorSpace { space, convert } => {
            if convert && matches!(doc.mode(), engine_document::ImageMode::Indexed(_)) {
                return Err(EngineError::InvalidParameter(
                    "convert Indexed Color images to RGB Color before converting their color space"
                        .into(),
                ));
            }
            if convert {
                // From the embedded profile when it is kept unapplied.
                if let Some(conv) = color::document_converter(doc, space)? {
                    if doc.depth() == BitDepth::U8 {
                        warnings.push("Converting 8-bit pixels between color spaces rounds values; use 16 bits per channel to limit banding.".into());
                    }
                    doc.transact("Convert Color Space", |d| {
                        d.convert_with(conv.as_ref(), space)
                    })?;
                }
            } else if space != doc.color_space || doc.metadata.icc_profile.is_some() {
                if doc.metadata.icc_profile.is_some() {
                    warnings.push("The embedded color profile was removed; it no longer describes the pixels.".into());
                }
                doc.transact("Assign Color Space", |d| d.assign_color_space(space))?;
            }
            Value::Null
        }
        Command::AddGuide {
            horizontal,
            position,
        } => {
            if !position.is_finite() || doc.guides.len() >= 1000 {
                return Err(EngineError::InvalidParameter("invalid guide".into()));
            }
            doc.guides.push(Guide {
                horizontal,
                position,
            });
            Value::Null
        }
        Command::RemoveGuide { index } => {
            if index < doc.guides.len() {
                doc.guides.remove(index);
            }
            Value::Null
        }
        Command::ClearGuides => {
            doc.guides.clear();
            Value::Null
        }
        Command::NewLayer { name, above } => {
            let above = above.or(doc.active_layer);
            let n = name.unwrap_or_else(|| next_layer_name(doc, "Layer"));
            let id = doc.transact("New Layer", |d| {
                let id = d.new_raster_layer(&n, above)?;
                d.active_layer = Some(id);
                Ok(id)
            })?;
            json!(id)
        }
        Command::NewGroup { name, above } => {
            let above = above.or(doc.active_layer);
            let n = name.unwrap_or_else(|| next_layer_name(doc, "Group"));
            let id = doc.transact("New Group", |d| {
                let id = d.alloc_id();
                d.insert_above(
                    Layer::new(
                        id,
                        n,
                        LayerKind::Group {
                            children: Vec::new(),
                            pass_through: true,
                            expanded: true,
                        },
                    ),
                    above,
                )?;
                d.active_layer = Some(id);
                Ok(id)
            })?;
            json!(id)
        }
        Command::AddAdjustmentLayer { adjustment, above } => {
            adjustment
                .validate()
                .map_err(EngineError::InvalidParameter)?;
            let above = above.or(doc.active_layer);
            let name = adjustment.kind_name().to_string();
            let id = doc.transact(&format!("New {name} Layer"), |d| {
                let id = d.alloc_id();
                let mut l = Layer::new(id, name.clone(), LayerKind::Adjustment(adjustment));
                l.mask = Some(engine_document::LayerMask::reveal_all());
                d.insert_above(l, above)?;
                d.active_layer = Some(id);
                Ok(id)
            })?;
            json!(id)
        }
        Command::EditAdjustment { id, adjustment } => {
            adjustment
                .validate()
                .map_err(EngineError::InvalidParameter)?;
            doc.transact("Edit Adjustment", |d| {
                let canvas = d.canvas_rect();
                let l = d.layer_mut(id)?;
                let LayerKind::Adjustment(a) = &mut l.kind else {
                    return Err(EngineError::UnsupportedLayerKind("not an adjustment layer"));
                };
                *a = adjustment;
                d.mark_dirty(canvas);
                Ok(())
            })?;
            Value::Null
        }
        Command::AddFillLayer { fill, above } => {
            let above = above.or(doc.active_layer);
            let id = doc.transact("New Fill Layer", |d| {
                let id = d.alloc_id();
                let name = match &fill {
                    FillContent::Solid { .. } => "Color Fill",
                    FillContent::Gradient(_) => "Gradient Fill",
                };
                let mut l = Layer::new(id, name, LayerKind::Fill(fill));
                l.mask = Some(engine_document::LayerMask::reveal_all());
                d.insert_above(l, above)?;
                d.active_layer = Some(id);
                Ok(id)
            })?;
            json!(id)
        }
        Command::EditFill { id, fill } => {
            doc.transact("Edit Fill", |d| {
                let canvas = d.canvas_rect();
                let l = d.layer_mut(id)?;
                let LayerKind::Fill(f) = &mut l.kind else {
                    return Err(EngineError::UnsupportedLayerKind("not a fill layer"));
                };
                *f = fill;
                d.mark_dirty(canvas);
                Ok(())
            })?;
            Value::Null
        }
        Command::DeleteLayers { ids } => {
            doc.transact("Delete Layer", |d| {
                for id in &ids {
                    if d.layer(*id).is_some() {
                        d.delete_layer(*id)?;
                    }
                }
                if d.active_layer.is_some_and(|a| d.layer(a).is_none()) {
                    d.active_layer = d.root().last().copied();
                }
                d.selected_layers.retain(|s| !ids.contains(s));
                Ok(())
            })?;
            Value::Null
        }
        Command::DuplicateLayers { ids } => {
            let new_ids = doc.transact("Duplicate Layer", |d| {
                let mut v = Vec::new();
                for id in &ids {
                    v.push(d.duplicate_layer(*id)?);
                }
                if let Some(last) = v.last() {
                    d.active_layer = Some(*last);
                }
                Ok(v)
            })?;
            json!(new_ids)
        }
        Command::MoveLayer { id, parent, index } => {
            doc.transact("Move Layer", |d| d.move_layer(id, parent, index))?;
            Value::Null
        }
        Command::GroupLayers { ids, name } => {
            let n = name.unwrap_or_else(|| next_layer_name(doc, "Group"));
            let gid = doc.transact("Group Layers", |d| {
                let g = d.group_layers(&ids, &n)?;
                d.active_layer = Some(g);
                Ok(g)
            })?;
            json!(gid)
        }
        Command::Ungroup { id } => {
            let ids = doc.transact("Ungroup Layers", |d| d.ungroup(id))?;
            json!(ids)
        }
        Command::SetLayerProps { id, props } => {
            check_unit(props.opacity, "opacity")?;
            check_unit(props.fill_opacity, "fill opacity")?;
            if props.name.as_ref().is_some_and(|n| n.len() > 255) {
                return Err(EngineError::InvalidParameter("name is too long".into()));
            }
            doc.transact("Layer Properties", |d| {
                let canvas = d.canvas_rect();
                let l = d.layer_mut(id)?;
                let before = l.affected_bounds(canvas);
                if let Some(n) = props.name {
                    l.name = n;
                }
                if let Some(v) = props.visible {
                    l.visible = v;
                }
                if let Some(o) = props.opacity {
                    l.opacity = o;
                }
                if let Some(o) = props.fill_opacity {
                    l.fill_opacity = o;
                }
                if let Some(b) = props.blend_mode {
                    l.blend_mode = b;
                }
                if let Some(k) = props.locks {
                    l.locks = k;
                }
                if let Some(c) = props.clipped {
                    if l.background && c {
                        return Err(EngineError::UnsupportedLayerKind(
                            "the background layer cannot be clipped",
                        ));
                    }
                    l.clipped = c;
                }
                if let LayerKind::Group {
                    pass_through,
                    expanded,
                    ..
                } = &mut l.kind
                {
                    if let Some(p) = props.pass_through {
                        *pass_through = p;
                    }
                    if let Some(e) = props.expanded {
                        *expanded = e;
                    }
                }
                let after = l.affected_bounds(canvas);
                d.mark_dirty(before.union(&after).intersect(&canvas));
                Ok(())
            })?;
            Value::Null
        }
        Command::SetActiveLayer { id } => {
            if let Some(i) = id
                && doc.layer(i).is_none()
            {
                return Err(EngineError::LayerNotFound(i.0));
            }
            doc.active_layer = id;
            Value::Null
        }
        Command::SetSelectedLayers { ids } => {
            doc.selected_layers = ids
                .into_iter()
                .filter(|i| doc.layer(*i).is_some())
                .collect();
            Value::Null
        }
        Command::SetEffects {
            id,
            effects,
            enabled,
        } => {
            if effects.len() > 32 {
                return Err(EngineError::InvalidParameter("too many effects".into()));
            }
            doc.transact("Layer Style", |d| {
                let canvas = d.canvas_rect();
                let l = d.layer_mut(id)?;
                let before = l.affected_bounds(canvas);
                l.effects = effects;
                l.effects_enabled = enabled;
                let after = l.affected_bounds(canvas);
                d.mark_dirty(before.union(&after).intersect(&canvas));
                Ok(())
            })?;
            Value::Null
        }
        Command::AddMask { id, kind } => {
            layers::add_mask(doc, id, kind)?;
            Value::Null
        }
        Command::DeleteMask { id, apply } => {
            layers::delete_mask(doc, id, apply)?;
            Value::Null
        }
        Command::SetMaskProps { id, props } => {
            check_unit(props.density, "density")?;
            if props
                .feather
                .is_some_and(|f| !(f.is_finite() && (0.0..=1000.0).contains(&f)))
            {
                return Err(EngineError::InvalidParameter(
                    "feather must be 0–1000 px".into(),
                ));
            }
            doc.transact("Mask Properties", |d| {
                let canvas = d.canvas_rect();
                let l = d.layer_mut(id)?;
                let m = l
                    .mask
                    .as_mut()
                    .ok_or(EngineError::Noop("layer has no mask"))?;
                if let Some(e) = props.enabled {
                    m.enabled = e;
                }
                if let Some(k) = props.linked {
                    m.linked = k;
                }
                if let Some(v) = props.density {
                    m.density = v;
                }
                if let Some(f) = props.feather {
                    m.feather = f;
                }
                d.mark_dirty(canvas);
                Ok(())
            })?;
            Value::Null
        }
        Command::Rasterize { id } => {
            layers::rasterize(doc, id)?;
            Value::Null
        }
        Command::MergeDown { id } => json!(layers::merge_down(doc, id)?),
        Command::MergeVisible => json!(layers::merge_visible(doc)?),
        Command::Flatten { matte } => json!(layers::flatten(doc, matte)?),
        Command::StampVisible => json!(layers::stamp_visible(doc)?),
        Command::LayerVia { id, cut } => json!(layers::layer_via(doc, id, cut)?),
        Command::ApplyFilter { id, target, filter } => {
            json!(apply::apply_filter(doc, id, target, &filter)?)
        }
        Command::ApplyAdjustment {
            id,
            target,
            adjustment,
        } => json!(apply::apply_adjustment(doc, id, target, &adjustment)?),
        Command::AutoAdjust {
            id,
            target,
            options,
        } => json!(engine_tools::tonal::auto_adjust(doc, id, target, &options)?),
        Command::Equalize {
            id,
            target,
            selection_only,
        } => json!(engine_tools::tonal::equalize(
            doc,
            id,
            target,
            selection_only
        )?),
        Command::Desaturate { id, target } => {
            json!(engine_tools::tonal::desaturate(doc, id, target)?)
        }
        Command::Fill {
            id,
            target,
            options,
            ..
        } => {
            let src = resolved
                .fill
                .ok_or(EngineError::Noop("missing fill source"))?;
            json!(fill::fill(doc, id, target, &src, options)?)
        }
        Command::Clear {
            id,
            target,
            background,
        } => json!(fill::clear(doc, id, target, background)?),
        Command::StrokeSelection {
            id,
            width,
            color,
            location,
            options,
        } => json!(fill::stroke_selection(
            doc, id, width, color, location, options
        )?),
        Command::BucketFill {
            id,
            x,
            y,
            tolerance,
            contiguous,
            anti_alias,
            sample_merged,
            options,
            target,
            ..
        } => {
            let src = resolved
                .fill
                .ok_or(EngineError::Noop("missing fill source"))?;
            let o = fill::BucketOptions {
                tolerance,
                contiguous,
                anti_alias,
                sample_merged,
                fill: options,
                target,
            };
            json!(fill::bucket_fill(doc, id, x, y, &src, o)?)
        }
        Command::ApplyImage {
            id,
            target,
            options,
            preserve_transparency,
            ..
        } => {
            let mut s = resolved.sources.into_iter();
            let source = s.next().flatten().ok_or(EngineError::Noop("no source"))?;
            let mask = s.next().flatten();
            json!(calc::apply_image(
                doc,
                id,
                target,
                &source,
                mask.as_ref(),
                options,
                preserve_transparency
            )?)
        }
        Command::Calculations {
            options, result, ..
        } => {
            let mut s = resolved.sources.into_iter();
            let (a, b) = (s.next().flatten(), s.next().flatten());
            let (Some(a), Some(b)) = (a, b) else {
                return Err(EngineError::Noop("no source"));
            };
            let mask = s.next().flatten();
            json!(calc::calculations(
                doc,
                &a,
                &b,
                mask.as_ref(),
                options,
                result
            )?)
        }
        Command::Trim { basis, sides } => json!(canvas::trim(doc, basis, sides)?),
        Command::MagicErase { id, x, y, options } => {
            json!(fill::magic_erase(doc, id, x, y, options)?)
        }
        Command::Gradient {
            id,
            target,
            gradient,
            options,
        } => json!(fill::gradient(doc, id, target, &gradient, options)?),
        Command::StrokeBegin { layer, params } => {
            let s = brush::Stroke::begin_with(doc, layer, params, resolved.stroke)?;
            st.session = Some(Session::Stroke(Box::new(s)));
            Value::Null
        }
        Command::StrokeAdd { points } => {
            if points.len() > 10_000 {
                return Err(EngineError::InvalidParameter(
                    "too many points in one batch".into(),
                ));
            }
            let Some(Session::Stroke(s)) = st.session.as_mut() else {
                return Err(EngineError::Noop("no active stroke"));
            };
            json!(s.add_points(&mut st.doc, &points)?)
        }
        Command::StrokeEnd => match st.session.take() {
            Some(Session::Stroke(s)) => json!(s.end(&mut st.doc)?),
            other => {
                st.session = other;
                return Err(EngineError::Noop("no active stroke"));
            }
        },
        Command::StrokeCancel => match st.session.take() {
            Some(Session::Stroke(s)) => {
                s.cancel(&mut st.doc);
                Value::Null
            }
            other => {
                st.session = other;
                return Err(EngineError::Noop("no active stroke"));
            }
        },
        Command::Select {
            shape,
            mode,
            anti_alias,
            feather,
        } => {
            select::select_shape(doc, &shape, mode, anti_alias, feather)?;
            Value::Null
        }
        Command::SelectAll => {
            select::select_all(doc)?;
            Value::Null
        }
        Command::Deselect => {
            select::deselect(doc)?;
            Value::Null
        }
        Command::Reselect => {
            select::reselect(doc)?;
            Value::Null
        }
        Command::InvertSelection => {
            select::invert(doc)?;
            Value::Null
        }
        Command::ModifySelection { op } => {
            select::modify(doc, op)?;
            Value::Null
        }
        Command::MagicWand {
            layer,
            x,
            y,
            tolerance,
            contiguous,
            anti_alias,
            sample_merged,
            mode,
        } => {
            let o = engine_selection::wand::WandOptions {
                tolerance,
                contiguous,
                anti_alias,
            };
            select::magic_wand_select(doc, layer, x, y, o, sample_merged, mode)?;
            Value::Null
        }
        Command::QuickSelectBegin { layer, options } => {
            let s = refine::QuickSelect::begin(doc, layer, options)?;
            st.session = Some(Session::QuickSelect(Box::new(s)));
            Value::Null
        }
        Command::QuickSelectAdd { points } => {
            if points.len() > 10_000 {
                return Err(EngineError::InvalidParameter(
                    "too many points in one batch".into(),
                ));
            }
            let Some(Session::QuickSelect(s)) = st.session.as_mut() else {
                return Err(EngineError::Noop("no active Quick Selection"));
            };
            json!(s.add_points(&mut st.doc, &points)?)
        }
        Command::QuickSelectEnd => match st.session.take() {
            Some(Session::QuickSelect(s)) => json!(s.end(&mut st.doc)?),
            other => {
                st.session = other;
                return Err(EngineError::Noop("no active Quick Selection"));
            }
        },
        Command::QuickSelectCancel => match st.session.take() {
            Some(Session::QuickSelect(s)) => {
                s.cancel(&mut st.doc);
                Value::Null
            }
            other => {
                st.session = other;
                return Err(EngineError::Noop("no active Quick Selection"));
            }
        },
        Command::SelectAndMask { layer, options } => {
            json!(refine::select_and_mask(doc, layer, options)?.map(|id| id.0))
        }
        Command::ColorRange {
            color,
            fuzziness,
            mode,
        } => {
            select::color_range_select(doc, color, fuzziness, mode)?;
            Value::Null
        }
        Command::LoadSelection {
            id,
            from_mask,
            invert,
            mode,
        } => {
            layers::selection_from_layer(doc, id, from_mask, invert, mode)?;
            Value::Null
        }
        Command::TransformSelection { matrix } => {
            transform::transform_selection(doc, &to_h(&matrix))?;
            Value::Null
        }
        Command::SaveSelection {
            channel,
            name,
            mode,
        } => json!(channels::save_selection(
            doc,
            channel,
            name.as_deref(),
            mode
        )?),
        Command::LoadChannel {
            channel,
            invert,
            mode,
        } => {
            channels::load_channel(doc, channel, invert, mode)?;
            Value::Null
        }
        Command::LoadCompositeChannel {
            channel,
            invert,
            mode,
        } => {
            channels::load_composite_channel(doc, channel, invert, mode)?;
            Value::Null
        }
        Command::NewChannel { name } => json!(channels::new_channel(doc, name.as_deref())?),
        Command::DuplicateChannel { channel } => json!(channels::duplicate_channel(doc, channel)?),
        Command::DeleteChannel { channel } => {
            channels::delete_channel(doc, channel)?;
            Value::Null
        }
        Command::MoveChannel { channel, index } => {
            channels::move_channel(doc, channel, index)?;
            Value::Null
        }
        Command::SetChannelProps { channel, props } => {
            channels::set_channel_props(doc, channel, &props)?;
            Value::Null
        }
        Command::Transform {
            ids,
            matrix,
            filter,
        } => {
            transform::transform(doc, &ids, &to_h(&matrix), filter)?;
            Value::Null
        }
        Command::Move { ids, dx, dy } => {
            transform::move_layers(doc, &ids, dx, dy)?;
            Value::Null
        }
        Command::FlipLayers { ids, horizontal } => {
            canvas::flip_layers(doc, &ids, horizontal)?;
            Value::Null
        }
        Command::NewArtboard {
            name,
            artboard,
            ids,
        } => {
            let id = engine_tools::artboards::new_artboard(doc, name.as_deref(), artboard, &ids)?;
            json!(id.0)
        }
        Command::SetArtboard { id, artboard } => {
            engine_tools::artboards::set_artboard(doc, id, artboard)?;
            Value::Null
        }
        Command::AlignLayers { ids, to, edge } => {
            engine_tools::align::align_layers(doc, &ids, to, edge)?;
            Value::Null
        }
        Command::DistributeLayers { ids, how } => {
            engine_tools::align::distribute_layers(doc, &ids, how)?;
            Value::Null
        }
        Command::Crop {
            rect,
            delete_cropped,
        } => {
            canvas::crop(doc, rect, delete_cropped)?;
            Value::Null
        }
        Command::CropRotated {
            cx,
            cy,
            width,
            height,
            angle,
            filter,
            delete_cropped,
        } => {
            canvas::crop_rotated(
                doc,
                Point::new(cx, cy),
                width,
                height,
                angle,
                filter,
                delete_cropped,
            )?;
            Value::Null
        }
        Command::Straighten { angle, filter } => {
            canvas::straighten(doc, angle, filter)?;
            Value::Null
        }
        Command::CanvasSize {
            width,
            height,
            anchor,
            extension,
        } => {
            canvas::resize_canvas(doc, width, height, anchor, extension)?;
            Value::Null
        }
        Command::ImageSize {
            width,
            height,
            filter,
            dpi,
        } => {
            if width == doc.width() && height == doc.height() {
                if let Some(d) = dpi {
                    doc.transact("Resolution", |dd| dd.set_dpi(d))?;
                }
            } else {
                doc.transact("Image Size", |d| {
                    canvas::resize_image(d, width, height, filter)?;
                    if let Some(x) = dpi {
                        d.set_dpi(x)?;
                    }
                    Ok(())
                })?;
            }
            Value::Null
        }
        Command::RotateCanvas { rotation, filter } => {
            canvas::rotate_canvas(doc, rotation, filter)?;
            Value::Null
        }
        Command::FlipCanvas { horizontal } => {
            canvas::flip_canvas(doc, horizontal)?;
            Value::Null
        }
        Command::RevealAll => {
            canvas::reveal_all(doc)?;
            Value::Null
        }
        Command::AddText {
            text,
            style,
            origin,
            box_width,
            box_height,
            runs,
            path,
            warp,
            above,
        } => {
            let above = above.or(doc.active_layer);
            json!(vector::add_text_layer(
                doc,
                vector::NewText {
                    text,
                    style,
                    origin,
                    box_width,
                    box_height,
                    runs,
                    path,
                    warp,
                },
                above,
            )?)
        }
        Command::EditText {
            id,
            text,
            style,
            origin,
            box_width,
            box_height,
            runs,
            path,
            warp,
            label,
        } => {
            let label = label
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty() && s.len() <= 80)
                .unwrap_or("Edit Type");
            vector::edit_text(
                doc,
                id,
                vector::TextEdit {
                    text,
                    style,
                    origin,
                    box_width,
                    box_height,
                    runs,
                    path,
                    warp,
                },
                label,
            )?;
            Value::Null
        }
        Command::TextToWorkPath { id } => {
            let (path, w) = vector::text_outlines(doc, id, fonts)?;
            warnings.extend(w);
            let pid = doc.transact("Create Work Path", |d| d.add_path("Work Path", path, true))?;
            json!(pid)
        }
        Command::TextToShape { id } => {
            let w = vector::text_to_shape(doc, id, fonts)?;
            warnings.extend(w);
            Value::Null
        }
        Command::AddShape {
            name,
            shape,
            fill,
            stroke,
            above,
        } => {
            let path = engine_vector::shape_path(&shape)?;
            let above = above.or(doc.active_layer);
            json!(vector::add_shape_layer(
                doc,
                name.as_deref().unwrap_or("Shape"),
                path,
                fill,
                stroke,
                above
            )?)
        }
        Command::AddPath {
            name,
            path,
            fill,
            stroke,
            above,
        } => {
            let above = above.or(doc.active_layer);
            json!(vector::add_shape_layer(
                doc,
                name.as_deref().unwrap_or("Path"),
                path,
                fill,
                stroke,
                above
            )?)
        }
        Command::EditShape {
            id,
            path,
            fill,
            stroke,
        } => {
            vector::edit_shape(doc, id, path, fill, stroke)?;
            Value::Null
        }
        c @ (Command::NewLayerComp { .. }
        | Command::UpdateLayerComp { .. }
        | Command::ApplyLayerComp { .. }
        | Command::SetLayerComp { .. }
        | Command::DeleteLayerComp { .. }
        | Command::DuplicateLayerComp { .. }
        | Command::MoveLayerComp { .. }) => crate::comps::run(doc, &c)
            .unwrap_or(Err(EngineError::Noop("not a layer comp command")))?,
        Command::TimelineAddFrame { delay_ms, after } => {
            json!(engine_tools::timeline::add_frame(doc, delay_ms, after)?)
        }
        Command::TimelineDuplicateFrame { frame } => {
            json!(engine_tools::timeline::duplicate_frame(doc, frame)?)
        }
        Command::TimelineDeleteFrame { frame } => {
            engine_tools::timeline::delete_frame(doc, frame)?;
            Value::Null
        }
        Command::TimelineSelectFrame { frame } => {
            engine_tools::timeline::select_frame(doc, frame)?;
            Value::Null
        }
        Command::TimelineUpdateFrame { frame } => {
            engine_tools::timeline::update_frame(doc, frame)?;
            Value::Null
        }
        Command::TimelineSetDelay { frame, delay_ms } => {
            engine_tools::timeline::set_frame_delay(doc, frame, delay_ms)?;
            Value::Null
        }
        Command::TimelineMoveFrame { frame, index } => {
            engine_tools::timeline::move_frame(doc, frame, index)?;
            Value::Null
        }
        Command::TimelineSetLoop { loop_count } => {
            engine_tools::timeline::set_loop_count(doc, loop_count)?;
            Value::Null
        }
        Command::TimelineTween {
            from,
            to,
            count,
            opacity,
            position,
        } => json!(engine_tools::timeline::tween_frames(
            doc, from, to, count, opacity, position
        )?),
        Command::TimelineMakeFromLayers { delay_ms } => {
            json!(engine_tools::timeline::frames_from_layers(doc, delay_ms)?)
        }
        c @ (Command::PathToSelection { .. }
        | Command::NewPath { .. }
        | Command::SetPath { .. }
        | Command::RenamePath { .. }
        | Command::DeletePath { .. }
        | Command::DuplicatePath { .. }
        | Command::MovePath { .. }
        | Command::SelectionToPath { .. }
        | Command::FillPath { .. }
        | Command::StrokePath { .. }
        | Command::AddVectorMask { .. }
        | Command::SetVectorMask { .. }
        | Command::DeleteVectorMask { .. }
        | Command::RasterizeVectorMask { .. }) => {
            crate::paths::run(doc, &c, resolved.fill.as_ref(), &resolved.stroke)
                .unwrap_or(Err(EngineError::Noop("not a path command")))?
        }
        Command::ConvertToSmartObject { id } => {
            vector::convert_to_smart_object(doc, id)?;
            Value::Null
        }
        Command::SetSmartFilters { id, filters } => {
            vector::set_smart_filters(doc, id, filters)?;
            Value::Null
        }
        Command::Patch { id, dx, dy } => {
            retouch::patch(doc, id, dx, dy)?;
            Value::Null
        }
        Command::Repair { id } => {
            retouch::inpaint_diffuse(doc, id)?;
            Value::Null
        }
        Command::ContentAwareFill { id, options } => {
            json!(retouch::content_aware_fill(doc, id, &options)?)
        }
        Command::ContentAwareMove {
            id,
            dx,
            dy,
            options,
        } => {
            retouch::content_aware_move(doc, id, dx, dy, &options)?;
            Value::Null
        }
        Command::ContentAwareScale { id, options } => {
            seam_carve::content_aware_scale(doc, id, &options)?;
            Value::Null
        }
        Command::PuppetWarp { id, options } => {
            puppet::puppet_warp(doc, id, &options)?;
            Value::Null
        }
        Command::PerspectiveWarp { id, options } => {
            perspective_warp::perspective_warp(doc, id, &options)?;
            Value::Null
        }
        Command::AutoAlignLayers { ids, options } => {
            json!(engine_tools::align_layers::auto_align_layers(
                doc, &ids, &options
            )?)
        }
        Command::AutoBlendLayers { ids, options } => {
            json!(engine_tools::blend_layers::auto_blend_layers(
                doc, &ids, &options
            )?)
        }
        Command::Photomerge { ids, options } => {
            json!(engine_tools::blend_layers::photomerge(doc, &ids, &options)?)
        }
        Command::MergeHdr { ids, options } => {
            json!(engine_tools::blend_layers::merge_hdr(doc, &ids, &options)?)
        }
        Command::LiquifyBegin { layer } => {
            let s = liquify::LiquifySession::begin(doc, layer)?;
            doc.begin("Liquify");
            st.session = Some(Session::Liquify(s));
            Value::Null
        }
        Command::LiquifyDab { tool, x, y, brush } => {
            let Some(Session::Liquify(s)) = st.session.as_mut() else {
                return Err(EngineError::Noop("no liquify session"));
            };
            let r = s.dab(tool, x, y, brush)?;
            s.write(&mut st.doc, r, engine_filters::resample::Filter::Bilinear)?;
            json!(r)
        }
        Command::LiquifyEndStroke => {
            if let Some(Session::Liquify(s)) = st.session.as_mut() {
                s.end_stroke();
            }
            Value::Null
        }
        Command::LiquifyReset => {
            let Some(Session::Liquify(s)) = st.session.as_mut() else {
                return Err(EngineError::Noop("no liquify session"));
            };
            s.reset();
            let r = s.region();
            s.write(&mut st.doc, r, engine_filters::resample::Filter::Bilinear)?;
            Value::Null
        }
        Command::LiquifyCommit => match st.session.take() {
            Some(Session::Liquify(s)) => {
                let r = s.region();
                if let Err(e) = s.write(&mut st.doc, r, engine_filters::resample::Filter::Bicubic) {
                    st.doc.rollback();
                    return Err(e);
                }
                st.doc.commit();
                Value::Null
            }
            other => {
                st.session = other;
                return Err(EngineError::Noop("no liquify session"));
            }
        },
        Command::LiquifyCancel => match st.session.take() {
            Some(Session::Liquify(_)) => {
                st.doc.rollback();
                Value::Null
            }
            other => {
                st.session = other;
                return Err(EngineError::Noop("no liquify session"));
            }
        },
        Command::MeshWarp {
            id,
            src,
            cols,
            rows,
            points,
            filter,
        } => {
            let pts: Vec<Point> = points.iter().map(|p| Point::new(p[0], p[1])).collect();
            liquify::mesh_warp(doc, id, src, cols, rows, &pts, filter)?;
            Value::Null
        }
        Command::Displace {
            id,
            map,
            scale_x,
            scale_y,
            filter,
        } => {
            liquify::displace(doc, id, map, scale_x, scale_y, filter)?;
            Value::Null
        }
        Command::PreviewBegin { label } => {
            if label.trim().is_empty() || label.len() > 100 {
                return Err(EngineError::InvalidParameter("invalid label".into()));
            }
            doc.begin(label.clone());
            st.session = Some(Session::Preview {
                label,
                active: doc.active_layer,
                selected: doc.selected_layers.clone(),
            });
            Value::Null
        }
        Command::PreviewSet { command } => {
            if command.as_ref().is_some_and(|c| !c.previewable()) {
                return Err(EngineError::InvalidParameter(
                    "this command cannot be previewed".into(),
                ));
            }
            // Return to the state at preview-begin, then apply the new one.
            preview_restart(st)?;
            let Some(command) = command else {
                return Ok(Value::Null);
            };
            match run(st, *command, resolved, fonts, warnings) {
                Ok(v) => v,
                Err(e) => {
                    preview_restart(st)?;
                    return Err(e);
                }
            }
        }
        Command::PreviewCommit => {
            st.session = None;
            json!(st.doc.commit())
        }
        Command::PreviewCancel => {
            if let Some(Session::Preview {
                active, selected, ..
            }) = st.session.take()
            {
                st.doc.rollback();
                st.doc.active_layer = active;
                st.doc.selected_layers = selected;
            }
            Value::Null
        }
    };
    Ok(v)
}

/// PNG encoding of a composite thumbnail (RGBA8).
pub fn encode_thumbnail(width: u32, height: u32, rgba: Vec<u8>) -> EngineResult<Vec<u8>> {
    let enc = engine_codecs::encode(
        width,
        height,
        &engine_codecs::Pixels::U8(rgba),
        None,
        &engine_codecs::EncodeOptions {
            format: engine_codecs::Format::Png,
            quality: 90,
            depth: Some(BitDepth::U8),
            background: Rgba::WHITE,
            flatten_alpha: false,
            compression: 1,
            embed_icc: false,
        },
    )?;
    Ok(enc.bytes)
}

/// Rolls the preview transaction back to the state at preview-begin
/// (restoring the layer focus) and opens a new one.
fn preview_restart(st: &mut DocState) -> EngineResult<()> {
    let Some(Session::Preview {
        label,
        active,
        selected,
    }) = &st.session
    else {
        return Err(EngineError::Noop("no preview in progress"));
    };
    st.doc.rollback();
    st.doc.active_layer = *active;
    st.doc.selected_layers = selected.clone();
    st.doc.begin(label.clone());
    Ok(())
}

/// Next unused default name such as "Layer 3": one more than the highest
/// existing "<prefix> <n>" (the background layer does not count).
fn next_layer_name(doc: &Document, prefix: &str) -> String {
    let n = doc
        .layers()
        .filter_map(|l| {
            l.name
                .strip_prefix(prefix)?
                .strip_prefix(' ')?
                .parse::<u32>()
                .ok()
        })
        .max()
        .unwrap_or(0);
    format!("{prefix} {}", n.saturating_add(1))
}
