// Interactive Puppet Warp (ARAP pin mesh) and Perspective Warp (multi-plane quads).

import type { LayerId, PuppetDensity, PuppetMode, PuppetPin } from "@rasterveil/wasm-bridge";
import { create } from "zustand";
import { distance, type Vec } from "../lib/geometry";
import { Preview } from "../state/actions";
import { activeLayer, layerById } from "../state/docs";
import { useTools } from "../state/tools";
import { useUi } from "../state/ui";
import { contrastPath, docPoly, handle, label } from "./draw";
import type { Tool, ToolContext } from "./types";

// ------------------------------------------------------------------ Puppet Warp

interface PuppetState {
  doc: number;
  layer: LayerId;
  pins: PuppetPin[];
  selected: number | null;
  mode: PuppetMode;
  density: PuppetDensity;
  expansion: number;
  showMesh: boolean;
  preview: Preview;
  ready: Promise<boolean>;
}

let puppet: PuppetState | null = null;
let puppetDrag: { index: number; rotate: boolean; startAngle: number; startRot: number } | null = null;

export const usePuppetUi = create<{
  active: boolean;
  mode: PuppetMode;
  density: PuppetDensity;
  showMesh: boolean;
  pinCount: number;
  selected: number | null;
  rotation: number;
  depth: number;
}>(() => ({
  active: false,
  mode: "normal",
  density: "normal",
  showMesh: true,
  pinCount: 0,
  selected: null,
  rotation: 0,
  depth: 0,
}));

function syncPuppetUi(): void {
  if (!puppet) {
    usePuppetUi.setState({ active: false, pinCount: 0, selected: null, rotation: 0, depth: 0 });
    return;
  }
  const sel = puppet.selected !== null ? puppet.pins[puppet.selected] : undefined;
  usePuppetUi.setState({
    active: true,
    mode: puppet.mode,
    density: puppet.density,
    showMesh: puppet.showMesh,
    pinCount: puppet.pins.length,
    selected: puppet.selected,
    rotation: sel?.rotation ?? 0,
    depth: sel?.depth ?? 0,
  });
}

function updatePuppetPreview(): void {
  const s = puppet;
  if (!s) return;
  void s.ready.then((ok) => {
    if (!ok || puppet !== s) return;
    if (s.pins.length === 0) {
      s.preview.reset();
      return;
    }
    s.preview.update({
      cmd: "puppet-warp",
      id: s.layer,
      pins: s.pins.map((p) => ({ ...p })),
      mode: s.mode,
      density: s.density,
      expansion: s.expansion,
    });
  });
}

export function setPuppetOptions(patch: Partial<{ mode: PuppetMode; density: PuppetDensity; showMesh: boolean }>): void {
  if (!puppet) return;
  Object.assign(puppet, patch);
  syncPuppetUi();
  if (patch.mode !== undefined || patch.density !== undefined) updatePuppetPreview();
  window.dispatchEvent(new Event("rv-redraw"));
}

export function setSelectedPinProp(patch: Partial<{ rotation: number; depth: number }>): void {
  if (!puppet || puppet.selected === null) return;
  const p = puppet.pins[puppet.selected];
  if (!p) return;
  if (patch.rotation !== undefined) p.rotation = patch.rotation;
  if (patch.depth !== undefined) p.depth = patch.depth;
  syncPuppetUi();
  updatePuppetPreview();
  window.dispatchEvent(new Event("rv-redraw"));
}

export function resetPuppetPins(): void {
  if (!puppet) return;
  for (const p of puppet.pins) {
    p.dst = [p.src[0], p.src[1]];
    p.rotation = 0;
    p.depth = 0;
  }
  syncPuppetUi();
  updatePuppetPreview();
  window.dispatchEvent(new Event("rv-redraw"));
}

export async function endPuppetWarp(commit: boolean): Promise<void> {
  const s = puppet;
  puppet = null;
  puppetDrag = null;
  syncPuppetUi();
  window.dispatchEvent(new Event("rv-redraw"));
  if (!s) return;
  if (!(await s.ready)) return;
  const moved = s.pins.some((p) => Math.hypot(p.dst[0] - p.src[0], p.dst[1] - p.src[1]) > 0.25 || Math.abs(p.rotation ?? 0) > 0.1);
  if (commit && moved && s.pins.length > 0) await s.preview.commit();
  else await s.preview.cancel();
}

