import type { CombineMode, QuickSelectOptions } from "@rasterveil/wasm-bridge";
import { constrainSquare, distance, rectFrom, type Vec } from "../lib/geometry";
import { run, runOn } from "../state/actions";
import { useTools } from "../state/tools";
import { circle, contrastPath, crosshair, docEllipse, docPoly, docRectPoints, handle, label } from "./draw";
import type { Tool, ToolContext, ToolEvent } from "./types";

/** Selection mode from modifiers at pointer-down, else the option value. */
export function modeFor(e: ToolEvent, fallback: CombineMode, hasSelection: boolean): CombineMode {
  if (!hasSelection) return fallback === "subtract" || fallback === "intersect" ? "replace" : fallback;
  if (e.shift && e.alt) return "intersect";
  if (e.shift) return "add";
  if (e.alt) return "subtract";
  return fallback;
}

function modeCursor(e: ToolEvent | null): string {
  return e && (e.shift || e.alt) ? "copy" : "crosshair";
}

// ------------------------------------------------------------------ marquee

interface MarqueeDrag {
  start: Vec;
  end: Vec;
  mode: CombineMode;
  ellipse: boolean;
}

let marquee: MarqueeDrag | null = null;

function marqueeRect(d: MarqueeDrag, e: { shift: boolean; alt: boolean }): { x: number; y: number; w: number; h: number } {
  const ratio = useTools.getState().options.marquee.fixedRatio;
  let end = d.end;
  // While dragging, Shift constrains to a square only when it was not used
  // to pick the Add mode at pointer-down.
  if (ratio) {
    const dx = end.x - d.start.x;
    const dy = end.y - d.start.y;
    const w = Math.max(Math.abs(dx), Math.abs(dy) * ratio);
    end = { x: d.start.x + Math.sign(dx || 1) * w, y: d.start.y + (Math.sign(dy || 1) * w) / ratio };
  } else if (e.shift && d.mode !== "add") end = constrainSquare(d.start, end);
  if (e.alt && d.mode !== "subtract") {
    const w = Math.abs(end.x - d.start.x);
    const h = Math.abs(end.y - d.start.y);
    return { x: d.start.x - w, y: d.start.y - h, w: 2 * w, h: 2 * h };
  }
  return rectFrom(d.start, end);
}

let lastMods = { shift: false, alt: false };

function makeMarquee(id: "marquee-rect" | "marquee-ellipse"): Tool {
  const ellipse = id === "marquee-ellipse";
  return {
    id,
    cursor: (_c, e) => modeCursor(e),
    down(e, ctx) {
      const o = useTools.getState().options.marquee;
      marquee = { start: e.doc, end: e.doc, mode: modeFor(e, o.mode, ctx.info.selection.active), ellipse };
      lastMods = { shift: false, alt: false };
    },
    drag(e, ctx) {
      if (!marquee) return;
      marquee.end = e.doc;
      lastMods = { shift: e.shift, alt: e.alt };
      ctx.redraw();
    },
    up(e, ctx) {
      const d = marquee;
      marquee = null;
      ctx.redraw();
      if (!d) return;
      const r = marqueeRect(d, { shift: e.shift, alt: e.alt });
      const o = useTools.getState().options.marquee;
      if (r.w * ctx.view.zoom < 2 || r.h * ctx.view.zoom < 2) {
        if (d.mode === "replace" && ctx.info.selection.active) void run({ cmd: "deselect" });
        return;
      }
      void run({ cmd: "select", shape: { type: ellipse ? "ellipse" : "rect", x: r.x, y: r.y, w: r.w, h: r.h }, mode: d.mode, anti_alias: ellipse ? o.antiAlias : false, feather: o.feather });
    },
    key(e, ctx) {
      if (e.key === "Escape" && marquee) {
        marquee = null;
        ctx.redraw();
        return true;
      }
      return false;
    },
    overlay(g, ctx) {
      if (!marquee) return;
      const r = marqueeRect(marquee, lastMods);
      const path = ellipse ? docEllipse(ctx, r.x, r.y, r.w, r.h) : docPoly(ctx, docRectPoints(r.x, r.y, r.w, r.h), true);
      contrastPath(g, path);
      label(g, ctx.toScreen({ x: r.x + r.w, y: r.y + r.h }), `${Math.round(r.w)} × ${Math.round(r.h)} px`);
    },
  };
}

