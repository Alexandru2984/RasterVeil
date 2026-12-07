import { nextZoomStep, zoomAt, type ViewParams, type Vec } from "../lib/geometry";
import type { Tool, ToolContext, ToolEvent } from "./types";

let panStart: { screen: Vec; view: ViewParams } | null = null;

/** Pans so that the document point under `from` follows the pointer. */
export function panBy(ctx: ToolContext, start: { screen: Vec; view: ViewParams }, now: Vec): void {
  const dx = now.x - start.screen.x;
  const dy = now.y - start.screen.y;
  const v = start.view;
  const c = Math.cos(-v.rotation);
  const s = Math.sin(-v.rotation);
  const ux = (dx * c - dy * s) / v.zoom;
  const uy = (dx * s + dy * c) / v.zoom;
  ctx.setView({ ...v, cx: v.cx - ux, cy: v.cy - uy });
}

export const handTool: Tool = {
  id: "hand",
  cursor: () => (panStart ? "grabbing" : "grab"),
  down(e, ctx) {
    panStart = { screen: e.screen, view: ctx.view };
  },
  drag(e, ctx) {
    if (panStart) panBy(ctx, panStart, e.screen);
  },
  up() {
    panStart = null;
  },
};

let zoomDrag: { screen: Vec; view: ViewParams; moved: boolean } | null = null;

export const zoomTool: Tool = {
  id: "zoom",
  cursor: (_ctx, at) => (at?.alt ? "zoom-out" : "zoom-in"),
  down(e, ctx) {
    zoomDrag = { screen: e.screen, view: ctx.view, moved: false };
  },
  drag(e, ctx) {
    if (!zoomDrag) return;
    const dx = e.screen.x - zoomDrag.screen.x;
    if (Math.abs(dx) > 3) zoomDrag.moved = true;
    if (zoomDrag.moved) ctx.setView(zoomAt(zoomDrag.view, Math.exp(dx / 150), zoomDrag.screen, ctx.width, ctx.height));
  },
  up(e: ToolEvent, ctx) {
    if (zoomDrag && !zoomDrag.moved) {
      const z = nextZoomStep(ctx.view.zoom, e.alt ? -1 : 1);
      ctx.setView(zoomAt(ctx.view, z / ctx.view.zoom, e.screen, ctx.width, ctx.height));
    }
    zoomDrag = null;
  },
};