export const puppetWarpTool: Tool = {
  id: "puppet-warp",
  cursor: () => "crosshair",
  activate(ctx) {
    const layer = activeLayer(ctx.info);
    if (!layer || layer.kind !== "raster") {
      useUi.getState().notify("warning", "Puppet Warp works on raster layers. Rasterize or select a pixel layer first.");
      useTools.getState().setTool("move");
      return;
    }
    const preview = new Preview("Puppet Warp");
    puppet = {
      doc: ctx.doc,
      layer: layer.id,
      pins: [],
      selected: null,
      mode: "normal",
      density: "normal",
      expansion: 2,
      showMesh: true,
      preview,
      ready: preview.begin(),
    };
    syncPuppetUi();
    ctx.redraw();
  },
  down(e, ctx) {
    if (!puppet || puppet.doc !== ctx.doc) return;
    // Check if clicking an existing pin (within 10 screen px).
    let hit: number | null = null;
    for (let i = puppet.pins.length - 1; i >= 0; i--) {
      const p = puppet.pins[i]!;
      if (distance(ctx.toScreen({ x: p.dst[0], y: p.dst[1] }), e.screen) <= 10) {
        hit = i;
        break;
      }
    }
    if (hit !== null) {
      puppet.selected = hit;
      const p = puppet.pins[hit]!;
      const startAngle = Math.atan2(e.doc.y - p.dst[1], e.doc.x - p.dst[0]);
      puppetDrag = { index: hit, rotate: e.alt, startAngle, startRot: p.rotation ?? 0 };
      syncPuppetUi();
      ctx.redraw();
      return;
    }
    // Alt-drag around the selected pin rotates it.
    if (e.alt && puppet.selected !== null) {
      const p = puppet.pins[puppet.selected];
      if (p) {
        const startAngle = Math.atan2(e.doc.y - p.dst[1], e.doc.x - p.dst[0]);
        puppetDrag = { index: puppet.selected, rotate: true, startAngle, startRot: p.rotation ?? 0 };
        return;
      }
    }
    // Place a new pin at the clicked position.
    if (puppet.pins.length >= 256) return;
    puppet.pins.push({ src: [e.doc.x, e.doc.y], dst: [e.doc.x, e.doc.y], rotation: 0, depth: 0 });
    puppet.selected = puppet.pins.length - 1;
    puppetDrag = { index: puppet.selected, rotate: false, startAngle: 0, startRot: 0 };
    syncPuppetUi();
    ctx.redraw();
  },
  drag(e, ctx) {
    if (!puppet || !puppetDrag) return;
    const p = puppet.pins[puppetDrag.index];
    if (!p) return;
    if (puppetDrag.rotate) {
      const angle = Math.atan2(e.doc.y - p.dst[1], e.doc.x - p.dst[0]);
      p.rotation = Math.round((puppetDrag.startRot + ((angle - puppetDrag.startAngle) * 180) / Math.PI) * 10) / 10;
    } else {
      p.dst = [e.doc.x, e.doc.y];
    }
    syncPuppetUi();
    updatePuppetPreview();
    ctx.redraw();
  },
  up() {
    puppetDrag = null;
  },
  key(e, ctx) {
    if (!puppet) return false;
    if (e.key === "Enter") {
      void endPuppetWarp(true).then(() => useTools.getState().setTool("move"));
      return true;
    }
    if (e.key === "Escape") {
      void endPuppetWarp(false).then(() => useTools.getState().setTool("move"));
      return true;
    }
    if ((e.key === "Delete" || e.key === "Backspace") && puppet.selected !== null) {
      puppet.pins.splice(puppet.selected, 1);
      puppet.selected = puppet.pins.length > 0 ? Math.min(puppet.selected, puppet.pins.length - 1) : null;
      syncPuppetUi();
      updatePuppetPreview();
      ctx.redraw();
      return true;
    }
    return false;
  },
  deactivate() {
    if (puppet) void endPuppetWarp(true);
  },
  overlay(g, ctx) {
    if (!puppet || puppet.doc !== ctx.doc) return;
    const layer = layerById(ctx.info, puppet.layer);
    const b = layer?.bounds;
    if (puppet.showMesh && b && b.w > 0 && b.h > 0) {
      // Draw a subtle triangular guide grid over the layer bounds.
      const divs = puppet.density === "fewer" ? 6 : puppet.density === "more" ? 14 : 10;
      const cell = Math.max(b.w, b.h) / divs;
      const nx = Math.max(2, Math.round(b.w / cell));
      const ny = Math.max(2, Math.round(b.h / cell));
      const dx = b.w / nx;
      const dy = b.h / ny;
      g.save();
      g.strokeStyle = "rgba(91,156,246,0.35)";
      g.lineWidth = 1;
      g.beginPath();
      for (let iy = 0; iy <= ny; iy++) {
        const y = b.y + iy * dy;
        const a = ctx.toScreen({ x: b.x, y });
        const c = ctx.toScreen({ x: b.x + b.w, y });
        g.moveTo(a.x, a.y);
        g.lineTo(c.x, c.y);
      }
      for (let ix = 0; ix <= nx; ix++) {
        const x = b.x + ix * dx;
        const a = ctx.toScreen({ x, y: b.y });
        const c = ctx.toScreen({ x, y: b.y + b.h });
        g.moveTo(a.x, a.y);
        g.lineTo(c.x, c.y);
      }
      for (let iy = 0; iy < ny; iy++) {
        for (let ix = 0; ix < nx; ix++) {
          const x0 = b.x + ix * dx;
          const y0 = b.y + iy * dy;
          const p1 = (ix + iy) % 2 === 0 ? { x: x0, y: y0 } : { x: x0 + dx, y: y0 };
          const p2 = (ix + iy) % 2 === 0 ? { x: x0 + dx, y: y0 + dy } : { x: x0, y: y0 + dy };
          const s1 = ctx.toScreen(p1);
          const s2 = ctx.toScreen(p2);
          g.moveTo(s1.x, s1.y);
          g.lineTo(s2.x, s2.y);
        }
      }
      g.stroke();
      g.restore();
    }
    puppet.pins.forEach((p, i) => {
      const sp = ctx.toScreen({ x: p.dst[0], y: p.dst[1] });
      const sel = i === puppet?.selected;
      if (Math.abs(p.rotation ?? 0) > 0.1) {
        const rad = ((p.rotation ?? 0) * Math.PI) / 180;
        g.save();
        g.strokeStyle = "#f59e0b";
        g.lineWidth = 1.5;
        g.beginPath();
        g.moveTo(sp.x, sp.y);
        g.lineTo(sp.x + Math.cos(rad) * 18, sp.y + Math.sin(rad) * 18);
        g.stroke();
        g.restore();
      }
      g.save();
      g.beginPath();
      g.arc(sp.x, sp.y, sel ? 7 : 5, 0, Math.PI * 2);
      g.fillStyle = sel ? "#3b82f6" : "#f59e0b";
      g.fill();
      g.lineWidth = 2;
      g.strokeStyle = "#ffffff";
      g.stroke();
      g.restore();
    });
  },
};

