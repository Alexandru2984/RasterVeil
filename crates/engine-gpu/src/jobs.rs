//! Incremental filter jobs: a filter applied to a layer chunk by chunk on
//! the GPU, with the CPU taking any chunk the GPU cannot (budget) and every
//! remaining chunk after a GPU failure. Completion (selection, locks,
//! write-back) is shared with the CPU path (`engine_tools::apply::RegionJob`),
//! so results differ from a CPU application only by the filter arithmetic.
//!
//! The caller owns the transaction: it is opened before the job starts and
//! committed (or rolled back) after the last step.

use crate::context::GpuError;
use crate::filters::{self, FilterTicket};
use crate::renderer::GpuRenderer;
use engine_core::error::EngineResult;
use engine_core::geom::IRect;
use engine_core::ids::LayerId;
use engine_document::Document;
use engine_filters::Filter;
use engine_tools::apply::{PlaneSnapshot, RegionJob, default_region};
use engine_tools::region::Target;

pub struct FilterJob {
    region: RegionJob,
    filter: Filter,
    next: usize,
    pending: Option<(IRect, FilterTicket)>,
    pub gpu_chunks: u32,
    pub cpu_chunks: u32,
    gpu_error: Option<GpuError>,
}

impl FilterJob {
    /// A job for `filter` on the layer's pixels, or `None` when the GPU has
    /// no implementation for it (masks, global filters). Errors are those
    /// of the CPU path (locked or non-raster layer, invalid parameters).
    pub fn new(
        doc: &Document,
        id: LayerId,
        target: Target,
        filter: &Filter,
    ) -> EngineResult<Option<FilterJob>> {
        if !Self::eligible(target, filter) {
            return Ok(None);
        }
        filter.validate()?;
        let region = default_region(doc, id, target)?;
        let job = RegionJob::new(doc, id, target, region, filter.halo(), true)?;
        if !matches!(job.snapshot(), PlaneSnapshot::Pixels(_)) {
            return Ok(None);
        }
        Ok(Some(FilterJob {
            region: job,
            filter: filter.clone(),
            next: 0,
            pending: None,
            gpu_chunks: 0,
            cpu_chunks: 0,
            gpu_error: None,
        }))
    }

    /// Whether `filter` on `target` has a GPU path.
    pub fn eligible(target: Target, filter: &Filter) -> bool {
        target == Target::Pixels && filters::supported(filter)
    }

    /// Continues on the CPU, including the chunk in flight: its GPU work
    /// belongs to a renderer that was dropped.
    pub fn abandon_gpu(&mut self) {
        if self.gpu_error.is_none() {
            self.gpu_error = Some(GpuError::Lost("the GPU renderer was detached".into()));
        }
    }

    /// Document region the job writes.
    pub fn region(&self) -> IRect {
        self.region.region
    }

    pub fn name(&self) -> &'static str {
        self.filter.name()
    }

    /// The GPU failure that moved the job to the CPU, if any.
    pub fn gpu_error(&self) -> Option<&GpuError> {
        self.gpu_error.as_ref()
    }

    pub fn is_done(&self) -> bool {
        self.pending.is_none() && self.next >= self.region.chunks.len()
    }

    fn cpu_chunk(&mut self, doc: &mut Document, chunk: IRect) -> EngineResult<()> {
        let input = self.region.read_input(chunk)?;
        let orig = if input.rect == chunk {
            input.clone()
        } else {
            input.crop(chunk)?
        };
        let out = self.filter.apply(&input, chunk)?;
        self.region.complete(doc, chunk, Some(orig), out)?;
        self.cpu_chunks += 1;
        Ok(())
    }

    /// Advances the job: completes the chunk in flight once the GPU has
    /// finished it, then starts the next chunk. Returns `true` when every
    /// chunk has been written. Without a renderer (or after a GPU failure)
    /// each call computes one chunk on the CPU.
    pub fn step(
        &mut self,
        gpu: Option<&mut GpuRenderer>,
        doc: &mut Document,
    ) -> EngineResult<bool> {
        let mut gpu = if self.gpu_error.is_some() { None } else { gpu };
        if let Some((chunk, ticket)) = self.pending.take() {
            let polled = match gpu.as_deref() {
                Some(g) => g.filter_poll(&ticket),
                None => Err(GpuError::Lost("the GPU renderer was detached".into())),
            };
            match polled {
                Ok(None) => {
                    self.pending = Some((chunk, ticket));
                    return Ok(false);
                }
                Ok(Some(out)) => {
                    self.region.complete(doc, chunk, None, out)?;
                    self.gpu_chunks += 1;
                }
                Err(e) => {
                    self.gpu_error = Some(e);
                    gpu = None;
                    self.cpu_chunk(doc, chunk)?;
                }
            }
        }
        let Some(&chunk) = self.region.chunks.get(self.next) else {
            return Ok(true);
        };
        self.next += 1;
        if let Some(g) = gpu
            && let PlaneSnapshot::Pixels(plane) = self.region.snapshot()
        {
            match g.filter_begin(plane, self.region.input_rect(chunk), chunk, &self.filter) {
                Ok(t) => {
                    self.pending = Some((chunk, t));
                    return Ok(false);
                }
                // Too large for the GPU: this chunk runs on the CPU.
                Err(GpuError::Budget(_)) => {}
                Err(e) => self.gpu_error = Some(e),
            }
        }
        self.cpu_chunk(doc, chunk)?;
        Ok(self.is_done())
    }

    /// Runs the job to completion, waiting for the GPU (native only).
    #[cfg(not(target_arch = "wasm32"))]
    pub fn run(
        &mut self,
        mut gpu: Option<&mut GpuRenderer>,
        doc: &mut Document,
    ) -> EngineResult<()> {
        loop {
            if self.pending.is_some()
                && let Some(g) = gpu.as_deref()
            {
                let _ = g.ctx.device.poll(wgpu::PollType::wait_indefinitely());
            }
            if self.step(gpu.as_deref_mut(), doc)? {
                return Ok(());
            }
        }
    }
}
