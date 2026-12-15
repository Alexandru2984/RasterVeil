// Filters and adjustments with their parameter schemas. Values are in the
// engine's units; `display` maps them to what the UI shows.

import type { Adjustment, AdjustmentType, BlurEffects, DocInfo, Filter, FilterType } from "@rasterveil/wasm-bridge";

export type Display = "percent" | "byte" | "plain";

export type Param =
  | { kind: "number"; path: string; label: string; min: number; max: number; step?: number; decimals?: number; unit?: string; display?: Display }
  | { kind: "bool"; path: string; label: string }
  | { kind: "select"; path: string; label: string; options: readonly (readonly [string, string])[]; numeric?: boolean }
  | { kind: "color"; path: string; label: string }
  | { kind: "seed"; path: string; label: string }
  | { kind: "heading"; label: string }
  /** A square matrix of numbers (row by row). */
  | { kind: "matrix"; path: string; label: string; size: number; min: number; max: number }
  /** Field Blur pins, added and moved on the canvas. */
  | { kind: "pins"; path: string; label: string }
  /** A tone curve (`{ points }`). */
  | { kind: "curve"; path: string; label: string }
  /** Colors sampled from the canvas (Replace Color). */
  | { kind: "colors"; path: string; label: string };

/** Current colors, for filters that render with them. */
export interface FilterColors {
  foreground: [number, number, number];
  background: [number, number, number];
}

const DEFAULT_COLORS: FilterColors = { foreground: [0, 0, 0], background: [1, 1, 1] };

export interface FilterDef {
  type: FilterType;
  label: string;
  group: string;
  params: Param[];
  /** Default value; `w`/`h` are the document size (for centers). */
  make: (w: number, h: number, colors?: FilterColors) => Filter;
  /** Whether the filter uses a center point (set by clicking the canvas). */
  centered?: boolean;
  /** The parameters for a document (e.g. listing its channels). */
  dynamic?: (info: DocInfo, value: Filter, params: Param[]) => Param[];
  /** Keeps a value consistent with the document after an edit. */
  normalize?: (value: Filter, info: DocInfo) => Filter;
}

const pct = (path: string, label: string, min = 0, max = 1): Param => ({ kind: "number", path, label, min, max, step: 0.01, display: "percent", unit: "%" });
const px = (path: string, label: string, min: number, max: number, decimals = 1): Param => ({ kind: "number", path, label, min, max, step: decimals ? 0.1 : 1, decimals, unit: "px" });
const deg = (path: string, label: string, min = -360, max = 360): Param => ({ kind: "number", path, label, min, max, step: 1, decimals: 0, unit: "°" });
const int = (path: string, label: string, min: number, max: number, unit?: string): Param => ({ kind: "number", path, label, min, max, step: 1, decimals: 0, unit });
const levels = (path: string, label: string): Param => ({ kind: "number", path, label, min: 0, max: 1, step: 1 / 255, display: "byte", unit: "levels" });
const color = (path: string, label: string): Param => ({ kind: "color", path, label });
const seed: Param = { kind: "seed", path: "seed", label: "Seed" };
const sel = (path: string, label: string, options: readonly (readonly [string, string])[]): Param => ({ kind: "select", path, label, options });

const blurEffects = (): BlurEffects => ({ light_bokeh: 0, bokeh_color: 0, light_range: [0.75, 1], noise: 0, monochromatic: false, seed: 1 });
const BLUR_EFFECT_PARAMS: Param[] = [
  { kind: "heading", label: "Bokeh" },
  pct("effects.light_bokeh", "Light bokeh"),
  pct("effects.bokeh_color", "Bokeh color"),
  levels("effects.light_range.0", "Light range from"),
  levels("effects.light_range.1", "Light range to"),
  { kind: "heading", label: "Noise" },
  pct("effects.noise", "Amount", 0, 0.5),
  { kind: "bool", path: "effects.monochromatic", label: "Monochromatic" },
  { kind: "seed", path: "effects.seed", label: "Seed" },
];
const EDGE_MODES = [
  ["wrap", "Wrap Around"],
  ["repeat", "Repeat Edge Pixels"],
  ["transparent", "Set to Transparent"],
] as const;

