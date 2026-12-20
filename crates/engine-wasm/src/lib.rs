//! WebAssembly bindings for the RasterVeil engine.
//!
//! The JavaScript side talks to [`Engine`] from a Web Worker. Structured
//! data crosses the boundary as JSON strings; pixel data as byte arrays.
//! Rendered frames are written into an engine-owned framebuffer that
//! JavaScript reads directly from linear memory (one copy into ImageData).
//!
//! Errors are thrown as JavaScript `Error`s whose message is a JSON object
//! `{"code": "...", "message": "..."}`.

pub mod color;
pub mod commands;
pub mod comps;
#[cfg(target_arch = "wasm32")]
pub mod gpu;
pub mod host;
pub mod info;
pub mod paths;
pub mod proof;

use engine_core::error::EngineError;
use engine_core::geom::IRect;
use engine_core::ids::LayerId;
use engine_core::memory::MemoryTracker;
use engine_core::pixel::{BitDepth, Rgba};
use engine_render::ViewState;
use host::{EngineHost, ExportOptions};
use serde_json::json;
use wasm_bindgen::prelude::*;

fn js_err(e: EngineError) -> JsError {
    JsError::new(&json!({"code": e.code(), "message": e.to_string()}).to_string())
}

fn parse<T: serde::de::DeserializeOwned>(s: &str) -> Result<T, JsError> {
    serde_json::from_str(s).map_err(|e| {
        JsError::new(
            &json!({"code": "invalid_parameter", "message": format!("invalid request: {e}")})
                .to_string(),
        )
    })
}

fn to_json<T: serde::Serialize>(v: &T) -> String {
    serde_json::to_string(v).unwrap_or_else(|_| "null".into())
}

/// Binary payload plus JSON metadata (e.g. export warnings).
#[wasm_bindgen]
pub struct BinaryResult {
    bytes: Vec<u8>,
    meta: String,
}

#[wasm_bindgen]
impl BinaryResult {
    /// Moves the bytes out (subsequent calls return an empty array).
    #[wasm_bindgen(js_name = takeBytes)]
    pub fn take_bytes(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.bytes)
    }

    pub fn meta(&self) -> String {
        self.meta.clone()
    }
}

#[wasm_bindgen]
pub struct Engine {
    host: EngineHost,
    frame: Vec<u8>,
    #[cfg(target_arch = "wasm32")]
    gpu: Option<gpu::GpuState>,
}

impl Default for Engine {
    fn default() -> Self {
        Self::new()
    }
}

/// Starts `n` worker threads (multithreaded build only); resolves when
/// they are ready.
#[cfg(all(target_arch = "wasm32", feature = "threads"))]
pub use wasm_bindgen_rayon::init_thread_pool;

#[wasm_bindgen]
impl Engine {
    #[wasm_bindgen(constructor)]
    pub fn new() -> Engine {
        Engine {
            host: EngineHost::new(),
            frame: Vec::new(),
            #[cfg(target_arch = "wasm32")]
            gpu: None,
        }
    }

    pub fn version() -> String {
        env!("CARGO_PKG_VERSION").to_string()
    }

    /// Threads parallel work runs on (1 in the single-threaded build).
    pub fn threads() -> usize {
        engine_core::par::threads()
    }

    /// Sets the global memory budget in bytes (0 = unlimited).
    #[wasm_bindgen(js_name = setMemoryBudget)]
    pub fn set_memory_budget(&mut self, bytes: f64) {
        MemoryTracker::set_budget(if bytes.is_finite() && bytes > 0.0 {
            bytes as u64
        } else {
            0
        });
    }

    #[wasm_bindgen(js_name = memoryStats)]
    pub fn memory_stats(&self) -> String {
        to_json(&MemoryTracker::stats())
    }

    /// `depth`: "u8" | "u16" | "f32"; `background`: JSON color or "null".
    #[wasm_bindgen(js_name = createDocument)]
    pub fn create_document(
        &mut self,
        name: &str,
        width: u32,
        height: u32,
        depth: &str,
        background: &str,
    ) -> Result<u32, JsError> {
        let depth: BitDepth = parse(&format!("\"{depth}\""))?;
        let bg: Option<Rgba> = parse(background)?;
        self.host
            .create_document(name, width, height, Some(depth), bg)
            .map_err(js_err)
    }

    /// View ▸ Proof Setup: loads a CMYK profile (ICC bytes). Returns its
    /// description.
    #[wasm_bindgen(js_name = setProofProfile)]
    pub fn set_proof_profile(&mut self, bytes: &[u8]) -> Result<String, JsError> {
        self.host.set_proof_profile(bytes).map_err(js_err)
    }

    /// Forgets the Proof Setup profile; every proof is turned off.
    #[wasm_bindgen(js_name = clearProofProfile)]
    pub fn clear_proof_profile(&mut self) {
        self.host.clear_proof_profile();
    }

    /// Proof Colors and Gamut Warning of a document: JSON
    /// `{colors, gamut, intent}`.
    #[wasm_bindgen(js_name = setProof)]
    pub fn set_proof(&mut self, doc: u32, view: &str) -> Result<(), JsError> {
        let v: proof::ProofView = parse(view)?;
        self.host.set_proof(doc, v).map_err(js_err)
    }

    /// CMYK ink amounts (JSON `[c, m, y, k]` in 0–1, or `null` without a
    /// Proof Setup profile outside CMYK mode) of a color in the document's space.
    #[wasm_bindgen(js_name = cmykOf)]
    pub fn cmyk_of(&mut self, doc: u32, r: f32, g: f32, b: f32) -> Result<String, JsError> {
        let v = self.host.cmyk_of(doc, [r, g, b]).map_err(js_err)?;
        Ok(to_json(&v))
    }

    /// CIE L*a*b* values (JSON `[L, a, b]`) of a color in the document's space.
    #[wasm_bindgen(js_name = labOf)]
    pub fn lab_of(&self, doc: u32, r: f32, g: f32, b: f32) -> Result<String, JsError> {
        let v = self.host.lab_of(doc, [r, g, b]).map_err(js_err)?;
        Ok(to_json(&v))
    }

    /// The subpaths of a path (JSON `{commands, ops}`); `source` is a JSON
    /// path reference: `{"doc": id}`, `{"vector-mask": layer}` or
    /// `{"shape": layer}`.
    #[wasm_bindgen(js_name = pathData)]
    pub fn path_data(&self, doc: u32, source: &str) -> Result<String, JsError> {
        let r: commands::PathRef = parse(source)?;
        let st = self.host.doc(doc).map_err(js_err)?;
        let p = paths::resolve(&st.doc, &r).map_err(js_err)?;
        Ok(to_json(&p))
    }

    /// Image ▸ Calculations into a new document; `spec` is JSON
    /// `{source1, source2, mask, options}`. Returns the new document id.
    #[wasm_bindgen(js_name = calculationsDocument)]
    pub fn calculations_document(&mut self, doc: u32, spec: &str) -> Result<u32, JsError> {
        #[derive(serde::Deserialize)]
        struct Spec {
            source1: commands::ImageSource,
            source2: commands::ImageSource,
            #[serde(default)]
            mask: Option<commands::ImageSource>,
            options: engine_tools::calc::CalcOptions,
        }
        let s: Spec = parse(spec)?;
        self.host
            .calculations_document(doc, &s.source1, &s.source2, s.mask.as_ref(), s.options)
            .map_err(js_err)
    }

    /// `profiles`: "convert" or "keep" (embedded color profiles).
    #[wasm_bindgen(js_name = openImage)]
    pub fn open_image(
        &mut self,
        bytes: &[u8],
        name: &str,
        profiles: &str,
    ) -> Result<String, JsError> {
        let policy = color::ProfilePolicy::parse(profiles).map_err(js_err)?;
        let (id, warnings) = self.host.open_image(bytes, name, policy).map_err(js_err)?;
        Ok(json!({"doc": id, "warnings": warnings}).to_string())
    }

    #[wasm_bindgen(js_name = importLayer)]
    pub fn import_layer(
        &mut self,
        doc: u32,
        bytes: &[u8],
        name: &str,
        smart: bool,
        profiles: &str,
    ) -> Result<String, JsError> {
        let policy = color::ProfilePolicy::parse(profiles).map_err(js_err)?;
        let (id, warnings) = self
            .host
            .import_layer(doc, bytes, name, smart, policy)
            .map_err(js_err)?;
        Ok(json!({"layer": id, "warnings": warnings}).to_string())
    }

    #[wasm_bindgen(js_name = openProject)]
    pub fn open_project(&mut self, bytes: &[u8]) -> Result<String, JsError> {
        let (id, warnings) = self.host.open_project(bytes).map_err(js_err)?;
        Ok(json!({"doc": id, "warnings": warnings}).to_string())
    }

    #[wasm_bindgen(js_name = saveProject)]
    pub fn save_project(&mut self, doc: u32) -> Result<Vec<u8>, JsError> {
        self.host.save_project(doc).map_err(js_err)
    }

    #[wasm_bindgen(js_name = closeDocument)]
    pub fn close_document(&mut self, doc: u32) -> Result<(), JsError> {
        #[cfg(target_arch = "wasm32")]
        if let Some(g) = &mut self.gpu {
            g.renderer.forget_doc(doc);
        }
        self.host.close_document(doc).map_err(js_err)
    }

    /// Executes a JSON command (see `commands.rs`); returns a JSON result.
    pub fn execute(&mut self, doc: u32, command: &str) -> Result<String, JsError> {
        let cmd: commands::Command = parse(command)?;
        let r = self.host.execute(doc, cmd).map_err(js_err)?;
        Ok(to_json(&r))
    }

    pub fn info(&self, doc: u32) -> Result<String, JsError> {
        self.host.info(doc).map(|v| v.to_string()).map_err(js_err)
    }

    /// Renders into the internal framebuffer; read it with
    /// `framePtr()`/`frameLen()`. Returns JSON render statistics.
    pub fn render(&mut self, doc: u32, view: &str) -> Result<String, JsError> {
        let view: ViewState = parse(view)?;
        view.validate().map_err(js_err)?;
        #[cfg(target_arch = "wasm32")]
        if self.gpu.is_some() {
            return self.render_gpu(doc, &view);
        }
        let len = view.width as usize * view.height as usize * 4;
        if self.frame.len() != len {
            self.frame = vec![0u8; len];
        }
        let stats = self
            .host
            .render(doc, &view, &mut self.frame)
            .map_err(js_err)?;
        Ok(to_json(&stats))
    }

    #[wasm_bindgen(js_name = framePtr)]
    pub fn frame_ptr(&self) -> *const u8 {
        self.frame.as_ptr()
    }

    #[wasm_bindgen(js_name = frameLen)]
    pub fn frame_len(&self) -> usize {
        self.frame.len()
    }

