//! WebGPU presentation (browser only): device acquisition, the canvas
//! surface and per-frame rendering through `engine-gpu`.
//!
//! The GPU holds only data derived from the documents, so any GPU failure
//! is recoverable: the renderer is dropped, `render` reports `gpuError`, and
//! the worker either re-initializes WebGPU or switches to the CPU path.

use crate::{Engine, commands, js_err, parse, to_json};
use engine_gpu::wgpu;
use engine_gpu::{
    FrameTicket, GpuBudget, GpuContext, GpuError, GpuRenderer, GpuRequest, HistogramTicket,
};
use engine_render::ViewState;
use serde_json::{Value, json};
use wasm_bindgen::prelude::*;

fn gpu_err(code: &str, msg: impl std::fmt::Display) -> JsError {
    JsError::new(&json!({"code": code, "message": msg.to_string()}).to_string())
}

/// A WebGPU device that has not been attached to a canvas yet.
#[wasm_bindgen]
pub struct GpuHandle {
    ctx: Option<GpuContext>,
}

#[wasm_bindgen]
impl GpuHandle {
    /// Adapter and limits as JSON.
    pub fn info(&self) -> String {
        self.ctx
            .as_ref()
            .map(|c| serde_json::to_string(&c.info).unwrap_or_default())
            .unwrap_or_else(|| "null".into())
    }
}

/// Requests a WebGPU adapter and device. Rejects with code
/// `gpu_unavailable` when the browser has no usable WebGPU implementation.
#[wasm_bindgen(js_name = requestGpu)]
pub async fn request_gpu() -> Result<GpuHandle, JsError> {
    let ctx = GpuContext::new(GpuRequest::default())
        .await
        .map_err(|e| gpu_err("gpu_unavailable", e))?;
    Ok(GpuHandle { ctx: Some(ctx) })
}

pub struct GpuState {
    pub renderer: GpuRenderer,
    surface: wgpu::Surface<'static>,
    format: wgpu::TextureFormat,
    alpha: wgpu::CompositeAlphaMode,
    size: (u32, u32),
    /// Read-back in flight (the worker processes one request at a time).
    task: Option<Task>,
    /// Set when the work submitted before `gpuIdleBegin` has completed.
    idle: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>,
}

enum Task {
    Histogram {
        doc: u32,
        ticket: HistogramTicket,
    },
    Thumbnail {
        doc: u32,
        ticket: FrameTicket,
        width: u32,
        height: u32,
    },
}

impl GpuState {
    fn configure(&mut self, w: u32, h: u32) {
        self.surface.configure(
            &self.renderer.ctx.device,
            &wgpu::SurfaceConfiguration {
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
                format: self.format,
                color_space: wgpu::SurfaceColorSpace::Auto,
                width: w,
                height: h,
                present_mode: wgpu::PresentMode::Fifo,
                desired_maximum_frame_latency: 2,
                alpha_mode: self.alpha,
                view_formats: Vec::new(),
            },
        );
        self.size = (w, h);
    }
}

impl Engine {
    /// Renders through the GPU; on a device or validation error the GPU is
    /// detached and the error returned in the stats (`gpuError`).
    pub(crate) fn render_gpu(&mut self, doc: u32, view: &ViewState) -> Result<String, JsError> {
        let Some(g) = self.gpu.as_mut() else {
            return Err(gpu_err("gpu_unavailable", "no GPU attached"));
        };
        if g.size != (view.width, view.height) {
            g.configure(view.width, view.height);
        }
        let result = (|| -> Result<Value, GpuError> {
            let frame = match g.surface.get_current_texture() {
                wgpu::CurrentSurfaceTexture::Success(t)
                | wgpu::CurrentSurfaceTexture::Suboptimal(t) => t,
                wgpu::CurrentSurfaceTexture::Timeout | wgpu::CurrentSurfaceTexture::Occluded => {
                    return Ok(json!({"backend": "webgpu", "skipped": true}));
                }
                wgpu::CurrentSurfaceTexture::Outdated | wgpu::CurrentSurfaceTexture::Lost => {
                    g.size = (0, 0);
                    return Ok(json!({"backend": "webgpu", "skipped": true}));
                }
                wgpu::CurrentSurfaceTexture::Validation => {
                    return Err(GpuError::Failed("surface texture validation error".into()));
                }
            };
            let target = frame
                .texture
                .create_view(&wgpu::TextureViewDescriptor::default());
            let lut = self
                .host
                .view_lut(doc, false)
                .map_err(|e| GpuError::Failed(e.to_string()))?;
            g.renderer.set_view_lut(lut);
            let (d, dirty) = self
                .host
                .gpu_frame(doc)
                .map_err(|e| GpuError::Failed(e.to_string()))?;
            g.renderer.invalidate(doc, d, &dirty);
            let stats = g.renderer.render(doc, d, view, &target, g.format)?;
            g.renderer.ctx.queue.present(frame);
            Ok(json!({
                "backend": "webgpu",
                "tiles_composited": stats.gpu_tiles + stats.cpu_tiles,
                "cache_tiles": stats.cache_tiles,
                "gpu": stats,
            }))
        })();
        match result {
            Ok(v) => Ok(v.to_string()),
            Err(e) => {
                self.detach_gpu();
                Ok(json!({"backend": "webgpu", "gpuError": e.to_string()}).to_string())
            }
        }
    }
}

