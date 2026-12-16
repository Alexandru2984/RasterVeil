// Path Selection and Direct Selection tools, and the outline of the
// active path drawn by them and by the pen.

import type { PathOp } from "@rasterveil/wasm-bridge";
import { distance, type Vec } from "../lib/geometry";
import { cloneSubpaths, dragHandle, moveKnot, nearestOnSegment, segment, segmentCount, subpathCommands, toSubpaths, type Knot, type Subpath } from "../lib/pathModel";
import { runOn } from "../state/actions";
import { layerById, useDocs, type DocEntry, type PathTarget } from "../state/docs";
import { activeTarget, cachedPath, commitPath, loadPath, targetKey, targetRevision } from "../state/paths";
import { handle } from "./draw";
import type { Tool, ToolContext, ToolEvent } from "./types";

/** Screen distance (CSS px) for picking anchors, handles and outlines. */
const PICK = 6;

/** The path the path tools edit: the active path, else the active layer's
 *  shape path or vector mask. */
export function editTarget(d: DocEntry): PathTarget | null {
  const t = activeTarget(d);
  if (t) return t;
  const l = layerById(d.info, d.info.activeLayer);
  if (l?.kind === "shape") return { shape: l.id };
  if (l?.vectorMask) return { "vector-mask": l.id };
  return null;
}

interface Edit {
  doc: number;
  key: string;
  target: PathTarget;
  /** Revision the subpaths were read at (or committed for). */
  revision: number | null;
  subs: Subpath[];
  /** Selected subpaths (Path Selection) or anchors "s:k" (Direct Selection). */
  selected: Set<string>;
}

let edit: Edit | null = null;
let loading: string | null = null;

/** The current editable copy of the target's subpaths, reloaded when the
 *  document changed it. Null while it is being read. */
function current(ctx: ToolContext): Edit | null {
  const d = useDocs.getState().docs[ctx.doc];
  const t = d ? editTarget(d) : null;
  if (!d || !t) {
    edit = null;
    return null;
  }
  const key = `${d.id}/${targetKey(t)}`;
  const rev = targetRevision(d, t);
  // -1: an edit is being stored; keep showing it.
  if (edit && edit.key === key && (edit.revision === rev || edit.revision === -1 || drag)) return edit;
  const cached = cachedPath(d, t);
  if (cached) {
    adopt(d, t, key, rev, cached);
    return edit;
  }
  if (loading !== `${key}@${rev}`) {
    loading = `${key}@${rev}`;
    void loadPath(d, t).then((p) => {
      loading = null;
      if (p) {
        adopt(d, t, key, rev, p);
        ctx.redraw();
      }
    });
  }
  return edit && edit.key === key ? edit : null;
}

function adopt(d: DocEntry, t: PathTarget, key: string, rev: number | null, vp: Parameters<typeof toSubpaths>[0]): void {
  if (edit && edit.key === key && edit.revision === rev) return;
  const subs = toSubpaths(vp);
  const keep = new Set(
    [...(edit && edit.key === key ? edit.selected : [])].filter((k) => {
      const [s, i] = k.split(":").map(Number);
      return subs[s!] !== undefined && (i === undefined || subs[s!]!.knots[i] !== undefined);
    }),
  );
  edit = { doc: d.id, key, target: t, revision: rev, subs, selected: keep };
}

/** Stores the edited subpaths; the copy stays shown until the new revision is read. */
function commit(e: Edit): void {
  const d = useDocs.getState().docs[e.doc];
  if (!d) return;
  e.revision = -1;
  void commitPath(
    d,
    e.target,
    e.subs.filter((s) => s.knots.length > 0),
  ).then((ok) => {
    if (edit !== e) return;
    const now = useDocs.getState().docs[e.doc];
    // A failed edit is dropped: the path is read again.
    if (ok && now) e.revision = targetRevision(now, e.target);
    else edit = null;
  });
}

// ------------------------------------------------------------------ drawing

