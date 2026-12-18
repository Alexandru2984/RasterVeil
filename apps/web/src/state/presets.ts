// Swatches, gradient and layer style presets, custom keyboard shortcuts and workspaces.

import type { Gradient, LayerEffect, Rgba } from "@rasterveil/wasm-bridge";
import { create } from "zustand";
import { persist } from "zustand/middleware";
import { newAssetKey } from "../storage/assets";
import { DEFAULT_PANELS, useUi, type PanelId } from "./ui";

export interface SwatchPreset {
  id: string;
  name: string;
  color: Rgba;
}

export interface GradientPreset {
  id: string;
  name: string;
  gradient: Gradient;
}

export interface StylePreset {
  id: string;
  name: string;
  effects: LayerEffect[];
}

function rgb(r: number, g: number, b: number): Rgba {
  return { r: r / 255, g: g / 255, b: b / 255, a: 1 };
}

function swatch(id: string, name: string, r: number, g: number, b: number): SwatchPreset {
  return { id, name, color: rgb(r, g, b) };
}

export const DEFAULT_SWATCHES: SwatchPreset[] = [
  // Neutrals
  swatch("sw-black", "Black", 0, 0, 0),
  swatch("sw-charcoal", "Charcoal", 51, 51, 51),
  swatch("sw-gray-dark", "Dark Gray", 102, 102, 102),
  swatch("sw-gray", "Mid Gray", 153, 153, 153),
  swatch("sw-gray-light", "Light Gray", 204, 204, 204),
  swatch("sw-white", "White", 255, 255, 255),
  // Primaries & Secondaries
  swatch("sw-red", "Crimson Red", 220, 38, 38),
  swatch("sw-orange", "Tangerine", 234, 88, 12),
  swatch("sw-amber", "Amber", 245, 158, 11),
  swatch("sw-yellow", "Sun Yellow", 250, 204, 21),
  swatch("sw-lime", "Lime", 132, 204, 22),
  swatch("sw-green", "Emerald", 22, 163, 74),
  swatch("sw-teal", "Teal", 13, 148, 136),
  swatch("sw-cyan", "Cyan", 6, 182, 212),
  swatch("sw-sky", "Sky Blue", 14, 165, 233),
  swatch("sw-blue", "Cobalt Blue", 37, 99, 235),
  swatch("sw-indigo", "Indigo", 79, 70, 229),
  swatch("sw-purple", "Violet", 147, 51, 234),
  swatch("sw-magenta", "Magenta", 219, 39, 119),
  swatch("sw-rose", "Rose", 244, 63, 94),
  // Earth & Skin tones
  swatch("sw-sand", "Warm Sand", 241, 211, 179),
  swatch("sw-ochre", "Ochre", 198, 134, 66),
  swatch("sw-sienna", "Sienna", 141, 85, 36),
  swatch("sw-espresso", "Espresso", 74, 44, 26),
];

function makeGradient(id: string, name: string, stops: [number, [number, number, number]][]): GradientPreset {
  return {
    id,
    name,
    gradient: {
      color_stops: stops.map(([pos, color]) => ({ pos, color })),
      opacity_stops: [
        { pos: 0, opacity: 1 },
        { pos: 1, opacity: 1 },
      ],
    },
  };
}

