# Benchmark methodology

## Engine (native)

The engine benchmarks live in `crates/engine-bench`, which uses criterion. Run them with:

```sh
cargo bench -p engine-bench
RAYON_NUM_THREADS=1 cargo bench -p engine-bench   # one thread
```

By default rayon uses one thread per logical core. `RAYON_NUM_THREADS` sets the count. Compare thread counts in the same session, because the shared host's load changes over time.

### Fixtures
- Deterministic xorshift noise over smooth gradients, so the data looks like a photograph: compression and blending work on realistic, non-uniform input.
- Layered documents use different blend modes (normal, multiply, screen, overlay, soft light, color) at 80 % opacity.

### Settings
- Release profile (`opt-level = 3`, thin LTO).
- 10 samples per benchmark, 4 s measurement time and 1 s warm-up.
- Criterion reports the mean with a confidence interval. Recorded results quote the median estimate.

### What is measured

| Group | Benchmark |
|---|---|
| composite | Full recomposite of 1024² and 2048² documents with 4 and 8 layers; a 1920×1080 viewport region of a 4096² document |
| filters | Gaussian blur, σ = 2, 8 and 32, on 1024²; median r = 2 |
| codecs | Encode and decode of 2048² PNG, JPEG (q90) and WebP (lossless) |
| project | `.rvl` save and load of a 2048², 4-layer document |

### Caveats
- These are native x86-64 numbers. Unless `RAYON_NUM_THREADS` is set, they also depend on the core count. In the browser, the same code runs as WASM with SIMD128, which is typically 1.3–2.5× slower than native for this kind of code.
- The host runs other services, so expect some run-to-run noise; criterion's confidence intervals show its size.

## Browser (WebAssembly and WebGPU)

`/bench.html` runs in any browser. Its code is in `apps/web/src/bench/`. Each operation is measured on the CPU path (WebAssembly) and, when the browser provides an adapter, on the WebGPU path. Nothing is uploaded.

### Engine and threads
- The thread count follows the editor's rule: logical cores − 1, at most 8. The **Threads** field (`--threads N` in the script) overrides it, and 1 selects the single-threaded build.
- Unlike the editor, the benchmark never falls back silently. A multithreaded run on a page that is not cross-origin isolated fails, with that reason.
- The thread count and the pool start-up time are reported with the results.

### Engine load
The WASM download size and the fetch, compile (`WebAssembly.compile`) and instantiate times are reported. They are measured in the benchmark's own worker, so the HTTP cache may make the fetch time optimistic.

### Fixture
A deterministic document (xorshift grain over smooth gradients, with hard-edged stripes) at 1920 × 1080 or 3840 × 2160, with 4 layers:
- an opaque base;
- three layers with radial alpha, in multiply, screen and overlay at 80 % opacity.

### Operations

| Operation | CPU path | WebGPU path |
|---|---|---|
| Recomposite the view after a document-wide change | `render` of a 1920 × 1080 view at 100 % after changing the top layer's opacity | Same, until the queue reports the work done (`onSubmittedWorkDone`) |
| Gaussian blur σ 2 / 8 / 32, unsharp mask, Sobel edges on the base layer | `execute(apply-filter)` | `executeGpu` + `executeStep` until the result: gather, kernels, read-back, CPU write-back |
| Composite histogram after a change | `histogram` (CPU recomposite at the sampled level) | `histogramBegin` + `histogramPoll` |
| 256 px thumbnail (PNG) after a change | `thumbnailPng` | `thumbnailBegin` + `thumbnailPoll` (render, read-back, PNG encode) |

GPU timings include every transfer the operation needs. Each filter sample is undone outside the timed region. Opacity changes before histogram, thumbnail and composite samples are also outside it.

### Settings
- Default: 2 warm-up runs, then 10 samples per operation.
- The page reports min, median, p95 (nearest rank), max and mean in milliseconds.
- Waiting for GPU results yields through a `MessageChannel`, which is not subject to the 4 ms clamp on nested timers. The editor's worker polls with 2 ms timers instead.

### Running it
- Interactively: open `/bench.html` and press **Run**. Results can be downloaded as JSON.
- Scripted: build and serve the app, then run `node scripts/bench-browser.mjs --size 1920x1080` from `apps/web`. `vite preview` sends the COOP/COEP headers, so the multithreaded engine is available; add `--threads 1` for the single-threaded engine.
  - For a physical GPU, use `--channel chrome --headed` on a machine that has one.
  - `--swiftshader` enables Chromium's software adapter. That validates the path; it does not measure a GPU.

### Interpretation
- A software adapter (SwiftShader, llvmpipe, WARP) is flagged on the page and in the JSON (`gpu.adapter.software`). Its timings are CPU emulation and are never reported as GPU performance.
- The CPU ÷ GPU column answers whether an operation benefits from the GPU, transfers included, on that device.

The Playwright suite records wall-clock times for the end-to-end flows, but those are correctness tests and not benchmarks.
