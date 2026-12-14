# ADR-0005: Color management scope

**Status:** accepted; amended by [ADR-0014](0014-icc-profiles.md), which applies embedded profiles instead of only preserving them.

## Context

Full ICC color management (profile parsing, perceptual intents, CMYK, display management) is large and must be right to be useful. A browser canvas is sRGB unless explicitly configured otherwise.

## Decision

- Documents are tagged with a built-in RGB working space: sRGB, Display P3, Adobe RGB, Rec. 2020 or linear sRGB.
- Pixel values are processed in the encoded space. Light-based operations convert explicitly.
- Embedded ICC profiles are preserved losslessly, saved in projects, and optionally re-embedded on export, but they are **not** used to convert pixels.
- Conversions between the built-in spaces use their exact primaries and transfer functions through CIE XYZ (D65), with relative colorimetric clipping. Image ▸ Color Space offers "convert" and "assign".

## Alternatives

Use a full CMM (for example lcms2 compiled to WASM) now. This was rejected for the first release because of code size and the risk of half-correct conversions without display management.

## Trade-offs

Files carrying non-sRGB profiles display with their encoded values. This is stated in the documentation and in the implementation status.

## Consequences

- Round trips are lossless.
- Adding conversions later is additive: the profile bytes are already kept.
