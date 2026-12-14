# Implementation status

Last updated: 2026-12-09. The plan is in `IMPLEMENTATION_PLAN.md`; the summary report is in `docs/FINAL_IMPLEMENTATION_REPORT.md`.

## Done and verified

| Area | State | Verification |
|---|---|---|
| Engine (Rust → WebAssembly) | Tiles, document model and history, CPU compositor with 27 blend modes, groups, clipping, masks, layer styles, adjustment and fill layers, smart objects and smart filters, filters, selections, 32 tools, vector shapes, text, codecs, `.rvl` projects, PSD/PSB and OpenRaster interchange, color space conversion, ICC profiles (moxcms) | Unit, property and round-trip tests; clippy with `-D warnings` |
| Multithreading | rayon parallelizes compositing, the viewport cache and sampling, the composite histogram, blurs, the median and the sharpening/edge filters, destructive adjustments, and tile reads and writes. In the browser, a multithreaded WebAssembly build (wasm-bindgen-rayon, pinned nightly) runs on a worker pool when the page is cross-origin isolated; otherwise, or if the pool fails to start, the single-threaded build runs. About reports the thread count and the reason for a fallback; `?threads=N` overrides it (ADR-0013) | Bit-identity tests between 1 and 2–8 threads for filters, adjustments, compositing, the cache, tiles and the viewport; Playwright test: `?threads=4` and `?threads=1` export byte-identical PNGs after a blur and an unsharp mask |
| GPU rendering (WebGPU) | `engine-gpu`: WGSL compositor for every blend mode, depth, mask, group, clipping and adjustment type, GPU composite cache with mips, viewport presentation, memory budget with CPU fallback, device-loss recovery and fallback to the CPU renderer, renderer preference and `?renderer=cpu`. GPU processing: Gaussian/box blur, unsharp mask, high pass, sharpen and edge detection on layer pixels (applied and previewed), the composite histogram and Navigator thumbnails; per-chunk CPU fallback; GPU work counters in About. Software adapters skipped by default (measured slower than the CPU; `?gpu=software` forces them). In-browser CPU-vs-GPU benchmark (`/bench.html`) | CPU/GPU equivalence tests on Mesa lavapipe (`RV_REQUIRE_GPU=1` in CI): filters bit-exact at every depth, histogram bins identical; host-level GPU command tests; Playwright WebGPU project on SwiftShader (pixel equality with the CPU renderer, GPU filter and histogram equal to the CPU's, device loss, fallback) |
| Web app | Full editor shell: menus, panels, dialogs with live previews, IndexedDB library with autosave and recovery, offline service worker, browser capability check, accounts UI | Vitest unit tests; Playwright end-to-end tests in Chromium, Firefox and WebKit (painting, filters, layers, PNG/PSD/ORA export and reopen, color space conversion, ICC profiles on open and on screen, local library, cloud round trip, deployment headers) |
| API | Accounts with email verification and reset, TOTP 2FA, device sessions, cloud projects with versions, conflicts and quotas, synced preferences, data export, account deletion, OpenAPI | Unit tests and integration flows against PostgreSQL, including cross-account access checks |
| Security | CSP and isolation headers, CSRF layers, rate limits, Argon2id, encrypted TOTP secrets, bounded parsers | Fuzzing of every untrusted-input parser (`docs/security/fuzzing.md`); `cargo deny`, `cargo audit` and `pnpm audit` clean |
| Performance | Benchmarks for compositing, filters, codecs and projects, natively and in the browser (`/bench.html`, CPU vs WebGPU, 1–N threads); compositor optimized 2.1–2.5×; in Chromium with 8 threads, recomposites 3.9× and Gaussian blurs 3.2–5.4× faster than single-threaded | `docs/performance/` |
| Deployment | Docker Compose (web, api, db), host NGINX with TLS, deploy, rollback, backup and restore scripts | Live at https://rasterveil.micutu.com; smoke test and public browser tests pass; restore validated into an isolated database |

## Known limitations

| Area | Limitation |
|---|---|
| Rendering | WebGPU composites and presents the viewport, and runs the six local filters, the histogram and thumbnails (ADR-0012). Layer styles, the other filters, destructive adjustments and exports run on the CPU reference, multithreaded where the browser allows it. The GPU path has been verified on software adapters (Mesa lavapipe, SwiftShader) and not yet on hardware GPUs; no GPU performance figures are claimed |
| Color | Embedded RGB and gray ICC profiles are applied (ADR-0014), with relative colorimetric intent only: no perceptual intent, black point compensation, soft-proofing, CMYK or Lab documents. Some LUT-based profiles that moxcms cannot connect are ignored with a warning. The canvas is sRGB: wider working spaces are clipped to sRGB on screen, even on wide-gamut displays |
| PSD | Text and smart objects import as pixels; layer styles, vector masks and adjustment layers without pixels are not imported (each reported). Export rasterizes text and shapes and leaves out layer styles and adjustments (visible only in the flattened image). Validated with psd-tools, not with files saved by Photoshop itself. Indexed, CMYK, Lab, duotone, multichannel and bitmap documents are refused |
| OpenRaster | No masks, clipping or fill opacity in the format: masks and fill are applied to the pixels, clipped layers are exported unclipped (reported) |
| Repair fill | Diffusion inpainting from the selection border; it does not synthesize texture (no exemplar-based content-aware fill) |
| Browsers | Automated end-to-end tests run in Chromium, Firefox and WebKit (Playwright's builds); WebGPU is tested in Chromium only. Safari itself, Edge and mobile browsers have not been tested |
| Email | Production runs with email delivery disabled until a dedicated Resend API key is configured. Registration is closed automatically while email is disabled |
| Storage | Cloud projects use a filesystem volume; there is no S3/R2 backend (ADR-0010) |
| Fuzzing | Short campaigns (5–10 minutes per target); no continuous fuzzing |
| Benchmarks | Measured on one shared 10-vCPU server, in headless Chromium for the browser figures. No physical GPU has been measured |
| Threads | The multithreaded build depends on a pinned nightly toolchain (build-std). Pages without cross-origin isolation, for example when the app is embedded, run single-threaded |
