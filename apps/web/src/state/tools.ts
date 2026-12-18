import { create } from "zustand";
import { persist } from "zustand/middleware";
import type {
  AngleControl,
  BlendMode,
  CombineMode,
  ContentAwareMoveMode,
  DualMode,
  Gradient,
  GradientShape,
  LiquifyTool,
  OpenTypeFeatures,
  PathOp,
  ReplaceMode,
  Rgba,
  Sampling,
  SpotHealMode,
  TextAlign,
  TextCaps,
  TextKerning,
  TextPosition,
  TextureMode,
  ToneRange,
} from "@rasterveil/wasm-bridge";
import { BLACK, WHITE } from "../lib/color";
import { DEFAULT_OPENTYPE } from "../lib/textRuns";

export type ToolId =
  | "move"
  | "artboard"
  | "marquee-rect"
  | "marquee-ellipse"
  | "lasso"
  | "polygon-lasso"
  | "magic-wand"
  | "quick-selection"
  | "crop"
  | "eyedropper"
  | "spot-heal"
  | "heal"
  | "patch"
  | "content-aware-move"
  | "brush"
  | "pencil"
  | "color-replace"
  | "mixer"
  | "history-brush"
  | "clone"
  | "pattern-stamp"
  | "eraser"
  | "background-eraser"
  | "magic-eraser"
  | "gradient"
  | "bucket"
  | "blur"
  | "sharpen"
  | "smudge"
  | "dodge"
  | "burn"
  | "sponge"
  | "text"
  | "pen"
  | "path-select"
  | "direct-select"
  | "shape-rect"
  | "shape-ellipse"
  | "shape-polygon"
  | "shape-line"
  | "hand"
  | "zoom"
  | "transform"
  | "puppet-warp"
  | "perspective-warp"
  | "liquify";

/**
 * Brush Settings panel: the tip and the optional sections. A section that
 * is off keeps its values but does not apply.
 */
export interface BrushEngine {
  /** Sampled tip key (`storage/assets`); null for the round tip. */
  tip: string | null;
  tipName: string;
  flipX: boolean;
  flipY: boolean;
  shape: { on: boolean; sizeFade: number; minSize: number; angleJitter: number; angleControl: AngleControl; roundnessJitter: number; minRoundness: number; flipXJitter: boolean; flipYJitter: boolean };
  scattering: { on: boolean; bothAxes: boolean; count: number; countJitter: number };
  texture: { on: boolean; pattern: string | null; patternName: string; scale: number; brightness: number; contrast: number; mode: TextureMode; depth: number; depthJitter: number; invert: boolean; eachTip: boolean };
  dual: { on: boolean; tip: string | null; tipName: string; size: number; spacing: number; roundness: number; angle: number; hardness: number; mode: DualMode; scatter: number; bothAxes: boolean; count: number; flip: boolean };
  color: { on: boolean; perTip: boolean; fgBgJitter: number; fgBgPressure: boolean; hue: number; saturation: number; brightness: number; purity: number };
  transfer: { on: boolean; opacityJitter: number; flowJitter: number; pressureFlow: boolean; opacityFade: number; flowFade: number };
}

export const DEFAULT_ENGINE: BrushEngine = {
  tip: null,
  tipName: "Round",
  flipX: false,
  flipY: false,
  shape: { on: false, sizeFade: 0, minSize: 0.1, angleJitter: 0, angleControl: "off", roundnessJitter: 0, minRoundness: 0.25, flipXJitter: false, flipYJitter: false },
  scattering: { on: false, bothAxes: false, count: 1, countJitter: 0 },
  texture: { on: false, pattern: null, patternName: "", scale: 1, brightness: 0, contrast: 0, mode: "multiply", depth: 1, depthJitter: 0, invert: false, eachTip: false },
  dual: { on: false, tip: null, tipName: "Round", size: 10, spacing: 0.25, roundness: 1, angle: 0, hardness: 1, mode: "multiply", scatter: 0, bothAxes: false, count: 1, flip: false },
  color: { on: false, perTip: true, fgBgJitter: 0, fgBgPressure: false, hue: 0, saturation: 0, brightness: 0, purity: 0 },
  transfer: { on: false, opacityJitter: 0, flowJitter: 0, pressureFlow: false, opacityFade: 0, flowFade: 0 },
};

