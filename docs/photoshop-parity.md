# Photoshop parity roadmap

Goal: RasterVeil should do what a working photographer or designer uses Photoshop for, without the features that rely on generative AI or learned models. Generative Fill and Expand, Neural Filters, Sky Replacement, Object Selection, Select Subject and Remove Background are out of scope. Every feature below uses classical image processing.

Last reviewed: 2026-12-20. The status columns describe the code on `main`.

## Already comparable

| Area | What exists |
|---|---|
| Documents | 8/16/32-bit RGB, tiles, layers, groups, clipping, masks, 27 blend modes, adjustment and fill layers, smart objects with smart filters, layer styles, text and shape layers, PSD/PSB and OpenRaster, ICC profiles |
| Tools | Move, transform (free, skew, distort, perspective, mesh warp, puppet warp, perspective warp), marquees, lassos, quick selection, magic wand, crop and straighten, eyedropper, spot healing, healing, patch, content-aware move, brush, pencil, color replacement, mixer brush, history brush, clone and pattern stamp, eraser, background and magic eraser, gradient, bucket (color or pattern), blur/sharpen/smudge, dodge/burn/sponge, pen, text, shapes, liquify, hand, zoom |
| Camera Raw | Camera Raw Filter (white balance, exposure, tone, texture, clarity, dehaze, vibrance, color mixer, color grading, noise reduction, sharpening, vignette), also as a smart filter; DNG import developed with the file's camera profile |
| Adjustments | Brightness/Contrast, Exposure, Gamma, Levels (with Auto), Curves, Hue/Saturation, Vibrance, Color Balance, White Balance, Channel Mixer, Black & White, Invert, Threshold, Posterize, Gradient Map, Photo Filter, Selective Color, 3D LUT, Shadows/Highlights, HDR Toning, Desaturate, Match Color, Replace Color, Equalize; Auto Tone, Auto Contrast, Auto Color |
| Filters | Gaussian, box, motion, spin, zoom, surface, bilateral and lens blur; Field, Iris and Tilt-Shift blur; median, Reduce Noise, Dust & Scratches; sharpen, unsharp mask, Smart Sharpen, high pass; noise; Clouds, Difference Clouds, Lens Flare, Lighting Effects; emboss, pixelate, edges, Canny, solarize, oil paint, halftone, dither, Wind, Tiles, Extrude, Diffuse, Glowing Edges; morphology, Custom, Offset; frequency filters; twirl, pinch, wave, ripple, shear, spherize, zigzag, polar coordinates, displace, lens correction; liquify |
| Brushes | Brush Settings (tip shape, shape dynamics, scattering, texture, dual brush, color dynamics, transfer), sampled tips, brush presets, Define Brush Preset and Define Pattern, ABR import |
| Automation | Actions panel (record, play, stop steps, dialog toggles, tool recording, sets saved to files), Batch on files, folders or open documents |
| Selection | Quick Selection, Select and Mask (edge refinement, smooth, feather, contrast, shift edge, color decontamination, output to selection, layer mask or new layer), Color Range, feather, expand, contract, border, smooth, transparency and mask as selection, alpha channels, Save/Load Selection, Quick Mask, luminosity selection |
| Engine | Multithreaded WebAssembly, WebGPU compositing and filters, deterministic results across thread counts |
| Type | Point and paragraph text with overset detection, per-range UTF-16 styling, Character and Paragraph panels, OpenType features (`liga`, `calt`, `dlig`, `swsh`, `salt`, `titl`, `ordn`, `frac`, `onum`, `tnum`, `ss01`–`ss20`), Type on a Path, Warp Text (15 styles), Create Work Path and Convert to Shape |

## Gaps, in order of work

Priority reflects daily use: P1 items are used in most editing sessions, P2 in many, P3 by specialists.

