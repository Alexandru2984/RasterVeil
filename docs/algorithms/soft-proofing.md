# Soft proofing and CMYK export

This page is part of item 9 of [the parity roadmap](../photoshop-parity.md).

| Part | Code |
|---|---|
| CMYK profiles, separations, proof and gamut check | `crates/engine-color/src/cmyk.rs` |
| Proof views, view transform, CMYK readout, CMYK export | `crates/engine-wasm/src/proof.rs` |
| On-screen transform (CPU and WebGPU) | `crates/engine-render/src/display.rs` (`ViewLut`), `crates/engine-gpu/src/shaders/present.wgsl` |
| CMYK TIFF | `crates/engine-codecs/src/lib.rs` (`encode_cmyk_tiff`) |
| CMYK PSD | `crates/engine-interchange/src/psd.rs` (`write_cmyk`) |
| Proof Setup, menus, Info readout, Export option | `apps/web/src/dialogs/ProofDialogs.tsx`, `apps/web/src/state/proof.ts`, `apps/web/src/storage/proof.ts` |

## The profile

No CMYK profile is built in. Press and printer profiles belong to their makers, and an invented one would give wrong separations. The user loads the profile of their press or printer in **View ▸ Proof Setup**.

- The profile must be a CMYK device profile with an XYZ or Lab connection space. Device links, abstract and named-color profiles are refused. The size and table bounds are the same as for embedded profiles.
- When a profile lacks the tables of an intent (A2B1, B2A2, …), its A2B0 and B2A0 tables serve, as the ICC specification says. moxcms does not do this itself.
- The profile bytes are kept in the browser's IndexedDB, so proofs and exports work again after a reload. They are never uploaded.
- The rendering intent (Perceptual, Relative Colorimetric or Saturation) is a preference. moxcms treats Absolute Colorimetric as Relative, with no paper white scaling, so it is not offered. Neither are Black Point Compensation and Simulate Paper Color, which moxcms 0.8 does not implement.

## Proof Colors and Gamut Warning

**View ▸ Proof Colors** (Ctrl+Y) and **View ▸ Gamut Warning** (Shift+Ctrl+Y) are per document and change only the view, like Photoshop's. Ctrl+Y is no longer an alternative Redo shortcut; Redo is Shift+Ctrl+Z.

Both use the view transform of [image-modes.md](image-modes.md#view-transform): a 33³ grid over 8-bit working-space RGB, interpolated in integer arithmetic. The CPU viewport and the WebGPU presenter apply it identically. At each grid point:

1. A Duotone document's inks are rendered first.
2. **Proof Colors**: working space → CMYK with the proof intent, then CMYK → working space, relative colorimetric. The display conversion to sRGB follows as usual.
3. **Gamut Warning**: the color goes to CMYK and back to linear Rec. 2020, both relative colorimetric. If the CIE 1976 ΔE*ab between the original and the round trip is more than 3, the point is marked. Marked pixels are shown in 50 % gray, Photoshop's default warning color.

The check is colorimetric whatever the proof intent, because perceptual intents move in-gamut colors too. Without black point compensation, shadows darker than the press's black are out of gamut and are marked.

The grid is rebuilt only when the profile, intent, working space, mode or inks change. Thumbnails show Duotone inks but never the proof.

## Readout and export

The Info panel shows the CMYK ink percentages of the color under the pointer. They use the profile and intent, from the document's working space.

**File ▸ Export As** offers Color: RGB or CMYK for TIFF and PSD once a profile is loaded:

- The composite (the export area and scale apply) is flattened over the background color, since separations have no transparency.
- Pixels described by a kept embedded profile are first converted to Rec. 2020, which holds any press gamut.
- TIFF is written with Photometric Separated, 8 or 16 bits per channel, and the CMYK profile embedded.
- PSD is mode 4, flattened, with no layers or alpha channels. It is 8-bit RLE or 16-bit raw, with the profile in resource 1039. PSD stores CMYK inverted, so 0 means full ink.
- 32-bit documents are written as 16-bit.

## Tests

The tests use a made-up profile, generated in code. It describes no real press: each colored ink absorbs 90 % of one linear sRGB channel and black absorbs 92 %. It is built twice: by `engine_color::cmyk::testing` (Rust, behind the `test-support` feature) and by `apps/web/e2e/icc.ts`.

| Test | Checks |
|---|---|
| `cmyk_profiles_separate_and_proof` (engine-color) | Paper white, black on the K channel, in-gamut colors kept within 3 %, primaries flagged, A2B0/B2A0 fallback |
| `proof_colors_gamut_warning_and_cmyk_export` (engine-wasm) | Proof and warning on rendered frames, readouts, CMYK TIFF and PSD headers, refusal without a profile |
| `view_transforms_match_the_cpu_viewport` (engine-gpu) | WebGPU and CPU frames identical at 1:1 |
| `e2e/proof.spec.ts` | Proof Setup, Ctrl+Y, Shift+Ctrl+Y, Info readout, CMYK TIFF export, the profile kept across a reload |

Independent checks, run on files exported with the made-up profile:

- Pillow 13 reads the CMYK TIFF as CMYK, with ink values as written and the profile intact. Its LittleCMS parses the profile.
- psd-tools 1.28 reads the 8 and 16-bit CMYK PSD files with the ink values written.
- LittleCMS separations (sRGB to the profile, relative colorimetric) match RasterVeil's within 5/255 on four colors: orange, a light blue gray, red and a dark gray. The two engines interpolate the profile's tables differently.

## Limitations

- CMYK, Lab and Multichannel are not editing modes. Documents stay RGB, and CMYK exists only in proofs and exports.
- CMYK JPEG and TIFF files open through the decoder's own conversion to RGB, without their embedded profile. CMYK PSD files are refused.
- There is no Black Point Compensation, Simulate Paper Color or Simulate Black Ink, and no custom gamut warning color.
