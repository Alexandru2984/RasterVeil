# Filters added for Photoshop parity

These filters close item 6 of [the parity roadmap](../photoshop-parity.md). All of them are classical image processing; none uses a learned model. They run on the CPU and are multithreaded. Each one is also available as a smart filter and records into Actions. Each opens from the Filter menu with a live preview.

| Menu | Filters | Code |
|---|---|---|
| Blur | Lens Blur | `crates/engine-filters/src/bokeh.rs` |
| Blur Gallery | Field Blur, Iris Blur, Tilt-Shift | `bokeh.rs` |
| Noise | Reduce Noise, Dust & Scratches | `denoise.rs` |
| Sharpen | Smart Sharpen | `sharpen.rs` |
| Render | Clouds, Difference Clouds, Lens Flare, Lighting Effects | `render.rs` |
| Distort | Ripple, Shear, Spherize, ZigZag | `distort.rs` |
| Stylize | Wind, Tiles, Extrude, Diffuse, Glowing Edges | `stylize_extra.rs` |
| Other | Custom, Offset | `stylize_extra.rs`, `distort.rs` |

The engine applies a filter in chunks of 1024² pixels, each read with the filter's halo (the neighbourhood it needs). Local filters therefore give the same pixels whatever chunk they run in. A test checks this for every new filter: each one is applied to a whole image and to an inner chunk read with only its halo. Filters that move pixels across the region, or that depend on its frame, run as one piece (`Halo::Global`): Lens Flare, Shear, Spherize, ZigZag, Offset, Tiles and Extrude.

## Lens Blur and the Blur Gallery

Each output pixel averages the input over an aperture. The aperture is a circle, or a regular polygon with 3 to 8 blades, optionally curved towards a circle, and rotated. It is stored as one span of columns per row. With per-row prefix sums, a pixel costs one difference per kernel row instead of one read per kernel pixel.

