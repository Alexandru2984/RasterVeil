//! WebGPU rendering for RasterVeil (wgpu): device management, a GPU
//! compositor equivalent to the CPU reference in `engine-render`, a GPU
//! composite tile cache with mips, and viewport presentation.
//!
//! See `docs/architecture/gpu-rendering.md` and ADR-0012.

pub mod arena;
pub mod context;
pub mod plan;
pub mod renderer;

pub use context::{GpuContext, GpuError, GpuInfo, GpuRequest, GpuResult};
pub use renderer::{GpuBudget, GpuRenderer, RenderStats};

/// The wgpu version the renderer is built against (for surface types).
pub use wgpu;