export const FILTERS: FilterDef[] = [
  { type: "gaussian-blur", label: "Gaussian Blur", group: "Blur", params: [px("radius", "Radius", 0.1, 250)], make: () => ({ type: "gaussian-blur", radius: 4 }) },
  { type: "box-blur", label: "Box Blur", group: "Blur", params: [px("radius", "Radius", 1, 500, 0)], make: () => ({ type: "box-blur", radius: 5 }) },
  { type: "motion-blur", label: "Motion Blur", group: "Blur", params: [deg("angle", "Angle", -180, 180), px("distance", "Distance", 1, 1000, 0)], make: () => ({ type: "motion-blur", angle: 0, distance: 20 }) },
  { type: "spin-blur", label: "Spin Blur", group: "Blur", centered: true, params: [deg("angle", "Angle", 0, 360)], make: (w, h) => ({ type: "spin-blur", center: [w / 2, h / 2], angle: 10 }) },
  { type: "zoom-blur", label: "Zoom Blur", group: "Blur", centered: true, params: [pct("amount", "Amount")], make: (w, h) => ({ type: "zoom-blur", center: [w / 2, h / 2], amount: 0.2 }) },
  { type: "surface-blur", label: "Surface Blur", group: "Blur", params: [px("radius", "Radius", 1, 30, 0), pct("threshold", "Threshold")], make: () => ({ type: "surface-blur", radius: 5, threshold: 0.1 }) },
  {
    type: "bilateral",
    label: "Bilateral Blur",
    group: "Blur",
    params: [px("radius", "Radius", 1, 30, 0), px("sigma_space", "Spatial σ", 0.5, 30), pct("sigma_range", "Range σ", 0.01, 1)],
    make: () => ({ type: "bilateral", radius: 5, sigma_space: 3, sigma_range: 0.1 }),
  },
  { type: "median", label: "Median", group: "Noise", params: [px("radius", "Radius", 1, 100, 0)], make: () => ({ type: "median", radius: 2 }) },
  {
    type: "add-noise",
    label: "Add Noise",
    group: "Noise",
    params: [
      pct("amount", "Amount", 0, 1),
      { kind: "select", path: "distribution", label: "Distribution", options: [["uniform", "Uniform"], ["gaussian", "Gaussian"]] },
      { kind: "bool", path: "monochromatic", label: "Monochromatic" },
      { kind: "seed", path: "seed", label: "Seed" },
    ],
    make: () => ({ type: "add-noise", amount: 0.1, distribution: "gaussian", monochromatic: false, seed: 1 }),
  },
  { type: "salt-pepper", label: "Salt & Pepper", group: "Noise", params: [pct("density", "Density", 0, 0.5), { kind: "seed", path: "seed", label: "Seed" }], make: () => ({ type: "salt-pepper", density: 0.02, seed: 1 }) },
  { type: "sharpen", label: "Sharpen", group: "Sharpen", params: [pct("amount", "Amount", 0, 5)], make: () => ({ type: "sharpen", amount: 0.5 }) },
  {
    type: "unsharp-mask",
    label: "Unsharp Mask",
    group: "Sharpen",
    params: [pct("amount", "Amount", 0, 5), px("radius", "Radius", 0.1, 250), { kind: "number", path: "threshold", label: "Threshold", min: 0, max: 1, step: 1 / 255, display: "byte", unit: "levels" }],
    make: () => ({ type: "unsharp-mask", amount: 1, radius: 2, threshold: 0 }),
  },
  { type: "high-pass", label: "High Pass", group: "Other", params: [px("radius", "Radius", 0.1, 500)], make: () => ({ type: "high-pass", radius: 10 }) },
  {
    type: "emboss",
    label: "Emboss",
    group: "Stylize",
    params: [deg("angle", "Angle", -180, 180), px("height", "Height", 1, 10, 0), pct("amount", "Amount", 0, 5)],
    make: () => ({ type: "emboss", angle: 135, height: 3, amount: 1 }),
  },
  { type: "edge-detect", label: "Find Edges", group: "Stylize", params: [{ kind: "select", path: "operator", label: "Operator", options: [["sobel", "Sobel"], ["prewitt", "Prewitt"], ["laplacian", "Laplacian"]] }], make: () => ({ type: "edge-detect", operator: "sobel" }) },
  { type: "canny", label: "Canny Edges", group: "Stylize", params: [px("sigma", "Smoothing σ", 0.5, 10), pct("low", "Low threshold"), pct("high", "High threshold")], make: () => ({ type: "canny", sigma: 1.4, low: 0.1, high: 0.25 }) },
  { type: "solarize", label: "Solarize", group: "Stylize", params: [], make: () => ({ type: "solarize" }) },
  { type: "oil-paint", label: "Oil Paint", group: "Stylize", params: [px("radius", "Radius", 1, 12, 0), { kind: "number", path: "levels", label: "Levels", min: 2, max: 64, step: 1 }], make: () => ({ type: "oil-paint", radius: 4, levels: 20 }) },
  { type: "pixelate", label: "Mosaic", group: "Pixelate", params: [px("size", "Cell size", 1, 1000, 0)], make: () => ({ type: "pixelate", size: 10 }) },
  { type: "color-halftone", label: "Color Halftone", group: "Pixelate", params: [px("cell", "Cell size", 2, 100)], make: () => ({ type: "color-halftone", cell: 8 }) },
  {
    type: "dither",
    label: "Dither",
    group: "Pixelate",
    params: [
      { kind: "number", path: "levels", label: "Levels per channel", min: 2, max: 64, step: 1 },
      { kind: "select", path: "method", label: "Method", options: [["floyd-steinberg", "Floyd–Steinberg"], ["ordered", "Ordered (Bayer)"]] },
    ],
    make: () => ({ type: "dither", levels: 4, method: "floyd-steinberg" }),
  },
  {
    type: "morphology",
    label: "Morphology",
    group: "Other",
    params: [
      {
        kind: "select",
        path: "op",
        label: "Operation",
        options: [
          ["erode", "Minimum (erode)"],
          ["dilate", "Maximum (dilate)"],
          ["open", "Open"],
          ["close", "Close"],
          ["gradient", "Gradient"],
        ],
      },
      px("radius", "Radius", 1, 500, 0),
    ],
    make: () => ({ type: "morphology", op: "dilate", radius: 2 }),
  },
  { type: "frequency-low-pass", label: "Low Pass (FFT)", group: "Other", params: [px("radius", "Cutoff radius", 0.1, 5000)], make: () => ({ type: "frequency-low-pass", radius: 30 }) },
  { type: "frequency-high-pass", label: "High Pass (FFT)", group: "Other", params: [px("radius", "Cutoff radius", 0.1, 5000)], make: () => ({ type: "frequency-high-pass", radius: 10 }) },
  { type: "twirl", label: "Twirl", group: "Distort", centered: true, params: [px("radius", "Radius", 1, 10000, 0), deg("angle", "Angle", -999, 999)], make: (w, h) => ({ type: "twirl", center: [w / 2, h / 2], radius: Math.min(w, h) / 2, angle: 90 }) },
  { type: "pinch", label: "Pinch", group: "Distort", centered: true, params: [px("radius", "Radius", 1, 10000, 0), pct("amount", "Amount", -1, 1)], make: (w, h) => ({ type: "pinch", center: [w / 2, h / 2], radius: Math.min(w, h) / 2, amount: 0.5 }) },
  { type: "wave", label: "Wave", group: "Distort", params: [px("amplitude", "Amplitude", 0, 500), px("wavelength", "Wavelength", 2, 2000), { kind: "bool", path: "horizontal", label: "Horizontal" }], make: () => ({ type: "wave", amplitude: 10, wavelength: 80, horizontal: true }) },
  { type: "polar-coordinates", label: "Polar Coordinates", group: "Distort", params: [], make: () => ({ type: "polar-coordinates" }) },
  {
    type: "lens-correction",
    label: "Lens Correction",
    group: "Distort",
    params: [
      { kind: "number", path: "k1", label: "Distortion k1", min: -1, max: 1, step: 0.01, decimals: 3 },
      { kind: "number", path: "k2", label: "Distortion k2", min: -1, max: 1, step: 0.01, decimals: 3 },
      { kind: "number", path: "scale", label: "Scale", min: 0.5, max: 2, step: 0.01, decimals: 2 },
    ],
    make: () => ({ type: "lens-correction", k1: -0.1, k2: 0, scale: 1 }),
  },

  // Blur
  {
    type: "lens-blur",
    label: "Lens Blur",
    group: "Blur",
    params: [
      { kind: "heading", label: "Iris" },
      px("radius", "Radius", 0, 100),
      {
        kind: "select",
        path: "blades",
        label: "Shape",
        numeric: true,
        options: [
          ["0", "Circle"],
          ["3", "Triangle (3)"],
          ["4", "Square (4)"],
          ["5", "Pentagon (5)"],
          ["6", "Hexagon (6)"],
          ["7", "Heptagon (7)"],
          ["8", "Octagon (8)"],
        ],
      },
      pct("curvature", "Blade curvature"),
      deg("rotation", "Rotation", 0, 360),
      { kind: "heading", label: "Specular highlights" },
      pct("brightness", "Brightness"),
      levels("threshold", "Threshold"),
      { kind: "heading", label: "Depth map" },
      sel("depth_source", "Source", [
        ["none", "None"],
        ["transparency", "Transparency"],
        ["layer-mask", "Layer Mask"],
        ["channel", "Alpha channel"],
      ]),
      levels("focal_distance", "Blur focal distance"),
      { kind: "bool", path: "invert", label: "Invert" },
      { kind: "heading", label: "Noise" },
      pct("noise", "Amount", 0, 0.5),
      sel("distribution", "Distribution", [
        ["uniform", "Uniform"],
        ["gaussian", "Gaussian"],
      ]),
      { kind: "bool", path: "monochromatic", label: "Monochromatic" },
      seed,
    ],
    dynamic: (info, v, params) => {
      if (v.type !== "lens-blur" || v.depth_source !== "channel") return params;
      const at = params.findIndex((p) => p.kind !== "heading" && p.path === "depth_source") + 1;
      const channel: Param = { kind: "select", path: "depth_channel", label: "Depth channel", numeric: true, options: info.channels.length ? info.channels.map((c) => [String(c.id), c.name] as const) : [["0", "(no alpha channels)"]] };
      return [...params.slice(0, at), channel, ...params.slice(at)];
    },
    // Reading depth from a channel starts with the first one.
    normalize: (v, info) => (v.type === "lens-blur" && v.depth_source === "channel" && info.channels.length && !info.channels.some((c) => c.id === v.depth_channel) ? { ...v, depth_channel: info.channels[0]!.id } : v),
    make: () => ({
      type: "lens-blur",
      radius: 15,
      blades: 6,
      curvature: 0,
      rotation: 0,
      brightness: 0,
      threshold: 1,
      depth_source: "none",
      depth_channel: 0,
      focal_distance: 0,
      invert: false,
      noise: 0,
      distribution: "uniform",
      monochromatic: false,
      seed: 1,
    }),
  },

  // Blur Gallery
  {
    type: "field-blur",
    label: "Field Blur",
    group: "Blur Gallery",
    params: [{ kind: "pins", path: "pins", label: "Pins" }, ...BLUR_EFFECT_PARAMS],
    make: (w, h) => ({ type: "field-blur", pins: [{ x: w / 2, y: h / 2, blur: 15 }], effects: blurEffects() }),
  },
  {
    type: "iris-blur",
    label: "Iris Blur",
    group: "Blur Gallery",
    centered: true,
    params: [
      px("blur", "Blur", 0, 500, 0),
      px("radius.0", "Horizontal radius", 1, 10000, 0),
      px("radius.1", "Vertical radius", 1, 10000, 0),
      deg("angle", "Rotation", -180, 180),
      pct("feather", "Transition"),
      ...BLUR_EFFECT_PARAMS,
    ],
    make: (w, h) => ({ type: "iris-blur", center: [w / 2, h / 2], radius: [Math.round(w / 4), Math.round(h / 4)], angle: 0, feather: 0.5, blur: 15, effects: blurEffects() }),
  },
  {
    type: "tilt-shift",
    label: "Tilt-Shift",
    group: "Blur Gallery",
    centered: true,
    params: [px("blur", "Blur", 0, 500, 0), deg("angle", "Rotation", -180, 180), px("focus", "Sharp band (half)", 0, 10000, 0), px("transition", "Transition", 0, 10000, 0), ...BLUR_EFFECT_PARAMS],
    make: (w, h) => ({ type: "tilt-shift", center: [w / 2, h / 2], angle: 0, focus: Math.round(h / 10), transition: Math.round(h / 5), blur: 15, effects: blurEffects() }),
  },

  // Noise and sharpening
  {
    type: "reduce-noise",
    label: "Reduce Noise",
    group: "Noise",
    params: [int("strength", "Strength", 0, 10), pct("preserve_details", "Preserve details"), pct("color_noise", "Reduce color noise"), pct("sharpen_details", "Sharpen details")],
    make: () => ({ type: "reduce-noise", strength: 6, preserve_details: 0.6, color_noise: 0.45, sharpen_details: 0.25 }),
  },
  { type: "dust-and-scratches", label: "Dust & Scratches", group: "Noise", params: [px("radius", "Radius", 1, 100, 0), levels("threshold", "Threshold")], make: () => ({ type: "dust-and-scratches", radius: 1, threshold: 0 }) },
  {
    type: "smart-sharpen",
    label: "Smart Sharpen",
    group: "Sharpen",
    params: [
      pct("amount", "Amount", 0, 5),
      px("radius", "Radius", 0.1, 64),
      pct("reduce_noise", "Reduce noise"),
      sel("remove", "Remove", [
        ["gaussian", "Gaussian Blur"],
        ["lens", "Lens Blur"],
        ["motion", "Motion Blur"],
      ]),
      deg("angle", "Motion angle", -180, 180),
      { kind: "heading", label: "Shadows" },
      pct("shadow_fade", "Fade amount"),
      pct("shadow_width", "Tonal width"),
      { kind: "heading", label: "Highlights" },
      pct("highlight_fade", "Fade amount"),
      pct("highlight_width", "Tonal width"),
    ],
    make: () => ({ type: "smart-sharpen", amount: 2, radius: 1, reduce_noise: 0.1, remove: "lens", angle: 0, shadow_fade: 0, shadow_width: 0.5, highlight_fade: 0, highlight_width: 0.5 }),
  },

  // Render
  {
    type: "clouds",
    label: "Clouds",
    group: "Render",
    params: [color("foreground", "Foreground"), color("background", "Background"), seed],
    make: (_w, _h, c = DEFAULT_COLORS) => ({ type: "clouds", foreground: c.foreground, background: c.background, seed: 1 }),
  },
  {
    type: "difference-clouds",
    label: "Difference Clouds",
    group: "Render",
    params: [color("foreground", "Foreground"), color("background", "Background"), seed],
    make: (_w, _h, c = DEFAULT_COLORS) => ({ type: "difference-clouds", foreground: c.foreground, background: c.background, seed: 1 }),
  },
  {
    type: "lens-flare",
    label: "Lens Flare",
    group: "Render",
    centered: true,
    params: [
      pct("brightness", "Brightness", 0.1, 3),
      sel("lens", "Lens type", [
        ["zoom", "50–300 mm Zoom"],
        ["prime35", "35 mm Prime"],
        ["prime105", "105 mm Prime"],
        ["movie-prime", "Movie Prime"],
      ]),
    ],
    make: (w, h) => ({ type: "lens-flare", center: [Math.round(w * 0.3), Math.round(h * 0.3)], brightness: 1, lens: "zoom" }),
  },
  {
    type: "lighting-effects",
    label: "Lighting Effects",
    group: "Render",
    centered: true,
    params: [
      sel("light", "Light", [
        ["spot", "Spot"],
        ["point", "Point"],
        ["infinite", "Infinite"],
      ]),
      color("color", "Color"),
      pct("intensity", "Intensity", 0, 2),
      deg("direction", "Direction", -180, 180),
      deg("elevation", "Elevation", 1, 90),
      px("height", "Height", 1, 10000, 0),
      deg("cone", "Spot cone", 1, 89),
      pct("hotspot", "Spot softness"),
      px("radius", "Point reach", 1, 20000, 0),
      { kind: "heading", label: "Surface" },
      pct("ambient", "Ambience"),
      pct("gloss", "Gloss"),
      pct("metallic", "Metallic"),
      sel("texture", "Texture", [
        ["none", "None"],
        ["luminosity", "Luminosity"],
        ["red", "Red"],
        ["green", "Green"],
        ["blue", "Blue"],
        ["alpha", "Transparency"],
      ]),
      int("texture_height", "Texture height", 0, 100),
    ],
    make: (w, h) => ({
      type: "lighting-effects",
      light: "spot",
      center: [w / 2, h / 2],
      direction: 135,
      elevation: 45,
      height: Math.round(Math.max(w, h) / 2),
      cone: 35,
      hotspot: 0.5,
      radius: Math.round(Math.max(w, h) / 2),
      intensity: 1,
      color: [1, 1, 1],
      ambient: 0.2,
      gloss: 0.3,
      metallic: 0,
      texture: "none",
      texture_height: 50,
    }),
  },

  // Distort
  {
    type: "ripple",
    label: "Ripple",
    group: "Distort",
    params: [
      pct("amount", "Amount", -9.99, 9.99),
      sel("size", "Size", [
        ["small", "Small"],
        ["medium", "Medium"],
        ["large", "Large"],
      ]),
    ],
    make: () => ({ type: "ripple", amount: 1, size: "medium" }),
  },
  {
    type: "shear",
    label: "Shear",
    group: "Distort",
    params: [
      pct("offsets.0", "Top", -1, 1),
      pct("offsets.1", "Upper", -1, 1),
      pct("offsets.2", "Middle", -1, 1),
      pct("offsets.3", "Lower", -1, 1),
      pct("offsets.4", "Bottom", -1, 1),
      sel("mode", "Undefined areas", EDGE_MODES.slice(0, 2)),
    ],
    make: () => ({ type: "shear", offsets: [0, 0, 0.1, 0, 0], mode: "wrap" }),
  },
  {
    type: "spherize",
    label: "Spherize",
    group: "Distort",
    params: [
      pct("amount", "Amount", -1, 1),
      sel("mode", "Mode", [
        ["normal", "Normal"],
        ["horizontal", "Horizontal only"],
        ["vertical", "Vertical only"],
      ]),
    ],
    make: () => ({ type: "spherize", amount: 1, mode: "normal" }),
  },
  {
    type: "zig-zag",
    label: "ZigZag",
    group: "Distort",
    params: [
      pct("amount", "Amount", -1, 1),
      int("ridges", "Ridges", 1, 20),
      sel("style", "Style", [
        ["pond-ripples", "Pond ripples"],
        ["out-from-center", "Out from center"],
        ["around-center", "Around center"],
      ]),
    ],
    make: () => ({ type: "zig-zag", amount: 0.1, ridges: 5, style: "pond-ripples" }),
  },

  // Stylize
  {
    type: "wind",
    label: "Wind",
    group: "Stylize",
    params: [
      sel("method", "Method", [
        ["wind", "Wind"],
        ["blast", "Blast"],
        ["stagger", "Stagger"],
      ]),
      sel("direction", "Direction", [
        ["from-right", "From the right"],
        ["from-left", "From the left"],
      ]),
      seed,
    ],
    make: () => ({ type: "wind", method: "wind", direction: "from-right", seed: 1 }),
  },
  {
    type: "tiles",
    label: "Tiles",
    group: "Stylize",
    params: [
      int("count", "Number of tiles", 1, 99),
      pct("max_offset", "Maximum offset", 0.01, 0.99),
      sel("fill", "Fill empty area with", [
        ["background", "Background color"],
        ["foreground", "Foreground color"],
        ["inverse", "Inverse image"],
        ["unaltered", "Unaltered image"],
        ["transparent", "Transparency"],
      ]),
      color("foreground", "Foreground"),
      color("background", "Background"),
      seed,
    ],
    make: (_w, _h, c = DEFAULT_COLORS) => ({ type: "tiles", count: 10, max_offset: 0.1, fill: "background", foreground: c.foreground, background: c.background, seed: 1 }),
  },
  {
    type: "extrude",
    label: "Extrude",
    group: "Stylize",
    params: [
      sel("kind", "Type", [
        ["blocks", "Blocks"],
        ["pyramids", "Pyramids"],
      ]),
      px("size", "Size", 2, 255, 0),
      px("depth", "Depth", 1, 255, 0),
      { kind: "bool", path: "random", label: "Random depth (else level-based)" },
      { kind: "bool", path: "solid_front", label: "Solid front faces" },
      { kind: "bool", path: "mask_incomplete", label: "Mask incomplete blocks" },
      seed,
    ],
    make: () => ({ type: "extrude", kind: "blocks", size: 30, depth: 30, random: true, solid_front: false, mask_incomplete: false, seed: 1 }),
  },
  {
    type: "diffuse",
    label: "Diffuse",
    group: "Stylize",
    params: [
      sel("mode", "Mode", [
        ["normal", "Normal"],
        ["darken-only", "Darken only"],
        ["lighten-only", "Lighten only"],
        ["anisotropic", "Anisotropic"],
      ]),
      seed,
    ],
    make: () => ({ type: "diffuse", mode: "normal", seed: 1 }),
  },
  { type: "glowing-edges", label: "Glowing Edges", group: "Stylize", params: [int("width", "Edge width", 1, 14), int("brightness", "Edge brightness", 0, 20), int("smoothness", "Smoothness", 1, 15)], make: () => ({ type: "glowing-edges", width: 2, brightness: 6, smoothness: 5 }) },

  // Other
  {
    type: "custom",
    label: "Custom",
    group: "Other",
    params: [{ kind: "matrix", path: "kernel", label: "Kernel", size: 5, min: -999, max: 999 }, int("scale", "Scale", 1, 9999), int("offset", "Offset", -9999, 9999)],
    make: () => ({ type: "custom", kernel: [0, 0, 0, 0, 0, 0, 0, -1, 0, 0, 0, -1, 5, -1, 0, 0, 0, -1, 0, 0, 0, 0, 0, 0, 0], scale: 1, offset: 0 }),
  },
  {
    type: "offset",
    label: "Offset",
    group: "Other",
    params: [int("horizontal", "Horizontal", -30000, 30000, "px"), int("vertical", "Vertical", -30000, 30000, "px"), sel("mode", "Undefined areas", EDGE_MODES)],
    make: (w, h) => ({ type: "offset", horizontal: Math.round(w / 2), vertical: Math.round(h / 2), mode: "wrap" }),
  },
];

