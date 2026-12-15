# Photoshop documents (PSD / PSB)

Implementation: `crates/engine-interchange/src/psd.rs`, following Adobe's *Photoshop File Formats Specification*.

## Import

| Supported | Details |
|---|---|
| Versions | PSD (version 1) and PSB (version 2, large document format), within the 30 000 px limit per side |
| Color modes | RGB; Grayscale, which opens as a Grayscale document; 8-bit Indexed Color, which opens as an Indexed Color document with its table and transparent index (1046, 1047). See [image modes](../algorithms/image-modes.md) |
| Depths | 8, 16 and 32 bits per channel. This becomes the document's bit depth (32-bit maps to float) |
| Channel compression | Raw, RLE (PackBits), ZIP, and ZIP with prediction (8, 16 and 32-bit) |
| Layers | Layer records from the standard section, or from the `Lr16` / `Lr32` blocks used by 16- and 32-bit files |
| Groups | Folder records with their section dividers. Pass-through groups stay pass-through; open and closed state is kept |
| Layer properties | All 27 blend modes, opacity, fill opacity (`iOpa`), clipping, visibility, locks (`lspf`) and Unicode names (`luni`) |
| Masks | User masks: rectangle, default color, enabled state, density and feather. The real user mask (channel −3) is preferred when a vector mask is also present |
| Image resources | Resolution (1005) and ICC profile (1039). The profile is applied as for other formats (see `docs/architecture/color-management.md`) |
| Alpha channels | The named extra channels of the image data become alpha channels: names from 1045 (Unicode) or 1006, overlay color and opacity from 1077. They are the last channels of the image data, after the composite's transparency in layered files |
| Files without layers | Read from the flattened image data |

Not imported, each reported as a warning that lists the affected layers:

| Item | What happens |
|---|---|
| Text layers and smart objects | Arrive as their rendered pixels |
| Layer styles | Not imported |
| Vector masks | Ignored |
| Adjustment and fill layers without pixel data | Skipped |
| Unknown blend modes | Become Normal |
| Spot channels | Imported as alpha channels |
| Unnamed extra channels of a flattened file | Ignored (transparency or channels without a name resource) |
| CMYK, Lab, duotone, multichannel and 1-bit bitmap documents, and 16-bit Indexed files | Refused with a clear message (convert to RGB first) |

## Export

- **Layers:** layered PSD at the document size, at 8 bits per channel (U8 documents) or 16 bits (U16 documents; float documents are converted to 16-bit with a warning).
- **Groups:** written as divider plus folder records.
- **Properties:** blend modes, opacity, fill opacity, clipping, visibility, locks and Unicode names.
- **Masks:** layer masks are written with density and feather already applied.
- **Flattened composite:** written with transparency, its color matted against white as Photoshop does, so viewers that ignore layers still show the image.
- **Alpha channels:** written after the composite's transparency, with their names (1006, and 1045 in Unicode) and overlay color and opacity (1077). PSD holds at most 52 of them next to RGB and transparency; more are left out with a warning.
- **Compression:** 8-bit channels use RLE; 16-bit channels are stored raw.
- **Image modes:**
  - Grayscale documents are written as mode 1, with layers and alpha channels.
  - Indexed Color documents are written as mode 2, flattened, with their table and color count (1046).
  - Duotone documents are written as Grayscale, because PSD's duotone ink data is a proprietary block. A note says the inks were not saved.
  - See [image modes](../algorithms/image-modes.md).
- **CMYK:** with a CMYK profile loaded in View ▸ Proof Setup, Export As can write a flattened mode 4 file (8 or 16 bits, values inverted as the format requires, profile in 1039). See [soft proofing](../algorithms/soft-proofing.md).
- **Rasterized content:** text, shape and smart-object layers are exported as pixels; fill layers are rendered to pixels.
- **Composite-only content:** layer styles and adjustment layers are not representable without Photoshop's own descriptors, so they are visible only in the flattened image. A warning lists these layers.

## Validation

- **Round-trip tests** (`crates/engine-interchange/tests/roundtrip.rs`) check that the layer tree, blend modes, opacity, fill, clipping, visibility, masks and alpha channels (layered and flattened files, 8 and 16 bits) survive export and import. The composites must match within 3/255 (8-bit) or 2·10⁻⁴ (16-bit).
- **Independent reader:** [psd-tools](https://github.com/psd-tools/psd-tools) 1.27 reads exported files with the correct structure. psd-tools 1.28 reads exported alpha channels with their names, display information and plane data. Its own re-rendering of the layers matches RasterVeil's composite within 1/255, and the stored flattened image matches within 2/255.
- **Independent writer:** files written by psd-tools with raw, RLE, ZIP and ZIP-with-prediction channels, and with groups, are imported with the correct structure, and they render within 1/255 of psd-tools.
- **Image modes:** psd-tools 1.28 reads exported Grayscale (mode 1, with layers), Indexed (mode 2, table intact) and CMYK files (mode 4, 8 and 16 bits). It reads the CMYK ink values as written.
- **Not tested:** files saved by Adobe Photoshop itself were not available, so compatibility with them is based on the specification and the independent library above.
- **Fuzzing:** the reader is fuzzed by the `psd_load` target.
