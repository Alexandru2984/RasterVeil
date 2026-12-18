# Presets, Adobe Format Importers, Custom Shortcuts and Workspaces

Item 13 of [docs/photoshop-parity.md](../photoshop-parity.md) adds persistent preset libraries (Swatches, Gradients, Patterns, Styles), bounded binary importers for Adobe's `.ase`, `.grd`, `.pat` and `.asl` formats, interactive keyboard shortcut customization, and switchable/savable workspaces.

## Storage model

- **Swatches, Gradients, Styles, Shortcuts and Workspaces** are persisted locally in `localStorage` under `rasterveil.presets` (`apps/web/src/state/presets.ts`).
- **Patterns** reuse the existing IndexedDB asset store (`apps/web/src/storage/assets.ts`) and `useBrushes` catalog (`apps/web/src/state/brushes.ts`), so patterns imported from `.pat` files are immediately available across the Patterns panel, Edit ▸ Fill, Paint Bucket, Pattern Stamp and Brush Texture.

## Adobe binary preset parsers (`apps/web/src/lib/adobePresets.ts`)

All binary readers enforce strict byte-size (`32 MB`), item-count (`4096`), descriptor nesting-depth (`16`) and pattern pixel-area (`2048 px` per side, `4 MP`) limits to reject malformed or truncated inputs cleanly:

- **ASE (`.ase`) — Adobe Swatch Exchange (`parseAse`, `serializeAse`)**:
  - Reads `ASEF` v1.0 chunks (`0x0001` color entries, `0xC001`/`0xC002` group markers).
  - Supports `RGB `, `GRAY`, `CMYK` (naive subtractive conversion to sRGB) and `LAB ` (CIE L\*a\*b\* D50 → XYZ → sRGB).
  - Exports the Swatches panel back to standard RGB `.ase` files (`serializeAse`).
- **GRD (`.grd`) — Photoshop Gradients (`parseGrd`)**:
  - Supports both **version 5** (`8BGR` Action Descriptor `GrdL` list with `Clrt` solid color stops and `TrnS` transparency stops) and **version 3** legacy binary gradients.
  - Maps `RGBC`, `HSBC`, `CMYC`, `Grsc`, `LbCl` stop color models and preserves stop positions (`0..4096` normalized to `0..1`) and midpoints.
- **PAT (`.pat`) — Photoshop Patterns (`parsePat`)**:
  - Reads `8BPT` v1 files with raw (mode `0`) and PackBits RLE (mode `1`) virtual memory array channel payloads.
  - Supports Grayscale (1), Indexed (2, with embedded 256-entry RGB palette), RGB (3) and CMYK (4) 8-bit and 16-bit patterns, emitting RGBA buffers registered directly into IndexedDB.
- **ASL (`.asl`) — Photoshop Layer Styles (`parseAsl`)**:
  - Reads `8BSL` v2 style descriptors (`Styl` / `Lefx`) and maps supported Photoshop effects (`DrSh`, `IrSh`, `OrGl`, `IrGl`, `FrFX`, `SoFi`, `GrFl`, `ChFX`, `ebbl`) directly onto RasterVeil's `LayerEffect` variants (`drop-shadow`, `inner-shadow`, `outer-glow`, `inner-glow`, `stroke`, `color-overlay`, `gradient-overlay`, `satin`, `bevel-emboss`).
  - Unsupported Photoshop style features (pattern overlays, contour curves, satin textures) are safely ignored.

## Panels and tool wiring (`apps/web/src/panels/PresetPanels.tsx`)

- **Swatches**: Click sets the foreground color; Alt-click sets the background color; supports adding the current foreground color, deleting swatches, resetting defaults, and `.ase` import/export.
- **Gradients**: Click selects a gradient preset for the Gradient tool (and updates the active Gradient Fill layer if one is selected); also provides a one-click New Gradient Fill Layer action, saving the current gradient, and `.grd` import.
- **Patterns**: Displays thumbnails of stored patterns (from Define Pattern or `.pat` import); click assigns the pattern to Pattern Stamp and Paint Bucket; double-click or **Fill Layer** fills the active raster layer.
- **Styles**: Renders miniature CSS previews of each preset's effects; click applies the effects to the active layer via `set-effects`; supports saving the active layer's current effects as a preset, clearing effects, and `.asl` import.

## Custom shortcuts and workspaces

- **Edit ▸ Keyboard Shortcuts…** (`apps/web/src/dialogs/MiscDialogs.tsx`, `apps/web/src/menus/actions.ts`):
  - Lists every menu/editor action (including commands without a default binding).
  - Clicking a command's shortcut pill enters capture mode (`data-shortcut-capture`), suspending global shortcuts while recording the next key combination (Escape cancels; Backspace/Delete unbinds).
  - Detects conflicts against active bindings and offers one-click reassignment, per-command reset and Reset All Defaults.
  - Menu labels and the global shortcut lookup table update live from `usePresets.shortcuts`.
- **Window ▸ Workspace** (`apps/web/src/menus/MenuBar.tsx`, `apps/web/src/state/presets.ts`):
  - Ships five built-in panel layouts: **Essentials**, **Photography**, **Painting**, **Typography** and **Design**.
  - Supports saving the current right-dock panel layout as a named custom workspace (**New Workspace…**), resetting the active workspace to its saved layout (**Reset \<name\>**), deleting custom workspaces, and automatically restoring the active workspace on reload.

## Verification

- Unit tests: `apps/web/src/lib/adobePresets.test.ts` (ASE round-trip, GRD v3, PAT 8BPT, ASL descriptor mapping, malformed file rejection).
- End-to-end tests: `apps/web/e2e/presets.spec.ts` (Swatches/Gradients/Patterns/Styles panels, synthetic `.ase`/`.grd`/`.pat`/`.asl` import, custom shortcut assignment + conflict check + execution + reset, built-in and custom workspace switching/saving/deleting).