export const FILTER_GROUPS = ["Blur", "Blur Gallery", "Distort", "Noise", "Pixelate", "Render", "Sharpen", "Stylize", "Other"];

export function filterDef(type: string): FilterDef | undefined {
  return FILTERS.find((f) => f.type === type) ?? ADJUSTMENT_FILTERS.find((f) => f.type === type);
}

// ------------------------------------------------------------ adjustments

export interface AdjustmentDef {
  type: AdjustmentType;
  label: string;
  params: Param[];
  make: () => Adjustment;
  /** Uses a dedicated editor component instead of generic params. */
  custom?: "levels" | "curves" | "gradient-map" | "lut";
}

const neutralLevels = { in_black: 0, in_white: 1, gamma: 1, out_black: 0, out_white: 1 };
const tone = (prefix: string): Param[] => [
  { kind: "heading", label: prefix[0]?.toUpperCase() + prefix.slice(1) },
  pct(`${prefix}.cyan_red`, "Cyan ↔ Red", -1, 1),
  pct(`${prefix}.magenta_green`, "Magenta ↔ Green", -1, 1),
  pct(`${prefix}.yellow_blue`, "Yellow ↔ Blue", -1, 1),
];
const cmyk = (range: string, label: string): Param[] => [
  { kind: "heading", label },
  pct(`${range}.0`, "Cyan", -1, 1),
  pct(`${range}.1`, "Magenta", -1, 1),
  pct(`${range}.2`, "Yellow", -1, 1),
  pct(`${range}.3`, "Black", -1, 1),
];
const zero4: [number, number, number, number] = [0, 0, 0, 0];

