import type { LayerId } from "@rasterveil/wasm-bridge";
import { create } from "zustand";
import { engine } from "../engine/client";
import { apply, distance, multiply, rectToQuad, rotate, scale, translate, type Mat2D, type Rect, type Vec } from "../lib/geometry";
import { Preview, run, runOn } from "../state/actions";
import { layerById, useDocs } from "../state/docs";
import { useTools } from "../state/tools";
import { useUi } from "../state/ui";
import { contrastPath, docPoly, handle, label } from "./draw";
import type { Tool, ToolContext, ToolEvent } from "./types";

/** Layers a move/transform applies to: the selection if it contains the active layer. */
export function targetLayers(ctx: ToolContext): LayerId[] {
  const a = ctx.info.activeLayer;
  if (a === null) return [];
  return ctx.info.selectedLayers.includes(a) ? ctx.info.selectedLayers : [a];
}

// ------------------------------------------------------------------ guides

function guideAt(ctx: ToolContext, e: ToolEvent): number | null {
  if (!useUi.getState().showGuides) return null;
  let best: number | null = null;
  let bestD = 5;
  ctx.info.guides.forEach((g, i) => {
    const s = ctx.toScreen(g.horizontal ? { x: e.doc.x, y: g.position } : { x: g.position, y: e.doc.y });
    const d = distance(s, e.screen);
    if (d < bestD) {
      bestD = d;
      best = i;
    }
  });
  return best;
}

let guideDrag: { index: number; horizontal: boolean; pos: number } | null = null;

export function startGuideDrag(horizontal: boolean, pos: number, index = -1): void {
  guideDrag = { index, horizontal, pos };
}

export function guidePreview(): { horizontal: boolean; pos: number } | null {
  return guideDrag ? { horizontal: guideDrag.horizontal, pos: guideDrag.pos } : null;
}

export function dragGuide(e: ToolEvent, ctx: ToolContext): boolean {
  if (!guideDrag) return false;
  guideDrag.pos = Math.round(guideDrag.horizontal ? e.doc.y : e.doc.x);
  ctx.redraw();
  return true;
}

export async function finishGuideDrag(ctx: ToolContext): Promise<boolean> {
  const g = guideDrag;
  guideDrag = null;
  if (!g) return false;
  ctx.redraw();
  const limit = g.horizontal ? ctx.info.height : ctx.info.width;
  if (g.index >= 0) await runOn(ctx.doc, { cmd: "remove-guide", index: g.index });
  if (g.pos >= 0 && g.pos <= limit) await runOn(ctx.doc, { cmd: "add-guide", horizontal: g.horizontal, position: g.pos });
  return true;
}

// ------------------------------------------------------------------ move

let moveDrag: { start: Vec; preview: Preview | null; ready: Promise<boolean>; ids: LayerId[]; last: [number, number] } | null = null;

