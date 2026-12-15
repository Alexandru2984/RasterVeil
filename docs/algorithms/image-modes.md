# Image modes: Grayscale, Indexed Color and Duotone

This page is part of item 9 of [the parity roadmap](../photoshop-parity.md).

| Part | Code |
|---|---|
| Modes, projection, duotone rendering | `crates/engine-document/src/mode.rs` |
| Projection at commit time | `crates/engine-document/src/document.rs` (`project_touched`) |
| Projection of the composite | `crates/engine-render/src/composite.rs` (`composite_region`) |
| Conversions, palettes, dithering, Color Table | `crates/engine-tools/src/mode.rs` |
| On-screen view transform (Duotone inks) | `crates/engine-render/src/display.rs` (`ViewLut`), `crates/engine-gpu/src/shaders/present.wgsl` |
| Gray and palette files | `crates/engine-codecs/src/lib.rs` (`Layout`), `crates/engine-color/src/icc.rs` (`gray_profile_bytes`) |
| PSD modes 1 (Grayscale) and 2 (Indexed) | `crates/engine-interchange/src/psd.rs` |
| Dialogs | `apps/web/src/dialogs/ModeDialogs.tsx`, `apps/web/src/lib/act.ts` |

## Model

Pixels stay RGBA in the document's working space and bit depth, so every tool, filter and blend mode works unchanged in every mode. The mode limits which values the pixels may take:

| Mode | Values |
|---|---|
| RGB Color | Any |
| Grayscale | Neutral grays: `r = g = b` |
| Indexed Color | Colors of the color table; alpha 0 or 1 when the table has transparency, else opaque |
| Duotone | Neutral grays. The inks only change how the image is shown and exported |

Two passes apply the limits, and both are idempotent:

- When a transaction commits, the raster layers it touched are projected onto the mode, but only inside the transaction's dirty rectangles. A brush stroke in a Grayscale image therefore ends gray, and a filter in an Indexed image ends on the table. The history stores the projected pixels.
- The composite is projected as well. This catches colors from blend modes, layer styles, adjustment layers and fill layers, which have no pixels of their own to project. In an Indexed image, the composite is first flattened over white unless the table has transparency.

The WebGPU compositor has no projection pass. The frame plan therefore sends documents in other modes through the CPU compositor. Presentation, the view transform and the display conversion still run on the GPU.

## Conversions

| From → To | What happens |
|---|---|
| RGB or Indexed → Grayscale | After the "Discard color information?" confirmation, every layer color becomes its luminance: raster pixels, text, shapes, fill layers, gradient stops and smart object sources |
| Grayscale or Duotone → Duotone | The inks are set; pixels are unchanged |
| Duotone → Grayscale | The inks are dropped; pixels are unchanged |
| Duotone → RGB | The inks are rendered into every layer color |
| Grayscale or Indexed → RGB | The mode is lifted; pixels are unchanged |
| RGB or Grayscale → Indexed | The image is flattened, converted to 8 bits and mapped to the table |
| Duotone → Indexed | Refused, as in Photoshop: convert to RGB first |

Luminance is the `Y` row of the working space's RGB → XYZ matrix, applied in linear light and then encoded again. A neutral gray therefore keeps the same luminance as the color it replaces in every working space. This is a colorimetric conversion: Photoshop instead uses the gray working space set in Color Settings.

### Indexed Color

The image is composited and flattened, and the color table is built from the composite:

| Palette | Table |
|---|---|
| Exact | Every color of the image. Fails when there are more colors than fit |
| Web | The 216 colors with channels in steps of 51 |
| Uniform | The largest `l³` cube that fits in Colors |
| Local (Adaptive) | Median cut over a 6-bit-per-channel histogram. A box is split at the weighted median of its longest side, and each color is the mean of its pixels |
| Custom | A loaded `.act` table |

Forced colors (Black and White, or the eight Primaries) come first in the table. With **Transparency**, pixels whose alpha is under ½ use an extra transparent index after the table, so the table holds at most 255 colors. The other pixels become opaque, blended over the **Matte** color when one is chosen. Without Transparency, the image is flattened over the matte, or over white when there is none.

Pixels are mapped to the nearest table color by squared RGB distance. **Diffusion** dithering is Floyd–Steinberg error diffusion, left to right on every row, and **Amount** scales the diffused error. Photoshop's Perceptual, Selective and System palettes and its Pattern and Noise dithers are proprietary and are not offered.