export const ADJUSTMENTS: AdjustmentDef[] = [
  { type: "brightness-contrast", label: "Brightness/Contrast", params: [pct("brightness", "Brightness", -1, 1), pct("contrast", "Contrast", -1, 1)], make: () => ({ type: "brightness-contrast", brightness: 0, contrast: 0 }) },
  { type: "levels", label: "Levels", params: [], custom: "levels", make: () => ({ type: "levels", master: { ...neutralLevels }, red: { ...neutralLevels }, green: { ...neutralLevels }, blue: { ...neutralLevels } }) },
  {
    type: "curves",
    label: "Curves",
    params: [],
    custom: "curves",
    make: () => {
      const c = () => ({ points: [[0, 0], [1, 1]] as [number, number][] });
      return { type: "curves", master: c(), red: c(), green: c(), blue: c() };
    },
  },
  {
    type: "exposure",
    label: "Exposure",
    params: [
      { kind: "number", path: "exposure", label: "Exposure", min: -5, max: 5, step: 0.01, decimals: 2, unit: "EV" },
      { kind: "number", path: "offset", label: "Offset", min: -0.5, max: 0.5, step: 0.001, decimals: 3 },
      { kind: "number", path: "gamma", label: "Gamma", min: 0.1, max: 9.99, step: 0.01, decimals: 2 },
    ],
    make: () => ({ type: "exposure", exposure: 0, offset: 0, gamma: 1 }),
  },
  { type: "gamma", label: "Gamma", params: [{ kind: "number", path: "gamma", label: "Gamma", min: 0.1, max: 5, step: 0.01, decimals: 2 }], make: () => ({ type: "gamma", gamma: 1 }) },
  { type: "vibrance", label: "Vibrance", params: [pct("vibrance", "Vibrance", -1, 1), pct("saturation", "Saturation", -1, 1)], make: () => ({ type: "vibrance", vibrance: 0, saturation: 0 }) },
  {
    type: "hue-saturation",
    label: "Hue/Saturation",
    params: [deg("hue", "Hue", -180, 180), pct("saturation", "Saturation", -1, 1), pct("lightness", "Lightness", -1, 1), { kind: "bool", path: "colorize", label: "Colorize" }],
    make: () => ({ type: "hue-saturation", hue: 0, saturation: 0, lightness: 0, colorize: false }),
  },
  {
    type: "color-balance",
    label: "Color Balance",
    params: [...tone("shadows"), ...tone("midtones"), ...tone("highlights"), { kind: "bool", path: "preserve_luminosity", label: "Preserve luminosity" }],
    make: () => {
      const z = () => ({ cyan_red: 0, magenta_green: 0, yellow_blue: 0 });
      return { type: "color-balance", shadows: z(), midtones: z(), highlights: z(), preserve_luminosity: true };
    },
  },
  { type: "white-balance", label: "White Balance", params: [pct("temperature", "Temperature", -1, 1), pct("tint", "Tint", -1, 1)], make: () => ({ type: "white-balance", temperature: 0, tint: 0 }) },
  {
    type: "black-white",
    label: "Black & White",
    params: [pct("weights.reds", "Reds", -2, 3), pct("weights.yellows", "Yellows", -2, 3), pct("weights.greens", "Greens", -2, 3), pct("weights.cyans", "Cyans", -2, 3), pct("weights.blues", "Blues", -2, 3), pct("weights.magentas", "Magentas", -2, 3)],
    make: () => ({ type: "black-white", weights: { reds: 0.4, yellows: 0.6, greens: 0.4, cyans: 0.6, blues: 0.2, magentas: 0.8 }, tint: null }),
  },
  {
    type: "photo-filter",
    label: "Photo Filter",
    params: [{ kind: "color", path: "color", label: "Color" }, pct("density", "Density"), { kind: "bool", path: "preserve_luminosity", label: "Preserve luminosity" }],
    make: () => ({ type: "photo-filter", color: [0.93, 0.54, 0.1], density: 0.25, preserve_luminosity: true }),
  },
  {
    type: "channel-mixer",
    label: "Channel Mixer",
    params: [
      { kind: "heading", label: "Red output" },
      pct("matrix.0.0", "Red", -2, 2),
      pct("matrix.0.1", "Green", -2, 2),
      pct("matrix.0.2", "Blue", -2, 2),
      pct("matrix.0.3", "Constant", -2, 2),
      { kind: "heading", label: "Green output" },
      pct("matrix.1.0", "Red", -2, 2),
      pct("matrix.1.1", "Green", -2, 2),
      pct("matrix.1.2", "Blue", -2, 2),
      pct("matrix.1.3", "Constant", -2, 2),
      { kind: "heading", label: "Blue output" },
      pct("matrix.2.0", "Red", -2, 2),
      pct("matrix.2.1", "Green", -2, 2),
      pct("matrix.2.2", "Blue", -2, 2),
      pct("matrix.2.3", "Constant", -2, 2),
      { kind: "bool", path: "monochrome", label: "Monochrome (uses the red output)" },
    ],
    make: () => ({
      type: "channel-mixer",
      matrix: [
        [1, 0, 0, 0],
        [0, 1, 0, 0],
        [0, 0, 1, 0],
      ],
      monochrome: false,
    }),
  },
  {
    type: "selective-color",
    label: "Selective Color",
    params: [
      ...cmyk("reds", "Reds"),
      ...cmyk("yellows", "Yellows"),
      ...cmyk("greens", "Greens"),
      ...cmyk("cyans", "Cyans"),
      ...cmyk("blues", "Blues"),
      ...cmyk("magentas", "Magentas"),
      ...cmyk("whites", "Whites"),
      ...cmyk("neutrals", "Neutrals"),
      ...cmyk("blacks", "Blacks"),
      { kind: "bool", path: "absolute", label: "Absolute" },
    ],
    make: () => ({ type: "selective-color", reds: [...zero4], yellows: [...zero4], greens: [...zero4], cyans: [...zero4], blues: [...zero4], magentas: [...zero4], whites: [...zero4], neutrals: [...zero4], blacks: [...zero4], absolute: false }),
  },
  { type: "invert", label: "Invert", params: [], make: () => ({ type: "invert" }) },
  { type: "threshold", label: "Threshold", params: [{ kind: "number", path: "level", label: "Level", min: 0, max: 1, step: 1 / 255, display: "byte" }], make: () => ({ type: "threshold", level: 0.5 }) },
  { type: "posterize", label: "Posterize", params: [{ kind: "number", path: "levels", label: "Levels", min: 2, max: 255, step: 1 }], make: () => ({ type: "posterize", levels: 4 }) },
  {
    type: "gradient-map",
    label: "Gradient Map",
    params: [{ kind: "bool", path: "reverse", label: "Reverse" }],
    custom: "gradient-map",
    make: () => ({ type: "gradient-map", gradient: { color_stops: [{ pos: 0, color: [0, 0, 0] }, { pos: 1, color: [1, 1, 1] }], opacity_stops: [{ pos: 0, opacity: 1 }, { pos: 1, opacity: 1 }] }, reverse: false }),
  },
  { type: "lut3d", label: "Color Lookup (.cube)", params: [], custom: "lut", make: () => ({ type: "lut3d", size: 2, data: [0, 0, 0, 1, 0, 0, 0, 1, 0, 1, 1, 0, 0, 0, 1, 1, 0, 1, 0, 1, 1, 1, 1, 1] }) },
];

