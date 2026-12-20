// TypeScript mirror of the engine's serialized data model.
// Keep in sync with crates/engine-* serde definitions (field names are
// snake_case where the Rust structs serialize them that way).

export type LayerId = number;
export type BitDepth = "u8" | "u16" | "f32";

export interface Rgba {
  r: number;
  g: number;
  b: number;
  a: number;
}

export interface IRect {
  x: number;
  y: number;
  w: number;
  h: number;
}

export const BLEND_MODES = [
  "normal",
  "dissolve",
  "darken",
  "multiply",
  "color-burn",
  "linear-burn",
  "darker-color",
  "lighten",
  "screen",
  "color-dodge",
  "linear-dodge",
  "lighter-color",
  "overlay",
  "soft-light",
  "hard-light",
  "vivid-light",
  "linear-light",
  "pin-light",
  "hard-mix",
  "difference",
  "exclusion",
  "subtract",
  "divide",
  "hue",
  "saturation",
  "color",
  "luminosity",
] as const;
export type BlendMode = (typeof BLEND_MODES)[number];

/** Separators in blend mode menus (index after which a divider is shown). */
export const BLEND_MODE_GROUPS: readonly number[] = [1, 6, 11, 18, 22];

export interface Locks {
  transparency: boolean;
  pixels: boolean;
  position: boolean;
  all: boolean;
}

export interface ColorStop {
  pos: number;
  color: [number, number, number];
  midpoint?: number;
}

export interface OpacityStop {
  pos: number;
  opacity: number;
  midpoint?: number;
}

export interface Gradient {
  color_stops: ColorStop[];
  opacity_stops: OpacityStop[];
  interpolation?: "perceptual" | "linear";
}

export type GradientShape = "linear" | "radial" | "angle" | "reflected" | "diamond";

export interface Point {
  x: number;
  y: number;
}

export interface GradientFill {
  gradient: Gradient;
  shape: GradientShape;
  start: Point;
  end: Point;
  reverse?: boolean;
  dither?: boolean;
}

export interface LevelsChannel {
  in_black: number;
  in_white: number;
  gamma: number;
  out_black: number;
  out_white: number;
}

export interface Curve {
  points: [number, number][];
}

export interface ToneShift {
  cyan_red: number;
  magenta_green: number;
  yellow_blue: number;
}

export interface BwWeights {
  reds: number;
  yellows: number;
  greens: number;
  cyans: number;
  blues: number;
  magentas: number;
}

type Quad = [number, number, number, number];

export type Adjustment =
  | { type: "brightness-contrast"; brightness: number; contrast: number }
  | { type: "exposure"; exposure: number; offset: number; gamma: number }
  | { type: "gamma"; gamma: number }
  | { type: "levels"; master: LevelsChannel; red: LevelsChannel; green: LevelsChannel; blue: LevelsChannel }
  | { type: "curves"; master: Curve; red: Curve; green: Curve; blue: Curve }
  | { type: "hue-saturation"; hue: number; saturation: number; lightness: number; colorize: boolean }
  | { type: "vibrance"; vibrance: number; saturation: number }
  | { type: "color-balance"; shadows: ToneShift; midtones: ToneShift; highlights: ToneShift; preserve_luminosity: boolean }
  | { type: "white-balance"; temperature: number; tint: number }
  | { type: "channel-mixer"; matrix: [Quad, Quad, Quad]; monochrome: boolean }
  | { type: "black-white"; weights: BwWeights; tint: [number, number, number] | null }
  | { type: "invert" }
  | { type: "threshold"; level: number }
  | { type: "posterize"; levels: number }
  | { type: "gradient-map"; gradient: Gradient; reverse: boolean }
  | { type: "photo-filter"; color: [number, number, number]; density: number; preserve_luminosity: boolean }
  | {
      type: "selective-color";
      reds: Quad;
      yellows: Quad;
      greens: Quad;
      cyans: Quad;
      blues: Quad;
      magentas: Quad;
      whites: Quad;
      neutrals: Quad;
      blacks: Quad;
      absolute: boolean;
    }
  | { type: "lut3d"; size: number; data: number[] };

export type AdjustmentType = Adjustment["type"];

