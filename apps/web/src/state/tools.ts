import { create } from "zustand";
import { persist } from "zustand/middleware";
import type { BlendMode, CombineMode, GradientShape, LiquifyTool, Rgba, SpotHealMode, TextAlign, ToneRange } from "@rasterveil/wasm-bridge";
import { BLACK, WHITE } from "../lib/color";

export type ToolId =
  | "move"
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
  | "brush"
  | "clone"
  | "eraser"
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
  | "shape-rect"
  | "shape-ellipse"
  | "shape-polygon"
  | "shape-line"
  | "hand"
  | "zoom"
  | "transform"
  | "liquify";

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
  scatter: number;
  sizeJitter: number;
}

export interface ToolOptions {
  brush: BrushOptions;
  eraser: BrushOptions;
  clone: BrushOptions & { sampleMerged: boolean; aligned: boolean };
  heal: BrushOptions & { sampleMerged: boolean; aligned: boolean };
  spotHeal: BrushOptions & { mode: SpotHealMode };
  retouch: BrushOptions & { strength: number };
  tone: BrushOptions & { range: ToneRange; exposure: number; saturate: boolean };
  marquee: { mode: CombineMode; feather: number; antiAlias: boolean; fixedRatio: number | null };
  lasso: { mode: CombineMode; feather: number; antiAlias: boolean };
  wand: { mode: CombineMode; tolerance: number; contiguous: boolean; antiAlias: boolean; sampleMerged: boolean };
  quick: { mode: CombineMode; size: number; sampleAllLayers: boolean; autoEnhance: boolean };
  bucket: { tolerance: number; contiguous: boolean; antiAlias: boolean; sampleMerged: boolean; opacity: number; blendMode: BlendMode };
  gradient: { shape: GradientShape; reverse: boolean; dither: boolean; opacity: number; blendMode: BlendMode; preset: "fg-bg" | "fg-transparent" | "black-white" | "spectrum" };
  text: { family: string; size: number; align: TextAlign; bold: boolean; italic: boolean; lineHeight: number; tracking: number };
  shape: { fill: boolean; stroke: boolean; strokeWidth: number; radius: number; sides: number; star: boolean; lineWidth: number };
  crop: { deleteCropped: boolean; ratio: number | null };
  eyedropper: { radius: number; merged: boolean };
  liquify: { tool: LiquifyTool; size: number; density: number; rate: number; pressure: number };
  pen: { mode: "shape" | "selection" };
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
};

const DEFAULT_OPTIONS: ToolOptions = {
  brush: DEFAULT_BRUSH,
  eraser: { ...DEFAULT_BRUSH, size: 40 },
  clone: { ...DEFAULT_BRUSH, size: 40, hardness: 0.6, sampleMerged: false, aligned: true },
  heal: { ...DEFAULT_BRUSH, size: 40, hardness: 0.6, sampleMerged: false, aligned: true },
  spotHeal: { ...DEFAULT_BRUSH, size: 30, hardness: 0.6, pressureSize: false, mode: "content-aware" },
  retouch: { ...DEFAULT_BRUSH, size: 40, hardness: 0.5, strength: 0.5 },
  tone: { ...DEFAULT_BRUSH, size: 60, hardness: 0.3, range: "midtones", exposure: 0.3, saturate: false },
  marquee: { mode: "replace", feather: 0, antiAlias: true, fixedRatio: null },
  lasso: { mode: "replace", feather: 0, antiAlias: true },
  wand: { mode: "replace", tolerance: 32, contiguous: true, antiAlias: true, sampleMerged: false },
  quick: { mode: "replace", size: 30, sampleAllLayers: false, autoEnhance: false },
  bucket: { tolerance: 32, contiguous: true, antiAlias: true, sampleMerged: false, opacity: 1, blendMode: "normal" },
  gradient: { shape: "linear", reverse: false, dither: true, opacity: 1, blendMode: "normal", preset: "fg-bg" },
  text: { family: "Roboto", size: 48, align: "left", bold: false, italic: false, lineHeight: 1.2, tracking: 0 },
  shape: { fill: true, stroke: false, strokeWidth: 4, radius: 0, sides: 5, star: false, lineWidth: 4 },
  crop: { deleteCropped: true, ratio: null },
  eyedropper: { radius: 0, merged: true },
  liquify: { tool: "forward-warp", size: 100, density: 0.5, rate: 0.6, pressure: 1 },
  pen: { mode: "shape" },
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
          if (saved) (options as Record<string, unknown>)[k] = { ...DEFAULT_OPTIONS[k], ...saved };
        }
        return { ...current, ...p, options, previous: null, tool: p.tool === "liquify" || p.tool === "transform" ? "brush" : (p.tool ?? current.tool) };
      },
    },
  ),
);

function pushRecent(list: string[], c: Rgba): string[] {
  const hex = [c.r, c.g, c.b].map((v) => Math.round(v * 255).toString(16).padStart(2, "0")).join("");
  return [hex, ...list.filter((x) => x !== hex)].slice(0, 16);
}
