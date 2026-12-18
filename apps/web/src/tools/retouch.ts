import { create } from "zustand";
import { distance, type Vec } from "../lib/geometry";
import { run, runOn } from "../state/actions";
import { activeLayer } from "../state/docs";
import { useTools } from "../state/tools";
import { useUi } from "../state/ui";
import { circle, contrastPath, docPoly, docRectPoints } from "./draw";
import type { Tool, ToolContext } from "./types";

// ------------------------------------------------------------------ patch

let patchLasso: Vec[] | null = null;
let patchDrag: { start: Vec; end: Vec } | null = null;

function inSelectionBounds(ctx: ToolContext, p: Vec): boolean {
  const b = ctx.info.selection.bounds;
  return !!b && ctx.info.selection.active && p.x >= b.x && p.y >= b.y && p.x <= b.x + b.w && p.y <= b.y + b.h;
}

export const patchTool: Tool = {
  id: "patch",
  cursor: (ctx, e) => (e && inSelectionBounds(ctx, e.doc) ? "move" : "crosshair"),
  down(e, ctx) {
    if (inSelectionBounds(ctx, e.doc)) patchDrag = { start: e.doc, end: e.doc };
    else patchLasso = [e.doc];
  },
  drag(e, ctx, batch) {
    if (patchDrag) patchDrag.end = e.doc;
    else if (patchLasso) for (const b of batch) if (distance(patchLasso.at(-1) ?? b.doc, b.doc) * ctx.view.zoom >= 1.5) patchLasso.push(b.doc);
    ctx.redraw();
  },
  up(_e, ctx) {
    const lasso = patchLasso;
    const drag = patchDrag;
    patchLasso = null;
    patchDrag = null;
    ctx.redraw();
    if (lasso && lasso.length > 2) {
      void run({ cmd: "select", shape: { type: "polygon", points: lasso.map((p) => [p.x, p.y]) }, mode: "replace", anti_alias: true, feather: 0 });
      return;
    }
    if (!drag) return;
    const dx = Math.round(drag.end.x - drag.start.x);
    const dy = Math.round(drag.end.y - drag.start.y);
    if (dx === 0 && dy === 0) return;
    const layer = activeLayer(ctx.info);
    if (!layer || layer.kind !== "raster") {
      useUi.getState().notify("warning", "The Patch tool works on raster layers.");
      return;
    }
    void run({ cmd: "patch", id: layer.id, dx, dy }, { busy: "Patching…" });
  },
  overlay(g, ctx) {
    if (patchLasso) contrastPath(g, docPoly(ctx, patchLasso, false));
    const b = ctx.info.selection.bounds;
    if (patchDrag && b) {
      const dx = patchDrag.end.x - patchDrag.start.x;
      const dy = patchDrag.end.y - patchDrag.start.y;
      contrastPath(g, docPoly(ctx, docRectPoints(b.x + dx, b.y + dy, b.w, b.h), true));
    }
  },
};

// ------------------------------------------------------------------ content-aware move

let caMoveLasso: Vec[] | null = null;
let caMoveDrag: { start: Vec; end: Vec } | null = null;

export const contentAwareMoveTool: Tool = {
  id: "content-aware-move",
  cursor: (ctx, e) => (e && inSelectionBounds(ctx, e.doc) ? "move" : "crosshair"),
  down(e, ctx) {
    if (inSelectionBounds(ctx, e.doc)) caMoveDrag = { start: e.doc, end: e.doc };
    else caMoveLasso = [e.doc];
  },
  drag(e, ctx, batch) {
    if (caMoveDrag) caMoveDrag.end = e.doc;
    else if (caMoveLasso) for (const b of batch) if (distance(caMoveLasso.at(-1) ?? b.doc, b.doc) * ctx.view.zoom >= 1.5) caMoveLasso.push(b.doc);
    ctx.redraw();
  },
  up(_e, ctx) {
    const lasso = caMoveLasso;
    const drag = caMoveDrag;
    caMoveLasso = null;
    caMoveDrag = null;
    ctx.redraw();
    if (lasso && lasso.length > 2) {
      void run({ cmd: "select", shape: { type: "polygon", points: lasso.map((p) => [p.x, p.y]) }, mode: "replace", anti_alias: true, feather: 0 });
      return;
    }
    if (!drag) return;
    const dx = Math.round(drag.end.x - drag.start.x);
    const dy = Math.round(drag.end.y - drag.start.y);
    if (dx === 0 && dy === 0) return;
    const layer = activeLayer(ctx.info);
    if (!layer || layer.kind !== "raster") {
      useUi.getState().notify("warning", "Content-Aware Move works on raster layers.");
      return;
    }
    const o = useTools.getState().options.contentAwareMove;
    void run(
      {
        cmd: "content-aware-move",
        id: layer.id,
        dx,
        dy,
        options: {
          mode: o.mode,
          structure: o.structure,
          color: o.color,
          sample_all_layers: o.sampleAllLayers,
        },
      },
      { busy: o.mode === "extend" ? "Extending…" : "Moving…" },
    );
  },
  overlay(g, ctx) {
    if (caMoveLasso) contrastPath(g, docPoly(ctx, caMoveLasso, false));
    const b = ctx.info.selection.bounds;
    if (caMoveDrag && b) {
      const dx = caMoveDrag.end.x - caMoveDrag.start.x;
      const dy = caMoveDrag.end.y - caMoveDrag.start.y;
      contrastPath(g, docPoly(ctx, docRectPoints(b.x + dx, b.y + dy, b.w, b.h), true));
    }
  },
};