    /// RGBA8 thumbnail: 8-byte header (width, height as u32 LE) + pixels.
    #[wasm_bindgen(js_name = layerThumbnail)]
    pub fn layer_thumbnail(
        &self,
        doc: u32,
        layer: f64,
        size: u32,
        mask: bool,
    ) -> Result<Vec<u8>, JsError> {
        let (w, h, data) = self
            .host
            .layer_thumbnail(doc, LayerId(layer as u64), size, mask)
            .map_err(js_err)?;
        let mut out = Vec::with_capacity(8 + data.len());
        out.extend_from_slice(&w.to_le_bytes());
        out.extend_from_slice(&h.to_le_bytes());
        out.extend_from_slice(&data);
        Ok(out)
    }

    #[wasm_bindgen(js_name = thumbnailPng)]
    pub fn thumbnail_png(&mut self, doc: u32, size: u32) -> Result<Vec<u8>, JsError> {
        self.host.thumbnail_png(doc, size).map_err(js_err)
    }

    /// Encodes the composite; `options` is JSON (`ExportOptions`).
    pub fn export(&mut self, doc: u32, options: &str) -> Result<BinaryResult, JsError> {
        let opts: ExportOptions = parse(options)?;
        let enc = self.host.export(doc, &opts).map_err(js_err)?;
        let meta = json!({"mime": enc.mime, "warnings": enc.warnings, "size": enc.bytes.len()})
            .to_string();
        Ok(BinaryResult {
            bytes: enc.bytes,
            meta,
        })
    }

    pub fn histogram(&mut self, doc: u32) -> Result<String, JsError> {
        self.host
            .histogram(doc)
            .map(|h| to_json(&h))
            .map_err(js_err)
    }

    #[wasm_bindgen(js_name = sampleColor)]
    pub fn sample_color(
        &self,
        doc: u32,
        x: i32,
        y: i32,
        radius: i32,
        merged: bool,
        layer: Option<f64>,
    ) -> Result<String, JsError> {
        let c = self
            .host
            .sample_color(doc, x, y, radius, merged, layer.map(|l| LayerId(l as u64)))
            .map_err(js_err)?;
        Ok(to_json(&c))
    }

    /// The Levels adjustment (JSON) that Auto Tone, Auto Contrast or Auto
    /// Color would apply to a layer; `target` and `options` are JSON.
    #[wasm_bindgen(js_name = autoLevels)]
    pub fn auto_levels(
        &self,
        doc: u32,
        layer: f64,
        target: &str,
        options: &str,
    ) -> Result<String, JsError> {
        let (target, options) = (parse(target)?, parse(options)?);
        self.host
            .auto_levels(doc, LayerId(layer as u64), target, &options)
            .map(|a| to_json(&a))
            .map_err(js_err)
    }

    /// The merged image in the selection's bounds as straight RGBA8
    /// (Define Brush Preset, Define Pattern); `meta` holds the rectangle.
    #[wasm_bindgen(js_name = selectionPixels)]
    pub fn selection_pixels(&self, doc: u32, max_side: u32) -> Result<BinaryResult, JsError> {
        let (rect, bytes) = self.host.selection_pixels(doc, max_side).map_err(js_err)?;
        Ok(BinaryResult {
            bytes,
            meta: to_json(&rect),
        })
    }

    /// Lab statistics (JSON) of a layer, or of the merged image when
    /// `layer` is undefined, for Match Color.
    #[wasm_bindgen(js_name = colorStats)]
    pub fn color_stats(
        &self,
        doc: u32,
        layer: Option<f64>,
        use_selection: bool,
    ) -> Result<String, JsError> {
        self.host
            .color_stats(doc, layer.map(|l| LayerId(l as u64)), use_selection)
            .map(|s| to_json(&s))
            .map_err(js_err)
    }

    /// Flat list of segments `[x0, y0, x1, y1, …]`, or `undefined` when the
    /// outline is too complex to draw (callers then show bounds only).
    #[wasm_bindgen(js_name = selectionOutline)]
    pub fn selection_outline(
        &self,
        doc: u32,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
    ) -> Result<Option<Vec<i32>>, JsError> {
        self.host
            .selection_outline(doc, IRect::new(x, y, w, h))
            .map_err(js_err)
    }

    /// Coverage bytes (`width` × `height`) of the selection (no channel)
    /// or of an alpha channel over a document rectangle.
    #[wasm_bindgen(js_name = maskImage)]
    #[allow(clippy::too_many_arguments)]
    pub fn mask_image(
        &self,
        doc: u32,
        channel: Option<u32>,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        width: u32,
        height: u32,
    ) -> Result<Vec<u8>, JsError> {
        self.host
            .mask_image(doc, channel, IRect::new(x, y, w, h), width, height)
            .map_err(js_err)
    }

    #[wasm_bindgen(js_name = registerFont)]
    pub fn register_font(&mut self, bytes: Vec<u8>) -> Result<String, JsError> {
        self.host
            .register_font(bytes)
            .map(|f| to_json(&f))
            .map_err(js_err)
    }

    pub fn fonts(&self) -> String {
        to_json(&self.host.fonts.faces())
    }

    /// Registers a straight-alpha RGBA8 pattern under `key`.
    #[wasm_bindgen(js_name = registerPattern)]
    pub fn register_pattern(
        &mut self,
        key: &str,
        width: u32,
        height: u32,
        rgba: Vec<u8>,
    ) -> Result<(), JsError> {
        self.host
            .register_pattern(key, width, height, rgba)
            .map_err(js_err)
    }

    /// Registers a sampled brush tip (8-bit coverage) under `key`.
    #[wasm_bindgen(js_name = registerBrushTip)]
    pub fn register_brush_tip(
        &mut self,
        key: &str,
        width: u32,
        height: u32,
        coverage: Vec<u8>,
    ) -> Result<(), JsError> {
        self.host
            .register_brush_tip(key, width, height, coverage)
            .map_err(js_err)
    }

    /// Whether a pattern or brush tip is registered (`kind`: `pattern` or
    /// `brush-tip`).
    #[wasm_bindgen(js_name = hasAsset)]
    pub fn has_asset(&self, kind: &str, key: &str) -> Result<bool, JsError> {
        let kind: host::AssetKind = parse(&format!("\"{kind}\""))?;
        Ok(self.host.has_asset(kind, key))
    }

    /// Reads an ABR brush file: the presets as JSON metadata (tips with
    /// their byte offsets) and the tips' coverage bytes, concatenated.
    #[wasm_bindgen(js_name = readAbr)]
    pub fn read_abr(bytes: &[u8]) -> Result<BinaryResult, JsError> {
        let f = engine_interchange::abr::read_abr(bytes).map_err(js_err)?;
        let mut out = Vec::with_capacity(f.tips.iter().map(|t| t.data.len()).sum());
        let mut tips = Vec::with_capacity(f.tips.len());
        for t in &f.tips {
            tips.push(json!({"width": t.width, "height": t.height, "offset": out.len()}));
            out.extend_from_slice(&t.data);
        }
        Ok(BinaryResult {
            bytes: out,
            meta: json!({
                "version": f.version,
                "presets": f.presets,
                "tips": tips,
                "warnings": f.warnings,
            })
            .to_string(),
        })
    }

    /// Identifies a file from its first bytes.
    pub fn sniff(bytes: &[u8]) -> String {
        to_json(&engine_codecs::sniff(bytes))
    }

    #[wasm_bindgen(js_name = projectThumbnail)]
    pub fn project_thumbnail(bytes: &[u8]) -> Option<Vec<u8>> {
        engine_project::read_thumbnail(bytes).ok().flatten()
    }
}

#[cfg(test)]
mod tests {
    use super::host::EngineHost;
    use engine_core::geom::IRect;
    use serde_json::json;

    fn exec(h: &mut EngineHost, doc: u32, v: serde_json::Value) -> serde_json::Value {
        let cmd =
            serde_json::from_value(v.clone()).unwrap_or_else(|e| panic!("bad command {v}: {e}"));
        let r = h
            .execute(doc, cmd)
            .unwrap_or_else(|e| panic!("command {v} failed: {e}"));
        serde_json::to_value(&r).expect("json")
    }

    #[test]
    fn end_to_end_editing_session() {
        let mut h = EngineHost::new();
        let doc = h
            .create_document(
                "Untitled",
                300,
                200,
                None,
                Some(engine_core::pixel::Rgba::WHITE),
            )
            .expect("doc");
        let info = h.info(doc).expect("info");
        assert_eq!(info["layers"].as_array().map(|a| a.len()), Some(1));
        assert_eq!(info["modified"], json!(false));
        let layer =
            exec(&mut h, doc, json!({"cmd": "new-layer", "name": "Paint"}))["value"].clone();
        exec(
            &mut h,
            doc,
            json!({"cmd": "stroke-begin", "layer": layer, "params": {
                "tip": {"diameter": 12.0, "hardness": 0.8},
                "opacity": 1.0, "flow": 1.0,
                "color": {"r": 1.0, "g": 0.0, "b": 0.0, "a": 1.0},
                "kind": {"type": "paint"}
            }}),
        );
        // Other commands are rejected while the stroke is open.
        assert!(
            h.execute(
                doc,
                serde_json::from_value(json!({"cmd": "select-all"})).expect("cmd")
            )
            .is_err()
        );
        exec(
            &mut h,
            doc,
            json!({"cmd": "stroke-add", "points": [{"x": 10.0, "y": 10.0}, {"x": 200.0, "y": 150.0, "pressure": 0.5}]}),
        );
        exec(&mut h, doc, json!({"cmd": "stroke-end"}));
        exec(
            &mut h,
            doc,
            json!({"cmd": "select", "shape": {"type": "rect", "x": 50.0, "y": 50.0, "w": 100.0, "h": 80.0}}),
        );
        exec(
            &mut h,
            doc,
            json!({"cmd": "apply-filter", "id": layer, "filter": {"type": "gaussian-blur", "radius": 3.0}}),
        );
        exec(
            &mut h,
            doc,
            json!({"cmd": "add-adjustment-layer", "adjustment": {"type": "invert"}}),
        );
        exec(
            &mut h,
            doc,
            json!({"cmd": "add-shape", "shape": {"type": "ellipse", "x": 20.0, "y": 20.0, "w": 60.0, "h": 40.0},
            "fill": {"r": 0.0, "g": 0.0, "b": 1.0, "a": 1.0}}),
        );
        exec(
            &mut h,
            doc,
            json!({"cmd": "rotate-canvas", "rotation": {"type": "cw90"}}),
        );
        let info = h.info(doc).expect("info");
        assert_eq!(
            (info["width"].as_u64(), info["height"].as_u64()),
            (Some(200), Some(300))
        );
        assert_eq!(info["modified"], json!(true));
        let labels = info["history"]["labels"]
            .as_array()
            .map(|a| a.len())
            .unwrap_or(0);
        assert!(labels >= 6, "{info}");
        // Render a frame.
        let view = engine_render::ViewState::fit(200, 300, 160, 120);
        let mut out = vec![0u8; 160 * 120 * 4];
        h.render(doc, &view, &mut out).expect("render");
        assert!(out.chunks_exact(4).any(|p| p != [40, 40, 40, 255]));
        // Save, reopen, export.
        let bytes = h.save_project(doc).expect("save");
        let (doc2, warnings) = h.open_project(&bytes).expect("open");
        assert!(warnings.is_empty());
        let i2 = h.info(doc2).expect("info");
        assert_eq!(
            i2["layers"].as_array().map(|a| a.len()),
            info["layers"].as_array().map(|a| a.len())
        );
        let opts: super::ExportOptions =
            serde_json::from_value(json!({"format": "png"})).expect("opts");
        let png = h.export(doc2, &opts).expect("export");
        assert_eq!(engine_codecs::sniff(&png.bytes), engine_codecs::Format::Png);
        let (doc3, _) = h
            .open_image(
                &png.bytes,
                "exported.png",
                crate::color::ProfilePolicy::Convert,
            )
            .expect("reopen");
        assert_eq!(h.info(doc3).expect("info")["width"], json!(200));
        // Undo everything.
        for _ in 0..labels {
            exec(&mut h, doc, json!({"cmd": "undo"}));
        }
        assert_eq!(
            h.info(doc).expect("info")["layers"]
                .as_array()
                .map(|a| a.len()),
            Some(1)
        );
    }

