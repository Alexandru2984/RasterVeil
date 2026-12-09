import type { ProfilePolicy, RendererPreference } from "@rasterveil/wasm-bridge";
import { create } from "zustand";
import { persist } from "zustand/middleware";

export type CheckerTone = "light" | "medium" | "dark";

export interface Prefs {
  /** Minutes between recovery snapshots of modified documents; 0 disables. */
  autosaveMinutes: number;
  /** Engine memory budget in MiB; null uses the automatic default. */
  memoryBudgetMiB: number | null;
  /** Transparency checkerboard cell size in CSS pixels. */
  checkerSize: 4 | 8 | 16;
  checkerTone: CheckerTone;
  /** Warn before leaving the page with unsaved documents. */
  warnOnUnload: boolean;
  /** Viewport renderer: WebGPU when available, or always the CPU. */
  renderer: RendererPreference;
  /** Opened or placed images with a profile that is not a built-in working space: convert their pixels, or keep them unmanaged. */
  colorProfiles: ProfilePolicy;
}

interface PrefsState extends Prefs {
  setPrefs: (p: Partial<Prefs>) => void;
  reset: () => void;
}

export const DEFAULT_PREFS: Prefs = {
  autosaveMinutes: 2,
  memoryBudgetMiB: null,
  checkerSize: 8,
  checkerTone: "light",
  warnOnUnload: true,
  renderer: "auto",
  colorProfiles: "convert",
};

/**
 * The `?gpu=software` URL parameter: use WebGPU even when the browser only
 * offers a software adapter (diagnostics and automated tests). By default a
 * software adapter is not used: it is slower than the CPU renderer.
 */
export function allowSoftwareGpu(): boolean {
  return new URLSearchParams(location.search).get("gpu") === "software";
}

/**
 * The `?threads=N` URL parameter: engine worker threads (1 = the
 * single-threaded engine), for diagnostics and benchmarks.
 */
export function threadsOverride(): number | null {
  const v = Number(new URLSearchParams(location.search).get("threads"));
  return Number.isInteger(v) && v >= 1 && v <= 64 ? v : null;
}

/** The `?renderer=cpu|auto` URL parameter, which overrides the preference. */
export function rendererOverride(): RendererPreference | null {
  const v = new URLSearchParams(location.search).get("renderer");
  return v === "cpu" || v === "auto" ? v : null;
}

export const CHECKER_COLORS: Record<CheckerTone, { light: [number, number, number]; dark: [number, number, number] }> = {
  light: { light: [255, 255, 255], dark: [204, 204, 204] },
  medium: { light: [153, 153, 153], dark: [102, 102, 102] },
  dark: { light: [80, 80, 80], dark: [50, 50, 50] },
};

export const usePrefs = create<PrefsState>()(
  persist(
    (set) => ({
      ...DEFAULT_PREFS,
      setPrefs: (p) => set(p),
      reset: () => set(DEFAULT_PREFS),
    }),
    { name: "rasterveil.prefs", version: 1 },
  ),
);
