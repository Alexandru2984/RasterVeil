# Optimization report

All measurements: `cargo bench -p engine-bench`, same host and settings as [benchmark-results.md](benchmark-results.md). Correctness is guarded by tests that compare the optimized paths with the reference implementation **bit for bit**.

## 1. Compositor: per-mode specialization

### Finding
Hardware profilers are unavailable on the shared host (`perf_event_paranoid = 4`, which was left unchanged), so the pieces were timed in isolation. Blending a 1024² layer at 80 % opacity cost:

| Mode | Time |
|---|---|
| Normal | 8 ms |
| Multiply | 28 ms |
| Color | 40 ms |

The general path evaluated `match mode` inside every per-channel blend call, for every pixel, and the blend functions were not inlined into the loop.

### Change
`composite_row` now dispatches **once per row** to a generic loop instantiated per blend mode. The blend functions are `#[inline(always)]`, and the constant mode lets the compiler fold their `match` away. Normal mode gets its own source-over loop.

The test `specialized_rows_match_per_pixel_reference` checks that every mode, with and without opacity and masks, produces exactly the same `f32` values as the per-pixel `composite_px` reference.

### Result

| Mode | Before | After |
|---|---|---|
| Multiply | 28.1 ms | 11.8 ms |
| Screen | 31.7 ms | 15.4 ms |
| Overlay | 35.2 ms | 19.4 ms |
| Soft light | 37.3 ms | 23.4 ms |

On the full benchmark, compositing became 22–30 % faster.

## 2. Compositor: tiled region compositing

### Finding
`composite_region` allocated working buffers the size of the whole region for every layer: 16 bytes per pixel, so 64 MiB per buffer at 2048². Compositing therefore streamed far more data through memory than the arithmetic required. Peak memory also grew with the export size: an 8000² export needed two 1 GiB working buffers on top of the output.

### Change
Regions larger than two tiles are composited tile by tile (256²) and copied into the output. Region composites were already exact with respect to the whole document, because the composite cache relies on this. The test `tiled_composite_matches_single_block` checks byte equality between the two paths, with layers straddling tile edges and blend modes.

### Result (both changes combined)

| Benchmark | Before | After | Speed-up |
|---|---|---|---|
| 1024², 4 layers | 151 ms | 71.3 ms | 2.1× |
| 2048², 4 layers | 736 ms | 300 ms | 2.5× |
| 2048², 8 layers | 1.468 s | 586 ms | 2.5× |
| 1080p viewport of 4096², 4 layers | 300 ms | 133 ms | 2.3× |

Peak working memory for exports and full recomposites is now independent of the image size, apart from the output buffer itself.

## Further opportunities (not implemented)

- **Threads:** WebAssembly threads would parallelize tiles almost linearly. Production is already cross-origin isolated, but the build needs a nightly toolchain to rebuild the standard library with atomics (ADR-0006).
- **Blend arithmetic:** two reciprocals per pixel remain in the general path. Explicit SIMD across channels (`wasm32` `v128` and `x86` SSE) could roughly halve it.
- **Gaussian blur:** above σ = 20 the blur already uses three box passes, which is O(1) per pixel in σ. Between σ ≈ 5 and 20 it still runs an exact separable kernel whose cost grows with σ. Lowering the switch-over point, or using a recursive (IIR) Gaussian, would flatten the σ = 8 case.