function screenPath(ctx: ToolContext, subs: Subpath[]): Path2D {
  const p = new Path2D();
  for (const s of subs) {
    for (const c of subpathCommands(s)) {
      if (c.op === "close") p.closePath();
      else if (c.op === "move-to") {
        const a = ctx.toScreen(c);
        p.moveTo(a.x, a.y);
      } else if (c.op === "line-to") {
        const a = ctx.toScreen(c);
        p.lineTo(a.x, a.y);
      } else if (c.op === "cubic-to") {
        const a = ctx.toScreen({ x: c.x1, y: c.y1 });
        const b = ctx.toScreen({ x: c.x2, y: c.y2 });
        const e = ctx.toScreen(c);
        p.bezierCurveTo(a.x, a.y, b.x, b.y, e.x, e.y);
      }
    }
  }
  return p;
}

function outlinePath(g: CanvasRenderingContext2D, p: Path2D): void {
  g.save();
  g.lineWidth = 1;
  g.strokeStyle = "rgba(0,0,0,0.6)";
  g.stroke(p);
  g.strokeStyle = "#5b9cf6";
  g.lineWidth = 1;
  g.stroke(p);
  g.restore();
}

/** Draws the active path's outline; with anchors for the editing tools. */
export function drawActivePath(g: CanvasRenderingContext2D, ctx: ToolContext, mode: "outline" | "path-select" | "direct-select"): void {
  const e = current(ctx);
  if (!e) return;
  outlinePath(g, screenPath(ctx, e.subs));
  if (mode === "outline") return;
  e.subs.forEach((s, si) => {
    const whole = mode === "path-select" && e.selected.has(String(si));
    s.knots.forEach((k, ki) => {
      const sel = whole || e.selected.has(`${si}:${ki}`);
      const a = ctx.toScreen(k.p);
      if (mode === "direct-select" && sel) {
        for (const h of [k.hin, k.hout]) {
          if (!h) continue;
          const b = ctx.toScreen(h);
          g.save();
          g.strokeStyle = "#5b9cf6";
          g.beginPath();
          g.moveTo(a.x, a.y);
          g.lineTo(b.x, b.y);
          g.stroke();
          g.restore();
          handle(g, b, 5, "#5b9cf6");
        }
      }
      if (mode === "path-select" && !whole) return;
      handle(g, a, 6, sel ? "#1d1d1d" : "#ffffff");
    });
  });
}

// ------------------------------------------------------------------ picking

let probe: CanvasRenderingContext2D | null = null;

function inside(ctx: ToolContext, s: Subpath, at: Vec): boolean {
  if (!s.closed || s.knots.length < 3) return false;
  probe ??= document.createElement("canvas").getContext("2d");
  return !!probe?.isPointInPath(screenPath(ctx, [s]), at.x, at.y, "evenodd");
}

/** The subpath under the pointer: on its outline, else inside it (topmost first). */
function pickSubpath(ctx: ToolContext, e: Edit, at: Vec): number | null {
  for (let si = e.subs.length - 1; si >= 0; si--) {
    const s = e.subs[si]!;
    for (let i = 0; i < segmentCount(s); i++) {
      const seg = segment(s, i).map((p) => ctx.toScreen(p)) as [Vec, Vec, Vec, Vec];
      if (nearestOnSegment(seg, at).d <= PICK) return si;
    }
    if (s.knots.length === 1 && distance(ctx.toScreen(s.knots[0]!.p), at) <= PICK) return si;
  }
  for (let si = e.subs.length - 1; si >= 0; si--) if (inside(ctx, e.subs[si]!, at)) return si;
  return null;
}

export type Pick = { kind: "anchor"; s: number; k: number } | { kind: "handle"; s: number; k: number; which: "hin" | "hout" } | { kind: "segment"; s: number; i: number; t: number };

/** Anchor, visible handle or segment under the pointer. */
export function pickPart(ctx: ToolContext, e: Edit, at: Vec, handles: boolean): Pick | null {
  if (handles) {
    for (const key of e.selected) {
      const [s, k] = key.split(":").map(Number);
      const knot = e.subs[s!]?.knots[k!];
      if (!knot || k === undefined) continue;
      for (const which of ["hin", "hout"] as const) {
        const h = knot[which];
        if (h && distance(ctx.toScreen(h), at) <= PICK) return { kind: "handle", s: s!, k, which };
      }
    }
  }
  for (let s = e.subs.length - 1; s >= 0; s--) {
    const knots = e.subs[s]!.knots;
    for (let k = 0; k < knots.length; k++) if (distance(ctx.toScreen(knots[k]!.p), at) <= PICK) return { kind: "anchor", s, k };
  }
  for (let s = e.subs.length - 1; s >= 0; s--) {
    const sub = e.subs[s]!;
    for (let i = 0; i < segmentCount(sub); i++) {
      const seg = segment(sub, i).map((p) => ctx.toScreen(p)) as [Vec, Vec, Vec, Vec];
      const r = nearestOnSegment(seg, at);
      if (r.d <= PICK) return { kind: "segment", s, i, t: r.t };
    }
  }
  return null;
}

