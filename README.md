# RasterVeil

RasterVeil is a professional, local-first image editor that runs in the browser. Its pixel engine is written in Rust and compiled to WebAssembly. The interface is built with React and TypeScript.

Images never leave the device unless the user signs in and explicitly saves a project to the cloud. The editor uses no generative AI or machine learning: every operation is a classical, deterministic image-processing algorithm.

**Production:** <https://rasterveil.micutu.com>

## Features

### Documents
- Tiled raster storage: 256 × 256 tiles with copy-on-write.
- 8-bit, 16-bit and 32-bit float documents.
- Memory accounting with a configurable budget.
- Unlimited history within that budget, with transactional, single-step operations.

### Layers
- Layer types: raster, group, adjustment, fill (solid, gradient), text, vector shape and smart object.
- Smart filters.
- 27 blend modes.
- Opacity and fill.
- Layer masks, locks and clipping.

### Layer styles
Drop shadow, inner shadow, outer glow, inner glow, stroke, color overlay, gradient overlay, and bevel and emboss.

### Tools (40)
- **Move and transform:** move, artboard, free transform, puppet warp, perspective warp, crop.
- **Selection:** marquee, lasso, polygonal lasso, quick selection, magic wand.
- **Painting:** brush, pencil, color replacement, mixer brush, history brush, eraser, background eraser, magic eraser, clone stamp, pattern stamp, gradient, paint bucket (color or pattern), eyedropper.
- **Retouching:** content-aware fill, content-aware scale, content-aware move, spot healing (content-aware or proximity match), healing brush, patch, blur, sharpen, smudge, dodge, burn, sponge.
- **Vector and text:** pen (shape, path or selection), path selection and direct selection, type, rectangle, ellipse, polygon, line.
- **Other:** liquify, hand, zoom.

### Brushes
- **Brush Settings** (F5): round or sampled tips with flips; Shape Dynamics, Scattering, Texture, Dual Brush, Color Dynamics and Transfer, each switched on or off, with pen pressure, fade and tilt controls.
- **Brushes panel:** presets, and Import Brushes… for Photoshop ABR files (versions 1, 2, 6, 7 and 10).
- **Edit ▸ Define Brush Preset / Define Pattern** from the selection. Patterns fill (Edit ▸ Fill, the paint bucket), stamp and texture brushes.
- Tips and patterns are stored in the browser on this device (IndexedDB) and never uploaded.

### Type
- **Character and Paragraph panels:** bundled Roboto/Lato or local TTF/OTF/TTC fonts, per-range character styling, tracking, kerning, horizontal/vertical scaling, baseline shift, All/Small Caps, superscript/subscript, underline/strikethrough, OpenType features (`liga`, `calt`, `dlig`, `swsh`, `salt`, `titl`, `ordn`, `frac`, `onum`, `tnum`, `ss01`–`ss20`), paragraph indents, paragraph spacing and justified alignment.
- **Paragraph boxes:** drag to size, resize with canvas handles, convert between point and paragraph text, with overset detection.
- **Type on a Path and Warp Text:** set type along any active path (offset, flip, release), deform text with 15 Warp Text styles previewed live, and convert text to a Work Path or vector Shape layer. See [docs/algorithms/type.md](docs/algorithms/type.md).

### Adjustments
Brightness/contrast, levels, curves, exposure, vibrance, hue/saturation, color balance, white balance, black & white, photo filter, channel mixer, selective color, invert, threshold, posterize, gradient map, and 3D LUTs (`.cube`).

All of them are available destructively or as adjustment layers.

Applied to a layer's pixels only:
- **Auto commands:** Auto Tone, Auto Contrast, Auto Color, and the Auto button of Levels.
- **Image adjustments:** Shadows/Highlights, HDR Toning, Desaturate, Equalize, Match Color, Replace Color.

See [docs/algorithms/tonal.md](docs/algorithms/tonal.md).

