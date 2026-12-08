# ADR-0002: 256 × 256 tiles

**Status:** accepted

## Context

Documents can be large (up to 100 000 px per side, bounded by the memory budget). Edits are usually local. History needs to retain only what changed.

## Decision

Rasters and masks are sparse grids of 256 × 256 tiles, reference-counted (`Arc`) and copied on write. Missing tiles are transparent.

## Alternatives

| Tile size | Trade-off |
|---|---|
| 64 or 128 | Finer copy-on-write granularity, but 4–16× more tiles: more per-tile overhead and larger indexes and manifests |
| 512 or larger | Less overhead, but a small brush dab copies up to 1 MiB (u8) or 4 MiB (f32) for history |
| Untiled buffers | Simplest, but every edit would duplicate the layer for undo |

## Trade-offs

At 256, a u8 tile is 256 KiB and an f32 tile is 1 MiB. A brush stroke typically touches a handful of tiles. Composite-cache and mip computations align with the tile grid.

## Consequences

- History, smart-object sources and duplicated layers share memory automatically.
- The `.rvl` format stores one resource per tile, so a reader can stream or verify tiles individually.