    #[test]
    fn content_aware_fill_command_fills_the_selection_on_a_new_layer() {
        let mut h = EngineHost::new();
        let doc = h.create_document("C", 160, 120, None, None).expect("doc");
        let layer = h.info(doc).expect("info")["activeLayer"].clone();
        exec(
            &mut h,
            doc,
            json!({"cmd": "fill", "id": layer, "source": {"type": "color", "color": {"r": 0.2, "g": 0.4, "b": 0.6, "a": 1.0}}}),
        );
        exec(
            &mut h,
            doc,
            json!({"cmd": "select", "shape": {"type": "rect", "x": 60.0, "y": 40.0, "w": 30.0, "h": 30.0}}),
        );
        let out = exec(
            &mut h,
            doc,
            json!({"cmd": "content-aware-fill", "id": layer, "options": {"sampling": "around", "new_layer": true}}),
        );
        let info = h.info(doc).expect("info");
        assert_ne!(out["value"], layer);
        assert_eq!(info["activeLayer"], out["value"]);
        assert_eq!(
            info["history"]["labels"]
                .as_array()
                .and_then(|a| a.last())
                .cloned(),
            Some(json!("Content-Aware Fill"))
        );
    }

    #[test]
    fn quick_selection_session_and_select_and_mask() {
        let mut h = EngineHost::new();
        let doc = h.create_document("Q", 100, 80, None, None).expect("doc");
        let layer = h.info(doc).expect("info")["activeLayer"].clone();
        // A red square on white.
        exec(
            &mut h,
            doc,
            json!({"cmd": "select", "shape": {"type": "rect", "x": 20.0, "y": 20.0, "w": 40.0, "h": 30.0}}),
        );
        exec(
            &mut h,
            doc,
            json!({"cmd": "fill", "id": layer, "source": {"type": "color", "color": {"r": 0.9, "g": 0.1, "b": 0.1, "a": 1.0}}}),
        );
        exec(&mut h, doc, json!({"cmd": "deselect"}));
        exec(
            &mut h,
            doc,
            json!({"cmd": "quick-select-begin", "layer": layer, "options": {"mode": "replace", "size": 6}}),
        );
        assert_eq!(h.info(doc).expect("info")["session"], "quick-select");
        // Other edits wait for the drag to end.
        let cmd = serde_json::from_value(json!({"cmd": "select-all"})).expect("cmd");
        assert!(h.execute(doc, cmd).is_err());
        exec(
            &mut h,
            doc,
            json!({"cmd": "quick-select-add", "points": [{"x": 35.0, "y": 30.0}, {"x": 45.0, "y": 35.0}]}),
        );
        exec(&mut h, doc, json!({"cmd": "quick-select-end"}));
        let info = h.info(doc).expect("info");
        assert_eq!(info["session"], "none");
        assert_eq!(
            info["history"]["labels"]
                .as_array()
                .and_then(|l| l.last())
                .cloned(),
            Some(json!("Quick Selection"))
        );
        let sel = h
            .mask_image(doc, None, IRect::new(0, 0, 100, 80), 100, 80)
            .expect("selection");
        assert_eq!((sel[21 * 100 + 21], sel[48 * 100 + 58]), (255, 255));
        assert_eq!((sel[10 * 100 + 10], sel[60 * 100 + 70]), (0, 0));
        // Select and Mask to a new layer with a mask.
        let before = info["layers"].as_array().map(|l| l.len()).unwrap_or(0);
        let out = exec(
            &mut h,
            doc,
            json!({"cmd": "select-and-mask", "layer": layer, "options": {"radius": 3, "feather": 1, "output": "new-layer-with-mask"}}),
        )["value"]
            .clone();
        let info = h.info(doc).expect("info");
        assert_eq!(info["activeLayer"], out);
        assert_eq!(
            info["layers"].as_array().map(|l| l.len()).unwrap_or(0),
            before + 1
        );
        assert_eq!(info["selection"]["active"], false);
    }

    #[test]
    fn channel_commands_save_load_and_edit_through_targets() {
        let mut h = EngineHost::new();
        let doc = h.create_document("C", 100, 80, None, None).expect("doc");
        let layer = h.info(doc).expect("info")["activeLayer"].clone();
        exec(
            &mut h,
            doc,
            json!({"cmd": "select", "shape": {"type": "rect", "x": 10.0, "y": 10.0, "w": 20.0, "h": 20.0}}),
        );
        let ch = exec(
            &mut h,
            doc,
            json!({"cmd": "save-selection", "name": "Logo"}),
        )["value"]
            .clone();
        let info = h.info(doc).expect("info");
        assert_eq!(info["channels"][0]["name"], "Logo");
        assert_eq!(info["channels"][0]["id"], ch);
        // The overlay data: inside the square selected, outside not.
        let img = h
            .mask_image(
                doc,
                ch.as_u64().map(|c| c as u32),
                IRect::new(0, 0, 100, 80),
                50,
                40,
            )
            .expect("mask image");
        assert_eq!((img[10 * 50 + 10], img[30 * 50 + 40]), (255, 0));
        exec(&mut h, doc, json!({"cmd": "deselect"}));
        assert!(
            h.mask_image(doc, None, IRect::new(0, 0, 100, 80), 10, 8)
                .expect("sel")
                .iter()
                .all(|v| *v == 255)
        );
        // Paint the channel through a fill with the channel as target.
        exec(
            &mut h,
            doc,
            json!({"cmd": "fill", "id": layer, "target": {"channel": ch}, "source": {"type": "color", "color": {"r": 1.0, "g": 1.0, "b": 1.0, "a": 1.0}}}),
        );
        exec(
            &mut h,
            doc,
            json!({"cmd": "load-channel", "channel": ch, "invert": true}),
        );
        assert!(
            h.info(doc).expect("info")["selection"]["active"]
                .as_bool()
                .unwrap_or(false)
        );
        // Quick Mask edits the selection without being limited by it.
        exec(
            &mut h,
            doc,
            json!({"cmd": "apply-adjustment", "id": layer, "target": "selection", "adjustment": {"type": "invert"}}),
        );
        let img = h
            .mask_image(doc, None, IRect::new(0, 0, 100, 80), 100, 80)
            .expect("sel");
        assert_eq!(img[50 * 100 + 50], 255);
        exec(
            &mut h,
            doc,
            json!({"cmd": "set-channel-props", "channel": ch, "props": {"name": "Logo 2", "opacity": 0.7}}),
        );
        exec(
            &mut h,
            doc,
            json!({"cmd": "duplicate-channel", "channel": ch}),
        );
        exec(&mut h, doc, json!({"cmd": "delete-channel", "channel": ch}));
        let info = h.info(doc).expect("info");
        assert_eq!(info["channels"].as_array().map(Vec::len), Some(1));
        assert_eq!(info["channels"][0]["name"], "Logo 2 copy");
        exec(
            &mut h,
            doc,
            json!({"cmd": "load-composite-channel", "channel": "rgb"}),
        );
        // Flat exports warn that channels are dropped.
        let opts: super::host::ExportOptions =
            serde_json::from_value(json!({"format": "png"})).expect("opts");
        let out = h.export(doc, &opts).expect("export");
        assert!(out.warnings.iter().any(|w| w.contains("Alpha channels")));
    }

    #[test]
    fn liquify_session_is_one_step_and_cancellable() {
        let mut h = EngineHost::new();
        let doc = h.create_document("L", 128, 128, None, None).expect("doc");
        let layer = h.info(doc).expect("info")["activeLayer"].clone();
        exec(
            &mut h,
            doc,
            json!({"cmd": "fill", "id": layer, "source": {"type": "color", "color": {"r": 0.2, "g": 0.4, "b": 0.6, "a": 1.0}}}),
        );
        let n = h.info(doc).expect("info")["history"]["labels"]
            .as_array()
            .map(|a| a.len())
            .unwrap_or(0);
        exec(&mut h, doc, json!({"cmd": "liquify-begin", "layer": layer}));
        for i in 0..5 {
            exec(
                &mut h,
                doc,
                json!({"cmd": "liquify-dab", "tool": "bloat", "x": 64.0 + i as f64, "y": 64.0,
                "brush": {"size": 50.0, "density": 0.5, "rate": 0.8, "pressure": 1.0}}),
            );
        }
        exec(&mut h, doc, json!({"cmd": "liquify-cancel"}));
        assert_eq!(
            h.info(doc).expect("info")["history"]["labels"]
                .as_array()
                .map(|a| a.len()),
            Some(n)
        );
        exec(&mut h, doc, json!({"cmd": "liquify-begin", "layer": layer}));
        exec(
            &mut h,
            doc,
            json!({"cmd": "liquify-dab", "tool": "pucker", "x": 64.0, "y": 64.0,
            "brush": {"size": 50.0, "density": 0.5, "rate": 0.8, "pressure": 1.0}}),
        );
        exec(&mut h, doc, json!({"cmd": "liquify-commit"}));
        assert_eq!(
            h.info(doc).expect("info")["history"]["labels"]
                .as_array()
                .map(|a| a.len()),
            Some(n + 1)
        );
    }

