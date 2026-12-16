import type { Artboard, IRect, LayerInfo } from "@rasterveil/wasm-bridge";
import type { Vec } from "../lib/geometry";
import { run, runOn } from "../state/actions";
import { contrastPath, docPoly, docRectPoints, label } from "./draw";
import type { Tool, ToolContext, ToolEvent } from "./types";

export const DEFAULT_ARTBOARD_BACKGROUND = { r: 1, g: 1, b: 1, a: 1 };

type Board = LayerInfo & { artboard: Artboard };
type Tree = { root: number[]; layers: LayerInfo[] };

/** Artboards of the document (always top-level groups), top to bottom of the Layers panel. */
export function artboardLayers(info: Tree): Board[] {
  const byId = new Map(info.layers.map((l) => [l.id, l]));
  return [...info.root]
    .reverse()
    .map((id) => byId.get(id))
    .filter((l): l is Board => !!l && l.artboard !== null);
}

/** The artboard under a document point, topmost first. */
export function artboardAt(info: Tree, p: Vec): Board | null {
  return artboardLayers(info).find(({ artboard: { rect: r } }) => p.x >= r.x && p.y >= r.y && p.x < r.x + r.w && p.y < r.y + r.h) ?? null;
}

/** Where a new artboard of this size goes: right of the others, 100 px apart (or at the origin). */
export function nextArtboardRect(info: Tree, w: number, h: number): IRect {
  const boards = artboardLayers(info);
  if (!boards.length) return { x: 0, y: 0, w, h };
  const right = Math.max(...boards.map((b) => b.artboard.rect.x + b.artboard.rect.w));
  const top = Math.min(...boards.map((b) => b.artboard.rect.y));
  return { x: right + 100, y: Math.max(0, top), w, h };
}

/** Artboard outlines and names, drawn under the tool overlay. */
export function drawArtboards(g: CanvasRenderingContext2D, ctx: ToolContext): void {
  const boards = artboardLayers(ctx.info);
  if (!boards.length) return;
  g.save();
  for (const b of boards) {
    const r = b.artboard.rect;
    const active = ctx.info.activeLayer === b.id;
    const outline = docPoly(ctx, docRectPoints(r.x, r.y, r.w, r.h), true);
    g.strokeStyle = active ? "rgba(60, 150, 255, 0.95)" : "rgba(160, 160, 160, 0.8)";
    g.lineWidth = active ? 2 : 1;
    g.stroke(outline);
    const at = ctx.toScreen({ x: r.x, y: r.y });
    g.font = "11px system-ui, sans-serif";
    g.fillStyle = active ? "#cfe3ff" : "#a8adb4";
    g.fillText(b.name, at.x, at.y - 5);
  }
  g.restore();
}

let drag: { start: Vec; end: Vec } | null = null;

function dragRect(): IRect | null {
  if (!drag) return null;
  const x0 = Math.max(0, Math.round(Math.min(drag.start.x, drag.end.x)));
  const y0 = Math.max(0, Math.round(Math.min(drag.start.y, drag.end.y)));
  const x1 = Math.round(Math.max(drag.start.x, drag.end.x));
  const y1 = Math.round(Math.max(drag.start.y, drag.end.y));
  return x1 - x0 >= 1 && y1 - y0 >= 1 ? { x: x0, y: y0, w: x1 - x0, h: y1 - y0 } : null;
}

/**
 * Artboard tool: dragging draws a new artboard (the canvas grows to hold
 * it); clicking an artboard makes it the active layer.
 */
export const artboardTool: Tool = {
  id: "artboard",
  cursor: () => "crosshair",
  down(e: ToolEvent, ctx: ToolContext) {
    if (ctx.info.session !== "none") return;
    drag = { start: e.doc, end: e.doc };
  },
  drag(e: ToolEvent, ctx: ToolContext) {
    if (!drag) return;
    drag.end = e.doc;
    ctx.redraw();
  },
  up(e: ToolEvent, ctx: ToolContext) {
    if (!drag) return;
    drag.end = e.doc;
    const rect = dragRect();
    const moved = Math.hypot(ctx.toScreen(drag.start).x - e.screen.x, ctx.toScreen(drag.start).y - e.screen.y) > 3;
    drag = null;
    ctx.redraw();
    if (rect && moved) {
      void runOn(ctx.doc, { cmd: "new-artboard", artboard: { rect, background: DEFAULT_ARTBOARD_BACKGROUND } });
      return;
    }
    const hit = artboardAt(ctx.info, e.doc);
    if (hit) void run({ cmd: "set-active-layer", id: hit.id }).then(() => run({ cmd: "set-selected-layers", ids: [hit.id] }));
  },
  deactivate() {
    drag = null;
  },
  overlay(g: CanvasRenderingContext2D, ctx: ToolContext) {
    const r = dragRect();
    if (!r) return;
    contrastPath(g, docPoly(ctx, docRectPoints(r.x, r.y, r.w, r.h), true));
    label(g, ctx.toScreen({ x: r.x + r.w, y: r.y + r.h }), `${r.w} × ${r.h}`);
  },
};
