# Brush engine

This closes item 8 of [the parity roadmap](../photoshop-parity.md). It covers the Brush Settings sections, sampled tips, presets and ABR import, and the brush tools built on the engine.

| Part | Code |
|---|---|
| Dab placement, dynamics, accumulation, tools | `crates/engine-tools/src/brush/mod.rs` |
| Sampled tips and tip coverage | `crates/engine-tools/src/brush/tip.rs` |
| Texture and dual brush | `crates/engine-tools/src/brush/texture.rs` |
| Color dynamics | `crates/engine-tools/src/brush/color.rs` |
| Mixer Brush, Background Eraser, Color Replacement | `crates/engine-tools/src/brush/smart.rs` |
| Magic Eraser | `crates/engine-tools/src/fill.rs` (`magic_erase`) |
| History Brush source states | `crates/engine-document/src/document.rs` (`layer_at_state`) |
| ABR and Action Descriptor reading | `crates/engine-interchange/src/{abr,descriptor}.rs` |
| Tip and pattern registry | `crates/engine-wasm/src/host.rs` |
| Brush Settings and Brushes panels | `apps/web/src/panels/BrushPanels.tsx`, `apps/web/src/state/brushes.ts` |
| Tip and pattern storage | `apps/web/src/storage/assets.ts` |

## Strokes

A stroke is one history state. Input points pass through the lazy smoothing filter. Dabs are then placed along the path every `spacing × diameter` pixels.

- **Accumulating tools** (Brush, Pencil, Eraser, Clone Stamp, Pattern Stamp, History Brush, Healing, Spot Healing) keep a per-stroke coverage buffer. Each dab is composited over it. The layer is recomputed from its state before the stroke and the coverage times the opacity, so a stroke never paints past its opacity.
- **Build-up tools** (Blur, Sharpen, Smudge, Dodge, Burn, Sponge, Mixer Brush, Background Eraser, Color Replacement) change the pixels dab by dab.

The random numbers come from a generator seeded per stroke. A stroke recorded in an action replays identically. Dynamics added in this release draw their numbers after the older ones, so strokes recorded before give the same pixels.

## Brush Tip Shape

- **Computed round tip**: diameter, hardness, angle, roundness and spacing. Coverage is full inside `hardness × radius` and falls off with a smoothstep to the edge, which is anti-aliased over one pixel.
- **Sampled tip**: an 8-bit coverage image of up to 5000 × 5000 pixels. Half-size levels are built when the tip is registered. A dab reads the level nearest its scale with bilinear filtering, so small dabs of large tips do not alias.
- **Flip X and Flip Y** mirror the tip.
- The **Pencil** thresholds coverage at one half, so its edges are hard and aliased.

Angles are counterclockwise with y pointing down, as in Photoshop. A tip at 30° in an ABR file paints at the same angle here.

## Shape Dynamics, Scattering, Transfer

| Setting | Effect on each dab |
|---|---|
| Size jitter | diameter × (1 − jitter · u) |
| Size control: Pen Pressure | diameter × (min + (1 − min) · pressure), for the minimum diameter *min* |
| Size control: Fade *n* | diameter × (min + (1 − min)(1 − i/n)), for dab index *i* |
| Angle jitter | angle + (u − ½) · 360° · jitter |
| Angle control | Direction (of the path at the dab), Initial Direction (of the first segment), or Pen Tilt |
| Roundness jitter | roundness × (1 − jitter · u), never below the minimum roundness |
| Flip X/Y jitter | each dab flips with probability ½ |
| Scatter | offset across the path of (u − ½) · 2 · scatter · diameter; along it too with Both Axes |
| Count, Count jitter | dabs per spacing step: count − ⌊u · jitter · count⌋, at least one |
| Opacity, Flow jitter | × (1 − jitter · u) |
| Opacity, Flow control | Pen Pressure (× pressure) or Fade (× (1 − i/n)) |

*u* is a uniform random number in [0, 1).

Dabs under half a pixel keep half a pixel and lose opacity in proportion instead, so fading strokes taper to nothing.

## Texture