**Color Table** edits the table. Pixels that used entry `i` take the new entry `i`. Colors beyond the end of a shorter table take the nearest new color. The Grayscale and Web presets are built in, and `.act` files can be loaded and saved. A 772-byte `.act` file stores the color count and the transparent index. On load, a transparent entry inside the table is dropped, because the transparent index here always comes after the table.

### Duotone

One to four inks (Monotone, Duotone, Tritone, Quadtone), each with a name, a color and a curve. The curve maps the image's tone `k = 1 − gray` (0 % is white paper, 100 % is solid ink) to ink coverage. It is defined by the thirteen Duotone Curve fields (0, 5, 10, 20, … 90, 95, 100 %); blank fields are skipped and the curve is linear between the others.

The printed color is a subtractive model. Each ink passes `1 − c · (1 − ink)` of the paper's white at coverage `c`, and overlapping inks multiply:

```
out = Π over inks of (1 − coverage(k) · (1 − ink))
```

The product is taken on encoded values, not in linear light. A black ink with a linear curve then reproduces the gray image exactly, as a Photoshop Monotone does. In linear light, the same ink would print the midtones far lighter than the gray they come from.

This is a model, not a press simulation: Photoshop's duotone rendering, the Overprint Colors matrix and Pantone ink books are not reproduced, and inks are chosen as RGB colors.

The inks are applied:

- on screen, through the view transform below;
- in exported files, where the rendered RGB image is written;
- when converting to RGB, where the inks become pixels.

PSD has a duotone mode, but its ink data is a proprietary block. PSD files are therefore saved as Grayscale, with a note that the inks were not saved.

## View transform

Duotone documents are shown through a 33×33×33 grid over 8-bit working-space RGB. The grid holds the transformed color (16 bits per channel) and an out-of-gamut flag, which the Gamut Warning uses (see [soft-proofing.md](soft-proofing.md)). A pixel is interpolated trilinearly in integer arithmetic:

1. Un-premultiply with `(v · 255 + a/2) / a`.
2. Scale the position by 32/255. The integer part selects the cell, the remainder `f` (0–254) the weight.
3. Interpolate each axis with `(x · (255 − f) + y · f + 127) / 255`.
4. Round to 8 bits with `(v · 255 + 32767) / 65535`, or show the warning color when the interpolated flag is at least half.
5. Premultiply again.

The display conversion to sRGB follows. The CPU viewport (`render_view_with`) and the WebGPU presenter run the same integer steps. `view_transforms_match_the_cpu_viewport` checks that their frames are identical at 1:1 zoom, in sRGB and Display P3.

The duotone grid is built from `Duotone::render` and cached per document. It is rebuilt only when the inks or the working space change.

## Files

| Format | Grayscale | Indexed Color | Duotone |
|---|---|---|---|
| PNG | Gray or gray + alpha, 8 or 16 bits | Palette with `tRNS` | RGB(A) with the inks |
| GIF | — | Palette, transparent index | RGB reduced by the encoder |
| JPEG | Gray | RGB | RGB with the inks |
| TIFF | Gray, 8 or 16 bits (transparency flattened with a note) | RGB(A) | RGB(A) with the inks |
| PSD | Mode 1 with layers and alpha channels | Mode 2 with its table (no layers or alpha channels) | Mode 1, inks dropped with a note |

Gray files embed a gray ICC profile whose tone curve is the working space's (or the embedded RGB profile's green curve), with a D50 white. Opening a palette PNG or GIF without partial transparency gives an Indexed Color document with the file's colors. Opening a gray PNG, JPEG or TIFF gives a Grayscale document. A palette that cannot be kept (over 256 colors, or partly transparent entries) opens as RGB. The mode is saved in `.rvl` projects.

## Limitations

- Lab Color, CMYK Color, Bitmap and Multichannel editing modes are not implemented. CMYK is available as a soft proof, a readout and an export; see [soft-proofing.md](soft-proofing.md).
- In Grayscale and Duotone images the Channels panel shows the single composite channel; channel-specific adjustments still offer Red, Green and Blue, which hold the same gray.
- Indexed Color images are flattened by the conversion, but new layers can be added afterwards (Photoshop does not allow layers in this mode). Every layer is projected onto the table.
