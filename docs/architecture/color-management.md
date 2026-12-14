# Color management

RasterVeil edits in a built-in RGB working space and uses ICC profiles at the edges: when images come in, when files go out, and when the canvas is shown. Profiles are read with [moxcms](https://github.com/awxkee/moxcms), a pure-Rust CMM. Decisions are recorded in [ADR-0005](../adr/0005-color-management.md) and [ADR-0014](../adr/0014-icc-profiles.md).

## Working spaces

- Documents are tagged with one of five spaces: sRGB (default), Display P3, Adobe RGB (1998), Rec. 2020 or linear sRGB.
- Pixel values are stored and processed in that space's encoded form.
- `engine-color` defines each space by its primaries, D65 white point and transfer function. Conversions between them go encoded → linear → XYZ → linear → encoded, with relative colorimetric intent: out-of-gamut values are clipped, and there is no black point compensation.

### Converting and assigning
**Image ▸ Color Space…** has two modes:

- **Convert pixels** recomputes every layer so it keeps its appearance in the new space. This covers raster pixels, smart-object sources, text and shape colors, solid fills and gradient stops. Adjustment parameters and layer style colors are kept as they are. When the document keeps an unapplied profile (see below), the conversion starts from that profile.
- **Assign only** changes the working space and keeps the pixel values.

Both modes:
- run as a single undoable step;
- remove the embedded profile, which no longer describes the pixels (undo restores it).

8-bit conversions round each channel; the app warns and suggests 16 bits per channel.

## Profiles of opened and placed images

Profiles come from PNG (`iCCP`), JPEG (APP2), WebP (`ICCP`), TIFF (tag 34675) and PSD (resource 1039). They are parsed with size limits: 4 MiB per profile, 4 MB of lookup-table data, 65 536 curve entries. A profile must describe RGB or gray data and connect to XYZ or Lab. Device links, abstract and named-color profiles are refused, and so are CMYK and Lab image profiles, since the documents are RGB.

On opening, `engine-wasm`'s `color::manage_opened` decides what happens to the profile:

| The profile… | Result |
|---|---|
| is missing | The pixels are sRGB. |
| reproduces a built-in space (for example the sRGB, Display P3 or Adobe RGB profiles that cameras and browsers embed) | The document uses that working space and keeps the profile. Nothing is converted. |
| is another RGB or gray profile, with the **Convert** preference (default) | The pixels are converted into the smallest built-in space that holds the profile's gamut: sRGB, then Display P3, then Adobe RGB, otherwise Rec. 2020. The document then has no embedded profile. |
| is another profile, with the **Keep unmanaged** preference | The pixel values are used unchanged, as if they were sRGB, and the profile is kept with the document, shown as "not applied". **Image ▸ Color Space** applies it: it proposes the space chosen as above, and converting from the profile is one undoable step. |
| cannot be read or used | It is dropped with a warning, and the pixels are treated as sRGB. A gray profile on an image with color is also ignored. |

A notification states which case applied.

### Matching
A profile reproduces a built-in space when it maps a 9 × 9 × 9 grid of colors (73 levels for gray) to the same values as `engine-color`. Two values agree when they are equal within 0.002 encoded, or 10⁻⁴ in linear light. The linear test absorbs the fixed-point colorants of ICC files, which steep pure-gamma curves magnify in the shadows. Gray profiles can match only sRGB.

Each comparison needs a moxcms transform, which costs about 13 ms natively, because moxcms fills 64Ki-entry tables. Matrix/TRC profiles therefore skip candidates whose colorants differ from theirs by 0.02 or more in any XYZ component. Such colorants already differ by several 8-bit steps in the primaries, so the full comparison would reject them anyway.

Profiles that only approximate a built-in space do not match it and are converted through their own curves. This covers the ICC's sRGB v4 profile and the compact sRGB profiles. On a 52 × 52 × 52 grid of 8-bit colors, this changed about 3 % of the colors, by at most 2 steps.

### Gamut
The suggested space for a profile without a match is the first built-in space that holds a 5 × 5 × 5 grid of the profile's colors, which includes its primaries, secondaries and white. The test converts the grid to linear Rec. 2020 and then into each candidate space, and allows values from −0.003 to 1.003. Gray profiles are always placed in sRGB, since neutral colors fit every space.

### Transforms
Conversions use 64-bit floating-point transforms built by moxcms, with relative colorimetric intent. Pixels are converted in batches of 4096, from straight (un-premultiplied) alpha, and the alpha channel is unchanged. Input values are clamped to 0–1, so 32-bit float values above 1 are clipped.

### Real-world profiles
The 100 files in Ubuntu's `icc-profiles-free` and related packages (`/usr/share/color/icc`) were parsed as a check:

| Result | Files | Examples |
|---|---|---|
| Recognized as a built-in space | 17 | sRGB, sRGB2014, Display P3, Rec. 2020, Adobe RGB-compatible, scRGB (linear sRGB), sGrey |
| Converted | 43 | ProPhoto, ColorMatch, Wide Gamut, Rec. 709, Rec. 601, DCI-P3, and the sRGB v4 and compact sRGB profiles |
| Refused | 40 | 19 CMYK, Lab or XYZ profiles; 18 files that are not readable image profiles, such as measurement data, named-color and spectral profiles; 3 LUT-based profiles moxcms cannot connect (ROMM RGB, Gray-CIE L*, PRMG) |

Parsing all 100 took 0.96 s natively.

### Placing images
**File ▸ Place** converts the placed image into the document's working space: from its profile, from the built-in space its profile reproduces, or from sRGB when it has none. With **Keep unmanaged**, pixel values from a non-matching profile are placed unchanged. Placed images never change the document's own profile.

Images decoded by the browser (AVIF, HEIF, JPEG XL, SVG) reach the engine as 8-bit PNGs drawn on an sRGB canvas. The browser converts them to sRGB as it draws them, and their profiles are not kept.

## Exports

- PNG, JPEG, WebP and TIFF exports embed a profile when "Embed color profile" is checked:
  - the document's own profile when it has one, since it either reproduces the working space or describes the kept pixels;
  - otherwise a profile generated by moxcms for the working space, with the space's name as its description.
- **Convert to sRGB** is offered for documents that are not sRGB or that keep an unapplied profile. It converts the exported pixels, from the working space or from the kept profile, and embeds an sRGB profile.
- PSD exports always embed the document's profile, or one for its working space.
- BMP, GIF, OpenEXR and OpenRaster files cannot carry a profile. Exporting a non-sRGB document to them, without converting to sRGB, warns that readers will take the pixels as sRGB.

`.rvl` projects store the working space and the profile bytes, so a kept profile survives saving.

## Display

The canvas presents sRGB: browsers treat a default canvas as sRGB and map it to the screen. Documents in another working space are converted to sRGB on their way to the screen. The document and its composite cache are not affected.

- The conversion runs on 8-bit premultiplied pixels with integer arithmetic (`engine-render/src/display.rs`):
  1. un-premultiply;
  2. decode to 16-bit linear light through a 256-entry table;
  3. apply a 3 × 3 matrix with 12 fractional bits;
  4. clip to 0–65535;
  5. encode through a 65 536-entry table;
  6. re-premultiply.
- The CPU viewport and the WebGPU presenter (`present.wgsl`) run the same arithmetic on the same tables. The GPU tests require identical frames at 1:1.
- Against the exact floating-point conversion, results differ by at most one 8-bit step.
- Colors outside sRGB are clipped on screen only; the document keeps them. A wide-gamut display therefore shows Display P3 or Rec. 2020 documents clipped to sRGB.
- A profile kept without being applied is not used for display: its pixel values are shown as if they were in the working space.

## Linear-light operations

- Exposure, and resampling in linear mode, use the working space's transfer function.
- All other adjustments operate on encoded values, as professional editors do by default.

## 16-bit and 32-bit float documents

- High bit depths keep full precision through every operation.
- Export converts with rounding at the target depth.

## Not implemented

- Perceptual and saturation intents, and black point compensation.
- CMYK and Lab documents, and soft-proofing.
- Wide-gamut presentation: the canvas is sRGB.
- Conversion of adjustment parameters and layer style colors when the working space changes.

These limitations are also listed in `IMPLEMENTATION_STATUS.md`.
