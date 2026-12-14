# Architecture decision records

| ADR | Decision |
|---|---|
| [0001](0001-rust-wasm-engine-in-worker.md) | Rust engine compiled to WebAssembly, running in a module worker with a JSON command protocol |
| [0002](0002-tile-size.md) | 256 × 256 sparse tiles |
| [0003](0003-pixel-formats.md) | Straight-alpha storage at the document depth, premultiplied f32 processing |
| [0004](0004-history-structural-sharing.md) | Undo history by structural sharing of copy-on-write tiles |
| [0005](0005-color-management.md) | Tagged built-in working spaces (amended by 0014) |
| [0006](0006-cpu-first-rendering.md) | CPU reference compositor with a mip-mapped composite cache (amended by 0012) |
| [0007](0007-native-project-format.md) | `.rvl`: checksummed resource container with a JSON manifest |
| [0008](0008-browser-storage.md) | IndexedDB project library, local first |
| [0009](0009-sessions-and-csrf.md) | Server-side cookie sessions with layered CSRF defence |
| [0010](0010-object-storage.md) | Filesystem object storage behind a narrow interface |
| [0011](0011-deployment-architecture.md) | Docker Compose behind the host reverse proxy |
| [0012](0012-webgpu-compositing.md) | WebGPU compositing and presentation, tested against the CPU reference, with device-loss recovery and CPU fallback |
| [0013](0013-multithreaded-webassembly.md) | Multithreaded WebAssembly (rayon on a worker pool) with a single-threaded fallback; deterministic results |
| [0014](0014-icc-profiles.md) | ICC profiles applied with moxcms on open, place, export and display; working spaces stay built-in |