#[wasm_bindgen]
impl Engine {
    /// Attaches a WebGPU device to the viewport canvas. `budget` is the GPU
    /// memory budget in bytes. Returns the renderer description as JSON.
    /// After this call the canvas has a WebGPU context: on failure the
    /// caller must use a new canvas for the 2D (CPU) path.
    #[wasm_bindgen(js_name = attachGpu)]
    pub fn attach_gpu(
        &mut self,
        handle: &mut GpuHandle,
        canvas: web_sys::OffscreenCanvas,
        budget: f64,
    ) -> Result<String, JsError> {
        let ctx = handle
            .ctx
            .take()
            .ok_or_else(|| gpu_err("gpu_unavailable", "GPU handle already used"))?;
        let surface = ctx
            .instance
            .create_surface(wgpu::SurfaceTarget::OffscreenCanvas(canvas))
            .map_err(|e| gpu_err("gpu_unavailable", e))?;
        let caps = surface.get_capabilities(&ctx.adapter);
        // A non-sRGB format: the shader writes display-encoded bytes.
        let format = caps
            .formats
            .iter()
            .copied()
            .find(|f| {
                matches!(
                    f,
                    wgpu::TextureFormat::Bgra8Unorm | wgpu::TextureFormat::Rgba8Unorm
                )
            })
            .ok_or_else(|| gpu_err("gpu_unavailable", "no 8-bit unorm canvas format"))?;
        let alpha = if caps.alpha_modes.contains(&wgpu::CompositeAlphaMode::Opaque) {
            wgpu::CompositeAlphaMode::Opaque
        } else {
            caps.alpha_modes
                .first()
                .copied()
                .unwrap_or(wgpu::CompositeAlphaMode::Auto)
        };
        let total = if budget.is_finite() && budget > 0.0 {
            budget as u64
        } else {
            384 << 20
        };
        let budget = GpuBudget::from_total(total, ctx.max_binding());
        let renderer = GpuRenderer::new(ctx, budget).map_err(|e| gpu_err("gpu_unavailable", e))?;
        let info = json!({
            "renderer": "webgpu",
            "adapter": renderer.info(),
            "budget": budget,
            "format": format!("{format:?}"),
        });
        self.gpu = Some(GpuState {
            renderer,
            surface,
            format,
            alpha,
            size: (0, 0),
            task: None,
            idle: None,
        });
        // Work submitted to a previous device continues on the CPU.
        self.host.gpu_detached();
        self.host.gpu_active = true;
        self.host.reset_gpu_dirty();
        Ok(info.to_string())
    }

    /// Drops the GPU renderer (the CPU caches take over).
    #[wasm_bindgen(js_name = detachGpu)]
    pub fn detach_gpu(&mut self) {
        self.gpu = None;
        self.host.gpu_detached();
        self.host.gpu_active = false;
        self.host.reset_gpu_dirty();
    }

    /// Active GPU renderer state as JSON, or `null`.
    #[wasm_bindgen(js_name = gpuInfo)]
    pub fn gpu_info(&self) -> String {
        match &self.gpu {
            Some(g) => json!({
                "renderer": "webgpu",
                "adapter": g.renderer.info(),
                "budget": g.renderer.budget,
                "allocatedBytes": g.renderer.allocated_bytes(),
                "cacheTiles": g.renderer.cache_tiles(),
                "work": g.renderer.work,
                "format": format!("{:?}", g.format),
            })
            .to_string(),
            None => "null".into(),
        }
    }

    /// True when a GPU renderer is attached but its device was lost or hit
    /// an internal error (the next `render` detaches it and reports why).
    #[wasm_bindgen(js_name = gpuFailed)]
    pub fn gpu_failed(&self) -> bool {
        self.gpu
            .as_ref()
            .is_some_and(|g| g.renderer.ctx.check().is_err())
    }

    /// Diagnostics: destroys the GPU device as a driver reset would. The
    /// next frame reports the loss.
    #[wasm_bindgen(js_name = loseGpu)]
    pub fn lose_gpu(&mut self) {
        if let Some(g) = &self.gpu {
            g.renderer.ctx.destroy();
        }
    }

    /// Starts `command` on the GPU when it has a GPU path (filters on layer
    /// pixels, applied or previewed). Returns `false` when it must be run
    /// with `execute`; otherwise call `executeStep` until it returns the
    /// result. Errors are those `execute` would report.
    #[wasm_bindgen(js_name = executeGpu)]
    pub fn execute_gpu(&mut self, doc: u32, command: &str) -> Result<bool, JsError> {
        if self.gpu.is_none() {
            return Ok(false);
        }
        let cmd: commands::Command = parse(command)?;
        self.host.gpu_command_begin(doc, &cmd).map_err(js_err)
    }