| # | Feature | Priority | Approach | Status |
|---|---|---|---|---|
| 1 | Content-Aware Fill, content-aware Spot Healing | P1 | Multiscale PatchMatch completion (Wexler 2007, Barnes 2009) | Done |
| 2 | Channels panel, alpha channels, Save/Load Selection, Quick Mask | P1 | Document-level channel store, saved in `.rvl` and PSD | Done (alpha channels; color channels load as selections only) |
| 3 | Select and Mask (refine edge, decontaminate colors), Quick Selection tool | P1 | Guided-filter matting; graph cut on brushed seeds | Done (no Refine Edge Brush, Smart Radius or brushes inside the dialog) |
| 4 | Camera Raw filter (white balance, exposure, highlights/shadows, whites/blacks, clarity, texture, dehaze, HSL, color grading, detail, vignette) and RAW/DNG import | P1 | Scene-referred pipeline in the engine; dark channel prior for dehaze; demosaicing for raw files | Done (DNG plus proprietary CR2, NEF, ARW, ORF, PEF, RW2, SRW and RAF; vendor-specific proprietary Huffman/CRX variants still need conversion to DNG; adjustments apply to the rendered 16-bit image) |
| 5 | Actions (record, play, batch) | P1 | Record engine commands; replay against any document | Done (no `.atn` import; recorded coordinates are in pixels) |
| 6 | Missing filters: Reduce Noise, Smart Sharpen, Dust & Scratches, Lens Blur, Field/Iris/Tilt-Shift blur, Render (Clouds, Lighting Effects, Lens Flare), Distort (Ripple, Shear, Spherize, ZigZag), Stylize (Wind, Tiles, Extrude, Diffuse, Glowing Edges), Custom kernel, Offset | P1–P2 | Classical filters | Done (Blur Gallery filters run one at a time; Lighting Effects has one light) |
| 7 | Auto Tone/Contrast/Color, Equalize, Desaturate, Match Color, Replace Color, HDR Toning | P2 | Histogram statistics, Reinhard color transfer | Done (no Localized Color Clusters in Replace Color; HDR Toning works on a layer, without Smooth Edges or presets) |
| 8 | Brush engine: dual brush, texture, color dynamics, transfer, sampled tips, presets, ABR import; Pencil, Mixer Brush, History Brush, Pattern Stamp, Background and Magic Eraser, Color Replacement | P2 | Extensions of the existing dab engine | Done (ABR textures not imported; no Noise, Wet Edges or Height texture modes; Mixer Brush reloaded each stroke; no Find Edges in the Background Eraser; no tool presets) |
| 9 | Image modes: Grayscale, Lab, CMYK with soft-proofing, Indexed, Duotone; Apply Image, Calculations, Trim | P2 | moxcms transforms; channel math | Done (including native Lab Color and CMYK Color editing modes, soft proofing, readouts and layered PSD export; no Black Point Compensation) |
| 10 | Paths panel, vector masks, Align/Distribute, layer comps, artboards | P2 | Document model extensions | Done (layer comps are not written to PSD; artboards live on a finite canvas that grows to hold them) |
| 11 | Type: paragraph text, text on a path, warp text, Character/Paragraph panels, OpenType features | P2 | Extensions of `engine-text` | Done (including editable PSD `TySh` import/export; no vertical type, optical kerning or hyphenation) |
| 12 | Puppet Warp, Perspective Warp, Content-Aware Scale, Content-Aware Move | P2–P3 | Mesh deformation (ARAP); seam carving; patch synthesis | Done (raster layers only; Content-Aware Scale via live-preview dialog, 4 MP cap; Content-Aware Move without transform-on-drop) |
| 13 | Swatches, gradient, pattern and style presets; ASE, GRD, PAT and ASL import; custom shortcuts and workspaces | P2 | Preferences storage | Done (presets/shortcuts/workspaces stored locally in browser; ASL maps effects supported by RasterVeil; tool-key group overrides stay fixed) |
| 14 | Photomerge (panorama), focus stacking, HDR merge, Auto-Align and Auto-Blend Layers | P3 | Feature matching with RANSAC homographies; multiband blending | Done (up to 24 layers / 24 MP canvas; outputs non-destructive merged layer while keeping hidden source layers; no interactive ghost-brush editor) |
| 15 | Frame animation and video timeline | P3 | Frame-state snapshots in `Document` and animated GIF89a export | Done (frame animation timeline, tweening, Make Frames From Layers, `.rvl` 1.4 persistence and animated GIF export; no video tracks or audio) |

