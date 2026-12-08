# Rendering pipeline

## Compositing (CPU reference)

`engine-render::composite` defines the compositing semantics. Every other rendering path must reproduce them.

- **Siblings** composite bottom to top onto the backdrop, using their blend mode, `opacity × fill opacity` and mask. Layer effects use the layer opacity but not the fill opacity.
- **Isolated groups** composite their children onto a transparent buffer, then blend that buffer onto the backdrop with the group's blend mode, opacity and mask.
- **Pass-through groups** composite their children directly onto the backdrop. The group's opacity and mask then interpolate between the backdrop before and after the children.
- **Clipping:**
  1. A base layer followed by `clipped` layers forms a clipping group.
  2. The base renders in isolation.
  3. The clipped layers composite onto it with source-atop semantics.
  4. The result blends onto the backdrop with the base layer's mode and opacity.
- **Adjustment layers** replace the backdrop color with the adjusted color, interpolated by `opacity × mask`. Alpha is preserved.
- **Smart objects** render their source document through the stored transform, then apply their smart filters in order.

All arithmetic is premultiplied `f32`. Blend formulas are in `engine-core::blend`.

## Composite cache

`engine-render::cache::CompositeCache` stores the visible composite as premultiplied RGBA8 tiles, plus a mip pyramid.

- Level `k` tiles cover `256·2^k` document pixels and are 2×2 box-filtered from level `k−1`.

### Invalidation

- Edits report dirty rectangles.
- Small rectangles (brush dabs) are **patched**: only the dirty pixels of the existing level-0 tiles are recomposited, so brush latency is proportional to the brush footprint and not to the layer count times the canvas size.
- Large invalidations drop tiles. They are recomposited lazily when they become visible.
- Mip levels above a changed tile are rebuilt on demand.
- The cache has a byte budget and evicts least-recently-used tiles, never those that are currently visible.

## Presentation

The viewport `<canvas>` is transferred to the engine worker with `transferControlToOffscreen`. When OffscreenCanvas is unavailable, the worker posts `ImageBitmap`s and the UI draws them.

`engine-render::viewport::render_view` produces each frame:
1. It picks the mip level that matches the zoom.
2. It samples the cache tiles that intersect the view. Sampling is nearest-neighbor at 100 % and above, and bilinear between levels below 100 %.
3. It draws a screen-space checkerboard behind the transparency.
4. It fills the area outside the canvas with the workspace color.

On the CPU path the output is written to an engine-owned framebuffer and copied into the `OffscreenCanvas` 2D context (the WebGPU path draws into the canvas' WebGPU context instead). Rendering is driven by `requestAnimationFrame` messages and coalesced: at most one frame is in flight.

The overlay (selection outline, guides, rulers, tool handles, the transform box, path editing) is drawn by the UI thread on a separate canvas and in SVG, so tool feedback never waits for the engine.

## Previews

Filter and adjustment dialogs use a *preview session*:
- On each parameter change, the worker rolls back to the before-state and applies the operation again.
- The UI coalesces parameter updates, so at most one is in flight and the newest always wins.
- **Apply** commits the session as one history step.
- **Cancel** restores the original state without leaving any history entry.

## GPU

Where the browser provides WebGPU, the viewport is composited and presented by `engine-gpu` instead. It reproduces this pipeline in compute and fragment shaders, from the same composite plan, cache layout, mip filter and sampling rules, and is tested against the CPU reference. The CPU compositor remains the source of truth and is used for exports, thumbnails, filters, layer styles and whenever WebGPU is unavailable, disabled or lost.

See [GPU rendering](gpu-rendering.md).