### Filters
- **Blur:** Gaussian, box, motion, spin, zoom, surface, bilateral, Lens Blur (aperture shape, specular highlights, depth map).
- **Blur Gallery:** Field Blur (pins placed on the image), Iris Blur, Tilt-Shift, with light bokeh and grain.
- **Noise:** add noise, median, Reduce Noise, Dust & Scratches.
- **Sharpen:** sharpen, unsharp mask, Smart Sharpen (removes Gaussian, lens or motion blur), high pass.
- **Render:** Clouds, Difference Clouds, Lens Flare, Lighting Effects.
- **Stylize:** emboss, find edges, Canny edges, oil paint, Wind, Tiles, Extrude, Diffuse, Glowing Edges.
- **Pixelate:** mosaic, halftone, dither.
- **Distort:** twirl, pinch, wave, ripple, shear, spherize, zigzag, polar coordinates, lens correction, displace.
- **Other:** morphology, Custom (5×5 kernel), Offset, FFT low-pass and high-pass.

See [docs/algorithms/filters.md](docs/algorithms/filters.md) for how the newer filters work.

- **Camera Raw Filter** (Shift+Ctrl+A):
  - white balance, exposure, contrast, highlights, shadows, whites, blacks;
  - texture, clarity, dehaze, vibrance, saturation;
  - an eight-band color mixer and color grading wheels;
  - luminance and color noise reduction, sharpening, vignette.

  It is also available as a smart filter.

Every filter has a live preview.

### Rendering
- WebGPU, where the browser provides it:
  - compositing of every blend mode, mask, group and adjustment layer, with a GPU tile cache and mips;
  - viewport presentation;
  - Gaussian and box blur, unsharp mask, high pass, sharpen and edge detection;
  - the histogram and Navigator thumbnails.
- Every GPU operation is tested against the CPU reference.
- The CPU renderer (WebAssembly) takes over when WebGPU is missing, when the device is lost, or when the user chooses it (Preferences ▸ Rendering, or `?renderer=cpu`). See [docs/architecture/gpu-rendering.md](docs/architecture/gpu-rendering.md).
- The CPU engine is multithreaded: compositing, filters, the histogram and tile I/O run on a pool of workers sharing the engine's memory. Results are bit-identical with any thread count. Pages without cross-origin isolation get the single-threaded build. See [docs/architecture/wasm-threads.md](docs/architecture/wasm-threads.md).

### Selection
- Quick Selection tool (W): brush over an object and the selection grows to its edges (graph cut with color models, solved around each stroke); Shift adds, Alt subtracts, Auto-Enhance refines the brushed edges.
- Select and Mask (Alt+Ctrl+R): edge refinement by matting within a radius of the selection edge (color sampling and a guided filter), Smooth, Feather, Contrast, Shift Edge, color decontamination, and output to the selection, a layer mask, a new layer or a new layer with a mask. Views: Overlay, On Black, On White, Black & White, Marching Ants, On Layers.
- Feather, grow, shrink, border, smooth and color range.
- Alpha channels: Select ▸ Save Selection and Load Selection (new, add, subtract, intersect, invert), selections from the image's luminosity or its red, green or blue channel, and a Channels panel to show, edit, rename, recolor, reorder, duplicate and delete channels. Channels are saved in projects and PSD files.
- Paths panel: saved paths and the work path; fill, stroke with any painting tool, load as a selection, make a work path from the selection. Vector masks (with density, feather and invert) next to layer masks. Paths and vector masks are saved in projects and PSD files.
- Align and Distribute (to the layers, the selection or the canvas), Layer Comps (visibility, position, appearance), and artboards with backgrounds, the Artboard tool and Export Artboards to Files. Comps and artboards are saved in projects; artboards also in PSD files.
- Quick Mask (Q): brushes, fills, gradients, filters and adjustments edit the selection itself, shown as a red overlay; alpha channels are edited the same way.
- Content-aware fill (patch-based texture synthesis, optionally to a new layer), repair fill (diffusion inpainting from the selection border) and stroke.

