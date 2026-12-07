import { create } from "zustand";
import { distance, rectFrom, type Rect, type Vec } from "../lib/geometry";
import { runOn } from "../state/actions";
import { useTools } from "../state/tools";
import { contrastPath, docPoly, docRectPoints, handle, label } from "./draw";
import type { Tool, ToolContext, ToolEvent } from "./types";

let crop: { doc: number; rect: Rect } | null = null;
let drag: { kind: "new" | "move" | number; start: Vec; rect: Rect } | null = null;

export const useCropUi = create<{ active: boolean; w: number; h: number }>(() => ({ active: false, w: 0, h: 0 }));

function sync(): void {
  useCropUi.setState(crop ? { active: true, w: Math.round(crop.rect.w), h: Math.round(crop.rect.h) } : { active: false, w: 0, h: 0 });
}

function handlePoints(r: Rect): Vec[] {
  return [
    { x: r.x, y: r.y },
    { x: r.x + r.w / 2, y: r.y },
    { x: r.x + r.w, y: r.y },
    { x: r.x + r.w, y: r.y + r.h / 2 },
    { x: r.x + r.w, y: r.y + r.h },
    { x: r.x + r.w / 2, y: r.y + r.h },
    { x: r.x, y: r.y + r.h },
    { x: r.x, y: r.y + r.h / 2 },
  ];
}

function hitHandle(ctx: ToolContext, e: ToolEvent): number | null {
  if (!crop) return null;
  const hs = handlePoints(crop.rect);
  for (let i = 0; i < hs.length; i++) {
    const h = hs[i];
    if (h && distance(ctx.toScreen(h), e.screen) < 9) return i;
  }
  return null;
}

function insideRect(p: Vec, r: Rect): boolean {
  return p.x >= r.x && p.y >= r.y && p.x <= r.x + r.w && p.y <= r.y + r.h;
}

function withRatio(r: Rect, anchor: Vec): Rect {
  const ratio = useTools.getState().options.crop.ratio;
  if (!ratio) return r;
  const w = Math.max(r.w, r.h * ratio);
  const h = w / ratio;
  const x = r.x < anchor.x ? anchor.x - w : anchor.x;
  const y = r.y < anchor.y ? anchor.y - h : anchor.y;
  return { x, y, w, h };
}

export async function commitCrop(): Promise<void> {
  const c = crop;
  crop = null;
  drag = null;
  sync();
  if (!c) return;
  const x = Math.round(c.rect.x);
  const y = Math.round(c.rect.y);
  const w = Math.round(c.rect.x + c.rect.w) - x;
  const h = Math.round(c.rect.y + c.rect.h) - y;
  if (w < 1 || h < 1) return;
  await runOn(c.doc, { cmd: "crop", rect: { x, y, w, h }, delete_cropped: useTools.getState().options.crop.deleteCropped }, { busy: "Cropping…" });
}

export function cancelCrop(ctx?: ToolContext | null): void {
  crop = null;
  drag = null;
  sync();
  ctx?.redraw();
}

const CURSORS = ["nwse-resize", "ns-resize", "nesw-resize", "ew-resize", "nwse-resize", "ns-resize", "nesw-resize", "ew-resize"];

export const cropTool: Tool = {
  id: "crop",
  cursor(ctx, e) {
    if (!e || !crop) return "crosshair";
    const h = hitHandle(ctx, e);
    if (h !== null) return CURSORS[h] ?? "crosshair";
    return insideRect(e.doc, crop.rect) ? "move" : "crosshair";
  },
  activate(ctx) {
    crop = { doc: ctx.doc, rect: { x: 0, y: 0, w: ctx.info.width, h: ctx.info.height } };
    sync();
    ctx.redraw();
  },
  down(e, ctx) {
    if (!crop || crop.doc !== ctx.doc) crop = { doc: ctx.doc, rect: { x: 0, y: 0, w: ctx.info.width, h: ctx.info.height } };
    if (e.detail >= 2 && insideRect(e.doc, crop.rect)) {
      void commitCrop();
      return;
    }
    const h = hitHandle(ctx, e);
    if (h !== null) drag = { kind: h, start: e.doc, rect: { ...crop.rect } };
    else if (insideRect(e.doc, crop.rect)) drag = { kind: "move", start: e.doc, rect: { ...crop.rect } };
    else drag = { kind: "new", start: e.doc, rect: { ...crop.rect } };
  },
  drag(e, ctx) {
    if (!crop || !drag) return;
    const d = { x: e.doc.x - drag.start.x, y: e.doc.y - drag.start.y };
    const r = drag.rect;
    if (drag.kind === "new") crop.rect = withRatio(rectFrom(drag.start, e.doc), drag.start);
    else if (drag.kind === "move") crop.rect = { ...r, x: r.x + d.x, y: r.y + d.y };
    else {
      let x0 = r.x;
      let y0 = r.y;
      let x1 = r.x + r.w;
      let y1 = r.y + r.h;
      const i = drag.kind;
      if (i === 0 || i === 6 || i === 7) x0 += d.x;
      if (i === 2 || i === 3 || i === 4) x1 += d.x;
      if (i === 0 || i === 1 || i === 2) y0 += d.y;
      if (i === 4 || i === 5 || i === 6) y1 += d.y;
      const nr = rectFrom({ x: x0, y: y0 }, { x: x1, y: y1 });
      const anchor = { x: i === 0 || i === 6 || i === 7 ? r.x + r.w : r.x, y: i === 0 || i === 1 || i === 2 ? r.y + r.h : r.y };
      crop.rect = i % 2 === 0 ? withRatio(nr, anchor) : nr;
    }
    sync();
    ctx.redraw();
  },
  up() {
    drag = null;
  },
  key(e, ctx) {
    if (!crop) return false;
    if (e.key === "Enter") {
      void commitCrop();
      return true;
    }
    if (e.key === "Escape") {
      cancelCrop(ctx);
      return true;
    }
    return false;
  },
  deactivate(ctx) {
    cancelCrop(ctx);
  },
  overlay(g, ctx) {
    if (!crop || crop.doc !== ctx.doc) return;
    const r = crop.rect;
    // Dim everything outside the crop rectangle.
    const outer = new Path2D();
    outer.rect(-1e5, -1e5, 2e5, 2e5);
    const inner = docPoly(ctx, docRectPoints(r.x, r.y, r.w, r.h), true);
    outer.addPath(inner);
    g.save();
    g.fillStyle = "rgba(0,0,0,0.5)";
    g.fill(outer, "evenodd");
    g.restore();
    contrastPath(g, inner, false);
    // Rule-of-thirds guides.
    const thirds = new Path2D();
    for (const t of [1 / 3, 2 / 3]) {
      const a = ctx.toScreen({ x: r.x + r.w * t, y: r.y });
      const b = ctx.toScreen({ x: r.x + r.w * t, y: r.y + r.h });
      const c = ctx.toScreen({ x: r.x, y: r.y + r.h * t });
      const d = ctx.toScreen({ x: r.x + r.w, y: r.y + r.h * t });
      thirds.moveTo(a.x, a.y);
      thirds.lineTo(b.x, b.y);
      thirds.moveTo(c.x, c.y);
      thirds.lineTo(d.x, d.y);
    }
    g.save();
    g.strokeStyle = "rgba(255,255,255,0.35)";
    g.stroke(thirds);
    g.restore();
    for (const h of handlePoints(r)) handle(g, ctx.toScreen(h));
    if (drag) label(g, ctx.toScreen({ x: r.x + r.w, y: r.y + r.h }), `${Math.round(r.w)} × ${Math.round(r.h)} px`);
  },
};