export const DEFAULT_GRADIENTS: GradientPreset[] = [
  makeGradient("gr-bw", "Black to White", [
    [0, [0, 0, 0]],
    [1, [1, 1, 1]],
  ]),
  makeGradient("gr-sunset", "Sunset", [
    [0, [0.18, 0.08, 0.34]],
    [0.5, [0.89, 0.3, 0.25]],
    [1, [0.99, 0.82, 0.34]],
  ]),
  makeGradient("gr-ocean", "Deep Ocean", [
    [0, [0.03, 0.14, 0.31]],
    [0.55, [0.06, 0.48, 0.68]],
    [1, [0.56, 0.91, 0.96]],
  ]),
  makeGradient("gr-forest", "Forest Canopy", [
    [0, [0.06, 0.2, 0.12]],
    [0.5, [0.16, 0.52, 0.28]],
    [1, [0.76, 0.9, 0.48]],
  ]),
  makeGradient("gr-copper", "Copper", [
    [0, [0.24, 0.1, 0.04]],
    [0.35, [0.76, 0.42, 0.24]],
    [0.7, [0.96, 0.82, 0.66]],
    [1, [0.46, 0.22, 0.1]],
  ]),
  makeGradient("gr-sepia", "Sepia Tone", [
    [0, [0.16, 0.1, 0.05]],
    [0.5, [0.58, 0.42, 0.26]],
    [1, [0.96, 0.9, 0.78]],
  ]),
  makeGradient("gr-neon", "Cyan to Magenta", [
    [0, [0.05, 0.82, 0.94]],
    [0.5, [0.45, 0.32, 0.96]],
    [1, [0.95, 0.2, 0.62]],
  ]),
  makeGradient("gr-spectrum", "Spectrum", [
    [0, [1, 0, 0]],
    [1 / 6, [1, 1, 0]],
    [2 / 6, [0, 1, 0]],
    [3 / 6, [0, 1, 1]],
    [4 / 6, [0, 0, 1]],
    [5 / 6, [1, 0, 1]],
    [1, [1, 0, 0]],
  ]),
];

export const DEFAULT_STYLES: StylePreset[] = [
  {
    id: "st-soft-shadow",
    name: "Soft Drop Shadow",
    effects: [{ type: "drop-shadow", enabled: true, color: [0, 0, 0], opacity: 0.45, blend_mode: "multiply", angle: 120, distance: 8, spread: 0, size: 16 }],
  },
  {
    id: "st-hard-shadow",
    name: "Hard Offset Shadow",
    effects: [{ type: "drop-shadow", enabled: true, color: [0, 0, 0], opacity: 0.85, blend_mode: "multiply", angle: 135, distance: 6, spread: 0, size: 0 }],
  },
  {
    id: "st-warm-glow",
    name: "Warm Outer Glow",
    effects: [{ type: "outer-glow", enabled: true, color: [1, 0.78, 0.3], opacity: 0.85, blend_mode: "screen", spread: 0.15, size: 14 }],
  },
  {
    id: "st-white-border",
    name: "Sticker Border",
    effects: [
      { type: "stroke", enabled: true, color: [1, 1, 1], opacity: 1, blend_mode: "normal", size: 4, position: "outside" },
      { type: "drop-shadow", enabled: true, color: [0, 0, 0], opacity: 0.4, blend_mode: "multiply", angle: 120, distance: 4, spread: 0, size: 8 },
    ],
  },
  {
    id: "st-dark-outline",
    name: "Ink Outline",
    effects: [{ type: "stroke", enabled: true, color: [0.06, 0.06, 0.08], opacity: 1, blend_mode: "normal", size: 3, position: "outside" }],
  },
  {
    id: "st-bevel-button",
    name: "Raised Bevel",
    effects: [
      { type: "bevel-emboss", enabled: true, depth: 1.4, size: 6, angle: 120, altitude: 35, highlight_color: [1, 1, 1], highlight_opacity: 0.75, shadow_color: [0, 0, 0], shadow_opacity: 0.65 },
      { type: "drop-shadow", enabled: true, color: [0, 0, 0], opacity: 0.35, blend_mode: "multiply", angle: 120, distance: 4, spread: 0, size: 8 },
    ],
  },
  {
    id: "st-cobalt-gloss",
    name: "Cobalt Gradient",
    effects: [
      { type: "gradient-overlay", enabled: true, gradient: DEFAULT_GRADIENTS[2]!.gradient, shape: "linear", angle: 90, opacity: 1, blend_mode: "normal", reverse: false },
      { type: "bevel-emboss", enabled: true, depth: 1, size: 4, angle: 120, altitude: 30, highlight_color: [1, 1, 1], highlight_opacity: 0.6, shadow_color: [0, 0.1, 0.25], shadow_opacity: 0.6 },
    ],
  },
  {
    id: "st-sunset-badge",
    name: "Sunset Badge",
    effects: [
      { type: "gradient-overlay", enabled: true, gradient: DEFAULT_GRADIENTS[1]!.gradient, shape: "linear", angle: 135, opacity: 1, blend_mode: "normal", reverse: false },
      { type: "stroke", enabled: true, color: [1, 0.94, 0.82], opacity: 0.9, blend_mode: "normal", size: 2, position: "inside" },
      { type: "drop-shadow", enabled: true, color: [0.15, 0.04, 0.2], opacity: 0.5, blend_mode: "multiply", angle: 120, distance: 6, spread: 0, size: 12 },
    ],
  },
];

