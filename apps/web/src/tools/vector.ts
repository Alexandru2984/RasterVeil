import type { DocInfo, LayerId, LayerInfo, PathCmd, Rgba, ShapeSpec, TextPath, TextRun, TextStyle, TextWarp, VectorPath } from "@rasterveil/wasm-bridge";
import { create } from "zustand";
import { constrainAngle, constrainSquare, distance, rectFrom, type Vec } from "../lib/geometry";
import { Preview, run } from "../state/actions";
import { layerById, useDocs } from "../state/docs";
import { deleteKnot, splitSegment } from "../lib/pathModel";
import { applyStylePatch, normalizeStyle, pickPathOffset, spliceRuns, type TextStylePatch } from "../lib/textRuns";
import { addSubpaths, cachedPath, loadPath } from "../state/paths";
import { drawActivePath, editTarget, loadAsSelection, penCommit, penPick } from "./pathTools";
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
  boxHeight: number | null;
  text: string;
  style: TextStyle;
  runs: TextRun[];
  path: TextPath | null;
  warp: TextWarp | null;
  /** UTF-16 selection range in the floating editor textarea. */
  selStart: number;
  selEnd: number;
  preview: Preview;
  ready: Promise<boolean>;
}

export const useTextEdit = create<{ session: TextSession | null }>(() => ({ session: null }));

export function textStyle(color: Rgba): TextStyle {
  const o = useTools.getState().options.text;
  return {
    font_family: o.family,
    font_size: o.size,
    color: { ...color },
    line_height: o.lineHeight,
    letter_spacing: 0,
    align: o.align,
    bold: o.bold,
    italic: o.italic,
    baseline_shift: o.baselineShift,
    tracking: o.tracking,
    horizontal_scale: o.horizontalScale,
    vertical_scale: o.verticalScale,
    kerning: o.kerning,
    caps: o.caps,
    position: o.position,
    underline: o.underline,
    strikethrough: o.strikethrough,
    features: { ...o.features },
    indent_left: o.indentLeft,
    indent_right: o.indentRight,
    indent_first: o.indentFirst,
    space_before: o.spaceBefore,
    space_after: o.spaceAfter,
  };
}

export function syncToolOptionsFromStyle(st: TextStyle): void {
  useTools.getState().setOptions("text", {
    family: st.font_family,
    size: st.font_size,
    align: st.align,
    bold: st.bold,
    italic: st.italic,
    lineHeight: st.line_height,
    tracking: st.tracking,
    horizontalScale: st.horizontal_scale,
    verticalScale: st.vertical_scale,
    baselineShift: st.baseline_shift,
    kerning: st.kerning,
    caps: st.caps,
    position: st.position,
    underline: st.underline,
    strikethrough: st.strikethrough,
    features: { ...st.features },
    indentLeft: st.indent_left,
    indentRight: st.indent_right,
    indentFirst: st.indent_first,
    spaceBefore: st.space_before,
    spaceAfter: st.space_after,
  });
}

/** Re-renders the session preview with the current text, runs, box, path and warp. */
export function updateTextPreview(): void {
  const s = useTextEdit.getState().session;
  if (!s) return;
  void s.ready.then((ok) => {
    const cur = useTextEdit.getState().session;
    if (!ok || !cur || cur.preview !== s.preview) return;
    if (cur.text.length === 0) {
      if (cur.layer !== null) cur.preview.update({ cmd: "set-layer-props", id: cur.layer, props: { visible: false } });
      else cur.preview.reset();
      return;
    }
    const origin: [number, number] = [cur.origin.x, cur.origin.y];
    if (cur.layer === null) {
      cur.preview.update({
        cmd: "add-text",
        text: cur.text,
        style: cur.style,
        origin,
        box_width: cur.path ? null : cur.boxWidth,
        box_height: cur.path ? null : cur.boxHeight,
        runs: cur.runs,
        path: cur.path,
        warp: cur.path ? null : cur.warp,
        above: useDocs.getState().docs[cur.doc]?.info.activeLayer ?? null,
      });
    } else {
      cur.preview.update({
        cmd: "edit-text",
        id: cur.layer,
        text: cur.text,
        style: cur.style,
        origin,
        box_width: cur.path ? null : cur.boxWidth,
        box_height: cur.path ? null : cur.boxHeight,
        runs: cur.runs,
        path: cur.path,
        warp: cur.path ? null : cur.warp,
      });
    }
  });
}

function updateSession(patch: Partial<TextSession>, redrawPreview = true): void {
  const s = useTextEdit.getState().session;
  if (!s) return;
  useTextEdit.setState({ session: { ...s, ...patch } });
  if (redrawPreview) {
    updateTextPreview();
    window.dispatchEvent(new Event("rv-redraw"));
  }
}

