# Graphics engine

The engine is a set of platform-independent Rust crates. The same code runs natively (tests, benchmarks, the API's upload validation) and in the browser as `wasm32-unknown-unknown` with SIMD128. `unsafe_code` is denied workspace-wide.

## Conventions

| Topic | Convention |
|---|---|
| Storage | Raster tiles store **straight RGBA** at the document depth: `u8`, `u16` or `f32` per channel |
| Processing | Operations read a region into an `ImageBuf` (**premultiplied `f32` RGBA**), process it, and write it back. This keeps every algorithm depth-agnostic and avoids premultiplication bugs |
| Color values | Channel values are in the document's encoded space (for example sRGB-encoded). Operations defined on light (exposure, linear resampling) convert explicitly. See [color-management.md](color-management.md) |
| Coordinates | Integer document pixels (`IRect`) for storage and float coordinates for tools and transforms. The origin is top-left |

## Tiles (ADR-0002, ADR-0004)

Documents use `TileGrid`, a sparse map from `(tx, ty)` to `Arc<Tile>` of 256 × 256 pixels.

- Missing tiles are transparent and cost nothing.
- The first write to a shared tile clones it (`Arc::make_mut`). Duplicating a layer, keeping a history snapshot or keeping a smart-object source therefore costs only the tiles that later diverge.
- Masks use the same scheme with 8-bit tiles.

## Memory

`engine-core::memory` keeps process-wide counters, by category, for tiles, buffers, history and caches. These counters are the only global state in the engine.

The worker sets a budget derived from `navigator.deviceMemory`; users can override it in Preferences. Before a large allocation (a new document, a resample, a filter working buffer), the caller runs `check_budget` and gets a typed `OutOfMemory` error instead of growing the heap until the tab crashes.

History retains at most its own budget: the oldest steps are dropped first.

## Blend modes

`engine-core::blend` implements 27 modes:
- **Separable and non-separable:** normal, dissolve, darken, multiply, color burn, linear burn, darker color, lighten, screen, color dodge, linear dodge, lighter color, overlay, soft light, hard light, vivid light, linear light, pin light, hard mix, difference, exclusion, subtract, divide, hue, saturation, color, luminosity.
- **Special:** pass-through (groups only).

The formulas follow W3C *Compositing and Blending Level 1*, with documented extensions for the modes it does not define (see `docs/algorithms/blend-modes.md`). Exact Photoshop parity is not claimed.

## Filters and adjustments

- **Adjustments** are pure per-pixel functions (`engine-filters::adjust`), shared by destructive application and adjustment layers.
- **Spatial filters** declare their *halo*, the extra source margin they need, so that tiles and previews read exactly the context they need.
  - Separable convolutions (Gaussian, box) are O(n) per pixel per axis.
  - Median uses a sliding histogram.
  - Bilateral and surface blur are bounded in radius.
  - The FFT filters use `rustfft`.

## Tools

`engine-tools` contains:
- **Brush engine:** dabs with spacing, hardness, flow and opacity, plus pressure from pointer events.
  - Accumulating tools (paint, erase, clone, heal) keep a per-stroke coverage buffer. Dabs build coverage up to 1 with `flow`, and the layer is recomputed as `f(base, coverage × opacity)`. Overlapping dabs therefore never exceed the stroke opacity, and a stroke is one undo step.
  - Build-up tools (dodge, burn, sponge, blur, sharpen, smudge) modify the pixels per dab.
- **Healing and patch:** gradient-domain (Poisson) blending after Pérez et al. 2003, solved with successive over-relaxation. The patch tool takes texture from the selection shifted by the drag offset.
- **Content-aware fill** (`content_aware.rs`): exemplar-based completion after Wexler, Shechtman and Irani (2007), with PatchMatch nearest-neighbour search (Barnes et al. 2009). No learned model is involved.
  - Work runs coarse to fine on an image pyramid. Each level alternates a PatchMatch search for every 7 × 7 patch that overlaps the hole with a vote, in which each hole pixel becomes the similarity-weighted mean of the values its patches propose.
  - A last pass copies the centre of each pixel's best patch, so fine texture is not blurred by the averaging.
  - The search runs on fixed bands of rows, and its random candidates are hashed from the pixel and the iteration, so the result is identical with any number of threads.
  - Edit ▸ Content-Aware Fill and the Spot Healing Brush (Content-Aware type) use it. The selection and its sampling area are limited to 8 MP together; the band around the selection shrinks to fit.
- **Repair fill:** classical diffusion inpainting. It solves Laplace's equation inside the selection, with the surrounding pixels as the boundary. It suits small defects (dust, wires) and does no texture synthesis.
- **Liquify:** a displacement field edited by push, twirl, pinch and bloat brushes, applied with bilinear sampling.
- **Selection** (`engine-selection`):
  - Magic wand: flood fill with a tolerance in RGB or luminance.
  - Lasso and marquee: polygon and ellipse rasterization with anti-aliasing.
  - Feather: Gaussian blur of the mask.

## WebAssembly boundary

`engine-wasm` exposes an `Engine` object:
- Structured data crosses the boundary as JSON strings.
- Pixel data crosses as `Uint8Array`.
- Errors are thrown as `{code, message}` JSON.

Long-running interactions (strokes, liquify, filter previews) use sessions with begin, update, commit and cancel. Commit produces exactly one history step.