export const moveTool: Tool = {
  id: "move",
  cursor: (ctx, e) => {
    if (e && guideAt(ctx, e) !== null) {
      const g = ctx.info.guides[guideAt(ctx, e) ?? 0];
      return g?.horizontal ? "ns-resize" : "ew-resize";
    }
    return "move";
  },
  down(e, ctx) {
    const gi = guideAt(ctx, e);
    if (gi !== null) {
      const g = ctx.info.guides[gi];
      if (g) startGuideDrag(g.horizontal, g.position, gi);
      return;
    }
    const ids = targetLayers(ctx);
    if (ids.length === 0) return;
    const p = new Preview("Move");
    moveDrag = { start: e.doc, preview: p, ready: p.begin(), ids, last: [0, 0] };
  },
  drag(e, ctx) {
    if (dragGuide(e, ctx) || !moveDrag) return;
    let dx = e.doc.x - moveDrag.start.x;
    let dy = e.doc.y - moveDrag.start.y;
    if (e.shift) {
      if (Math.abs(dx) > Math.abs(dy)) dy = 0;
      else dx = 0;
    }
    const d: [number, number] = [Math.round(dx), Math.round(dy)];
    if (d[0] === moveDrag.last[0] && d[1] === moveDrag.last[1]) return;
    moveDrag.last = d;
    const m = moveDrag;
    void m.ready.then((ok) => ok && m.preview?.update({ cmd: "move", ids: m.ids, dx: d[0], dy: d[1] }));
  },
  up(_e, ctx) {
    if (guideDrag) {
      void finishGuideDrag(ctx);
      return;
    }
    const m = moveDrag;
    moveDrag = null;
    if (!m) return;
    void m.ready.then((ok) => {
      if (!ok) return;
      if (m.last[0] === 0 && m.last[1] === 0) void m.preview?.cancel();
      else void m.preview?.commit();
    });
  },
  key(e, ctx) {
    const step = e.shift ? 10 : 1;
    const d: Record<string, [number, number]> = { ArrowLeft: [-step, 0], ArrowRight: [step, 0], ArrowUp: [0, -step], ArrowDown: [0, step] };
    const v = d[e.key];
    if (!v) return false;
    const ids = targetLayers(ctx);
    if (ids.length) void run({ cmd: "move", ids, dx: v[0], dy: v[1] });
    return true;
  },
};

// ------------------------------------------------------------------ transform

type Quad = [Vec, Vec, Vec, Vec];

interface TransformState {
  doc: number;
  ids: LayerId[];
  rect: Rect;
  /** Affine parameters (used until the user distorts a corner). */
  cx: number;
  cy: number;
  sx: number;
  sy: number;
  rot: number;
  /** Free corners after a distort drag. */
  free: Quad | null;
  thumb: { bitmap: ImageBitmap; w: number; h: number } | null;
  hide: Preview | null;
  hideReady: Promise<boolean> | null;
}

interface DragState {
  kind: "move" | "scale" | "rotate" | "distort";
  handle: number;
  start: Vec;
  snapshot: TransformState;
}

let tf: TransformState | null = null;
let tfDrag: DragState | null = null;

/** Mirrors transform parameters for the options bar. */
export const useTransformUi = create<{ active: boolean; sx: number; sy: number; rot: number; free: boolean }>(() => ({ active: false, sx: 1, sy: 1, rot: 0, free: false }));

function sync(): void {
  useTransformUi.setState(tf ? { active: true, sx: tf.sx, sy: tf.sy, rot: tf.rot, free: tf.free !== null } : { active: false, sx: 1, sy: 1, rot: 0, free: false });
}

function affineOf(t: TransformState): Mat2D {
  const rc = { x: t.rect.x + t.rect.w / 2, y: t.rect.y + t.rect.h / 2 };
  return multiply(multiply(multiply(translate(t.cx, t.cy), rotate(t.rot)), scale(t.sx, t.sy)), translate(-rc.x, -rc.y));
}

function quadOf(t: TransformState): Quad {
  if (t.free) return t.free;
  const m = affineOf(t);
  const r = t.rect;
  return [apply(m, { x: r.x, y: r.y }), apply(m, { x: r.x + r.w, y: r.y }), apply(m, { x: r.x + r.w, y: r.y + r.h }), apply(m, { x: r.x, y: r.y + r.h })];
}

function handles(q: Quad): Vec[] {
  const mid = (a: Vec, b: Vec) => ({ x: (a.x + b.x) / 2, y: (a.y + b.y) / 2 });
  return [q[0], q[1], q[2], q[3], mid(q[0], q[1]), mid(q[1], q[2]), mid(q[2], q[3]), mid(q[3], q[0])];
}

function inside(p: Vec, q: readonly Vec[]): boolean {
  let c = false;
  for (let i = 0, j = q.length - 1; i < q.length; j = i++) {
    const a = q[i];
    const b = q[j];
    if (!a || !b) continue;
    if (a.y > p.y !== b.y > p.y && p.x < ((b.x - a.x) * (p.y - a.y)) / (b.y - a.y) + a.x) c = !c;
  }
  return c;
}