    /// Advances the command started by `executeGpu`: `undefined` while the
    /// GPU works, then the JSON result (as from `execute`).
    #[wasm_bindgen(js_name = executeStep)]
    pub fn execute_step(&mut self) -> Result<Option<String>, JsError> {
        let gpu = self.gpu.as_mut().map(|g| &mut g.renderer);
        let r = self.host.gpu_command_step(gpu).map_err(js_err)?;
        Ok(r.map(|r| to_json(&r)))
    }

    /// Starts the composite histogram on the GPU. Returns `false` when it
    /// must be computed with `histogram`; otherwise poll `histogramPoll`.
    #[wasm_bindgen(js_name = histogramBegin)]
    pub fn histogram_begin(&mut self, doc: u32) -> bool {
        let Some(g) = self.gpu.as_mut() else {
            return false;
        };
        let Ok((d, dirty)) = self.host.gpu_frame(doc) else {
            return false;
        };
        g.renderer.invalidate(doc, d, &dirty);
        match g.renderer.histogram_begin(doc, d) {
            Ok(ticket) => {
                g.task = Some(Task::Histogram { doc, ticket });
                true
            }
            Err(_) => false,
        }
    }

    /// The histogram JSON once read back, `undefined` before. A GPU failure
    /// falls back to the CPU histogram.
    #[wasm_bindgen(js_name = histogramPoll)]
    pub fn histogram_poll(&mut self, doc: u32) -> Result<Option<String>, JsError> {
        if let Some(g) = self.gpu.as_mut()
            && let Some(Task::Histogram { doc: d, ticket }) = &g.task
            && *d == doc
        {
            match g.renderer.histogram_poll(ticket) {
                Ok(None) => return Ok(None),
                Ok(Some(h)) => {
                    g.task = None;
                    return Ok(Some(to_json(&h)));
                }
                Err(_) => g.task = None,
            }
        }
        self.histogram(doc).map(Some)
    }

    /// Starts a composite thumbnail (as `thumbnailPng`) on the GPU. Returns
    /// `false` when it must be made with `thumbnailPng`.
    #[wasm_bindgen(js_name = thumbnailBegin)]
    pub fn thumbnail_begin(&mut self, doc: u32, size: u32) -> bool {
        let Some(g) = self.gpu.as_mut() else {
            return false;
        };
        let Ok(view) = self.host.thumbnail_view(doc, size) else {
            return false;
        };
        let Ok(lut) = self.host.view_lut(doc, true) else {
            return false;
        };
        g.renderer.set_view_lut(lut);
        let Ok((d, dirty)) = self.host.gpu_frame(doc) else {
            return false;
        };
        g.renderer.invalidate(doc, d, &dirty);
        match g.renderer.frame_begin(doc, d, &view) {
            Ok(ticket) => {
                g.task = Some(Task::Thumbnail {
                    doc,
                    ticket,
                    width: view.width,
                    height: view.height,
                });
                true
            }
            Err(_) => false,
        }
    }

    /// The thumbnail PNG once rendered, `undefined` before. A GPU failure
    /// falls back to the CPU renderer.
    #[wasm_bindgen(js_name = thumbnailPoll)]
    pub fn thumbnail_poll(&mut self, doc: u32, size: u32) -> Result<Option<Vec<u8>>, JsError> {
        if let Some(g) = self.gpu.as_mut()
            && let Some(Task::Thumbnail {
                doc: d,
                ticket,
                width,
                height,
            }) = &g.task
            && *d == doc
        {
            match g.renderer.frame_poll(ticket) {
                Ok(None) => return Ok(None),
                Ok(Some(px)) => {
                    let (w, h) = (*width, *height);
                    g.task = None;
                    return crate::host::encode_thumbnail(w, h, px)
                        .map(Some)
                        .map_err(js_err);
                }
                Err(_) => g.task = None,
            }
        }
        self.thumbnail_png(doc, size).map(Some)
    }

    /// Benchmarks: starts waiting for all GPU work submitted so far.
    /// Returns `false` without a GPU renderer; poll `gpuIdlePoll`.
    #[wasm_bindgen(js_name = gpuIdleBegin)]
    pub fn gpu_idle_begin(&mut self) -> bool {
        let Some(g) = self.gpu.as_mut() else {
            return false;
        };
        let done = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let flag = done.clone();
        g.renderer
            .ctx
            .queue
            .on_submitted_work_done(move || flag.store(true, std::sync::atomic::Ordering::SeqCst));
        g.idle = Some(done);
        true
    }

    /// True once the work submitted before `gpuIdleBegin` has completed
    /// (or the GPU is gone).
    #[wasm_bindgen(js_name = gpuIdlePoll)]
    pub fn gpu_idle_poll(&self) -> bool {
        match &self.gpu {
            Some(g) => {
                g.renderer.ctx.check().is_err()
                    || g.idle
                        .as_ref()
                        .is_none_or(|d| d.load(std::sync::atomic::Ordering::SeqCst))
            }
            None => true,
        }
    }
}