// ------------------------------------------------------------------ Perspective Warp

export type PerspectiveMode = "layout" | "warp";

/** Straightens near-vertical and/or near-horizontal quad edges in Warp mode. */
export function straightenPerspective(
  verts: [number, number][],
  quads: [number, number, number, number][],
  axis: "vertical" | "horizontal" | "both",
): [number, number][] {
  const out = verts.map((v): [number, number] => [v[0], v[1]]);
  const thresh = (35 * Math.PI) / 180;
  for (let pass = 0; pass < 4; pass++) {
    for (const q of quads) {
      for (let i = 0; i < 4; i++) {
        const ia = q[i]!;
        const ib = q[(i + 1) % 4]!;
        const a = out[ia]!;
        const b = out[ib]!;
        const dx = b[0] - a[0];
        const dy = b[1] - a[1];
        if (Math.hypot(dx, dy) < 1) continue;
        const angleFromHoriz = Math.atan2(Math.abs(dy), Math.abs(dx));
        const angleFromVert = Math.PI / 2 - angleFromHoriz;
        if ((axis === "vertical" || axis === "both") && angleFromVert < thresh) {
          const mx = 0.5 * (a[0] + b[0]);
          a[0] = mx;
          b[0] = mx;
        } else if ((axis === "horizontal" || axis === "both") && angleFromHoriz < thresh) {
          const my = 0.5 * (a[1] + b[1]);
          a[1] = my;
          b[1] = my;
        }
      }
    }
  }
  return out;
}

