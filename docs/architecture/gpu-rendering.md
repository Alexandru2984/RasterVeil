# GPU rendering (WebGPU)

`crates/engine-gpu` composites documents and presents the viewport with WebGPU. While it does, it also runs local filters, the composite histogram and composite thumbnails. The CPU compositor (`engine-render`) remains the reference: the GPU path reproduces it and is tested against it. The decision record is [ADR-0012](../adr/0012-webgpu-compositing.md).

## Components

| Module | Role |
|---|---|
| `context.rs` | Adapter and device acquisition, capability checks, the device-lost and uncaptured-error callbacks (health flags) |
| `plan.rs` | Flattens the layer tree into a linear program of tile operations |
| `arena.rs` | One storage buffer holding everything the shaders read: layer tiles, mask tiles, lookup tables, CPU-provided content. It is allocated in 64 KiB units with LRU eviction |
| `renderer.rs` | Batches tiles, records the compute and render passes, maintains the composite cache and the mip pyramid, and does budget and CPU fallback |
| `shaders/common.wgsl` | Ports of the blend formulas, color conversions and the dissolve hash |
| `shaders/composite.wgsl` | Composite, resolve (to RGBA8) and downsample (mip) kernels |
| `shaders/present.wgsl` | Viewport presentation: sampling, checkerboard and workspace |
| `filters.rs`, `shaders/filter.wgsl` | Local filters for one processing chunk: gather from the arena, separable and box blurs, and finishing kernels |
| `jobs.rs` | `FilterJob`: a filter applied chunk by chunk, with a CPU fallback per chunk |
| `analysis.rs`, `shaders/analysis.wgsl` | Composite histogram and offscreen frames (thumbnails) |
| `readback.rs` | Asynchronous GPU → CPU copies, polled from the worker |

The browser integration lives in `crates/engine-wasm/src/gpu.rs` (canvas surface, frame loop entry, diagnostics) and in the engine worker (`apps/web/src/engine/worker.ts`), which handles backend selection, recovery and fallback.

## Ownership model

The document on the CPU is the only source of truth. The GPU holds mirrors and derived data only:
- **Layer and mask tiles** are keyed by the address of their `Arc`. The arena entry keeps a clone of that `Arc`, so the address cannot be reused while the entry exists. Because tiles are copy-on-write, editing a tile produces a new `Arc`, so a cached tile is never stale.
- **Derived resources** (adjustment lookup tables, gradient-fill content, feathered mask values) are keyed by document, layer id and layer revision.
- **Composite cache tiles** are keyed by document, mip level and tile. They are dropped when the document reports dirty rectangles that cover them; a full invalidation drops the document.

Losing the device loses nothing: a new device recomposites from the document.

## Compositing plan

`Plan::build` walks the tree like `engine_render::composite` and emits operations on numbered *stack levels*: per-tile premultiplied f32 scratch buffers.

| Operation | Meaning |
|---|---|
| `Clear{dst}` | Level becomes transparent |
| `Draw{Load}` | Copy a source into a level (pass-through group backdrop save) |
| `Draw{Blend}` | Blend a source onto a level with mode, opacity, fill, mask and offset |
| `Draw{Atop}` | Source-atop for clipped layers |
| `Adjust` | Adjustment layer over a level, with mode, opacity and mask |
| `Lerp` | Interpolate a level towards a saved backdrop by opacity × mask (pass-through groups) |

How the layer tree maps onto stack levels:
- Isolated groups and clipping groups use the next stack level. Their result is then blended down.
- Sources are raster tiles, a solid color, CPU-rendered content (gradient fills), or another stack level.
- Text, shapes and smart objects are drawn from their cached pixel content.

Masks without feather are read from their tiles on the GPU, with density and default value. Feathered masks are evaluated by the CPU (`mask_values`) and uploaded per tile.

Layers with **layer styles** are not translated. Their bounds are recorded as CPU regions, and the tiles they touch are composited by the CPU reference and uploaded into the cache.

## Execution

