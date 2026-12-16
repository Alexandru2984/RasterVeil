# Paths and vector masks

Implementation:
- model: `crates/engine-document/src/paths.rs`;
- coverage: `crates/engine-vector/src/lib.rs` (`vector_coverage`);
- commands: `crates/engine-tools/src/paths.rs` and `crates/engine-wasm/src/paths.rs`;
- PSD records: `crates/engine-interchange/src/psd_paths.rs`;
- editing tools: `apps/web/src/tools/pathTools.ts`, `apps/web/src/lib/pathModel.ts` and the pen in `apps/web/src/tools/vector.ts`;
- panel: `apps/web/src/panels/PathsPanel.tsx`.

## Model

A path is a list of subpaths. Each subpath starts with a move-to and holds lines, quadratic and cubic Bézier segments, and an optional close. Each subpath also has an operation:

| Operation | Area after this subpath (`a` before, `c` its coverage) | Photoshop name |
|---|---|---|
| Combine | `a + c − a·c` | Combine Shapes |
| Subtract | `a·(1 − c)` | Subtract Front Shape |
| Intersect | `a·c` | Intersect Shape Areas |
| Exclude | `a + c − 2·a·c` | Exclude Overlapping Shapes |
| Merge | joins the previous subpath's component | merged components (PSD operation −1) |

- A component is a subpath together with the Merge subpaths that follow it. It is filled with the even-odd rule, as in PSD path records (the same reading as psd-tools).
- When the first operation is Subtract or Intersect, the area before it is the whole canvas.
- The formulas work on antialiased coverage, so overlapping soft edges combine smoothly.

The document keeps the Paths panel's paths (at most 999):
- each has a name and a stable id;
- at most one is the work path, which new drawings replace until it is saved under a name.

Paths are part of the undo history: every change is one history state. Transforming the document (Image Size, Canvas Size, rotation, flips, crop, trim) moves the paths with the pixels.

## Vector masks

A layer (but not the Background) can have one vector mask. It holds a path, plus invert, enabled, linked, density and feather settings.
- **Visibility:** the layer shows where the path's coverage is 1. With invert, it shows outside the path.
- **Reveal All and Hide All:** Reveal All is an empty path with invert; Hide All is an empty path without it.
- **Feather:** a Gaussian blur of the coverage, with σ equal to the feather radius (as for layer masks).
- **Density:** scales how much the mask hides: `1 − density · (1 − coverage)`.
- **Combining with a layer mask:** a layer with both masks shows the product of the two.
- **Moving and transforming:** a linked vector mask moves and transforms with its layer.
- **Rasterize Vector Mask:** multiplies the vector mask into the layer mask (creating one when needed), then removes the vector mask.

The vector mask is rendered at full resolution by the CPU compositor. The WebGPU compositor receives it as a per-layer mask plane computed by the same code.

## Make Work Path (selection to path)

1. **Threshold:** the selection is thresholded at 50%.
2. **Tracing:** the boundary between selected and unselected pixels is traced along pixel edges, with inside on the right. At diagonal contacts the tracer turns right, so pixels touching only at a corner stay separate outlines. Holes become their own subpaths. The traced area is capped at 2²⁸ pixels.
3. **Outline points:** each traced loop becomes the midpoints of its pixel edges, plus the corners between straight runs at least 2 pixels long, so that rectangles stay exact.
4. **Simplification:** Douglas–Peucker with the chosen tolerance (0.5–10 px, default 2).
5. **Curves:**
   - points where the outline turns by more than 55° stay corners;
   - other points become smooth anchors with tangents parallel to the chord between their neighbours, and handles one third of the segment long.
6. **Operations:** every subpath gets the Exclude operation, so holes cut out of the shapes around them.

Tests check that:
- rectangles come out exact;
- rings and circles stay within the tolerance of the selection edge, and differ in under 3% of their pixels, only near the outline;
- diagonal neighbours stay separate subpaths.

## Fill Path, Stroke Path, Make Selection

