import type { ImageMode } from "@rasterveil/wasm-bridge";

export function formatBytes(n: number): string {
  if (!Number.isFinite(n) || n < 0) return "—";
  const units = ["B", "KB", "MB", "GB"];
  let v = n;
  let i = 0;
  while (v >= 1024 && i < units.length - 1) {
    v /= 1024;
    i++;
  }
  return `${v >= 100 || i === 0 ? v.toFixed(0) : v.toFixed(1)} ${units[i]}`;
}

export function formatPercent(v: number, digits = 0): string {
  return `${(v * 100).toFixed(digits)}%`;
}

export function formatZoom(z: number): string {
  const p = z * 100;
  return `${p >= 10 ? p.toFixed(0) : p.toFixed(p >= 1 ? 1 : 2)}%`;
}

export function formatDate(ms: number): string {
  return new Date(ms).toLocaleString(undefined, { dateStyle: "medium", timeStyle: "short" });
}

/** Base name without extension, safe for use as a file name. */
export function baseName(name: string): string {
  const b = name.replace(/\.[^./\\]+$/, "").trim();
  return (b || "Untitled").replace(/[\\/:*?"<>|]+/g, "_").slice(0, 120);
}

export function clamp(v: number, lo: number, hi: number): number {
  return Math.min(hi, Math.max(lo, v));
}

/** Rounds to a number of significant decimals for display in inputs. */
export function round(v: number, decimals = 2): number {
  const f = 10 ** decimals;
  return Math.round(v * f) / f;
}

const INK_TYPES = ["Monotone", "Duotone", "Tritone", "Quadtone"] as const;

/** Duotone type by ink count: Monotone to Quadtone. */
export function duotoneType(inks: number): string {
  return INK_TYPES[Math.min(Math.max(inks, 1), 4) - 1]!;
}

/** Image ▸ Mode name of a document's mode. */
export function modeLabel(m: ImageMode): string {
  switch (m.type) {
    case "rgb":
      return "RGB Color";
    case "grayscale":
      return "Grayscale";
    case "indexed":
      return "Indexed Color";
    case "duotone":
      return duotoneType(m.inks.length);
    case "lab":
      return "Lab Color";
    case "cmyk":
      return "CMYK Color";
  }
}

/** The composite channel's name in the Channels panel. */
export function compositeChannelLabel(m: ImageMode): string {
  switch (m.type) {
    case "rgb":
      return "RGB";
    case "grayscale":
      return "Gray";
    case "indexed":
      return "Index";
    case "duotone":
      return duotoneType(m.inks.length);
    case "lab":
      return "Lab";
    case "cmyk":
      return "CMYK";
  }
}