    #[test]
    fn previews_replace_each_other_and_commit_once() {
        let mut h = EngineHost::new();
        let doc = h
            .create_document("P", 64, 64, None, Some(engine_core::pixel::Rgba::WHITE))
            .expect("doc");
        let layer = h.info(doc).expect("info")["activeLayer"].clone();
        exec(
            &mut h,
            doc,
            json!({"cmd": "preview-begin", "label": "Levels"}),
        );
        assert!(
            h.execute(
                doc,
                serde_json::from_value(json!({"cmd": "new-layer"})).expect("cmd")
            )
            .is_err()
        );
        for level in [0.2, 0.5, 0.9] {
            exec(
                &mut h,
                doc,
                json!({"cmd": "preview-set", "command": {
                "cmd": "apply-adjustment", "id": layer,
                "adjustment": {"type": "threshold", "level": level}}}),
            );
        }
        // A non-previewable inner command is rejected and the preview kept.
        assert!(
            h.execute(
                doc,
                serde_json::from_value(json!({"cmd": "preview-set", "command": {"cmd": "undo"}}))
                    .expect("cmd")
            )
            .is_err()
        );
        exec(&mut h, doc, json!({"cmd": "preview-commit"}));
        let info = h.info(doc).expect("info");
        assert_eq!(info["history"]["labels"], json!(["Levels"]));
        assert_eq!(info["session"], json!("none"));
        exec(
            &mut h,
            doc,
            json!({"cmd": "preview-begin", "label": "Invert"}),
        );
        exec(
            &mut h,
            doc,
            json!({"cmd": "preview-set", "command": {
            "cmd": "apply-adjustment", "id": layer, "adjustment": {"type": "invert"}}}),
        );
        exec(&mut h, doc, json!({"cmd": "preview-cancel"}));
        assert_eq!(
            h.info(doc).expect("info")["history"]["labels"],
            json!(["Levels"])
        );
        let c = h.sample_color(doc, 10, 10, 0, true, None).expect("sample");
        assert!(c[0] > 0.99, "{c:?}");
        // Previewing a new layer and cancelling restores the layer focus.
        exec(
            &mut h,
            doc,
            json!({"cmd": "preview-begin", "label": "Type"}),
        );
        exec(
            &mut h,
            doc,
            json!({"cmd": "preview-set", "command": {"cmd": "add-shape",
            "shape": {"type": "rectangle", "x": 1.0, "y": 1.0, "w": 10.0, "h": 10.0},
            "fill": {"r": 1.0, "g": 0.0, "b": 0.0, "a": 1.0}, "stroke": null}}),
        );
        assert_ne!(h.info(doc).expect("info")["activeLayer"], layer);
        exec(&mut h, doc, json!({"cmd": "preview-set", "command": null}));
        assert_eq!(
            h.info(doc).expect("info")["layers"]
                .as_array()
                .map(|a| a.len()),
            Some(1)
        );
        exec(&mut h, doc, json!({"cmd": "preview-cancel"}));
        let info = h.info(doc).expect("info");
        assert_eq!(info["activeLayer"], layer);
        assert_eq!(info["layers"].as_array().map(|a| a.len()), Some(1));
    }

    #[test]
    fn double_option_fields_distinguish_null_from_absent() {
        use super::commands::Command;
        let c: Command =
            serde_json::from_value(json!({"cmd": "edit-text", "id": 1, "box_width": null}))
                .expect("parse");
        assert!(matches!(
            c,
            Command::EditText {
                box_width: Some(None),
                ..
            }
        ));
        let c: Command =
            serde_json::from_value(json!({"cmd": "edit-text", "id": 1})).expect("parse");
        assert!(matches!(
            c,
            Command::EditText {
                box_width: None,
                ..
            }
        ));
        let c: Command =
            serde_json::from_value(json!({"cmd": "edit-shape", "id": 1, "fill": null}))
                .expect("parse");
        assert!(matches!(
            c,
            Command::EditShape {
                fill: Some(None),
                stroke: None,
                ..
            }
        ));
    }

    #[test]
    fn invalid_commands_fail_cleanly() {
        let mut h = EngineHost::new();
        let doc = h.create_document("X", 10, 10, None, None).expect("doc");
        let bad = [
            json!({"cmd": "set-layer-props", "id": 1, "props": {"opacity": 2.0}}),
            json!({"cmd": "apply-filter", "id": 999, "filter": {"type": "gaussian-blur", "radius": 1.0}}),
            json!({"cmd": "image-size", "width": 0, "height": 10}),
            json!({"cmd": "stroke-add", "points": []}),
            json!({"cmd": "crop", "rect": {"x": 0, "y": 0, "w": 0, "h": 0}}),
        ];
        for b in bad {
            let cmd = serde_json::from_value(b.clone()).expect("parse");
            assert!(h.execute(doc, cmd).is_err(), "{b}");
        }
        assert!(
            serde_json::from_value::<super::commands::Command>(json!({"cmd": "format-hard-drive"}))
                .is_err()
        );
        assert_eq!(
            h.info(doc).expect("info")["history"]["labels"]
                .as_array()
                .map(|a| a.len()),
            Some(0)
        );
    }
    #[test]
    fn camera_raw_filter_from_the_web_settings() {
        let mut h = EngineHost::new();
        let doc = h.create_document("C", 64, 48, None, None).expect("doc");
        let layer = h.info(doc).expect("info")["activeLayer"].clone();
        exec(
            &mut h,
            doc,
            json!({"cmd": "fill", "id": layer, "source": {"type": "color", "color": {"r": 0.5, "g": 0.5, "b": 0.5, "a": 1.0}}}),
        );
        // The settings object as the web app builds it.
        let wheel = json!({"hue": 0, "saturation": 0, "luminance": 0});
        let filter = json!({
            "type": "camera-raw",
            "temperature": 0, "tint": 0, "exposure": 1, "contrast": 0, "highlights": 0,
            "shadows": 0, "whites": 0, "blacks": 0, "texture": 0, "clarity": 10,
            "dehaze": 20, "vibrance": 0, "saturation": 0,
            "hsl": [[0, 0, 0], [0, 0, 0], [0, 0, 0], [0, 0, 0], [0, 0, 0], [0, 0, 0], [0, 0, 0], [0, 0, 0]],
            "grading": {"shadows": wheel, "midtones": wheel, "highlights": wheel, "global": wheel,
                "blending": 50, "balance": 0},
            "sharpening": {"amount": 0, "radius": 1, "detail": 25, "masking": 0},
            "noiseReduction": 0, "colorNoiseReduction": 0,
            "vignette": {"amount": -50, "midpoint": 50, "roundness": 0, "feather": 50, "highlights": 0}
        });
        exec(
            &mut h,
            doc,
            json!({"cmd": "apply-filter", "id": layer, "filter": filter}),
        );
        assert_eq!(
            h.info(doc).expect("info")["history"]["labels"]
                .as_array()
                .and_then(|l| l.last())
                .cloned(),
            Some(json!("Camera Raw Filter"))
        );
        let center = h.sample_color(doc, 32, 24, 0, true, None).expect("sample");
        let corner = h.sample_color(doc, 0, 0, 0, true, None).expect("sample");
        assert!(center[0] > 0.6, "one stop brighter: {center:?}");
        assert!(
            corner[0] < center[0] - 0.05,
            "vignette: {corner:?} vs {center:?}"
        );
        // Out-of-range values are refused.
        let mut bad = filter.clone();
        bad["exposure"] = json!(12);
        let cmd =
            serde_json::from_value(json!({"cmd": "apply-filter", "id": layer, "filter": bad}))
                .expect("cmd");
        assert!(h.execute(doc, cmd).is_err());
    }

    #[test]
    fn registered_assets_drive_brushes_and_fills() {
        let mut h = EngineHost::new();
        let doc = h
            .create_document("t", 100, 60, None, Some(engine_core::pixel::Rgba::WHITE))
            .expect("doc");
        let layer = h.info(doc).expect("info")["activeLayer"].clone();
        // A full 4×4 tip and a 1×1 pattern.
        h.register_brush_tip("tip", 4, 4, vec![255; 16])
            .expect("tip");
        h.register_pattern("blue", 1, 1, vec![0, 0, 255, 255])
            .expect("pattern");
        assert!(h.has_asset(super::host::AssetKind::BrushTip, "tip"));
        assert!(!h.has_asset(super::host::AssetKind::Pattern, "tip"));
        let stroke = json!({"cmd": "stroke-begin", "layer": layer, "params": {
            "tip": {"diameter": 8, "hardness": 1, "sampled": "tip"},
            "opacity": 1, "flow": 1, "color": {"r": 1, "g": 0, "b": 0, "a": 1},
            "kind": {"type": "pattern-stamp", "pattern": "blue"},
        }});
        exec(&mut h, doc, stroke.clone());
        exec(
            &mut h,
            doc,
            json!({"cmd": "stroke-add", "points": [{"x": 20, "y": 20}]}),
        );
        exec(&mut h, doc, json!({"cmd": "stroke-end"}));
        let px = h.sample_color(doc, 20, 20, 0, true, None).expect("sample");
        assert_eq!(px, [0.0, 0.0, 1.0, 1.0]);
        // An unknown key fails before the stroke starts.
        let mut missing = stroke;
        missing["params"]["tip"]["sampled"] = json!("gone");
        let cmd = serde_json::from_value(missing).expect("cmd");
        assert!(h.execute(doc, cmd).is_err());
        // Magic Eraser removes the white area around the click.
        exec(
            &mut h,
            doc,
            json!({"cmd": "magic-erase", "id": layer, "x": 90, "y": 50, "options": {
                "tolerance": 10, "contiguous": true, "anti_alias": false, "sample_merged": false,
                "opacity": 1, "background": {"r": 1, "g": 1, "b": 1, "a": 1},
            }}),
        );
        let px = h.sample_color(doc, 90, 50, 0, true, None).expect("sample");
        assert_eq!(px[3], 0.0);
        let info = h.info(doc).expect("info");
        let states = info["history"]["states"].as_array().map(|a| a.len());
        let labels = info["history"]["labels"].as_array().map(|a| a.len());
        assert_eq!(states, labels.map(|n| n + 1));
        // Define Brush Preset and Define Pattern read the merged image.
        let (rect, px) = h.selection_pixels(doc, 5000).expect("pixels");
        assert_eq!((rect.w, rect.h, px.len()), (100, 60, 100 * 60 * 4));
        assert_eq!(&px[(20 * 100 + 20) * 4..][..4], &[0, 0, 255, 255]);
        assert!(h.selection_pixels(doc, 50).is_err());
    }