/** Saved settings over the defaults, section by section (older saves lack newer fields). */
export function mergeEngine(saved: Partial<BrushEngine> | undefined): BrushEngine {
  const e = { ...DEFAULT_ENGINE, ...saved };
  for (const k of ["shape", "scattering", "texture", "dual", "color", "transfer"] as const) {
    (e as Record<string, unknown>)[k] = { ...DEFAULT_ENGINE[k], ...saved?.[k] };
  }
  return e;
}

export interface BrushOptions {
  size: number;
  hardness: number;
  opacity: number;
  flow: number;
  spacing: number;
  smoothing: number;
  blendMode: BlendMode;
  pressureSize: boolean;
  pressureOpacity: boolean;
  angle: number;
  roundness: number;
  /** Scattering, in diameters (Brush Settings ▸ Scattering). */
  scatter: number;
  /** Shape Dynamics size jitter. */
  sizeJitter: number;
  engine: BrushEngine;
}

export interface ToolOptions {
  brush: BrushOptions;
  pencil: BrushOptions & { autoErase: boolean };
  colorReplace: BrushOptions & { mode: ReplaceMode; sampling: Sampling; contiguous: boolean; tolerance: number };
  mixer: BrushOptions & { wet: number; load: number; mix: number };
  historyBrush: BrushOptions;
  patternStamp: BrushOptions & { pattern: string | null; patternName: string; aligned: boolean };
  eraser: BrushOptions;
  backgroundEraser: BrushOptions & { sampling: Sampling; contiguous: boolean; tolerance: number; protectForeground: boolean };
  magicEraser: { tolerance: number; contiguous: boolean; antiAlias: boolean; sampleMerged: boolean; opacity: number };
  clone: BrushOptions & { sampleMerged: boolean; aligned: boolean };
  heal: BrushOptions & { sampleMerged: boolean; aligned: boolean };
  spotHeal: BrushOptions & { mode: SpotHealMode };
  retouch: BrushOptions & { strength: number };
  tone: BrushOptions & { range: ToneRange; exposure: number; saturate: boolean };
  marquee: { mode: CombineMode; feather: number; antiAlias: boolean; fixedRatio: number | null };
  lasso: { mode: CombineMode; feather: number; antiAlias: boolean };
  wand: { mode: CombineMode; tolerance: number; contiguous: boolean; antiAlias: boolean; sampleMerged: boolean };
  quick: { mode: CombineMode; size: number; sampleAllLayers: boolean; autoEnhance: boolean };
  bucket: { tolerance: number; contiguous: boolean; antiAlias: boolean; sampleMerged: boolean; opacity: number; blendMode: BlendMode; fill: "foreground" | "pattern"; pattern: string | null; patternName: string };
  gradient: { shape: GradientShape; reverse: boolean; dither: boolean; opacity: number; blendMode: BlendMode; preset: "fg-bg" | "fg-transparent" | "black-white" | "spectrum" | "custom"; custom: Gradient | null; customName: string };
  text: {
    family: string;
    size: number;
    align: TextAlign;
    bold: boolean;
    italic: boolean;
    lineHeight: number;
    /** Tracking in thousandths of an em (1000 = 1 em). */
    tracking: number;
    horizontalScale: number;
    verticalScale: number;
    baselineShift: number;
    kerning: TextKerning;
    caps: TextCaps;
    position: TextPosition;
    underline: boolean;
    strikethrough: boolean;
    features: OpenTypeFeatures;
    indentLeft: number;
    indentRight: number;
    indentFirst: number;
    spaceBefore: number;
    spaceAfter: number;
  };
  shape: { fill: boolean; stroke: boolean; strokeWidth: number; radius: number; sides: number; star: boolean; lineWidth: number };
  crop: { deleteCropped: boolean; ratio: number | null };
  eyedropper: { radius: number; merged: boolean };
  /** Align buttons and Layer ▸ Align: to the canvas instead of the layers or selection. */
  move: { alignToCanvas: boolean };
  liquify: { tool: LiquifyTool; size: number; density: number; rate: number; pressure: number };
  contentAwareMove: { mode: ContentAwareMoveMode; structure: number; color: number; sampleAllLayers: boolean };
  /** Path mode draws into the active path (or a new work path) with `op`. */
  pen: { mode: "shape" | "path" | "selection"; op: PathOp; autoAddDelete: boolean };
}

