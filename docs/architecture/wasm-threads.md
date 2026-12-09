# Multithreaded WebAssembly

The engine runs its heavy CPU work on several threads: compositing, the filters, the composite histogram, reading and writing layer tiles, and viewport sampling. Natively it uses one thread per core (rayon). In the browser, a pool of Web Workers shares the engine's memory. Where that is not possible, the same code runs on the engine worker alone.

Decision record: [ADR-0013](../adr/0013-multithreaded-webassembly.md).

## Two builds of one engine

| Build | Output | Toolchain | Runs where |
|---|---|---|---|
| Single-threaded | `packages/wasm-bridge/pkg/` | Stable (CI's `RUST_TOOLCHAIN`) | Everywhere; the fallback |
| Multithreaded | `packages/wasm-bridge/pkg-mt/` | Nightly pinned in `scripts/wasm-threads-toolchain`, with `rust-src` | Cross-origin isolated pages |

`scripts/build-wasm.sh` builds both. The multithreaded build:

- enables the `threads` feature of `engine-wasm`, which adds [wasm-bindgen-rayon](https://github.com/RReverser/wasm-bindgen-rayon) and exports `initThreadPool`;
- compiles with `+atomics,+bulk-memory,+mutable-globals` and the usual SIMD set. Stable Rust ships its standard library without atomics, so this build rebuilds it (`-Z build-std=panic_abort,std`), which only nightly can do;
- links with a shared, imported memory of at most 4 GiB (the wasm32 limit), and exports the TLS symbols that wasm-bindgen's thread support initializes. The nightly in use no longer passes these linker flags by itself. The script checks that the generated glue creates shared memory and fails otherwise;
- runs `wasm-opt` with `--enable-threads`.

The script writes a `package.json` into `pkg-mt/`. wasm-bindgen-rayon's worker script imports the bindings by directory (`import('../../..')`), and Vite resolves a directory through it.

Install the toolchain once:

```sh
rustup toolchain install "$(cat scripts/wasm-threads-toolchain)" --profile minimal \
  --component rust-src --target wasm32-unknown-unknown
```

CI and the web image install it the same way. Moving to a newer nightly is a deliberate change of that file, tested like any other upgrade.

## Choosing a build at startup

The engine worker (`apps/web/src/engine/worker.ts`) decides when it handles `init`:

1. **Thread count.** By default it uses every logical core but one, which stays with the UI, and at most 8. Every thread costs a worker and its stack, and on the test host going from 4 to 8 threads gained only 1.0–1.6×. `?threads=N` overrides the count, and `?threads=1` selects the single-threaded build.
2. **Single-threaded build.** It is used when fewer than 2 threads would run, or when the page is not cross-origin isolated (`crossOriginIsolated` is false or `SharedArrayBuffer` is missing).
3. **Multithreaded build.** Otherwise the worker loads it, instantiates it, and starts the pool with `initThreadPool(n)`.
   - If any step fails, the worker loads the single-threaded build instead.
   - The same happens if the pool has not reported ready within 10 seconds, for example when a browser cannot start nested workers.
   - The reason is logged once as a console warning.

`init` returns the thread count, plus a note when the engine runs single-threaded although threads were possible. Help ▸ About shows both, for example "8 worker threads (multithreaded WebAssembly)" or "1 (single-threaded WebAssembly: the page is not cross-origin isolated, so shared memory is unavailable)".

Both builds export the same API. The worker keeps a reference to the module it loaded and calls only that one.

## Requirements in production

- **Cross-origin isolation:** `Cross-Origin-Opener-Policy: same-origin` and `Cross-Origin-Embedder-Policy: require-corp`. They are set by `infra/docker/nginx/security-headers.conf`. The Vite dev and preview servers send the same headers, so local runs and end-to-end tests use the multithreaded engine.
- **CSP:** `worker-src 'self' blob:` already allows the pool's worker script. Vite emits it as a hashed asset (`workerHelpers-*.js`), so it is served from `'self'`.
- **Compilation:** `script-src 'wasm-unsafe-eval'` covers instantiating the module in every worker. The compiled module is sent to the workers, so it is not downloaded again.

## Determinism

Parallel results equal sequential results bit for bit, whatever the thread count:

- Work is split only along independent outputs: rows, column strips, composite tiles, tiles of a layer.
- Every output value is computed with the arithmetic of the sequential code, in the same order. Nothing reduces floating-point values across threads.
- The histogram is merged from per-tile integer counts. Integer addition is exact in any order.

Tests check this at every level:

- unit tests compare the bits of 1-thread runs with runs on 2 to 8 threads for every parallel filter, destructive adjustments, region compositing, tile reads and writes (with copy-on-write), and viewport rendering at fit and at a rotated 250 % zoom;
- the parallel `CompositeCache::ensure_all` is compared with the tile-by-tile `ensure`;
- the end-to-end test `e2e/threads.spec.ts` runs `?threads=4` and `?threads=1` in Chromium, applies a Gaussian blur and an unsharp mask to a 1500 × 1000 image, and requires byte-identical PNG exports.

## Small jobs stay on the calling thread

Handing work to the pool costs a wake-up. In the browser that is an `Atomics.notify` to a sleeping worker, followed by a wait on the engine worker. That is negligible for a frame or a filter, but it would add latency to brush dabs, which arrive many times per stroke.

Row helpers therefore run below `MIN_PARALLEL_PIXELS` (32 768 pixels) on the calling thread, and so does all work when the pool has a single thread (`engine_core::par::worth_it`). Tile-parallel paths need no threshold: rayon runs a single tile on the calling thread, and from two tiles on each piece of work is milliseconds long.

## What runs in parallel

| Work | Split | Code |
|---|---|---|
| Region compositing (exports, flatten, filter input, CPU tiles of the GPU renderer) | Composite tiles | `engine-render::composite::composite_region` |
| Viewport: missing composite tiles | Level-0 tiles; mips are built from them afterwards | `CompositeCache::ensure_all` |
| Viewport sampling (zoom, rotation, checkerboard) | Output rows | `render_view` |
| Composite histogram | Tiles (integer counts, merged) | `engine-render::analysis` |
| Separable Gaussian blur | Rows (horizontal pass), rows (vertical pass) | `engine-filters::blur` |
| Box blur and Gaussian above σ = 20 | Rows; columns as strips of 64 adjacent columns, each with its own running sums | `box_pass` |
| Median, unsharp mask, high pass, sharpen, edge detection | Rows | `engine-filters` |
| Adjustments applied destructively | Blocks of 4096 pixels | `PreparedAdjustment::apply` |
| Reading layer tiles into a working buffer, writing them back (including copy-on-write) | Rows; tiles | `TileGrid::read_into`, `write_from` |

The rest stays sequential: brush dabs, selections, transforms, text, the other filters, codecs, the project format, and all GPU work (it is submitted from the engine worker).

Per-pixel loops sit in plain functions that take their inputs as arguments (`unsharp_row`, `edge_row`, …). Inside a closure, captured values would be read through the closure's environment on every pixel. That measured 20–35 % slower natively, and more in WebAssembly.

## Measured

On a 10-vCPU shared server, for a 1920 × 1080, 4-layer document in Chromium, with 8 threads instead of 1:

- recomposite 291 → 74 ms;
- Gaussian blur σ 8: 826 → 152 ms;
- composite histogram 261 → 68 ms.

Natively with 4 threads, a 2048², 4-layer recomposite takes 89 ms instead of 302 ms. The full tables are in [benchmark results](../performance/benchmark-results.md#multithreaded-webassembly).

## Limitations

- The multithreaded build depends on a nightly toolchain. If the pinned nightly ever stops building, the single-threaded build still ships.
- Browsers that are not cross-origin isolated, or that cannot share WebAssembly memory with nested workers, use the single-threaded engine. Embedding RasterVeil in a page without COOP/COEP falls in this case.
- A 4 GiB maximum is declared for the shared memory. Browsers reserve address space for it, not memory; a device that cannot reserve it fails to instantiate the multithreaded build, and the worker falls back.
- The engine worker blocks while the pool works. Requests are processed one at a time anyway, so this changes no behaviour; the UI thread is never blocked.
- Only Chromium is tested automatically so far ([browser support](browser-support.md#tested)).