export type Filter =
  | { type: "gaussian-blur"; radius: number }
  | { type: "box-blur"; radius: number }
  | { type: "motion-blur"; angle: number; distance: number }
  | { type: "spin-blur"; center: [number, number]; angle: number }
  | { type: "zoom-blur"; center: [number, number]; amount: number }
  | { type: "surface-blur"; radius: number; threshold: number }
  | { type: "bilateral"; radius: number; sigma_space: number; sigma_range: number }
  | { type: "median"; radius: number }
  | { type: "sharpen"; amount: number }
  | { type: "unsharp-mask"; amount: number; radius: number; threshold: number }
  | { type: "high-pass"; radius: number }
  | { type: "add-noise"; amount: number; distribution: "uniform" | "gaussian"; monochromatic: boolean; seed: number }
  | { type: "salt-pepper"; density: number; seed: number }
  | { type: "emboss"; angle: number; height: number; amount: number }
  | { type: "pixelate"; size: number }
  | { type: "edge-detect"; operator: "sobel" | "prewitt" | "laplacian" }
  | { type: "canny"; sigma: number; low: number; high: number }
  | { type: "solarize" }
  | { type: "oil-paint"; radius: number; levels: number }
  | { type: "color-halftone"; cell: number }
  | { type: "dither"; levels: number; method: "ordered" | "floyd-steinberg" }
  | { type: "morphology"; op: "erode" | "dilate" | "open" | "close" | "gradient"; radius: number }
  | { type: "frequency-low-pass"; radius: number }
  | { type: "frequency-high-pass"; radius: number }
  | { type: "twirl"; center: [number, number]; radius: number; angle: number }
  | { type: "pinch"; center: [number, number]; radius: number; amount: number }
  | { type: "wave"; amplitude: number; wavelength: number; horizontal: boolean }
  | { type: "polar-coordinates" }
  | { type: "lens-correction"; k1: number; k2: number; scale: number }
  | { type: "shadows-highlights"; shadows: number; highlights: number; radius: number }
  | ({ type: "camera-raw" } & CameraRawSettings)
  | { type: "reduce-noise"; strength: number; preserve_details: number; color_noise: number; sharpen_details: number }
  | { type: "dust-and-scratches"; radius: number; threshold: number }
  | {
      type: "smart-sharpen";
      amount: number;
      radius: number;
      reduce_noise: number;
      remove: "gaussian" | "lens" | "motion";
      angle: number;
      shadow_fade: number;
      shadow_width: number;
      highlight_fade: number;
      highlight_width: number;
    }
  | {
      type: "lens-blur";
      radius: number;
      /** 0 for a circle, or 3–8. */
      blades: number;
      curvature: number;
      rotation: number;
      brightness: number;
      threshold: number;
      depth_source: "none" | "transparency" | "layer-mask" | "channel";
      depth_channel: number;
      focal_distance: number;
      invert: boolean;
      noise: number;
      distribution: "uniform" | "gaussian";
      monochromatic: boolean;
      seed: number;
    }
  | { type: "field-blur"; pins: BlurPin[]; effects: BlurEffects }
  | { type: "iris-blur"; center: [number, number]; radius: [number, number]; angle: number; feather: number; blur: number; effects: BlurEffects }
  | { type: "tilt-shift"; center: [number, number]; angle: number; focus: number; transition: number; blur: number; effects: BlurEffects }
  | { type: "clouds"; foreground: [number, number, number]; background: [number, number, number]; seed: number }
  | { type: "difference-clouds"; foreground: [number, number, number]; background: [number, number, number]; seed: number }
  | { type: "lens-flare"; center: [number, number]; brightness: number; lens: "zoom" | "prime35" | "prime105" | "movie-prime" }
  | {
      type: "lighting-effects";
      light: "point" | "spot" | "infinite";
      center: [number, number];
      direction: number;
      elevation: number;
      height: number;
      cone: number;
      hotspot: number;
      radius: number;
      intensity: number;
      color: [number, number, number];
      ambient: number;
      gloss: number;
      metallic: number;
      texture: "none" | "luminosity" | "red" | "green" | "blue" | "alpha";
      texture_height: number;
    }
  | { type: "ripple"; amount: number; size: "small" | "medium" | "large" }
  | { type: "shear"; offsets: number[]; mode: EdgeMode }
  | { type: "spherize"; amount: number; mode: "normal" | "horizontal" | "vertical" }
  | { type: "zig-zag"; amount: number; ridges: number; style: "around-center" | "out-from-center" | "pond-ripples" }
  | { type: "offset"; horizontal: number; vertical: number; mode: EdgeMode }
  | { type: "wind"; method: "wind" | "blast" | "stagger"; direction: "from-right" | "from-left"; seed: number }
  | {
      type: "tiles";
      count: number;
      max_offset: number;
      fill: "background" | "foreground" | "inverse" | "unaltered" | "transparent";
      foreground: [number, number, number];
      background: [number, number, number];
      seed: number;
    }
  | { type: "extrude"; kind: "blocks" | "pyramids"; size: number; depth: number; random: boolean; solid_front: boolean; mask_incomplete: boolean; seed: number }
  | { type: "diffuse"; mode: "normal" | "darken-only" | "lighten-only" | "anisotropic"; seed: number }
  | { type: "glowing-edges"; width: number; brightness: number; smoothness: number }
  | { type: "custom"; kernel: number[]; scale: number; offset: number }
  | {
      type: "match-color";
      source: ColorStats | null;
      use_target_selection: boolean;
      luminance: number;
      intensity: number;
      fade: number;
      neutralize: boolean;
    }
  | { type: "replace-color"; colors: [number, number, number][]; fuzziness: number; hue: number; saturation: number; lightness: number }
  | {
      type: "hdr-toning";
      method: HdrMethod;
      radius: number;
      strength: number;
      gamma: number;
      exposure: number;
      detail: number;
      shadow: number;
      highlight: number;
      vibrance: number;
      saturation: number;
      curve: Curve;
    };

