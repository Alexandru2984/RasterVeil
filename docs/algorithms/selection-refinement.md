# Quick Selection and Select and Mask

Implementation: `crates/engine-selection/src/{graphcut,quick,matting}.rs` (algorithms on plain buffers) and `crates/engine-tools/src/refine.rs` (document integration, tiling, outputs).

Colors are the document's encoded RGB values in [0, 1]. Transparent pixels are flattened over white. The guide image is the active layer, or the merged image with *Sample All Layers*.

## Quick Selection

Interactive graph cut segmentation (Boykov and Jolly, ICCV 2001) with Gaussian mixture color models (as in GrabCut, Rother et al. 2004). It is solved locally around each piece of the stroke, as in *Paint Selection* (Liu, Sun and Shum, SIGGRAPH 2009).

1. The brush stamps discs along the stroke (spacing: a quarter of the diameter). Each graph cut covers a piece of the stroke at most `max(2·size, 96)` px long.
2. Region of interest: the piece's bounds, plus a margin of `clamp(1.5·size + 24, 32, 256)` px, clipped to the canvas. Regions larger than 512 × 512 samples are reduced by an integer factor (area-averaged colors). The tool's cursor then works on blocks of that size.
3. Seeds: the pixels already selected (coverage ≥ 50 %) and the pixels brushed during the drag are hard foreground. There is no hard background. Forcing the region's border to background would make a cut through an object that continues past the region cost more than a cut around the brush, and the selection would not grow.
4. Color models: five-component full-covariance mixtures, seeded by k-means++ and refined by eight k-means iterations (deterministic seeds). The foreground model comes from the brushed pixels; the background model comes from up to 6000 samples of the other pixels.
5. Energy. The data term is the difference of the models' negative log-likelihoods. The smoothness term is `γ·exp(−β‖Iₚ − I_q‖²)` with γ = 50 and β = 1/(2⟨‖Iₚ − I_q‖²⟩), on a 4-connected grid.
6. Minimum cut: the Boykov–Kolmogorov max-flow algorithm (PAMI 2004), specialized to the grid. It uses the timestamp and distance heuristics for orphan adoption. Tests compare its flow value and cut capacity with Edmonds–Karp on random grids.
7. Only foreground connected to the brush is kept. Newly selected pixels become fully selected (or deselected when subtracting); other pixels keep their value, including soft edges.
8. For the click that starts a drag, newly selected pixels may reach a side of the region that is not on the canvas edge. The margin then doubles, up to 1024 px, and the cut runs again. A click thus takes the whole region it lands in. Later pieces of the stroke keep the base margin, so dragging stays responsive.

Subtracting is the same problem on the complement of the selection. One drag is one undo step. In New mode the previous selection is dropped first (Reselect restores it), and the tool then continues in Add mode. *Auto-Enhance* runs the edge refinement below with a 2 px radius over the area the drag changed.

## Select and Mask

The steps run in Photoshop's order: edge detection, then Smooth, Feather, Contrast and Shift Edge, then output.

### Edge detection (Radius)

The band is the set of pixels within `radius` of the selection's 50 % boundary (exact Euclidean distance transforms). Outside the band the mask is kept.

1. Color sampling. For each band pixel, the mean colors F and B of the known foreground and background are computed over a window of radius `2·radius + 2` (normalized box filters). The pixel's color is projected on the segment from B to F to estimate alpha. When only one side is known nearby, or F and B are alike, the mask value is kept.
2. Regularization. The estimate is filtered with the color guided filter (He, Sun and Tang, PAMI 2013), with window radius `clamp(radius/4, 1, 8)` and ε = 10⁻³. The result follows the image's edges and keeps fractional alpha on mixed pixels.
3. Large radii. Above 16 px, the work runs on a grid reduced by `⌈radius/16⌉`. The guided filter's averaged coefficients are interpolated bilinearly and applied to the full-resolution guide (*Fast Guided Filter*, He and Sun 2015). The band weight is interpolated the same way.
4. Memory bound. The work is tiled (256 samples plus the dependency halo), so it is independent of the document size. Tiles without band pixels are skipped before the image is read.

### Global refinements

| Control | Operation |
|---|---|
| Smooth (0–100) | Gaussian blur with σ = smooth/20 px, then the transition is steepened by `max(1, 2.5σ)` around 50 % |
| Feather (px) | Gaussian blur with σ = feather/2, as Select ▸ Modify ▸ Feather |
| Contrast (%) | `v' = (v − ½)/(1 − c) + ½`; 100 % thresholds at 50 % |
| Shift Edge (%) | Positive: `v' = v/(1 − k)` (spreads soft edges outward). Negative: `v' = (v − k)/(1 − k)` (chokes them). Hard edges do not move |

### Decontaminate Colors

Foreground colors are estimated by blur fusion (Forte and Pitié, *Approximate Fast Foreground Colour Estimation*, ICIP 2021). There are two passes: radius `clamp(2·radius + 8, 16, 64)`, then 3. Each pixel that is not fully selected gets `color + amount·(F − color)`, so fringes take the color of the nearby selected pixels. This needs a new-layer output, as in Photoshop.

### Outputs

| Output | Result |
|---|---|
| Selection | The refined selection |
| Layer Mask | Replaces the active layer's mask (a background layer becomes "Layer 0"); deselects |
| New Layer | A copy of the active layer's pixels multiplied by the refined mask, above it; the source layer is hidden; deselects |
| New Layer with Layer Mask | A full copy of the pixels with the refined mask as its mask; the source layer is hidden; deselects |

The dialog previews the refined selection in the chosen view: Overlay (red at 50 % over unselected areas), On Black, On White, Black & White (the mask itself), Marching Ants. *On Layers* previews the chosen output itself. OK applies the chosen output as one undo step.
