# ADR-0012: WebGPU compositing and presentation

**Status:** accepted. Amends [ADR-0006](0006-cpu-first-rendering.md): the CPU compositor stays the reference, and WebGPU becomes the primary viewport path where available.

## Context

ADR-0006 made the CPU compositor the only rendering path and deferred the GPU "until it can be validated against the reference". The product specification requires WebGPU acceleration, with capability detection, device-loss handling and CPU fallback. Full recomposites of large, many-layer documents are bound by single-threaded CPU throughput, and every viewport frame was copied through a 2D canvas.

## Decision

- A new crate, `engine-gpu`, implements the compositor in WGSL compute shaders on `wgpu` (WebGPU in browsers, Vulkan natively for tests). It reproduces `engine-render::composite` operation for operation:
  - all 27 blend modes;
  - opacity and fill opacity;
  - grid masks with density, and feathered masks;
  - isolated and pass-through groups, and clipping groups;
  - all adjustment-layer types;
  - solid and gradient fill layers;
  - 8-bit, 16-bit and 32-bit float layers.
- The same crate presents the viewport: a fragment shader samples the GPU composite cache (premultiplied RGBA8 tiles plus a mip pyramid, built with the CPU cache's rounding), and draws the checkerboard and workspace exactly like `render_view`.
- **The GPU holds only derived data.** Layer tiles are mirrored on demand, keyed by the address of their copy-on-write `Arc`, so an edited tile is always a new key. Resources derived from a layer are keyed by document, layer and revision. Losing the device therefore loses nothing.
- Layer styles stay on the CPU: tiles touched by a layer with effects are composited by the CPU reference and uploaded. So is any tile that does not fit the GPU memory budget.
- Selection: WebGPU when the browser provides an adapter with at least 6 storage buffers per stage and 64 MiB storage bindings, that is not a software rasterizer, and the user has not chosen "CPU only" (preference, or `?renderer=cpu`). Otherwise the CPU renderer is used.
  - Software adapters were measured in the browser at about 100× slower than the WebAssembly renderer for compositing. They are therefore skipped, unless `?gpu=software` asks for them (diagnostics and tests).
- Device loss: the worker re-initializes WebGPU on the same canvas, up to three times. After that the viewport gets a new canvas and continues on the CPU renderer.
- **Processing.** While WebGPU presents the viewport, local filters on layer pixels also run on the GPU: Gaussian and box blur, unsharp mask, high pass, sharpen and edge detection. So do the composite histogram and composite thumbnails (Navigator).
  - Filter results are read back and written into the layer by the CPU, through the code that completes CPU-computed chunks. That code applies the selection, locks and depth conversion, so the document stays the single source of truth and history works unchanged.
  - Any chunk the GPU cannot take (budget) is computed on the CPU. After a GPU failure, every remaining chunk is.
  - The histogram and thumbnails read the GPU composite cache, which avoids a CPU recomposite after every edit.
- Exports, layer styles, the other filters and adjustments applied destructively keep using the CPU reference.

## Alternatives

| Alternative | Why not |
|---|---|
| GPU presentation only (upload CPU-composited tiles) | Keeps the CPU as the compositing bottleneck, which is exactly where large documents are slow |
| Fragment-shader compositing into textures | Compute over storage buffers lets one dispatch process a batch of tiles at every layer depth, with exact integer addressing and no format conversions; float storage textures are not universally writable in WebGPU |
| A second, approximate blend implementation | Rejected: results must match the reference (exports and thumbnails come from the CPU), so the shaders are ports of the Rust formulas and are tested against them |
| Layer styles on the GPU | Effects need distance fields, blurs and contours over whole layers; they would double a large, already-tested CPU subsystem. Documents with styles still get GPU compositing everywhere else |

## Precision

WGSL division may be off by 2.5 ULP, and `pow`, `sqrt` and the float remainder have similar implementation-defined error. Fused multiply-add may differ as well. The equivalence tests therefore compare premultiplied f32 results with an absolute tolerance of 2·10⁻⁴, far below one 8-bit step (3.9·10⁻³).

On Mesa lavapipe most cases are bit-exact. The worst measured case is 1.25·10⁻⁶. Measured figures are in `docs/architecture/gpu-rendering.md`.

Filters are tested with the same tolerance. The box passes used for large blurs keep the CPU's running sum, in the same order, so they introduce no extra error. On lavapipe every filter output measured bit-exact.

The histogram must be exact, because bins are integers. The un-premultiply division and the luma products are therefore precomputed on the CPU as lookup tables indexed by (alpha, value). The shader only adds, and WGSL rounds additions correctly.

## Consequences

- Two compositor implementations must stay in step. The equivalence suite (`crates/engine-gpu/tests`) covers every blend mode, depth, adjustment, group type, clipping, masks and fills, and runs in CI on a software Vulkan driver with `RV_REQUIRE_GPU=1`, so a missing adapter fails CI instead of skipping the suite.
- A Playwright project (`chromium-webgpu`) runs the WebGPU path in Chromium on SwiftShader. It compares WebGPU frames with CPU frames and exercises device loss and the CPU fallback.
- Software adapters (lavapipe, SwiftShader) validate correctness only. Their timings are not GPU performance figures.
- Whether each operation benefits from the GPU, transfers included, can only be measured on real hardware. The in-browser benchmark (`/bench.html`, `apps/web/scripts/bench-browser.mjs`) measures every GPU operation against its CPU path on the device it runs on.