/** The pen's view of the active path, for adding and deleting anchors. */
export function penPick(ctx: ToolContext, at: Vec): { edit: Edit; pick: Pick } | null {
  const e = current(ctx);
  if (!e) return null;
  const pick = pickPart(ctx, e, at, false);
  return pick ? { edit: e, pick } : null;
}

export function penCommit(e: Edit): void {
  commit(e);
}

// ------------------------------------------------------------------ tools

interface Drag {
  start: Vec;
  last: Vec;
  moved: boolean;
  /** What moves: selected subpaths/anchors, or one handle. */
  what: { kind: "selection" } | { kind: "handle"; knot: Knot; which: "hin" | "hout"; free: boolean } | { kind: "new-handles"; knot: Knot };
  before: Subpath[];
}

let drag: Drag | null = null;

function selectedSubpaths(e: Edit): number[] {
  const out = new Set<number>();
  for (const key of e.selected) out.add(Number(key.split(":")[0]));
  return [...out].filter((s) => e.subs[s]);
}

function moveSelection(e: Edit, dx: number, dy: number, whole: boolean): void {
  if (whole) {
    for (const s of selectedSubpaths(e)) for (const k of e.subs[s]!.knots) moveKnot(k, dx, dy);
    return;
  }
  for (const key of e.selected) {
    const [s, k] = key.split(":").map(Number);
    const knot = e.subs[s!]?.knots[k!];
    if (knot) moveKnot(knot, dx, dy);
  }
}

function deleteSelection(e: Edit, whole: boolean): boolean {
  if (!e.selected.size) return false;
  if (whole) {
    const drop = new Set(selectedSubpaths(e));
    e.subs = e.subs.filter((_, i) => !drop.has(i));
  } else {
    const byS = new Map<number, number[]>();
    for (const key of e.selected) {
      const [s, k] = key.split(":").map(Number);
      byS.set(s!, [...(byS.get(s!) ?? []), k!]);
    }
    for (const [s, ks] of byS) {
      const sub = e.subs[s];
      if (!sub) continue;
      for (const k of ks.sort((a, b) => b - a)) sub.knots.splice(k, 1);
      if (sub.knots.length < 3) sub.closed = false;
    }
    e.subs = e.subs.filter((s) => s.knots.length > 0);
  }
  e.selected = new Set();
  return true;
}

/** Ctrl+Enter: loads the edited path as a selection. */
export function loadAsSelection(ctx: ToolContext): boolean {
  const d = useDocs.getState().docs[ctx.doc];
  const t = d ? editTarget(d) : null;
  if (!t) return false;
  void runOn(ctx.doc, { cmd: "path-to-selection", source: t });
  return true;
}

/** Path Selection: changes the operation of the selected subpaths. */
export function setSelectedOp(doc: number, op: PathOp): boolean {
  const e = edit;
  if (!e || e.doc !== doc || !e.selected.size) return false;
  for (const s of selectedSubpaths(e)) e.subs[s]!.op = op;
  commit(e);
  return true;
}

