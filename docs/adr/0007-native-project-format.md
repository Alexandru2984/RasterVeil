# ADR-0007: Native project format

**Status:** accepted

## Context

Projects must round-trip every feature, open quickly, survive corruption detection, allow reading the thumbnail without decoding pixels (both the server and the library use this), and evolve over time.

## Decision

`.rvl` is a binary container with:
- a header (magic, version, CRCs);
- independently compressed resources (LZ4, or stored when that is smaller);
- an LZ4-compressed JSON index.

Resource 0 is a JSON manifest. There is one resource per tile. See `docs/file-formats/rvl.md`.

## Alternatives

| Alternative | Why not |
|---|---|
| ZIP with PNG layers (like OpenRaster) | Interoperable, but PNG cannot store f32 data or the full effect and smart-object model, and decoding is slower |
| A single JSON or MessagePack blob | No random access, and the whole file must be decoded to read the thumbnail |
| PSD as the native format | Proprietary semantics, and its features differ from ours |

## Trade-offs

The format is custom, so interoperability goes through export formats.

## Consequences

- Per-resource CRCs give precise corruption reports.
- Minor versions can add JSON fields compatibly; unknown layer kinds degrade to placeholders.
