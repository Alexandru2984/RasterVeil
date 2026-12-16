import type { DocInfo, LayerId, LayerInfo, PathCmd, Rgba, ShapeSpec, TextStyle } from "@rasterveil/wasm-bridge";
import { create } from "zustand";
import { constrainAngle, constrainSquare, distance, rectFrom, type Vec } from "../lib/geometry";
import { Preview, run } from "../state/actions";
import { layerById, useDocs } from "../state/docs";
import { deleteKnot, splitSegment } from "../lib/pathModel";
import { addSubpaths } from "../state/paths";
import { drawActivePath, loadAsSelection, penCommit, penPick } from "./pathTools";
import { useTools } from "../state/tools";
import { contrastPath, docEllipse, docPoly, docRectPoints, handle, label, polyPath } from "./draw";
import type { Tool, ToolContext } from "./types";

// ------------------------------------------------------------------ shapes

type ShapeKind = "shape-rect" | "shape-ellipse" | "shape-polygon" | "shape-line";
let shapeDrag: { kind: ShapeKind; start: Vec; end: Vec; shift: boolean; alt: boolean } | null = null;

function shapeSpec(d: NonNullable<typeof shapeDrag>): ShapeSpec | null {
  const o = useTools.getState().options.shape;
  if (d.kind === "shape-line") {
    const end = d.shift ? constrainAngle(d.start, d.end) : d.end;
    if (distance(d.start, end) < 1) return null;
    return { type: "line", x1: d.start.x, y1: d.start.y, x2: end.x, y2: end.y, width: Math.max(0.5, o.lineWidth) };
  }
  if (d.kind === "shape-polygon") {
    const r = distance(d.start, d.end);
    if (r < 1) return null;
    const rotation = (Math.atan2(d.end.y - d.start.y, d.end.x - d.start.x) * 180) / Math.PI + 90;
    return { type: "polygon", cx: d.start.x, cy: d.start.y, radius: r, sides: Math.round(o.sides), inner_ratio: o.star ? 0.5 : 1, rotation };
  }
  const end = d.shift ? constrainSquare(d.start, d.end) : d.end;
  let r = rectFrom(d.start, end);
  if (d.alt) r = { x: d.start.x - r.w, y: d.start.y - r.h, w: r.w * 2, h: r.h * 2 };
  if (r.w < 1 || r.h < 1) return null;
  return d.kind === "shape-rect" ? { type: "rectangle", x: r.x, y: r.y, w: r.w, h: r.h, radius: o.radius } : { type: "ellipse", x: r.x, y: r.y, w: r.w, h: r.h };
}

function outline(ctx: ToolContext, s: ShapeSpec): Path2D {
  switch (s.type) {
    case "rectangle":
      return docPoly(ctx, docRectPoints(s.x, s.y, s.w, s.h), true);
    case "ellipse":
      return docEllipse(ctx, s.x, s.y, s.w, s.h);
    case "line":
      return polyPath([ctx.toScreen({ x: s.x1, y: s.y1 }), ctx.toScreen({ x: s.x2, y: s.y2 })], false);
    case "polygon": {
      const n = s.sides * (s.inner_ratio !== undefined && s.inner_ratio < 1 ? 2 : 1);
      const pts: Vec[] = [];
      for (let i = 0; i < n; i++) {
        const star = n !== s.sides;
        const rr = star && i % 2 === 1 ? s.radius * (s.inner_ratio ?? 1) : s.radius;
        const a = ((s.rotation ?? 0) * Math.PI) / 180 - Math.PI / 2 + (i / n) * Math.PI * 2;
        pts.push({ x: s.cx + Math.cos(a) * rr, y: s.cy + Math.sin(a) * rr });
      }
      return docPoly(ctx, pts, true);
    }
  }
}

