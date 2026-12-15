# Final implementation report

**Date:** 2026-12-09
**Production:** https://rasterveil.micutu.com

RasterVeil is a local-first, browser-based image editor:
- a Rust pixel engine compiled to WebAssembly, running in a worker;
- a React/TypeScript interface;
- an optional Axum/PostgreSQL backend for accounts and cloud projects.

All image processing uses classical, deterministic algorithms. There is no generative AI, no machine learning, no third-party scripts and no telemetry.

## Phases and acceptance

| Phase | Acceptance criterion | Evidence |
|---|---|---|
| 0. Environment | Host conventions documented; no interference with other services | Dedicated Compose project, loopback port, its own virtual host and certificate. Unrelated sites verified unaffected after each deploy |
| 1. Foundation | Browser shows engine-rendered pixels | Worker, OffscreenCanvas viewport; end-to-end painting test |
| 2. Graphics core | Multi-layer documents render correctly and survive undo/redo | Compositor and history unit and property tests; tiled-versus-whole composite equality test |
| 3. Core editor | Import → edit → save → reopen → export with verified pixels | Playwright: paint, undo, layers, PNG export with dimension checks, local library reopen |
| 4. Advanced editing | Non-destructive edits on real image data | Adjustment and fill layers, live-preview filters, layer styles, vectors and text; end-to-end filter preview test |
| 5. Professional | Advanced state preserved through save/load | `.rvl` round-trip tests at 8, 16 and 32-bit with masks and selections, shared-tile storage and forward-compatible placeholders; PSD/OpenRaster import and export; color space conversion with undo; embedded ICC profiles applied on open, place, export and display |
| 6. Backend | Auth flows and sync work without interfering with local editing | Six PostgreSQL integration flows: registration, verification, 2FA, reset, sessions, versions, conflicts, quotas, cross-account 404s. Browser cloud round trip |
| 7. Security and performance | Security tests pass; benchmarks documented | Eight fuzz targets covering every untrusted-input parser; dependency audits clean; native and in-browser benchmarks; a 2.1–2.5× compositor optimization; multithreaded WebAssembly with a single-threaded fallback |
| 8. Deployment | Public hostname passes browser smoke tests | 12-check smoke test and public Playwright suite (headers, CSP, isolation, WebAssembly, service worker) pass. Backup restore validated in isolation |

## Verification summary (latest runs)

| Suite | Result |
|---|---|
| Engine unit, property and round-trip tests (`cargo test`, excluding the API and GPU suites) | 190 passed, including bit-identity across thread counts for filters, adjustments, compositing, the cache, tiles and the viewport |
| API unit tests and PostgreSQL integration flows | 16 and 6 passed |
| GPU (`cargo test -p engine-gpu` and `-p engine-wasm --test gpu_commands`, Mesa lavapipe, `RV_REQUIRE_GPU=1`) | 32 passed. They cover:<br>• plan and allocator<br>• CPU/GPU equivalence for every blend mode, depth, adjustment, group, clipping, mask and fill case<br>• presentation and invalidation<br>• display conversion of non-sRGB documents, identical to the CPU at 1:1<br>• budget fallback and device loss<br>• filters bit-exact at u8/u16/f32, with selection and locks<br>• histogram bins identical<br>• offscreen thumbnails<br>• GPU filter commands and previews through the engine host |
| Web unit tests (Vitest) | 26 passed |
| Browser end-to-end (Playwright 1.65: Chromium 159, Firefox 159, WebKit 27.2) | The 7 editor tests, the ICC test, the threads test and the deployment checks passed in each browser against the public site (release `d63ebe7768a2`); the cloud round trip passed against a local API |
| Browser end-to-end, WebGPU (Playwright, Chromium on SwiftShader) | 6 passed against the production build:<br>• WebGPU frames equal CPU frames (0 of 839,280 pixels differ), also for a Display P3 document converted for display<br>• a GPU-computed Gaussian blur equals the CPU result (no pixel differs by more than 1), with equal histogram statistics<br>• device-loss recovery and CPU fallback<br>• `?renderer=cpu`<br>• software adapters declined by default |
| Lints | `cargo clippy -D warnings`, `cargo fmt --check`, `tsc`, ESLint: clean |
| Dependencies | `cargo audit`: 0 vulnerabilities (2 accepted "unmaintained" notices). `cargo deny` passes. `pnpm audit`: no vulnerabilities |
| Fuzzing | 8 targets, 0 crashes; see `docs/security/fuzzing.md` |
| Interoperability | PSD validated in both directions against psd-tools 1.27 (renders match within 1/255). OpenRaster validated with Python `zipfile` and Pillow |

## Size and performance

| Item | Value |
|---|---|
| Engine | WebAssembly: single-threaded build 6.01 MiB (1.98 MiB gzip-compressed), multithreaded build 6.29 MiB (1.96 MiB); a client downloads one |
| Container images | API 66 MB, web 117 MB |
| Benchmarks | Natively: full recomposite of a 2048², 4-layer document in 301 ms on 1 thread and 61 ms on 8; project save 1.2 GiB/s and load 2.3 GiB/s.<br>In Chromium (WebAssembly, 1080p, 4 layers, medians): recomposite 291 ms on 1 thread, 74 ms on 8; σ 8 Gaussian blur 826 → 152 ms; composite histogram 261 → 68 ms.<br>`/bench.html` compares CPU and WebGPU per operation on any device. All figures, with methodology, are in `docs/performance/` |

## Documentation map

| Topic | Location |
|---|---|
| Architecture | `docs/architecture/` (overview, engine, document model, rendering, GPU rendering, WebAssembly threads, color, storage, authentication, infrastructure, browser support) |
| Decisions | `docs/adr/` (14 ADRs) |
| Formats | `docs/file-formats/` (`.rvl`, PSD, OpenRaster) |
| Security | `SECURITY.md`, `docs/security/` (fuzzing, dependencies) |
| API | `docs/api/README.md`, and the OpenAPI document served at `/api/v1/openapi.json` |
| Operations | `docs/deployment/README.md` (deploy, rollback, backup, restore) |
| Limitations | `IMPLEMENTATION_STATUS.md` |

## Known limitations

The full list is in `IMPLEMENTATION_STATUS.md`. The most significant:
- WebGPU composites and presents the viewport, and runs the local filters, the histogram and thumbnails. Layer styles, the other filters and exports run on the CPU reference, multithreaded when the page is cross-origin isolated.
- The GPU path is verified on software adapters only, and no physical-GPU timings exist. Software adapters measured about 100× slower than the CPU renderer for compositing, so they are not used by default.
- Color management uses relative colorimetric intent only, without CMYK or soft-proofing, and the canvas is sRGB: wider working spaces are clipped to sRGB on screen.
- PSD layer styles and adjustment layers are not converted.
- Content-aware fill is patch-based (PatchMatch), without color adaptation or a sampling-area brush, and limited to 8 MP of selection and sampling area.
- Automated browser tests use Playwright's Chromium, Firefox and WebKit builds; Safari itself, Edge and mobile browsers have not been tested, and WebGPU is tested in Chromium only.

## Operator actions outstanding

| Action | Detail |
|---|---|
| **Email delivery** | Production runs with `EMAIL_TRANSPORT=disabled`, so registration is closed. To open it, put a dedicated Resend API key (for the sending domain) in `infra/secrets/resend_api_key`, set `EMAIL_TRANSPORT=resend` in `.env`, and redeploy with `scripts/deploy.sh` |
| **Backups** | `scripts/backup.sh` is manual. Schedule it, for example with a systemd timer, and copy the archives off the host |