export type FilterType = Filter["type"];

export type HdrMethod = "local-adaptation" | "equalize-histogram" | "exposure-gamma" | "highlight-compression";

/** Mean and standard deviation of L*, a* and b* (D65), from `color-stats`. */
export interface ColorStats {
  mean: [number, number, number];
  deviation: [number, number, number];
}

/** Auto Tone ("tone"), Auto Contrast ("contrast") or Auto Color ("color"). */
export interface AutoOptions {
  method: "tone" | "contrast" | "color";
  snap_neutral: boolean;
  /** Fractions of samples clipped to black and to white, 0–0.1. */
  clip_shadows: number;
  clip_highlights: number;
}

/** How Shear and Offset fill what moves out of the region. */
export type EdgeMode = "wrap" | "repeat" | "transparent";

/** A Field Blur pin: a document position and the blur there (px). */
export interface BlurPin {
  x: number;
  y: number;
  blur: number;
}

/** Bokeh and grain of the Blur Gallery filters (all 0–1). */
export interface BlurEffects {
  light_bokeh: number;
  bokeh_color: number;
  light_range: [number, number];
  noise: number;
  monochromatic: boolean;
  seed: number;
}

/** A Color Grading wheel: hue 0–360, saturation 0–100, luminance −100–100. */
export interface CameraRawWheel {
  hue: number;
  saturation: number;
  luminance: number;
}

/**
 * Camera Raw Filter settings. Sliders are −100–100 unless noted; the
 * defaults (all zero) leave the image unchanged. The engine supplies the
 * frame, the color space and Dehaze's atmospheric light.
 */
export interface CameraRawSettings {
  temperature: number;
  tint: number;
  /** Stops, −5–5. */
  exposure: number;
  contrast: number;
  highlights: number;
  shadows: number;
  whites: number;
  blacks: number;
  texture: number;
  clarity: number;
  dehaze: number;
  vibrance: number;
  saturation: number;
  /** [hue, saturation, luminance] for red, orange, yellow, green, aqua, blue, purple and magenta. */
  hsl: [number, number, number][];
  grading: {
    shadows: CameraRawWheel;
    midtones: CameraRawWheel;
    highlights: CameraRawWheel;
    global: CameraRawWheel;
    /** 0–100. */
    blending: number;
    balance: number;
  };
  /** Amount 0–150, radius 0.5–3 px, detail and masking 0–100. */
  sharpening: { amount: number; radius: number; detail: number; masking: number };
  /** 0–100. */
  noiseReduction: number;
  /** 0–100. */
  colorNoiseReduction: number;
  /** Amount −100–100; midpoint, feather and highlights 0–100; roundness −100–100. */
  vignette: { amount: number; midpoint: number; roundness: number; feather: number; highlights: number };
}

