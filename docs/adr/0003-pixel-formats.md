# ADR-0003: Pixel formats

**Status:** accepted

## Context

Professional workflows need 8-bit, 16-bit and float documents. Algorithms should not be written three times, and alpha handling must be correct.

## Decision

- **Storage:** straight (non-premultiplied) RGBA at the document depth: `u8`, `u16` or `f32`.
- **Processing:** every operation reads a region into an `ImageBuf` of **premultiplied `f32` RGBA**, processes it, and writes it back with rounding to the storage depth.
- **Display cache:** premultiplied RGBA8.

## Alternatives

| Alternative | Why not |
|---|---|
| Premultiplied storage | Loses color information in low-alpha areas at 8 bits; editing transparent pixels would become lossy |
| Generic code over the storage type | Triples code size, and every filter would need depth-specific clamping |

## Trade-offs

The f32 working buffers cost 16 bytes per pixel during an operation. Operations are bounded by region (tiles or the selection bounds) and checked against the memory budget.

## Consequences

- One implementation per algorithm, correct alpha behavior (convolution on premultiplied data avoids dark fringes), and full precision for 16-bit and float documents.