- **Linear light.** Averaging happens in linear light (the document's transfer function), as light adds up in a lens.
- **Specular highlights.** Lens Blur's *Brightness* and *Threshold* make pixels at or above the threshold up to ten times brighter before blurring, so they become bright discs. The Blur Gallery's *Light bokeh* does the same for a brightness range, and *Bokeh color* saturates those pixels.
- **Varying radius.** Lens Blur takes the radius from a depth map: the layer's transparency, its layer mask or an alpha channel. The radius is proportional to the distance from *Blur focal distance*. The Blur Gallery computes the radius from its geometry:
  - **Field Blur:** pins interpolated by inverse squared distance, up to 32 pins, added and dragged on the canvas;
  - **Iris Blur:** an ellipse, sharp inside and blurred outside, with a *Transition* fraction where the blur ramps up;
  - **Tilt-Shift:** a sharp band through the center at any angle, then a transition.

  A varying radius blends the two nearest of a set of fixed-radius blurs √2 apart. A pixel costs two kernel evaluations, whatever its radius.
- **Large radii.** Radii above 24 px blur averages of cells of at least 2×2 pixels (radius ÷ 16, rounded up), then interpolate them back bilinearly. The cells are aligned to document coordinates, so chunks agree.
- **Noise** (Add Noise's generator, seeded by position) is added afterwards to restore grain.

**Differences from Photoshop.**

- The blur gathers around each pixel and has no occlusion model. Sharp foreground colors can bleed into a blurred background next to them.
- The Blur Gallery filters run one at a time; Photoshop combines them in one workspace.
- The Iris ellipse and the Tilt-Shift band are set with sliders. Only their centers are placed on the canvas.
- There is no Distortion option for Tilt-Shift, and the blur mask cannot be saved to a channel.
- As a smart filter, Lens Blur reads depth only from transparency.

## Reduce Noise

The image is split into luminance (`0.3 R + 0.59 G + 0.11 B`) and the three color differences from it.

- **Luminance** goes through a self-guided filter (He, Sun and Tang 2013) with radius `1 + Strength/2`. Its ε is the variance it treats as noise: `(0.08 · Strength/10)²`. *Preserve Details* lowers ε by up to 90 %, so fainter edges survive.
- **Color differences** get a Gaussian blur with σ from 0.5 to 5 px, set by *Reduce Color Noise*.
- **Sharpen Details** adds back up to twice the difference between the filtered luminance and a σ = 1 blur of it.

There is no Advanced (per-channel) mode and no *Remove JPEG Artifact*.

## Dust & Scratches

Pixels that differ from the median of their neighbourhood by more than *Threshold*, in any channel, take the median. The median comes from the existing Median filter, with a sliding histogram per row.

## Smart Sharpen

One step of Van Cittert deconvolution: `image + amount × (image − PSF ⊛ image)`. The point spread function matches *Remove*:

- a Gaussian (σ = radius);
- a lens disc (Lens Blur's aperture);
- a motion line twice the radius long, at *Angle*.

Three refinements reduce the artifacts of plain unsharp masking:

1. **Soft coring.** The difference `d` becomes `d³ / (d² + n²)`. Below the noise level `n = 0.05 × Reduce Noise` it fades out; well above it, it is kept.
2. **Overshoot limit.** The result may leave the range of its neighbourhood (radius ⌈radius⌉, at most 8 px) by only 10 % of that range. Halos stay narrow.
3. **Shadows and highlights fades.** The tone is the luminance of the blurred image. *Fade Amount* lowers sharpening over the darkest (or lightest) *Tonal Width* of the tones, with a smooth ramp.

Smart Sharpen does not iterate the deconvolution, and the shadow and highlight fades have no separate radius.

## Render

- **Clouds**: fractal Perlin noise, 8 octaves from a 256-pixel feature size down to 2 pixels, seeded. It maps from the background to the foreground color and fills the layer opaque. The noise uses document coordinates, so chunks join seamlessly. *Seed* gives another pattern.
- **Difference Clouds**: the same clouds, blended with the image in Difference mode; transparency is kept.
- **Lens Flare**: a procedural flare added to the image in linear light. Each lens type has its own components:

  | Lens | Core and glow | Rays | Ring | Ghosts |
  |---|---|---|---|---|
  | 50–300 mm Zoom | yes | 12 star rays | rainbow ring | 7 colored ghosts |
  | 35 mm Prime | wide glow | none | none | 3 ghosts |
  | 105 mm Prime | bright core | 6 rays | ring | hexagonal ghosts |
  | Movie Prime | yes | long horizontal streak | none | blue ghosts |

  The ghosts lie on the line from the flare through the center of the region. Sizes scale with the image diagonal. The center is set by clicking the image.
- **Lighting Effects**: one light (spot, point or infinite) shades the image as a surface with Phong shading in linear light. The result is ambient plus diffuse light times the image color, plus specular highlights; *Metallic* tints the highlights with the surface color.
  - A spot points at the clicked center, from *Direction* and *Elevation*, with a cone and a soft edge.
  - A point light sits *Height* pixels above the center and fades out by *Point reach*.
  - A texture channel (luminosity, red, green, blue or transparency) embosses the surface. *Texture height* scales its slopes.

  Photoshop allows several lights, light presets and a 3D preview; RasterVeil has one light.

## Distort

- **Ripple**: sinusoidal displacement in both directions, slightly irregular. The wavelength is 10, 20 or 40 px for Small, Medium or Large. The amplitude is *Amount* × wavelength / 8, at most 50 px.
- **Shear**: rows shift sideways along a Catmull-Rom curve through five points, from the top to the bottom of the region. Pixels shifted out wrap around or repeat the edge. Photoshop lets the curve have any number of points; RasterVeil has five sliders.
- **Spherize**: inside the ellipse inscribed in the region, the source position is the destination scaled by `1 − 0.9 · amount · (1 − r)²`, where `r` is the normalized radius. The scale is 1 at the edge, so the effect blends into the image. Horizontal and Vertical modes use one axis only.
- **ZigZag**: concentric ripples that fade towards the inscribed circle. The displacement is radial (*Out from center*), angular (*Around center*), or both (*Pond ripples*).
- **Offset**: whole-pixel shift of the region. The uncovered area wraps around, repeats the edge pixels, or becomes transparent.

## Stylize and Other

- **Wind**: from every edge brighter than its downwind neighbour, a streak runs downwind. Its length is random by position: up to 24 px for Wind, 48 px for Blast. Each pixel takes the strongest streak passing over it. *Stagger* shifts 16-pixel row segments by random amounts instead.
- **Tiles**: the region is cut into *Number of tiles* along its shorter side. Each tile shifts at random by up to *Maximum offset* of a tile. The gaps show the background or foreground color, the inverted image, the unaltered image, or transparency.
- **Extrude**: blocks or pyramids, one per tile, rise towards a viewer above the region's center (perspective projection). They are drawn from the lowest to the highest:
  - side faces are shaded for light from the upper left;
  - block fronts show the tile's image, or its average color with *Solid front faces*;
  - height is random, or follows the tile's brightness (level-based);
  - *Mask incomplete blocks* leaves tiles cut by the edge flat.
- **Diffuse**: each pixel takes a random neighbour's color. Darken Only and Lighten Only take it only when it is darker or lighter. Anisotropic picks the most similar of three random neighbours.
- **Glowing Edges**: the per-channel Sobel magnitude of a smoothed copy (σ = 0.3 × *Smoothness*). It is widened by a maximum filter (*Edge Width*) and scaled by *Edge Brightness*, on black.
- **Custom**: a 5×5 kernel on straight colors, divided by *Scale*, plus *Offset* levels. Alpha is kept.

## Performance

Native release build, Intel Xeon E5-2680 v4 (10 cores available). These are the times for one 1024 × 1024 chunk, read with its halo, which is what the engine processes at a time. Each figure is the median of 3 runs. The machine is a shared server (load average about 4 during the runs), so the 10-thread figures vary by about ±30 %.

| Filter and settings | 1 thread | 10 threads |
|---|---|---|
| Lens Blur, radius 15 | 344 ms | 87 ms |
| Lens Blur, radius 100 | 276 ms | 74 ms |
| Lens Blur, radius 50, depth from transparency | 527 ms | 163 ms |
| Iris Blur, blur 15 | 440 ms | 129 ms |
| Field Blur, pins of 0 and 200 px | 702 ms | 171 ms |
| Reduce Noise, strength 6 | 303 ms | 109 ms |
| Reduce Noise, strength 10 | 349 ms | 139 ms |
| Smart Sharpen, Gaussian, radius 1 | 243 ms | 81 ms |
| Smart Sharpen, lens, radius 4 | 396 ms | 66 ms |
| Dust & Scratches, radius 4 | 776 ms | 111 ms |
| Glowing Edges | 162 ms | 73 ms |
| Wind, Blast | 196 ms | 27 ms |
| Clouds | 425 ms | 63 ms |

A 24-megapixel layer is about 24 chunks. The browser build is slower than native, and previews are computed at full resolution, so on large images heavy settings take seconds per change. These figures are not browser measurements.

## Verification

- Unit tests in each module cover:
  - aperture areas and the flat-disc shape of a blurred point;
  - highlight boost, flat images staying flat, and the blur geometry;
  - Reduce Noise lowering the noise while keeping an edge;
  - Dust & Scratches removing a speck and nothing else;
  - Smart Sharpen steepening an edge within the overshoot limit, and fading in the shadows;
  - Clouds spanning the colors and repeating by seed;
  - Lens Flare and lighting placement;
  - distortions being the identity at zero, Offset's three modes, and the Shear spline;
  - Wind running downwind only, Tiles without offset keeping the image, Diffuse moving pixels by at most one, and the Custom identity kernel.
- `filter::tests::new_filters_are_chunk_invariant` checks the chunking property described above. `tests/parallel.rs` checks that results are bit-identical with 1 to 6 threads.
- `engine-tools` tests Lens Blur's depth from an alpha channel and from a layer mask through `apply_filter`.
- The end-to-end test `apps/web/e2e/filters.spec.ts` applies every new filter from the Filter menu in the browser. It also adds, removes and places Field Blur pins on the canvas, and moves a Lens Flare center by clicking.