A pattern modulates the coverage. The pattern's luminance *v* is sampled with bilinear filtering at `(x, y) / scale`, with transparent pixels counted as white. It is then adjusted by brightness and contrast, and inverted if asked. With depth *d*, let m = 1 − d (1 − v).

| Mode | New coverage, from coverage *c* |
|---|---|
| Multiply | c · m |
| Subtract | c − (1 − m) |
| Darken | min(c, m) |
| Color Burn | 1 − (1 − c) / m (0 where m = 0) |

The result is clamped to [0, 1].

- **Texture Each Tip** applies the texture to each dab, with Depth Jitter per dab.
- Otherwise the texture applies once to the stroke's accumulated coverage, so overlapping dabs do not fill in the texture.

## Dual Brush

A second tip is placed along the same path at its own size, spacing, scatter and count, into its own coverage buffer. The two coverages combine per pixel with the chosen mode:

- Multiply, Darken, Overlay, Color Dodge, Color Burn, Linear Burn or Hard Mix;
- where the main brush does not paint, nothing is painted.

## Color Dynamics

For the Brush and the Pencil:

- **Foreground/Background jitter**: the color moves from the foreground toward the background by `jitter · u`. With Pen Pressure control it moves by at least `1 − pressure`.
- **Hue, Saturation, Brightness jitter**: offsets in HSV, of up to ± half the jitter for hue (as a fraction of the hue circle) and ± the jitter for the others.
- **Purity** adds to or removes from the saturation of every dab.

With **Apply Per Tip**, each dab gets its own color. Without it, one color is drawn for the whole stroke.

The per-dab colors are composited into a per-stroke color buffer alongside the coverage, so overlapping dabs of different colors blend.

## Tools

- **Pencil** paints with the aliased tip. **Auto Erase**: when the first pixel under the stroke matches the foreground (within half an 8-bit level), the stroke paints the background color instead.
- **Pattern Stamp** paints a stored pattern.
  - Aligned: the pattern is anchored to the canvas.
  - Not aligned: the pattern starts again at each stroke's first point.
- **History Brush** paints from the layer as it was in a chosen history state.
  - The source is set with the left column of the History panel. Without a source, it is the oldest state.
  - The engine finds the layer's pixels in the history entries between the current state and the source.
  - It fails if the layer did not exist then, or if the canvas size changed since.
  - The source is a history state of one document, so actions replay it as the oldest state.
- **Mixer Brush**. Each dab first **picks up** the canvas: the brush's held paint moves toward the canvas under it by *Wet*. It then deposits its reservoir color mixed with the held paint, *Mix* of it being canvas paint.
  - The reservoir takes on the picked-up color in proportion to Wet × Mix.
  - The reservoir drains with each dab, faster with a lower *Load*.
  - The brush is loaded with the foreground color and cleaned at each stroke.
- **Background Eraser** samples the color under the brush's center:
  - continuously, once at the start, or the background swatch;
  - with Limits: Contiguous (connected to the center) or Discontiguous.
  
  A pixel within the tolerance of the sample (largest channel difference) is erased. The weight is full up to ¾ of the tolerance and falls linearly to zero at it. Partly erased pixels are **decontaminated**: the sample color is removed from them with `f = (c − s·e) / (1 − e)` for erased fraction *e*, so no fringe of the old background stays. Protect Foreground Color skips pixels that match the foreground.
- **Color Replacement** uses the same sampling, limits and tolerance. It blends the foreground into the matching pixels with the Hue, Saturation, Color or Luminosity blend mode, keeping their alpha.
- **Magic Eraser** selects like the Magic Wand (tolerance in 8-bit levels, contiguous, anti-alias, all layers) within the selection, and erases the result at the given opacity. On a layer whose transparency is locked, it fills with the background color instead.

The Pattern Stamp, History Brush, Mixer Brush, Background Eraser and Color Replacement work on layer pixels only, not on masks or channels.

## Presets, tips and patterns

