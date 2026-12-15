// Brush presets, sampled tips and patterns. Names and settings are kept in
// localStorage; tip and pattern pixels in IndexedDB (storage/assets).

import type { AbrImport, AbrPreset, AbrShape, AbrVariation, AngleControl, DualMode } from "@rasterveil/wasm-bridge";
import { create } from "zustand";
import { persist } from "zustand/middleware";
import { deleteAsset, newAssetKey, putAsset, type AssetKind } from "../storage/assets";
import { DEFAULT_BRUSH, DEFAULT_ENGINE, mergeEngine, useTools, type BrushEngine, type BrushOptions } from "./tools";

/** The settings a brush preset holds (tool presets would add opacity, flow and mode). */
export type PresetBrush = Pick<BrushOptions, "size" | "hardness" | "spacing" | "angle" | "roundness" | "scatter" | "sizeJitter" | "pressureSize" | "pressureOpacity" | "engine">;

export interface BrushPreset {
  id: string;
  name: string;
  brush: PresetBrush;
}

export interface AssetEntry {
  key: string;
  name: string;
  width: number;
  height: number;
}

interface BrushesState {
  presets: BrushPreset[];
  tips: AssetEntry[];
  patterns: AssetEntry[];
  /** Whether the generated default tips and patterns were stored. */
  seeded: boolean;
  addPreset: (name: string, brush: PresetBrush) => string;
  renamePreset: (id: string, name: string) => void;
  removePreset: (id: string) => void;
  addTip: (e: AssetEntry) => void;
  addPattern: (e: AssetEntry) => void;
  renamePattern: (key: string, name: string) => void;
  removePattern: (key: string) => void;
  setSeeded: () => void;
}

export function presetOf(o: BrushOptions): PresetBrush {
  const { size, hardness, spacing, angle, roundness, scatter, sizeJitter, pressureSize, pressureOpacity, engine } = o;
  return { size, hardness, spacing, angle, roundness, scatter, sizeJitter, pressureSize, pressureOpacity, engine };
}

function round(name: string, p: Partial<PresetBrush>): BrushPreset {
  return { id: `default-${name.toLowerCase().replace(/\W+/g, "-")}`, name, brush: { ...presetOf(DEFAULT_BRUSH), ...p } };
}

const DEFAULT_PRESETS: BrushPreset[] = [
  round("Hard Round", { size: 30, hardness: 1, pressureSize: false }),
  round("Soft Round", { size: 60, hardness: 0, pressureSize: false }),
  round("Hard Round Pressure Size", { size: 30, hardness: 1, pressureSize: true }),
  round("Soft Round Pressure Opacity", { size: 60, hardness: 0, pressureSize: false, pressureOpacity: true }),
  round("Hard Calligraphic", { size: 30, hardness: 1, roundness: 0.2, angle: 45, pressureSize: false }),
];

/** Tips that are no longer used by a preset, the dual brush or a tool stay stored until removed with their preset. */
export const useBrushes = create<BrushesState>()(
  persist(
    (set) => ({
      presets: DEFAULT_PRESETS,
      tips: [],
      patterns: [],
      seeded: false,
      addPreset: (name, brush) => {
        const id = newAssetKey();
        set((s) => ({ presets: [...s.presets, { id, name, brush }] }));
        return id;
      },
      renamePreset: (id, name) => set((s) => ({ presets: s.presets.map((p) => (p.id === id ? { ...p, name } : p)) })),
      removePreset: (id) => set((s) => ({ presets: s.presets.filter((p) => p.id !== id) })),
      addTip: (e) => set((s) => ({ tips: [...s.tips.filter((t) => t.key !== e.key), e] })),
      addPattern: (e) => set((s) => ({ patterns: [...s.patterns.filter((t) => t.key !== e.key), e] })),
      renamePattern: (key, name) => set((s) => ({ patterns: s.patterns.map((p) => (p.key === key ? { ...p, name } : p)) })),
      removePattern: (key) => {
        set((s) => ({ patterns: s.patterns.filter((p) => p.key !== key) }));
        void deleteAsset("pattern", key);
      },
      setSeeded: () => set({ seeded: true }),
    }),
    {
      name: "rasterveil.brushes",
      version: 1,
      partialize: (s) => ({ presets: s.presets, tips: s.tips, patterns: s.patterns, seeded: s.seeded }),
      merge: (persisted, current) => {
        const p = (persisted ?? {}) as Partial<BrushesState>;
        const presets = (p.presets ?? current.presets).map((x) => ({ ...x, brush: { ...x.brush, engine: mergeEngine(x.brush.engine) } }));
        return { ...current, ...p, presets };
      },
    },
  ),
);

