// TypeScript mirror of crates/engine-wasm/src/commands.rs.
// Every command is a JSON object tagged by "cmd" (kebab-case).

import type {
  Artboard,
  Adjustment,
  AutoAlignOptions,
  AutoBlendOptions,
  AutoOptions,
  BitDepth,
  BlendMode,
  ColorSpace,
  ContentAwareMoveOptions,
  FillContent,
  Filter,
  GradientFill,
  Ink,
  IRect,
  LayerEffect,
  LayerId,
  Locks,
  MergeHdrOptions,
  PathCmd,
  PathRef,
  PhotomergeOptions,
  PuppetDensity,
  PuppetMode,
  PuppetPin,
  VectorPath,
  Rgba,
  SmartFilter,
  StrokeStyle,
  TextPath,
  TextRun,
  TextStyle,
  TextWarp,
} from "./types";

/**
 * The plane an edit applies to: the layer's pixels or mask, the selection
 * itself (Quick Mask) or an alpha channel.
 */
export type Target = "pixels" | "mask" | "selection" | { channel: number };
/** A channel of the visible composite, for luminosity and color selections. */
export type CompositeChannel = "rgb" | "red" | "green" | "blue" | "lightness" | "lab-a" | "lab-b" | "cyan" | "magenta" | "yellow" | "black";
export interface ChannelProps {
  name?: string;
  color?: [number, number, number];
  opacity?: number;
}
export type Resample = "nearest" | "bilinear" | "bicubic" | "lanczos3";
export type CombineMode = "replace" | "add" | "subtract" | "intersect";

/** Quick Selection brush options; `mode` is replace, add or subtract. */
export interface QuickSelectOptions {
  mode?: CombineMode;
  /** Brush diameter in pixels (1–1000). */
  size: number;
  sampleAllLayers?: boolean;
  /** Refines the brushed edges when the drag ends. */
  autoEnhance?: boolean;
}

export type RefineOutput = "selection" | "layer-mask" | "new-layer" | "new-layer-with-mask";

/** Select and Mask settings (all optional; defaults leave the selection unchanged). */
export interface RefineOptions {
  /** Edge detection radius in pixels (0–250). */
  radius?: number;
  /** 0–100. */
  smooth?: number;
  /** Pixels (0–250). */
  feather?: number;
  /** Percent (0–100). */
  contrast?: number;
  /** Percent (−100–100). */
  shiftEdge?: number;
  /** Needs a new-layer output. */
  decontaminate?: boolean;
  /** Percent (0–100). */
  decontaminateAmount?: number;
  sampleAllLayers?: boolean;
  output?: RefineOutput;
}
export type StrokeLocation = "inside" | "center" | "outside";
export type NewMask = "reveal-all" | "hide-all" | "reveal-selection" | "hide-selection" | "from-transparency";
export type Anchor = "top-left" | "top" | "top-right" | "left" | "center" | "right" | "bottom-left" | "bottom" | "bottom-right";
export type ToneRange = "shadows" | "midtones" | "highlights";
export type LiquifyTool =
  | "forward-warp"
  | "twirl-clockwise"
  | "twirl-counter-clockwise"
  | "pucker"
  | "bloat"
  | "push-left"
  | "reconstruct"
  | "smooth";

export type AlignEdge = "left" | "horizontal-center" | "right" | "top" | "vertical-center" | "bottom";
export type AlignTo = "layers" | "selection" | "canvas";
export type DistributeMode = AlignEdge | "horizontal-spacing" | "vertical-spacing";

export interface FillOptions {
  opacity: number;
  blend_mode: BlendMode;
  preserve_transparency?: boolean;
}

/** `id`: the key a pattern was registered under (`register-pattern`). */
export type FillSourceSpec = { type: "color"; color: Rgba } | { type: "pattern"; id: string; offset?: [number, number] };

/** A channel of an Apply Image or Calculations source. */
export type SourceChannel =
  | "rgb"
  | "red"
  | "green"
  | "blue"
  | "lightness"
  | "lab-a"
  | "lab-b"
  | "cyan"
  | "magenta"
  | "yellow"
  | "black"
  | "gray"
  | "transparency"
  | "selection"
  | "mask"
  | { alpha: number };

