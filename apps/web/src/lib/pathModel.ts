// Editable form of vector paths: subpaths of anchor points with optional
// handles, as the pen and the path selection tools edit them, and the
// conversions to and from the engine's command lists.

import type { PathCmd, PathOp, VectorPath } from "@rasterveil/wasm-bridge";
import type { Vec } from "./geometry";

export interface Knot {
  p: Vec;
  /** Incoming handle (control point before the anchor); null: none. */
  hin: Vec | null;
  /** Outgoing handle; null: none. */
  hout: Vec | null;
}

export interface Subpath {
  knots: Knot[];
  closed: boolean;
  op: PathOp;
}

const same = (a: Vec, b: Vec) => Math.abs(a.x - b.x) < 1e-6 && Math.abs(a.y - b.y) < 1e-6;

/** Commands of one subpath (an empty list for no knots). */
export function subpathCommands(s: Pick<Subpath, "knots" | "closed">): PathCmd[] {
  const first = s.knots[0];
  if (!first) return [];
  const cmds: PathCmd[] = [{ op: "move-to", x: first.p.x, y: first.p.y }];
  const seg = (a: Knot, b: Knot) => {
    if (!a.hout && !b.hin) cmds.push({ op: "line-to", x: b.p.x, y: b.p.y });
    else {
      const c1 = a.hout ?? a.p;
      const c2 = b.hin ?? b.p;
      cmds.push({ op: "cubic-to", x1: c1.x, y1: c1.y, x2: c2.x, y2: c2.y, x: b.p.x, y: b.p.y });
    }
  };
  for (let i = 1; i < s.knots.length; i++) seg(s.knots[i - 1]!, s.knots[i]!);
  const last = s.knots.at(-1);
  if (s.closed && last) {
    if (s.knots.length > 1) seg(last, first);
    cmds.push({ op: "close" });
  }
  return cmds;
}

export function toVectorPath(subs: Subpath[]): VectorPath {
  const commands: PathCmd[] = [];
  const ops: PathOp[] = [];
  for (const s of subs) {
    if (!s.knots.length) continue;
    commands.push(...subpathCommands(s));
    ops.push(s.op);
  }
  return { commands, ops };
}

/** Subpaths of a command list. Quadratic segments become cubic; a closing
 *  segment that returns to the first anchor merges into it. */
export function toSubpaths(vp: VectorPath): Subpath[] {
  const subs: Subpath[] = [];
  let cur: Subpath | null = null;
  for (const c of vp.commands) {
    if (c.op === "move-to") {
      cur = { knots: [{ p: { x: c.x, y: c.y }, hin: null, hout: null }], closed: false, op: vp.ops?.[subs.length] ?? "combine" };
      subs.push(cur);
      continue;
    }
    if (!cur) continue;
    const last = cur.knots.at(-1)!;
    if (c.op === "close") {
      cur.closed = true;
      const first = cur.knots[0]!;
      if (cur.knots.length > 1 && same(last.p, first.p)) {
        first.hin = last.hin;
        cur.knots.pop();
      }
      continue;
    }
    if (c.op === "line-to") cur.knots.push({ p: { x: c.x, y: c.y }, hin: null, hout: null });
    else if (c.op === "cubic-to") {
      last.hout = same({ x: c.x1, y: c.y1 }, last.p) ? null : { x: c.x1, y: c.y1 };
      const p = { x: c.x, y: c.y };
      const h2 = { x: c.x2, y: c.y2 };
      cur.knots.push({ p, hin: same(h2, p) ? null : h2, hout: null });
    } else {
      const q = { x: c.x1, y: c.y1 };
      const p = { x: c.x, y: c.y };
      last.hout = { x: last.p.x + ((q.x - last.p.x) * 2) / 3, y: last.p.y + ((q.y - last.p.y) * 2) / 3 };
      cur.knots.push({ p, hin: { x: p.x + ((q.x - p.x) * 2) / 3, y: p.y + ((q.y - p.y) * 2) / 3 }, hout: null });
    }
  }
  return subs;
}

export function cloneSubpaths(subs: Subpath[]): Subpath[] {
  return subs.map((s) => ({ ...s, knots: s.knots.map((k) => ({ p: { ...k.p }, hin: k.hin && { ...k.hin }, hout: k.hout && { ...k.hout } })) }));
}

/** Number of segments of a subpath. */
export function segmentCount(s: Subpath): number {
  return s.closed ? s.knots.length : Math.max(0, s.knots.length - 1);
}

/** Control points of segment `i` (from knot i to the next). */
export function segment(s: Subpath, i: number): [Vec, Vec, Vec, Vec] {
  const a = s.knots[i]!;
  const b = s.knots[(i + 1) % s.knots.length]!;
  return [a.p, a.hout ?? a.p, b.hin ?? b.p, b.p];
}

export function bezierPoint([p0, p1, p2, p3]: [Vec, Vec, Vec, Vec], t: number): Vec {
  const u = 1 - t;
  const a = u * u * u;
  const b = 3 * u * u * t;
  const c = 3 * u * t * t;
  const d = t * t * t;
  return { x: a * p0.x + b * p1.x + c * p2.x + d * p3.x, y: a * p0.y + b * p1.y + c * p2.y + d * p3.y };
}

