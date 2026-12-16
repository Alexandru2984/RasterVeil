# OpenRaster (ORA)

Implementation: `crates/engine-interchange/src/ora.rs`, following the [OpenRaster specification](https://www.openraster.org/). OpenRaster is the open layered format of GIMP, Krita and MyPaint.

## Structure

An ORA file is a ZIP archive containing:
- `mimetype`: the first entry, stored, containing `image/openraster`;
- `stack.xml`: the layer tree;
- one PNG per layer under `data/`;
- `mergedimage.png`: the flattened image;
- `Thumbnails/thumbnail.png`: at most 256 px.

The ZIP and XML readers are purpose-built and bounded: no ZIP64, no encryption, verified CRCs, size-limited inflate, and limits on nesting depth and element count.

## Import

- **Groups and layers:** nested `<stack>` elements become groups; `<layer>` elements become raster layers at their `x`/`y` offsets.
- **Group isolation:** `isolation="isolate"` gives an isolated group. Otherwise ("auto") the group is pass-through unless its opacity or composite operation requires isolation.
- **Properties:** `opacity` and `visibility` are read.
- **Composite operations:** all `svg:` operations OpenRaster defines are read, as well as `svg:plus` (linear dodge) and RasterVeil's own `rasterveil:` names. Unknown operations become Normal, with a warning.
- **Bit depth:** if any layer is a 16-bit PNG, the document becomes 16-bit.
- **Other elements:** unsupported elements (for example `<text>` or `<filter>`) are skipped, with a warning.

## Export

- **Format:** every layer is written as an 8-bit or 16-bit PNG, matching the document depth (float documents become 16-bit).
- **Merged image:** the merged image is written at the same depth as the layers, plus an 8-bit thumbnail.
- **Composite operations:** blend modes without an OpenRaster equivalent (linear burn, vivid light, divide, …) are written under the `rasterveil:` prefix. Other applications will treat these layers as Normal, and a warning names them.
- **Not representable in OpenRaster:**
  - layer masks, vector masks and fill opacity are applied to the layer pixels (OpenRaster has no masks or paths), and paths are not written;
  - clipped layers are exported unclipped (warning);
  - group masks are dropped (warning);
  - artboards are written as plain groups, losing their clipping and background (warning; the merged image keeps them), and layer comps are not written;
  - no ICC profile can be stored: exporting a document that has a profile or a working space other than sRGB warns that readers will take the pixels as sRGB.
- **Rasterized content:** text, shape, smart-object and fill layers are exported as pixels. Layer styles and adjustment layers appear only in `mergedimage.png`.

## Validation

- **Round-trip tests:** export followed by import preserves the layer tree, blend modes and visibility, and the composite (8- and 16-bit).
- **Independent tools:** Python's `zipfile` and Pillow read the archive and the PNGs. The archive passes `testzip`, and `mergedimage.png` matches RasterVeil's composite exactly at 8 bits.
- **Independent writer:** an archive written with deflate compression by Python's `zipfile`, with nested stacks, entities in names and an unknown composite operation, imports correctly.
- **Fuzzing:** the reader is fuzzed by the `ora_load` target.