export const DEFAULT_BRUSH: BrushOptions = {
  size: 30,
  hardness: 0.8,
  opacity: 1,
  flow: 1,
  spacing: 0.15,
  smoothing: 0.2,
  blendMode: "normal",
  pressureSize: true,
  pressureOpacity: false,
  angle: 0,
  roundness: 1,
  scatter: 0,
  sizeJitter: 0,
  engine: DEFAULT_ENGINE,
};

const DEFAULT_OPTIONS: ToolOptions = {
  brush: DEFAULT_BRUSH,
  pencil: { ...DEFAULT_BRUSH, size: 1, hardness: 1, smoothing: 0, pressureSize: false, autoErase: false },
  colorReplace: { ...DEFAULT_BRUSH, size: 40, hardness: 1, pressureSize: false, mode: "color", sampling: "continuous", contiguous: true, tolerance: 0.3 },
  mixer: { ...DEFAULT_BRUSH, size: 40, wet: 0.5, load: 0.5, mix: 0.5 },
  historyBrush: { ...DEFAULT_BRUSH, size: 40, hardness: 0.5 },
  patternStamp: { ...DEFAULT_BRUSH, size: 60, hardness: 0.5, pattern: null, patternName: "", aligned: true },
  eraser: { ...DEFAULT_BRUSH, size: 40 },
  backgroundEraser: { ...DEFAULT_BRUSH, size: 60, hardness: 1, pressureSize: false, sampling: "continuous", contiguous: true, tolerance: 0.5, protectForeground: false },
  magicEraser: { tolerance: 32, contiguous: true, antiAlias: true, sampleMerged: false, opacity: 1 },
  clone: { ...DEFAULT_BRUSH, size: 40, hardness: 0.6, sampleMerged: false, aligned: true },
  heal: { ...DEFAULT_BRUSH, size: 40, hardness: 0.6, sampleMerged: false, aligned: true },
  spotHeal: { ...DEFAULT_BRUSH, size: 30, hardness: 0.6, pressureSize: false, mode: "content-aware" },
  retouch: { ...DEFAULT_BRUSH, size: 40, hardness: 0.5, strength: 0.5 },
  tone: { ...DEFAULT_BRUSH, size: 60, hardness: 0.3, range: "midtones", exposure: 0.3, saturate: false },
  marquee: { mode: "replace", feather: 0, antiAlias: true, fixedRatio: null },
  lasso: { mode: "replace", feather: 0, antiAlias: true },
  wand: { mode: "replace", tolerance: 32, contiguous: true, antiAlias: true, sampleMerged: false },
  quick: { mode: "replace", size: 30, sampleAllLayers: false, autoEnhance: false },
  bucket: { tolerance: 32, contiguous: true, antiAlias: true, sampleMerged: false, opacity: 1, blendMode: "normal", fill: "foreground", pattern: null, patternName: "" },
  gradient: { shape: "linear", reverse: false, dither: true, opacity: 1, blendMode: "normal", preset: "fg-bg", custom: null, customName: "" },
  text: {
    family: "Roboto",
    size: 48,
    align: "left",
    bold: false,
    italic: false,
    lineHeight: 1.2,
    tracking: 0,
    horizontalScale: 1,
    verticalScale: 1,
    baselineShift: 0,
    kerning: "metrics",
    caps: "normal",
    position: "normal",
    underline: false,
    strikethrough: false,
    features: { ...DEFAULT_OPENTYPE },
    indentLeft: 0,
    indentRight: 0,
    indentFirst: 0,
    spaceBefore: 0,
    spaceAfter: 0,
  },
  shape: { fill: true, stroke: false, strokeWidth: 4, radius: 0, sides: 5, star: false, lineWidth: 4 },
  crop: { deleteCropped: true, ratio: null },
  eyedropper: { radius: 0, merged: true },
  move: { alignToCanvas: false },
  liquify: { tool: "forward-warp", size: 100, density: 0.5, rate: 0.6, pressure: 1 },
  contentAwareMove: { mode: "move", structure: 4, color: 4, sampleAllLayers: false },
  pen: { mode: "shape", op: "combine", autoAddDelete: true },
};