- Up to 16 tiles form a batch. Each operation is one dispatch of `(16, 16, batch)` workgroups of 16 × 16 threads. Its parameters come from a uniform buffer with dynamic offsets.
- A per-tile record table gives each operation's arena offsets for that tile. Missing tiles use the layer's default value.
- A batch ends with `resolve`, which quantizes level 0 into packed RGBA8 cache slots with the CPU's rounding.
- Batches are submitted one at a time, because buffer writes are ordered per submission.
- Mip levels are built by `downsample` in groups of four parents with the same `(a + b + c + d + 2) / 4` box filter as the CPU cache.
- Visible tiles are pinned for the frame. The rest of the cache is evicted least-recently-used.

Presentation draws a full-screen triangle. `present.wgsl` inverts the view transform and selects the mip level like `render_view`. It samples nearest at 100 % and above, and bilinear with the same integer rounding below. The checkerboard is computed with the same integer arithmetic, and pixels outside the canvas get the workspace color. A page table maps the visible tiles to their cache slots.

## GPU processing

### Filters

`FilterJob` applies one filter to a layer's pixels in the 1024-pixel chunks of `engine_tools::apply::RegionJob`, which is the CPU path's own chunking. For each chunk:
1. `gather` builds the input rectangle (the chunk plus the filter's halo) from the layer tiles in the arena. These are usually already resident from compositing, so only missing tiles are uploaded.
2. The blur runs as either:
   - the separable Gaussian kernel (`conv_h` then `conv_v`, the kernel computed by `gaussian_kernel`); or
   - for σ > 20 and for box blur, box passes over the whole input. Each invocation walks a row or a column with the CPU's running sum, in the same order.
3. A finishing kernel writes the chunk:
   - `out_blur`;
   - `out_unsharp` (threshold compared on straight colors);
   - `out_high_pass`;
   - `out_sharpen` (the 3 × 3 kernel);
   - `out_edges` (Sobel, Prewitt or Laplacian on luminosity).
4. The premultiplied f32 result is copied to a mappable buffer. `RegionJob::complete` writes it into the layer: selection coverage, transparency lock and quantization are exactly those of the CPU path.

Only one chunk is in flight. The worker calls `executeStep` between event-loop turns, because `mapAsync` resolves there. The document is in an open transaction meanwhile, and other commands on it are refused until the job ends.

How failures are handled:
- A chunk whose buffers exceed the device's binding limit, or whose tiles do not fit the arena, is computed on the CPU (`GpuError::Budget`).
- A device loss or validation error moves the rest of the job, including the chunk in flight, to the CPU.
- If the renderer is detached (recovery, or a switch to the CPU renderer), the job continues on the CPU.

Previews use the same path. `PreviewSet` with a GPU-capable filter rolls back to the state at preview-begin, then starts a job.

Which commands use it: `ApplyFilter` and `PreviewSet(ApplyFilter)` on `Target::Pixels` for Gaussian blur, box blur, unsharp mask, high pass, sharpen and edge detect. Other filters, mask targets and adjustments go through `execute` on the CPU.

### Histogram and thumbnails

While the GPU presents, the CPU composite cache is dropped on every change. Computing the histogram and the Navigator thumbnail on the CPU would therefore recomposite the document after every edit. Instead:
- `histogram_begin` composites the needed tiles into the GPU cache, at the same mip level as `composite_histogram`. One workgroup per tile then accumulates bins in workgroup memory and merges them into 1,281 global counters, which are read back (5 KiB).
  - With an active selection, a per-tile coverage bitmask is built on the CPU and uploaded.
  - Exactness: the un-premultiply division and the Rec. 709 products are precomputed on the CPU as tables indexed by (alpha, value), 1 MiB in total and uploaded once. The shader only adds, which WGSL rounds correctly. The bins equal the CPU bins.
- `frame_begin` renders the thumbnail view into an offscreen RGBA8 texture and reads it back. It is encoded to PNG on the CPU, like the CPU thumbnail.

### Work counters

`GpuRenderer::work` counts the filter chunks, histograms and offscreen frames submitted to the GPU. Help ▸ About shows them, so it is visible whether an operation actually ran on the GPU.

## Memory budget

`GpuBudget::from_total` splits a total budget among three buffers, each capped by the device's maximum storage binding:

| Buffer | Share |
|---|---|
| Arena | 40 % |
| Composite cache | 40 % |
| Stack levels | 20 % |

The web app requests 384 MiB, or 192 MiB on devices that report 2 GB of memory or less.

Filter and histogram working buffers are allocated on first use and grow to the largest chunk processed. They are counted in the allocation shown in About.

A filter chunk may use at most a third of the total budget for its working buffers and read-back copy, on top of the budget. A 1024² chunk with σ ≤ 20 needs up to 88 MiB: it fits the 384 MiB budget (128 MiB allowed), but not the 192 MiB budget of low-memory devices (64 MiB allowed). Larger chunks, such as very large box-blur halos, run on the CPU. `release_filter_buffers` drops the buffers.

When the stack cannot hold enough levels for a deep tree, or the arena cannot hold one batch's resources after eviction, the affected tiles are composited by the CPU and uploaded. The frame is still correct, just slower.

## Adapter selection

The worker requests an adapter. If it is a software rasterizer (`GpuInfo::software`: wgpu reports device type CPU), the worker releases it and stays on the CPU renderer, and the status-bar tooltip says why. This policy comes from the in-browser benchmark: on SwiftShader, a 1080p recomposite took 34.7 s against 0.3 s for the WebAssembly renderer.

`?gpu=software` overrides the policy, for diagnostics and the WebGPU end-to-end tests. The benchmark page measures software adapters regardless, and flags them.

## Device loss and fallback

`GpuContext::check` reports a lost device or an uncaptured validation error. The renderer checks it before every frame and readback. The worker also polls the health flag once a second, so an idle viewport notices a loss.

1. `render` returns `gpuError`, and the engine drops the GPU state.
2. The worker requests a new adapter and device and attaches them to the same canvas. It does this at most three times per canvas.
3. If that fails, the worker switches to the CPU renderer. The canvas already has a WebGPU context, so it cannot provide a 2D one: the worker asks the UI for a new canvas (`canvas-reset`), and the viewport remounts it for the CPU path.

The status bar shows the active backend. The About dialog shows the adapter, budget and allocation, and has a **Test GPU recovery** button, which destroys the device the way a driver reset would.

## Precision and measured tolerances

The shaders are ports of the Rust formulas, with the same operation order and constants:
- The 8-bit to float table is uploaded from the CPU.
- 16-bit samples are scaled by the same f32 constant.
- The dissolve hash uses 64-bit integer emulation.

Remaining differences come from WGSL's permitted inaccuracy for division, `pow`, `sqrt` and remainder, and from fused multiply-add.

### Compositing

The tests compare premultiplied f32 composites per tile against `composite_region`, with a tolerance of 2·10⁻⁴. These maxima were measured on Mesa lavapipe (llvmpipe, LLVM 21.1.8):

| Case | Max abs. difference |
|---|---|
| 27 blend modes × u8/u16/f32, offset layer, opacity 0.7, fill 0.8 | 0, except Linear Light: 1.19·10⁻⁷ |
| 27 blend modes with masks (default value, offset, density) | 0, except Linear Light: 1.19·10⁻⁷ |
| Feathered and disabled masks (16-bit) | 0 |
| Isolated, pass-through and nested groups with masks | 0 |
| Clipping groups, including clipped adjustments and groups | 1.19·10⁻⁷ |
| 21 adjustment configurations (all 18 types) × Normal/Luminosity, masked | ≤ 1.25·10⁻⁶ (Exposure, Luminosity mode) |
| Solid and radial-gradient fill layers | 0 |
| Arena eviction under a 6 MiB arena | 0 |

### Presentation

8-bit frames are compared with `render_view` (`tests/present.rs`):
- **Mip tiles** are bit-identical to the CPU cache.
- **100 % and above** (nearest sampling): pixels differ only where the sample point lies within 10⁻³ texel of a texel edge. There, f32 (GPU) and f64 (CPU) coordinates may pick neighbouring texels. Example: 24 of 307,200 pixels in a view rotated by 0.35 rad at 2.75×.
- **Below 100 %** (bilinear): at most one rounding step, and in practice no pixel differs by more than 1.

### Filters and histogram

`tests/filters.rs` compares every chunk of 16 filter configurations against `Filter::apply`, before quantization, at u8, u16 and f32 depth on an offset layer spanning two chunks. The configurations cover:
- σ ≈ 0, 0.8, 3.5, 12 and 26 (the box path);
- box radius 0, 1 and 9;
- unsharp mask with and without threshold;
- high pass;
- sharpen 0.7 and 7 (clamped);
- the three edge operators.

On lavapipe every output was **bit-exact** (maximum difference 0). Whole applications with a feathered selection and a transparency lock store identical values. The histogram, with and without a selection and at mip levels 0 and 1, has identical bins. The thumbnail differs by at most one step.

An earlier version summed box windows directly, rather than with a running sum. It differed by up to 2·10⁻⁶, and one unsharp-mask pixel in a million crossed the threshold differently. That discrepancy was fixed in the shader, not absorbed by a tolerance.

In the browser (Chromium on SwiftShader), the Playwright test captured a fitted view of a layered document through WebGPU and through the CPU renderer. 0 of 839,280 pixels differed.

## Testing

| Suite | What it covers | Where it runs |
|---|---|---|
| `cargo test -p engine-gpu` | Plan construction, allocator, compositing equivalence, presentation, invalidation, layer-style and budget fallback, device loss | Any Vulkan driver. CI installs Mesa lavapipe and sets `RV_REQUIRE_GPU=1` |
| `cargo test -p engine-wasm --test gpu_commands` | GPU-computed filter commands through the engine host: the same results, history and dirty regions as `execute`; previews replacing each other; failed previews; a renderer detached mid-job | Same as above |
| `apps/web/e2e/gpu.spec.ts` | WebGPU active in the editor; WebGPU frames equal CPU frames; switching renderers; device loss with recovery, then CPU fallback on a new canvas; a Gaussian blur, the histogram and thumbnails computed on the GPU (work counters), with the blurred pixels and histogram statistics equal to the CPU's; `?renderer=cpu` | Playwright project `chromium-webgpu`: Chromium with `--enable-unsafe-webgpu` and SwiftShader Vulkan |
| Default Playwright project | Editor flows on the CPU renderer (no WebGPU adapter) | Chromium |

Software adapters prove correctness only. Their timings say nothing about GPU performance and are not reported as such.

Natively, object labels (`VK_EXT_debug_utils`) are off unless `WGPU_DEBUG=1`. Debug builds would otherwise enable them by default. Naming objects while other test threads create devices crashed inside the Vulkan stack on lavapipe (a segfault in `vkSetDebugUtilsObjectNameEXT`). Browsers ignore these flags.

## Limitations

- Layer styles are composited by the CPU, on the tiles they touch.
- Filters other than the six local ones, adjustments applied destructively, mask targets and exports run on the CPU reference.
- Filter results make a round trip (read back, then written by the CPU) rather than staying resident between consecutive filters. This keeps the document the only source of truth. It costs one f32 read-back per chunk (16 MiB for a full 1024² chunk).
- Software adapters (SwiftShader, llvmpipe, WARP) are not used unless the address has `?gpu=software`. On them, compositing measured about 100× slower than the WebAssembly renderer (`docs/performance/benchmark-results.md`).
- Gradient fills and feathered masks are computed on the CPU per tile, and cached by layer revision.
- Only one canvas format is used: the browser's preferred 8-bit format, written with display-encoded bytes. The canvas is not color-managed beyond the browser's sRGB assumption, the same as the 2D path.
