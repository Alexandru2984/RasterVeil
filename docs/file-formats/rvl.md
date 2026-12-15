# The `.rvl` project format (version 1.1)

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
10      2     minor version (u16 LE)      = 1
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
  "version": [1, 1],
  "generator": "RasterVeil 0.1.0",
  "document": { "name": "...", "width": 4000, "height": 3000, "depth": "u8", "...": "..." },
  "root": [12, 7, 3],
  "layers": [ { "id": 3, "name": "Background", "kind": { "type": "raster", "...": "..." }, "...": "..." } ],
  "smart_sources": [ ],
  "selection": null,
  "channels": [ { "id": 1, "name": "Alpha 1", "mask": { "default": 0, "tiles": [ ] }, "color": [255, 0, 0], "opacity": 0.5 } ],
  "thumbnail": 41
}
```

`channels` (added in 1.1) lists the alpha channels in panel order. Each holds an 8-bit mask like the selection, plus the overlay color and opacity used when the channel is shown. Readers of 1.0 ignore it; 1.0 files load with no channels.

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