/** Shadows/Highlights is a filter in the engine but lives with adjustments in menus. */
export const SHADOWS_HIGHLIGHTS: FilterDef = {
  type: "shadows-highlights",
  label: "Shadows/Highlights",
  group: "Adjustments",
  params: [pct("shadows", "Shadows", 0, 1), pct("highlights", "Highlights", 0, 1), px("radius", "Radius", 1, 500)],
  make: () => ({ type: "shadows-highlights", shadows: 0.35, highlights: 0, radius: 30 }),
};

const HDR_METHODS = [
  ["local-adaptation", "Local Adaptation"],
  ["equalize-histogram", "Equalize Histogram"],
  ["exposure-gamma", "Exposure and Gamma"],
  ["highlight-compression", "Highlight Compression"],
] as const;
const HDR_GAMMA: Param = { kind: "number", path: "gamma", label: "Gamma", min: 0.1, max: 2, step: 0.01, decimals: 2 };
const HDR_EXPOSURE: Param = { kind: "number", path: "exposure", label: "Exposure", min: -5, max: 5, step: 0.01, decimals: 2, unit: "EV" };

/** HDR Toning: a filter in the engine, listed with adjustments in menus. */
export const HDR_TONING: FilterDef = {
  type: "hdr-toning",
  label: "HDR Toning",
  group: "Adjustments",
  params: [
    sel("method", "Method", HDR_METHODS),
    { kind: "heading", label: "Edge Glow" },
    px("radius", "Radius", 1, 500, 0),
    { kind: "number", path: "strength", label: "Strength", min: 0.1, max: 4, step: 0.01, decimals: 2 },
    { kind: "heading", label: "Tone and Detail" },
    HDR_GAMMA,
    HDR_EXPOSURE,
    pct("detail", "Detail", -1, 3),
    { kind: "heading", label: "Advanced" },
    pct("shadow", "Shadow", -1, 1),
    pct("highlight", "Highlight", -1, 1),
    pct("vibrance", "Vibrance", -1, 1),
    pct("saturation", "Saturation", -1, 1),
    { kind: "curve", path: "curve", label: "Toning curve" },
  ],
  // Only Local Adaptation has settings besides Exposure and Gamma.
  dynamic: (_info, value, params) => {
    if (value.type !== "hdr-toning" || value.method === "local-adaptation") return params;
    return value.method === "exposure-gamma" ? [params[0] as Param, HDR_EXPOSURE, HDR_GAMMA] : [params[0] as Param];
  },
  make: () => ({
    type: "hdr-toning",
    method: "local-adaptation",
    radius: 16,
    strength: 0.52,
    gamma: 1,
    exposure: 0,
    detail: 0.3,
    shadow: 0,
    highlight: 0,
    vibrance: 0,
    saturation: 0.2,
    curve: {
      points: [
        [0, 0],
        [1, 1],
      ],
    },
  }),
};