export function setSessionText(text: string): void {
  const s = useTextEdit.getState().session;
  if (!s) return;
  const runs = spliceRuns(s.runs, s.text, text, s.style);
  const len = text.length;
  updateSession({
    text,
    runs,
    selStart: Math.min(s.selStart, len),
    selEnd: Math.min(s.selEnd, len),
  });
}

export function setSessionSelection(selStart: number, selEnd: number): void {
  const s = useTextEdit.getState().session;
  if (!s) return;
  const a = Math.max(0, Math.min(s.text.length, Math.min(selStart, selEnd)));
  const b = Math.max(0, Math.min(s.text.length, Math.max(selStart, selEnd)));
  if (s.selStart === a && s.selEnd === b) return;
  updateSession({ selStart: a, selEnd: b }, false);
}

export function patchSessionStyle(patch: TextStylePatch): void {
  const s = useTextEdit.getState().session;
  if (!s) return;
  const { style, runs } = applyStylePatch(s.text, s.style, s.runs, patch, { start: s.selStart, end: s.selEnd });
  if (s.selStart === s.selEnd) syncToolOptionsFromStyle(style);
  updateSession({ style, runs });
}

export function setSessionBox(boxWidth: number | null, boxHeight: number | null): void {
  const s = useTextEdit.getState().session;
  if (!s) return;
  updateSession({ boxWidth, boxHeight: boxWidth === null ? null : boxHeight });
}

export function setSessionPath(path: TextPath | null): void {
  const s = useTextEdit.getState().session;
  if (!s) return;
  updateSession({
    path,
    ...(path ? { boxWidth: null, boxHeight: null, warp: null } : {}),
  });
}

export function setSessionWarp(warp: TextWarp | null): void {
  const s = useTextEdit.getState().session;
  if (!s || s.path) return;
  updateSession({ warp });
}

export async function commitText(): Promise<void> {
  const s = useTextEdit.getState().session;
  if (!s) return;
  useTextEdit.setState({ session: null });
  window.dispatchEvent(new Event("rv-redraw"));
  if (!(await s.ready)) return;
  if (s.text.trim().length === 0) await s.preview.cancel();
  else await s.preview.commit();
}

