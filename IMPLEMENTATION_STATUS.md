# Implementation status

Last updated: 2026-12-08. The plan is in `IMPLEMENTATION_PLAN.md`; the summary report is in `docs/FINAL_IMPLEMENTATION_REPORT.md`.

## Done and verified

| Area | State | Verification |
|---|---|---|
| Engine (Rust → WebAssembly) | Tiles, document model and history, CPU compositor with 27 blend modes, groups, clipping, masks, layer styles, adjustment and fill layers, smart objects and smart filters, filters, selections, 32 tools, vector shapes, text, codecs, `.rvl` projects, PSD/PSB and OpenRaster interchange, color space conversion | Unit, property and round-trip tests; clippy with `-D warnings` |
| GPU rendering (WebGPU) | `engine-gpu`: WGSL compositor for every blend mode, depth, mask, group, clipping and adjustment type, GPU composite cache with mips, viewport presentation, memory budget with CPU fallback, device-loss recovery and fallback to the CPU renderer, renderer preference and `?renderer=cpu`. GPU processing: Gaussian/box blur, unsharp mask, high pass, sharpen and edge detection on layer pixels (applied and previewed), the composite histogram and Navigator thumbnails; per-chunk CPU fallback; GPU work counters in About. Software adapters skipped by default (measured slower than the CPU; `?gpu=software` forces them). In-browser CPU-vs-GPU benchmark (`/bench.html`) | CPU/GPU equivalence tests on Mesa lavapipe (`RV_REQUIRE_GPU=1` in CI): filters bit-exact at every depth, histogram bins identical; host-level GPU command tests; Playwright WebGPU project on SwiftShader (pixel equality with the CPU renderer, GPU filter and histogram equal to the CPU's, device loss, fallback) |
| Web app | Full editor shell: menus, panels, dialogs with live previews, IndexedDB library with autosave and recovery, offline service worker, browser capability check, accounts UI | Vitest unit tests; Playwright end-to-end tests (painting, filters, layers, PNG/PSD/ORA export and reopen, color space conversion, local library, cloud round trip, deployment headers) |
| API | Accounts with email verification and reset, TOTP 2FA, device sessions, cloud projects with versions, conflicts and quotas, synced preferences, data export, account deletion, OpenAPI | Unit tests and integration flows against PostgreSQL, including cross-account access checks |
| Security | CSP and isolation headers, CSRF layers, rate limits, Argon2id, encrypted TOTP secrets, bounded parsers | Fuzzing of every untrusted-input parser (`docs/security/fuzzing.md`); `cargo deny`, `cargo audit` and `pnpm audit` clean |
| Performance | Benchmarks for compositing, filters, codecs and projects; compositor optimized 2.1–2.5× | `docs/performance/` |
| Deployment | Docker Compose (web, api, db), host NGINX with TLS, deploy, rollback, backup and restore scripts | Live at https://rasterveil.micutu.com; smoke test and public browser tests pass; restore validated into an isolated database |

## Known limitations

| Area | Limitation |
|---|---|
| Rendering | WebGPU composites and presents the viewport, and runs the six local filters, the histogram and thumbnails (ADR-0012). Layer styles, the other filters, destructive adjustments and exports still run on the single-threaded CPU reference. The GPU path has been verified on software adapters (Mesa lavapipe, SwiftShader) and not yet on hardware GPUs; no GPU performance figures are claimed |
| Color | No pixel conversion through embedded ICC profiles; profiles are kept and shown as preserved but not applied. No display color management, soft-proofing or CMYK. Conversions exist only between the five built-in working spaces |
| PSD | Text and smart objects import as pixels; layer styles, vector masks and adjustment layers without pixels are not imported (each reported). Export rasterizes text and shapes and leaves out layer styles and adjustments (visible only in the flattened image). Validated with psd-tools, not with files saved by Photoshop itself. Indexed, CMYK, Lab, duotone, multichannel and bitmap documents are refused |
| OpenRaster | No masks, clipping or fill opacity in the format: masks and fill are applied to the pixels, clipped layers are exported unclipped (reported) |
| Repair fill | Diffusion inpainting from the selection border; it does not synthesize texture (no exemplar-based content-aware fill) |
| Browsers | Automated end-to-end tests run in Chromium only. Firefox and Safari meet the feature baseline but have not been verified end to end |
| Email | Production runs with email delivery disabled until a dedicated Resend API key is configured. Registration is closed automatically while email is disabled |
| Storage | Cloud projects use a filesystem volume; there is no S3/R2 backend (ADR-0010) |
| Fuzzing | Short campaigns (5–10 minutes per target); no continuous fuzzing |
| Benchmarks | Native measurements only; no browser (WebAssembly) figures are claimed |
