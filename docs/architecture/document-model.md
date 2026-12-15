# Document model

A `Document` (`crates/engine-document`) holds the following:

| Field | Contents |
|---|---|
| Canvas | Width and height (1 to 100 000 px; total pixels bounded), bit depth, DPI, color space tag |
| Metadata | ICC profile, EXIF, source format |
| Layers | A layer tree. The root is an ordered list; groups contain lists |
| Selection | An optional selection mask, plus guides |
| Alpha channels | Saved selections: named 8-bit planes the size of the canvas, with an overlay color and opacity (`channels.rs`) |
| History | The undo history |

## Layers

Every layer has these properties:
- an id and a name;
- visibility and opacity;
- *fill* opacity, which affects content but not layer effects;
- a blend mode;
- locks: pixels, position, all;
- an optional raster mask, with enabled and linked flags;
- a `clipped` flag: the layer clips to the layer below it;
- a list of layer effects.

| Kind | Content |
|---|---|
| Raster | Tile grid of pixels at the document depth |
| Group | Child list; isolated or pass-through |
| Adjustment | Adjustment parameters (levels, curves, hue/saturation, LUT, …) applied to the backdrop |
| Fill | Solid color or gradient, rendered procedurally at any size |
| Text | Text, font, size, tracking, leading, alignment, color, and an optional box. Re-rendered on change |
| Shape | Vector path, fill and stroke. Re-rasterized on change |
| Smart object | Embedded source document (shared by id), a transform, and a list of smart filters re-applied on render |

Layer effects:
- drop shadow, inner shadow;
- outer glow, inner glow;
- stroke;
- color overlay, gradient overlay;
- bevel and emboss.

They are computed from the layer's alpha at render time, so they are non-destructive.

## Transactions and history (ADR-0004)

All mutations happen inside `doc.begin(label)` … `doc.commit()`. A transaction records the *before* and *after* state of only what it touched:
- layer records;
- ordering;
- selection;
- alpha channels;
- canvas properties.

Layer clones are shallow because their tiles are `Arc`-shared, so an undo step retains only the tiles that the operation modified. Undo and redo swap these records, and the dirty regions of the affected layers are invalidated in the composite cache.

Sessions (stroke, liquify, preview) keep an open transaction. `commit` closes it as one step; `cancel` restores the before-state without leaving any history entry.

`jump-history` moves to any step in the history panel.

## Edit targets

Region operations (filters, adjustments, fills, gradients, the paint bucket) and brush strokes take a `Target` (`crates/engine-tools/src/region.rs`):

| Target | Plane edited |
|---|---|
| `pixels` | The layer's pixels |
| `mask` | The layer's mask |
| `selection` | The selection itself (Quick Mask). The selection does not limit these edits |
| `{ "channel": id }` | An alpha channel |

The grayscale targets read as opaque gray and are written back as the luminance of the result, so every pixel operation works on them. Canvas operations (crop, resize, rotate, flip, reveal all) transform alpha channels with the image.