    #[test]
    fn proof_colors_gamut_warning_and_cmyk_export() {
        let mut h = EngineHost::new();
        let red = engine_core::pixel::Rgba::new(1.0, 0.0, 0.0, 1.0);
        let doc = h.create_document("p", 16, 8, None, Some(red)).expect("doc");
        let frame = |h: &mut EngineHost| {
            let mut view = engine_render::ViewState::fit(16, 8, 16, 8);
            view.zoom = 1.0;
            let mut out = vec![0u8; 16 * 8 * 4];
            h.render(doc, &view, &mut out).expect("render");
            [out[0], out[1], out[2]]
        };
        assert_eq!(frame(&mut h), [255, 0, 0]);
        // Proofs and readouts need a profile; RGB profiles are refused.
        let on = crate::proof::ProofView {
            colors: true,
            ..Default::default()
        };
        assert!(h.set_proof(doc, on).is_err());
        assert_eq!(h.cmyk_of(doc, [1.0, 0.0, 0.0]).expect("readout"), None);
        let lab = h.lab_of(doc, [1.0, 0.0, 0.0]).expect("lab");
        assert!(
            (lab[0] - 53.24).abs() < 0.2 && lab[1] > 79.0 && lab[2] > 66.0,
            "{lab:?}"
        );
        // Without a Proof Setup profile, CMYK Color mode still returns analytical ink readouts.
        exec(
            &mut h,
            doc,
            json!({"cmd": "convert-mode", "mode": {"type": "cmyk"}}),
        );
        let analytical = h
            .cmyk_of(doc, [0.88, 0.12, 0.04])
            .expect("cmyk readout")
            .expect("in cmyk mode");
        assert!(analytical[0] < 0.05 && analytical[1] > 0.9 && analytical[2] > 0.9);
        exec(&mut h, doc, json!({"cmd": "undo"}));
        let srgb = engine_color::icc::profile_bytes(engine_color::ColorSpace::Srgb).expect("icc");
        assert!(h.set_proof_profile(&srgb).is_err());
        let cmyk = engine_color::cmyk::testing::cmyk_profile();
        assert_eq!(h.set_proof_profile(&cmyk).expect("profile"), "Test press");

        // Saturated red is beyond the press: the proof is duller, and the
        // gamut warning paints it gray.
        h.set_proof(doc, on).expect("proof");
        let proofed = frame(&mut h);
        assert!(proofed[0] < 250 && proofed[1] > 20, "{proofed:?}");
        h.set_proof(
            doc,
            crate::proof::ProofView {
                gamut: true,
                ..Default::default()
            },
        )
        .expect("gamut");
        assert_eq!(frame(&mut h), [128, 128, 128]);
        h.set_proof(doc, crate::proof::ProofView::default())
            .expect("off");
        assert_eq!(frame(&mut h), [255, 0, 0]);

        // Readouts: red takes magenta and yellow, no cyan.
        let ink = h
            .cmyk_of(doc, [1.0, 0.0, 0.0])
            .expect("readout")
            .expect("profile");
        assert!(ink[0] < 0.05 && ink[1] > 0.8 && ink[2] > 0.8, "{ink:?}");

        // CMYK TIFF and PSD with the profile; other formats are refused.
        let opts = |v: serde_json::Value| -> super::ExportOptions {
            serde_json::from_value(v).expect("opts")
        };
        let tiff = h
            .export(
                doc,
                &opts(
                    json!({"format": "tiff", "cmyk": "relative-colorimetric", "embed_icc": true}),
                ),
            )
            .expect("tiff");
        assert_eq!(&tiff.bytes[..4], b"II*\0");
        assert!(
            tiff.bytes
                .windows(cmyk.len().min(64))
                .any(|w| w == &cmyk[..64])
        );
        let psd = h
            .export(doc, &opts(json!({"format": "psd", "cmyk": "perceptual"})))
            .expect("psd");
        // Version 1, 4 channels, 16 × 8, 8 bits, mode 4 (CMYK).
        assert_eq!(&psd.bytes[..6], b"8BPS\0\x01");
        assert_eq!(u16::from_be_bytes([psd.bytes[12], psd.bytes[13]]), 4);
        assert_eq!(u16::from_be_bytes([psd.bytes[22], psd.bytes[23]]), 8);
        assert_eq!(u16::from_be_bytes([psd.bytes[24], psd.bytes[25]]), 4);
        let psd16 = h
            .export(
                doc,
                &opts(json!({"format": "psd", "cmyk": "relative-colorimetric", "depth": "u16"})),
            )
            .expect("psd16");
        assert_eq!(u16::from_be_bytes([psd16.bytes[22], psd16.bytes[23]]), 16);
        assert!(
            h.export(doc, &opts(json!({"format": "png", "cmyk": "perceptual"})))
                .is_err()
        );
        // Without a profile, proofs are off and CMYK export is refused.
        h.set_proof(doc, on).expect("proof");
        h.clear_proof_profile();
        assert_eq!(frame(&mut h), [255, 0, 0]);
        assert!(
            h.export(doc, &opts(json!({"format": "tiff", "cmyk": "perceptual"})))
                .is_err()
        );
    }

    #[test]
    fn image_modes_open_convert_and_export() {
        let mut h = EngineHost::new();
        let export = |h: &mut EngineHost, doc: u32, v: serde_json::Value| {
            let o: super::ExportOptions = serde_json::from_value(v).expect("opts");
            h.export(doc, &o).expect("export")
        };
        let red = engine_core::pixel::Rgba::new(1.0, 0.0, 0.0, 1.0);
        let doc = h.create_document("m", 8, 4, None, Some(red)).expect("doc");
        exec(
            &mut h,
            doc,
            json!({"cmd": "convert-mode", "mode": {"type": "grayscale"}}),
        );
        assert_eq!(
            h.info(doc).expect("info")["mode"],
            json!({"type": "grayscale"})
        );
        let png = export(&mut h, doc, json!({"format": "png", "embed_icc": true}));
        // A gray PNG (color type 0) with a gray profile.
        assert_eq!(png.bytes[25], 0);
        let (gray, _) = h
            .open_image(&png.bytes, "gray.png", crate::color::ProfilePolicy::Convert)
            .expect("open gray");
        assert_eq!(
            h.info(gray).expect("info")["mode"],
            json!({"type": "grayscale"})
        );
        let px = h.sample_color(gray, 1, 1, 0, true, None).expect("sample");
        assert!(
            (px[0] - 127.0 / 255.0).abs() < 1.5 / 255.0 && px[0] == px[1],
            "{px:?}"
        );
        // Duotone inks show in exports; the PSD is gray.
        exec(
            &mut h,
            doc,
            json!({"cmd": "convert-mode", "mode": {"type": "duotone", "inks": [
                {"name": "Blue", "color": [0, 0, 1], "curve": [[0, 0], [1, 1]]}]}}),
        );
        let png = export(&mut h, doc, json!({"format": "png"}));
        let img = engine_codecs::decode(&png.bytes, &engine_codecs::DecodeLimits::default())
            .expect("decode");
        let engine_codecs::Pixels::U8(v) = img.pixels else {
            panic!("depth")
        };
        assert!(v[2] == 255 && v[0] < v[2] && v[0] == v[1], "{:?}", &v[..4]);
        let psd = export(&mut h, doc, json!({"format": "psd"}));
        assert!(psd.warnings.iter().any(|w| w.contains("Duotone")));
        // RGB → Indexed: a palette PNG and GIF; reopening keeps the mode.
        exec(
            &mut h,
            doc,
            json!({"cmd": "convert-mode", "mode": {"type": "rgb"}}),
        );
        let idx = json!({"cmd": "convert-mode", "mode": {"type": "indexed", "palette": "exact"}});
        exec(&mut h, doc, idx);
        let info = h.info(doc).expect("info");
        assert_eq!(info["mode"]["type"], json!("indexed"));
        assert_eq!(info["mode"]["palette"].as_array().map(Vec::len), Some(1));
        let cmd = serde_json::from_value(json!({"cmd": "set-depth", "depth": "u16"})).expect("cmd");
        assert!(h.execute(doc, cmd).is_err());
        let png = export(&mut h, doc, json!({"format": "png"}));
        assert_eq!(png.bytes[25], 3);
        let (reopened, _) = h
            .open_image(&png.bytes, "i.png", crate::color::ProfilePolicy::Convert)
            .expect("open");
        assert_eq!(
            h.info(reopened).expect("info")["mode"]["type"],
            json!("indexed")
        );
        let gif = export(&mut h, doc, json!({"format": "gif"}));
        assert!(
            gif.warnings.iter().all(|w| !w.contains("quantized")),
            "{:?}",
            gif.warnings
        );
        exec(
            &mut h,
            doc,
            json!({"cmd": "set-color-table", "palette": [[0, 255, 0]]}),
        );
        let px = h.sample_color(doc, 1, 1, 0, true, None).expect("sample");
        assert_eq!(px, [0.0, 1.0, 0.0, 1.0]);
        // Everything undoes back to the red RGB image.
        for _ in 0..5 {
            exec(&mut h, doc, json!({"cmd": "undo"}));
        }
        assert_eq!(h.info(doc).expect("info")["mode"], json!({"type": "rgb"}));
        let px = h.sample_color(doc, 1, 1, 0, true, None).expect("sample");
        assert_eq!(px, [1.0, 0.0, 0.0, 1.0]);
    }

    #[test]
    fn apply_image_and_calculations_read_other_documents() {
        let mut h = EngineHost::new();
        let red = engine_core::pixel::Rgba::new(1.0, 0.0, 0.0, 1.0);
        let a = h.create_document("a", 20, 10, None, Some(red)).expect("a");
        let b = h
            .create_document("b", 20, 10, None, Some(engine_core::pixel::Rgba::WHITE))
            .expect("b");
        let layer = h.info(b).expect("info")["activeLayer"].clone();
        // Multiply a's merged image into b: b turns red.
        exec(
            &mut h,
            b,
            json!({"cmd": "apply-image", "id": layer, "source": {"doc": a, "channel": "rgb"},
                "options": {"blend": "multiply", "opacity": 1}}),
        );
        let px = h.sample_color(b, 5, 5, 0, true, None).expect("sample");
        assert_eq!(px, [1.0, 0.0, 0.0, 1.0]);
        // Calculations: a's red channel, subtracted from b's green (0):
        // nothing remains; with offset 255 everything is white.
        let r = exec(
            &mut h,
            b,
            json!({"cmd": "calculations",
                "source1": {"doc": a, "channel": "red"},
                "source2": {"channel": "green"},
                "options": {"blend": "subtract", "opacity": 1, "offset": 255},
                "result": "new-channel"}),
        );
        let ch = r["value"].as_u64().expect("channel id") as u32;
        let info = h.info(b).expect("info");
        assert!(
            info["channels"]
                .as_array()
                .expect("channels")
                .iter()
                .any(|c| c["id"] == ch)
        );
        let spec = engine_tools::calc::CalcOptions {
            blend: engine_tools::calc::CalcBlend::Mode(engine_core::blend::BlendMode::Screen),
            opacity: 1.0,
            scale: 1.0,
            offset: 0.0,
        };
        let src = |doc, channel| crate::commands::ImageSource {
            doc: Some(doc),
            layer: None,
            channel,
            invert: false,
        };
        use engine_tools::calc::SourceChannel;
        let d = h
            .calculations_document(
                b,
                &src(a, SourceChannel::Blue),
                &src(b, SourceChannel::Red),
                None,
                spec,
            )
            .expect("new document");
        let px = h.sample_color(d, 3, 3, 0, true, None).expect("sample");
        assert_eq!(px, [1.0, 1.0, 1.0, 1.0]);
        // Sources must be the size of the target.
        let small = h.create_document("s", 5, 5, None, None).expect("s");
        let cmd = serde_json::from_value(json!({"cmd": "apply-image", "id": layer,
            "source": {"doc": small, "channel": "rgb"}, "options": {"blend": "normal", "opacity": 1}}))
        .expect("cmd");
        assert!(h.execute(b, cmd).is_err());
        // Previews read the source before the previous preview: inverted
        // green (0 → 1) stays white when set twice.
        exec(
            &mut h,
            b,
            json!({"cmd": "preview-begin", "label": "Apply Image"}),
        );
        let set = json!({"cmd": "preview-set", "command": {"cmd": "apply-image", "id": layer,
            "source": {"channel": "green", "invert": true}, "options": {"blend": "normal", "opacity": 1}}});
        exec(&mut h, b, set.clone());
        exec(&mut h, b, set);
        let px = h.sample_color(b, 5, 5, 0, true, None).expect("sample");
        assert_eq!(px, [1.0, 1.0, 1.0, 1.0]);
        exec(&mut h, b, json!({"cmd": "preview-cancel"}));
        let px = h.sample_color(b, 5, 5, 0, true, None).expect("sample");
        assert_eq!(px, [1.0, 0.0, 0.0, 1.0]);
        // Trimming an empty document would remove everything.
        let trim = serde_json::from_value(json!({"cmd": "trim", "basis": "transparent",
            "sides": {"top": true, "bottom": true, "left": true, "right": true}}))
        .expect("cmd");
        assert!(h.execute(small, trim).is_err());
    }

