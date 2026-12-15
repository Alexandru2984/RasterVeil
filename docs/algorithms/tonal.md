# Automatic and statistics-based adjustments

These adjustments close item 7 of [the parity roadmap](../photoshop-parity.md). None of them uses a learned model.

| Command | Menu | Code |
|---|---|---|
| Auto Tone, Auto Contrast, Auto Color | Image (Shift+Ctrl+L, Alt+Shift+Ctrl+L, Shift+Ctrl+B); the Auto button of Levels | `crates/engine-filters/src/tonal.rs`, `crates/engine-tools/src/tonal.rs` |
| Equalize | Image ▸ Adjustments | same |
| Desaturate | Image ▸ Adjustments (Shift+Ctrl+U) | `crates/engine-tools/src/tonal.rs` |
| Match Color | Image ▸ Adjustments | `tonal.rs` (both crates), `apps/web/src/dialogs/ToneDialogs.tsx` |
| Replace Color | Image ▸ Adjustments | `crates/engine-filters/src/tonal.rs` |
| HDR Toning | Image ▸ Adjustments | `crates/engine-filters/src/hdr_toning.rs` |

All of them change the active layer's pixels, or the layer mask or alpha channel being edited. Each one is one history state and records into Actions.

- **Auto commands and Equalize** are measured when they run. A recorded step therefore measures the image it is played on, as in Photoshop.
- **Match Color** records the source's statistics, because the source document may not be open at playback.

## Measuring the image

The statistics come from the straight (unpremultiplied) colors of the layer's visible pixels. With an active selection, only the pixels at least half selected are measured. Layers larger than about a megapixel are sampled on a regular grid of about a million pixels.

## Auto Tone, Auto Contrast, Auto Color

Each computes a Levels adjustment from 4096-bin histograms and applies it. The Auto button of the Levels dialog fills in the same values instead.

- **Auto Tone** (*Enhance Per Channel Contrast*). Each channel's black and white input points are the values below and above which 0.1 % of the pixels lie. Contrast rises and color casts in the shadows and highlights are removed.
- **Auto Contrast** (*Enhance Monochromatic Contrast*). The same points are taken from the three channels together and set on the master channel, so the colors keep their balance.
- **Auto Color** (*Find Dark & Light Colors*). The darkest 0.1 % and the lightest 0.1 % of the pixels by luminosity are averaged. Each channel maps the dark color's value to black and the light color's value to white.
- **Snap Neutral Midtones** (on for Auto Color; a checkbox for the Auto button). Midtones are pixels with HSL lightness 0.2–0.8 after the end points. The tenth of them closest to gray is averaged. Each channel gets the gamma that turns that average into a gray of the same lightness, clamped to 0.5–2.
  - If even those pixels are more than about 38 levels from gray, the image has no neutral and nothing is snapped.
- A channel whose end points are less than two levels apart is left unchanged.

The clipping fractions and the snap are options of the `auto-adjust` command. The dialog's Auto button uses 0.1 %, like Photoshop's default.

## Equalize

The histogram of all three channels together (4096 bins) is mapped through its cumulative distribution. The darkest value becomes black, the brightest white, and the values between are spread evenly. One table applies to every channel, so hues keep their balance.

With a selection, a dialog offers the two Photoshop choices:

- equalize the selection only;
- remap the entire layer by the selection's histogram.

## Desaturate

Each color becomes the gray of its HSL lightness, `(max + min) / 2`. That is Photoshop's Desaturate and the result of Hue/Saturation at −100 saturation.

## Match Color

Color transfer after Reinhard, Ashikhmin, Gooch and Shirley (*Color Transfer between Images*, 2001), in CIE L\*a\*b\*. The Lab white is D65, the white of every working space. Each channel is shifted and scaled so that the target's mean and standard deviation become the source's.

- **Luminance** (1–200, 100 unchanged) applies the exponent `100 / Luminance` to L\*, so 200 brightens the midtones without clipping.
- **Color Intensity** (1–200) scales a\* and b\*; 1 is nearly gray.
- **Fade** blends back towards the original.
- **Neutralize** moves the average a\* and b\* to zero, which removes a color cast.
  - With *Source: None*, only Neutralize and the sliders apply.
- **Use selection in source / target to calculate**: the source's or target's statistics come from its selection only.