interface ToolState {
  tool: ToolId;
  /** Tool restored after a temporary switch (e.g. holding Space for Hand). */
  previous: ToolId | null;
  options: ToolOptions;
  foreground: Rgba;
  background: Rgba;
  recentColors: string[];
  setTool: (t: ToolId) => void;
  setTemporary: (t: ToolId | null) => void;
  setOptions: <K extends keyof ToolOptions>(key: K, patch: Partial<ToolOptions[K]>) => void;
  setForeground: (c: Rgba) => void;
  setBackground: (c: Rgba) => void;
  swapColors: () => void;
  resetColors: () => void;
}

export const useTools = create<ToolState>()(
  persist(
    (set, get) => ({
      tool: "brush",
      previous: null,
      options: DEFAULT_OPTIONS,
      foreground: BLACK,
      background: WHITE,
      recentColors: [],
      setTool: (tool) => set({ tool, previous: null }),
      setTemporary: (t) => {
        const s = get();
        if (t === null) {
          if (s.previous) set({ tool: s.previous, previous: null });
        } else if (s.previous === null && s.tool !== t) {
          set({ previous: s.tool, tool: t });
        }
      },
      setOptions: (key, patch) => set((s) => ({ options: { ...s.options, [key]: { ...s.options[key], ...patch } } })),
      setForeground: (foreground) => set((s) => ({ foreground, recentColors: pushRecent(s.recentColors, foreground) })),
      setBackground: (background) => set({ background }),
      swapColors: () => set((s) => ({ foreground: s.background, background: s.foreground })),
      resetColors: () => set({ foreground: BLACK, background: WHITE }),
    }),
    {
      name: "rasterveil.tools",
      version: 1,
      partialize: (s) => ({ tool: s.tool, options: s.options, foreground: s.foreground, background: s.background, recentColors: s.recentColors }),
      merge: (persisted, current) => {
        const p = (persisted ?? {}) as Partial<ToolState>;
        const options = { ...current.options };
        for (const k of Object.keys(DEFAULT_OPTIONS) as (keyof ToolOptions)[]) {
          const saved = p.options?.[k];
          if (!saved) continue;
          const merged: Record<string, unknown> = { ...DEFAULT_OPTIONS[k], ...saved };
          if ("engine" in DEFAULT_OPTIONS[k]) {
            const b = saved as Partial<BrushOptions>;
            const e = mergeEngine(b.engine);
            // Saved before Brush Settings had sections: keep jitter and scatter applying.
            if (!b.engine) {
              e.shape.on = (b.sizeJitter ?? 0) > 0;
              e.scattering.on = (b.scatter ?? 0) > 0;
            }
            merged.engine = e;
          }
          if ("features" in DEFAULT_OPTIONS[k]) {
            merged.features = { ...DEFAULT_OPENTYPE, ...(saved as Partial<ToolOptions["text"]>).features };
          }
          (options as Record<string, unknown>)[k] = merged;
        }
        return {
          ...current,
          ...p,
          options,
          previous: null,
          tool: p.tool === "liquify" || p.tool === "transform" || p.tool === "puppet-warp" || p.tool === "perspective-warp" ? "brush" : (p.tool ?? current.tool),
        };
      },
    },
  ),
);

function pushRecent(list: string[], c: Rgba): string[] {
  const hex = [c.r, c.g, c.b].map((v) => Math.round(v * 255).toString(16).padStart(2, "0")).join("");
  return [hex, ...list.filter((x) => x !== hex)].slice(0, 16);
}