export type StrokePosition = "outside" | "inside" | "center";
type Rgb = [number, number, number];

export type LayerEffect =
  | { type: "drop-shadow"; enabled: boolean; color: Rgb; opacity: number; blend_mode: BlendMode; angle: number; distance: number; spread: number; size: number }
  | { type: "inner-shadow"; enabled: boolean; color: Rgb; opacity: number; blend_mode: BlendMode; angle: number; distance: number; choke: number; size: number }
  | { type: "outer-glow"; enabled: boolean; color: Rgb; opacity: number; blend_mode: BlendMode; spread: number; size: number }
  | { type: "inner-glow"; enabled: boolean; color: Rgb; opacity: number; blend_mode: BlendMode; choke: number; size: number }
  | { type: "stroke"; enabled: boolean; color: Rgb; opacity: number; blend_mode: BlendMode; size: number; position: StrokePosition }
  | { type: "color-overlay"; enabled: boolean; color: Rgb; opacity: number; blend_mode: BlendMode }
  | { type: "gradient-overlay"; enabled: boolean; gradient: Gradient; shape: GradientShape; angle: number; opacity: number; blend_mode: BlendMode; reverse: boolean }
  | {
      type: "bevel-emboss";
      enabled: boolean;
      depth: number;
      size: number;
      angle: number;
      altitude: number;
      highlight_color: Rgb;
      highlight_opacity: number;
      shadow_color: Rgb;
      shadow_opacity: number;
    }
  | { type: "satin"; enabled: boolean; color: Rgb; opacity: number; blend_mode: BlendMode; angle: number; distance: number; size: number; invert: boolean };

export type EffectType = LayerEffect["type"];

export type FillContent = { type: "solid"; color: Rgba } | ({ type: "gradient" } & GradientFill);

export type TextAlign = "left" | "center" | "right" | "justify-left" | "justify-center" | "justify-right" | "justify-all";

export type TextKerning = "metrics" | "none";
export type TextCaps = "normal" | "all" | "small";
export type TextPosition = "normal" | "superscript" | "subscript";

export interface OpenTypeFeatures {
  ligatures: boolean;
  contextual: boolean;
  discretionary: boolean;
  swash: boolean;
  stylistic: boolean;
  titling: boolean;
  ordinals: boolean;
  fractions: boolean;
  oldstyle: boolean;
  tabular: boolean;
  /** Bitmask of stylistic sets `ss01`–`ss20` (bit 0 is `ss01`). */
  stylistic_sets: number;
}

export interface TextStyle {
  font_family: string;
  font_size: number;
  color: Rgba;
  line_height: number;
  letter_spacing: number;
  align: TextAlign;
  bold: boolean;
  italic: boolean;
  baseline_shift: number;
  /** Tracking in thousandths of an em, added to `letter_spacing`. */
  tracking: number;
  horizontal_scale: number;
  vertical_scale: number;
  kerning: TextKerning;
  caps: TextCaps;
  position: TextPosition;
  underline: boolean;
  strikethrough: boolean;
  features: OpenTypeFeatures;
  indent_left: number;
  indent_right: number;
  indent_first: number;
  space_before: number;
  space_after: number;
}

export interface TextRun {
  /** UTF-16 code unit offsets into `text`, `start < end`. */
  start: number;
  end: number;
  style: TextStyle;
}

export interface TextPath {
  path: VectorPath;
  /** Start offset in pixels along the path. */
  offset: number;
  /** Runs the other way, on the other side of the path. */
  flip: boolean;
}

export const WARP_STYLES = [
  "arc",
  "arc-lower",
  "arc-upper",
  "arch",
  "bulge",
  "shell-lower",
  "shell-upper",
  "flag",
  "wave",
  "fish",
  "rise",
  "fisheye",
  "inflate",
  "squeeze",
  "twist",
] as const;

export type WarpStyle = (typeof WARP_STYLES)[number];

