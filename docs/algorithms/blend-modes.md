# Blend modes

Implementation: `crates/engine-core/src/blend.rs`.

`Cb` is the backdrop color and `Cs` the source color, as straight values in [0, 1]. `αb` and `αs` are the alphas.

The compositing equation (W3C *Compositing and Blending Level 1*), in premultiplied form:

```text
co = cs·(1 − αb) + cb·(1 − αs) + αs·αb·B(Cb, Cs)
αo = αs + αb·(1 − αs)
```

Results of `B` are clamped to [0, 1].

## Separable modes (per channel)

| Mode | B(b, s) |
|---|---|
| Normal | s |
| Dissolve | s, with per-pixel coverage chosen by stable hashed noise (see below) |
| Darken / Lighten | min(b, s) / max(b, s) |
| Multiply | b·s |
| Screen | b + s − b·s |
| Overlay | HardLight(s, b) |
| Hard light | s ≤ ½: 2bs; else Screen(b, 2s − 1) |
| Soft light | s ≤ ½: b − (1 − 2s)·b·(1 − b); else b + (2s − 1)·(D(b) − b), with D(b) = ((16b − 12)b + 4)b for b ≤ ¼, else √b (W3C) |
| Color dodge | b = 0: 0; s = 1: 1; else min(1, b/(1 − s)) |
| Color burn | b = 1: 1; s = 0: 0; else 1 − min(1, (1 − b)/s) |
| Linear burn ¹ | b + s − 1 |
| Linear dodge (add) ¹ | b + s |
| Vivid light ¹ | s ≤ ½: ColorBurn(b, 2s); else ColorDodge(b, 2(s − ½)) |
| Linear light ¹ | b + 2s − 1 |
| Pin light ¹ | s ≤ ½: min(b, 2s); else max(b, 2s − 1) |
| Hard mix ¹ | b + s ≥ 1: 1; else 0 |
| Difference | \|b − s\| |
| Exclusion | b + s − 2bs |
| Subtract ¹ | b − s |
| Divide ¹ | s = 0: (b = 0: 0; else 1); else b/s |

¹ Not defined by the W3C specification. The formulas are the commonly documented ones used by professional editors.

## Non-separable modes (whole color)

`Lum(C) = 0.3R + 0.59G + 0.11B`. `SetLum`, `SetSat` and `ClipColor` follow the W3C definitions.

| Mode | B(Cb, Cs) |
|---|---|
| Hue | SetLum(SetSat(Cs, Sat(Cb)), Lum(Cb)) |
| Saturation | SetLum(SetSat(Cb, Sat(Cs)), Lum(Cb)) |
| Color | SetLum(Cs, Lum(Cb)) |
| Luminosity | SetLum(Cb, Lum(Cs)) |
| Darker color ¹ | Lum(Cs) < Lum(Cb) ? Cs : Cb |
| Lighter color ¹ | Lum(Cs) > Lum(Cb) ? Cs : Cb |

## Dissolve

Dissolve treats the source alpha as a probability. A pixel is fully opaque when a stable hash of (document x, y, layer seed) falls below `αs`; otherwise it is transparent. The hash depends only on coordinates, so the pattern is identical regardless of tile order, zoom level or re-renders.

## Pass-through

Pass-through is valid only for groups; see `docs/architecture/rendering-pipeline.md`.

## Compatibility

The modes are tested against their formulas, including property tests (`proptest`) for range and identity invariants. Exact numerical parity with Adobe Photoshop is **not** claimed. Photoshop's soft light and its 8-bit rounding differ slightly from the W3C definitions.