/** Removes a preset and, when no other preset or tool uses it, its sampled tip. */
export function deletePreset(id: string): void {
  const s = useBrushes.getState();
  const tip = s.presets.find((p) => p.id === id)?.brush.engine.tip;
  s.removePreset(id);
  const uses = (e: BrushEngine) => e.tip === tip || e.dual.tip === tip;
  const tools = Object.values(useTools.getState().options).filter((o): o is BrushOptions => "engine" in o);
  if (tip && !useBrushes.getState().presets.some((p) => uses(p.brush.engine)) && !tools.some((o) => uses(o.engine))) {
    useBrushes.setState((st) => ({ tips: st.tips.filter((t) => t.key !== tip) }));
    void deleteAsset("brush-tip", tip);
  }
}

/** Stores pixels as a new tip or pattern and lists it. */
export async function addAsset(kind: AssetKind, name: string, width: number, height: number, data: Uint8Array<ArrayBuffer>): Promise<AssetEntry> {
  const key = newAssetKey();
  await putAsset(kind, { key, width, height, data: data.buffer.byteLength === data.byteLength ? data.buffer : data.slice().buffer });
  const entry = { key, name, width, height };
  if (kind === "pattern") useBrushes.getState().addPattern(entry);
  else useBrushes.getState().addTip(entry);
  return entry;
}

/** Coverage of an RGBA image used as a tip: dark, opaque pixels paint. */
export function tipCoverage(rgba: Uint8Array | Uint8ClampedArray): Uint8Array<ArrayBuffer> {
  const out = new Uint8Array(rgba.length / 4);
  for (let i = 0; i < out.length; i++) {
    const lum = (0.299 * (rgba[i * 4] ?? 0) + 0.587 * (rgba[i * 4 + 1] ?? 0) + 0.114 * (rgba[i * 4 + 2] ?? 0)) / 255;
    out[i] = Math.round((1 - lum) * (rgba[i * 4 + 3] ?? 0));
  }
  return out;
}

// ------------------------------------------------------------- ABR import

const DUAL_MODES: Record<string, DualMode> = {
  Mltp: "multiply",
  Drkn: "darken",
  Ovrl: "overlay",
  CDdg: "color-dodge",
  CBrn: "color-burn",
  linearBurn: "linear-burn",
  hardMix: "hard-mix",
};

function jitterOf(v: AbrVariation | null): number {
  return v ? v.jitter : 0;
}

