# Benchmark methodology

## Engine (native)

The engine benchmarks live in `crates/engine-bench`, which uses criterion. Run them with:

```sh
cargo bench -p engine-bench
```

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
- These are native x86-64 numbers. In the browser, the same code runs as WASM with SIMD128, which is typically 1.3–2.5× slower than native for this kind of code.
- The host runs other services, so expect some run-to-run noise; criterion's confidence intervals show its size.

## Browser

The Playwright suite records wall-clock time for the end-to-end flows, but those are correctness tests and not benchmarks. No browser performance numbers are claimed beyond what is recorded in `benchmark-results.md`.
