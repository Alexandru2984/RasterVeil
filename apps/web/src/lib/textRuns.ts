// TextStyle defaults, UTF-16 styled run operations, and path-offset math.

import type { OpenTypeFeatures, Rgba, TextRun, TextStyle, VectorPath, WarpStyle } from "@rasterveil/wasm-bridge";
import type { Vec } from "./geometry";
import { bezierPoint, nearestOnSegment, segment, segmentCount, toSubpaths, toVectorPath, type Subpath } from "./pathModel";

export const DEFAULT_OPENTYPE: OpenTypeFeatures = {
  ligatures: true,
  contextual: true,
  discretionary: false,
  swash: false,
  stylistic: false,
  titling: false,
  ordinals: false,
  fractions: false,
  oldstyle: false,
  tabular: false,
  stylistic_sets: 0,
};

export const DEFAULT_TEXT_STYLE: TextStyle = {
  font_family: "Roboto",
  font_size: 48,
  color: { r: 0, g: 0, b: 0, a: 1 },
  line_height: 1.2,
  letter_spacing: 0,
  align: "left",
  bold: false,
  italic: false,
  baseline_shift: 0,
  tracking: 0,
  horizontal_scale: 1,
  vertical_scale: 1,
  kerning: "metrics",
  caps: "normal",
  position: "normal",
  underline: false,
  strikethrough: false,
  features: { ...DEFAULT_OPENTYPE },
  indent_left: 0,
  indent_right: 0,
  indent_first: 0,
  space_before: 0,
  space_after: 0,
};

export const WARP_LABELS: Record<WarpStyle, string> = {
  arc: "Arc",
  "arc-lower": "Arc Lower",
  "arc-upper": "Arc Upper",
  arch: "Arch",
  bulge: "Bulge",
  "shell-lower": "Shell Lower",
  "shell-upper": "Shell Upper",
  flag: "Flag",
  wave: "Wave",
  fish: "Fish",
  rise: "Rise",
  fisheye: "Fisheye",
  inflate: "Inflate",
  squeeze: "Squeeze",
  twist: "Twist",
};

/** Keys of `TextStyle` that control paragraph layout (read from each paragraph's first character). */
export const PARA_KEYS = new Set<keyof TextStyle>(["align", "indent_left", "indent_right", "indent_first", "space_before", "space_after"]);

export type TextStylePatch = Partial<Omit<TextStyle, "features">> & { features?: Partial<OpenTypeFeatures> };

export function normalizeStyle(st: Partial<TextStyle> | undefined, fallback: TextStyle = DEFAULT_TEXT_STYLE): TextStyle {
  return {
    ...fallback,
    ...st,
    color: st?.color ? { ...st.color } : { ...fallback.color },
    features: { ...DEFAULT_OPENTYPE, ...fallback.features, ...st?.features },
  };
}

export function patchStyle(st: TextStyle, patch: TextStylePatch): TextStyle {
  return {
    ...st,
    ...patch,
    color: patch.color ? { ...patch.color } : { ...st.color },
    features: patch.features ? { ...st.features, ...patch.features } : { ...st.features },
  };
}

function sameColor(a: Rgba, b: Rgba): boolean {
  return a.r === b.r && a.g === b.g && a.b === b.b && a.a === b.a;
}

function sameFeatures(a: OpenTypeFeatures, b: OpenTypeFeatures): boolean {
  return (
    a.ligatures === b.ligatures &&
    a.contextual === b.contextual &&
    a.discretionary === b.discretionary &&
    a.swash === b.swash &&
    a.stylistic === b.stylistic &&
    a.titling === b.titling &&
    a.ordinals === b.ordinals &&
    a.fractions === b.fractions &&
    a.oldstyle === b.oldstyle &&
    a.tabular === b.tabular &&
    a.stylistic_sets === b.stylistic_sets
  );
}

export function sameStyle(a: TextStyle, b: TextStyle): boolean {
  return (
    a.font_family === b.font_family &&
    a.font_size === b.font_size &&
    sameColor(a.color, b.color) &&
    a.line_height === b.line_height &&
    a.letter_spacing === b.letter_spacing &&
    a.align === b.align &&
    a.bold === b.bold &&
    a.italic === b.italic &&
    a.baseline_shift === b.baseline_shift &&
    a.tracking === b.tracking &&
    a.horizontal_scale === b.horizontal_scale &&
    a.vertical_scale === b.vertical_scale &&
    a.kerning === b.kerning &&
    a.caps === b.caps &&
    a.position === b.position &&
    a.underline === b.underline &&
    a.strikethrough === b.strikethrough &&
    sameFeatures(a.features, b.features) &&
    a.indent_left === b.indent_left &&
    a.indent_right === b.indent_right &&
    a.indent_first === b.indent_first &&
    a.space_before === b.space_before &&
    a.space_after === b.space_after
  );
}