- **Make Selection** rasterizes the path with antialiasing (optional) and feather, and combines it with the current selection (new, add, subtract, intersect). Ctrl-click in the Paths panel and Ctrl+Enter with a path tool do the same.
- **Fill Path** fills the path's area with a color or pattern, using the Fill dialog's options (blend mode, opacity, preserve transparency) plus feather and antialiasing. It can paint a layer, a layer mask, an alpha channel or Quick Mask.
- **Stroke Path** runs a painting or retouching tool along each subpath with the tool's current brush and options (Brush, Pencil, Eraser, Clone Stamp, Pattern Stamp, History Brush, Mixer Brush, Color Replacement, Blur, Sharpen, Smudge, Dodge, Burn, Sponge, Background Eraser).
  - Curves are flattened to points at most 1 px apart; the brush then applies its own spacing. Very long paths are sampled more coarsely so a stroke has at most 2 million points.
  - Simulate Pressure tapers the stroke with `sin(πt)` along each subpath.
  - The whole stroke is one history state.

## Editing

- **Pen, Path mode:**
  - adds subpaths to the active path, or to a new work path when no path is active;
  - the chosen operation (Combine, Subtract, Intersect, Exclude) applies to new subpaths;
  - with Auto Add/Delete, clicking a segment inserts an anchor without changing the curve (de Casteljau split), and clicking an anchor deletes it.
- **Path Selection (A):**
  - selects whole subpaths, picked on their outline or inside them;
  - moves them, Alt-drag copies them, Delete removes them;
  - changes their operation from the options bar.
- **Direct Selection (press A again):**
  - selects anchors or segments and moves them;
  - dragging a handle keeps a smooth point smooth, and Alt breaks it;
  - Alt-click on an anchor makes it a corner, and Alt-drag pulls out new handles.
- **Arrow keys** nudge the selection by 1 px (10 px with Shift).

The editing tools work on the active path: a path of the panel, the active layer's vector mask, or a shape layer's path. Edits are sent to the engine when the pointer is released.

## Files

- **Projects (`.rvl`, version 1.2):** keep paths and vector masks exactly (see [rvl.md](../file-formats/rvl.md)).
- **PSD:** vector masks (`vmsk`), saved paths (2000+) and the work path (1025) are read and written (see [psd.md](../file-formats/psd.md)). PSD stores coordinates as 8.24 fixed-point fractions of the canvas, so a round trip moves points by at most half of 2⁻²⁴ of the canvas size (under 0.001 px on a 30 000 px canvas).
- **OpenRaster** has no masks or paths. Vector masks are applied to the exported layer pixels.

## Validation

- **Unit tests** cover:
  - the operations and their coverage;
  - Make Work Path;
  - the 26-byte PSD records, including truncated and oversized input;
  - the path model in the web app: knots to commands and back, curve splitting, nearest-point search and smooth handles.
- **Command test** (`crates/engine-wasm/src/lib.rs`, `path_commands_edit_paths_and_vector_masks`): Make Work Path, Save, Duplicate, Move and Delete Path, pen paths, Make Selection, vector masks (add, invert, rasterize), Fill and Stroke Path, undo, and rejection of bad input.
- **PSD round trip** (`crates/engine-interchange/tests/roundtrip.rs`): operations, invert, link and enabled flags, density and feather, a vector mask next to a layer mask, saved and work paths, and the composite within 3/255.
- **psd-tools 1.28 reads an exported file with paths correctly:**
  - each subpath's operation, knot count, closed state and anchors;
  - the inverted, disabled and not-linked flags;
  - resources 1025 and 2000 with their names and record counts.

  Its own rendering of the vector mask matches RasterVeil's stored composite, except for 80 boundary pixels of a curved subpath. Each of those pixels lies within 0.47 px of the exact curve. They differ by up to 44/255 because the two programs flatten and antialias curves differently.
- **Browser test** (`apps/web/e2e/paths.spec.ts`; Chromium, Firefox and WebKit): draws with the Pen in Path mode, moves the subpath with Path Selection, fills it, saves it, uses it for a vector mask (Hide All, Invert, Rasterize) and makes a work path from a selection.

## Differences from Photoshop

- There is no Freeform Pen, Curvature Pen, Convert Point tool or rubber-band selection. Converting points is done with Alt in Direct Selection.
- The Pen's Shape mode makes a new shape layer each time. It does not add subpaths to the selected shape layer.
- Shape layers keep their nonzero or even-odd fill. Operations edited on a shape's path in Path Selection are not stored on the shape.
- PSD clipping paths (resource 2999) are not read or written.
- Whole-image changes (Image Size, crop, rotation) move vector masks that are linked to their layer, as for layer masks; unlinked masks stay in place.
- Paths are not exported to SVG or Illustrator files.