## Done

### Content-Aware Fill

- Edit ▸ Content-Aware Fill…, and Content-Aware in the Edit ▸ Fill dialog.
  - Sample around the selection or the entire image, or the composite of all layers.
  - Output to the current layer or a new one; Try another fill draws a different valid result.
  - Soft selection edges blend with the original.
- Spot Healing Brush: Content-Aware type (the default) and Proximity Match.
- Engine: `crates/engine-tools/src/content_aware.rs`. It builds an image pyramid and refines a patch nearest-neighbour field coarse to fine with PatchMatch. It then votes on similarity-weighted patches, and copies the best patch centres in a last pass so fine texture (grass, noise) stays sharp.
- Results are identical with any number of threads.
- Limit: 8 MP for the selection and its sampling area together. The sampling band shrinks to fit.

### Camera Raw Filter, DNG and Proprietary Camera RAW Import

- Filter ▸ Camera Raw Filter… (Shift+Ctrl+A) on pixel layers, and as a smart filter on smart objects. Panels: Basic, Detail, Color Mixer, Color Grading, Effects.
- Opening a DNG or proprietary camera RAW (CR2, NEF, ARW, ORF, PEF, RW2, SRW, RAF) develops the sensor data into 16-bit Adobe RGB and opens Camera Raw over it.
- Engine: `crates/engine-filters/src/camera_raw.rs`, `crates/engine-codecs/src/dng/` and `crates/engine-codecs/src/raw.rs`. The algorithms, supported compressions, differences from Adobe Camera Raw and verification are in [algorithms/camera-raw.md](algorithms/camera-raw.md).
- Limits:
  - Vendor-specific proprietary Huffman variants (e.g. Nikon NEF compression 34713, Canon CR3 CRX) need conversion to DNG.
  - Without a ProfileToneCurve in the file, the default rendering is scene-referred rather than Adobe's unpublished default curve.
  - Adjustments apply to the rendered image, so clipped highlights cannot be recovered.

### Actions and Batch

- Window ▸ Actions (Alt+F9). Record, Play, Stop, new sets and actions, steps that can be turned off, Insert Stop, dialog toggles for filter and adjustment steps, and Allow Tool Recording for brush strokes, Quick Selection and Liquify.
- Recording works in any document; playback resolves layers and channels in the target document. They resolve to the active or selected layers, to layers made by earlier steps, or by name.
- File ▸ Automate ▸ Batch…:
  - source: files, a folder or the open documents;
  - destination: a ZIP download, a folder (Chromium-based browsers) or none;
  - output: JPEG, PNG, WebP, TIFF or PSD;
  - errors: stop at the first one, or log them and go on.
- Sets are saved and loaded as JSON files. Three default actions ship with the editor.
- Design and limits: [architecture/actions.md](architecture/actions.md).
  - Photoshop `.atn` files cannot be imported.
  - Coordinates are recorded in pixels.
  - Opening, saving and exporting are not steps; Batch writes the output.
  - Actions live in the browser's storage, not in cloud projects.

### Filters

