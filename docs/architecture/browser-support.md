# Browser support

## Baseline

The baseline is the current release of the following browsers:

| Browser | Minimum version |
|---|---|
| Chrome / Edge | 91 |
| Firefox | 89 |
| Safari | 16.4 |

Every one of these supports everything the editor requires:

| Feature | Used for |
|---|---|
| WebAssembly SIMD128, bulk memory, non-trapping float-to-int, sign extension | The engine is compiled with these target features (`.cargo/config.toml`) |
| Module workers | The engine runs in `new Worker(url, { type: "module" })` |
| IndexedDB | Local project library and autosave |
| ES2022 | Build target |

`src/lib/support.ts` validates tiny WebAssembly modules at startup, one per required feature. If a feature is missing, the app shows an "Unsupported browser" message instead of failing with an opaque compile error.

## Progressive features

| Feature | When available | Fallback |
|---|---|---|
| `OffscreenCanvas` (transferControlToOffscreen) | The worker renders straight into the viewport canvas | The worker posts `ImageBitmap`s and the UI thread draws them |
| WebGPU in workers, on a hardware adapter (Chrome/Edge 113+ and other browsers as they enable it) | The viewport is composited and presented on the GPU, which also runs the local filters, the histogram and thumbnails ([GPU rendering](gpu-rendering.md)); the status bar shows "WebGPU" | The CPU renderer. That includes software-only adapters (unless `?gpu=software`) and a lost device that cannot be re-created. Edit ▸ Preferences ▸ Rendering or `?renderer=cpu` forces it |
| Cross-origin isolation (COOP and COEP headers) | `crossOriginIsolated` is true in production; reported in Help ▸ About | Not required: the engine is single-threaded |
| Pointer Events pressure | Brush size and opacity dynamics | Constant pressure (mouse) |
| `navigator.storage.persist()` | Asks the browser not to evict the library | Best-effort storage |
| AVIF, HEIF, JPEG XL decoding | Opened through the browser's decoder (`createImageBitmap`) | A clear "format not supported by this browser" message |
| Async Clipboard API (`clipboard.read`) | Edit ▸ Paste reads images | Ctrl+V paste events always work |
| File Handling / Launch Queue | Opening files from the OS when installed as an app | File ▸ Open |
| Service worker | Offline app shell | Online only |

## Tested

- Automated end-to-end tests (Playwright) run in Chromium, both against the production build and against the deployed site. They cover painting, undo/redo, filters with preview, layers, PNG export with pixel checks, local save and reopen, the account and cloud round trip, and deployment headers.
- A second Chromium project enables WebGPU on SwiftShader (software Vulkan). Its tests open the editor with `?gpu=software`. They check:
  - that the viewport uses WebGPU, and that WebGPU frames equal CPU frames;
  - that GPU filters and the GPU histogram equal the CPU results;
  - that without the parameter the software adapter is declined;
  - device loss: recovery first, then the CPU fallback on a new canvas. Headless Chromium needs the flags in `apps/web/playwright.config.ts`; without them it loses the device on the first canvas present.
- Firefox and WebKit are not part of the automated suite yet. They meet the feature baseline, but they have not been verified end to end.