export const marqueeRectTool = makeMarquee("marquee-rect");
export const marqueeEllipseTool = makeMarquee("marquee-ellipse");

// ------------------------------------------------------------------ lasso

let lasso: { points: Vec[]; mode: CombineMode } | null = null;

function commitPolygon(points: Vec[], mode: CombineMode, opts: { feather: number; antiAlias: boolean }): void {
  if (points.length < 3) return;
  void run({ cmd: "select", shape: { type: "polygon", points: points.map((p) => [p.x, p.y]) }, mode, anti_alias: opts.antiAlias, feather: opts.feather });
}

export const lassoTool: Tool = {
  id: "lasso",
  cursor: (_c, e) => modeCursor(e),
  down(e, ctx) {
    lasso = { points: [e.doc], mode: modeFor(e, useTools.getState().options.lasso.mode, ctx.info.selection.active) };
  },
  drag(_e, ctx, batch) {
    if (!lasso) return;
    const minStep = 1.5 / ctx.view.zoom;
    for (const b of batch) {
      const last = lasso.points.at(-1);
      if (!last || distance(last, b.doc) >= minStep) lasso.points.push(b.doc);
    }
    ctx.redraw();
  },
  up(_e, ctx) {
    const l = lasso;
    lasso = null;
    ctx.redraw();
    if (!l) return;
    if (l.points.length < 3) {
      if (l.mode === "replace" && ctx.info.selection.active) void run({ cmd: "deselect" });
      return;
    }
    commitPolygon(l.points, l.mode, useTools.getState().options.lasso);
  },
  overlay(g, ctx) {
    if (lasso) contrastPath(g, docPoly(ctx, lasso.points, false));
  },
};

// ------------------------------------------------------------ polygon lasso

let poly: { points: Vec[]; hover: Vec | null; mode: CombineMode } | null = null;

function closePoly(ctx: ToolContext): void {
  const p = poly;
  poly = null;
  ctx.redraw();
  if (p) commitPolygon(p.points, p.mode, useTools.getState().options.lasso);
}

export const polygonLassoTool: Tool = {
  id: "polygon-lasso",
  cursor: (_c, e) => modeCursor(e),
  down(e, ctx) {
    if (!poly) {
      poly = { points: [e.doc], hover: e.doc, mode: modeFor(e, useTools.getState().options.lasso.mode, ctx.info.selection.active) };
    } else {
      const first = poly.points[0];
      const nearStart = first && distance(ctx.toScreen(first), e.screen) < 8;
      if ((nearStart && poly.points.length > 2) || e.detail >= 2) {
        closePoly(ctx);
        return;
      }
      poly.points.push(e.doc);
    }
    ctx.redraw();
  },
  hover(e, ctx) {
    if (poly) {
      poly.hover = e.doc;
      ctx.redraw();
    }
  },
  key(e, ctx) {
    if (!poly) return false;
    if (e.key === "Enter") {
      closePoly(ctx);
      return true;
    }
    if (e.key === "Escape") {
      poly = null;
      ctx.redraw();
      return true;
    }
    if (e.key === "Backspace" || e.key === "Delete") {
      poly.points.pop();
      if (poly.points.length === 0) poly = null;
      ctx.redraw();
      return true;
    }
    return false;
  },
  deactivate(ctx) {
    poly = null;
    ctx?.redraw();
  },
  overlay(g, ctx) {
    if (!poly) return;
    const pts = poly.hover ? [...poly.points, poly.hover] : poly.points;
    contrastPath(g, docPoly(ctx, pts, false));
    const first = poly.points[0];
    if (first) handle(g, ctx.toScreen(first), 7, "#5b9cf6");
  },
};

// ------------------------------------------------------------------ wand

export const magicWandTool: Tool = {
  id: "magic-wand",
  cursor: (_c, e) => modeCursor(e),
  down(e, ctx) {
    const o = useTools.getState().options.wand;
    const x = Math.floor(e.doc.x);
    const y = Math.floor(e.doc.y);
    if (x < 0 || y < 0 || x >= ctx.info.width || y >= ctx.info.height) return;
    void run(
      {
        cmd: "magic-wand",
        layer: o.sampleMerged ? null : ctx.info.activeLayer,
        x,
        y,
        tolerance: Math.round(o.tolerance),
        contiguous: o.contiguous,
        anti_alias: o.antiAlias,
        sample_merged: o.sampleMerged,
        mode: modeFor(e, o.mode, ctx.info.selection.active),
      },
      { busy: "Selecting…" },
    );
  },
};