function panelsWith(on: PanelId[]): Record<PanelId, boolean> {
  const out: Record<PanelId, boolean> = { ...DEFAULT_PANELS };
  for (const k of Object.keys(out) as PanelId[]) out[k] = false;
  for (const k of on) out[k] = true;
  return out;
}

export const BUILTIN_WORKSPACES: Record<string, Record<PanelId, boolean>> = {
  Essentials: { ...DEFAULT_PANELS },
  Photography: panelsWith(["navigator", "histogram", "properties", "channels", "actions", "info", "layers"]),
  Painting: panelsWith(["navigator", "color", "swatches", "brushes", "brush-settings", "layers"]),
  Typography: panelsWith(["character", "paragraph", "properties", "swatches", "styles", "layers"]),
  Design: panelsWith(["swatches", "gradients", "patterns", "styles", "properties", "paths", "layers"]),
};

export const BUILTIN_WORKSPACE_NAMES = Object.keys(BUILTIN_WORKSPACES);

interface PresetsState {
  swatches: SwatchPreset[];
  gradients: GradientPreset[];
  styles: StylePreset[];
  /** Custom shortcut overrides keyed by ActionId; `null` explicitly unbinds. */
  shortcuts: Record<string, string | null>;
  activeWorkspace: string;
  customWorkspaces: Record<string, Record<PanelId, boolean>>;
  addSwatch: (name: string, color: Rgba) => string;
  removeSwatch: (id: string) => void;
  importSwatches: (items: { name: string; color: Rgba }[]) => number;
  resetSwatches: () => void;
  addGradient: (name: string, gradient: Gradient) => string;
  removeGradient: (id: string) => void;
  importGradients: (items: { name: string; gradient: Gradient }[]) => number;
  resetGradients: () => void;
  addStyle: (name: string, effects: LayerEffect[]) => string;
  removeStyle: (id: string) => void;
  importStyles: (items: { name: string; effects: LayerEffect[] }[]) => number;
  resetStyles: () => void;
  setShortcut: (actionId: string, combo: string | null) => void;
  resetShortcut: (actionId: string) => void;
  resetAllShortcuts: () => void;
  applyWorkspace: (name: string) => void;
  saveWorkspace: (name: string, panels: Record<PanelId, boolean>) => void;
  deleteWorkspace: (name: string) => void;
  resetActiveWorkspace: () => void;
}