/** Converts an ABR preset, given the keys its tips were stored under. */
export function presetFromAbr(p: AbrPreset, tipKeys: (string | null)[], tipNames: string[]): { brush: PresetBrush; notes: string[] } {
  const notes: string[] = [];
  const s: AbrShape = p.shape;
  const d = p.dynamics;
  const engine: BrushEngine = structuredClone(DEFAULT_ENGINE);
  const tipKey = s.tip === null ? null : (tipKeys[s.tip] ?? null);
  engine.tip = tipKey;
  engine.tipName = s.tip === null ? "Round" : (tipNames[s.tip] ?? p.name);
  engine.flipX = s.flip_x;
  engine.flipY = s.flip_y;
  let pressureSize = false;
  let pressureOpacity = false;
  if (d.size || d.angle || d.roundness) {
    engine.shape.on = true;
    engine.shape.minSize = d.min_size;
    engine.shape.angleJitter = jitterOf(d.angle);
    engine.shape.roundnessJitter = jitterOf(d.roundness);
    engine.shape.minRoundness = d.min_roundness;
    engine.shape.flipXJitter = d.flip_x_jitter;
    engine.shape.flipYJitter = d.flip_y_jitter;
    if (d.size?.control === "pressure") pressureSize = true;
    if (d.size?.control === "fade") engine.shape.sizeFade = d.size.fade;
    const angle: Partial<Record<string, AngleControl>> = { tilt: "tilt" };
    engine.shape.angleControl = angle[d.angle?.control ?? "off"] ?? "off";
    if ([d.size, d.angle, d.roundness].some((v) => v?.control === "other")) notes.push("some Shape Dynamics controls");
  }
  if (d.scatter !== null) {
    engine.scattering = { on: true, bothAxes: d.both_axes, count: d.count, countJitter: d.count_jitter };
  }
  if (d.opacity || d.flow) {
    engine.transfer.on = true;
    engine.transfer.opacityJitter = jitterOf(d.opacity);
    engine.transfer.flowJitter = jitterOf(d.flow);
    if (d.opacity?.control === "pressure") pressureOpacity = true;
    if (d.opacity?.control === "fade") engine.transfer.opacityFade = d.opacity.fade;
    engine.transfer.pressureFlow = d.flow?.control === "pressure";
    if (d.flow?.control === "fade") engine.transfer.flowFade = d.flow.fade;
  }
  if (d.color) {
    const c = d.color;
    engine.color = { on: true, perTip: c.per_tip, fgBgJitter: c.fg_bg.jitter, fgBgPressure: c.fg_bg.control === "pressure", hue: c.hue, saturation: c.saturation, brightness: c.brightness, purity: c.purity };
  }
  if (d.dual) {
    const ds = d.dual.shape;
    const mode = DUAL_MODES[d.dual.mode];
    if (!mode) notes.push(`the dual brush mode “${d.dual.mode}”`);
    engine.dual = {
      on: true,
      tip: ds.tip === null ? null : (tipKeys[ds.tip] ?? null),
      tipName: ds.tip === null ? "Round" : (tipNames[ds.tip] ?? "Sampled"),
      size: ds.diameter,
      spacing: ds.spacing,
      roundness: ds.roundness,
      angle: ds.angle,
      hardness: ds.hardness,
      mode: mode ?? "multiply",
      scatter: d.dual.scatter,
      bothAxes: d.dual.both_axes,
      count: d.dual.count,
      flip: ds.flip_x,
    };
  }
  if (d.texture) notes.push("its texture");
  return {
    brush: {
      size: Math.min(2500, Math.max(1, s.diameter)),
      hardness: s.hardness,
      spacing: Math.min(2, Math.max(0.01, s.spacing)),
      angle: s.angle,
      roundness: Math.max(0.05, s.roundness),
      scatter: d.scatter ?? 0,
      sizeJitter: jitterOf(d.size),
      pressureSize,
      pressureOpacity,
      engine,
    },
    notes,
  };
}

/** Stores the tips of an ABR file and adds its presets. Returns notes on what was not imported. */
export async function importAbr(file: AbrImport, source: string): Promise<{ added: number; warnings: string[] }> {
  const warnings = [...file.warnings];
  // Only tips some preset uses.
  const used = new Set<number>();
  for (const p of file.presets) {
    if (p.shape.tip !== null) used.add(p.shape.tip);
    if (p.dynamics.dual?.shape.tip != null) used.add(p.dynamics.dual.shape.tip);
  }
  const keys: (string | null)[] = file.tips.map(() => null);
  const names = file.tips.map((_, i) => file.presets.find((p) => p.shape.tip === i)?.name ?? `${source} ${i + 1}`);
  for (const i of used) {
    const t = file.tips[i];
    if (!t) continue;
    const e = await addAsset("brush-tip", names[i] ?? source, t.width, t.height, t.data);
    keys[i] = e.key;
  }
  let added = 0;
  const skipped = new Map<string, number>();
  for (const p of file.presets) {
    const { brush, notes } = presetFromAbr(p, keys, names);
    useBrushes.getState().addPreset(p.name, brush);
    added++;
    for (const n of notes) skipped.set(n, (skipped.get(n) ?? 0) + 1);
  }
  for (const [n, count] of skipped) warnings.push(`${count} ${count === 1 ? "brush" : "brushes"}: ${n} could not be imported.`);
  return { added, warnings };
}

// --------------------------------------------------------- generated defaults

