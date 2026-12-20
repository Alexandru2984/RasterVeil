# Photoshop documents (PSD / PSB)

Implementation: `crates/engine-interchange/src/psd.rs`, following Adobe's *Photoshop File Formats Specification*.

## Import

| Supported | Details |
|---|---|
| Versions | PSD (version 1) and PSB (version 2, large document format), within the 30 000 px limit per side |
| Color modes | RGB; Grayscale; 8-bit Indexed Color (table + transparent index 1046/1047); CMYK (mode 4, decoded via embedded CMYK ICC profile or analytical model); Lab (mode 9, CIE L\*a\*b\*). See [image modes](../algorithms/image-modes.md) |
| Depths | 8, 16 and 32 bits per channel. This becomes the document's bit depth (32-bit maps to float) |
| Channel compression | Raw, RLE (PackBits), ZIP, and ZIP with prediction (8, 16 and 32-bit) |
| Layers | Layer records from the standard section, or from the `Lr16` / `Lr32` blocks used by 16- and 32-bit files |
| Groups | Folder records with their section dividers. Pass-through groups stay pass-through; open and closed state is kept |
| Layer properties | All 27 blend modes, opacity, fill opacity (`iOpa`), clipping, visibility, locks (`lspf`) and Unicode names (`luni`) |
| Masks | User masks: rectangle, default color, enabled state, density and feather. With a vector mask, the user mask comes from the real user mask (channel −3) and its own header; a −2 channel that Photoshop marks as rendered from the vector mask (flag 8) is not imported as a layer mask |
| Vector masks | `vmsk` / `vsms` path records become vector masks: subpaths with their operations (combine, subtract, intersect, exclude and merged components), the initial-fill record, invert, link and enabled flags, and the vector mask density and feather from the mask parameters |
| Paths | Saved paths (resources 2000–2997, named by their resource names) and the work path (1025) become paths of the Paths panel. Unreadable records are skipped with a note |
| Artboards | Top-level groups with an `artb`, `artd` or `abdd` block become artboards: `artboardRect` and `artboardBackgroundType` (1 white, 2 black, 3 transparent, 4 the `Clr ` color). An unreadable block opens the group as a plain group, with a warning |
| Text layers | `TySh` (`TypeToolObjectSetting`) blocks become editable Text layers with their string, font family, size, leading, tracking, scaling, baseline shift, color, faux bold/italic, underline/strikethrough, caps, script position, per-range runs, paragraph alignment/indents/spacing, point vs. paragraph box bounds and Warp Text descriptor, while keeping Photoshop's rendered pixels as the initial cache until edited |
| Image resources | Resolution (1005) and ICC profile (1039). The profile is applied as for other formats (see `docs/architecture/color-management.md`) |
| Alpha channels | The named extra channels of the image data become alpha channels: names from 1045 (Unicode) or 1006, overlay color and opacity from 1077. They are the last channels of the image data, after the composite's transparency in layered files |
| Files without layers | Read from the flattened image data |

Not imported, each reported as a warning that lists the affected layers:

| Item | What happens |
|---|---|
| Smart objects and legacy Photoshop 5 `tySh` / damaged `TySh` text blocks | Arrive as their rendered pixels |
| Layer styles | Not imported |
| Adjustment and fill layers without pixel data | Skipped |
| Unknown blend modes | Become Normal |
| Spot channels | Imported as alpha channels |
| Unnamed extra channels of a flattened file | Ignored (transparency or channels without a name resource) |
| Duotone, multichannel and 1-bit bitmap documents, and 16-bit Indexed files | Refused with a clear message |

## Export