function hit(ctx: ToolContext, e: ToolEvent): { kind: DragState["kind"]; handle: number } | null {
  if (!tf) return null;
  const q = quadOf(tf);
  const hs = handles(q).map(ctx.toScreen);
  for (let i = 0; i < hs.length; i++) {
    const h = hs[i];
    if (h && distance(h, e.screen) < 8) return { kind: e.mod && i < 4 ? "distort" : "scale", handle: i };
  }
  const sq = q.map(ctx.toScreen);
  if (inside(e.screen, sq)) return { kind: "move", handle: -1 };
  // Near the box (outside): rotate.
  if (hs.slice(0, 4).some((h) => distance(h, e.screen) < 32)) return { kind: tf.free ? "move" : "rotate", handle: -1 };
  return null;
}

async function loadThumb(doc: number, layer: LayerId): Promise<TransformState["thumb"]> {
  try {
    const t = await engine().call("layer-thumbnail", { doc, layer, size: 512, mask: false });
    const bitmap = await createImageBitmap(new ImageData(t.data, t.width, t.height));
    return { bitmap, w: t.width, h: t.height };
  } catch {
    return null;
  }
}

function boundsOf(ctx: ToolContext, ids: LayerId[], floating: boolean): Rect | null {
  if (floating && ctx.info.selection.bounds) return ctx.info.selection.bounds;
  let r: Rect | null = null;
  for (const id of ids) {
    const b = layerById(ctx.info, id)?.bounds;
    if (!b) continue;
    r = r ? { x: Math.min(r.x, b.x), y: Math.min(r.y, b.y), w: Math.max(r.x + r.w, b.x + b.w) - Math.min(r.x, b.x), h: Math.max(r.y + r.h, b.y + b.h) - Math.min(r.y, b.y) } : { ...b };
  }
  return r;
}

export function startTransform(ctx: ToolContext): boolean {
  if (tf) return true;
  const ids = targetLayers(ctx);
  if (ids.length === 0) {
    useUi.getState().notify("warning", "Select a layer to transform.");
    return false;
  }
  const first = layerById(ctx.info, ids[0]);
  const floating = ctx.info.selection.active && ids.length === 1 && first?.kind === "raster";
  const rect = boundsOf(ctx, ids, floating);
  if (!rect || rect.w <= 0 || rect.h <= 0) {
    useUi.getState().notify("warning", "The layer is empty; there is nothing to transform.");
    return false;
  }
  tf = { doc: ctx.doc, ids, rect, cx: rect.x + rect.w / 2, cy: rect.y + rect.h / 2, sx: 1, sy: 1, rot: 0, free: null, thumb: null, hide: null, hideReady: null };
  if (ids.length === 1 && !floating && first?.visible) {
    const state = tf;
    // Hide the original while the transformed preview is shown.
    const p = new Preview("Free Transform");
    state.hide = p;
    state.hideReady = p.begin().then((ok) => {
      if (ok) p.update({ cmd: "set-layer-props", id: ids[0] ?? 0, props: { visible: false } });
      return ok;
    });
    void loadThumb(ctx.doc, ids[0] ?? 0).then((t) => {
      if (tf === state) {
        state.thumb = t;
        ctx.redraw();
      }
    });
  }
  sync();
  ctx.redraw();
  return true;
}