/** A source: a layer (or the merged image when `layer` is omitted) of an
 *  open document the size of the target (`doc` omitted: the target). */
export interface ImageSource {
  doc?: number;
  layer?: LayerId;
  channel: SourceChannel;
  invert?: boolean;
}

/** Apply Image / Calculations blending. `scale` (1–2) and `offset`
 *  (−255–255 levels) apply to Add and Subtract. */
export interface CalcOptions {
  blend: BlendMode | "add" | "subtract";
  opacity: number;
  scale?: number;
  offset?: number;
}

export type CalcResult = "new-channel" | "selection";

/** Image ▸ Mode ▸ Indexed Color options. `colors` (2–256) is the table
 *  size for Uniform and Adaptive; `amount` (0–1) the diffusion amount;
 *  `matte` null: white without transparency, the pixel's own color with it. */
export interface IndexedOptions {
  palette: "exact" | "web" | "uniform" | "adaptive" | "custom";
  colors?: number;
  custom?: [number, number, number][];
  forced?: "none" | "black-and-white" | "primaries";
  transparency?: boolean;
  matte?: [number, number, number] | null;
  dither?: "none" | "diffusion";
  amount?: number;
}

export type ModeTarget =
  | { type: "rgb" }
  | { type: "grayscale" }
  | ({ type: "indexed" } & IndexedOptions)
  | { type: "duotone"; inks: Ink[] }
  | { type: "lab" }
  | { type: "cmyk"; tac?: number; gcr?: number };
export type TrimBasis = "transparent" | "top-left" | "bottom-right";

/** Magic Eraser options; `tolerance` in 8-bit levels. */
export interface MagicEraseOptions {
  tolerance: number;
  contiguous: boolean;
  anti_alias: boolean;
  sample_merged: boolean;
  opacity: number;
  /** Painted instead of erasing on layers with locked transparency. */
  background: Rgba;
}

export interface BrushTip {
  /** Diameter in document pixels. */
  diameter: number;
  /** 0 (soft) – 1 (hard). */
  hardness: number;
  roundness?: number;
  /** Degrees, counterclockwise. */
  angle?: number;
  /** Fraction of the diameter. */
  spacing?: number;
  /** Key of a registered sampled tip (`register-brush-tip`); absent for the round tip. */
  sampled?: string;
  flip_x?: boolean;
  flip_y?: boolean;
}

/** What turns the tip: the stroke direction, its initial direction or the pen's tilt. */
export type AngleControl = "off" | "direction" | "initial-direction" | "tilt";

/** Color Dynamics (`brush::ColorDynamics`); jitters 0–1, purity −1–1. */
export interface ColorDynamics {
  per_tip?: boolean;
  fg_bg_jitter?: number;
  fg_bg_pressure?: boolean;
  hue_jitter?: number;
  saturation_jitter?: number;
  brightness_jitter?: number;
  purity?: number;
}

export interface BrushDynamics {
  pressure_size?: boolean;
  pressure_opacity?: boolean;
  pressure_flow?: boolean;
  min_size?: number;
  size_jitter?: number;
  /** Dabs over which the size fades to `min_size` (0: off). */
  size_fade?: number;
  angle_jitter?: number;
  angle_control?: AngleControl;
  roundness_jitter?: number;
  min_roundness?: number;
  flip_x_jitter?: boolean;
  flip_y_jitter?: boolean;
  /** In diameters, 0–10. */
  scatter?: number;
  scatter_both_axes?: boolean;
  /** Dabs per spacing step, 1–16. */
  count?: number;
  count_jitter?: number;
  opacity_jitter?: number;
  opacity_fade?: number;
  flow_jitter?: number;
  flow_fade?: number;
  tilt_angle?: boolean;
  color?: ColorDynamics;
}

export type TextureMode = "multiply" | "subtract" | "darken" | "color-burn";

/** A registered pattern modulating the brush coverage. */
export interface BrushTexture {
  pattern: string;
  /** 0.01–10. */
  scale?: number;
  /** −1–1. */
  brightness?: number;
  /** −1–1. */
  contrast?: number;
  mode?: TextureMode;
  /** 0–1. */
  depth?: number;
  depth_jitter?: number;
  invert?: boolean;
  each_tip?: boolean;
}