    #[test]
    fn path_commands_edit_paths_and_vector_masks() {
        use crate::commands::PathRef;
        use engine_render::composite::{CompositeOptions, composite_region};
        let mut h = EngineHost::new();
        let doc = h
            .create_document("P", 100, 80, None, Some(engine_core::pixel::Rgba::WHITE))
            .expect("doc");
        let art = exec(&mut h, doc, json!({"cmd": "new-layer", "name": "Art"}))["value"].clone();
        let red = json!({"type": "color", "color": {"r": 1.0, "g": 0.0, "b": 0.0, "a": 1.0}});
        exec(
            &mut h,
            doc,
            json!({"cmd": "fill", "id": art, "source": red}),
        );
        let rgb = |h: &EngineHost, x: i32, y: i32| {
            let d = &h.doc(doc).expect("doc").doc;
            let img = composite_region(d, d.canvas_rect(), &CompositeOptions::default())
                .expect("composite");
            let p = img.get(x, y);
            [p[0], p[1], p[2]].map(|v| (v * 255.0).round() as u8)
        };
        let data = |h: &EngineHost, r: PathRef| {
            crate::paths::resolve(&h.doc(doc).expect("doc").doc, &r).expect("path")
        };
        let paths = |h: &EngineHost| h.info(doc).expect("info")["paths"].clone();

        // Make Work Path from a rectangular selection.
        exec(
            &mut h,
            doc,
            json!({"cmd": "select", "shape": {"type": "rect", "x": 10.0, "y": 10.0, "w": 40.0, "h": 30.0}}),
        );
        let work = exec(
            &mut h,
            doc,
            json!({"cmd": "selection-to-path", "tolerance": 1.0}),
        )["value"]
            .as_u64()
            .expect("id") as u32;
        assert_eq!(
            paths(&h),
            json!([{"id": work, "name": "Work Path", "work": true, "subpaths": 1}])
        );
        // The corners of the selection, exactly.
        let mut pts: Vec<(f32, f32)> = data(&h, PathRef::Doc(work))
            .commands
            .iter()
            .filter_map(|c| match c {
                engine_document::layer::PathCmd::MoveTo { x, y }
                | engine_document::layer::PathCmd::LineTo { x, y } => Some((*x, *y)),
                _ => None,
            })
            .collect();
        pts.sort_by(|a, b| a.partial_cmp(b).expect("finite"));
        pts.dedup();
        assert_eq!(
            pts,
            [(10.0, 10.0), (10.0, 40.0), (50.0, 10.0), (50.0, 40.0)]
        );
        // Save Path, Duplicate Path, Move Path.
        exec(
            &mut h,
            doc,
            json!({"cmd": "rename-path", "path": work, "name": "Box"}),
        );
        let dup =
            exec(&mut h, doc, json!({"cmd": "duplicate-path", "path": work}))["value"].clone();
        exec(
            &mut h,
            doc,
            json!({"cmd": "move-path", "path": dup, "index": 0}),
        );
        let p = paths(&h);
        assert_eq!(
            (
                p[0]["name"].clone(),
                p[1]["name"].clone(),
                p[1]["work"].clone()
            ),
            (json!("Box copy"), json!("Box"), json!(false))
        );
        // A pen drawing without a path id becomes the new work path.
        let tri = exec(
            &mut h,
            doc,
            json!({"cmd": "set-path", "data": {"commands": [
                {"op": "move-to", "x": 60.0, "y": 10.0}, {"op": "line-to", "x": 95.0, "y": 70.0},
                {"op": "line-to", "x": 60.0, "y": 70.0}, {"op": "close"}], "ops": ["combine"]}}),
        )["value"]
            .clone();
        assert_eq!(paths(&h).as_array().map(|a| a.len()), Some(3));
        assert_eq!(paths(&h)[2]["work"], json!(true));

        // Load as a selection: the box.
        exec(&mut h, doc, json!({"cmd": "deselect"}));
        exec(
            &mut h,
            doc,
            json!({"cmd": "path-to-selection", "source": {"doc": work}}),
        );
        let sel = h
            .mask_image(doc, None, IRect::new(0, 0, 100, 80), 100, 80)
            .expect("sel");
        assert_eq!((sel[20 * 100 + 20], sel[60 * 100 + 70]), (255, 0));
        exec(&mut h, doc, json!({"cmd": "deselect"}));

        // A vector mask from the box hides the layer outside it.
        exec(
            &mut h,
            doc,
            json!({"cmd": "add-vector-mask", "id": art, "mask": {"path": {"doc": work}}}),
        );
        let layer = h.info(doc).expect("info")["layers"]
            .as_array()
            .and_then(|l| l.iter().find(|x| x["id"] == art).cloned())
            .expect("layer");
        assert_eq!(layer["vectorMask"]["subpaths"], json!(1));
        assert_eq!(
            (rgb(&h, 20, 20), rgb(&h, 70, 60)),
            ([255, 0, 0], [255, 255, 255])
        );
        // Inverted, and then a second mask is refused.
        exec(
            &mut h,
            doc,
            json!({"cmd": "set-vector-mask", "id": art, "invert": true}),
        );
        assert_eq!(
            (rgb(&h, 20, 20), rgb(&h, 70, 60)),
            ([255, 255, 255], [255, 0, 0])
        );
        let again = serde_json::from_value(
            json!({"cmd": "add-vector-mask", "id": art, "mask": "reveal-all"}),
        )
        .expect("cmd");
        assert!(h.execute(doc, again).is_err());
        // The vector mask's path is editable as a path.
        assert_eq!(
            data(
                &h,
                PathRef::VectorMask(engine_core::LayerId(art.as_u64().expect("id")))
            )
            .subpath_count(),
            1
        );
        exec(
            &mut h,
            doc,
            json!({"cmd": "set-vector-mask", "id": art, "invert": false}),
        );

        // Fill Path paints the triangle (blue); inside the box it shows.
        let blue = json!({"type": "color", "color": {"r": 0.0, "g": 0.0, "b": 1.0, "a": 1.0}});
        exec(
            &mut h,
            doc,
            json!({"cmd": "fill-path", "source": {"doc": tri}, "id": art, "fill": blue}),
        );
        let d = &h.doc(doc).expect("doc").doc;
        let layer_px = |x: i32, y: i32| match &d
            .layer(engine_core::LayerId(art.as_u64().expect("id")))
            .expect("layer")
            .kind
        {
            engine_document::LayerKind::Raster(r) => r.pixels.pixel(x, y),
            _ => panic!("raster"),
        };
        assert!(layer_px(70, 60).b > 0.99 && layer_px(20, 20).r > 0.99);
        // Stroke Path paints along the box's outline only.
        exec(
            &mut h,
            doc,
            json!({"cmd": "stroke-path", "source": {"doc": work}, "id": art, "params": {
                "tip": {"diameter": 4.0, "hardness": 1.0}, "opacity": 1.0, "flow": 1.0,
                "color": {"r": 0.0, "g": 1.0, "b": 0.0, "a": 1.0}, "kind": {"type": "paint"}}}),
        );
        assert_eq!(
            (rgb(&h, 10, 25), rgb(&h, 30, 25)),
            ([0, 255, 0], [255, 0, 0])
        );

        // Rasterize Vector Mask: the same pixels, now from a layer mask.
        let before = rgb(&h, 70, 60);
        exec(
            &mut h,
            doc,
            json!({"cmd": "rasterize-vector-mask", "id": art}),
        );
        let layer = h.info(doc).expect("info")["layers"]
            .as_array()
            .and_then(|l| l.iter().find(|x| x["id"] == art).cloned())
            .expect("layer");
        assert!(layer["vectorMask"].is_null() && !layer["mask"].is_null());
        assert_eq!(rgb(&h, 70, 60), before);

        // Undo brings the vector mask back; paths undo with the rest.
        exec(&mut h, doc, json!({"cmd": "undo"}));
        let layer = h.info(doc).expect("info")["layers"]
            .as_array()
            .and_then(|l| l.iter().find(|x| x["id"] == art).cloned())
            .expect("layer");
        assert!(!layer["vectorMask"].is_null());
        exec(&mut h, doc, json!({"cmd": "delete-path", "path": dup}));
        assert_eq!(paths(&h).as_array().map(|a| a.len()), Some(2));
        exec(&mut h, doc, json!({"cmd": "undo"}));
        assert_eq!(paths(&h).as_array().map(|a| a.len()), Some(3));
        // Bad input is refused.
        for bad in [
            json!({"cmd": "rename-path", "path": work, "name": ""}),
            json!({"cmd": "delete-path", "path": 999}),
            json!({"cmd": "selection-to-path", "tolerance": 50.0}),
            json!({"cmd": "set-path", "data": {"commands": [{"op": "line-to", "x": 1.0, "y": 1.0}]}}),
        ] {
            let c = serde_json::from_value(bad.clone()).expect("cmd");
            assert!(h.execute(doc, c).is_err(), "{bad} was accepted");
        }
    }

