# Align, Distribute, layer comps and artboards

The code lives in `crates/engine-tools/src/{align,comps,artboards}.rs`, and the document model in `crates/engine-document/src/{comps,layer}.rs`. Each command is one history step.

## Align and Distribute

Layer ▸ Align, Layer ▸ Distribute, and the buttons in the Move tool's options bar.

- **Bounds.** A layer is measured by the exact bounds of its non-transparent pixels (`TileGrid::content_bounds`, not tile bounds). A group uses the union of its children's bounds. Layers without pixels of their own are skipped: adjustment and fill layers, and empty layers. When a group and one of its children are both selected, only the group moves.
- **Align to.**
  - With two or more layers, the reference is the union of their bounds.
  - With an active selection, it is the selection's bounds.
  - With *Align to canvas* in the options bar, it is the canvas.
  - The menu picks in the same order as the options bar: canvas when the option is on, otherwise the selection, otherwise the layers. A single layer with no selection aligns to the canvas.
- **Distribute.** Edges and centers are spaced evenly between the first and last layer in that direction. *Horizontal/Vertical spacing* makes the gaps between neighboring layers equal: (span − sum of sizes) / (n − 1). It needs at least three layers.
- **Moves** are whole pixels (rounded), made with the same translation the Move tool uses. Masks follow their layer when linked. Text, shape and smart-object layers keep their kind. A position-locked layer refuses the move. When nothing would move, the command reports that and adds no history step.

**Differences from Photoshop.**

- There is no "key object" to align to.
- Layer styles (drop shadows, strokes) do not count toward the bounds.

**Tests:** `align::tests` covers each edge and center against layers, the selection and the canvas, distribution of edges and spacing, and the refusals. `e2e/structure.spec.ts` checks the options-bar buttons on the rendered canvas.

## Layer comps

Window ▸ Layer Comps keeps named snapshots of layer state.

- **What a comp records.**
  - For every layer: visibility, the position of its content (the top-left of its content bounds), opacity, fill opacity, blend mode and layer style, including whether the style is on.
  - Groups have no position of their own; their children's positions are recorded.
- **Which parts applying restores.** *Visibility*, *Position* and *Appearance* are set per comp (Layer Comp Options), as in Photoshop.
  - Applying sets only what differs.
  - Positions are restored by translating the layer, so text and shapes stay editable.
  - Position-locked layers stay where they are.
  - Applying is one undoable step, "Apply Layer Comp".
  - The panel shows the comp as applied until the document changes or the step is undone.
- **Deleted layers.** A comp whose layers were deleted shows a warning icon with the count. The rest of the comp still applies.
- **Actions:** recorded actions refer to comps by name, or by the step that made them.
- **Commands:** New, Update (record again), Apply, Previous/Next, Duplicate, Move, Delete, and Options (name, comment, the three switches). Comps are part of history snapshots, so undo restores them.
- **Limits:** 500 comps, 255-character names, 4000-character comments, 100 000 layer entries per comp. Project files are checked against the same limits when they are loaded.

**Differences from Photoshop.**

- Photoshop stores comps in PSD resource 1065, which holds Adobe action descriptors. RasterVeil keeps comps in its own projects only: PSD and OpenRaster files are written without them.
- Photoshop's per-comp "Selection for Smart Objects" setting does not exist here.

**Tests:**

- `comps::tests` (capture and apply, missing layers);
- the `layer_comps_and_alignment_commands` engine-wasm test (every command, undo, refusals);
- the project round trip in `engine-project`;
- the E2E test, which records a comp, changes the image and applies the comp.

## Artboards

An artboard is a top-level group with a rectangle and a background. Its content is clipped to the rectangle and drawn over the background.

- **Rendering.**
  - The rectangle is a mask: coverage 1 inside, 0 outside. It is multiplied with the group's layer mask and vector mask.
  - The background is an opaque color, or none for transparent. It is filled into the group's isolated buffer before the children.
  - Artboards are always isolated, even when their group was pass-through.
  - The CPU compositor and the WebGPU plan do the same work: the GPU receives the combined mask values from the CPU, like vector masks, and draws the background as a solid source. `tests/equivalence.rs::artboards_clip_and_fill` checks that the two agree within 2·10⁻⁴.
- **Creating.**
  - Layer ▸ New ▸ Artboard… takes a name, a size preset or custom size, a position and a background (White, Black, Transparent or Other).
  - Artboard from Layers… moves the selected top-level layers onto a new artboard that fits their content.
  - Convert Group to Artboard and Convert Artboard to Group act on top-level groups.
  - The Artboard tool (Shift+V from Move) draws a new artboard by dragging, and selects one by clicking.
  - New artboards go to the right of the others, 100 px apart.
- **Canvas.** Photoshop's artboard documents have no fixed canvas. Here the canvas grows to the right and down when an artboard extends past it, in the same history step. A Background layer is extended with white.
- **Moving and transforms.**
  - Moving an artboard moves its rectangle with its content.
  - Whole-image operations (crop, canvas size, image size, rotate and flip canvas) map the rectangle with the image. An arbitrary rotation such as Straighten keeps the artboard axis-aligned, using the bounding box of its mapped corners.
- **Rules.**
  - Artboards cannot be put inside groups or grouped.
  - Rectangles are 1 to 100 000 px per side and within ±2²⁴ px of the origin.
  - A document holds at most 1000 artboards.
- **Export.** File ▸ Export ▸ Artboards to Files… writes one image per artboard: PNG, JPEG, WebP or TIFF, with an optional file-name prefix.
  - Each image contains only that artboard and its layers, cropped to its rectangle.
  - Several artboards are bundled into one uncompressed ZIP. A single artboard downloads as its image.
  - Layers outside artboards are not exported, as in Photoshop.
- **Files.**
  - Projects keep artboards (format 1.2).
  - PSD reads and writes them as `artb` blocks (see [the PSD notes](../file-formats/psd.md)).
  - OpenRaster has no artboards: they are written as plain groups, with a warning, and the merged image still shows them.

**Differences from Photoshop.**

- The canvas is finite: it grows but does not shrink when artboards move.
- The background of the space around the artboards is the document's own content, not a separate pasteboard color.
- Artboard presets are a short list of common sizes, not Photoshop's device catalog.

**Tests:**

- `artboards::tests` covers clipping, background, canvas growth, moving, canvas flip, nesting refusal, options, conversion and undo;
- the `artboard_commands` engine-wasm test checks the JSON commands and refusals;
- `psd_artboards::tests` and `roundtrip.rs::psd_keeps_artboards_and_ora_warns` cover the PSD and ORA paths;
- the project round trip;
- the E2E test creates an artboard by dialog and one by the tool, exports a ZIP, checks the image sizes, converts to a group and undoes.