interface PerspectiveState {
  doc: number;
  layer: LayerId;
  mode: PerspectiveMode;
  srcVerts: [number, number][];
  dstVerts: [number, number][];
  quads: [number, number, number, number][];
  preview: Preview | null;
  ready: Promise<boolean> | null;
}

let persp: PerspectiveState | null = null;
let perspDrag: { kind: "vertex"; index: number } | { kind: "new-quad"; start: Vec; end: Vec } | null = null;

export const usePerspectiveUi = create<{
  active: boolean;
  mode: PerspectiveMode;
  quadCount: number;
}>(() => ({ active: false, mode: "layout", quadCount: 0 }));

function syncPerspUi(): void {
  if (!persp) {
    usePerspectiveUi.setState({ active: false, mode: "layout", quadCount: 0 });
    return;
  }
  usePerspectiveUi.setState({ active: true, mode: persp.mode, quadCount: persp.quads.length });
}

function updatePerspPreview(): void {
  const s = persp;
  if (!s || s.mode !== "warp" || !s.preview || !s.ready) return;
  const ready = s.ready;
  void ready.then((ok) => {
    if (!ok || persp !== s || !s.preview || s.quads.length === 0) return;
    s.preview.update({
      cmd: "perspective-warp",
      id: s.layer,
      src_vertices: s.srcVerts,
      dst_vertices: s.dstVerts,
      quads: s.quads,
    });
  });
}

export function setPerspectiveMode(mode: PerspectiveMode): void {
  const s = persp;
  if (!s || s.mode === mode) return;
  if (mode === "warp") {
    if (s.quads.length === 0) {
      useUi.getState().notify("warning", "Draw at least one plane in Layout mode first.");
      return;
    }
    s.dstVerts = s.srcVerts.map((v): [number, number] => [v[0], v[1]]);
    const preview = new Preview("Perspective Warp");
    s.preview = preview;
    s.ready = preview.begin();
    s.mode = "warp";
  } else {
    const p = s.preview;
    const r = s.ready;
    s.preview = null;
    s.ready = null;
    s.mode = "layout";
    if (p && r)
      void r.then((ok) => {
        if (ok) void p.cancel();
      });
  }
  syncPerspUi();
  window.dispatchEvent(new Event("rv-redraw"));
}

export function straightenPerspectiveWarp(axis: "vertical" | "horizontal" | "both"): void {
  if (!persp || persp.mode !== "warp" || persp.quads.length === 0) return;
  persp.dstVerts = straightenPerspective(persp.dstVerts, persp.quads, axis);
  updatePerspPreview();
  window.dispatchEvent(new Event("rv-redraw"));
}

export function resetPerspectiveWarp(): void {
  if (!persp) return;
  if (persp.mode === "warp") {
    persp.dstVerts = persp.srcVerts.map((v): [number, number] => [v[0], v[1]]);
    updatePerspPreview();
  } else {
    persp.srcVerts = [];
    persp.dstVerts = [];
    persp.quads = [];
    syncPerspUi();
  }
  window.dispatchEvent(new Event("rv-redraw"));
}