export type DualMode = "multiply" | "darken" | "overlay" | "color-dodge" | "color-burn" | "linear-burn" | "hard-mix";

export interface DualBrush {
  tip: BrushTip;
  mode?: DualMode;
  scatter?: number;
  both_axes?: boolean;
  count?: number;
}

/** Where the Background Eraser and Color Replacement tool take their color. */
export type Sampling = "continuous" | "once" | "background-swatch";
export type ReplaceMode = "hue" | "saturation" | "color" | "luminosity";

/** How the Spot Healing Brush repairs: synthesized texture, or the best-matching nearby area. */
export type SpotHealMode = "content-aware" | "proximity-match";

/** Edit ▸ Content-Aware Fill options (`retouch::ContentAwareFill`). */
export interface ContentAwareFillOptions {
  /** "around": a band around the selection; "canvas": the whole image. */
  sampling?: "around" | "canvas";
  sample_all_layers?: boolean;
  new_layer?: boolean;
  /** Each seed gives another valid fill. */
  seed?: number;
}

export type StrokeKind =
  | { type: "paint" }
  | { type: "pencil"; auto_erase?: boolean }
  | { type: "erase" }
  | { type: "clone"; offset: [number, number]; sample_merged?: boolean }
  | { type: "pattern-stamp"; pattern: string; aligned?: boolean }
  /** `state`: a history state id (`history.states`); absent for the oldest retained state. */
  | { type: "history-brush"; state?: number | null }
  | { type: "heal"; offset: [number, number]; sample_merged?: boolean }
  | { type: "spot-heal"; mode?: SpotHealMode }
  | { type: "dodge"; range: ToneRange; exposure: number }
  | { type: "burn"; range: ToneRange; exposure: number }
  | { type: "sponge"; saturate: boolean }
  | { type: "blur"; strength: number }
  | { type: "sharpen"; strength: number }
  | { type: "smudge"; strength: number }
  | { type: "mixer"; wet: number; load: number; mix: number }
  | { type: "background-eraser"; tolerance: number; sampling?: Sampling; contiguous?: boolean; protect_foreground?: boolean }
  | { type: "color-replace"; tolerance: number; mode?: ReplaceMode; sampling?: Sampling; contiguous?: boolean };

export interface StrokeParams {
  tip: BrushTip;
  dynamics?: BrushDynamics;
  opacity: number;
  flow: number;
  color: Rgba;
  background?: Rgba;
  blend_mode?: BlendMode;
  kind: StrokeKind;
  target?: Target;
  smoothing?: number;
  seed?: number;
  texture?: BrushTexture;
  dual?: DualBrush;
}

export interface StrokePoint {
  x: number;
  y: number;
  pressure?: number;
  tilt_x?: number;
  tilt_y?: number;
}

export type SelectShape =
  | { type: "rect"; x: number; y: number; w: number; h: number }
  | { type: "ellipse"; x: number; y: number; w: number; h: number }
  | { type: "polygon"; points: [number, number][] };

export type Modify =
  | { type: "feather"; radius: number }
  | { type: "expand"; pixels: number }
  | { type: "contract"; pixels: number }
  | { type: "border"; width: number }
  | { type: "smooth"; radius: number };

export type Rotation = { type: "cw90" } | { type: "ccw90" } | { type: "r180" } | { type: "arbitrary"; degrees: number };

export type ShapeSpec =
  | { type: "rectangle"; x: number; y: number; w: number; h: number; radius?: number }
  | { type: "ellipse"; x: number; y: number; w: number; h: number }
  | { type: "polygon"; cx: number; cy: number; radius: number; sides: number; inner_ratio?: number; rotation?: number }
  | { type: "line"; x1: number; y1: number; x2: number; y2: number; width: number };

export interface LiquifyBrush {
  size: number;
  density: number;
  rate: number;
  pressure: number;
}

export interface LayerProps {
  name?: string;
  visible?: boolean;
  opacity?: number;
  fill_opacity?: number;
  blend_mode?: BlendMode;
  locks?: Locks;
  clipped?: boolean;
  pass_through?: boolean;
  expanded?: boolean;
}