/** Replace Color: a filter in the engine, listed with adjustments in menus. */
export const REPLACE_COLOR: FilterDef = {
  type: "replace-color",
  label: "Replace Color",
  group: "Adjustments",
  params: [
    { kind: "colors", path: "colors", label: "Selected colors" },
    { kind: "number", path: "fuzziness", label: "Fuzziness", min: 0, max: 200, step: 1 },
    { kind: "heading", label: "Replacement" },
    deg("hue", "Hue", -180, 180),
    pct("saturation", "Saturation", -1, 1),
    pct("lightness", "Lightness", -1, 1),
  ],
  make: (_w, _h, colors = DEFAULT_COLORS) => ({ type: "replace-color", colors: [colors.foreground], fuzziness: 40, hue: 0, saturation: 0, lightness: 0 }),
};

/** Filters opened from Image ▸ Adjustments. */
export const ADJUSTMENT_FILTERS: FilterDef[] = [SHADOWS_HIGHLIGHTS, HDR_TONING, REPLACE_COLOR];

export function adjustmentDef(type: string): AdjustmentDef | undefined {
  return ADJUSTMENTS.find((a) => a.type === type);
}

// ------------------------------------------------------------ path utils

export function getPath(obj: unknown, path: string): unknown {
  let cur: unknown = obj;
  for (const k of path.split(".")) {
    if (cur === null || typeof cur !== "object") return undefined;
    cur = (cur as Record<string, unknown>)[k];
  }
  return cur;
}

