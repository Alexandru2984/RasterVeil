# GPU rendering (WebGPU)

`crates/engine-gpu` composites documents and presents the viewport with WebGPU. The CPU compositor (`engine-render`) remains the reference: the GPU path reproduces it and is tested against it. The decision record is [ADR-0012](../adr/0012-webgpu-compositing.md).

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

## Memory budget

`GpuBudget::from_total` splits a total budget among three buffers, each capped by the device's maximum storage binding:

| Buffer | Share |
|---|---|
| Arena | 40 % |
| Composite cache | 40 % |
| Stack levels | 20 % |

The web app requests 384 MiB, or 192 MiB on devices that report 2 GB of memory or less.

When the stack cannot hold enough levels for a deep tree, or the arena cannot hold one batch's resources after eviction, the affected tiles are composited by the CPU and uploaded. The frame is still correct, just slower.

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

In the browser (Chromium on SwiftShader), the Playwright test captured a fitted view of a layered document through WebGPU and through the CPU renderer. 0 of 839,280 pixels differed.

## Testing

| Suite | What it covers | Where it runs |
|---|---|---|
| `cargo test -p engine-gpu` | Plan construction, allocator, compositing equivalence, presentation, invalidation, layer-style and budget fallback, device loss | Any Vulkan driver. CI installs Mesa lavapipe and sets `RV_REQUIRE_GPU=1` |
| `apps/web/e2e/gpu.spec.ts` | WebGPU active in the editor; WebGPU frames equal CPU frames; switching renderers; device loss with recovery, then CPU fallback on a new canvas; `?renderer=cpu` | Playwright project `chromium-webgpu`: Chromium with `--enable-unsafe-webgpu` and SwiftShader Vulkan |
| Default Playwright project | Editor flows on the CPU renderer (no WebGPU adapter) | Chromium |

Software adapters prove correctness only. Their timings say nothing about GPU performance and are not reported as such.

## Limitations

- Layer styles are composited by the CPU, on the tiles they touch.
- Filters, exports, thumbnails and the histogram run on the CPU reference.
- Gradient fills and feathered masks are computed on the CPU per tile, and cached by layer revision.
- Only one canvas format is used: the browser's preferred 8-bit format, written with display-encoded bytes. The canvas is not color-managed beyond the browser's sRGB assumption, the same as the 2D path.
