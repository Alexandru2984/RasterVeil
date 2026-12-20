# Benchmark results

The first sections were measured on 2026-12-08 with `cargo bench -p engine-bench`, before the engine used threads. The [multithreading](#multithreading) section measures the current engine with 1, 4 and 8 threads. The methodology is in [benchmark-methodology.md](benchmark-methodology.md).

**Host:** Intel Xeon E5-2680 v4 (Broadwell, 2.4 GHz), 10 vCPUs, 60 GB RAM. Shared server with a load average of 3.4–4 during the runs. Rust 1.97.1, release profile.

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


## Multithreading

Measured on 2026-12-09 on the same host (load average 3–5 from other services), with the current engine. The engine splits work into rows, column strips and tiles ([Multithreaded WebAssembly](../architecture/wasm-threads.md)). Its results are bit-identical with any thread count.

### Native (criterion)

`RAYON_NUM_THREADS=N cargo bench -p engine-bench --bench engine -- 'composite|filters'`. Medians in milliseconds:

| Benchmark | 1 thread | 4 threads | 8 threads | 8 threads vs 1 |
|---|---|---|---|---|
| Composite 1024², 4 layers | 64.0 | 20.2 | 15.9 | 4.0× |
| Composite 2048², 4 layers | 301 | 89.5 | 61.1 | 4.9× |
| Composite 2048², 8 layers | 624 | 173 | 111 | 5.6× |
| 1920×1080 viewport region of 4096², 4 layers | 132 | 38.1 | 28.1 | 4.7× |
| Gaussian blur σ = 2 (1024²) | 71.8 | 21.1 | 15.9 | 4.5× |
| Gaussian blur σ = 8 | 242 | 66.0 | 40.5 | 6.0× |
| Gaussian blur σ = 32 | 96.6 | 37.9 | 29.3 | 3.3× |
| Median, radius 2 | 560 | 157 | 87.0 | 6.4× |

The single-thread figures match the 2026-12-08 tables within the host's noise, with one exception. The σ = 32 blur dropped from 296 to 97 ms on one thread, because its vertical box passes now walk strips of 64 adjacent columns, which is cache-friendly.

### Browser (WebAssembly in Chromium)

`node scripts/bench-browser.mjs --size 1920x1080 --no-gpu --threads N` against a local production build served with COOP/COEP, so the page is cross-origin isolated. Headless Chromium 159, `hardwareConcurrency` 10; 2 warm-up runs and 10 samples per operation. Each cell gives the median, with min–p95 in brackets, in milliseconds:

| Operation | 1 thread | 4 threads | 8 threads | 4 / 8 threads vs 1 |
|---|---|---|---|---|
| Recomposite the view after a document-wide change | 291 [276–308] | 97 [87–102] | 74 [68–90] | 3.0× / 3.9× |
| Gaussian blur σ 2 | 287 [267–318] | 107 [99–122] | 90 [80–112] | 2.7× / 3.2× |
| Gaussian blur σ 8 | 826 [769–910] | 242 [222–265] | 152 [141–164] | 3.4× / 5.4× |
| Gaussian blur σ 32 (3 box passes) | 430 [407–490] | 182 [169–197] | 158 [149–168] | 2.4× / 2.7× |
| Unsharp mask (amount 1, σ 2) | 314 [285–335] | 120 [116–127] | 93 [87–107] | 2.6× / 3.4× |
| Edge detect (Sobel) | 142 [127–168] | 67 [65–85] | 66 [54–72] | 2.1× / 2.1× |
| Composite histogram after a change | 261 [249–275] | 89 [84–103] | 68 [57–78] | 2.9× / 3.8× |
| 256 px composite thumbnail (PNG) after a change | 245 [240–270] | 108 [99–126] | 92 [84–103] | 2.3× / 2.7× |

- **Engine load.** The single-threaded build is 5.68 MiB and the multithreaded build 5.96 MiB. Starting the pool took 47 ms with 4 workers and 53 ms with 8.
- **Scaling.** It is lower than natively, for three reasons:
  - The filter commands include sequential work: chunking, selection and lock handling, the history snapshot, and tile write-back. Tile write-back is parallel only across tiles.
  - The PNG encode of the thumbnail is sequential.
  - The 10 vCPUs are shared with other services.
- **Edge detection** stops scaling at 4 threads: at 67 ms, its sequential parts dominate.
- **Compared with the 2026-12-08 single-thread run below:** the unsharp mask, Sobel and σ 32 blur are faster on one thread too (314, 142 and 430 ms, against 426, 315 and 1027 ms). Their kernels were rewritten to read rows as slices, and the box passes use column strips.

## Browser: WebAssembly and WebGPU (`/bench.html`)

Measured on 2026-12-08, before multithreading, with `node scripts/bench-browser.mjs --swiftshader --size 1920x1080`, against a local production build (`vite preview`). The methodology is in [benchmark-methodology.md](benchmark-methodology.md#browser-webassembly-and-webgpu).

**Environment:**
- Same host as above, while other services were running.
- Headless Chromium 159 (Playwright), not cross-origin isolated (timer resolution 0.1 ms).
- Fixture: 1920 × 1080, 4 layers.
- 2 warm-up runs, then 10 samples per operation. Times are in milliseconds.

**Engine load:** 5.58 MiB of WebAssembly. Compile 14.3 ms (V8 compiles in tiers, so optimized code arrives later), instantiate 5.2 ms. The fetch went over loopback and is not a network figure.

### CPU path (WebAssembly, single thread, before multithreading)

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

## Large 16-bit documents (12 MP, 4000×3000)

Measured on 2026-12-20 on the same host (Intel Xeon E5-2680 v4, 10 vCPUs, Rust 1.97.1, Linux 7.0.0, shared server with load average 7.7–9.8 during the run) using `RAYON_NUM_THREADS=N cargo bench -p engine-bench --bench engine -- large_16bit` (10 samples, 1 s warmup, 4 s target).

Fixture: 4000 × 3000 pixels (12 MP), `BitDepth::U16` (16-bit per channel RGBA, ~384 MiB of uncompressed raster tile storage across 4 layers with mixed blend modes and 16-bit smooth gradients + noise, serializing to ~366 MiB in `.rvl`). Working buffers for compositing and filters are `f32` RGBA (~192 MiB per full-canvas frame).

| Benchmark | 1 thread (median [95% CI]) | 4 threads (median [95% CI]) | 4 threads vs 1 | 4-thread throughput |
|---|---|---|---|---|
| 1920×1080 viewport of 4000×3000, U16, 4 layers | 149.6 ms [145.3–155.1] | 42.0 ms [41.1–42.8] | 3.56× | 49.4 Mpx/s |
| Full canvas 4000×3000, U16, 4 layers | 1.004 s [0.979–1.032] | 277.6 ms [269.8–285.8] | 3.62× | 43.2 Mpx/s |
| Gaussian blur σ = 8 (4000×3000 `f32`) | 3.649 s [3.556–3.774] | 1.081 s [1.058–1.105] | 3.38× | 11.1 Mpx/s |
| Save `.rvl` (4000×3000, U16, 4 layers, ~366 MiB) | 592.3 ms [579.7–603.5] | 578.2 ms [554.1–613.1] | 1.02× (sequential) | 632 MiB/s |
| Load `.rvl` (4000×3000, U16, 4 layers, ~366 MiB) | 441.5 ms [435.1–447.3] | 483.9 ms [444.0–529.9] | 0.91× (sequential, host noise) | 755 MiB/s |

### Observations

- **16-bit overhead over 8-bit is small (~10–13%)**: a 1080p viewport composite of a 4-layer 16-bit document takes 42.0 ms on 4 threads (compared with 38.1 ms for 8-bit 4096²), because blending already executes in `f32` and tile conversion is linear memory bandwidth.
- **Compositing and filters scale well on 12 MP frames**: 3.38×–3.62× across 4 threads on a shared host, keeping 1080p viewport recomposites interactive even on 12 MP 16-bit multi-layer documents.
- **`.rvl` serialization is currently single-threaded**: LZ4 tile compression and decompression run sequentially at 632–828 MiB/s (~0.44–0.59 s for 366 MiB), which is fast enough for manual saves while leaving parallel tile compression as a clear future optimization if 50+ MP documents are targeted.