/** Clamps, drops base-identical runs, and merges adjacent runs with equal style. */
export function normalizeRuns(base: TextStyle, runs: readonly TextRun[], textLength: number): TextRun[] {
  const sorted = runs
    .map((r) => ({ start: Math.max(0, Math.min(textLength, r.start)), end: Math.max(0, Math.min(textLength, r.end)), style: normalizeStyle(r.style, base) }))
    .filter((r) => r.start < r.end && !sameStyle(r.style, base))
    .sort((a, b) => a.start - b.start);
  const out: TextRun[] = [];
  for (const r of sorted) {
    const prev = out.at(-1);
    if (prev && prev.end >= r.start) {
      if (sameStyle(prev.style, r.style)) {
        prev.end = Math.max(prev.end, r.end);
        continue;
      }
      const start = prev.end;
      if (start < r.end) out.push({ start, end: r.end, style: r.style });
    } else {
      out.push(r);
    }
  }
  return out;
}

/** Effective style at UTF-16 offset `pos` (reads `pos - 1` at the end of the text). */
export function styleAt(text: string, base: TextStyle, runs: readonly TextRun[], pos: number): TextStyle {
  if (text.length === 0) return base;
  const idx = Math.max(0, Math.min(text.length - 1, pos >= text.length ? text.length - 1 : pos));
  for (const r of runs) {
    if (idx >= r.start && idx < r.end) return r.style;
  }
  return base;
}

/** UTF-16 bounds of all paragraphs intersecting `[start, end]`. */
export function paragraphRange(text: string, start: number, end: number): { start: number; end: number } {
  const s = Math.max(0, Math.min(text.length, Math.min(start, end)));
  const e = Math.max(0, Math.min(text.length, Math.max(start, end)));
  const prevNl = s > 0 ? text.lastIndexOf("\n", s - 1) : -1;
  const pStart = prevNl + 1;
  // When selection ends right at a newline after covering text, stay inside that paragraph.
  const searchFrom = e > s && text[e - 1] === "\n" ? e - 1 : e;
  const nextNl = text.indexOf("\n", searchFrom);
  const pEnd = nextNl === -1 ? text.length : nextNl;
  return { start: pStart, end: pEnd };
}

/** Applies a patch to an explicit UTF-16 range `[start, end)`, splitting runs as needed. */
function patchRange(base: TextStyle, runs: readonly TextRun[], start: number, end: number, patch: TextStylePatch, len: number): TextRun[] {
  const s = Math.max(0, Math.min(len, start));
  const e = Math.max(0, Math.min(len, end));
  if (s >= e) return normalizeRuns(base, runs, len);
  // Build full partition of [0, len] using base for gaps.
  const pieces: TextRun[] = [];
  let cursor = 0;
  for (const r of normalizeRuns(base, runs, len)) {
    if (r.start > cursor) pieces.push({ start: cursor, end: r.start, style: base });
    pieces.push(r);
    cursor = r.end;
  }
  if (cursor < len) pieces.push({ start: cursor, end: len, style: base });
  const next: TextRun[] = [];
  for (const p of pieces) {
    if (p.end <= s || p.start >= e) {
      next.push(p);
      continue;
    }
    if (p.start < s) next.push({ start: p.start, end: s, style: p.style });
    const os = Math.max(p.start, s);
    const oe = Math.min(p.end, e);
    if (os < oe) next.push({ start: os, end: oe, style: patchStyle(p.style, patch) });
    if (p.end > e) next.push({ start: e, end: p.end, style: p.style });
  }
  return normalizeRuns(base, next, len);
}

/**
 * Applies a partial style change to a text layer.
 * - With `range` (`start < end`): character properties update only `[start, end)`.
 * - With `range === null` or an empty caret: character properties update the whole layer.
 * - Paragraph properties (`align`, indents, paragraph spacing) apply to the paragraph(s)
 *   covering `range` when the text has multiple paragraphs, or to the whole layer otherwise.
 */
