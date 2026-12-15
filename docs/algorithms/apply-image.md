# Apply Image, Calculations and Trim

This page is part of item 9 of [the parity roadmap](../photoshop-parity.md).

| Part | Code |
|---|---|
| Sources, blending, Apply Image, Calculations | `crates/engine-tools/src/calc.rs` |
| Trim | `crates/engine-tools/src/canvas.rs` (`trim`) |
| Source lookup across documents, Calculations into a new document | `crates/engine-wasm/src/host.rs` (`image_source`, `calculations_document`) |
| Dialogs | `apps/web/src/dialogs/ImageDialogs.tsx` |
| Action recording of sources | `apps/web/src/automation/steps.ts` |

## Sources

A source is a document, a layer (or **Merged** for the composite image), a channel and an Invert flag. The source document must have the same pixel size as the target document. This is checked before anything changes.

| Channel | Value |
|---|---|
| RGB (Apply Image) | The color image, premultiplied, with its alpha |
| Gray (Calculations) | Luminosity `0.299 R + 0.587 G + 0.114 B` |
| Red, Green, Blue | That channel |
| Transparency | The layer's alpha (a layer must be chosen) |
| Selection | The source document's selection |
| Layer Mask | The layer's mask |
| Alpha channels | The channel's values |

Single channels become an opaque gray image. Channel values are read from premultiplied pixels, so transparent areas count as black, the same as Load Selection from a channel. Invert gives `1 − v`. For RGB it inverts the color and keeps the alpha.

Before the target changes, every source is copied into an owned plane. The copy is copy-on-write, so it is cheap. A source may therefore be the target layer, or the merged image that contains it, and still reads the state before the operation, as in Photoshop. With Preview on, the preview is applied to the document. The previous preview is rolled back before the sources are read again, so a source in the target document never sees a preview.

Merged sources are the document composite, rendered in 1024-pixel blocks. Layers without stored pixels (fill layers and groups) are rendered the same way. Adjustment layers have no pixels and are refused as sources.

## Blending

The source is composited over the target with the layer blend modes of [blend-modes.md](blend-modes.md). Its alpha is multiplied by Opacity and by the optional mask (a source of its own, read as gray). Dissolve is not offered: it needs a noise pattern. The HSL modes are not offered either, as in Photoshop.

**Add** and **Subtract** have Scale (1–2) and Offset (−255–255 levels). They are separable modes with:

```
Add:      B(b, s) = clamp((b + s) / scale + offset / 255)
Subtract: B(b, s) = clamp((b − s) / scale + offset / 255)
```

They are composited with the W3C formula `co = cs·αs·(1 − αb) + αs·αb·B(cb, cs) + cb·αb·(1 − αs)`. Subtract with scale 1 and offset 0 is the layer blend mode Subtract.

## Apply Image

The target is the active layer's pixels, its mask, Quick Mask or an alpha channel, whatever is being edited. It is limited by the selection like any other edit. On masks and channels the result is one gray plane. A color source is used as its luminosity there. On pixels, **Preserve Transparency** keeps the target's alpha: the result's color is kept and its alpha is replaced by the original one.

## Calculations

Source 1 is blended onto Source 2. Both are read as single gray channels (a color source as its luminosity). The result is one of:

- **New Channel**: an "Alpha N" channel.
- **Selection**: replaces the selection.
- **New Document**: a gray Background layer in a new document of the same size, depth and color space.

New Channel and Selection are one history state, named Calculations. Calculations has no live preview.

## Trim

Trim reads the merged image in 1024-pixel blocks. A pixel is kept when:

- **Transparent Pixels**: its alpha is at least half an 8-bit level;
- **Top Left / Bottom Right Pixel Color**: any premultiplied channel differs from that corner pixel by at least half an 8-bit level.

The bounding box of kept pixels is computed. Then the chosen edges (Top, Bottom, Left, Right) move to it and the document is cropped with the same code as Crop, deleting cropped pixels. Trim refuses when nothing would change or when everything would go.

## Actions

Recorded Apply Image and Calculations steps refer to their sources by name, so they replay in other documents:

- In the same document, layers and alpha channels are recorded like other layer and channel references.
- In another document, the document, the layer and the alpha channel are recorded by name. Replay looks for an open document with that name (other than the target) and fails with a message when there is none.

Calculations with Result: New Document opens a document instead of editing one, so it is not recorded.

## Tests

- `crates/engine-tools/src/calc.rs`:
  - channel and merged sources, read before the change;
  - Add and Subtract with scale and offset;
  - mask and Preserve Transparency;
  - Calculations into a channel, the selection and a mask grid;
  - option and source checks.
- `crates/engine-tools/src/canvas.rs` (`trim_removes_transparent_and_corner_colored_borders`).
- `crates/engine-wasm/src/lib.rs` (`apply_image_and_calculations_read_other_documents`):
  - sources in other documents and Calculations into a new document;
  - the size check, previews reading the state before the preview, and Trim of an empty document.
- `apps/web/src/automation/steps.test.ts`: source references in actions.
- `apps/web/e2e/image-ops.spec.ts`: both dialogs with a second document, Calculations into a channel and a document, and Trim.