function makeSelectTool(id: "path-select" | "direct-select"): Tool {
  const whole = id === "path-select";
  return {
    id,
    cursor: () => "default",
    down(ev: ToolEvent, ctx) {
      const e = current(ctx);
      if (!e) return;
      const before = cloneSubpaths(e.subs);
      if (whole) {
        const s = pickSubpath(ctx, e, ev.screen);
        if (s === null) {
          if (!ev.shift) e.selected = new Set();
          ctx.redraw();
          return;
        }
        const key = String(s);
        if (ev.shift) {
          if (e.selected.has(key)) e.selected.delete(key);
          else e.selected.add(key);
        } else if (!e.selected.has(key)) e.selected = new Set([key]);
        if (ev.alt && e.selected.has(key)) {
          // Alt-drag moves a copy.
          const copies = cloneSubpaths(selectedSubpaths(e).map((i) => e.subs[i]!));
          const first = e.subs.length;
          e.subs.push(...copies);
          e.selected = new Set(copies.map((_, i) => String(first + i)));
        }
        drag = { start: ev.doc, last: ev.doc, moved: false, what: { kind: "selection" }, before };
        ctx.redraw();
        return;
      }
      const p = pickPart(ctx, e, ev.screen, true);
      if (!p) {
        if (!ev.shift) e.selected = new Set();
        ctx.redraw();
        return;
      }
      if (p.kind === "handle") {
        const knot = e.subs[p.s]!.knots[p.k]!;
        drag = { start: ev.doc, last: ev.doc, moved: false, what: { kind: "handle", knot, which: p.which, free: ev.alt }, before };
        return;
      }
      if (p.kind === "anchor") {
        const key = `${p.s}:${p.k}`;
        const knot = e.subs[p.s]!.knots[p.k]!;
        if (ev.alt) {
          // Alt-click makes a corner point; Alt-drag pulls out new handles.
          e.selected = new Set([key]);
          drag = { start: ev.doc, last: ev.doc, moved: false, what: { kind: "new-handles", knot }, before };
          ctx.redraw();
          return;
        }
        if (ev.shift) {
          if (e.selected.has(key)) e.selected.delete(key);
          else e.selected.add(key);
        } else if (!e.selected.has(key)) e.selected = new Set([key]);
      } else {
        // A segment selects (and moves) its two anchors.
        const sub = e.subs[p.s]!;
        const keys = [`${p.s}:${p.i}`, `${p.s}:${(p.i + 1) % sub.knots.length}`];
        if (!ev.shift) e.selected = new Set(keys);
        else keys.forEach((k) => e.selected.add(k));
      }
      drag = { start: ev.doc, last: ev.doc, moved: false, what: { kind: "selection" }, before };
      ctx.redraw();
    },
    drag(ev, ctx) {
      const e = edit;
      if (!drag || !e) return;
      const dx = ev.doc.x - drag.last.x;
      const dy = ev.doc.y - drag.last.y;
      if (!drag.moved && distance(ctx.toScreen(drag.start), ev.screen) < 3) return;
      drag.moved = true;
      const w = drag.what;
      if (w.kind === "selection") moveSelection(e, dx, dy, whole);
      else if (w.kind === "handle") dragHandle(w.knot, w.which, ev.doc, w.free || ev.alt);
      else {
        w.knot.hout = ev.doc;
        w.knot.hin = { x: 2 * w.knot.p.x - ev.doc.x, y: 2 * w.knot.p.y - ev.doc.y };
      }
      drag.last = ev.doc;
      ctx.redraw();
    },
    up(_ev, ctx) {
      const d = drag;
      drag = null;
      const e = edit;
      if (!d || !e) return;
      if (!d.moved && d.what.kind === "new-handles") {
        d.what.knot.hin = null;
        d.what.knot.hout = null;
        commit(e);
      } else if (d.moved) commit(e);
      else if (d.before.length !== e.subs.length) e.subs = d.before;
      ctx.redraw();
    },
    key(ev, ctx) {
      const e = current(ctx);
      if (!e) return false;
      if (ev.key === "Enter" && (ev.ctrlKey || ev.metaKey)) {
        loadAsSelection(ctx);
        return true;
      }
      if (ev.key === "Delete" || ev.key === "Backspace") {
        if (!deleteSelection(e, whole)) return false;
        commit(e);
        ctx.redraw();
        return true;
      }
      const step = ev.shiftKey ? 10 : 1;
      const arrows: Record<string, Vec> = { ArrowLeft: { x: -step, y: 0 }, ArrowRight: { x: step, y: 0 }, ArrowUp: { x: 0, y: -step }, ArrowDown: { x: 0, y: step } };
      const a = arrows[ev.key];
      if (a && e.selected.size) {
        moveSelection(e, a.x, a.y, whole);
        commit(e);
        ctx.redraw();
        return true;
      }
      if (ev.key === "Escape" && e.selected.size) {
        e.selected = new Set();
        ctx.redraw();
        return true;
      }
      return false;
    },
    deactivate() {
      drag = null;
    },
    overlay(g, ctx) {
      drawActivePath(g, ctx, id);
    },
  };
}

export const pathSelectTool = makeSelectTool("path-select");
export const directSelectTool = makeSelectTool("direct-select");