export async function commitTransform(): Promise<void> {
  const t = tf;
  tf = null;
  tfDrag = null;
  sync();
  if (!t) return;
  const q = quadOf(t);
  const identity = !t.free && Math.abs(t.sx - 1) < 1e-9 && Math.abs(t.sy - 1) < 1e-9 && Math.abs(t.rot) < 1e-9 && Math.abs(t.cx - (t.rect.x + t.rect.w / 2)) < 1e-9 && Math.abs(t.cy - (t.rect.y + t.rect.h / 2)) < 1e-9;
  const matrix = rectToQuad(t.rect, q);
  const filter = "bicubic" as const;
  if (t.hide) {
    const ok = await t.hideReady;
    if (!ok) return;
    if (identity) await t.hide.cancel();
    else {
      t.hide.update({ cmd: "transform", ids: t.ids, matrix, filter });
      await t.hide.commit();
    }
  } else if (!identity) {
    await runOn(t.doc, { cmd: "transform", ids: t.ids, matrix, filter }, { busy: "Transforming…" });
  }
  t.thumb?.bitmap.close();
}

export async function cancelTransform(): Promise<void> {
  const t = tf;
  tf = null;
  tfDrag = null;
  sync();
  if (!t) return;
  if (t.hide && (await t.hideReady)) await t.hide.cancel();
  t.thumb?.bitmap.close();
}

/** Numeric edits from the options bar. */
export function setTransformParams(p: Partial<{ sx: number; sy: number; rot: number }>, redraw: () => void): void {
  if (!tf || tf.free) return;
  Object.assign(tf, p);
  sync();
  redraw();
}

export function transformActive(): boolean {
  return tf !== null;
}

const CURSORS = ["nwse-resize", "nesw-resize", "nwse-resize", "nesw-resize", "ns-resize", "ew-resize", "ns-resize", "ew-resize"];