export async function cancelText(): Promise<void> {
  const s = useTextEdit.getState().session;
  if (!s) return;
  useTextEdit.setState({ session: null });
  window.dispatchEvent(new Event("rv-redraw"));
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

/** Starts editing an existing text layer, or creates a new point/paragraph/path text layer. */
function startText(ctx: ToolContext, at: Vec, box: { w: number; h: number | null } | null, onPath?: { path: VectorPath; offset: number } | null): void {
  const t = useTools.getState();
  const info = useDocs.getState().docs[ctx.doc]?.info ?? ctx.info;
  const existing = !box && !onPath ? textLayerAt(info, at) : null;
  const style = existing?.text ? normalizeStyle(existing.text.style) : textStyle(t.foreground);
  if (existing?.text) syncToolOptionsFromStyle(style);
  const preview = new Preview(existing ? "Edit Type" : "Type Tool");
  const text = existing?.text?.text ?? "";
  const session: TextSession = {
    doc: ctx.doc,
    layer: existing?.id ?? null,
    origin: existing?.text ? { x: existing.text.origin[0], y: existing.text.origin[1] } : at,
    boxWidth: existing?.text ? existing.text.boxWidth : (box?.w ?? null),
    boxHeight: existing?.text ? existing.text.boxHeight : (box?.h ?? null),
    text,
    style,
    runs: existing?.text?.runs ? existing.text.runs.map((r) => ({ ...r, style: normalizeStyle(r.style, style) })) : [],
    path: existing?.text ? (existing.text.path ?? null) : onPath ? { path: onPath.path, offset: onPath.offset, flip: false } : null,
    warp: existing?.text ? (existing.text.warp ?? null) : null,
    selStart: text.length,
    selEnd: text.length,
    preview,
    ready: preview.begin(),
  };
  useTextEdit.setState({ session });
  if (existing) updateTextPreview();
  ctx.redraw();
}

type BoxHandle = "right" | "bottom" | "corner";
let textDrag: { start: Vec; end: Vec } | null = null;
let boxResize: {
  doc: number;
  /** Layer id when resizing outside a text session, null when resizing the active session. */
  layer: LayerId | null;
  handle: BoxHandle;
  origin: Vec;
  w: number;
  h: number | null;
} | null = null;
let pathHover: { path: VectorPath; offset: number; point: Vec } | null = null;

/** Active paragraph box (from the current text session, or the active text layer). */
function activeParagraphBox(ctx: ToolContext): {
  layer: LayerId | null;
  origin: Vec;
  w: number;
  h: number | null;
  displayH: number;
  overset: boolean;
} | null {
  const s = useTextEdit.getState().session;
  if (s && s.doc === ctx.doc) {
    if (s.path || s.boxWidth === null) return null;
    const previewLayer = s.layer !== null ? layerById(ctx.info, s.layer) : layerById(ctx.info, ctx.info.activeLayer);
    const layout = previewLayer?.kind === "text" ? previewLayer.text?.layout : null;
    const estH = Math.max(s.style.font_size * s.style.line_height, layout?.bounds[3] ?? s.style.font_size * s.style.line_height);
    return {
      layer: null,
      origin: s.origin,
      w: s.boxWidth,
      h: s.boxHeight,
      displayH: s.boxHeight ?? estH,
      overset: !!layout?.overset,
    };
  }
  const active = layerById(ctx.info, ctx.info.activeLayer);
  const t = active?.kind === "text" ? active.text : undefined;
  if (!active || !t || t.path || t.boxWidth === null) return null;
  const estH = Math.max(t.style.font_size * t.style.line_height, t.layout?.bounds[3] ?? t.style.font_size * t.style.line_height);
  return {
    layer: active.id,
    origin: { x: t.origin[0], y: t.origin[1] },
    w: t.boxWidth,
    h: t.boxHeight,
    displayH: t.boxHeight ?? estH,
    overset: !!t.layout?.overset,
  };
}

function hitBoxHandle(ctx: ToolContext, screen: Vec): { box: NonNullable<ReturnType<typeof activeParagraphBox>>; handle: BoxHandle } | null {
  const box = activeParagraphBox(ctx);
  if (!box) return null;
  const right = ctx.toScreen({ x: box.origin.x + box.w, y: box.origin.y + box.displayH / 2 });
  const bottom = ctx.toScreen({ x: box.origin.x + box.w / 2, y: box.origin.y + box.displayH });
  const corner = ctx.toScreen({ x: box.origin.x + box.w, y: box.origin.y + box.displayH });
  if (distance(corner, screen) <= 8) return { box, handle: "corner" };
  if (distance(right, screen) <= 8) return { box, handle: "right" };
  if (distance(bottom, screen) <= 8) return { box, handle: "bottom" };
  return null;
}

/** Loads or reads the document's active path if available (for Type on a Path). */
function activeDocPath(ctx: ToolContext): VectorPath | null {
  const d = useDocs.getState().docs[ctx.doc];
  if (!d) return null;
  const target = editTarget(d);
  if (!target) return null;
  const cached = cachedPath(d, target);
  if (cached) return cached;
  void loadPath(d, target).then((p) => p && ctx.redraw());
  return null;
}

export const textTool: Tool = {
  id: "text",
  cursor: () => (pathHover ? "pointer" : "text"),
  hover(e, ctx) {
    const vp = activeDocPath(ctx);
    const next = vp ? pickPathOffset(vp, e.screen, ctx.toScreen, 10) : null;
    const changed = (next === null) !== (pathHover === null) || (next && pathHover && distance(next.point, pathHover.point) > 0.5);
    pathHover = next ? { path: next.path, offset: next.offset, point: next.point } : null;
    if (changed) ctx.redraw();
  },
  down(e, ctx) {
    const hit = hitBoxHandle(ctx, e.screen);
    if (hit) {
      boxResize = { doc: ctx.doc, layer: hit.box.layer, handle: hit.handle, origin: hit.box.origin, w: hit.box.w, h: hit.box.h };
      return;
    }
    textDrag = { start: e.doc, end: e.doc };
  },
  drag(e, ctx) {
    if (boxResize) {
      if (boxResize.handle === "right" || boxResize.handle === "corner") {
        boxResize.w = Math.max(16, Math.round(e.doc.x - boxResize.origin.x));
      }
      if (boxResize.handle === "bottom" || boxResize.handle === "corner") {
        boxResize.h = Math.max(16, Math.round(e.doc.y - boxResize.origin.y));
      }
      if (boxResize.layer === null) setSessionBox(boxResize.w, boxResize.h);
      ctx.redraw();
      return;
    }
    if (textDrag) {
      textDrag.end = e.doc;
      ctx.redraw();
    }
  },
  up(e, ctx) {
    if (boxResize) {
      const r = boxResize;
      boxResize = null;
      ctx.redraw();
      if (r.layer !== null) {
        void run({ cmd: "edit-text", id: r.layer, box_width: r.w, box_height: r.h, label: "Resize Paragraph Box" });
      }
      return;
    }
    const d = textDrag;
    textDrag = null;
    ctx.redraw();
    if (!d) return;
    const go = async () => {
      if (useTextEdit.getState().session) await commitText();
      // Dragging defines a paragraph box; clicking edits an existing text layer,
      // puts text on the active path if clicked near it, or places point text.
      const w = Math.abs(d.end.x - d.start.x);
      const h = Math.abs(d.end.y - d.start.y);
      if (w * ctx.view.zoom > 8) {
        const origin = { x: Math.min(d.start.x, d.end.x), y: Math.min(d.start.y, d.end.y) };
        startText(ctx, origin, { w: Math.round(w), h: h * ctx.view.zoom > 8 ? Math.round(h) : null });
        return;
      }
      const existing = textLayerAt(ctx.info, d.start);
      if (existing) {
        startText(ctx, d.start, null);
        return;
      }
      const vp = activeDocPath(ctx);
      const pathHit = vp ? pickPathOffset(vp, e.screen, ctx.toScreen, 10) : null;
      if (pathHit) {
        startText(ctx, pathHit.point, null, { path: pathHit.path, offset: pathHit.offset });
        return;
      }
      startText(ctx, d.start, null);
    };
    void go();
  },
  deactivate() {
    pathHover = null;
    boxResize = null;
    void commitText();
  },
  overlay(g, ctx) {
    // Active path outline (Type on a Path target).
    drawActivePath(g, ctx, "outline");
    if (pathHover) {
      const sp = ctx.toScreen(pathHover.point);
      handle(g, sp, 7, "#5b9cf6");
      label(g, sp, "Type on path");
    }

    // Text-on-path curve for the current session or active text layer.
    const s = useTextEdit.getState().session;
    const active = layerById(ctx.info, ctx.info.activeLayer);
    const tp = s && s.doc === ctx.doc ? s.path : active?.kind === "text" ? (active.text?.path ?? null) : null;
    if (tp && tp.path.commands.length > 0) {
      g.save();
      g.strokeStyle = "#5b9cf6";
      g.lineWidth = 1;
      g.setLineDash([4, 3]);
      g.stroke(pathToScreen(ctx, tp.path.commands));
      g.restore();
    }

    // Dragging a new paragraph box.
    if (textDrag) {
      const x = Math.min(textDrag.start.x, textDrag.end.x);
      const y = Math.min(textDrag.start.y, textDrag.end.y);
      const w = Math.abs(textDrag.end.x - textDrag.start.x);
      const h = Math.abs(textDrag.end.y - textDrag.start.y);
      contrastPath(g, docPoly(ctx, docRectPoints(x, y, w, h), true));
      if (w * ctx.view.zoom > 8) label(g, ctx.toScreen({ x: x + w, y: y + h }), `${Math.round(w)} × ${Math.round(h)} px`);
    }

    // Paragraph box outline, resize handles, and overset "+" indicator.
    const box = boxResize && boxResize.doc === ctx.doc
      ? { origin: boxResize.origin, w: boxResize.w, h: boxResize.h, displayH: boxResize.h ?? 60, overset: false }
      : activeParagraphBox(ctx);
    if (box) {
      contrastPath(g, docPoly(ctx, docRectPoints(box.origin.x, box.origin.y, box.w, box.displayH), true));
      const right = ctx.toScreen({ x: box.origin.x + box.w, y: box.origin.y + box.displayH / 2 });
      const bottom = ctx.toScreen({ x: box.origin.x + box.w / 2, y: box.origin.y + box.displayH });
      const corner = ctx.toScreen({ x: box.origin.x + box.w, y: box.origin.y + box.displayH });
      handle(g, right, 6, "#ffffff");
      handle(g, bottom, 6, "#ffffff");
      if (box.overset) {
        // Photoshop-style overset "+" marker at the bottom-right corner.
        g.save();
        g.fillStyle = "#ffffff";
        g.strokeStyle = "#ef4444";
        g.lineWidth = 1.5;
        g.fillRect(corner.x - 5, corner.y - 5, 10, 10);
        g.strokeRect(corner.x - 5, corner.y - 5, 10, 10);
        g.beginPath();
        g.moveTo(corner.x - 3, corner.y);
        g.lineTo(corner.x + 3, corner.y);
        g.moveTo(corner.x, corner.y - 3);
        g.lineTo(corner.x, corner.y + 3);
        g.stroke();
        g.restore();
      } else {
        handle(g, corner, 6, "#ffffff");
      }
    } else if (s && s.doc === ctx.doc && !s.path) {
      const size = s.style.font_size;
      const w = Math.max(size * 2, s.text.length * size * 0.5);
      const lines = Math.max(1, s.text.split("\n").length);
      contrastPath(g, docPoly(ctx, docRectPoints(s.origin.x, s.origin.y, w, lines * size * s.style.line_height), true));
    }
  },
};