### Presets, shortcuts and workspaces
- **Preset panels:** Swatches (click for foreground, Alt-click for background, `.ase` import/export), Gradients (synced with Gradient tool and fill layers, `.grd` import), Patterns (unified with Define Pattern, Paint Bucket and Pattern Stamp, `.pat` import) and Styles (live miniature previews, `.asl` import).
- **Custom keyboard shortcuts** (Edit ▸ Keyboard Shortcuts…): reassign or clear any command binding with conflict detection and one-click reset.
- **Workspaces** (Window ▸ Workspace): Essentials, Photography, Painting, Typography and Design layouts, plus custom saved workspaces and workspace reset. See [docs/algorithms/presets-and-workspaces.md](docs/algorithms/presets-and-workspaces.md).

### Automation
- Actions panel (Alt+F9):
  - record commands into actions and play them on any document;
  - turn steps off, insert stops with a message, and show a step's dialog during playback;
  - optionally record brush strokes;
  - save and load action sets as files.
- Batch (File ▸ Automate): play an action on chosen files, a folder or the open documents, and save the results as JPEG, PNG, WebP, TIFF or PSD. The results go into a ZIP download, a folder (Chromium-based browsers) or stay open.
- Photomerge, Focus Stack and Merge to HDR (File ▸ Automate, plus Edit ▸ Auto-Align Layers / Auto-Blend Layers): feature-based RANSAC registration (`Auto`, `Perspective`, `Cylindrical`, `Reposition`, `Similarity`), multiband Laplacian panorama blending, modified-Laplacian focus stacking, 32-bit float linear HDR radiance reconstruction and Mertens exposure fusion. See [docs/algorithms/merge-and-stacking.md](docs/algorithms/merge-and-stacking.md).

See [docs/architecture/actions.md](docs/architecture/actions.md).

### Color
- Color spaces: sRGB, Display P3, Adobe RGB, Rec. 2020 and linear sRGB, with undoable convert and assign (Image ▸ Color Space).
- Embedded ICC profiles are applied when images are opened or placed: the pixels are converted into the smallest working space that holds the profile's colors, or kept unmanaged if preferred. Exports embed the document's profile, and can convert to sRGB. Non-sRGB documents are converted to sRGB for display. See [docs/architecture/color-management.md](docs/architecture/color-management.md).
- Image modes: Grayscale, Duotone and Indexed Color, with the Color Table. See [docs/algorithms/image-modes.md](docs/algorithms/image-modes.md).
- Soft proofing with the user's own CMYK profile: Proof Colors, Gamut Warning, CMYK readouts in the Info panel. See [docs/algorithms/soft-proofing.md](docs/algorithms/soft-proofing.md).