export function applyStylePatch(
  text: string,
  base: TextStyle,
  runs: readonly TextRun[],
  patch: TextStylePatch,
  range: { start: number; end: number } | null,
): { style: TextStyle; runs: TextRun[] } {
  const charPatch: TextStylePatch = {};
  const paraPatch: TextStylePatch = {};
  for (const [k, v] of Object.entries(patch) as [keyof TextStylePatch, unknown][]) {
    if (v === undefined) continue;
    if (PARA_KEYS.has(k as keyof TextStyle)) (paraPatch as Record<string, unknown>)[k] = v;
    else (charPatch as Record<string, unknown>)[k] = v;
  }

  let nextBase = base;
  let nextRuns = normalizeRuns(base, runs, text.length);

  if (Object.keys(charPatch).length > 0) {
    if (range && range.start < range.end && text.length > 0) {
      nextRuns = patchRange(nextBase, nextRuns, range.start, range.end, charPatch, text.length);
    } else {
      nextBase = patchStyle(nextBase, charPatch);
      nextRuns = normalizeRuns(
        nextBase,
        nextRuns.map((r) => ({ ...r, style: patchStyle(r.style, charPatch) })),
        text.length,
      );
    }
  }

  if (Object.keys(paraPatch).length > 0) {
    if (range && text.includes("\n")) {
      const pr = paragraphRange(text, range.start, range.end);
      if (pr.start === 0 && pr.end === text.length) {
        nextBase = patchStyle(nextBase, paraPatch);
        nextRuns = normalizeRuns(
          nextBase,
          nextRuns.map((r) => ({ ...r, style: patchStyle(r.style, paraPatch) })),
          text.length,
        );
      } else if (pr.start < pr.end) {
        nextRuns = patchRange(nextBase, nextRuns, pr.start, pr.end, paraPatch, text.length);
      } else {
        // Caret on an empty trailing paragraph: update base for that paragraph.
        nextBase = patchStyle(nextBase, paraPatch);
      }
    } else {
      nextBase = patchStyle(nextBase, paraPatch);
      nextRuns = normalizeRuns(
        nextBase,
        nextRuns.map((r) => ({ ...r, style: patchStyle(r.style, paraPatch) })),
        text.length,
      );
    }
  }

  return { style: nextBase, runs: nextRuns };
}

/**
 * Adjusts UTF-16 run ranges after `oldText` is edited into `newText`.
 * Typing inside or immediately at the end of a run extends that run;
 * deletions shrink or remove affected runs cleanly.
 */
export function spliceRuns(runs: readonly TextRun[], oldText: string, newText: string, base?: TextStyle): TextRun[] {
  if (runs.length === 0 || oldText === newText) return runs.map((r) => ({ ...r }));
  let p = 0;
  const minLen = Math.min(oldText.length, newText.length);
  while (p < minLen && oldText.charCodeAt(p) === newText.charCodeAt(p)) p++;
  let s = 0;
  while (s < minLen - p && oldText.charCodeAt(oldText.length - 1 - s) === newText.charCodeAt(newText.length - 1 - s)) s++;
  const oldEnd = oldText.length - s;
  const ins = newText.length - p - s;
  const delta = ins - (oldEnd - p);
  const out: TextRun[] = [];
  for (const r of runs) {
    if (r.end <= p) {
      if (r.end === p && oldEnd === p && ins > 0 && !runs.some((x) => x.start === p)) {
        out.push({ ...r, end: r.end + ins });
      } else {
        out.push({ ...r });
      }
    } else if (r.start >= oldEnd) {
      out.push({ ...r, start: r.start + delta, end: r.end + delta });
    } else {
      const start = r.start <= p ? r.start : p + ins;
      const end = r.end >= oldEnd ? r.end + delta : p;
      if (start < end) out.push({ ...r, start, end });
    }
  }
  return base ? normalizeRuns(base, out, newText.length) : out;
}

/** Approximates arc length of a cubic segment from 0 to `tMax` in document pixels. */
function segmentLength(seg: [Vec, Vec, Vec, Vec], tMax = 1): number {
  const N = 32;
  let len = 0;
  let prev = bezierPoint(seg, 0);
  for (let i = 1; i <= N; i++) {
    const p = bezierPoint(seg, (i / N) * tMax);
    len += Math.hypot(p.x - prev.x, p.y - prev.y);
    prev = p;
  }
  return len;
}

/**
 * Finds the subpath and arc-length pixel offset nearest to `screenPt`.
 * Returns the single matched subpath as a `VectorPath` (ready for `TextPath.path`)
 * alongside its pixel offset and screen distance.
 */
export function pickPathOffset(
  vp: VectorPath,
  screenPt: Vec,
  toScreen: (p: Vec) => Vec,
  maxScreenDist = 10,
): { path: VectorPath; offset: number; screenDist: number; point: Vec } | null {
  const subs = toSubpaths(vp);
  let best: { sub: Subpath; segIdx: number; t: number; screenDist: number; point: Vec } | null = null;
  for (const sub of subs) {
    const n = segmentCount(sub);
    for (let i = 0; i < n; i++) {
      const docSeg = segment(sub, i);
      const scrSeg = docSeg.map(toScreen) as [Vec, Vec, Vec, Vec];
      const hit = nearestOnSegment(scrSeg, screenPt);
      if (hit.d <= maxScreenDist && (!best || hit.d < best.screenDist)) {
        best = { sub, segIdx: i, t: hit.t, screenDist: hit.d, point: bezierPoint(docSeg, hit.t) };
      }
    }
  }
  if (!best) return null;
  let offset = 0;
  for (let i = 0; i < best.segIdx; i++) offset += segmentLength(segment(best.sub, i), 1);
  offset += segmentLength(segment(best.sub, best.segIdx), best.t);
  return {
    path: toVectorPath([{ ...best.sub, op: "combine" }]),
    offset: Math.round(offset),
    screenDist: best.screenDist,
    point: best.point,
  };
}
