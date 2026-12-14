# ADR-0014: Applying ICC profiles

**Status:** accepted. Amends [ADR-0005](0005-color-management.md).

## Context

ADR-0005 kept embedded profiles but never used them. As a result, an image with a wide-gamut or camera profile opened with wrong colors. A Display P3 document was also shown on the canvas as if its values were sRGB, and exports of non-sRGB documents carried no profile unless the source file had one.

## Decision

- **CMM.** Use moxcms (pure Rust, BSD-3-Clause/Apache-2.0). It was already compiled in as a dependency of `image`, so it adds no new third-party code. Profiles are parsed with size limits and fuzzed (`fuzz/fuzz_targets/icc_profile.rs`). Transforms are 64-bit float, with relative colorimetric intent.
- **Working spaces stay the five built-in RGB spaces.** Profiles are applied at the edges, and documents never carry an arbitrary profile as their working space. Filters, blend modes, linear-light operations and the GPU renderer therefore keep one definition of each space.
- **On open:**
  - a profile that reproduces a built-in space selects that space;
  - any other RGB or gray profile is converted into the smallest built-in space that holds its gamut;
  - a preference keeps such pixels unmanaged instead, with the profile kept and applicable later.
- **On place:** images are converted into the document's working space.
- **On export:** the document's profile is embedded, or one generated for its working space. Exports can also convert to sRGB.
- **On screen:** non-sRGB documents are converted to sRGB with an integer table-and-matrix pipeline. The CPU and WebGPU renderers share it and agree exactly.

## Alternatives

- **lcms2 compiled to WebAssembly.** This is a mature CMM, but it brings C code into the WASM engine and adds a second toolchain to the build. moxcms covers the needed profile classes in Rust.
- **Profiles as working spaces.** Editing directly in any embedded profile would avoid a conversion on open. It would also make every space-dependent operation (linear light, the display transform, GPU constants) depend on arbitrary lookup tables. Converting into the smallest built-in space that holds the gamut loses no colors the profile can describe, up to Rec. 2020.
- **A wide-gamut canvas** (`colorSpace: "display-p3"` for 2D and WebGPU canvases). It would show P3 colors on P3 screens. It is not done yet: the 2D canvas option is not available in every supported browser, and both renderers would need a second presentation path.

## Trade-offs

- Conversion on open changes pixel values. The original values can be kept with the "Keep unmanaged" preference.
- Clipping happens only where the profile's gamut exceeds Rec. 2020, as ProPhoto RGB does for its most saturated colors.
- Profiles that only approximate a built-in space, such as the sRGB v4 and compact sRGB profiles, are converted rather than matched. On a test grid this changed about 3 % of 8-bit colors, by at most 2 steps.
- moxcms builds 64Ki-entry tables per transform, about 13 ms natively. Parsing therefore builds as few transforms as it can: one or two for most profiles.
- Each display transform uses a 64 KiB encode table (65 KiB on the GPU), filled the first time a space is displayed.
- Display conversion is accurate to one 8-bit step.

## Consequences

- Opened images look as their profiles intend, within the limits of an sRGB canvas.
- `DocInfo.iccProfile` reports the profile's description, kind and version, the space it matches, whether it is applied, and the space proposed for it. `set-color-space` with `convert` converts from a kept profile.
- Exports from non-sRGB documents are tagged correctly.
