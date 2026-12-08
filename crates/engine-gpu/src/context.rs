//! GPU device management: adapter discovery, limit negotiation, capability
//! reporting, device-loss and uncaptured-error tracking.
//!
//! The GPU only ever holds data derived from the CPU document (layer tile
//! mirrors, composite tiles), so losing the device loses no user work: the
//! caller drops the renderer and falls back to the CPU path or re-initializes.

use serde::Serialize;
use std::fmt;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

/// Capabilities of the initialized adapter and device, reported to the UI.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GpuInfo {
    pub backend: String,
    pub adapter: String,
    pub driver: String,
    pub device_type: String,
    /// The adapter is a software rasterizer (CPU device type). Results are
    /// correct, but this is not hardware acceleration.
    pub software: bool,
    pub max_texture_dimension_2d: u32,
    pub max_storage_buffer_binding_size: u64,
    pub max_buffer_size: u64,
    pub max_compute_invocations_per_workgroup: u32,
    pub max_compute_workgroups_per_dimension: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GpuError {
    /// No WebGPU implementation, no adapter, or the adapter lacks a
    /// capability the renderer needs.
    Unavailable(String),
    /// The device was lost (driver reset, GPU process crash, `destroy()`).
    Lost(String),
    /// A validation or internal error was reported by the implementation.
    Failed(String),
    /// The renderer's memory budget cannot hold the work (too many layers
    /// for one tile); the caller composites on the CPU instead.
    Budget(String),
}

impl fmt::Display for GpuError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            GpuError::Unavailable(m) => write!(f, "WebGPU unavailable: {m}"),
            GpuError::Lost(m) => write!(f, "GPU device lost: {m}"),
            GpuError::Failed(m) => write!(f, "GPU error: {m}"),
            GpuError::Budget(m) => write!(f, "GPU memory budget exceeded: {m}"),
        }
    }
}

impl std::error::Error for GpuError {}

pub type GpuResult<T> = Result<T, GpuError>;

#[derive(Default)]
struct Health {
    lost: AtomicBool,
    failed: AtomicBool,
    message: Mutex<Option<String>>,
}

impl Health {
    fn record(&self, msg: String) {
        if let Ok(mut m) = self.message.lock()
            && m.is_none()
        {
            *m = Some(msg);
        }
    }

    fn message(&self) -> String {
        self.message
            .lock()
            .ok()
            .and_then(|m| m.clone())
            .unwrap_or_else(|| "unknown reason".into())
    }
}

/// Requested resource ceilings. The renderer sizes its buffers within
/// `min(requested, adapter limit)`.
#[derive(Clone, Copy, Debug)]
pub struct GpuRequest {
    /// Largest single storage buffer the renderer wants to bind.
    pub max_binding_bytes: u64,
}

impl Default for GpuRequest {
    fn default() -> Self {
        GpuRequest {
            max_binding_bytes: 512 << 20,
        }
    }
}

pub struct GpuContext {
    pub instance: wgpu::Instance,
    pub adapter: wgpu::Adapter,
    pub device: wgpu::Device,
    pub queue: wgpu::Queue,
    pub info: GpuInfo,
    health: Arc<Health>,
}

/// WebGPU guarantees these; the renderer is designed around them.
const MIN_STORAGE_BUFFERS: u32 = 6;
const MIN_BINDING: u64 = 64 << 20;

impl GpuContext {
    /// Discovers an adapter and creates a device. Fails with
    /// [`GpuError::Unavailable`] when WebGPU (or Vulkan natively) is missing.
    pub async fn new(req: GpuRequest) -> GpuResult<GpuContext> {
        let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
        desc.backends = if cfg!(target_arch = "wasm32") {
            wgpu::Backends::BROWSER_WEBGPU
        } else {
            wgpu::Backends::VULKAN
        };
        // Debug builds enable object labels (VK_EXT_debug_utils) by default.
        // Naming objects while other threads create devices crashes inside
        // the Vulkan stack (seen with lavapipe in parallel tests), so labels
        // are opt-in natively: WGPU_DEBUG=1. Browsers ignore these flags.
        desc.flags = desc.flags.difference(wgpu::InstanceFlags::DEBUG).with_env();
        let instance = wgpu::Instance::new(desc);
        let adapter = instance
            .request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::HighPerformance,
                ..Default::default()
            })
            .await
            .map_err(|e| GpuError::Unavailable(format!("no adapter ({e})")))?;
        let al = adapter.limits();
        if al.max_storage_buffers_per_shader_stage < MIN_STORAGE_BUFFERS {
            return Err(GpuError::Unavailable(
                "adapter supports too few storage buffers per stage".into(),
            ));
        }
        let binding = req
            .max_binding_bytes
            .min(al.max_storage_buffer_binding_size)
            .min(al.max_buffer_size);
        if binding < MIN_BINDING {
            return Err(GpuError::Unavailable(format!(
                "storage buffers limited to {binding} bytes"
            )));
        }
        // WebGPU default limits, raised only for the storage buffer sizes.
        let limits = wgpu::Limits {
            max_storage_buffer_binding_size: binding,
            max_buffer_size: binding,
            ..Default::default()
        };
        let (device, queue) = adapter
            .request_device(&wgpu::DeviceDescriptor {
                label: Some("rasterveil"),
                required_features: wgpu::Features::empty(),
                required_limits: limits.clone(),
                ..Default::default()
            })
            .await
            .map_err(|e| GpuError::Unavailable(format!("device request failed ({e})")))?;
        let health = Arc::new(Health::default());
        {
            let h = health.clone();
            device.set_device_lost_callback(move |reason, msg| {
                h.record(format!("{reason:?}: {msg}"));
                h.lost.store(true, Ordering::SeqCst);
            });
        }
        {
            let h = health.clone();
            device.on_uncaptured_error(Arc::new(move |e: wgpu::Error| {
                h.record(e.to_string());
                h.failed.store(true, Ordering::SeqCst);
            }));
        }
        let ai = adapter.get_info();
        let info = GpuInfo {
            backend: format!("{:?}", ai.backend),
            adapter: ai.name.clone(),
            driver: ai.driver.clone(),
            device_type: format!("{:?}", ai.device_type),
            software: ai.device_type == wgpu::DeviceType::Cpu,
            max_texture_dimension_2d: limits.max_texture_dimension_2d,
            max_storage_buffer_binding_size: limits.max_storage_buffer_binding_size,
            max_buffer_size: limits.max_buffer_size,
            max_compute_invocations_per_workgroup: limits.max_compute_invocations_per_workgroup,
            max_compute_workgroups_per_dimension: limits.max_compute_workgroups_per_dimension,
        };
        Ok(GpuContext {
            instance,
            adapter,
            device,
            queue,
            info,
            health,
        })
    }

    /// `Err` once the device is lost or an uncaptured error was reported;
    /// the renderer must then be dropped.
    pub fn check(&self) -> GpuResult<()> {
        if self.health.lost.load(Ordering::SeqCst) {
            return Err(GpuError::Lost(self.health.message()));
        }
        if self.health.failed.load(Ordering::SeqCst) {
            return Err(GpuError::Failed(self.health.message()));
        }
        Ok(())
    }

    /// Destroys the device (used by tests and the "simulate device loss"
    /// diagnostics command). The lost callback fires as for a real loss.
    pub fn destroy(&self) {
        self.device.destroy();
    }

    pub fn max_binding(&self) -> u64 {
        self.info.max_storage_buffer_binding_size
    }
}