export interface TextWarp {
  style: WarpStyle;
  vertical: boolean;
  /** −1 to 1 (−100% to 100%). */
  bend: number;
  horizontal_distortion: number;
  vertical_distortion: number;
}

export interface TextLayout {
  /** Layout box `[x, y, w, h]` in document space. */
  bounds: [number, number, number, number];
  lines: number;
  /** Lines are hidden below the paragraph box. */
  overset: boolean;
}

export interface LayerTextInfo {
  text: string;
  style: TextStyle;
  origin: [number, number];
  boxWidth: number | null;
  boxHeight: number | null;
  runs: TextRun[];
  path: TextPath | null;
  warp: TextWarp | null;
  layout: TextLayout | null;
}

export type PathCmd =
  | { op: "move-to"; x: number; y: number }
  | { op: "line-to"; x: number; y: number }
  | { op: "quad-to"; x1: number; y1: number; x: number; y: number }
  | { op: "cubic-to"; x1: number; y1: number; x2: number; y2: number; x: number; y: number }
  | { op: "close" };

/** How a subpath combines with the area of the subpaths before it;
 *  `merge` joins the previous subpath's component (filled even-odd). */
export type PathOp = "combine" | "subtract" | "intersect" | "exclude" | "merge";

/** Subpaths (each starts with `move-to`) and their operations. */
export interface VectorPath {
  commands: PathCmd[];
  ops?: PathOp[];
}

/** A path of the Paths panel, a layer's vector mask or shape, or inline. */
export type PathRef = { doc: number } | { "vector-mask": LayerId } | { shape: LayerId } | { inline: VectorPath };

export interface PathInfo {
  id: number;
  name: string;
  /** The work path: replaced by new drawings until it is saved. */
  work: boolean;
  subpaths: number;
}

export interface LayerCompInfo {
  id: number;
  name: string;
  comment: string;
  /** What applying the comp restores. */
  visibility: boolean;
  position: boolean;
  appearance: boolean;
  /** Layers of the comp deleted since it was recorded. */
  missing: number;
}

export interface VectorMaskInfo {
  enabled: boolean;
  linked: boolean;
  density: number;
  feather: number;
  /** The area outside the path shows the layer (empty + invert = Reveal All). */
  invert: boolean;
  subpaths: number;
}

export interface StrokeStyle {
  color: Rgba;
  width: number;
  join?: "miter" | "round" | "bevel";
  cap?: "butt" | "round" | "square";
  dash?: number[];
}

export interface Affine {
  a: number;
  b: number;
  c: number;
  d: number;
  e: number;
  f: number;
}

export interface SmartFilter {
  filter: Filter;
  enabled: boolean;
  opacity: number;
  blend_mode: BlendMode;
}

export type LayerKind = "raster" | "group" | "adjustment" | "fill" | "text" | "shape" | "smart-object";

/** A top-level group's artboard: its content is clipped to `rect`, over `background` (opaque; null is transparent). */
export interface Artboard {
  rect: IRect;
  background: Rgba | null;
}

export interface LayerInfo {
  id: LayerId;
  name: string;
  kind: LayerKind;
  visible: boolean;
  opacity: number;
  fillOpacity: number;
  blendMode: BlendMode;
  locks: Locks;
  clipped: boolean;
  background: boolean;
  effects: LayerEffect[];
  effectsEnabled: boolean;
  revision: number;
  mask: { enabled: boolean; linked: boolean; density: number; feather: number } | null;
  vectorMask: VectorMaskInfo | null;
  /** Set on top-level groups that are artboards. */
  artboard: Artboard | null;
  bounds: IRect | null;
  children?: LayerId[];
  passThrough?: boolean;
  expanded?: boolean;
  adjustment?: Adjustment;
  fill?: FillContent;
  text?: LayerTextInfo;
  shape?: { path: PathCmd[]; fill: Rgba | null; fillRule: "non-zero" | "even-odd"; stroke: StrokeStyle | null };
  smart?: {
    sourceName: string;
    sourceWidth: number;
    sourceHeight: number;
    transform: Affine;
    interpolation: string;
    filters: SmartFilter[];
  };
}

export type PuppetMode = "rigid" | "normal" | "distort";
export type PuppetDensity = "fewer" | "normal" | "more";

