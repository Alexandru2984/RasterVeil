# The `.rvl` project format (version 1.3)

`.rvl` is RasterVeil's native, lossless project format. It stores the whole document:
- the layer tree, every layer type and its properties;
- masks, layer styles, smart-object sources and smart filters;
- adjustment parameters, text and vector data;
- the active selection, alpha channels, metadata, the ICC profile and an embedded thumbnail.

Implementation: `crates/engine-project` (`container.rs` for the binary container, `lib.rs` for the manifest and its mapping).

## Container

```text
offset  size  field
0       8     magic "RVLPROJ\0"
8       2     major version (u16 LE)      = 1
10      2     minor version (u16 LE)      = 3
12      4     flags (reserved, 0)
16      8     index offset (u64 LE)
24      8     index length, compressed (u64 LE)
32      8     index length, uncompressed (u64 LE)
40      4     CRC-32 of the compressed index
44      4     CRC-32 of header bytes 0..44
48      16    reserved (zero)
64      …     resources, concatenated
…             index: LZ4 block-compressed JSON
```

The index lists every resource with these fields:

| Field | Meaning |
|---|---|
| `id` | Resource number |
| `kind` | Resource type |
| `offset` | Position in the file |
| `length` | Stored size |
| `raw_length` | Uncompressed size |
| `codec` | `store` or `lz4` |
| `crc32` | CRC-32 of the stored bytes |

Because each resource can be located and verified independently, a reader can extract the thumbnail without decoding any pixels. The server does exactly that for cloud uploads.

### Validation

`container::Reader::open` performs these checks:

1. The magic and the header CRC match.
2. The major version is supported. A newer major version is rejected; a newer minor version opens with a warning.
3. The index lies inside the file, its CRC matches, and its uncompressed size is at most 64 MiB.
4. Every resource lies between the header and the index, and declares at most 512 MiB uncompressed (a guard against decompression bombs).
5. On read, each resource's CRC is checked, and its LZ4 payload must decompress to exactly `raw_length` bytes.

## Manifest (resource 0)

Resource 0 is JSON with the following structure:

```json
{
  "format": "rasterveil-project",
  "version": [1, 3],
  "generator": "RasterVeil 0.1.0",
  "document": { "name": "...", "width": 4000, "height": 3000, "depth": "u8", "...": "..." },
  "root": [12, 7, 3],
  "layers": [ { "id": 3, "name": "Background", "kind": { "type": "raster", "...": "..." }, "...": "..." } ],
  "smart_sources": [ ],
  "selection": null,
  "channels": [ { "id": 1, "name": "Alpha 1", "mask": { "default": 0, "tiles": [ ] }, "color": [255, 0, 0], "opacity": 0.5 } ],
  "paths": [ { "id": 1, "name": "Path 1", "work": false, "path": { "commands": [ ], "ops": ["combine"] } } ],
  "layer_comps": [ { "id": 1, "name": "Layer Comp 1", "comment": "", "visibility": true, "position": true, "appearance": true, "layers": { "3": { "visible": true, "position": [0, 0], "opacity": 1.0, "...": "..." } } } ],
  "thumbnail": 41
}
```

`channels` (added in 1.1) lists the alpha channels in panel order. Each holds an 8-bit mask like the selection, plus the overlay color and opacity used when the channel is shown. Readers of 1.0 ignore it; 1.0 files load with no channels.

`paths` (added in 1.2) lists the paths of the Paths panel in order: subpath commands in document pixels, one operation per subpath (`combine`, `subtract`, `intersect`, `exclude` or `merge`), and at most one work path. A layer can also carry `vector_mask`: `{ "path": {...}, "invert": false, "enabled": true, "linked": true, "density": 1.0, "feather": 0.0 }`. Readers check the limits (999 paths, 255-character names, 1 000 000 commands per path, unique ids). Readers of 1.1 ignore both fields; 1.1 files load with no paths.

`layer_comps` (added in 1.2) lists the layer comps in panel order. Each holds the switches for what applying restores, and per layer id the recorded visibility, content position (`null` for groups), opacity, fill opacity, blend mode and layer style. Readers check the limits (500 comps, 255-character names, 4000-character comments, 100 000 layer entries per comp, unique ids, opacities in 0–1).

A top-level group can carry `artboard` (added in 1.2): `{ "rect": { "x": 0, "y": 0, "w": 1920, "h": 1080 }, "background": { "r": 1, "g": 1, "b": 1, "a": 1 } }`, with `null` for a transparent background. Readers refuse rectangles outside 1–100 000 px per side or ±2²⁴ px of the origin, non-opaque backgrounds and more than 1000 artboards. An artboard on a layer that is not a top-level group is dropped with a warning. See [layer organization](../algorithms/layer-organization.md).

Text layers (extended in 1.3) add optional `box_height` (paragraph box clipping), `runs` (at most 10 000 UTF-16 styled ranges), `path` (Type on a Path with a `VectorPath`, start `offset` and `flip`), `warp` (Warp Text style, orientation, bend and distortions) and extended `TextStyle` fields (tracking, horizontal/vertical scale, kerning, caps, superscript/subscript, underline, strikethrough, OpenType features, paragraph indents and spacing, and justified alignments). Readers of 1.2 ignore the new fields; 1.2 files load with defaults. See [type](../algorithms/type.md).

### Pixel data

Pixels are stored per 256 × 256 tile, one resource per tile, compressed with LZ4. Each tile is stored at its document precision:

| Depth | Storage per channel |
|---|---|
| `u8` | 8 bits |
| `u16` | 16-bit little-endian |
| `f32` | 32-bit float, little-endian |

Masks are stored as 8-bit tiles. Tiles shared between layers in memory (copy-on-write) are written once and referenced twice.

### Thumbnail

The thumbnail is a PNG of at most 256 px on the long side, stored without compression (`codec: store`).

## Compatibility rules

- Readers ignore unknown JSON fields, so newer minor versions can add data.
- Unknown layer kinds load as empty placeholder layers, and the reader reports a warning.
- Writers always emit the current version. Saving an old file upgrades it.

## Robustness

- The reader and the manifest loader are fuzzed: the `project_load` target in `fuzz/`.
- Malformed input is rejected with an error and never panics.
- The reader validates document dimensions before allocating the document, and checks that each tile payload has the exact size its bit depth requires.
