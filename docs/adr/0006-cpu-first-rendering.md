# ADR-0006: CPU-first rendering with a composite cache

**Status:** accepted; amended by [ADR-0012](0012-webgpu-compositing.md), which adds WebGPU compositing and presentation as the primary viewport path. The CPU compositor stays the reference.

## Context

The compositor must be exact (it is shared with export and project thumbnails), support 27 blend modes, groups, clipping, masks and effects, and work in every supported browser. WebGPU is not universally available and loses precision unless it carefully replicates the CPU math.

## Decision

- The Rust CPU compositor is the reference and the production path.
- Interactive performance comes from a **composite cache**: premultiplied RGBA8 tiles plus a mip pyramid. Small dirty regions are patched pixel-wise; large ones are invalidated lazily. The viewport samples the cache at the level matching the zoom.

## Alternatives

| Alternative | Why not |
|---|---|
| GPU compositing as the primary path | Double implementation of every blend mode and effect, precision differences, and device-loss handling. It is still desirable as an accelerator once it can be validated against the reference |
| Multithreaded WASM (SharedArrayBuffer and rayon) | Requires cross-origin isolation, which production already provides (COOP/COEP), plus a nightly-only build of the standard library today. Deferred; done in [ADR-0013](0013-multithreaded-webassembly.md) |

## Trade-offs

Full recomposites of very large documents are bound by single-threaded CPU throughput. Benchmarks in `docs/performance/` quantify this.

## Consequences

- One source of truth for pixels.
- Accelerators (GPU presentation, threads) can be added behind the same cache interface and validated against the reference output.