export interface PuppetPin {
  src: [number, number];
  dst: [number, number];
  rotation?: number;
  depth?: number;
}

export type ContentAwareMoveMode = "move" | "extend";

export interface ContentAwareMoveOptions {
  mode?: ContentAwareMoveMode;
  structure?: number;
  color?: number;
  sample_all_layers?: boolean;
  seed?: number;
}

export type AlignProjection = "auto" | "perspective" | "cylindrical" | "reposition" | "similarity";

export interface AutoAlignOptions {
  projection?: AlignProjection;
  expand_canvas?: boolean;
}

export type AutoBlendMode = "panorama" | "stack";

export interface AutoBlendOptions {
  mode?: AutoBlendMode;
  seamless_tones?: boolean;
}

export interface PhotomergeOptions {
  projection?: AlignProjection;
  blend?: boolean;
  seamless_tones?: boolean;
}

export type HdrMergeMode = "linear32-bit" | "exposure-fusion";

export interface MergeHdrOptions {
  mode?: HdrMergeMode;
  auto_align?: boolean;
  ev_offsets?: number[];
  remove_ghosts?: boolean;
}

export interface MemoryStats {
  raster_tiles: number;
  mask_tiles: number;
  working_buffers: number;
  composite_cache: number;
  decoded: number;
  total: number;
  peak: number;
  budget: number;
}

/** One ink of a duotone. `curve`: `[input, output]` coverage pairs in 0–1,
 *  from input 0 to 1; input coverage is `1 − gray`. */
export interface Ink {
  name: string;
  color: [number, number, number];
  curve: [number, number][];
}

/** Image ▸ Mode. Pixels stay RGBA; the mode restricts their values. */
export type ImageMode =
  | { type: "rgb" }
  | { type: "grayscale" }
  | { type: "indexed"; palette: [number, number, number][]; transparency: boolean }
  | { type: "duotone"; inks: Ink[] }
  | { type: "lab" }
  | { type: "cmyk"; tac: number; gcr: number };

export interface TimelineFrameInfo {
  id: number;
  delayMs: number;
}

export interface TimelineInfo {
  frames: TimelineFrameInfo[];
  activeFrame: number | null;
  loopCount: number;
}

export interface DocInfo {
  id: number;
  name: string;
  width: number;
  height: number;
  depth: BitDepth;
  dpi: number;
  colorSpace: ColorSpace;
  /** Image ▸ Mode. */
  mode: ImageMode;
  hasIccProfile: boolean;
  /** The embedded color profile, when the document has one. */
  iccProfile: IccProfileInfo | null;
  sourceFormat: string | null;
  modified: boolean;
  root: LayerId[];
  layers: LayerInfo[];
  activeLayer: LayerId | null;
  selectedLayers: LayerId[];
  structureRevision: number;
  selection: { active: boolean; bounds: IRect | null; revision: number; canReselect: boolean };
  /** `states[n]` identifies the state `jump-history` n reaches (`states.length` = `labels.length` + 1). */
  history: { labels: string[]; states: number[]; cursor: number; canUndo: boolean; canRedo: boolean; bytes: number };
  guides: { horizontal: boolean; position: number }[];
  /** Alpha channels, in panel order. */
  channels: ChannelInfo[];
  channelsRevision: number;
  /** Paths of the Paths panel, in panel order. */
  paths: PathInfo[];
  pathsRevision: number;
  layerComps: LayerCompInfo[];
  layerCompsRevision: number;
  timeline: TimelineInfo;
  timelineRevision: number;
  session: "none" | "stroke" | "quick-select" | "liquify" | "preview";
  memory: MemoryStats;
  derivedWarnings: { layer: LayerId; message: string }[];
}

export interface ChannelInfo {
  id: number;
  name: string;
  /** Overlay tint of masked areas, 0–255 RGB. */
  color: [number, number, number];
  opacity: number;
}

/** Engine view state (device pixels). Mirrors `engine_render::ViewState`. */
export interface ViewState {
  center_x: number;
  center_y: number;
  zoom: number;
  rotation: number;
  width: number;
  height: number;
  checker_size?: number;
  checker_light?: [number, number, number];
  checker_dark?: [number, number, number];
  workspace?: [number, number, number];
}