    #[test]
    fn layer_comps_and_alignment_commands() {
        let mut h = EngineHost::new();
        let doc = h.create_document("C", 100, 80, None, None).expect("doc");
        let mut ids = Vec::new();
        for (x, w) in [(5.0, 10.0), (60.0, 20.0), (30.0, 6.0)] {
            let id = exec(&mut h, doc, json!({"cmd": "new-layer"}))["value"].clone();
            exec(
                &mut h,
                doc,
                json!({"cmd": "select", "shape": {"type": "rect", "x": x, "y": 10.0, "w": w, "h": 10.0}}),
            );
            exec(
                &mut h,
                doc,
                json!({"cmd": "fill", "id": id, "source": {"type": "color", "color": {"r": 0.0, "g": 0.0, "b": 0.0, "a": 1.0}}}),
            );
            exec(&mut h, doc, json!({"cmd": "deselect"}));
            ids.push(id);
        }
        let bounds = |h: &EngineHost, id: &serde_json::Value| {
            let d = &h.doc(doc).expect("doc").doc;
            engine_tools::align::layer_bounds(d, engine_core::LayerId(id.as_u64().expect("id")))
                .expect("bounds")
        };
        let comp = exec(
            &mut h,
            doc,
            json!({"cmd": "new-layer-comp", "comment": "start"}),
        )["value"]
            .clone();
        let info = h.info(doc).expect("info");
        assert_eq!(info["layerComps"][0]["name"], "Layer Comp 1");
        assert_eq!(info["layerComps"][0]["missing"], 0);
        // Align, distribute, hide a layer; the comp brings it all back.
        exec(
            &mut h,
            doc,
            json!({"cmd": "align-layers", "ids": ids, "edge": "left"}),
        );
        assert_eq!(
            ids.iter().map(|i| bounds(&h, i).x).collect::<Vec<_>>(),
            [5, 5, 5]
        );
        exec(
            &mut h,
            doc,
            json!({"cmd": "align-layers", "ids": [ids[1]], "to": "canvas", "edge": "right"}),
        );
        assert_eq!(bounds(&h, &ids[1]).right(), 100);
        exec(
            &mut h,
            doc,
            json!({"cmd": "distribute-layers", "ids": ids, "how": "horizontal-center"}),
        );
        exec(
            &mut h,
            doc,
            json!({"cmd": "set-layer-props", "id": ids[2], "props": {"visible": false}}),
        );
        exec(
            &mut h,
            doc,
            json!({"cmd": "apply-layer-comp", "comp": comp}),
        );
        assert_eq!(
            ids.iter().map(|i| bounds(&h, i).x).collect::<Vec<_>>(),
            [5, 60, 30]
        );
        let info = h.info(doc).expect("info");
        let visible = |info: &serde_json::Value, id: &serde_json::Value| {
            info["layers"]
                .as_array()
                .and_then(|l| l.iter().find(|x| x["id"] == *id))
                .map(|l| l["visible"].clone())
        };
        assert_eq!(visible(&info, &ids[2]), Some(json!(true)));
        // Options, duplicate, move, update and delete.
        exec(
            &mut h,
            doc,
            json!({"cmd": "set-layer-comp", "comp": comp, "name": "Start", "position": false}),
        );
        let dup = exec(
            &mut h,
            doc,
            json!({"cmd": "duplicate-layer-comp", "comp": comp}),
        )["value"]
            .clone();
        exec(
            &mut h,
            doc,
            json!({"cmd": "move-layer-comp", "comp": dup, "index": 0}),
        );
        let info = h.info(doc).expect("info");
        assert_eq!(
            (
                info["layerComps"][0]["name"].clone(),
                info["layerComps"][1]["position"].clone()
            ),
            (json!("Start copy"), json!(false))
        );
        exec(
            &mut h,
            doc,
            json!({"cmd": "set-layer-props", "id": ids[0], "props": {"visible": false}}),
        );
        exec(
            &mut h,
            doc,
            json!({"cmd": "update-layer-comp", "comp": dup}),
        );
        exec(
            &mut h,
            doc,
            json!({"cmd": "set-layer-props", "id": ids[0], "props": {"visible": true}}),
        );
        exec(&mut h, doc, json!({"cmd": "apply-layer-comp", "comp": dup}));
        assert_eq!(
            visible(&h.info(doc).expect("info"), &ids[0]),
            Some(json!(false))
        );
        exec(
            &mut h,
            doc,
            json!({"cmd": "delete-layers", "ids": [ids[1]]}),
        );
        assert_eq!(h.info(doc).expect("info")["layerComps"][1]["missing"], 1);
        exec(
            &mut h,
            doc,
            json!({"cmd": "delete-layer-comp", "comp": comp}),
        );
        assert_eq!(
            h.info(doc).expect("info")["layerComps"]
                .as_array()
                .map(|a| a.len()),
            Some(1)
        );
        exec(&mut h, doc, json!({"cmd": "undo"}));
        assert_eq!(
            h.info(doc).expect("info")["layerComps"]
                .as_array()
                .map(|a| a.len()),
            Some(2)
        );
        for bad in [
            json!({"cmd": "apply-layer-comp", "comp": 99}),
            json!({"cmd": "set-layer-comp", "comp": comp, "name": " "}),
            json!({"cmd": "distribute-layers", "ids": [ids[0], ids[2]], "how": "left"}),
            json!({"cmd": "align-layers", "ids": [ids[0]], "edge": "top"}),
        ] {
            let c = serde_json::from_value(bad.clone()).expect("cmd");
            assert!(h.execute(doc, c).is_err(), "{bad} was accepted");
        }
    }

    #[test]
    fn artboard_commands() {
        let mut h = EngineHost::new();
        let doc = h.create_document("A", 100, 80, None, None).expect("doc");
        let layer = exec(&mut h, doc, json!({"cmd": "new-layer"}))["value"].clone();
        let board = exec(
            &mut h,
            doc,
            json!({"cmd": "new-artboard", "ids": [layer],
                "artboard": {"rect": {"x": 60, "y": 0, "w": 90, "h": 50}, "background": {"r": 1.0, "g": 1.0, "b": 1.0, "a": 1.0}}}),
        )["value"]
            .clone();
        let info = h.info(doc).expect("info");
        assert_eq!(
            (info["width"].clone(), info["height"].clone()),
            (json!(150), json!(80))
        );
        let l = info["layers"]
            .as_array()
            .and_then(|l| l.iter().find(|x| x["id"] == board))
            .expect("artboard layer");
        assert_eq!(l["name"], "Artboard 1");
        assert_eq!(
            l["artboard"]["rect"],
            json!({"x": 60, "y": 0, "w": 90, "h": 50})
        );
        assert_eq!(l["children"], json!([layer]));
        exec(
            &mut h,
            doc,
            json!({"cmd": "set-artboard", "id": board, "artboard": {"rect": {"x": 0, "y": 0, "w": 40, "h": 40}, "background": null}}),
        );
        exec(
            &mut h,
            doc,
            json!({"cmd": "set-artboard", "id": board, "artboard": null}),
        );
        let info = h.info(doc).expect("info");
        assert!(
            info["layers"]
                .as_array()
                .is_some_and(|l| l.iter().all(|x| x["artboard"].is_null()))
        );
        for bad in [
            json!({"cmd": "set-artboard", "id": layer, "artboard": {"rect": {"x": 0, "y": 0, "w": 5, "h": 5}, "background": null}}),
            json!({"cmd": "new-artboard", "artboard": {"rect": {"x": 0, "y": 0, "w": 0, "h": 5}, "background": null}}),
            json!({"cmd": "new-artboard", "artboard": {"rect": {"x": 0, "y": 0, "w": 5, "h": 5}, "background": {"r": 1.0, "g": 1.0, "b": 1.0, "a": 0.5}}}),
        ] {
            let c = serde_json::from_value(bad.clone()).expect("cmd");
            assert!(h.execute(doc, c).is_err(), "{bad} was accepted");
        }
    }

    #[test]
    fn type_commands_paragraph_runs_path_warp_and_outlines() {
        let mut h = EngineHost::new();
        for f in ["Roboto-Regular", "Roboto-Bold"] {
            let path = format!(
                "{}/../../apps/web/public/fonts/{f}.ttf",
                env!("CARGO_MANIFEST_DIR")
            );
            h.register_font(std::fs::read(path).expect("bundled font"))
                .expect("register font");
        }
        let doc = h
            .create_document("Type", 400, 300, None, None)
            .expect("doc");
        let base_style = json!({
            "font_family": "Roboto",
            "font_size": 28.0,
            "color": {"r": 0.0, "g": 0.0, "b": 0.0, "a": 1.0},
            "line_height": 1.2,
            "letter_spacing": 0.0,
            "align": "justify-left",
            "bold": false,
            "italic": false,
            "baseline_shift": 0.0,
            "tracking": 20.0,
            "horizontal_scale": 1.0,
            "vertical_scale": 1.0,
            "kerning": "metrics",
            "caps": "normal",
            "position": "normal",
            "underline": false,
            "strikethrough": false,
            "features": {"ligatures": true, "contextual": true, "discretionary": false, "swash": false, "stylistic": false, "titling": false, "ordinals": false, "fractions": false, "oldstyle": false, "tabular": false, "stylistic_sets": 0},
            "indent_left": 0.0,
            "indent_right": 0.0,
            "indent_first": 10.0,
            "space_before": 0.0,
            "space_after": 6.0
        });
        let mut red_bold = base_style.clone();
        red_bold["bold"] = json!(true);
        red_bold["color"] = json!({"r": 1.0, "g": 0.0, "b": 0.0, "a": 1.0});
        red_bold["caps"] = json!("all");

        let tid = exec(
            &mut h,
            doc,
            json!({
                "cmd": "add-text",
                "text": "The quick brown fox jumps over the lazy dog",
                "style": base_style,
                "origin": [20.0, 20.0],
                "box_width": 180.0,
                "box_height": 42.0,
                "runs": [{"start": 4, "end": 9, "style": red_bold}],
            }),
        )["value"]
            .clone();

        let text_of = |info: &serde_json::Value| {
            info["layers"]
                .as_array()
                .and_then(|ls| ls.iter().find(|l| l["id"] == tid))
                .expect("text layer")["text"]
                .clone()
        };
        let info = h.info(doc).expect("info");
        let t = text_of(&info);
        assert_eq!(t["boxWidth"], json!(180.0));
        assert_eq!(t["boxHeight"], json!(42.0));
        assert_eq!(t["runs"].as_array().map(|a| a.len()), Some(1));
        assert_eq!(t["layout"]["overset"], json!(true));

        // Warp Text preserves box_width/box_height when omitted and records label.
        exec(
            &mut h,
            doc,
            json!({
                "cmd": "edit-text",
                "id": tid,
                "warp": {"style": "arc", "vertical": false, "bend": 0.5, "horizontal_distortion": 0.0, "vertical_distortion": 0.0},
                "label": "Warp Text"
            }),
        );
        let info = h.info(doc).expect("info");
        let t = text_of(&info);
        assert_eq!(t["warp"]["style"], json!("arc"));
        assert_eq!(t["boxHeight"], json!(42.0));
        assert_eq!(
            info["history"]["labels"].as_array().and_then(|a| a.last()),
            Some(&json!("Warp Text"))
        );

        // Clearing box_height removes overset; null warp removes warp.
        exec(
            &mut h,
            doc,
            json!({"cmd": "edit-text", "id": tid, "box_height": null, "warp": null}),
        );
        let t = text_of(&h.info(doc).expect("info"));
        assert!(t["boxHeight"].is_null());
        assert!(t["warp"].is_null());
        assert_eq!(t["layout"]["overset"], json!(false));

        // Put text on a path, then release it.
        exec(
            &mut h,
            doc,
            json!({
                "cmd": "edit-text",
                "id": tid,
                "path": {
                    "path": {
                        "commands": [
                            {"op": "move-to", "x": 20.0, "y": 150.0},
                            {"op": "line-to", "x": 380.0, "y": 150.0}
                        ],
                        "ops": ["combine"]
                    },
                    "offset": 12.0,
                    "flip": true
                }
            }),
        );
        let t = text_of(&h.info(doc).expect("info"));
        assert_eq!(t["path"]["offset"], json!(12.0));
        assert_eq!(t["path"]["flip"], json!(true));
        exec(
            &mut h,
            doc,
            json!({"cmd": "edit-text", "id": tid, "path": null}),
        );
        assert!(text_of(&h.info(doc).expect("info"))["path"].is_null());

        // Create Work Path from glyph outlines.
        let pid =
            exec(&mut h, doc, json!({"cmd": "text-to-work-path", "id": tid}))["value"].clone();
        let info = h.info(doc).expect("info");
        let work = info["paths"]
            .as_array()
            .and_then(|ps| ps.iter().find(|p| p["id"] == pid))
            .expect("work path");
        assert_eq!(work["work"], json!(true));
        assert!(work["subpaths"].as_u64().unwrap_or(0) > 10);

        // Convert to Shape replaces the text layer with a shape layer; undo restores it.
        exec(&mut h, doc, json!({"cmd": "text-to-shape", "id": tid}));
        let info = h.info(doc).expect("info");
        let converted = info["layers"]
            .as_array()
            .and_then(|ls| ls.iter().find(|l| l["id"] == tid))
            .expect("shape layer");
        assert_eq!(converted["kind"], json!("shape"));
        assert!(converted["shape"]["path"].as_array().map_or(0, |a| a.len()) > 20);
        exec(&mut h, doc, json!({"cmd": "undo"}));
        let restored = h.info(doc).expect("info")["layers"]
            .as_array()
            .and_then(|ls| ls.iter().find(|l| l["id"] == tid))
            .expect("restored text layer")
            .clone();
        assert_eq!(restored["kind"], json!("text"));

        // Invalid warp / run / box_height without box_width are rejected.
        for bad in [
            json!({"cmd": "edit-text", "id": tid, "warp": {"style": "arc", "vertical": false, "bend": 2.0, "horizontal_distortion": 0.0, "vertical_distortion": 0.0}}),
            json!({"cmd": "edit-text", "id": tid, "box_width": null, "box_height": 50.0}),
            json!({"cmd": "edit-text", "id": tid, "runs": [{"start": 10, "end": 5, "style": base_style}]}),
        ] {
            let c: super::commands::Command = serde_json::from_value(bad.clone()).expect("cmd");
            // Note: box_width: null clears box_height in edit_text; test add-text for box_height without box_width.
            if bad["box_height"] == json!(50.0) {
                let add_bad: super::commands::Command = serde_json::from_value(json!({
                    "cmd": "add-text",
                    "text": "Hi",
                    "style": base_style,
                    "origin": [0.0, 0.0],
                    "box_width": null,
                    "box_height": 50.0
                }))
                .expect("cmd");
                assert!(h.execute(doc, add_bad).is_err());
            } else {
                assert!(h.execute(doc, c).is_err(), "{bad} was accepted");
            }
        }
    }

