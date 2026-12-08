# Final implementation report

**Date:** 2026-12-08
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
| 5. Professional | Advanced state preserved through save/load | `.rvl` round-trip tests at 8, 16 and 32-bit with masks and selections, shared-tile storage and forward-compatible placeholders; PSD/OpenRaster import and export; color space conversion with undo |
| 6. Backend | Auth flows and sync work without interfering with local editing | Six PostgreSQL integration flows: registration, verification, 2FA, reset, sessions, versions, conflicts, quotas, cross-account 404s. Browser cloud round trip |
| 7. Security and performance | Security tests pass; benchmarks documented | Seven fuzz targets covering every untrusted-input parser; dependency audits clean; benchmarks and a 2.1–2.5× compositor optimization |
| 8. Deployment | Public hostname passes browser smoke tests | 12-check smoke test and public Playwright suite (headers, CSP, isolation, WebAssembly, service worker) pass. Backup restore validated in isolation |

## Verification summary (latest runs)

| Suite | Result |
|---|---|
| Engine unit, property and round-trip tests (`cargo test`, excluding the API) | 171 passed |
| API unit tests and PostgreSQL integration flows | 16 and 6 passed |
| GPU compositor (`cargo test -p engine-gpu`, Mesa lavapipe) | 20 passed: plan and allocator, CPU/GPU equivalence for every blend mode, depth, adjustment, group, clipping, mask and fill case, presentation, invalidation, budget fallback, device loss |
| Web unit tests (Vitest) | 24 passed |
| Browser end-to-end (Playwright, Chromium) | The 7 editor tests and the deployment checks passed against the public site (release `56e7545264d2`); the cloud round trip passed against a local API |
| Browser end-to-end, WebGPU (Playwright, Chromium on SwiftShader) | 3 passed against the production build: WebGPU frames equal CPU frames (0 of 839,280 pixels differ), device-loss recovery and CPU fallback, `?renderer=cpu` |
| Lints | `cargo clippy -D warnings`, `cargo fmt --check`, `tsc`, ESLint: clean |
| Dependencies | `cargo audit`: 0 vulnerabilities (2 accepted "unmaintained" notices). `cargo deny` passes. `pnpm audit`: no vulnerabilities |
| Fuzzing | 7 targets, 0 crashes; see `docs/security/fuzzing.md` |
| Interoperability | PSD validated in both directions against psd-tools 1.27 (renders match within 1/255). OpenRaster validated with Python `zipfile` and Pillow |

## Size and performance

| Item | Value |
|---|---|
| Engine | 5.56 MB WebAssembly, 1.78 MB gzip-compressed |
| Container images | API 66 MB, web 117 MB |
| Benchmarks | Full recomposite of a 2048², 4-layer document in 300 ms (native, single thread); project save 1.2 GiB/s and load 2.3 GiB/s. All figures, with methodology, are in `docs/performance/` |

## Documentation map

| Topic | Location |
|---|---|
| Architecture | `docs/architecture/` (overview, engine, document model, rendering, GPU rendering, color, storage, authentication, infrastructure, browser support) |
| Decisions | `docs/adr/` (12 ADRs) |
| Formats | `docs/file-formats/` (`.rvl`, PSD, OpenRaster) |
| Security | `SECURITY.md`, `docs/security/` (fuzzing, dependencies) |
| API | `docs/api/README.md`, and the OpenAPI document served at `/api/v1/openapi.json` |
| Operations | `docs/deployment/README.md` (deploy, rollback, backup, restore) |
| Limitations | `IMPLEMENTATION_STATUS.md` |

## Known limitations

The full list is in `IMPLEMENTATION_STATUS.md`. The most significant:
- WebGPU composites and presents the viewport. Filters, layer styles and exports run on the single-threaded CPU reference. The GPU path is verified on software adapters only.
- Embedded ICC profiles are kept but not applied, and there is no display color management.
- PSD layer styles and adjustment layers are not converted.
- Repair fill is diffusion-based; it does not synthesize texture.
- Automated browser tests cover Chromium only.

## Operator actions outstanding

| Action | Detail |
|---|---|
| **Email delivery** | Production runs with `EMAIL_TRANSPORT=disabled`, so registration is closed. To open it, put a dedicated Resend API key (for the sending domain) in `infra/secrets/resend_api_key`, set `EMAIL_TRANSPORT=resend` in `.env`, and redeploy with `scripts/deploy.sh` |
| **Backups** | `scripts/backup.sh` is manual. Schedule it, for example with a systemd timer, and copy the archives off the host |