### File formats
- **Open:** PNG, JPEG, WebP, GIF, BMP, TIFF, OpenEXR and DNG camera raw (developed with the file's camera profile into 16-bit Adobe RGB, then opened in Camera Raw; proprietary raw formats need conversion to DNG). See [docs/algorithms/camera-raw.md](docs/algorithms/camera-raw.md).
- **Layered interchange:** Photoshop PSD/PSB (open: RGB, grayscale and indexed color, 8/16/32-bit, groups, masks, blend modes) and OpenRaster (open and export). Layered PSD export at 8 or 16 bits. See [docs/file-formats/psd.md](docs/file-formats/psd.md) and [docs/file-formats/ora.md](docs/file-formats/ora.md).
- **Open through the browser decoder:** AVIF, HEIF and JPEG XL, where the browser supports them. SVG is rasterized.
- **Export:** PNG, JPEG, WebP, TIFF, OpenEXR, BMP, GIF, layered PSD and OpenRaster. TIFF and flattened PSD can also be written as CMYK with a loaded printer profile.
- **Native project format:** `.rvl`, a versioned and checksummed container with an embedded thumbnail. See [docs/file-formats/rvl.md](docs/file-formats/rvl.md).

### Persistence
- Projects are kept in an IndexedDB library, with autosave and crash recovery.
- Works offline through a service worker.

### Optional account
- Email verification and password reset, sent through Resend.
- TOTP two-factor authentication with recovery codes.
- Device sessions.
- Cloud projects with version history, conflict detection and quotas.
- Synced preferences.
- Account data export and account deletion.

## Repository layout

```text
crates/engine-*        Rust engine: core (tiles, blend, memory), color, filters, document
                       (layers, history), render, selection, tools, codecs, project (.rvl),
                       interchange (PSD, OpenRaster), vector, text, gpu (WebGPU compositor
                       and processing), wasm (bindings), bench (criterion benchmarks)
packages/wasm-bridge   TypeScript types and worker protocol for the engine
apps/web               React/TypeScript editor (Vite, Tailwind, Radix, Zustand)
apps/api               Axum API: accounts, sessions, cloud projects, email
fuzz/                  cargo-fuzz targets for every untrusted-input parser
infra/                 Dockerfiles, container NGINX, host NGINX templates
scripts/               WASM build, deploy, rollback, backup, restore, smoke test
docs/                  architecture, ADRs, formats, security, performance, deployment
```

## Development

Requirements:
- Rust (stable), with the `wasm32-unknown-unknown` target and `wasm-bindgen-cli` at the version pinned in `crates/engine-wasm/Cargo.toml`.
- For the multithreaded engine, the nightly pinned in `scripts/wasm-threads-toolchain`, with `rust-src`. `scripts/build-wasm.sh` prints the install command if it is missing.
- Node 22 or newer, and pnpm.
- Optional: `wasm-opt` (binaryen), and Docker for PostgreSQL.

```sh
pnpm install
pnpm build:wasm          # or build:wasm:dev for a faster, unoptimized engine
pnpm dev                 # http://localhost:5173 (the editor works without the API)
```

To run the API locally (development mode, email written to the log):

```sh
docker run -d --name rv-dev-db -e POSTGRES_PASSWORD=dev -p 127.0.0.1:5432:5432 postgres:18-alpine
APP_ENV=development DATABASE_URL=postgres://postgres:dev@127.0.0.1:5432/postgres \
PUBLIC_APP_URL=http://localhost:5173 STORAGE_DIR=./data/storage EMAIL_TRANSPORT=log \
EMAIL_FROM=dev@example.com TOTP_ENCRYPTION_KEY=$(head -c 32 /dev/urandom | base64) \
cargo run -p rasterveil-api
```

Vite proxies `/api` to `127.0.0.1:8080`. Set `RV_API_URL` to change the target.

### Tests

```sh
cargo test --workspace                                   # engine + API unit tests
RV_TEST_DATABASE_URL=postgres://… cargo test -p rasterveil-api   # API flows against PostgreSQL
pnpm typecheck && pnpm lint && pnpm test                 # TypeScript checks and unit tests
pnpm --filter @rasterveil/web test:e2e                   # Playwright (builds and serves the app)
cargo +nightly fuzz run decode_image                     # fuzzing (see fuzz/README.md)
cargo bench -p engine-bench                              # native benchmarks
node apps/web/scripts/bench-browser.mjs --size 1920x1080 # in-browser CPU vs WebGPU (serve the app first; also /bench.html)
cargo deny check && pnpm audit                           # dependency policy and advisories
```

Set `RV_E2E_BASE_URL=https://…` to run the browser tests against a deployment.

## Deployment

See [docs/deployment/README.md](docs/deployment/README.md): a Docker Compose stack, a host NGINX virtual host, and scripts for deploy, rollback, backup and restore.

## Documentation

- [Photoshop parity roadmap](docs/photoshop-parity.md): what is comparable, what is missing, and the order of work
- [Architecture overview](docs/architecture/overview.md) and the other documents in `docs/architecture/`
- [Architecture decision records](docs/adr/)
- [Security model](SECURITY.md) and [docs/security/](docs/security/)
- [Performance and benchmarks](docs/performance/)
- [Implementation status](IMPLEMENTATION_STATUS.md) and the [final implementation report](docs/FINAL_IMPLEMENTATION_REPORT.md)

## License

[MIT](LICENSE). Third-party components keep their own licenses and are listed in [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).
