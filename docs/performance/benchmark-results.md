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

- These are native numbers. In the browser, the same code runs as WebAssembly with SIMD128 and is expected to be slower; no browser figures are claimed here.
- Saving and loading projects is fast enough to be practically instantaneous, which is why autosave can run often.
- The slowest interactive operations are large-radius filters and the median filter. Their previews run on the visible document, and their cost scales with the image area.