export const transformTool: Tool = {
  id: "transform",
  cursor(ctx, e) {
    if (!e) return "default";
    const h = hit(ctx, e);
    if (!h) return "default";
    if (h.kind === "move") return "move";
    if (h.kind === "rotate") return "alias";
    if (h.kind === "distort") return "crosshair";
    return CURSORS[h.handle] ?? "default";
  },
  activate(ctx) {
    if (!startTransform(ctx)) useTools.getState().setTool("move");
  },
  down(e, ctx) {
    if (!tf) {
      startTransform(ctx);
      return;
    }
    if (e.detail >= 2 && hit(ctx, e)?.kind === "move") {
      void commitTransform().then(() => useTools.getState().setTool("move"));
      return;
    }
    const h = hit(ctx, e);
    if (!h) return;
    tfDrag = { ...h, start: e.doc, snapshot: { ...tf, free: tf.free ? ([...tf.free] as Quad) : null } };
  },
  drag(e, ctx) {
    if (!tf || !tfDrag) return;
    const s = tfDrag.snapshot;
    const d = { x: e.doc.x - tfDrag.start.x, y: e.doc.y - tfDrag.start.y };
    if (tfDrag.kind === "move") {
      if (s.free) tf.free = s.free.map((p) => ({ x: p.x + d.x, y: p.y + d.y })) as Quad;
      else {
        tf.cx = s.cx + d.x;
        tf.cy = s.cy + d.y;
      }
    } else if (tfDrag.kind === "distort" || (tfDrag.kind === "scale" && s.free)) {
      const q = ([...quadOf(s)] as Quad).map((p) => ({ ...p })) as Quad;
      const i = tfDrag.handle;
      const move = (k: number) => {
        const p = q[k];
        if (p) q[k] = { x: p.x + d.x, y: p.y + d.y };
      };
      if (i < 4) move(i);
      else {
        move(i - 4);
        move((i - 3) % 4);
      }
      tf.free = q;
    } else if (tfDrag.kind === "rotate") {
      const a0 = Math.atan2(tfDrag.start.y - s.cy, tfDrag.start.x - s.cx);
      const a1 = Math.atan2(e.doc.y - s.cy, e.doc.x - s.cx);
      let r = s.rot + a1 - a0;
      if (e.shift) r = Math.round(r / (Math.PI / 12)) * (Math.PI / 12);
      tf.rot = r;
    } else {
      // Scale in the box's own frame, anchored at the opposite handle
      // (or the center with Alt). Corners keep the aspect ratio unless Shift.
      const i = tfDrag.handle;
      const dirs: [number, number][] = [
        [-1, -1],
        [1, -1],
        [1, 1],
        [-1, 1],
        [0, -1],
        [1, 0],
        [0, 1],
        [-1, 0],
      ];
      const [dx, dy] = dirs[i] ?? [0, 0];
      const hw = (s.rect.w * s.sx) / 2;
      const hh = (s.rect.h * s.sy) / 2;
      const cos = Math.cos(s.rot);
      const sin = Math.sin(s.rot);
      const toLocal = (p: Vec) => ({ x: (p.x - s.cx) * cos + (p.y - s.cy) * sin, y: -(p.x - s.cx) * sin + (p.y - s.cy) * cos });
      const toDoc = (p: Vec) => ({ x: s.cx + p.x * cos - p.y * sin, y: s.cy + p.x * sin + p.y * cos });
      const lp = toLocal(e.doc);
      const anchor = e.alt ? { x: 0, y: 0 } : { x: -dx * hw, y: -dy * hh };
      let w = dx !== 0 ? (lp.x - anchor.x) * dx * (e.alt ? 2 : 1) : s.rect.w * s.sx;
      let h = dy !== 0 ? (lp.y - anchor.y) * dy * (e.alt ? 2 : 1) : s.rect.h * s.sy;
      if (dx !== 0 && dy !== 0 && !e.shift) {
        const f = Math.max(w / (s.rect.w * s.sx), h / (s.rect.h * s.sy));
        w = s.rect.w * s.sx * f;
        h = s.rect.h * s.sy * f;
      }
      const minW = 1 / s.rect.w;
      const minH = 1 / s.rect.h;
      const nsx = Math.sign(w || 1) * Math.max(Math.abs(w / s.rect.w), minW);
      const nsy = Math.sign(h || 1) * Math.max(Math.abs(h / s.rect.h), minH);
      tf.sx = nsx;
      tf.sy = nsy;
      if (!e.alt) {
        const c = { x: anchor.x + (dx * s.rect.w * nsx) / 2, y: anchor.y + (dy * s.rect.h * nsy) / 2 };
        const center = toDoc({ x: dx === 0 ? 0 : c.x, y: dy === 0 ? 0 : c.y });
        tf.cx = center.x;
        tf.cy = center.y;
      }
    }
    sync();
    ctx.redraw();
  },
  up() {
    tfDrag = null;
  },
  key(e) {
    if (!tf) return false;
    if (e.key === "Enter") {
      void commitTransform().then(() => useTools.getState().setTool("move"));
      return true;
    }
    if (e.key === "Escape") {
      void cancelTransform().then(() => useTools.getState().setTool("move"));
      return true;
    }
    return false;
  },
  deactivate() {
    if (tf) void commitTransform();
  },
  overlay(g, ctx) {
    if (!tf || tf.doc !== ctx.doc) return;
    const q = quadOf(tf);
    if (tf.thumb && !tf.free) {
      const m = multiply(multiply(ctx.docToScreen, affineOf(tf)), scale(ctx.info.width / tf.thumb.w, ctx.info.height / tf.thumb.h));
      g.save();
      g.transform(m[0], m[1], m[2], m[3], m[4], m[5]);
      g.imageSmoothingQuality = "high";
      g.drawImage(tf.thumb.bitmap, 0, 0);
      g.restore();
    }
    contrastPath(g, docPoly(ctx, q, true), false);
    for (const h of handles(q)) handle(g, ctx.toScreen(h));
    if (tfDrag) {
      const text = tf.free ? "Distort" : `${Math.round(tf.sx * 100)}% × ${Math.round(tf.sy * 100)}%  ${((tf.rot * 180) / Math.PI).toFixed(1)}°`;
      label(g, ctx.toScreen(q[2]), text);
    }
  },
};
