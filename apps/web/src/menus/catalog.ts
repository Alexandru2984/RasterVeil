// Filters and adjustments with their parameter schemas. Values are in the
// engine's units; `display` maps them to what the UI shows.

import type { Adjustment, AdjustmentType, Filter, FilterType } from "@rasterveil/wasm-bridge";

export type Display = "percent" | "byte" | "plain";

export type Param =
  | { kind: "number"; path: string; label: string; min: number; max: number; step?: number; decimals?: number; unit?: string; display?: Display }
  | { kind: "bool"; path: string; label: string }
  | { kind: "select"; path: string; label: string; options: readonly (readonly [string, string])[] }
  | { kind: "color"; path: string; label: string }
  | { kind: "seed"; path: string; label: string }
  | { kind: "heading"; label: string };

export interface FilterDef {
  type: FilterType;
  label: string;
  group: string;
  params: Param[];
  /** Default value; `w`/`h` are the document size (for centers). */
  make: (w: number, h: number) => Filter;
  /** Whether the filter uses a center point (shown as % of the canvas). */
  centered?: boolean;
}

const pct = (path: string, label: string, min = 0, max = 1): Param => ({ kind: "number", path, label, min, max, step: 0.01, display: "percent", unit: "%" });
const px = (path: string, label: string, min: number, max: number, decimals = 1): Param => ({ kind: "number", path, label, min, max, step: decimals ? 0.1 : 1, decimals, unit: "px" });
const deg = (path: string, label: string, min = -360, max = 360): Param => ({ kind: "number", path, label, min, max, step: 1, decimals: 0, unit: "°" });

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
];

export const FILTER_GROUPS = ["Blur", "Sharpen", "Noise", "Stylize", "Pixelate", "Distort", "Other"];

export function filterDef(type: string): FilterDef | undefined {
  return FILTERS.find((f) => f.type === type);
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