// ------------------------------------------------------------------ quick selection

/**
 * One Quick Selection drag. Each batch runs a graph cut in the worker, so a
 * new batch is sent only when the previous one has finished; points that
 * arrive meanwhile are merged into the next batch.
 */
class QuickSession {
  private readonly pending: { x: number; y: number }[] = [];
  private readonly started: Promise<boolean>;
  private chain: Promise<unknown>;
  private scheduled = false;

  constructor(
    private readonly doc: number,
    layer: number | null,
    options: QuickSelectOptions,
  ) {
    this.started = runOn(doc, { cmd: "quick-select-begin", layer, options }, { quiet: true }).then((r) => r !== null);
    this.chain = this.started;
  }

  add(p: Vec): void {
    this.pending.push({ x: p.x, y: p.y });
    if (this.scheduled) return;
    this.scheduled = true;
    this.chain = this.chain.then(async () => {
      this.scheduled = false;
      const points = this.pending.splice(0);
      if (points.length > 0 && (await this.started)) {
        // Not quiet: the returned info carries the new selection revision.
        await runOn(this.doc, { cmd: "quick-select-add", points }, { silent: true });
      }
    });
  }

  async end(): Promise<void> {
    await this.chain;
    if (await this.started) await runOn(this.doc, { cmd: "quick-select-end" });
  }

  async cancel(): Promise<void> {
    this.pending.length = 0;
    await this.chain;
    if (await this.started) await runOn(this.doc, { cmd: "quick-select-cancel" });
  }
}

let quick: QuickSession | null = null;
let quickHover: ToolEvent | null = null;

/** Quick Selection modes: Shift adds, Alt subtracts; intersect is not offered. */
function quickMode(e: ToolEvent | null, fallback: CombineMode, hasSelection: boolean): CombineMode {
  const m = e ? modeFor(e, fallback, hasSelection) : fallback;
  return m === "intersect" ? "add" : m;
}

export const quickSelectionTool: Tool = {
  id: "quick-selection",
  cursor: () => "none",
  down(e, ctx) {
    const t = useTools.getState();
    const o = t.options.quick;
    const mode = quickMode(e, o.mode, ctx.info.selection.active);
    quick = new QuickSession(ctx.doc, o.sampleAllLayers ? null : ctx.info.activeLayer, {
      mode,
      size: o.size,
      sampleAllLayers: o.sampleAllLayers,
      autoEnhance: o.autoEnhance,
    });
    quick.add(e.doc);
    // As in common editors, a new selection continues in Add mode.
    if (o.mode === "replace") t.setOptions("quick", { mode: "add" });
  },
  drag(e, ctx, batch) {
    quickHover = e;
    if (quick) for (const b of batch) quick.add(b.doc);
    ctx.redraw();
  },
  up() {
    const s = quick;
    quick = null;
    void s?.end();
  },
  hover(e, ctx) {
    quickHover = e;
    ctx.redraw();
  },
  key(e) {
    if (e.key === "Escape" && quick) {
      void quick.cancel();
      quick = null;
      return true;
    }
    return false;
  },
  deactivate(ctx) {
    if (quick) void quick.end();
    quick = null;
    quickHover = null;
    ctx?.redraw();
  },
  overlay(g, ctx) {
    if (!quickHover) return;
    const o = useTools.getState().options.quick;
    const c = ctx.toScreen(quickHover.doc);
    const r = (o.size / 2) * ctx.view.zoom;
    circle(g, c, r);
    if (r < 8) crosshair(g, c, 4);
    // + or − in the middle, like the brush cursor of common editors.
    const mode = quickMode(quickHover, o.mode, ctx.info.selection.active);
    if (mode === "replace" || r < 8) return;
    const s = Math.min(5, r / 2);
    g.save();
    for (const [color, width] of [["rgba(0,0,0,0.8)", 3], ["#fff", 1]] as const) {
      g.strokeStyle = color;
      g.lineWidth = width;
      g.beginPath();
      g.moveTo(c.x - s, c.y);
      g.lineTo(c.x + s, c.y);
      if (mode === "add") {
        g.moveTo(c.x, c.y - s);
        g.lineTo(c.x, c.y + s);
      }
      g.stroke();
    }
    g.restore();
  },
};
