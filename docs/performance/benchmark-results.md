# Benchmark results

Measured on 2026-12-08 with `cargo bench -p engine-bench`. The methodology is in [benchmark-methodology.md](benchmark-methodology.md).

**Host:** Intel Xeon E5-2680 v4 (Broadwell, 2.4 GHz), 10 vCPUs, 60 GB RAM. Shared server with a load average of 3.4–4 during the runs. Rust 1.97.1, release profile. Single-threaded: the engine does not use threads.

Times are criterion's median estimate. The interval in brackets is the 95 % confidence interval.

## Compositing (full recomposite, no cache)

After the optimizations in [optimization-report.md](optimization-report.md):

| Benchmark | Time | Throughput |
|---|---|---|
| 1024², 4 layers | 71.3 ms [68.6–74.9] | 14.7 Mpx/s |
| 2048², 4 layers | 300 ms [291–309] | 14.0 Mpx/s |
| 2048², 8 layers | 586 ms [575–598] | 7.2 Mpx/s |
| 1920×1080 viewport region of a 4096², 4-layer document | 133 ms [130–138] | 15.6 Mpx/s |

Each layer uses a different blend mode (normal, multiply, screen, overlay, …) at 80 % opacity, so most pixels take the general blending path. Interactive editing rarely pays these costs: the composite cache re-renders only dirty tiles, and the viewport reads the mip level that matches the zoom.

## Filters (1024², RGBA)

| Benchmark | Time |
|---|---|
| Gaussian blur σ = 2 | 68.7 ms [67.2–69.3] |
| Gaussian blur σ = 8 | 231 ms [226–236] |
| Gaussian blur σ = 32 | 296 ms [287–304] |
| Median, radius 2 | 501 ms [490–513] |

## Codecs (2048², 8-bit RGBA)

| Format | Encode | Decode |
|---|---|---|
| PNG | 1.28 s [1.25–1.30] | 111 ms [110–113] |
| JPEG (quality 90) | 414 ms [406–422] | 111 ms [108–113] |
| WebP (lossless) | 190 ms [187–192] | 126 ms [123–128] |

PNG encoding uses the encoder's default (best-compression-leaning) settings, hence the long encode time.

## Native project format (2048², 4 layers, about 64 MiB of pixels)

| Operation | Time | Throughput |
|---|---|---|
| Save `.rvl` | 53.1 ms [51.9–54.1] | 1.18 GiB/s |
| Load `.rvl` | 27.7 ms [27.5–28.0] | 2.25 GiB/s |

## Interpretation

- These are native numbers. The browser runs the same code as WebAssembly with SIMD128; it is measured in the next section.
- Saving and loading projects is fast enough to be practically instantaneous, which is why autosave can run often.
- The slowest interactive operations are large-radius filters and the median filter. Their previews run on the visible document, and their cost scales with the image area.


## Browser: WebAssembly and WebGPU (`/bench.html`)

Measured on 2026-12-08 with `node scripts/bench-browser.mjs --swiftshader --size 1920x1080`, against a local production build (`vite preview`). The methodology is in [benchmark-methodology.md](benchmark-methodology.md#browser-webassembly-and-webgpu).

**Environment:**
- Same host as above, while other services were running.
- Headless Chromium 159 (Playwright), not cross-origin isolated (timer resolution 0.1 ms).
- Fixture: 1920 × 1080, 4 layers.
- 2 warm-up runs, then 10 samples per operation. Times are in milliseconds.

**Engine load:** 5.58 MiB of WebAssembly. Compile 14.3 ms (V8 compiles in tiers, so optimized code arrives later), instantiate 5.2 ms. The fetch went over loopback and is not a network figure.

### CPU path (WebAssembly, single thread)

| Operation | Median | p95 | Min | Max |
|---|---|---|---|---|
| Recomposite the view after a document-wide change | 303 | 325 | 287 | 325 |
| Gaussian blur σ 2 | 295 | 318 | 264 | 318 |
| Gaussian blur σ 8 | 808 | 832 | 763 | 832 |
| Gaussian blur σ 32 (3 box passes) | 1027 | 1221 | 970 | 1221 |
| Unsharp mask (amount 1, σ 2) | 426 | 492 | 349 | 492 |
| Edge detect (Sobel) | 315 | 363 | 296 | 363 |
| Composite histogram after a change | 284 | 308 | 265 | 308 |
| 256 px composite thumbnail (PNG) after a change | 281 | 302 | 267 | 302 |

How this compares with the native numbers above:
- The recomposite works out to 6.8 Mpx/s (2.07 Mpx in 303 ms), against 14–15.6 Mpx/s natively: WebAssembly is about 2.2× slower here.
- The filter timings include the whole command: chunking, selection and lock handling, write-back into tiles, and the history snapshot. They are therefore not directly comparable with the bare filter benchmarks.

### WebGPU on SwiftShader (software rasterizer: **not GPU performance**)

This machine has no GPU. Chromium's only WebGPU adapter here is SwiftShader, which runs the shaders on the CPU, and the benchmark flags it as a software adapter. The figures below show how that adapter behaves; they say nothing about a graphics card.

| Operation | Median | p95 | CPU ÷ SwiftShader |
|---|---|---|---|
| Recomposite the view after a document-wide change | 34719 | 61284 | 0.01 |
| Gaussian blur σ 2 | 1091 | 1372 | 0.27 |
| Gaussian blur σ 8 | 2112 | 2633 | 0.38 |
| Gaussian blur σ 32 (3 box passes) | 749 | 992 | 1.37 |
| Unsharp mask (amount 1, σ 2) | 1023 | 1294 | 0.42 |
| Edge detect (Sobel) | 476 | 496 | 0.66 |
| Composite histogram after a change | 26541 | 39905 | 0.01 |
| 256 px composite thumbnail (PNG) after a change | 26337 | 48398 | 0.01 |

What these figures show:
- On a software adapter, compositing (and the histogram and thumbnail, which composite first) is about 100× slower than the WebAssembly renderer.
- Only the large-radius blur, whose box passes run one row per invocation, was faster.

**Decision taken from this measurement:** the editor no longer uses a software WebGPU adapter by default. It keeps the CPU renderer and states why in the status-bar tooltip. `?gpu=software` forces the adapter, for diagnostics and the WebGPU end-to-end tests. This follows the specification's rule that data must not be moved to the GPU for operations that are faster on the CPU.

**Physical GPUs** have not been measured, because the host has none. The same page and script produce the comparison on a machine that has one:

```sh
node scripts/bench-browser.mjs --channel chrome --headed
```