- Blur: Lens Blur (aperture shape, specular highlights, depth from transparency, a layer mask or an alpha channel, noise). Blur Gallery: Field Blur with pins placed on the canvas, Iris Blur and Tilt-Shift, with light bokeh and noise.
- Noise: Reduce Noise and Dust & Scratches. Sharpen: Smart Sharpen (Gaussian, lens or motion blur removal, noise reduction, shadow and highlight fades).
- Render: Clouds, Difference Clouds, Lens Flare (four lens types) and Lighting Effects (spot, point or infinite light, texture channel).
- Distort: Ripple, Shear, Spherize and ZigZag. Stylize: Wind, Tiles, Extrude, Diffuse and Glowing Edges. Other: Custom (5×5) and Offset.
- Algorithms, differences from Photoshop and tests: [algorithms/filters.md](algorithms/filters.md).

### Brush engine

- Window ▸ Brush Settings (F5): Brush Tip Shape (round or sampled tip, flips), Shape Dynamics, Scattering, Texture, Dual Brush, Color Dynamics and Transfer, each section switched on or off. Window ▸ Brushes: presets, Import Brushes… for ABR files (versions 1, 2, 6, 7 and 10).
- Edit ▸ Define Brush Preset… and Define Pattern…; patterns in Edit ▸ Fill, the Paint Bucket, the Pattern Stamp and brush textures.
- Tools: Pencil (with Auto Erase), Color Replacement, Mixer Brush, History Brush (source set in the History panel), Pattern Stamp, Background Eraser and Magic Eraser.
- Tips and patterns stay in the browser on this device (IndexedDB); the engine registers them when a command needs them.
- Algorithms, differences from Photoshop and tests: [algorithms/brushes.md](algorithms/brushes.md).

### Automatic and statistics-based adjustments

- Image ▸ Auto Tone, Auto Contrast and Auto Color, and the Auto button of Levels (per-channel, monochromatic or dark-and-light-color end points, optional neutral midtone snap).
- Image ▸ Adjustments ▸ Equalize (with the selection-only or whole-image choice), Desaturate, Match Color (Reinhard color transfer from any open document or layer, with luminance, intensity, fade and neutralize), Replace Color (colors sampled on the canvas) and HDR Toning (Local Adaptation, Equalize Histogram, Exposure and Gamma, Highlight Compression).
- Select ▸ Color Range now receives its color and fuzziness in the units the engine expects; before, any color other than black failed.
- Algorithms, differences from Photoshop and tests: [algorithms/tonal.md](algorithms/tonal.md).

### Paths and vector masks

- Window ▸ Paths: saved paths and the work path, with Fill Path, Stroke Path (any painting or retouching tool, optional simulated pressure), Make Selection, Make Work Path (from the selection, with a tolerance), Save, Duplicate, reorder and Delete.
- The Pen gains a Path mode with path operations (Combine, Subtract, Intersect, Exclude) and Auto Add/Delete. Path Selection and Direct Selection (A) move subpaths, anchors and handles.
- Layer ▸ Vector Mask (Reveal All, Hide All, Current Path, Delete, Disable) and Layer ▸ Rasterize Vector Mask. Properties sets density, feather, invert and link. A vector mask works together with a layer mask.
- Paths and vector masks are kept in projects and PSD files, and recorded actions refer to paths by name.
- Algorithms, differences from Photoshop and tests: [algorithms/paths.md](algorithms/paths.md).

### Align, Distribute, layer comps and artboards

- Layer ▸ Align and Distribute, also in the Move tool's options bar. Layers are aligned to one another, to the selection or to the canvas, by the exact bounds of their pixels. Distribution spaces edges, centers or gaps.
- Window ▸ Layer Comps records visibility, position and appearance. It offers apply, previous and next, update, duplicate, reorder, options with a comment, and a warning for deleted layers.
- Artboards: Layer ▸ New ▸ Artboard…, Artboard from Layers…, Convert Group to Artboard and back, and the Artboard tool (Shift+V). Artboards clip their content over a background, on the CPU and WebGPU alike. The canvas grows to hold them. File ▸ Export ▸ Artboards to Files… writes one image per artboard.
- Projects keep comps and artboards. PSD files keep artboards; comps are not written to PSD.
- Algorithms, differences from Photoshop and tests: [algorithms/layer-organization.md](algorithms/layer-organization.md).

