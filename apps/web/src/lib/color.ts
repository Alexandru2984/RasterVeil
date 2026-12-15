// Color conversions for the UI. Colors are straight-alpha sRGB in 0–1.

import type { ColorSpace, Rgba } from "@rasterveil/wasm-bridge";

/** The built-in working spaces and their names. */
export const COLOR_SPACES: readonly (readonly [ColorSpace, string])[] = [
  ["srgb", "sRGB IEC61966-2.1"],
  ["display-p3", "Display P3"],
  ["adobe-rgb", "Adobe RGB (1998)"],
  ["rec2020", "Rec. ITU-R BT.2020"],
  ["linear-srgb", "Linear sRGB"],
];

export function colorSpaceLabel(space: ColorSpace): string {
  return COLOR_SPACES.find(([v]) => v === space)?.[1] ?? space;
}

export const BLACK: Rgba = { r: 0, g: 0, b: 0, a: 1 };
export const WHITE: Rgba = { r: 1, g: 1, b: 1, a: 1 };
export const TRANSPARENT: Rgba = { r: 0, g: 0, b: 0, a: 0 };

export interface Hsv {
  h: number; // 0–360
  s: number; // 0–1
  v: number; // 0–1
}

const clamp01 = (v: number) => Math.min(1, Math.max(0, v));

export function rgbToHsv(c: Rgba): Hsv {
  const max = Math.max(c.r, c.g, c.b);
  const min = Math.min(c.r, c.g, c.b);
  const d = max - min;
  let h = 0;
  if (d > 0) {
    if (max === c.r) h = ((c.g - c.b) / d) % 6;
    else if (max === c.g) h = (c.b - c.r) / d + 2;
    else h = (c.r - c.g) / d + 4;
    h *= 60;
    if (h < 0) h += 360;
  }
  return { h, s: max === 0 ? 0 : d / max, v: max };
}

export function hsvToRgb(hsv: Hsv, a = 1): Rgba {
  const h = (((hsv.h % 360) + 360) % 360) / 60;
  const c = hsv.v * hsv.s;
  const x = c * (1 - Math.abs((h % 2) - 1));
  const m = hsv.v - c;
  const [r, g, b] =
    h < 1 ? [c, x, 0] : h < 2 ? [x, c, 0] : h < 3 ? [0, c, x] : h < 4 ? [0, x, c] : h < 5 ? [x, 0, c] : [c, 0, x];
  return { r: clamp01(r + m), g: clamp01(g + m), b: clamp01(b + m), a };
}

export function toHex(c: Rgba): string {
  const h = (v: number) =>
    Math.round(clamp01(v) * 255)
      .toString(16)
      .padStart(2, "0");
  return `${h(c.r)}${h(c.g)}${h(c.b)}`;
}

export function fromHex(hex: string): Rgba | null {
  const s = hex.trim().replace(/^#/, "");
  const full = s.length === 3 ? s.replace(/(.)/g, "$1$1") : s;
  if (!/^[0-9a-fA-F]{6}$/.test(full)) return null;
  const n = parseInt(full, 16);
  return { r: ((n >> 16) & 255) / 255, g: ((n >> 8) & 255) / 255, b: (n & 255) / 255, a: 1 };
}

export function toCss(c: Rgba): string {
  return `rgba(${Math.round(c.r * 255)}, ${Math.round(c.g * 255)}, ${Math.round(c.b * 255)}, ${c.a})`;
}

export function to8(c: Rgba): [number, number, number] {
  return [Math.round(clamp01(c.r) * 255), Math.round(clamp01(c.g) * 255), Math.round(clamp01(c.b) * 255)];
}

export function rgb3(c: Rgba): [number, number, number] {
  return [c.r, c.g, c.b];
}

export function fromRgb3(v: readonly [number, number, number], a = 1): Rgba {
  return { r: v[0], g: v[1], b: v[2], a };
}

export function equalColor(a: Rgba, b: Rgba): boolean {
  return Math.abs(a.r - b.r) < 1e-4 && Math.abs(a.g - b.g) < 1e-4 && Math.abs(a.b - b.b) < 1e-4 && Math.abs(a.a - b.a) < 1e-4;
}

type Rgb3 = [number, number, number];

/** Replace Color takes at most this many colors (as the engine). */
export const MAX_SAMPLED_COLORS = 16;

/**
 * Replace Color's colors after a click on `c`: it replaces them, Shift adds
 * it, Alt removes the closest one (never the last).
 */
export function sampledColors(colors: Rgb3[], c: Rgb3, keys: { shift: boolean; alt: boolean }): Rgb3[] {
  if (keys.alt) {
    if (colors.length <= 1) return colors;
    const d = (a: Rgb3) => Math.hypot(a[0] - c[0], a[1] - c[1], a[2] - c[2]);
    let best = 0;
    colors.forEach((x, i) => {
      if (d(x) < d(colors[best] ?? x)) best = i;
    });
    return colors.filter((_, i) => i !== best);
  }
  if (keys.shift) return colors.length < MAX_SAMPLED_COLORS ? [...colors, c] : colors;
  return [c];
}