- **Presets** hold the tip, size, angle, roundness, hardness, spacing and every Brush Settings section. Opacity, flow and blend mode stay with the tool. Presets are listed in Window ▸ Brushes; picking one applies it to the active painting tool.
- **Edit ▸ Define Brush Preset…** turns the merged image inside the selection's bounds into a tip. The coverage is `(1 − luminance) × alpha`, so dark, opaque pixels paint. Pixels outside the selection are transparent and do not paint.
- **Edit ▸ Define Pattern…** keeps the selection's merged pixels as RGBA, up to 4096 × 4096.
- Tips and patterns are stored in the browser's IndexedDB (`rasterveil-assets`), on this device only; their names and the presets are in local storage. Nothing is uploaded.
- The engine holds a session copy, with a 256 MiB budget that evicts the least recently registered. Before a command that uses a tip or pattern runs, the editor asks the engine whether it holds it, and registers it from IndexedDB if not. Brush strokes, fills and recorded actions therefore keep working after a reload or an eviction.
- Two tips (Spatter, Chalk) and two patterns (Grain, Canvas) are generated procedurally on first use, so the Brushes panel and the Texture section are usable before anything is imported.

## ABR import

Window ▸ Brushes ▸ Import Brushes… reads Photoshop brush files.

| Version | Reading |
|---|---|
| 1 and 2 (Photoshop 4–6) | Sampled brushes, with name (v2) and spacing; 8- or 16-bit data, raw or PackBits. Computed brushes are skipped with a warning. |
| 6, 7, 10 (Photoshop 7 to current) | The `samp` section holds the tips by UUID (subversions 1 and 2). The `desc` section is an Action Descriptor listing the presets (`brushPreset`). |

From each preset, these are mapped:

- name, tip shape, flips;
- Shape Dynamics (size, angle and roundness jitter and control, minimums, flip jitter);
- Scattering (scatter, both axes, count, count jitter);
- Transfer (opacity and flow jitter and control);
- Color Dynamics;
- the Dual Brush.

Controls map to Off, Fade, Pen Pressure and Pen Tilt.

Reading is bounded:

- tips up to 5000 × 5000;
- at most 2000 tips and 512 MiB of tip data;
- descriptors nested at most 32 deep;
- counts and lengths checked against the data;
- files up to 256 MB.

A malformed file fails with an error and changes nothing.

## Differences from Photoshop

- **Textures**: textures inside ABR files are not imported; the preset is added without it and a note says so. The Height, Linear Height and Linear Burn texture modes and the Linear Height dual brush mode are not implemented.
- **Brush Settings**: the Noise, Wet Edges, Build-up and Protect Texture options, the Brush Pose section and the Erodible and Airbrush tips are absent. The panel has no live stroke preview.
- **Controls**: only Pen Pressure, Fade and Pen Tilt exist. Stylus wheel, rotation and the other ABR controls import as Off, with a note.
- **Mixer Brush**: it is loaded with the foreground and cleaned at every stroke; there is no Sample All Layers and no manual load or clean.
- **Background Eraser**: there is no Find Edges limit.
- **Color Replacement**: it has no anti-alias option.
- **Tool presets**: there are no tool presets (with opacity, flow and mode). Presets and patterns cannot be exported to ABR or PAT files.

## Tests

- **Rust**: `cargo test -p engine-tools brush`, `-p engine-tools fill`, `-p engine-interchange` and `-p engine-wasm --lib`. They cover:
  - every dynamic, the texture and dual modes, color dynamics, and each tool's effect;
  - accumulation limits;
  - History Brush source states, including a layer that did not exist yet;
  - Magic Eraser, with and without a transparency lock;
  - ABR v2 and v6 files built in the tests; empty, unknown-version and truncated files, and tips over the size limit;
  - tip and pattern registration, and strokes and fills that use them.
- **Web unit tests** (`apps/web/src/state/brushes.test.ts`): ABR preset mapping, tip coverage, and which Brush Settings sections reach the engine.
- **End to end** (`apps/web/e2e/brushes.spec.ts`, Chromium, Firefox and WebKit):
  - presets and sampled tips; Texture and Scattering;
  - Define Brush Preset and Define Pattern, Fill with a pattern, the Pattern Stamp;
  - ABR import;
  - Pencil, Mixer Brush, Color Replacement, Background Eraser, Magic Eraser and History Brush on real strokes.