### Frame Animation Timeline and Animated GIF Export

- Window ▸ Timeline: collapsible bottom dock for frame-by-frame animation with live frame thumbnails, per-frame delay presets (`0.05 s`–`2.0 s`), loop playback (`Forever`, `Once`, `3 times`), transport controls (First, Previous, Play/Pause, Next), Duplicate Frame, Update Frame, Reorder, Delete, Tween (linear interpolation of layer opacity and position across `1–100` intermediate frames) and Make Frames From Layers.
- Animated GIF export: direct `Export GIF…` button in the Timeline panel and `Export all animation frames` option in `File ▸ Export As… ▸ GIF`, rendering each frame on an isolated copy-on-write snapshot into a multi-frame GIF89a with per-frame palette quantization, centisecond delays and loop extension.
- Projects (`.rvl` 1.4) save and restore the full timeline losslessly.
- Details and tests: [algorithms/timeline.md](algorithms/timeline.md).

### Image modes, soft proofing, Apply Image, Calculations and Trim

- Image ▸ Apply Image… and Calculations… (any open document, layer or merged image, channel, invert, blending, opacity, mask; Calculations into a new channel, selection or document). Image ▸ Trim… by transparency or corner colors.
- Image ▸ Mode: Grayscale, Duotone (Monotone to Quadtone, ink curves), Indexed Color (Exact, Web, Uniform, Local Adaptive and Custom palettes, forced colors, transparency, matte, diffusion dithering), RGB Color, CMYK Color (analytical process-ink gamut compression with TAC/GCR, `Cyan`/`Magenta`/`Yellow`/`Black` channels and Info readouts), Lab Color (CIE L\*a\*b\* `Lightness`/`a`/`b` channels and Info readouts) and the Color Table with `.act` files. Gray and palette files open in the matching mode, and PSD imports and exports Grayscale, Indexed Color, CMYK and Lab modes.
- View ▸ Proof Setup… (the user's own CMYK printer or press profile, kept in the browser), Proof Colors (Ctrl+Y) and Gamut Warning (Shift+Ctrl+Y), on the CPU and WebGPU views alike. The Info panel reads CMYK, and Export As writes CMYK TIFF and flattened CMYK PSD files.
- No CMYK profile is bundled, and no Adobe palettes or ink libraries: Pantone duotone presets and Photoshop's Perceptual and Selective palettes are proprietary.
- Algorithms, differences from Photoshop and tests: [algorithms/apply-image.md](algorithms/apply-image.md), [algorithms/image-modes.md](algorithms/image-modes.md), [algorithms/soft-proofing.md](algorithms/soft-proofing.md).

### Type

- Window ▸ Character and Window ▸ Paragraph, plus the Type menu: font family (bundled Roboto/Lato or local TTF/OTF/TTC), size, leading, kerning (Metrics or 0), tracking (thousandths of an em), horizontal and vertical scale, baseline shift, color, faux bold/italic, All Caps, Small Caps, Superscript, Subscript, Underline, Strikethrough, and OpenType features (`liga`/`clig`, `calt`, `dlig`, `swsh`, `salt`, `titl`, `ordn`, `frac`, `onum`, `tnum`, and stylistic sets `ss01`–`ss20`).
- Per-range styling: selecting characters inside the Type tool's editor applies Character panel edits to that range; paragraph settings (7 alignments including justification, left/right/first-line indents, space before/after) apply per paragraph.
- Paragraph text boxes: drag with the Type tool to create a box, resize on canvas with handles, convert between Point Text and Paragraph Text, and detect overset text (`+` marker on canvas and notice in Paragraph/Properties).
- Type on a Path: click an active path with the Type tool (or use Type ▸ Put Text on Active Path) to set text along a curve, with start offset, Flip across path and Release Text from Path.
- Type ▸ Warp Text…: 15 envelope styles (Arc through Twist) with horizontal/vertical orientation, bend and horizontal/vertical distortion, previewed live on the canvas.
- Type ▸ Create Work Path and Convert to Shape extract glyph outlines (including warped or path-placed text).
- Projects (`.rvl` 1.3) keep all type settings losslessly; PSD imports and exports editable Type layers via `TySh` (`EngineData` runs, paragraph formatting, point/box bounds and Warp Text) alongside their rendered preview pixels.
- Algorithms, differences from Photoshop and tests: [algorithms/type.md](algorithms/type.md).

### Puppet Warp, Perspective Warp, Content-Aware Scale and Content-Aware Move

- Edit ▸ Puppet Warp: ARAP 2D triangular mesh deformation with Rigid/Normal/Distort modes, Fewer/Normal/More mesh density, pin rotation, pin depth ordering and live preview.
- Edit ▸ Perspective Warp: Layout mode for drawing and snapping connected quad planes, Warp mode for multi-plane homography deformation and Vertical / Horizontal / Auto Level straightening.
- Edit ▸ Content-Aware Scale…: forward-energy seam carving for shrinking and enlarging, Amount blend (0–100%), Protect alpha channel and Protect Skin Tones.
- Content-Aware Move tool (J): Move and Extend modes with Structure (1–7), Color adaptation (0–10) and Sample All Layers.
- Algorithms, differences from Photoshop and tests: [algorithms/warp-and-seam-carving.md](algorithms/warp-and-seam-carving.md).

### Presets, Adobe format import, custom shortcuts and workspaces

- Window ▸ Swatches, Gradients, Patterns and Styles: curated defaults, saving/deleting user presets, click-to-apply workflows (foreground/Alt-background swatches, Gradient tool & Gradient Fill layer syncing, Pattern Stamp / Paint Bucket / Fill Layer patterns, one-click Layer Styles).
- Adobe preset file support: `.ase` (import & export, RGB/CMYK/GRAY/LAB), `.grd` (v5 descriptors and v3 binary), `.pat` (`8BPT` raw and PackBits RLE into IndexedDB), and `.asl` (`8BSL` layer styles mapped to RasterVeil's `LayerEffect` set).
- Edit ▸ Keyboard Shortcuts…: live key-capture editor for all actions, conflict detection and reassignment, per-command and global reset, synced directly with menus and key handling.
- Window ▸ Workspace: built-in layouts (Essentials, Photography, Painting, Typography, Design), saving/deleting custom panel layouts, resetting the active workspace and restoring it across reloads.
- Details and tests: [algorithms/presets-and-workspaces.md](algorithms/presets-and-workspaces.md).

### Photomerge, focus stacking, HDR merge, Auto-Align and Auto-Blend Layers

- Edit ▸ Auto-Align Layers…: multi-scale Harris corners, exposure-invariant 256-bit rBRIEF descriptors, Lowe ratio + cross-check matching, deterministic RANSAC (`Auto`, `Perspective`, `Cylindrical`, `Reposition`, `Similarity`), NCC translational fallback, maximum-inlier spanning tree pose graph and automatic canvas expansion.
- Edit ▸ Auto-Blend Layers…: Panorama mode (seam placement with color-difference relaxation, Seamless Tones and Colors gain compensation, 6-level Burt-Adelson Laplacian pyramid) and Stack Images mode (Nayar-Nakagawa Modified Laplacian focus stacking fused via Laplacian pyramid).
- File ▸ Automate ▸ Photomerge…, Focus Stack… and Merge to HDR…: run either on open document layers or directly from multiple image files stacked into a new document. Merge to HDR supports both 32-bit floating-point linear irradiance reconstruction (converting to 32-bit float for HDR Toning) and Mertens Exposure Fusion, with automatic or manual EV offsets, auto-alignment and ghost removal.
- Algorithms, differences from Photoshop and tests: [algorithms/merge-and-stacking.md](algorithms/merge-and-stacking.md).
