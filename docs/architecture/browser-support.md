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
| Cross-origin isolation (COOP and COEP headers) and shared WebAssembly memory | `crossOriginIsolated` is true in production. The engine runs multithreaded on a worker pool ([WebAssembly threads](wasm-threads.md)); Help ▸ About shows the thread count | The single-threaded engine, with the reason in Help ▸ About. That includes a pool that fails to start within 10 seconds |
| Pointer Events pressure | Brush size and opacity dynamics | Constant pressure (mouse) |
| `navigator.storage.persist()` | Asks the browser not to evict the library | Best-effort storage |
| AVIF, HEIF, JPEG XL decoding | Opened through the browser's decoder (`createImageBitmap`) | A clear "format not supported by this browser" message |
| Async Clipboard API (`clipboard.read`) | Edit ▸ Paste reads images | Ctrl+V paste events always work |
| File Handling / Launch Queue | Opening files from the OS when installed as an app | File ▸ Open |
| Service worker | Offline app shell | Online only |

## Tested

- Automated end-to-end tests (Playwright) run in Chromium, both against the production build and against the deployed site. They cover painting, undo/redo, filters with preview, layers, PNG export with pixel checks, local save and reopen, embedded ICC profiles (converted on open, or kept and applied later, with the displayed color checked), the account and cloud round trip, and deployment headers.
- A second Chromium project enables WebGPU on SwiftShader (software Vulkan). Its tests open the editor with `?gpu=software`. They check:
  - that the viewport uses WebGPU, and that WebGPU frames equal CPU frames, also for a Display P3 document converted for display;
  - that GPU filters and the GPU histogram equal the CPU results;
  - that without the parameter the software adapter is declined;
  - device loss: recovery first, then the CPU fallback on a new canvas. Headless Chromium needs the flags in `apps/web/playwright.config.ts`; without them it loses the device on the first canvas present.
- `e2e/threads.spec.ts` checks that the production build runs multithreaded when cross-origin isolated (4 threads), and that its exported pixels equal the single-threaded engine's after a blur and an unsharp mask.
- Firefox and WebKit projects run the editor, ICC, retouching, channels, Select and Mask, threads and deployment tests with Playwright's builds (Firefox 159 and WebKit 27.2 with Playwright 1.65). Their headless builds have no WebGPU adapter, so they use the CPU renderer. CI installs all three browsers. On a host without the Firefox and WebKit system libraries, run them in the Playwright image:

  ```sh
  docker run --rm --network none --ipc=host --user "$(id -u):$(id -g)" -e HOME=/tmp \
    -v "$PWD:$PWD" -w "$PWD/apps/web" mcr.microsoft.com/playwright:v1.65.2-noble \
    npx playwright test --project=firefox --project=webkit
  ```

  The first run found two incompatibilities, both fixed:
  - WebKit refuses Blobs in IndexedDB in ephemeral sessions, which Playwright's contexts and Safari private windows use. The library now stores project bytes and thumbnails as ArrayBuffers, and still reads the Blobs that earlier versions wrote.
  - Firefox fired a `cancel` event before the `change` event of a successful pick, so File ▸ Open ignored the file. Only `change` events now deliver files.
- Playwright's WebKit is not Safari: Safari itself, Edge, and mobile browsers have not been tested.
