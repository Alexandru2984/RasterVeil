# ADR-0013: Multithreaded WebAssembly with a single-threaded fallback

**Status:** accepted. Resolves the "Multithreaded WASM" item that [ADR-0006](0006-cpu-first-rendering.md) deferred.

## Context

The CPU engine is the reference for every operation and the only path for many of them: exports, layer styles, most filters, and browsers without WebGPU. Its throughput was that of one core. The product specification asks for a multithreaded WebAssembly build validated at startup, with a single-threaded fallback.

Production has been cross-origin isolated since the first deployment, so `SharedArrayBuffer` is available. WebAssembly threads in Rust, however, need the standard library compiled with atomics. Stable Rust ships it without atomics, and rebuilding it (`-Z build-std`) is a nightly-only feature.

## Decision

- The engine parallelizes with **rayon**, natively and in the browser. In the browser, **wasm-bindgen-rayon** runs rayon's pool on Web Workers that share the module's memory.
- **Two builds** of the same engine ship together:
  - the single-threaded build, made with the stable toolchain;
  - the multithreaded build, made with a nightly pinned in `scripts/wasm-threads-toolchain`, std rebuilt with atomics, and shared memory.
- The engine worker loads the multithreaded build when the page is cross-origin isolated and at least two threads are useful (cores − 1, at most 8). It falls back to the single-threaded build on any failure, or when the pool has not started within 10 seconds. Help ▸ About reports the result.
- **Determinism is a requirement.** Work is split only along independent outputs (rows, column strips, tiles), with the sequential arithmetic, and without floating-point reductions across threads. Results are bit-identical for any thread count, and tests compare them.
- Jobs under 32 768 pixels stay on the calling thread, so brush latency is unchanged.

## Alternatives considered

| Alternative | Why not |
|---|---|
| Wait for build-std on stable | No date. Users would keep single-core performance for every CPU operation |
| Only the multithreaded build | Pages without cross-origin isolation (embedding, misconfigured proxies), and browsers that cannot share memory with nested workers, would not run at all |
| Hand-written workers, each with its own copy of the tiles | Copies the document per worker and duplicates the engine's scheduling. Shared memory with rayon keeps one document and one code path |
| `std::thread` on `wasm32-wasip1-threads` | Not a browser target |
| Non-deterministic parallel reductions (faster float sums) | Results would vary with the thread count and differ from the GPU/CPU reference tests |

## Consequences

- At 1080p in Chromium on a 10-vCPU host with 8 threads: recomposites are 3.9× faster, Gaussian blurs 3.2–5.4×, the histogram 3.8×. The figures are in `docs/performance/benchmark-results.md`.
- Two `.wasm` files are built and deployed, 5.7 and 6.0 MiB; a client downloads one of them.
- CI and the web image install the pinned nightly with `rust-src`. Its upgrades are deliberate, and the single-threaded build does not depend on it.
- GPU work is still submitted from the engine worker only.
- Details: [Multithreaded WebAssembly](../architecture/wasm-threads.md).