export async function endPerspectiveWarp(commit: boolean): Promise<void> {
  const s = persp;
  persp = null;
  perspDrag = null;
  syncPerspUi();
  window.dispatchEvent(new Event("rv-redraw"));
  if (!s || !s.preview || !s.ready) return;
  if (!(await s.ready)) return;
  const moved = s.srcVerts.some((v, i) => {
    const d = s.dstVerts[i];
    return d && Math.hypot(d[0] - v[0], d[1] - v[1]) > 0.25;
  });
  if (commit && moved && s.quads.length > 0) await s.preview.commit();
  else await s.preview.cancel();
}

/** Finds an existing vertex within `tol` screen px, or appends a new vertex. */
function findOrAddVertex(s: PerspectiveState, pt: Vec, ctx: ToolContext, tol = 12): number {
  const sp = ctx.toScreen(pt);
  for (let i = 0; i < s.srcVerts.length; i++) {
    const v = s.srcVerts[i]!;
    if (distance(ctx.toScreen({ x: v[0], y: v[1] }), sp) <= tol) return i;
  }
  const idx = s.srcVerts.length;
  s.srcVerts.push([pt.x, pt.y]);
  s.dstVerts.push([pt.x, pt.y]);
  return idx;
}

/** Tries to snap a newly drawn rectangle's left or right edge to an existing quad edge. */
function addQuadWithSnap(s: PerspectiveState, start: Vec, end: Vec, ctx: ToolContext): void {
  if (s.quads.length >= 32) return;
  const x0 = Math.min(start.x, end.x);
  const y0 = Math.min(start.y, end.y);
  const x1 = Math.max(start.x, end.x);
  const y1 = Math.max(start.y, end.y);
  const corners: Vec[] = [
    { x: x0, y: y0 },
    { x: x1, y: y0 },
    { x: x1, y: y1 },
    { x: x0, y: y1 },
  ];
  const ids = corners.map((c) => findOrAddVertex(s, c, ctx, 14));
  // Ensure 4 distinct vertices.
  if (new Set(ids).size < 4) return;
  s.quads.push([ids[0]!, ids[1]!, ids[2]!, ids[3]!]);
  syncPerspUi();
}