export const usePresets = create<PresetsState>()(
  persist(
    (set, get) => ({
      swatches: DEFAULT_SWATCHES,
      gradients: DEFAULT_GRADIENTS,
      styles: DEFAULT_STYLES,
      shortcuts: {},
      activeWorkspace: "Essentials",
      customWorkspaces: {},

      addSwatch: (name, color) => {
        const id = newAssetKey();
        set((s) => ({ swatches: [...s.swatches, { id, name: name.trim() || "Swatch", color: { ...color, a: 1 } }] }));
        return id;
      },
      removeSwatch: (id) => set((s) => ({ swatches: s.swatches.filter((x) => x.id !== id) })),
      importSwatches: (items) => {
        if (!items.length) return 0;
        const added = items.map((x) => ({ id: newAssetKey(), name: x.name.trim() || "Swatch", color: { ...x.color, a: 1 } }));
        set((s) => ({ swatches: [...s.swatches, ...added] }));
        return added.length;
      },
      resetSwatches: () => set({ swatches: DEFAULT_SWATCHES }),

      addGradient: (name, gradient) => {
        const id = newAssetKey();
        set((s) => ({ gradients: [...s.gradients, { id, name: name.trim() || "Gradient", gradient: structuredClone(gradient) }] }));
        return id;
      },
      removeGradient: (id) => set((s) => ({ gradients: s.gradients.filter((x) => x.id !== id) })),
      importGradients: (items) => {
        if (!items.length) return 0;
        const added = items.map((x) => ({ id: newAssetKey(), name: x.name.trim() || "Gradient", gradient: structuredClone(x.gradient) }));
        set((s) => ({ gradients: [...s.gradients, ...added] }));
        return added.length;
      },
      resetGradients: () => set({ gradients: DEFAULT_GRADIENTS }),

      addStyle: (name, effects) => {
        const id = newAssetKey();
        set((s) => ({ styles: [...s.styles, { id, name: name.trim() || "Style", effects: structuredClone(effects) }] }));
        return id;
      },
      removeStyle: (id) => set((s) => ({ styles: s.styles.filter((x) => x.id !== id) })),
      importStyles: (items) => {
        if (!items.length) return 0;
        const added = items.map((x) => ({ id: newAssetKey(), name: x.name.trim() || "Style", effects: structuredClone(x.effects) }));
        set((s) => ({ styles: [...s.styles, ...added] }));
        return added.length;
      },
      resetStyles: () => set({ styles: DEFAULT_STYLES }),

      setShortcut: (actionId, combo) => set((s) => ({ shortcuts: { ...s.shortcuts, [actionId]: combo } })),
      resetShortcut: (actionId) =>
        set((s) => {
          const next = { ...s.shortcuts };
          delete next[actionId];
          return { shortcuts: next };
        }),
      resetAllShortcuts: () => set({ shortcuts: {} }),

      applyWorkspace: (name) => {
        const s = get();
        const layout = BUILTIN_WORKSPACES[name] ?? s.customWorkspaces[name];
        if (!layout) return;
        set({ activeWorkspace: name });
        useUi.getState().setPanels(layout);
      },
      saveWorkspace: (name, panels) => {
        const trimmed = name.trim().slice(0, 60);
        if (!trimmed || trimmed in BUILTIN_WORKSPACES) return;
        const copy = { ...DEFAULT_PANELS, ...panels };
        set((s) => ({
          activeWorkspace: trimmed,
          customWorkspaces: { ...s.customWorkspaces, [trimmed]: copy },
        }));
      },
      deleteWorkspace: (name) => {
        if (name in BUILTIN_WORKSPACES) return;
        const s = get();
        const next = { ...s.customWorkspaces };
        delete next[name];
        const fallback = s.activeWorkspace === name ? "Essentials" : s.activeWorkspace;
        set({ customWorkspaces: next, activeWorkspace: fallback });
        if (s.activeWorkspace === name) useUi.getState().setPanels(BUILTIN_WORKSPACES.Essentials!);
      },
      resetActiveWorkspace: () => {
        const s = get();
        const layout = BUILTIN_WORKSPACES[s.activeWorkspace] ?? s.customWorkspaces[s.activeWorkspace] ?? BUILTIN_WORKSPACES.Essentials!;
        useUi.getState().setPanels(layout);
      },
    }),
    {
      name: "rasterveil.presets",
      version: 1,
      partialize: (s) => ({
        swatches: s.swatches,
        gradients: s.gradients,
        styles: s.styles,
        shortcuts: s.shortcuts,
        activeWorkspace: s.activeWorkspace,
        customWorkspaces: s.customWorkspaces,
      }),
    },
  ),
);