/** Immutable set by dotted path (numeric segments index arrays). */
export function setPath<T>(obj: T, path: string, value: unknown): T {
  const [head, ...rest] = path.split(".");
  if (head === undefined) return obj;
  const src = obj as unknown as Record<string, unknown> | unknown[];
  const copy: Record<string, unknown> | unknown[] = Array.isArray(src) ? [...src] : { ...src };
  const child = (src as Record<string, unknown>)[head];
  (copy as Record<string, unknown>)[head] = rest.length ? setPath(child, rest.join("."), value) : value;
  return copy as unknown as T;
}

/** Parses an Adobe/IRIDAS .cube 3D LUT. */
export function parseCube(text: string): { size: number; data: number[] } {
  let size = 0;
  let domainMin = [0, 0, 0];
  let domainMax = [1, 1, 1];
  const data: number[] = [];
  for (const raw of text.split(/\r?\n/)) {
    const line = raw.trim();
    if (!line || line.startsWith("#")) continue;
    const parts = line.split(/\s+/);
    const key = parts[0]?.toUpperCase();
    if (key === "LUT_3D_SIZE") size = Number(parts[1]);
    else if (key === "LUT_1D_SIZE") throw new Error("1D LUTs are not supported; use a 3D .cube file.");
    else if (key === "DOMAIN_MIN") domainMin = parts.slice(1, 4).map(Number);
    else if (key === "DOMAIN_MAX") domainMax = parts.slice(1, 4).map(Number);
    else if (key === "TITLE" || key === "LUT_3D_INPUT_RANGE") continue;
    else if (/^[-+.\d]/.test(line)) {
      const v = parts.slice(0, 3).map(Number);
      if (v.length !== 3 || v.some((x) => !Number.isFinite(x))) throw new Error(`Invalid LUT entry: “${line.slice(0, 40)}”`);
      data.push(...v);
    }
  }
  if (domainMin.some((v) => v !== 0) || domainMax.some((v) => v !== 1)) throw new Error("Only LUTs with the default 0–1 input domain are supported.");
  if (!Number.isInteger(size) || size < 2 || size > 65) throw new Error("LUT_3D_SIZE must be between 2 and 65.");
  if (data.length !== size * size * size * 3) throw new Error(`Expected ${size ** 3} entries, found ${data.length / 3}.`);
  return { size, data };
}
