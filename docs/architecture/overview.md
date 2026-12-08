# Architecture overview

```text
┌──────────────────────────── Browser ───────────────────────────────┐
│  UI thread (React + Zustand)            Engine worker (module)     │
│  ┌──────────────────────────┐  JSON    ┌────────────────────────┐  │
│  │ menus, tools, panels,    │ commands │ engine-wasm (Rust)     │  │
│  │ dialogs, shortcuts       │ ───────▶ │  document + history    │  │
│  │ viewport overlay (SVG/2D)│ ◀─────── │  filters, tools, text  │  │
│  └──────────────────────────┘  events  │  composite cache       │  │
│         │ IndexedDB (projects,         │  → OffscreenCanvas     │  │
│         │ autosave, preferences)       └────────────────────────┘  │
│         ▼ fetch / XHR (optional, signed-in users only)             │
└─────────┼──────────────────────────────────────────────────────────┘
          ▼
   host NGINX ─▶ rasterveil-web (NGINX: static app, /api proxy)
                       └▶ rasterveil-api (Axum) ─▶ PostgreSQL, project storage, Resend
```

## Principles

- **The engine owns all pixels.**
  - Documents live in the WebAssembly heap of a dedicated module worker.
  - The UI thread never holds image data. It sends commands and receives document info, histograms and thumbnails.
  - The viewport is rendered by the engine straight into a transferred `OffscreenCanvas`.
- **Local first.**
  - Projects are stored in IndexedDB, with autosave and crash recovery.
  - The API is optional. When it is unreachable, the editor works unchanged.
- **Every edit is a transaction.**
  - Commands run inside `doc.begin()` / `doc.commit()`, so each one is a single undo step.
  - Live previews run in a *preview session*: they render as the user drags, then commit once or roll back on cancel.
- **Bounded resources.**
  - Allocations are accounted against a memory budget, and large operations check it first.
  - Parsers enforce size limits.
  - Workers, uploads and password hashing have explicit concurrency limits.

## Components

| Component | Path | Responsibility |
|---|---|---|
| engine-core | `crates/engine-core` | Geometry, pixels, copy-on-write tiles, image buffers, blend modes, masks, memory tracking |
| engine-color | `crates/engine-color` | Color models (HSV/HSL/Lab), RGB spaces, transfer functions |
| engine-filters | `crates/engine-filters` | Adjustments, convolution, blur, morphology, FFT, distortion, resampling, generators |
| engine-document | `crates/engine-document` | Layer tree, layer types, effects, selection, history |
| engine-render | `crates/engine-render` | Compositing, layer effects, composite cache with mip levels, viewport rendering, histograms, thumbnails |
| engine-selection | `crates/engine-selection` | Marquee, lasso, magic wand, color range, refine operations |
| engine-tools | `crates/engine-tools` | Brush engine, healing and patch (repair), gradients, fill, retouching, liquify |
| engine-vector | `crates/engine-vector` | Paths, shapes, rasterization |
| engine-text | `crates/engine-text` | Font registry, shaping, text layout and rasterization |
| engine-codecs | `crates/engine-codecs` | Format sniffing, decoding under limits, encoding, metadata and ICC |
| engine-project | `crates/engine-project` | The `.rvl` container and its manifest |
| engine-wasm | `crates/engine-wasm` | WebAssembly bindings: command dispatcher, sessions, framebuffer |
| wasm-bridge | `packages/wasm-bridge` | TypeScript types and worker protocol |
| web | `apps/web` | React editor |
| api | `apps/api` | Accounts, sessions, cloud projects, preferences, email |

## Data flow for an edit

1. A tool or dialog sends a command, for example `{ cmd: "filter", doc, layer, filter: { gaussian-blur … } }`. It goes through `engine().call()` on the worker client.
2. The worker deserializes the command, runs it in a transaction and marks the dirty regions.
3. The composite cache recomposites only the dirty tiles, or patches the dirty pixels for small regions, then rebuilds the affected mip levels.
4. The next animation frame renders the visible tiles into the `OffscreenCanvas`.
5. The worker posts a document-info event, and the UI updates the history and layer panels.

Further reading:
- [graphics-engine.md](graphics-engine.md)
- [document-model.md](document-model.md)
- [rendering-pipeline.md](rendering-pipeline.md)
- [color-management.md](color-management.md)
- [storage.md](storage.md)
- [authentication.md](authentication.md)
- [infrastructure.md](infrastructure.md)
- [browser-support.md](browser-support.md)