function makeShapeTool(kind: ShapeKind): Tool {
  return {
    id: kind,
    cursor: () => "crosshair",
    down(e) {
      shapeDrag = { kind, start: e.doc, end: e.doc, shift: false, alt: false };
    },
    drag(e, ctx) {
      if (!shapeDrag) return;
      Object.assign(shapeDrag, { end: e.doc, shift: e.shift, alt: e.alt });
      ctx.redraw();
    },
    up(_e, ctx) {
      const d = shapeDrag;
      shapeDrag = null;
      ctx.redraw();
      if (!d) return;
      const spec = shapeSpec(d);
      if (!spec) return;
      const t = useTools.getState();
      const o = t.options.shape;
      const isLine = kind === "shape-line";
      const fill: Rgba | null = isLine || o.fill ? t.foreground : null;
      const stroke = !isLine && o.stroke ? { color: t.background, width: Math.max(0.5, o.strokeWidth), join: "round" as const } : null;
      if (!fill && !stroke) return;
      const names: Record<ShapeKind, string> = { "shape-rect": "Rectangle", "shape-ellipse": "Ellipse", "shape-polygon": o.star ? "Star" : "Polygon", "shape-line": "Line" };
      void run({ cmd: "add-shape", name: names[kind], shape: spec, fill, stroke, above: ctx.info.activeLayer });
    },
    overlay(g, ctx) {
      if (!shapeDrag) return;
      const spec = shapeSpec(shapeDrag);
      if (!spec) return;
      contrastPath(g, outline(ctx, spec));
      if (spec.type === "rectangle" || spec.type === "ellipse") label(g, ctx.toScreen({ x: spec.x + spec.w, y: spec.y + spec.h }), `${Math.round(spec.w)} × ${Math.round(spec.h)} px`);
    },
  };
}

export const rectShapeTool = makeShapeTool("shape-rect");
export const ellipseShapeTool = makeShapeTool("shape-ellipse");
export const polygonShapeTool = makeShapeTool("shape-polygon");
export const lineShapeTool = makeShapeTool("shape-line");

// ------------------------------------------------------------------ pen

interface PenNode {
  p: Vec;
  hin: Vec | null;
  hout: Vec | null;
}

let pen: { nodes: PenNode[]; closed: boolean; dragging: boolean; hover: Vec | null } | null = null;

function penPath(nodes: PenNode[], closed: boolean): PathCmd[] {
  const first = nodes[0];
  if (!first) return [];
  const cmds: PathCmd[] = [{ op: "move-to", x: first.p.x, y: first.p.y }];
  const seg = (a: PenNode, b: PenNode) => {
    if (!a.hout && !b.hin) cmds.push({ op: "line-to", x: b.p.x, y: b.p.y });
    else {
      const c1 = a.hout ?? a.p;
      const c2 = b.hin ?? b.p;
      cmds.push({ op: "cubic-to", x1: c1.x, y1: c1.y, x2: c2.x, y2: c2.y, x: b.p.x, y: b.p.y });
    }
  };
  for (let i = 1; i < nodes.length; i++) {
    const a = nodes[i - 1];
    const b = nodes[i];
    if (a && b) seg(a, b);
  }
  const last = nodes.at(-1);
  if (closed && last && nodes.length > 2) {
    seg(last, first);
    cmds.push({ op: "close" });
  }
  return cmds;
}

function finishPen(ctx: ToolContext): void {
  const p = pen;
  pen = null;
  ctx.redraw();
  if (!p || p.nodes.length < 2) return;
  const t = useTools.getState();
  if (t.options.pen.mode === "selection") {
    if (p.nodes.length < 3) return;
    void run({ cmd: "path-to-selection", path: penPath(p.nodes, true) });
    return;
  }
  const closed = p.closed && p.nodes.length > 2;
  if (t.options.pen.mode === "path") {
    const d = useDocs.getState().docs[ctx.doc];
    if (d) void addSubpaths(d, [{ knots: p.nodes, closed, op: t.options.pen.op }]);
    return;
  }
  const path = penPath(p.nodes, closed);
  void run({
    cmd: "add-path",
    name: "Path",
    path,
    fill: closed ? t.foreground : null,
    stroke: closed ? null : { color: t.foreground, width: Math.max(1, t.options.shape.lineWidth), join: "round", cap: "round" },
    above: ctx.info.activeLayer,
  });
}

function pathToScreen(ctx: ToolContext, cmds: PathCmd[]): Path2D {
  const p = new Path2D();
  for (const c of cmds) {
    if (c.op === "close") p.closePath();
    else if (c.op === "move-to" || c.op === "line-to") {
      const s = ctx.toScreen(c);
      if (c.op === "move-to") p.moveTo(s.x, s.y);
      else p.lineTo(s.x, s.y);
    } else if (c.op === "cubic-to") {
      const a = ctx.toScreen({ x: c.x1, y: c.y1 });
      const b = ctx.toScreen({ x: c.x2, y: c.y2 });
      const e = ctx.toScreen(c);
      p.bezierCurveTo(a.x, a.y, b.x, b.y, e.x, e.y);
    } else {
      const a = ctx.toScreen({ x: c.x1, y: c.y1 });
      const e = ctx.toScreen(c);
      p.quadraticCurveTo(a.x, a.y, e.x, e.y);
    }
  }
  return p;
}