/** The point of a segment nearest to `q` (sampled, then refined). */
export function nearestOnSegment(seg: [Vec, Vec, Vec, Vec], q: Vec): { t: number; d: number } {
  let best = { t: 0, d: Infinity };
  const N = 48;
  for (let i = 0; i <= N; i++) {
    const p = bezierPoint(seg, i / N);
    const d = Math.hypot(p.x - q.x, p.y - q.y);
    if (d < best.d) best = { t: i / N, d };
  }
  let step = 1 / N;
  for (let k = 0; k < 12; k++) {
    step /= 2;
    for (const t of [best.t - step, best.t + step]) {
      if (t < 0 || t > 1) continue;
      const p = bezierPoint(seg, t);
      const d = Math.hypot(p.x - q.x, p.y - q.y);
      if (d < best.d) best = { t, d };
    }
  }
  return best;
}

const lerp = (a: Vec, b: Vec, t: number): Vec => ({ x: a.x + (b.x - a.x) * t, y: a.y + (b.y - a.y) * t });

/** Splits segment `i` of a subpath at `t` by inserting a knot (de Casteljau);
 *  the curve keeps its shape. Returns the new knot's index. */
export function splitSegment(s: Subpath, i: number, t: number): number {
  const a = s.knots[i]!;
  const j = (i + 1) % s.knots.length;
  const b = s.knots[j]!;
  const curved = a.hout !== null || b.hin !== null;
  const [p0, p1, p2, p3] = segment(s, i);
  const at = i + 1;
  if (!curved) {
    s.knots.splice(at, 0, { p: lerp(p0, p3, t), hin: null, hout: null });
    return at;
  }
  const q0 = lerp(p0, p1, t);
  const q1 = lerp(p1, p2, t);
  const q2 = lerp(p2, p3, t);
  const r0 = lerp(q0, q1, t);
  const r1 = lerp(q1, q2, t);
  const m = lerp(r0, r1, t);
  a.hout = q0;
  b.hin = q2;
  s.knots.splice(at, 0, { p: m, hin: r0, hout: r1 });
  return at;
}

/** Moves a knot with its handles. */
export function moveKnot(k: Knot, dx: number, dy: number): void {
  k.p = { x: k.p.x + dx, y: k.p.y + dy };
  if (k.hin) k.hin = { x: k.hin.x + dx, y: k.hin.y + dy };
  if (k.hout) k.hout = { x: k.hout.x + dx, y: k.hout.y + dy };
}

/** Moves one handle to `to`. A smooth point (handles on one line) keeps the
 *  other handle on that line, at its own length, unless `free`. */
export function dragHandle(k: Knot, which: "hin" | "hout", to: Vec, free: boolean): void {
  const other = which === "hin" ? "hout" : "hin";
  const o = k[other];
  const smooth = !free && o !== null && isSmooth(k);
  k[which] = to;
  if (smooth && o) {
    const len = Math.hypot(o.x - k.p.x, o.y - k.p.y);
    const dx = k.p.x - to.x;
    const dy = k.p.y - to.y;
    const l = Math.hypot(dx, dy);
    if (l > 1e-9) k[other] = { x: k.p.x + (dx / l) * len, y: k.p.y + (dy / l) * len };
  }
}

/** Whether both handles exist and point in opposite directions. */
export function isSmooth(k: Knot): boolean {
  if (!k.hin || !k.hout) return false;
  const a = { x: k.hin.x - k.p.x, y: k.hin.y - k.p.y };
  const b = { x: k.hout.x - k.p.x, y: k.hout.y - k.p.y };
  const la = Math.hypot(a.x, a.y);
  const lb = Math.hypot(b.x, b.y);
  if (la < 1e-9 || lb < 1e-9) return false;
  return Math.abs((a.x * b.y - a.y * b.x) / (la * lb)) < 1e-3 && a.x * b.x + a.y * b.y < 0;
}

/** Removes a knot; a subpath left with no knots is removed by the caller. */
export function deleteKnot(s: Subpath, i: number): void {
  s.knots.splice(i, 1);
  if (s.knots.length < 3) s.closed = s.closed && s.knots.length > 2;
}

/** Bounds of the anchors and handles of some subpaths. */
export function bounds(subs: Subpath[]): { x: number; y: number; w: number; h: number } | null {
  let l = Infinity;
  let t = Infinity;
  let r = -Infinity;
  let b = -Infinity;
  for (const s of subs)
    for (const k of s.knots)
      for (const p of [k.p, k.hin, k.hout]) {
        if (!p) continue;
        l = Math.min(l, p.x);
        t = Math.min(t, p.y);
        r = Math.max(r, p.x);
        b = Math.max(b, p.y);
      }
  return l <= r ? { x: l, y: t, w: r - l, h: b - t } : null;
}

/** An SVG path `d` attribute of a command list (for thumbnails). */
export function svgPath(cmds: PathCmd[]): string {
  const f = (v: number) => Math.round(v * 100) / 100;
  return cmds
    .map((c) => {
      switch (c.op) {
        case "move-to":
          return `M${f(c.x)} ${f(c.y)}`;
        case "line-to":
          return `L${f(c.x)} ${f(c.y)}`;
        case "quad-to":
          return `Q${f(c.x1)} ${f(c.y1)} ${f(c.x)} ${f(c.y)}`;
        case "cubic-to":
          return `C${f(c.x1)} ${f(c.y1)} ${f(c.x2)} ${f(c.y2)} ${f(c.x)} ${f(c.y)}`;
        case "close":
          return "Z";
      }
    })
    .join("");
}
