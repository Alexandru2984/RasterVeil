# Photomerge, Focus Stacking, HDR Merge, Auto-Align and Auto-Blend Layers

Item 14 of [docs/photoshop-parity.md](../photoshop-parity.md) implements classical multi-image registration and pixel fusion in `crates/engine-tools/src/align_layers.rs` and `crates/engine-tools/src/blend_layers.rs`. All operations are deterministic, parallelized across rows via `engine-core::par`, bounded in memory (24 layers / 24 MP maximum canvas), and execute as single undoable transactions.

## Auto-Align Layers (`crates/engine-tools/src/align_layers.rs`)

1. **Multi-scale feature extraction**:
   - Each participating raster layer is downscaled to at most 640 px on its longest side and analyzed across two octaves (1× and 0.5×).
   - Corner points are detected with the Noble / Harmonic mean Harris response `det(S) / (trace(S) + ε)` on a 5×5 box-filtered structure tensor, thinned via 5×5 non-maximum suppression, spatially bucketed over an 8×8 grid so matches span the entire frame, and refined to sub-pixel coordinates with a 1D quadratic fit.
   - Each keypoint carries a 256-bit rotation-steered rBRIEF descriptor (intensity-centroid orientation for rotational models, upright for pure translation) sampled on a 3×3 smoothed luminance plane. Because BRIEF compares pairwise luminance inequalities, descriptors are naturally invariant to monotonic exposure and gamma differences (such as HDR brackets and variably exposed panorama frames).
2. **Matching and deterministic RANSAC**:
   - Descriptors are matched by Hamming distance with Lowe's ratio test (`d_1 < 0.80 · d_2`, `d_1 ≤ 68`) and mutual cross-check.
   - Seeded SplitMix64 RANSAC estimates pairwise transforms for `Reposition` (1-point translation), `Similarity` (2-point similarity), `Perspective` (4-point DLT homography refined via Hartley-normalized least squares), and `Cylindrical` (cylindrical projection with focal length `0.85 · max(w, h)` followed by translational alignment).
   - `Auto` chooses `Perspective` when well-conditioned and compact, switches to `Cylindrical` for wide 3+ frame panoramas or extreme perspective stretching, and falls back to translation when needed.
   - When feature matching yields too few correspondences (e.g., heavily defocused focus-stack frames or repeating flat textures), a coarse-to-fine normalized cross-correlation (NCC) fallback estimates translation.
3. **Global pose graph and canvas expansion**:
   - Pairwise matches form a weighted graph. The highest-inlier layer (tie-breaking toward the middle frame) is chosen as reference, and Prim's maximum-inlier spanning tree composes global transforms across chains of overlapping images.
   - When `expand_canvas` is enabled, the document canvas grows to the union bounding box of all warped layers, shifting non-participating raster layers by the same origin offset so existing composition stays aligned, and inverse-warping every layer with bicubic resampling.

## Auto-Blend Layers and Photomerge (`crates/engine-tools/src/blend_layers.rs`)

All fusion paths share a 5-tap Burt-Adelson binomial (`[1, 4, 6, 4, 1] / 16`) Gaussian and Laplacian pyramid blender. Before building each layer's pyramid, nearest valid RGB colors are propagated across transparent borders via a two-pass chamfer transform so coarse pyramid bands never bleed black near image edges.

- **Seamless Tones and Colors**: Estimates per-layer, per-channel multiplicative gain factors across well-exposed overlapping pixels using damped Brown-Lowe Gauss-Seidel minimization anchored to unit geometric mean.
- **Auto-Blend (Panorama)**:
  - Computes interior distance transforms from transparent borders to form an initial Voronoi partition, then runs iterative seam relaxation preferring low color discrepancy across overlap boundaries.
  - Blends the gain-compensated frames through a 6-level Laplacian pyramid and creates a new composite raster layer on top while hiding source layers non-destructively.
- **Auto-Blend (Stack Images / Focus Stacking)**:
  - Evaluates Nayar-Nakagawa Modified Laplacian focus energy `|2I − I_left − I_right| + |2I − I_up − I_down|` on each layer's luminance, smoothed by two 5-tap binomial passes to suppress noise.
  - Selects the sharpest plane at every pixel and fuses the focus mask with a 5-level Laplacian pyramid to combine crisp in-focus detail without depth-boundary halos.
- **Photomerge (`File ▸ Automate ▸ Photomerge…`)**:
  - Runs Auto-Align and (optionally) Panorama Auto-Blend in a single undoable transaction, working either on open document layers or directly from selected image files stacked into a new document.

## Merge to HDR (`File ▸ Automate ▸ Merge to HDR…`)

- **Exposure estimation**: Linearizes sRGB pixels, picks the median-brightness frame as reference, and estimates each frame's relative exposure offset in EV from the median `log2` luminance ratio over well-exposed midtones (optional manual EV overrides are also supported).
- **Deghosting**: Optional radiance-consistency attenuation downweights pixels in non-reference frames whose exposure-normalized linear luminance diverges sharply from the middle reference frame.
- **32-Bit Linear HDR (`linear32-bit`)**: Reconstructs full dynamic range linear radiance weighted by a squared midtone hat curve (with fallback to the darkest/brightest frames where all exposures clip), converts the document to `BitDepth::F32`, and writes an unclamped 32-bit float layer ready for **Image ▸ Adjustments ▸ HDR Toning…**.
- **Exposure Fusion (`exposure-fusion`)**: Implements Mertens, Kautz & Van Reeth (2007), combining local Laplacian contrast, RGB saturation standard deviation, and Gaussian well-exposedness weights through a 6-level Laplacian pyramid directly at the document's current bit depth.

## Verification

- Engine unit tests: `crates/engine-tools/src/align_layers.rs` (translation + canvas expansion + undo; rotated & darkened perspective alignment) and `crates/engine-tools/src/blend_layers.rs` (panorama exposure harmonization + seam smoothness; two-plane focus stacking sharpness; 32-bit linear HDR dynamic range + undo; Mertens exposure fusion; single-step Photomerge).
- WASM host tests: `crates/engine-wasm/src/lib.rs` (`align_blend_photomerge_and_hdr_commands`).
- End-to-end tests: `apps/web/e2e/merge.spec.ts` (Photomerge from PNG files, Auto-Align, Auto-Blend, Focus Stack, Merge to HDR 32-bit and Exposure Fusion).