export const perspectiveWarpTool: Tool = {
  id: "perspective-warp",
  cursor: () => "crosshair",
  activate(ctx) {
    const layer = activeLayer(ctx.info);
    if (!layer || layer.kind !== "raster") {
      useUi.getState().notify("warning", "Perspective Warp works on raster layers. Rasterize or select a pixel layer first.");
      useTools.getState().setTool("move");
      return;
    }
    persp = {
      doc: ctx.doc,
      layer: layer.id,
      mode: "layout",
      srcVerts: [],
      dstVerts: [],
      quads: [],
      preview: null,
      ready: null,
    };
    syncPerspUi();
    ctx.redraw();
  },
  down(e, ctx) {
    if (!persp || persp.doc !== ctx.doc) return;
    const verts = persp.mode === "layout" ? persp.srcVerts : persp.dstVerts;
    for (let i = verts.length - 1; i >= 0; i--) {
      const v = verts[i]!;
      if (distance(ctx.toScreen({ x: v[0], y: v[1] }), e.screen) <= 10) {
        perspDrag = { kind: "vertex", index: i };
        return;
      }
    }
    if (persp.mode === "layout") {
      perspDrag = { kind: "new-quad", start: e.doc, end: e.doc };
    }
  },
  drag(e, ctx) {
    if (!persp || !perspDrag) return;
    if (perspDrag.kind === "new-quad") {
      perspDrag.end = e.doc;
      ctx.redraw();
      return;
    }
    const idx = perspDrag.index;
    if (persp.mode === "layout") {
      persp.srcVerts[idx] = [e.doc.x, e.doc.y];
      persp.dstVerts[idx] = [e.doc.x, e.doc.y];
    } else {
      persp.dstVerts[idx] = [e.doc.x, e.doc.y];
      updatePerspPreview();
    }
    ctx.redraw();
  },
  up(_e, ctx) {
    if (!persp || !perspDrag) return;
    const d = perspDrag;
    perspDrag = null;
    if (d.kind === "new-quad") {
      const w = Math.abs(d.end.x - d.start.x) * ctx.view.zoom;
      const h = Math.abs(d.end.y - d.start.y) * ctx.view.zoom;
      if (w > 12 && h > 12) addQuadWithSnap(persp, d.start, d.end, ctx);
    } else if (persp.mode === "layout") {
      // Snap dragged vertex onto an existing vertex from another quad to glue planes!
      const moved = persp.srcVerts[d.index];
      if (moved) {
        const sp = ctx.toScreen({ x: moved[0], y: moved[1] });
        for (let j = 0; j < persp.srcVerts.length; j++) {
          if (j === d.index) continue;
          const other = persp.srcVerts[j]!;
          if (distance(ctx.toScreen({ x: other[0], y: other[1] }), sp) <= 10) {
            // Merge vertex `d.index` into `j` when they don't belong to the same quad.
            const sharesQuad = persp.quads.some((q) => q.includes(d.index) && q.includes(j));
            if (!sharesQuad) {
              for (const q of persp.quads) {
                for (let k = 0; k < 4; k++) if (q[k] === d.index) q[k] = j;
              }
            }
            break;
          }
        }
      }
    }
    ctx.redraw();
  },
  key(e, ctx) {
    if (!persp) return false;
    if (e.key === "Enter") {
      if (persp.mode === "layout" && persp.quads.length > 0) {
        setPerspectiveMode("warp");
        return true;
      }
      void endPerspectiveWarp(true).then(() => useTools.getState().setTool("move"));
      return true;
    }
    if (e.key === "Escape") {
      void endPerspectiveWarp(false).then(() => useTools.getState().setTool("move"));
      return true;
    }
    if ((e.key === "Delete" || e.key === "Backspace") && persp.mode === "layout" && persp.quads.length > 0) {
      persp.quads.pop();
      syncPerspUi();
      ctx.redraw();
      return true;
    }
    return false;
  },
  deactivate() {
    if (persp) void endPerspectiveWarp(persp.mode === "warp");
  },
  overlay(g, ctx) {
    if (!persp || persp.doc !== ctx.doc) return;
    const verts = persp.mode === "layout" ? persp.srcVerts : persp.dstVerts;
    for (const q of persp.quads) {
      const pts = q.map((i) => ({ x: verts[i]![0], y: verts[i]![1] }));
      contrastPath(g, docPoly(ctx, pts, true), false);
      // Draw a 3×3 perspective grid inside the quad.
      g.save();
      g.strokeStyle = persp.mode === "warp" ? "rgba(59,130,246,0.55)" : "rgba(255,255,255,0.4)";
      g.lineWidth = 1;
      const lerp = (a: Vec, b: Vec, t: number): Vec => ({ x: a.x + (b.x - a.x) * t, y: a.y + (b.y - a.y) * t });
      for (const t of [1 / 3, 2 / 3]) {
        const l1 = ctx.toScreen(lerp(pts[0]!, pts[1]!, t));
        const l2 = ctx.toScreen(lerp(pts[3]!, pts[2]!, t));
        const r1 = ctx.toScreen(lerp(pts[0]!, pts[3]!, t));
        const r2 = ctx.toScreen(lerp(pts[1]!, pts[2]!, t));
        g.beginPath();
        g.moveTo(l1.x, l1.y);
        g.lineTo(l2.x, l2.y);
        g.moveTo(r1.x, r1.y);
        g.lineTo(r2.x, r2.y);
        g.stroke();
      }
      g.restore();
    }
    const used = new Set(persp.quads.flat());
    for (const i of used) {
      const v = verts[i];
      if (v) handle(g, ctx.toScreen({ x: v[0], y: v[1] }), 8, persp.mode === "warp" ? "#3b82f6" : "#ffffff");
    }
    if (perspDrag?.kind === "new-quad") {
      const { start, end } = perspDrag;
      const pts: Vec[] = [
        { x: start.x, y: start.y },
        { x: end.x, y: start.y },
        { x: end.x, y: end.y },
        { x: start.x, y: end.y },
      ];
      contrastPath(g, docPoly(ctx, pts, true), true);
      label(g, ctx.toScreen(end), `${Math.round(Math.abs(end.x - start.x))} × ${Math.round(Math.abs(end.y - start.y))} px`);
    }
  },
};
