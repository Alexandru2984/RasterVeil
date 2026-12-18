# Type

Implementation:
- model: `crates/engine-document/src/layer.rs` (`TextContent`, `TextStyle`, `TextRun`, `TextPath`, `TextWarp`, `OpenTypeFeatures`, `TextLayout`);
- shaping, layout, path placement and outlines: `crates/engine-text/src/lib.rs`;
- envelope warps: `crates/engine-text/src/warp.rs`;
- validation, editing, uniform transforms and outline conversion: `crates/engine-tools/src/vector.rs`, `crates/engine-tools/src/transform.rs`;
- WASM commands and snapshots: `crates/engine-wasm/src/commands.rs`, `crates/engine-wasm/src/host.rs`, `crates/engine-wasm/src/info.rs`;
- project storage: `crates/engine-project/src/lib.rs` (`.rvl` format 1.3);
- TypeScript helpers and UI: `apps/web/src/lib/textRuns.ts`, `apps/web/src/tools/vector.ts`, `apps/web/src/canvas/TextEditor.tsx`, `apps/web/src/panels/TypePanels.tsx`, `apps/web/src/dialogs/WarpTextDialog.tsx`.

## Model

A text layer stores:
- a base `TextStyle` and UTF-8 `text` (at most 100 000 characters);
- `origin` in document pixels;
- optional paragraph box dimensions `box_width` and `box_height` (`box_height` requires `box_width`);
- optional styled `runs`: sorted, disjoint UTF-16 code unit ranges (`start < end`, at most 10 000 runs) overriding the base style for parts of the text;
- optional `path` (`TextPath`: a `VectorPath`, start `offset` in pixels and `flip` flag);
- optional `warp` (`TextWarp`: one of 15 styles, horizontal or vertical orientation, bend and horizontal/vertical distortion in −1…1);
- derived `cache` (anti-aliased rasterized pixels) and `layout` (`bounds`, `lines`, `overset`), refreshed outside undo history.

## Character formatting and OpenType

Paragraphs are split into style segments and shaped with `rustybuzz`:
- **Kerning:** Metrics (`kern` enabled) or None (`kern` disabled).
- **Tracking:** thousandths of an em (`tracking / 1000 × font_size`), added to `letter_spacing`.
- **Scaling and baseline:** independent `horizontal_scale` and `vertical_scale` (1%–1000%), and `baseline_shift` in pixels. Line spacing uses the unshifted font size so scripts and baseline shifts do not disturb line rhythm.
- **Bold and italic:** picks the closest loaded face in the family; missing bold or italic faces are synthesized (stroke widening for faux bold, oblique skew for faux italic).
- **Caps and scripts:** All Caps uppercases before shaping; Small Caps uses the font's `smcp` feature when present and otherwise synthesizes capitals at 70% size. Superscript and Subscript are synthesized at 58.3% size with ±33.3% baseline shift (Photoshop's faux scripts, since many fonts' `sups`/`subs` tables cover digits only).
- **Decorations:** Underline and Strikethrough use the font's own metrics when present, falling back to proportional defaults, and warp with the glyphs.
- **OpenType features:** `liga`/`clig` (Standard Ligatures, on by default), `calt` (Contextual Alternates, on by default), `dlig` (Discretionary Ligatures), `swsh` (Swash), `salt` (Stylistic Alternates), `titl` (Titling Alternates), `ordn` (Ordinals), `frac` (Fractions), `onum` (Oldstyle Figures), `tnum` (Tabular Figures) and `ss01`–`ss20` (20-bit stylistic-set mask).

In the editor, selecting characters inside the Type tool's floating input scopes Character panel changes to that UTF-16 range; editing text splices existing run offsets automatically. Changing style properties with a text layer selected outside text entry updates the whole layer while preserving distinct per-run properties.

## Paragraph layout

Paragraph settings (`align`, `indent_left`, `indent_right`, `indent_first`, `space_before`, `space_after`) are read from each paragraph's first character, so different paragraphs in one layer can carry different indents, spacing and alignment.