/** Deterministic pseudo-random numbers (mulberry32). */
function rng(seed: number): () => number {
  let a = seed >>> 0;
  return () => {
    a = (a + 0x6d2b79f5) >>> 0;
    let t = a;
    t = Math.imul(t ^ (t >>> 15), t | 1);
    t ^= t + Math.imul(t ^ (t >>> 7), t | 61);
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
}

/** Dots scattered in a disk. */
function spatterTip(n: number): Uint8Array<ArrayBuffer> {
  const out = new Uint8Array(n * n);
  const r = rng(7);
  for (let k = 0; k < 60; k++) {
    const a = r() * Math.PI * 2;
    const d = Math.sqrt(r()) * n * 0.42;
    const cx = n / 2 + Math.cos(a) * d;
    const cy = n / 2 + Math.sin(a) * d;
    const rad = 1 + r() * n * 0.05;
    for (let y = Math.floor(cy - rad - 1); y <= cy + rad + 1; y++) {
      for (let x = Math.floor(cx - rad - 1); x <= cx + rad + 1; x++) {
        if (x < 0 || y < 0 || x >= n || y >= n) continue;
        const v = Math.min(1, Math.max(0, rad - Math.hypot(x + 0.5 - cx, y + 0.5 - cy) + 0.5));
        out[y * n + x] = Math.max(out[y * n + x] ?? 0, Math.round(v * 255));
      }
    }
  }
  return out;
}

/** A disk with grainy coverage, like chalk. */
function chalkTip(n: number): Uint8Array<ArrayBuffer> {
  const out = new Uint8Array(n * n);
  const r = rng(11);
  for (let y = 0; y < n; y++) {
    for (let x = 0; x < n; x++) {
      const d = Math.hypot(x + 0.5 - n / 2, y + 0.5 - n / 2) / (n / 2);
      const edge = Math.min(1, Math.max(0, (1 - d) * 4));
      out[y * n + x] = Math.round(255 * edge * (r() < 0.55 ? 1 : 0.25 * r()));
    }
  }
  return out;
}

function grainPattern(n: number): Uint8Array<ArrayBuffer> {
  const out = new Uint8Array(n * n * 4);
  const r = rng(3);
  for (let i = 0; i < n * n; i++) {
    const v = Math.round(96 + r() * 159);
    out.set([v, v, v, 255], i * 4);
  }
  return out;
}

function canvasPattern(n: number): Uint8Array<ArrayBuffer> {
  // Woven threads: horizontal and vertical stripes with slight noise.
  const out = new Uint8Array(n * n * 4);
  const r = rng(5);
  for (let y = 0; y < n; y++) {
    for (let x = 0; x < n; x++) {
      const weave = (Math.floor(x / 4) + Math.floor(y / 4)) % 2 === 0 ? Math.sin(((x % 4) / 4) * Math.PI) : Math.sin(((y % 4) / 4) * Math.PI);
      const v = Math.round(150 + weave * 80 + (r() - 0.5) * 30);
      out.set([v, v, v, 255], (y * n + x) * 4);
    }
  }
  return out;
}

let seeding: Promise<void> | null = null;

/** Stores the generated default tips, presets and patterns once. */
export function seedDefaults(): Promise<void> {
  if (useBrushes.getState().seeded) return Promise.resolve();
  seeding ??= (async () => {
    const spatter = await addAsset("brush-tip", "Spatter", 96, 96, spatterTip(96));
    const chalk = await addAsset("brush-tip", "Chalk", 64, 64, chalkTip(64));
    await addAsset("pattern", "Grain", 64, 64, grainPattern(64));
    await addAsset("pattern", "Canvas", 32, 32, canvasPattern(32));
    const s = useBrushes.getState();
    s.addPreset("Spatter", {
      ...presetOf(DEFAULT_BRUSH),
      size: 60,
      spacing: 0.25,
      pressureSize: false,
      sizeJitter: 0.4,
      scatter: 0.6,
      engine: { ...DEFAULT_ENGINE, tip: spatter.key, tipName: "Spatter", shape: { ...DEFAULT_ENGINE.shape, on: true, angleJitter: 1 }, scattering: { ...DEFAULT_ENGINE.scattering, on: true, count: 2 } },
    });
    s.addPreset("Chalk", { ...presetOf(DEFAULT_BRUSH), size: 40, spacing: 0.15, pressureSize: false, engine: { ...DEFAULT_ENGINE, tip: chalk.key, tipName: "Chalk" } });
    s.setSeeded();
  })().catch((e: unknown) => {
    seeding = null;
    throw e;
  });
  return seeding;
}