export const penTool: Tool = {
  id: "pen",
  cursor: () => "crosshair",
  down(e, ctx) {
    const o = useTools.getState().options.pen;
    if (!pen && o.mode === "path" && o.autoAddDelete) {
      // Clicking the active path adds an anchor on a segment or deletes one.
      const hit = penPick(ctx, e.screen);
      if (hit && (hit.pick.kind === "segment" || hit.pick.kind === "anchor")) {
        const sub = hit.edit.subs[hit.pick.s]!;
        if (hit.pick.kind === "segment") splitSegment(sub, hit.pick.i, hit.pick.t);
        else {
          deleteKnot(sub, hit.pick.k);
          hit.edit.subs = hit.edit.subs.filter((s) => s.knots.length > 0);
          hit.edit.selected = new Set();
        }
        penCommit(hit.edit);
        ctx.redraw();
        return;
      }
    }
    if (!pen) pen = { nodes: [], closed: false, dragging: false, hover: null };
    const first = pen.nodes[0];
    if (first && pen.nodes.length > 2 && distance(ctx.toScreen(first.p), e.screen) < 8) {
      pen.closed = true;
      finishPen(ctx);
      return;
    }
    pen.nodes.push({ p: e.doc, hin: null, hout: null });
    pen.dragging = true;
    ctx.redraw();
  },
  drag(e, ctx) {
    const n = pen?.nodes.at(-1);
    if (!pen || !n || !pen.dragging) return;
    if (distance(ctx.toScreen(n.p), e.screen) > 2) {
      n.hout = e.doc;
      n.hin = { x: 2 * n.p.x - e.doc.x, y: 2 * n.p.y - e.doc.y };
    }
    ctx.redraw();
  },
  up() {
    if (pen) pen.dragging = false;
  },
  hover(e, ctx) {
    if (pen) {
      pen.hover = e.doc;
      ctx.redraw();
    }
  },
  key(e, ctx) {
    if (!pen) return e.key === "Enter" && (e.ctrlKey || e.metaKey) && useTools.getState().options.pen.mode === "path" && loadAsSelection(ctx);
    if (e.key === "Enter") {
      finishPen(ctx);
      return true;
    }
    if (e.key === "Escape") {
      pen = null;
      ctx.redraw();
      return true;
    }
    if (e.key === "Backspace" || e.key === "Delete") {
      pen.nodes.pop();
      if (!pen.nodes.length) pen = null;
      ctx.redraw();
      return true;
    }
    return false;
  },
  deactivate(ctx) {
    if (pen && ctx) finishPen(ctx);
    pen = null;
  },
  overlay(g, ctx) {
    if (useTools.getState().options.pen.mode === "path") drawActivePath(g, ctx, "outline");
    if (!pen) return;
    const nodes = pen.hover && !pen.dragging ? [...pen.nodes, { p: pen.hover, hin: null, hout: null }] : pen.nodes;
    contrastPath(g, pathToScreen(ctx, penPath(nodes, false)), false);
    for (const n of pen.nodes) {
      for (const h of [n.hin, n.hout]) {
        if (!h) continue;
        const a = ctx.toScreen(n.p);
        const b = ctx.toScreen(h);
        contrastPath(g, polyPath([a, b], false), false);
        handle(g, b, 5, "#5b9cf6");
      }
      handle(g, ctx.toScreen(n.p), 7);
    }
  },
};

// ------------------------------------------------------------------ text

export interface TextSession {
  doc: number;
  /** Existing layer being edited, or null for a new layer. */
  layer: LayerId | null;
  origin: Vec;
  boxWidth: number | null;
  text: string;
  color: Rgba;
  preview: Preview;
  ready: Promise<boolean>;
}

export const useTextEdit = create<{ session: TextSession | null }>(() => ({ session: null }));

export function textStyle(color: Rgba): TextStyle {
  const o = useTools.getState().options.text;
  return { font_family: o.family, font_size: o.size, color, line_height: o.lineHeight, letter_spacing: o.tracking, align: o.align, bold: o.bold, italic: o.italic, baseline_shift: 0 };
}

/** Re-renders the session preview with the current text and options. */
export function updateTextPreview(): void {
  const s = useTextEdit.getState().session;
  if (!s) return;
  void s.ready.then((ok) => {
    if (!ok || useTextEdit.getState().session !== s) return;
    if (s.text.length === 0) {
      // Nothing to show yet: hide the layer being edited, or show nothing.
      if (s.layer !== null) s.preview.update({ cmd: "set-layer-props", id: s.layer, props: { visible: false } });
      else s.preview.reset();
      return;
    }
    const style = textStyle(s.color);
    const origin: [number, number] = [s.origin.x, s.origin.y];
    if (s.layer === null) s.preview.update({ cmd: "add-text", text: s.text, style, origin, box_width: s.boxWidth, above: useDocs.getState().docs[s.doc]?.info.activeLayer ?? null });
    else s.preview.update({ cmd: "edit-text", id: s.layer, text: s.text, style, origin });
  });
}