export interface Histogram {
  red: number[];
  green: number[];
  blue: number[];
  luminance: number[];
  alpha: number[];
  count: number;
  level: number;
}

export interface FaceInfo {
  family: string;
  style: string;
  weight: number;
  italic: boolean;
}

export type ColorSpace = "srgb" | "display-p3" | "adobe-rgb" | "rec2020" | "linear-srgb";

/** What opening or placing an image does with an embedded profile that is not a built-in working space. */
export type ProfilePolicy = "convert" | "keep";

export interface IccProfileInfo {
  description: string;
  /** `null` when the profile cannot be read. */
  kind: "rgb" | "gray" | "cmyk" | "lab" | "other" | null;
  version: string | null;
  /** The built-in space the profile reproduces, if any. */
  matches: ColorSpace | null;
  /** False for a profile kept without being applied: the pixels are then shown and edited as if they were in the working space. */
  applied: boolean;
  /** The smallest built-in space that holds the profile's gamut. */
  suggested: ColorSpace | null;
  error?: string;
}

export type ImageFormat = "png" | "jpeg" | "webp" | "bmp" | "gif" | "tiff" | "exr" | "psd" | "rvl" | "avif" | "heif" | "jxl" | "svg" | "ora" | "dng" | "raw" | "unknown";

export interface EncodeOptions {
  format: ImageFormat;
  quality?: number;
  depth?: BitDepth | null;
  background?: Rgba;
  flatten_alpha?: boolean;
  compression?: number;
  embed_icc?: boolean;
}

export interface ExportOptions extends EncodeOptions {
  region?: IRect | null;
  layers?: LayerId[] | null;
  scale?: number | null;
  /** Convert the pixels to sRGB (from the working space, or from a kept profile) and embed sRGB's profile. */
  convert_to_srgb?: boolean;
  /** Write CMYK separations made with the Proof Setup profile and this intent (TIFF and PSD; flattened). */
  cmyk?: ProofIntent | null;
  /** Export all timeline animation frames as an animated GIF when format is `"gif"`. */
  animated?: boolean;
}

/** Rendering intent of soft proofs and CMYK separations. */
export type ProofIntent = "perceptual" | "relative-colorimetric" | "saturation";

/** View ▸ Proof Colors and Gamut Warning of a document. */
export interface ProofView {
  colors: boolean;
  gamut: boolean;
  intent: ProofIntent;
}

export interface CommandResult<T = unknown> {
  ok: boolean;
  value: T;
  warnings: string[];
  dirty: IRect | null;
}

export interface EngineErrorPayload {
  code: string;
  message: string;
}

/** A brush tip and its settings from an ABR file (`abr::AbrShape`). */
export interface AbrShape {
  /** Index into `AbrImport.tips`; null for a computed round tip. */
  tip: number | null;
  diameter: number;
  hardness: number;
  angle: number;
  roundness: number;
  spacing: number;
  flip_x: boolean;
  flip_y: boolean;
}

export type AbrControl = "off" | "fade" | "pressure" | "tilt" | "other";

export interface AbrVariation {
  jitter: number;
  control: AbrControl;
  fade: number;
}

export interface AbrDynamics {
  size: AbrVariation | null;
  min_size: number;
  angle: AbrVariation | null;
  roundness: AbrVariation | null;
  min_roundness: number;
  flip_x_jitter: boolean;
  flip_y_jitter: boolean;
  scatter: number | null;
  both_axes: boolean;
  count: number;
  count_jitter: number;
  opacity: AbrVariation | null;
  flow: AbrVariation | null;
  color: { fg_bg: AbrVariation; hue: number; saturation: number; brightness: number; purity: number; per_tip: boolean } | null;
  dual: { shape: AbrShape; mode: string; scatter: number; both_axes: boolean; count: number } | null;
  /** The preset used a texture, which is not imported. */
  texture: boolean;
}

export interface AbrPreset {
  name: string;
  shape: AbrShape;
  dynamics: AbrDynamics;
}

/** The brushes of an ABR file. */
export interface AbrImport {
  version: number;
  presets: AbrPreset[];
  tips: { width: number; height: number; data: Uint8Array<ArrayBuffer> }[];
  warnings: string[];
}
