# Implementation Status

## Engine (Rust) — done, tested
core, color, filters, document, render (CPU viewport), selection, tools, codecs, project (.rvl),
vector, text, wasm bindings. `cargo test --workspace` passes; clippy clean.
Not started: engine-gpu (WebGPU), PSD and OpenRaster import/export.

## WebAssembly bridge — done
- `engine-wasm`: JSON command dispatcher, stroke/liquify/preview sessions, render, import,
  export and project bindings; native tests. `scripts/build-wasm.sh` verified with a Node smoke test.
- `packages/wasm-bridge`: TypeScript mirror of engine types, commands and worker protocol.

## Web app (`apps/web`) — in progress, does not build yet
Done: pnpm workspace, Vite/TS/ESLint config, engine worker and client, stores (docs, tools, ui),
actions (open/place/save/autosave/export/previews), IndexedDB project library, viewport
(OffscreenCanvas, overlay, rulers, guides, marching ants), all tools, menus and shortcut registry,
filter/adjustment catalog, toolbar, options bar, layers panel.

Next, in order:
1. Remaining panels: History, Properties, Color, Histogram, Navigator, Info, status bar.
2. Dialogs: new document, image/canvas size, rotate, export, filter/adjustment (generic params,
   Levels/Curves/Gradient Map/LUT editors, live preview), layer style, layer properties, smart
   filters, modify selection, color range, fill, stroke, displace, color picker, projects,
   shortcuts, about, preferences, confirm-close, toasts.
3. `App.tsx`, `main.tsx`, `styles.css` (theme tokens: panel, panel-2, raised, hover, input, line,
   fg, muted, accent, accent-hover, danger, warning, workspace; `.checker` class), bundled fonts
   (Roboto/Lato with licenses), autosave timer; then `pnpm typecheck`, `lint` and `build`.

## Not started
Backend (`apps/api`), vitest/playwright/fuzz/benchmarks, CI, ADRs and final docs,
Docker/NGINX deployment for rasterveil.micutu.com, push to origin.