export function setSessionText(text: string): void {
  const s = useTextEdit.getState().session;
  if (!s) return;
  useTextEdit.setState({ session: { ...s, text } });
  s.text = text;
  updateTextPreview();
}

export async function commitText(): Promise<void> {
  const s = useTextEdit.getState().session;
  if (!s) return;
  useTextEdit.setState({ session: null });
  if (!(await s.ready)) return;
  if (s.text.trim().length === 0) await s.preview.cancel();
  else await s.preview.commit();
}

export async function cancelText(): Promise<void> {
  const s = useTextEdit.getState().session;
  if (!s) return;
  useTextEdit.setState({ session: null });
  if (await s.ready) await s.preview.cancel();
}

/** Topmost visible text layer whose bounds contain `p`. */
function textLayerAt(info: DocInfo, p: Vec): LayerInfo | null {
  const walk = (ids: LayerId[]): LayerInfo | null => {
    for (let i = ids.length - 1; i >= 0; i--) {
      const l = layerById(info, ids[i]);
      if (!l || !l.visible) continue;
      if (l.children) {
        const hit = walk(l.children);
        if (hit) return hit;
      } else if (l.kind === "text" && l.text) {
        const b = l.bounds;
        if (b && p.x >= b.x && p.y >= b.y && p.x <= b.x + b.w && p.y <= b.y + b.h) return l;
      }
    }
    return null;
  };
  return walk(info.root);
}

function startText(ctx: ToolContext, at: Vec, boxWidth: number | null): void {
  const t = useTools.getState();
  const existing = boxWidth === null ? textLayerAt(ctx.info, at) : null;
  if (existing?.text) {
    const st = existing.text.style;
    t.setOptions("text", { family: st.font_family, size: st.font_size, align: st.align, bold: st.bold, italic: st.italic, lineHeight: st.line_height, tracking: st.letter_spacing });
  }
  const preview = new Preview(existing ? "Edit Type" : "Type Tool");
  const session: TextSession = {
    doc: ctx.doc,
    layer: existing?.id ?? null,
    origin: existing?.text ? { x: existing.text.origin[0], y: existing.text.origin[1] } : at,
    boxWidth: existing?.text ? existing.text.boxWidth : boxWidth,
    text: existing?.text?.text ?? "",
    color: existing?.text?.style.color ?? t.foreground,
    preview,
    ready: preview.begin(),
  };
  useTextEdit.setState({ session });
  if (existing) updateTextPreview();
}

let textDrag: { start: Vec; end: Vec } | null = null;

export const textTool: Tool = {
  id: "text",
  cursor: () => "text",
  down(e) {
    textDrag = { start: e.doc, end: e.doc };
  },
  drag(e, ctx) {
    if (textDrag) {
      textDrag.end = e.doc;
      ctx.redraw();
    }
  },
  up(_e, ctx) {
    const d = textDrag;
    textDrag = null;
    ctx.redraw();
    if (!d) return;
    const run = async () => {
      if (useTextEdit.getState().session) await commitText();
      // Dragging defines a paragraph box; clicking places point text.
      const w = Math.abs(d.end.x - d.start.x);
      const box = w * ctx.view.zoom > 8 ? { x: Math.min(d.start.x, d.end.x), y: Math.min(d.start.y, d.end.y), w } : null;
      startText(ctx, box ? { x: box.x, y: box.y } : d.start, box ? box.w : null);
    };
    void run();
  },
  deactivate() {
    void commitText();
  },
  overlay(g, ctx) {
    if (textDrag) contrastPath(g, docPoly(ctx, docRectPoints(Math.min(textDrag.start.x, textDrag.end.x), Math.min(textDrag.start.y, textDrag.end.y), Math.abs(textDrag.end.x - textDrag.start.x), Math.abs(textDrag.end.y - textDrag.start.y)), true));
    const s = useTextEdit.getState().session;
    if (s && s.doc === ctx.doc) {
      const size = useTools.getState().options.text.size;
      const w = s.boxWidth ?? Math.max(size * 2, s.text.length * size * 0.5);
      const lines = Math.max(1, s.text.split("\n").length);
      contrastPath(g, docPoly(ctx, docRectPoints(s.origin.x, s.origin.y, w, lines * size * useTools.getState().options.text.lineHeight), true));
    }
  },
};
