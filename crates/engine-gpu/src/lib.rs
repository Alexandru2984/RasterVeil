//! WebGPU rendering and processing for RasterVeil (wgpu): device
//! management, a GPU compositor equivalent to the CPU reference in
//! `engine-render`, a GPU composite tile cache with mips, viewport
//! presentation, local filters, the composite histogram and offscreen
//! frames, each validated against the CPU implementation.
//!
//! See `docs/architecture/gpu-rendering.md` and ADR-0012.

pub mod analysis;
pub mod arena;
pub mod context;
pub mod filters;
pub mod jobs;
pub mod plan;
pub mod readback;
pub mod renderer;

pub use analysis::{FrameTicket, HistogramTicket};
pub use context::{GpuContext, GpuError, GpuInfo, GpuRequest, GpuResult};
pub use filters::FilterTicket;
pub use jobs::FilterJob;
pub use renderer::{GpuBudget, GpuRenderer, GpuWork, RenderStats};

/// The wgpu version the renderer is built against (for surface types).
pub use wgpu;