    #[test]
    fn warp_and_content_aware_commands() {
        let mut h = EngineHost::new();
        let doc = h
            .create_document("Warp", 160, 120, None, None)
            .expect("doc");
        let layer = exec(&mut h, doc, json!({"cmd": "new-layer"}))["value"].clone();
        // Fill layer with gray background + red block at (30, 30, 24, 24).
        exec(
            &mut h,
            doc,
            json!({"cmd": "fill", "id": layer, "source": {"type": "color", "color": {"r": 0.5, "g": 0.5, "b": 0.5, "a": 1.0}}}),
        );
        exec(
            &mut h,
            doc,
            json!({"cmd": "select", "shape": {"type": "rect", "x": 30.0, "y": 30.0, "w": 24.0, "h": 24.0}}),
        );
        exec(
            &mut h,
            doc,
            json!({"cmd": "fill", "id": layer, "source": {"type": "color", "color": {"r": 1.0, "g": 0.0, "b": 0.0, "a": 1.0}}}),
        );

        // Content-Aware Move relocates the red block +40 px right and heals the hole.
        exec(
            &mut h,
            doc,
            json!({"cmd": "content-aware-move", "id": layer, "dx": 40, "dy": 0, "options": {"mode": "move", "structure": 6, "color": 0}}),
        );
        let moved_sel = h.info(doc).expect("info")["selection"]["bounds"].clone();
        assert_eq!(moved_sel["x"], json!(70));
        exec(&mut h, doc, json!({"cmd": "deselect"}));

        // Content-Aware Scale shrinks layer width from 160 to 120.
        exec(
            &mut h,
            doc,
            json!({"cmd": "content-aware-scale", "id": layer, "width": 120, "height": 120, "amount": 1.0, "protect_skin": false}),
        );
        let scaled_bounds = h.info(doc).expect("info")["layers"]
            .as_array()
            .and_then(|ls| ls.iter().find(|l| l["id"] == layer))
            .expect("layer")["bounds"]
            .clone();
        assert_eq!(scaled_bounds["w"], json!(120));

        // Puppet Warp pins and bends the layer.
        exec(
            &mut h,
            doc,
            json!({
                "cmd": "puppet-warp",
                "id": layer,
                "pins": [
                    {"src": [20.0, 60.0], "dst": [20.0, 60.0], "rotation": 0.0, "depth": 0.0},
                    {"src": [100.0, 60.0], "dst": [100.0, 45.0], "rotation": 5.0, "depth": 0.0}
                ],
                "mode": "normal",
                "density": "fewer"
            }),
        );
        assert_eq!(
            h.info(doc).expect("info")["history"]["labels"]
                .as_array()
                .and_then(|a| a.last()),
            Some(&json!("Puppet Warp"))
        );

        // Perspective Warp applies a single quad homography.
        exec(
            &mut h,
            doc,
            json!({
                "cmd": "perspective-warp",
                "id": layer,
                "src_vertices": [[10.0, 10.0], [110.0, 10.0], [110.0, 110.0], [10.0, 110.0]],
                "dst_vertices": [[15.0, 10.0], [105.0, 15.0], [110.0, 110.0], [10.0, 105.0]],
                "quads": [[0, 1, 2, 3]]
            }),
        );
        assert_eq!(
            h.info(doc).expect("info")["history"]["labels"]
                .as_array()
                .and_then(|a| a.last()),
            Some(&json!("Perspective Warp"))
        );
    }

    #[test]
    fn align_blend_photomerge_and_hdr_commands() {
        let mut h = EngineHost::new();
        let doc = h
            .create_document("Merge", 120, 80, None, None)
            .expect("doc");
        let l1 = exec(&mut h, doc, json!({"cmd": "new-layer", "name": "A"}))["value"].clone();
        let l2 = exec(&mut h, doc, json!({"cmd": "new-layer", "name": "B"}))["value"].clone();

        // Paint matching landmarks on both layers, shifted by (+10, 0) on B.
        for &(layer, dx, shade) in &[(&l1, 0.0, 0.8), (&l2, 10.0, 0.45)] {
            exec(
                &mut h,
                doc,
                json!({"cmd": "fill", "id": layer, "source": {"type": "color", "color": {"r": 0.3 * shade, "g": 0.4 * shade, "b": 0.5 * shade, "a": 1.0}}}),
            );
            for (i, &(x, y)) in [(20.0, 18.0), (50.0, 22.0), (35.0, 48.0), (75.0, 45.0)]
                .iter()
                .enumerate()
            {
                let c = if i % 2 == 0 {
                    json!({"r": shade, "g": 0.1 * shade, "b": 0.1 * shade, "a": 1.0})
                } else {
                    json!({"r": 0.1 * shade, "g": shade, "b": 0.2 * shade, "a": 1.0})
                };
                exec(
                    &mut h,
                    doc,
                    json!({"cmd": "select", "shape": {"type": "rect", "x": x + dx, "y": y, "w": 16.0, "h": 16.0}}),
                );
                exec(
                    &mut h,
                    doc,
                    json!({"cmd": "fill", "id": layer, "source": {"type": "color", "color": c}}),
                );
            }
            exec(&mut h, doc, json!({"cmd": "deselect"}));
        }

        // Auto-Align Layers (Reposition)
        exec(
            &mut h,
            doc,
            json!({"cmd": "auto-align-layers", "ids": [l1, l2], "options": {"projection": "reposition", "expand_canvas": true}}),
        );
        assert_eq!(
            h.info(doc).expect("info")["history"]["labels"]
                .as_array()
                .and_then(|a| a.last()),
            Some(&json!("Auto-Align Layers"))
        );

        // Auto-Blend Layers (Panorama)
        let blended = exec(
            &mut h,
            doc,
            json!({"cmd": "auto-blend-layers", "ids": [l1, l2], "options": {"mode": "panorama", "seamless_tones": true}}),
        )["value"]
            .clone();
        assert!(blended.is_u64());
        exec(&mut h, doc, json!({"cmd": "undo"})); // undo blend
        exec(&mut h, doc, json!({"cmd": "undo"})); // undo align

        // Photomerge (single undo step)
        let pano = exec(
            &mut h,
            doc,
            json!({"cmd": "photomerge", "ids": [l1, l2], "options": {"projection": "auto", "blend": true, "seamless_tones": true}}),
        )["value"]
            .clone();
        assert!(pano.is_u64());
        exec(&mut h, doc, json!({"cmd": "undo"}));

        // Merge to HDR (32-bit float)
        let hdr = exec(
            &mut h,
            doc,
            json!({"cmd": "merge-hdr", "ids": [l1, l2], "options": {"mode": "linear32-bit", "auto_align": false, "remove_ghosts": false}}),
        )["value"]
            .clone();
        assert!(hdr.is_u64());
        assert_eq!(h.info(doc).expect("info")["depth"], json!("f32"));
    }

    #[test]
    fn timeline_commands_and_animated_gif_export() {
        let mut h = EngineHost::new();
        let red = engine_core::pixel::Rgba::new(1.0, 0.0, 0.0, 1.0);
        let doc = h
            .create_document("anim", 32, 24, None, Some(red))
            .expect("doc");
        let l2 = exec(&mut h, doc, json!({"cmd": "new-layer", "name": "Blue"}))["value"]
            .as_u64()
            .expect("l2");
        exec(
            &mut h,
            doc,
            json!({"cmd": "fill", "id": l2, "source": {"type": "color", "color": {"r": 0.0, "g": 0.0, "b": 1.0, "a": 1.0}}}),
        );

        let f1 = exec(
            &mut h,
            doc,
            json!({"cmd": "timeline-add-frame", "delay_ms": 120}),
        )["value"]
            .as_u64()
            .expect("f1") as u32;
        let f2 = exec(
            &mut h,
            doc,
            json!({"cmd": "timeline-duplicate-frame", "frame": f1}),
        )["value"]
            .as_u64()
            .expect("f2") as u32;
        exec(
            &mut h,
            doc,
            json!({"cmd": "set-layer-props", "id": l2, "props": {"opacity": 0.0}}),
        );
        exec(
            &mut h,
            doc,
            json!({"cmd": "timeline-set-delay", "frame": f2, "delay_ms": 200}),
        );
        let mids = exec(
            &mut h,
            doc,
            json!({"cmd": "timeline-tween", "from": f1, "to": f2, "count": 2, "opacity": true, "position": true}),
        )["value"]
            .as_array()
            .expect("mids")
            .len();
        assert_eq!(mids, 2);

        let info = h.info(doc).expect("info");
        assert_eq!(
            info["timeline"]["frames"].as_array().map(|a| a.len()),
            Some(4)
        );

        let opts: super::ExportOptions =
            serde_json::from_value(json!({"format": "gif", "animated": true})).expect("opts");
        let gif = h.export(doc, &opts).expect("export animated gif");
        assert_eq!(gif.mime, "image/gif");
        assert!(gif.bytes.starts_with(b"GIF89a"));
        assert!(gif.bytes.len() > 200);
    }
}
