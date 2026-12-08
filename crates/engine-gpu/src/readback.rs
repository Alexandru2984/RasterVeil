//! Asynchronous GPU → CPU copies.
//!
//! Browsers cannot block on GPU work: a buffer becomes readable when the
//! promise behind `mapAsync` resolves, which needs the worker's event loop.
//! A [`Readback`] is therefore polled. Natively, `poll` drives the device;
//! `wait` blocks (tests, benchmarks).

use crate::context::{GpuContext, GpuError, GpuResult};
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};

const PENDING: u8 = 0;
const MAPPED: u8 = 1;
const FAILED: u8 = 2;

/// A mappable copy of GPU data, in flight.
pub struct Readback {
    buffer: wgpu::Buffer,
    state: Arc<AtomicU8>,
}

impl Readback {
    /// Creates the staging buffer; record copies into [`Readback::buffer`],
    /// submit them, then call [`Readback::arm`].
    pub(crate) fn new(device: &wgpu::Device, size: u64, label: &'static str) -> Readback {
        Readback {
            buffer: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size: size.max(4).next_multiple_of(4),
                usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }),
            state: Arc::new(AtomicU8::new(PENDING)),
        }
    }

    pub(crate) fn buffer(&self) -> &wgpu::Buffer {
        &self.buffer
    }

    /// Requests the mapping (after the copy was submitted).
    pub(crate) fn arm(&self) {
        let state = self.state.clone();
        self.buffer
            .slice(..)
            .map_async(wgpu::MapMode::Read, move |r| {
                state.store(if r.is_ok() { MAPPED } else { FAILED }, Ordering::SeqCst);
            });
    }

    /// The data once mapped, `None` while the GPU is still working.
    pub fn poll(&self, ctx: &GpuContext) -> GpuResult<Option<Vec<u8>>> {
        #[cfg(not(target_arch = "wasm32"))]
        ctx.device
            .poll(wgpu::PollType::Poll)
            .map_err(|e| GpuError::Failed(e.to_string()))?;
        ctx.check()?;
        match self.state.load(Ordering::SeqCst) {
            PENDING => Ok(None),
            MAPPED => {
                let data = self
                    .buffer
                    .slice(..)
                    .get_mapped_range()
                    .map_err(|e| GpuError::Failed(e.to_string()))?
                    .to_vec();
                self.buffer.unmap();
                Ok(Some(data))
            }
            _ => Err(GpuError::Failed("GPU readback failed".into())),
        }
    }

    /// Blocks until the data is available (native only).
    #[cfg(not(target_arch = "wasm32"))]
    pub fn wait(&self, ctx: &GpuContext) -> GpuResult<Vec<u8>> {
        ctx.device
            .poll(wgpu::PollType::wait_indefinitely())
            .map_err(|e| GpuError::Failed(e.to_string()))?;
        self.poll(ctx)?
            .ok_or_else(|| GpuError::Failed("readback not complete after waiting".into()))
    }
}
