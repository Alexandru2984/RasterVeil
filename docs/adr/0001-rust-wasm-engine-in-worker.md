# ADR-0001: Rust engine in WebAssembly, in a worker

**Status:** accepted

## Context

A professional editor needs predictable performance on large images, precise numerics at several bit depths, and memory safety when parsing untrusted files. The UI must stay responsive while filters run.

## Decision

The whole pixel engine is written in Rust (`crates/engine-*`) and compiled to `wasm32-unknown-unknown` with SIMD128. It runs in a dedicated **module worker**.

- The UI sends JSON commands (`packages/wasm-bridge` mirrors the types) and receives events.
- Pixels cross the boundary only as typed arrays: thumbnails, exports, and frames rendered into a transferred `OffscreenCanvas`.

## Alternatives

| Alternative | Why not |
|---|---|
| Canvas 2D / WebGL in TypeScript | Weak at high bit depths, hard to make deterministic, and parsers in JS lose memory safety |
| C++ via Emscripten | Comparable speed, but no memory safety for parsers |
| Running WASM on the main thread | Blocks input during heavy operations |

## Trade-offs

- JSON adds serialization cost per command. Commands are small, and bulk data uses typed arrays, so this is negligible next to pixel work.
- A single worker means one operation at a time. This is simple and correct; data parallelism inside the engine would need SharedArrayBuffer threads (see ADR-0006).

## Consequences

- The same engine code runs natively, so tests, benchmarks, fuzzing and the API's upload validation exercise the exact production code.
- The UI never holds pixels, which keeps React state small and fast.