- **Wrapping:** paragraph text (`box_width` set) wraps greedily at whitespace inside `box_width − indent_left − indent_right` (with `indent_first` subtracted on each paragraph's first line).
- **Alignment:** Left, Center, Right, Justify Last Left, Justify Last Centered, Justify Last Right and Justify All. On point text (no `box_width`), justification falls back to the corresponding edge/center alignment.
- **Overset:** when `box_height` is set, lines whose descender falls below `origin.y + box_height` are hidden and `layout.overset` is set. The Type tool draws a `+` marker at the bottom-right corner of the paragraph box and the Paragraph and Properties panels display an overset notice. Dragging the paragraph box handles resizes width and height on the canvas.

## Type on a path

When `path` is set, line breaks are treated as spaces and glyphs follow the path's first subpath:
- quadratic and cubic Bézier segments are flattened to a polyline (capped at 100 000 points) and indexed by cumulative arc length;
- each glyph is positioned at its advance midpoint along the track and rotated to the local tangent, baseline on the curve;
- `offset` shifts the start along the path in pixels; `flip` reverses the track so text runs in the opposite direction on the other side of the curve;
- glyphs past the ends of an open path are hidden; closed paths wrap modulo the path length.

Clicking within 10 screen pixels of the active path with the Type tool starts a text-on-path layer at that arc-length offset. Existing text layers can also be attached to or released from the active path via the `Type` menu.

## Warp Text

`crates/engine-text/src/warp.rs` deforms glyph outlines and decoration bars in the text block's normalized coordinates `(u, v) ∈ [−1, 1]²`. Photoshop does not publish its warp curves; RasterVeil uses its own analytical formulas for all 15 styles (`Arc`, `Arc Lower`, `Arc Upper`, `Arch`, `Bulge`, `Shell Lower`, `Shell Upper`, `Flag`, `Wave`, `Fish`, `Rise`, `Fisheye`, `Inflate`, `Squeeze`, `Twist`). Each style supports Horizontal and Vertical orientation, Bend (−100%…100%) and Horizontal/Vertical Distortion (−100%…100%), and is the identity at zero bend and zero distortion. Warp Text does not apply to text on a path.

## Outlines

- **Type ▸ Create Work Path** (`text-to-work-path`): extracts every glyph's transformed/warped outline (one component per glyph, inner contours merged for even-odd fill) into the document's Work Path.
- **Type ▸ Convert to Shape** (`text-to-shape`): replaces the text layer with a vector shape layer filled with the text's base color, preserving layer blending, opacity, masks and layer styles.
- Faux bold is not part of the extracted vector outlines; the engine emits a warning when a faux-bold layer is converted.

## Files

- **Projects (`.rvl`, version 1.3):** preserve paragraph box height, styled runs, OpenType features, text on a path and Warp Text losslessly (see [rvl.md](../file-formats/rvl.md)). Earlier 1.2 files load cleanly with defaults.
- **PSD:** text layers export as rasterized pixel layers; editable PSD `TySh` records are not read or written.
- **Color space conversion:** `Document::map_colors` converts both the base text color and every styled run's color.

## Validation

- **Unit tests** (`crates/engine-text`): layout, wrapping, font fallback, UTF-16 runs (including emoji surrogate pairs), justification, indents, paragraph spacing, overset, OpenType ligatures, All/Small Caps, superscript/subscript, underline, horizontal scale, type on a path (open, flipped, clipped), all 15 warp styles, glyph outlines.
- **Command and project tests** (`crates/engine-wasm`, `crates/engine-project`): `add-text`/`edit-text` with double-option `null` semantics, overset reporting, Warp Text, Type on a Path, Create Work Path, Convert to Shape, undo/redo, invalid-input rejection, and `.rvl` 1.3 round trip.
- **Web unit tests** (`apps/web/src/lib/textRuns.test.ts`): UTF-16 range patching, run coalescing, multi-paragraph scoping, surrogate pairs, run splicing across edits, and path offset picking.
- **Browser tests** (`apps/web/e2e/type.spec.ts`): Character and Paragraph panels, paragraph box with overset, styled ranges, Warp Text live preview, Type on a Path, Create Work Path and Convert to Shape.

## Differences from Photoshop

- No vertical type orientation, optical kerning, automatic hyphenation, Adobe Every-line Composer or variable-font axes.
- Text entry uses a floating editor synced to the live canvas render rather than an inline blinking canvas caret.
- Warp Text uses RasterVeil's own analytical formulas (comparable shapes, not bit-identical to Photoshop's unpublished curves) and is disabled on text-on-a-path layers.
- Editable Photoshop PSD text (`TySh`) is not imported or exported; text layers export to PSD as rasterized layers.
- Convert to Shape uses the layer's base fill color for the resulting single shape layer.