export interface MaskProps {
  enabled?: boolean;
  linked?: boolean;
  density?: number;
  feather?: number;
}

/** Row-major 3×3 homography mapping document → document coordinates. */
export type Matrix3 = [number, number, number, number, number, number, number, number, number];

export type Command =
  // history
  | { cmd: "undo" }
  | { cmd: "redo" }
  | { cmd: "jump-history"; index: number }
  | { cmd: "clear-history" }
  | { cmd: "mark-saved" }
  // document
  | { cmd: "rename-document"; name: string }
  | { cmd: "set-dpi"; dpi: number }
  | { cmd: "set-depth"; depth: BitDepth }
  | { cmd: "convert-mode"; mode: ModeTarget }
  | { cmd: "set-color-table"; palette: [number, number, number][] }
  | { cmd: "set-color-space"; space: ColorSpace; convert: boolean }
  | { cmd: "add-guide"; horizontal: boolean; position: number }
  | { cmd: "remove-guide"; index: number }
  | { cmd: "clear-guides" }
  // layer structure
  | { cmd: "new-layer"; name?: string | null; above?: LayerId | null }
  | { cmd: "new-group"; name?: string | null; above?: LayerId | null }
  | { cmd: "add-adjustment-layer"; adjustment: Adjustment; above?: LayerId | null }
  | { cmd: "edit-adjustment"; id: LayerId; adjustment: Adjustment }
  | { cmd: "add-fill-layer"; fill: FillContent; above?: LayerId | null }
  | { cmd: "edit-fill"; id: LayerId; fill: FillContent }
  | { cmd: "delete-layers"; ids: LayerId[] }
  | { cmd: "duplicate-layers"; ids: LayerId[] }
  | { cmd: "move-layer"; id: LayerId; parent: LayerId | null; index: number }
  | { cmd: "group-layers"; ids: LayerId[]; name?: string | null }
  | { cmd: "ungroup"; id: LayerId }
  | { cmd: "set-layer-props"; id: LayerId; props: LayerProps }
  | { cmd: "set-active-layer"; id: LayerId | null }
  | { cmd: "set-selected-layers"; ids: LayerId[] }
  | { cmd: "set-effects"; id: LayerId; effects: LayerEffect[]; enabled: boolean }
  | { cmd: "add-mask"; id: LayerId; kind: NewMask }
  | { cmd: "delete-mask"; id: LayerId; apply: boolean }
  | { cmd: "set-mask-props"; id: LayerId; props: MaskProps }
  | { cmd: "rasterize"; id: LayerId }
  | { cmd: "merge-down"; id: LayerId }
  | { cmd: "merge-visible" }
  | { cmd: "flatten"; matte: Rgba }
  | { cmd: "stamp-visible" }
  | { cmd: "layer-via"; id: LayerId; cut: boolean }
  // pixel operations
  | { cmd: "apply-filter"; id: LayerId; target?: Target; filter: Filter }
  | { cmd: "apply-adjustment"; id: LayerId; target?: Target; adjustment: Adjustment }
  | { cmd: "auto-adjust"; id: LayerId; target?: Target; options: AutoOptions }
  | { cmd: "equalize"; id: LayerId; target?: Target; selection_only?: boolean }
  | { cmd: "desaturate"; id: LayerId; target?: Target }
  | { cmd: "fill"; id: LayerId; target?: Target; source: FillSourceSpec; options?: FillOptions }
  | { cmd: "clear"; id: LayerId; target?: Target; background: Rgba }
  | { cmd: "stroke-selection"; id: LayerId; width: number; color: Rgba; location: StrokeLocation; options?: FillOptions }
  | {
      cmd: "bucket-fill";
      id: LayerId;
      x: number;
      y: number;
      source: FillSourceSpec;
      tolerance: number;
      contiguous: boolean;
      anti_alias: boolean;
      sample_merged: boolean;
      options?: FillOptions;
      target?: Target;
    }
  | { cmd: "magic-erase"; id: LayerId; x: number; y: number; options: MagicEraseOptions }
  | { cmd: "apply-image"; id: LayerId; target?: Target; source: ImageSource; mask?: ImageSource | null; options: CalcOptions; preserve_transparency?: boolean }
  | { cmd: "calculations"; source1: ImageSource; source2: ImageSource; mask?: ImageSource | null; options: CalcOptions; result: CalcResult }
  | { cmd: "trim"; basis: TrimBasis; sides: { top: boolean; bottom: boolean; left: boolean; right: boolean } }
  | { cmd: "gradient"; id: LayerId; target?: Target; gradient: GradientFill; options?: FillOptions }
  // brush strokes
  | { cmd: "stroke-begin"; layer: LayerId; params: StrokeParams }
  | { cmd: "stroke-add"; points: StrokePoint[] }
  | { cmd: "stroke-end" }
  | { cmd: "stroke-cancel" }
  // selection
  | { cmd: "select"; shape: SelectShape; mode?: CombineMode; anti_alias?: boolean; feather?: number }
  | { cmd: "select-all" }
  | { cmd: "deselect" }
  | { cmd: "reselect" }
  | { cmd: "invert-selection" }
  | { cmd: "modify-selection"; op: Modify }
  | {
      cmd: "magic-wand";
      layer: LayerId | null;
      x: number;
      y: number;
      tolerance: number;
      contiguous: boolean;
      anti_alias: boolean;
      sample_merged: boolean;
      mode?: CombineMode;
    }
  /** `color` in 0–255; `fuzziness` in 8-bit levels of RGB distance. */
  | { cmd: "color-range"; color: [number, number, number]; fuzziness: number; mode?: CombineMode }
  | { cmd: "quick-select-begin"; layer: LayerId | null; options: QuickSelectOptions }
  | { cmd: "quick-select-add"; points: { x: number; y: number }[] }
  | { cmd: "quick-select-end" }
  | { cmd: "quick-select-cancel" }
  /** Returns the new layer's id for the layer outputs. */
  | { cmd: "select-and-mask"; layer: LayerId | null; options: RefineOptions }
  | { cmd: "load-selection"; id: LayerId; from_mask: boolean; invert?: boolean; mode?: CombineMode }
  | { cmd: "save-selection"; channel?: number | null; name?: string | null; mode?: CombineMode }
  | { cmd: "load-channel"; channel: number; invert?: boolean; mode?: CombineMode }
  | { cmd: "load-composite-channel"; channel: CompositeChannel; invert?: boolean; mode?: CombineMode }
  | { cmd: "new-channel"; name?: string | null }
  | { cmd: "duplicate-channel"; channel: number }
  | { cmd: "delete-channel"; channel: number }
  | { cmd: "move-channel"; channel: number; index: number }
  | { cmd: "set-channel-props"; channel: number; props: ChannelProps }
  | { cmd: "transform-selection"; matrix: Matrix3 }
  // transforms
  | { cmd: "transform"; ids: LayerId[]; matrix: Matrix3; filter?: Resample }
  | { cmd: "move"; ids: LayerId[]; dx: number; dy: number }
  | { cmd: "flip-layers"; ids: LayerId[]; horizontal: boolean }
  // canvas
  | { cmd: "crop"; rect: IRect; delete_cropped?: boolean }
  | { cmd: "crop-rotated"; cx: number; cy: number; width: number; height: number; angle: number; filter?: Resample; delete_cropped?: boolean }
  | { cmd: "straighten"; angle: number; filter?: Resample }
  | { cmd: "canvas-size"; width: number; height: number; anchor?: Anchor; extension?: Rgba }
  | { cmd: "image-size"; width: number; height: number; filter?: Resample; dpi?: number | null }
  | { cmd: "rotate-canvas"; rotation: Rotation; filter?: Resample }
  | { cmd: "flip-canvas"; horizontal: boolean }
  | { cmd: "reveal-all" }
  // vector, text, smart objects
  | {
      cmd: "add-text";
      text: string;
      style: TextStyle;
      origin: [number, number];
      box_width: number | null;
      box_height?: number | null;
      runs?: TextRun[];
      path?: TextPath | null;
      warp?: TextWarp | null;
      above?: LayerId | null;
    }
  | {
      cmd: "edit-text";
      id: LayerId;
      text?: string | null;
      style?: TextStyle | null;
      origin?: [number, number] | null;
      /** Omit to keep; `null` to make point text; a number for box text. */
      box_width?: number | null;
      /** Omit to keep; `null` for auto height; a number for fixed height. */
      box_height?: number | null;
      runs?: TextRun[];
      /** Omit to keep; `null` to release from path; value for type on a path. */
      path?: TextPath | null;
      /** Omit to keep; `null` to remove warp; value for Warp Text. */
      warp?: TextWarp | null;
      /** Optional history label. */
      label?: string | null;
    }
  | { cmd: "text-to-work-path"; id: LayerId }
  | { cmd: "text-to-shape"; id: LayerId }
  | { cmd: "add-shape"; name?: string | null; shape: ShapeSpec; fill: Rgba | null; stroke: StrokeStyle | null; above?: LayerId | null }
  /** Layer ▸ Align: `to` defaults to the layers' combined bounds (two or more layers). */
  /** Empty, or holding top-level `ids`; the canvas grows to fit. Returns the group id. */
  | { cmd: "new-artboard"; name?: string | null; artboard: Artboard; ids?: LayerId[] }
  /** Options, Convert to Artboard (top-level group) or Convert to Group (null). */
  | { cmd: "set-artboard"; id: LayerId; artboard: Artboard | null }
  | { cmd: "align-layers"; ids: LayerId[]; to?: AlignTo; edge: AlignEdge }
  /** Layer ▸ Distribute: three or more layers; the outermost stay in place. */
  | { cmd: "distribute-layers"; ids: LayerId[]; how: DistributeMode }
  | { cmd: "add-path"; name?: string | null; path: PathCmd[]; fill: Rgba | null; stroke: StrokeStyle | null; above?: LayerId | null }
  /** For fill/stroke: omit to keep, `null` to remove. */
  | { cmd: "edit-shape"; id: LayerId; path?: PathCmd[] | null; fill?: Rgba | null; stroke?: StrokeStyle | null }
  | { cmd: "path-to-selection"; path?: PathCmd[]; source?: PathRef; mode?: CombineMode; feather?: number; antialias?: boolean }
  // ---- layer comps (ids are named `comp`)
  /** Records the layers' current state; returns the comp id. */
  | { cmd: "new-layer-comp"; name?: string | null; comment?: string; visibility?: boolean; position?: boolean; appearance?: boolean }
  | { cmd: "update-layer-comp"; comp: number }
  | { cmd: "apply-layer-comp"; comp: number }
  | { cmd: "set-layer-comp"; comp: number; name?: string; comment?: string; visibility?: boolean; position?: boolean; appearance?: boolean }
  | { cmd: "delete-layer-comp"; comp: number }
  | { cmd: "duplicate-layer-comp"; comp: number }
  | { cmd: "move-layer-comp"; comp: number; index: number }
  // ---- Paths panel and vector masks
  | { cmd: "new-path"; name?: string | null }
  // Path ids are named `path` (`id` always names a layer).
  /** Without `path`: the work path (created when missing). Returns the path id. */
  | { cmd: "set-path"; path?: number | null; data: VectorPath }
  /** Renames a path; the work path becomes a saved path. */
  | { cmd: "rename-path"; path: number; name: string }
  | { cmd: "delete-path"; path: number }
  | { cmd: "duplicate-path"; path: number; name?: string | null }
  | { cmd: "move-path"; path: number; index: number }
  /** Make Work Path; returns the work path id. */
  | { cmd: "selection-to-path"; tolerance: number }
  | { cmd: "fill-path"; source: PathRef; id: LayerId; target?: Target; fill: FillSourceSpec; options?: FillOptions; feather?: number; antialias?: boolean }
  | { cmd: "stroke-path"; source: PathRef; id: LayerId; params: StrokeParams; simulate_pressure?: boolean }
  | { cmd: "add-vector-mask"; id: LayerId; mask: "reveal-all" | "hide-all" | { path: PathRef } }
  | { cmd: "set-vector-mask"; id: LayerId; path?: VectorPath; invert?: boolean; enabled?: boolean; linked?: boolean; density?: number; feather?: number }
  | { cmd: "delete-vector-mask"; id: LayerId }
  | { cmd: "rasterize-vector-mask"; id: LayerId }
  | { cmd: "convert-to-smart-object"; id: LayerId }
  | { cmd: "set-smart-filters"; id: LayerId; filters: SmartFilter[] }
  // retouching and distortion
  | { cmd: "patch"; id: LayerId; dx: number; dy: number }
  | { cmd: "repair"; id: LayerId }
  | { cmd: "content-aware-fill"; id: LayerId; options?: ContentAwareFillOptions }
  | { cmd: "content-aware-move"; id: LayerId; dx: number; dy: number; options?: ContentAwareMoveOptions }
  | {
      cmd: "content-aware-scale";
      id: LayerId;
      width: number;
      height: number;
      amount?: number;
      protect_channel?: number | null;
      protect_skin?: boolean;
      filter?: Resample;
    }
  | {
      cmd: "puppet-warp";
      id: LayerId;
      pins: PuppetPin[];
      mode?: PuppetMode;
      density?: PuppetDensity;
      expansion?: number;
      filter?: Resample;
    }
  | {
      cmd: "perspective-warp";
      id: LayerId;
      src_vertices: [number, number][];
      dst_vertices: [number, number][];
      quads: [number, number, number, number][];
      filter?: Resample;
    }
  | { cmd: "auto-align-layers"; ids: LayerId[]; options?: AutoAlignOptions }
  | { cmd: "auto-blend-layers"; ids: LayerId[]; options?: AutoBlendOptions }
  | { cmd: "photomerge"; ids: LayerId[]; options?: PhotomergeOptions }
  | { cmd: "merge-hdr"; ids: LayerId[]; options?: MergeHdrOptions }
  | { cmd: "liquify-begin"; layer: LayerId }
  | { cmd: "liquify-dab"; tool: LiquifyTool; x: number; y: number; brush: LiquifyBrush }
  | { cmd: "liquify-end-stroke" }
  | { cmd: "liquify-reset" }
  | { cmd: "liquify-commit" }
  | { cmd: "liquify-cancel" }
  | { cmd: "mesh-warp"; id: LayerId; src: IRect; cols: number; rows: number; points: [number, number][]; filter?: Resample }
  | { cmd: "displace"; id: LayerId; map: LayerId; scale_x: number; scale_y: number; filter?: Resample }
  // frame animation timeline
  | { cmd: "timeline-add-frame"; delay_ms?: number | null; after?: number | null }
  | { cmd: "timeline-duplicate-frame"; frame: number }
  | { cmd: "timeline-delete-frame"; frame: number }
  | { cmd: "timeline-select-frame"; frame: number }
  | { cmd: "timeline-update-frame"; frame: number }
  | { cmd: "timeline-set-delay"; frame: number; delay_ms: number }
  | { cmd: "timeline-move-frame"; frame: number; index: number }
  | { cmd: "timeline-set-loop"; loop_count: number }
  | { cmd: "timeline-tween"; from: number; to: number; count: number; opacity?: boolean; position?: boolean }
  | { cmd: "timeline-make-from-layers"; delay_ms?: number | null }
  // live previews: each preview-set replaces the previous; commit = one history step
  | { cmd: "preview-begin"; label: string }
  /** `command: null` reverts to the state at preview-begin. */
  | { cmd: "preview-set"; command: Command | null }
  | { cmd: "preview-commit" }
  | { cmd: "preview-cancel" };

export type CommandName = Command["cmd"];

/** Commands accepted while the corresponding session is open. */
export const SESSION_COMMANDS: Readonly<Record<"stroke" | "quick-select" | "liquify" | "preview", ReadonlySet<CommandName>>> = {
  stroke: new Set<CommandName>(["stroke-add", "stroke-end", "stroke-cancel"]),
  "quick-select": new Set<CommandName>(["quick-select-add", "quick-select-end", "quick-select-cancel"]),
  liquify: new Set<CommandName>(["liquify-dab", "liquify-end-stroke", "liquify-reset", "liquify-commit", "liquify-cancel"]),
  preview: new Set<CommandName>(["preview-set", "preview-commit", "preview-cancel"]),
};