// ------------------------------------------------------------------ liquify

export const useLiquifyUi = create<{ active: boolean }>(() => ({ active: false }));

let liquifyDoc: number | null = null;
let last: Vec | null = null;
let hover: Vec | null = null;

export async function beginLiquify(ctx: ToolContext): Promise<boolean> {
  if (liquifyDoc !== null) return true;
  const layer = activeLayer(ctx.info);
  if (!layer || layer.kind !== "raster") {
    useUi.getState().notify("warning", "Liquify works on raster layers. Rasterize or select a pixel layer first.");
    return false;
  }
  const r = await runOn(ctx.doc, { cmd: "liquify-begin", layer: layer.id });
  if (!r) return false;
  liquifyDoc = ctx.doc;
  useLiquifyUi.setState({ active: true });
  return true;
}

export async function endLiquify(commit: boolean): Promise<void> {
  const doc = liquifyDoc;
  liquifyDoc = null;
  last = null;
  useLiquifyUi.setState({ active: false });
  if (doc !== null) await runOn(doc, { cmd: commit ? "liquify-commit" : "liquify-cancel" }, { busy: commit ? "Applying liquify…" : undefined });
}

export async function resetLiquify(): Promise<void> {
  if (liquifyDoc !== null) await runOn(liquifyDoc, { cmd: "liquify-reset" });
}

function dab(p: Vec, pressure: number): void {
  if (liquifyDoc === null) return;
  const o = useTools.getState().options.liquify;
  void runOn(liquifyDoc, { cmd: "liquify-dab", tool: o.tool, x: p.x, y: p.y, brush: { size: o.size, density: o.density, rate: o.rate, pressure: o.pressure * pressure } }, { quiet: true, silent: true });
}

export const liquifyTool: Tool = {
  id: "liquify",
  cursor: () => "none",
  activate(ctx) {
    void beginLiquify(ctx).then((ok) => {
      if (!ok) useTools.getState().setTool("move");
    });
  },
  down(e) {
    if (liquifyDoc === null) return;
    last = e.doc;
    dab(e.doc, e.pointerType === "mouse" ? 1 : e.pressure);
  },
  drag(e, ctx) {
    hover = e.doc;
    if (liquifyDoc === null || !last) return;
    const spacing = Math.max(1, useTools.getState().options.liquify.size * 0.12);
    let d = distance(last, e.doc);
    while (d >= spacing) {
      const t = spacing / d;
      last = { x: last.x + (e.doc.x - last.x) * t, y: last.y + (e.doc.y - last.y) * t };
      dab(last, e.pointerType === "mouse" ? 1 : e.pressure);
      d = distance(last, e.doc);
    }
    ctx.redraw();
  },
  up() {
    last = null;
    if (liquifyDoc !== null) void runOn(liquifyDoc, { cmd: "liquify-end-stroke" }, { quiet: true, silent: true });
  },
  hover(e, ctx) {
    hover = e.doc;
    ctx.redraw();
  },
  key(e) {
    if (liquifyDoc === null) return false;
    if (e.key === "Enter") {
      void endLiquify(true).then(() => useTools.getState().setTool("move"));
      return true;
    }
    if (e.key === "Escape") {
      void endLiquify(false).then(() => useTools.getState().setTool("move"));
      return true;
    }
    return false;
  },
  deactivate() {
    if (liquifyDoc !== null) void endLiquify(true);
    hover = null;
  },
  overlay(g, ctx) {
    if (hover) circle(g, ctx.toScreen(hover), (useTools.getState().options.liquify.size / 2) * ctx.view.zoom);
  },
};