- **Layers:** layered PSD at the document size, at 8 bits per channel (U8 documents) or 16 bits (U16 documents; float documents are converted to 16-bit with a warning).
- **Groups:** written as divider plus folder records.
- **Properties:** blend modes, opacity, fill opacity, clipping, visibility, locks and Unicode names.
- **Masks:** layer masks are written with density and feather already applied.
- **Vector masks:** written as `vmsk` path records (subpath operations, invert, link and enabled flags; Reveal All as an initial-fill record), with the vector mask's density and feather as mask parameters. The rendered mask is not written as a −2 channel.
- **Artboards:** an `artb` block (version 16, then a descriptor) on each artboard's folder record: `artboardRect` as a `classFloatRect`, an empty `guideIndeces`, `artboardPresetName`, `Clr ` (RGB, 0–255) and `artboardBackgroundType`. Opaque backgrounds are written as type 4 with their color; transparent ones as type 3.
- **Paths:** saved paths as resources 2000+ with their names, and the work path as 1025. Coordinates are 8.24 fixed-point fractions of the document size, as the format requires; quadratic segments are written as the equivalent cubics. CMYK exports are flattened and carry no paths.
- **Flattened composite:** written with transparency, its color matted against white as Photoshop does, so viewers that ignore layers still show the image.
- **Alpha channels:** written after the composite's transparency, with their names (1006, and 1045 in Unicode) and overlay color and opacity (1077). PSD holds at most 52 of them next to RGB and transparency; more are left out with a warning.
- **Compression:** 8-bit channels use RLE; 16-bit channels are stored raw.
- **Text layers:** written with both their rendered pixel channels (for viewers without a type engine) and an `8BIM` `TySh` tagged block (`TxLr` descriptor, `EngineData` COS stream with `FontSet`, `StyleRun`, `ParagraphRun`, point/box geometry and `warp` descriptor), so text layers round-trip as editable Type layers in Photoshop and RasterVeil.
- **Image modes:**
  - Grayscale documents are written as mode 1, with layers and alpha channels.
  - Indexed Color documents are written as mode 2, flattened, with their table and color count (1046).
  - Duotone documents are written as Grayscale, because PSD's duotone ink data is a proprietary block. A note says the inks were not saved.
  - Lab Color documents are written as mode 9 (layered, 8 or 16 bits per channel) and CMYK Color documents are written as mode 4 (layered, 8 or 16 bits per channel, inverted inks).
  - See [image modes](../algorithms/image-modes.md).
- **CMYK:** with a CMYK profile loaded in View ▸ Proof Setup, Export As can also write a flattened ICC-separated mode 4 file (8 or 16 bits, values inverted as the format requires, profile in 1039). See [soft proofing](../algorithms/soft-proofing.md).
- **Rasterized content:** shape and smart-object layers are exported as pixels; fill layers are rendered to pixels. Type-on-a-path layers keep their rendered pixels alongside their `TySh` text and styling.
- **Composite-only content:** layer styles and adjustment layers are not representable without Photoshop's own descriptors, so they are visible only in the flattened image. A warning lists these layers.
- **Layer comps** are not written: Photoshop keeps them in resource 1065 as action descriptors that RasterVeil does not produce. Projects keep them.

## Validation

- **Round-trip tests** (`crates/engine-interchange/tests/roundtrip.rs`) check that the layer tree, blend modes, opacity, fill, clipping, visibility, masks, vector masks (operations, invert, link, enabled, density and feather, next to a layer mask), paths (saved and work), artboards and alpha channels (layered and flattened files, 8 and 16 bits) survive export and import. The composites must match within 3/255 (8-bit) or 2·10⁻⁴ (16-bit).
- **Independent reader:** [psd-tools](https://github.com/psd-tools/psd-tools) 1.27 reads exported files with the correct structure. psd-tools 1.28 reads exported alpha channels with their names, display information and plane data. Its own re-rendering of the layers matches RasterVeil's composite within 1/255, and the stored flattened image matches within 2/255.
- **Independent writer:** files written by psd-tools with raw, RLE, ZIP and ZIP-with-prediction channels, and with groups, are imported with the correct structure, and they render within 1/255 of psd-tools.
- **Artboards:** psd-tools 1.28 reads exported artboards as its `Artboard` class, with the same rectangles and custom colors. Its document composite clips to the rectangles but, as its source notes, does not draw artboard backgrounds.
  - **Background type values:** the meaning of the type values comes from Photoshop scripting examples posted on Adobe's community forums, which use 1 = White, 2 = Black, 3 = Transparent and 4 = Other ([an "All Artboards to Transparent" script](https://community.adobe.com/t5/photoshop-ecosystem-discussions/a-way-to-select-all-artboards-and-make-them-transparent/m-p/14581564), with a user confirming it works). Adobe's file format specification does not list them. psd-tools 1.28 uses 1 = Transparent, 2 = White and 3 = Black, so it reports RasterVeil's transparent artboards (type 3) as black. Writing opaque colors as type 4 avoids the disagreement for every opaque background.
- **Image modes:** psd-tools 1.28 reads exported Grayscale (mode 1, with layers), Indexed (mode 2, table intact) and CMYK files (mode 4, 8 and 16 bits). It reads the CMYK ink values as written.
- **Not tested:** files saved by Adobe Photoshop itself were not available, so compatibility with them is based on the specification and the independent library above.
- **Fuzzing:** the reader is fuzzed by the `psd_load` target.