The source is any open document: its merged image or one of its raster layers. The source statistics are measured with the preview turned off, so the target may be its own source.

Match Color cannot be a smart filter, since it needs the statistics of the pixels it changes.

## Replace Color

A soft color-range selection of the sampled colors, shifted in hue, saturation and lightness the way Hue/Saturation shifts them. A pixel's weight is `1 − d / Fuzziness`, clamped to 0–1, where `d` is its Euclidean RGB distance in 8-bit levels to the nearest sampled color. Its color moves by that weight towards the shifted color.

In the dialog:

- a click on the image samples a color;
- Shift-click adds a color, up to 16;
- Alt-click removes the closest color.

Samples are read from the layer as it is without the preview.

Photoshop's *Localized Color Clusters* and the mask preview in the dialog are not implemented.

## HDR Toning

A filter on the active layer: Photoshop flattens the image first, RasterVeil does not. It works in linear light, in the document's working space, on the luminance `Y` of that space. It has four methods.

- **Local Adaptation.**
  - Log luminance `log2(Y + 1/4096)` is split into a base, from a guided filter of radius *Radius*, and the detail left over. The guided filter's ε is `(Strength / 2)²` in stops², so differences much smaller than about half of *Strength* are smoothed into the base. Large radii use the fast guided filter on cells of up to 4×4 pixels, anchored to document coordinates.
  - The base is scaled around middle gray (0.18) by `1 / Gamma`, shifted by *Exposure* stops, and by up to ±2 stops in the shadows (*Shadow*) and highlights (*Highlight*). The detail is multiplied by `1 + Detail`.
  - Colors are scaled to the new luminance, then *Vibrance*, *Saturation* (as the Vibrance adjustment) and the toning curve apply.
  - At Gamma 1, Exposure 0 and Detail 0 the image is unchanged. Photoshop's defaults (Radius 16, Strength 0.52, Detail 30 %, Saturation 20 %) raise local contrast.
- **Equalize Histogram.** The histogram adjustment of Ward Larson, Rushmeier and Piatko (1997). Log luminance is mapped through its cumulative histogram onto a display range of 1/200 of white to white. Bins are capped so that the mapping never adds contrast.
- **Exposure and Gamma.** Linear light times `2^Exposure`, then the power `1 / Gamma`.
- **Highlight Compression.** Reinhard's global operator, `Y (1 + Y / W²) / (1 + Y)`, with `W` the brightest luminance of the layer. Images with nothing brighter than white (every 8- and 16-bit image) are unchanged; 32-bit images with values above 1 are brought into range.

Local Adaptation's result does not depend on how the layer is split into chunks: the guided filter's halo covers its reach. The other global methods read the whole layer.

Photoshop's *Smooth Edges* option and its presets are not implemented.

## Verification

- `engine-color`: Lab values of white, gray and sRGB red against published values, and round trips in all five working spaces.
- `engine-filters` (`tonal.rs`, `hdr_toning.rs`):
  - Auto Tone stretches each channel, Auto Contrast keeps the balance, and Auto Color removes a midtone cast that Auto Tone keeps;
  - clipping ignores outliers, and flat images are left alone;
  - Equalize sends the median to the middle;
  - Match Color reproduces the source statistics and fades back to the original; Neutralize centers a\* and b\*, and zero intensity gives gray;
  - Replace Color changes only the sampled color;
  - HDR Toning is the identity at neutral settings; Gamma compresses, Detail sharpens edges, and the three global methods behave as described.
- `filter::tests::new_filters_are_chunk_invariant` includes Match Color, Replace Color and three HDR Toning settings.
- `engine-tools` (`tonal.rs`), on a document:
  - Auto Contrast measures and changes only the selection;
  - Equalize changes the selection or the whole layer;
  - Desaturate uses HSL lightness;
  - Match Color measures its target;
  - the sample count is capped.
- `apps/web/e2e/tonal.spec.ts`, in Chromium, Firefox and WebKit:
  - every command from the menus and shortcuts;
  - the Equalize selection dialog and the Auto button of Levels;
  - Replace Color sampling with click, Shift-click and Alt-click;
  - Match Color between two documents, and HDR Toning methods;
  - Color Range selecting a sampled color.
