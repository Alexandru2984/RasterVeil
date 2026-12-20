// Document viewport: the engine renders into a transferred OffscreenCanvas;
// selection, guides, rulers and tool feedback are drawn on an overlay
// canvas on the UI thread.

import type { RendererState, ViewState } from "@rasterveil/wasm-bridge";
import { useCallback, useEffect, useRef, useState, type DragEvent as ReactDragEvent, type PointerEvent as ReactPointerEvent } from "react";
import { engine, gpuBudget } from "../engine/client";
import { apply, docToScreen, fitView, pinchPanView, screenToDoc, zoomAt, type ViewParams, type Vec } from "../lib/geometry";
import { openFiles, placeFile } from "../state/actions";
import { useDocs } from "../state/docs";
import { useTools } from "../state/tools";
import { useUi } from "../state/ui";
import { allowSoftwareGpu, CHECKER_COLORS, rendererOverride, usePrefs } from "../state/prefs";
import { TOOLS } from "../tools";
import { dragGuide, finishGuideDrag, guidePreview, startGuideDrag } from "../tools/move";
import { panBy } from "../tools/navigation";
import type { ToolContext, ToolEvent } from "../tools/types";
import { MaskOverlay, hidesAnts } from "./maskOverlay";
import { canvasPick, drawPickMarks, pickAt } from "./pick";
import { TextEditor } from "./TextEditor";
import { drawArtboards } from "../tools/artboard";
import { Welcome } from "./Welcome";

const RULER = 18;
const transferred = new WeakSet<HTMLCanvasElement>();

interface Size {
  w: number;
  h: number;
  dpr: number;
}

function isTyping(t: EventTarget | null): boolean {
  const el = t as HTMLElement | null;
  return !!el && (el.tagName === "INPUT" || el.tagName === "TEXTAREA" || el.tagName === "SELECT" || el.isContentEditable);
}

export function Viewport() {
  const wrapRef = useRef<HTMLDivElement>(null);
  const canvasRef = useRef<HTMLCanvasElement>(null);
  const overlayRef = useRef<HTMLCanvasElement>(null);
  const active = useDocs((s) => s.active);
  const entry = useDocs((s) => (s.active !== null ? (s.docs[s.active] ?? null) : null));
  const ready = useDocs((s) => s.ready);
  const tool = useTools((s) => s.tool);
  const showRulers = useUi((s) => s.showRulers);
  const showGuides = useUi((s) => s.showGuides);
  const showSelection = useUi((s) => s.showSelection);
  const checkerSize = usePrefs((s) => s.checkerSize);
  const checkerTone = usePrefs((s) => s.checkerTone);
  const rendererPref = usePrefs((s) => s.renderer);
  const renderer = rendererOverride() ?? rendererPref;
  const canvasEpoch = useDocs((s) => s.canvasEpoch);
  const [size, setSize] = useState<Size>({ w: 0, h: 0, dpr: 1 });
  const [cursor, setCursor] = useState("default");

  const sizeRef = useRef(size);
  sizeRef.current = size;
  const entryRef = useRef(entry);
  entryRef.current = entry;
  const outlineRef = useRef<{ doc: number; revision: number; path: Path2D | null; complex: boolean } | null>(null);
  const dirtyRef = useRef(true);
  const pressed = useRef<{ pan: { screen: Vec; view: ViewParams } | null; tool: boolean; guide: boolean; pick: number | null; toolPointerId: number | null }>({
    pan: null,
    tool: false,
    guide: false,
    pick: null,
    toolPointerId: null,
  });
  const touchesRef = useRef<Map<number, Vec>>(new Map());
  const pinchRef = useRef<{ ids: [number, number]; startA: Vec; startB: Vec; view: ViewParams } | null>(null);
  const penRef = useRef<{ active: boolean; lastUp: number }>({ active: false, lastUp: 0 });
  const spaceRef = useRef(false);

  const redraw = useCallback(() => {
    dirtyRef.current = true;
  }, []);
  const [maskOverlay] = useState(() => new MaskOverlay(() => (dirtyRef.current = true)));

  const setView = useCallback((v: ViewParams) => {
    const e = entryRef.current;
    if (e) useDocs.getState().setView(e.id, v);
  }, []);

  /** Tool context built from the latest state. */
  const makeCtx = useCallback((): ToolContext | null => {
    const e = entryRef.current;
    const s = sizeRef.current;
    if (!e || !e.view || s.w === 0) return null;
    const view = e.view;
    const m = docToScreen(view, s.w, s.h);
    const inv = screenToDoc(view, s.w, s.h);
    return {
      doc: e.id,
      info: e.info,
      view,
      width: s.w,
      height: s.h,
      toDoc: (p) => apply(inv, p),
      toScreen: (p) => apply(m, p),
      docToScreen: m,
      setView,
      redraw,
    };
  }, [redraw, setView]);

  // ---------------------------------------------------------------- size
  useEffect(() => {
    const el = wrapRef.current;
    if (!el) return;
    const measure = () => {
      const r = el.getBoundingClientRect();
      setSize({ w: Math.max(1, Math.floor(r.width)), h: Math.max(1, Math.floor(r.height)), dpr: Math.min(3, window.devicePixelRatio || 1) });
    };
    const ro = new ResizeObserver(measure);
    ro.observe(el);
    const mq = matchMedia(`(resolution: ${window.devicePixelRatio}dppx)`);
    mq.addEventListener("change", measure);
    measure();
    return () => {
      ro.disconnect();
      mq.removeEventListener("change", measure);
    };
  }, []);

  // ------------------------------------------------------- attach canvas
  // The canvas element is keyed by the renderer choice and the canvas epoch:
  // a canvas transferred to the worker (and possibly holding a WebGPU
  // context) cannot be reused, so a change mounts a fresh element.
  // After a canvas reset (GPU lost and not recoverable) the new canvas uses
  // the CPU renderer.
  const attachMode = canvasEpoch > 0 ? "cpu" : renderer;
  useEffect(() => {
    const c = canvasRef.current;
    if (!c || !ready || transferred.has(c)) return;
    transferred.add(c);
    const attached = (r: RendererState) => useDocs.getState().set({ renderer: { backend: r.backend, gpu: r.gpu, fallbackReason: r.fallbackReason } });
    if (typeof c.transferControlToOffscreen === "function") {
      const off = c.transferControlToOffscreen();
      engine()
        .call("attach-canvas", { canvas: off, renderer: attachMode, gpuBudget: gpuBudget(), allowSoftwareGpu: allowSoftwareGpu() }, [off])
        .then(attached, () => undefined);
      return;
    }
    // Fallback: the worker posts ImageBitmaps (CPU renderer only).
    const ctx = c.getContext("bitmaprenderer");
    engine()
      .call("attach-canvas", { canvas: null, renderer: "cpu", gpuBudget: 0 })
      .then(attached, () => undefined);
    return engine().on((ev) => {
      if (ev.event === "frame" && ev.bitmap && ctx) {
        c.width = ev.bitmap.width;
        c.height = ev.bitmap.height;
        ctx.transferFromImageBitmap(ev.bitmap);
      }
    });
  }, [ready, attachMode, canvasEpoch]);

  // ------------------------------------------------------------ view sync
  useEffect(() => {
    if (!entry || size.w <= 1) return;
    if (!entry.view) {
      useDocs.getState().setView(entry.id, fitView(entry.info.width, entry.info.height, size.w, size.h));
      return;
    }
    const v = entry.view;
    const view: ViewState = {
      center_x: v.cx,
      center_y: v.cy,
      zoom: v.zoom * size.dpr,
      rotation: v.rotation,
      width: Math.max(1, Math.round(size.w * size.dpr)),
      height: Math.max(1, Math.round(size.h * size.dpr)),
      workspace: [37, 38, 41],
      checker_size: Math.max(2, Math.round(checkerSize * size.dpr)),
      checker_light: CHECKER_COLORS[checkerTone].light,
      checker_dark: CHECKER_COLORS[checkerTone].dark,
    };
    void engine().call("view", { doc: entry.id, view });
    redraw();
  }, [entry?.id, entry?.view, entry?.info.width, entry?.info.height, size, redraw, entry, checkerSize, checkerTone]);

  // ------------------------------------------------ tool (de)activation
  const activeToolRef = useRef<{ tool: typeof tool; doc: number | null } | null>(null);
  useEffect(() => {
    const prev = activeToolRef.current;
    const ctx = makeCtx();
    if (prev && (prev.tool !== tool || prev.doc !== active)) TOOLS[prev.tool].deactivate?.(prev.doc === active ? ctx : null);
    if (!prev || prev.tool !== tool || prev.doc !== active) {
      activeToolRef.current = { tool, doc: active };
      if (ctx) TOOLS[tool].activate?.(ctx);
    }
    redraw();
    // makeCtx is stable; activation must only follow tool/document changes.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [tool, active, entry?.view !== null]);

  // ------------------------------------------------- selection outline
  const selRevision = entry?.info.selection.revision;
  const selActive = entry?.info.selection.active;
  useEffect(() => {
    if (!entry) return;
    const doc = entry.id;
    if (!selActive) {
      outlineRef.current = { doc, revision: selRevision ?? 0, path: null, complex: false };
      redraw();
      return;
    }
    let cancelled = false;
    void engine()
      .call("selection-outline", { doc, rect: { x: 0, y: 0, w: entry.info.width, h: entry.info.height } })
      .then((seg) => {
        if (cancelled) return;
        let path: Path2D | null = null;
        if (seg) {
          path = new Path2D();
          for (let i = 0; i + 3 < seg.length; i += 4) {
            path.moveTo(seg[i] ?? 0, seg[i + 1] ?? 0);
            path.lineTo(seg[i + 2] ?? 0, seg[i + 3] ?? 0);
          }
        }
        outlineRef.current = { doc, revision: selRevision ?? 0, path, complex: seg === null };
        redraw();
      })
      .catch(() => undefined);
    return () => {
      cancelled = true;
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [entry?.id, selRevision, selActive, entry?.info.width, entry?.info.height]);

  // ------------------------------------------- Quick Mask and channels
  useEffect(() => {
    maskOverlay.request(entry, size.w, size.h, size.dpr);
  }, [maskOverlay, entry, size]);
  useEffect(() => {
    // Strokes on the Quick Mask or a channel change it without new info.
    const refresh = () => maskOverlay.refresh();
    window.addEventListener("rv-planes-changed", refresh);
    return () => window.removeEventListener("rv-planes-changed", refresh);
  }, [maskOverlay]);

  // ------------------------------------------------------------ overlay
  useEffect(() => {
    let raf = 0;
    let phase = 0;
    const timer = setInterval(() => {
      phase = (phase + 1) % 8;
      if (outlineRef.current?.path || outlineRef.current?.complex) dirtyRef.current = true;
    }, 120);
    const frame = () => {
      raf = requestAnimationFrame(frame);
      if (!dirtyRef.current) return;
      dirtyRef.current = false;
      const c = overlayRef.current;
      const s = sizeRef.current;
      if (!c) return;
      const W = Math.round(s.w * s.dpr);
      const H = Math.round(s.h * s.dpr);
      if (c.width !== W || c.height !== H) {
        c.width = W;
        c.height = H;
      }
      const g = c.getContext("2d");
      if (!g) return;
      g.setTransform(1, 0, 0, 1, 0, 0);
      g.clearRect(0, 0, W, H);
      g.setTransform(s.dpr, 0, 0, s.dpr, 0, 0);
      const ctx = makeCtx();
      if (!ctx) return;
      const ui = useUi.getState();
      maskOverlay.draw(g, ctx.doc, ctx.view, s.w, s.h, s.dpr);
      drawCanvasBorder(g, ctx);
      drawArtboards(g, ctx);
      // The Quick Mask and Select and Mask views show the selection instead of its outline.
      const e = entryRef.current;
      if (ui.showSelection && !(e && hidesAnts(e))) drawSelection(g, ctx, outlineRef.current, phase);
      if (ui.showGuides) drawGuides(g, ctx);
      if (canvasPick()) drawPickMarks(g, ctx);
      else TOOLS[useTools.getState().tool].overlay?.(g, ctx);
      if (ui.showRulers && Math.abs(ctx.view.rotation) < 1e-9) drawRulers(g, ctx);
    };
    raf = requestAnimationFrame(frame);
    return () => {
      cancelAnimationFrame(raf);
      clearInterval(timer);
    };
  }, [makeCtx, maskOverlay]);

  useEffect(redraw, [showGuides, showRulers, showSelection, entry?.info, redraw]);
  useEffect(() => {
    // Overlay repaint requests from outside the viewport (options bar).
    window.addEventListener("rv-redraw", redraw);
    return () => window.removeEventListener("rv-redraw", redraw);
  }, [redraw]);

  // ------------------------------------------------------------ keyboard
  useEffect(() => {
    const down = (e: KeyboardEvent) => {
      if (isTyping(e.target)) return;
      if (e.code === "Space" && !e.repeat && !pressed.current.tool) {
        spaceRef.current = true;
        setCursor("grab");
        e.preventDefault();
        return;
      }
      const ctx = makeCtx();
      if (ctx && TOOLS[useTools.getState().tool].key?.(e, ctx)) {
        e.preventDefault();
        e.stopImmediatePropagation();
      }
    };
    const up = (e: KeyboardEvent) => {
      if (e.code === "Space") {
        spaceRef.current = false;
        setCursor("default");
      }
    };
    window.addEventListener("keydown", down, true);
    window.addEventListener("keyup", up, true);
    return () => {
      window.removeEventListener("keydown", down, true);
      window.removeEventListener("keyup", up, true);
    };
  }, [makeCtx]);

  // ------------------------------------------------------------- pointer
  const toEvent = useCallback(
    (e: PointerEvent | ReactPointerEvent, ctx: ToolContext): ToolEvent => {
      const rect = overlayRef.current?.getBoundingClientRect();
      const screen = { x: e.clientX - (rect?.left ?? 0), y: e.clientY - (rect?.top ?? 0) };
      return {
        doc: ctx.toDoc(screen),
        screen,
        pressure: e.pressure,
        tiltX: e.tiltX,
        tiltY: e.tiltY,
        shift: e.shiftKey,
        alt: e.altKey,
        mod: e.ctrlKey || e.metaKey,
        button: e.button,
        pointerType: e.pointerType,
        detail: e.detail,
      };
    },
    [],
  );

  const onPointerDown = (e: ReactPointerEvent<HTMLCanvasElement>) => {
    const ctx = makeCtx();
    if (!ctx) return;
    (document.activeElement as HTMLElement | null)?.blur?.();
    e.currentTarget.setPointerCapture(e.pointerId);
    const te = toEvent(e, ctx);

    // Track stylus activity for palm rejection.
    if (e.pointerType === "pen") {
      penRef.current.active = true;
    }

    // Multi-touch pinch-zoom & two-finger pan.
    if (e.pointerType === "touch") {
      touchesRef.current.set(e.pointerId, te.screen);
      if (touchesRef.current.size === 2) {
        // Cancel any 1-finger touch stroke that started while placing the second finger.
        if (pressed.current.tool) {
          pressed.current.tool = false;
          pressed.current.toolPointerId = null;
          TOOLS[useTools.getState().tool].deactivate?.(ctx);
          TOOLS[useTools.getState().tool].activate?.(ctx);
        }
        const entries = [...touchesRef.current.entries()];
        const [a, b] = entries;
        if (a && b) {
          pinchRef.current = { ids: [a[0], b[0]], startA: a[1], startB: b[1], view: ctx.view };
          setCursor("grabbing");
        }
        return;
      }
      if (touchesRef.current.size > 2) return;
      // Palm rejection: ignore single-finger touch painting while a stylus is active or recently lifted.
      if (penRef.current.active || performance.now() - penRef.current.lastUp < 600) {
        return;
      }
    }

    if (e.button === 1 || spaceRef.current) {
      pressed.current.pan = { screen: te.screen, view: ctx.view };
      setCursor("grabbing");
      return;
    }
    if (e.button !== 0) return;
    const rulers = useUi.getState().showRulers && Math.abs(ctx.view.rotation) < 1e-9;
    if (rulers && (te.screen.y < RULER || te.screen.x < RULER)) {
      startGuideDrag(te.screen.y < RULER, Math.round(te.screen.y < RULER ? te.doc.y : te.doc.x));
      pressed.current.guide = true;
      return;
    }
    const pick = canvasPick();
    if (pick) {
      // A dialog is placing points: drag the one under the pointer, or
      // place a new one.
      const i = pickAt(ctx, te.screen) ?? pick.place(te.doc, { shift: te.shift, alt: te.alt });
      pressed.current.pick = i;
      if (i !== null) pick.move(i, te.doc, false);
      return;
    }
    pressed.current.tool = true;
    pressed.current.toolPointerId = e.pointerId;
    TOOLS[useTools.getState().tool].down?.(te, ctx);
    setCursor(TOOLS[useTools.getState().tool].cursor(ctx, te));
  };

  const lastPointer = useRef(0);
  const onPointerMove = (e: ReactPointerEvent<HTMLCanvasElement>) => {
    const ctx = makeCtx();
    if (!ctx) return;
    const te = toEvent(e, ctx);

    if (e.pointerType === "touch" && touchesRef.current.has(e.pointerId)) {
      touchesRef.current.set(e.pointerId, te.screen);
      const pinch = pinchRef.current;
      if (pinch) {
        const curA = touchesRef.current.get(pinch.ids[0]);
        const curB = touchesRef.current.get(pinch.ids[1]);
        if (curA && curB) {
          ctx.setView(pinchPanView(pinch.view, pinch.startA, pinch.startB, curA, curB, ctx.width, ctx.height));
        }
        return;
      }
      if (touchesRef.current.size > 1) return;
    }

    const now = performance.now();
    if (now - lastPointer.current > 50) {
      lastPointer.current = now;
      useUi.getState().set({ pointer: { x: te.doc.x, y: te.doc.y } });
    }
    const p = pressed.current;
    if (p.pan) {
      panBy(ctx, p.pan, te.screen);
      return;
    }
    if (p.guide) {
      dragGuide(te, ctx);
      return;
    }
    const pick = canvasPick();
    if (pick) {
      if (p.pick !== null) pick.move(p.pick, te.doc, false);
      if (!spaceRef.current) setCursor(p.pick !== null || pickAt(ctx, te.screen) !== null ? "move" : "crosshair");
      return;
    }
    const t = TOOLS[useTools.getState().tool];
    if (p.tool) {
      if (p.toolPointerId !== null && e.pointerId !== p.toolPointerId) return;
      const native = e.nativeEvent;
      const coalesced = typeof native.getCoalescedEvents === "function" ? native.getCoalescedEvents() : [];
      const batch = coalesced.length ? coalesced.map((c) => toEvent(c, ctx)) : [te];
      t.drag?.(te, ctx, batch);
    } else {
      t.hover?.(te, ctx);
      if (!spaceRef.current) setCursor(t.cursor(ctx, te));
    }
  };

  const onPointerUp = (e: ReactPointerEvent<HTMLCanvasElement>) => {
    const ctx = makeCtx();
    const p = pressed.current;
    if (e.currentTarget.hasPointerCapture(e.pointerId)) e.currentTarget.releasePointerCapture(e.pointerId);
    if (e.pointerType === "pen") {
      penRef.current.active = false;
      penRef.current.lastUp = performance.now();
    }
    if (e.pointerType === "touch") {
      touchesRef.current.delete(e.pointerId);
      if (pinchRef.current && touchesRef.current.size < 2) {
        pinchRef.current = null;
        setCursor(spaceRef.current ? "grab" : "default");
        return;
      }
      if (pinchRef.current) return;
    }
    if (p.pan) {
      p.pan = null;
      setCursor(spaceRef.current ? "grab" : "default");
      return;
    }
    if (p.guide) {
      p.guide = false;
      if (ctx) void finishGuideDrag(ctx);
      return;
    }
    if (p.pick !== null) {
      const i = p.pick;
      p.pick = null;
      if (ctx) canvasPick()?.move(i, toEvent(e, ctx).doc, true);
      return;
    }
    if (!p.tool || (p.toolPointerId !== null && e.pointerId !== p.toolPointerId)) return;
    p.tool = false;
    p.toolPointerId = null;
    if (ctx) TOOLS[useTools.getState().tool].up?.(toEvent(e, ctx), ctx);
  };

  const onWheel = useCallback(
    (e: WheelEvent) => {
      const ctx = makeCtx();
      if (!ctx) return;
      e.preventDefault();
      const rect = overlayRef.current?.getBoundingClientRect();
      const at = { x: e.clientX - (rect?.left ?? 0), y: e.clientY - (rect?.top ?? 0) };
      const scaleDelta = e.deltaMode === 1 ? 16 : e.deltaMode === 2 ? 400 : 1;
      if (e.ctrlKey || e.metaKey || e.altKey) {
        const factor = Math.exp(-e.deltaY * scaleDelta * (e.ctrlKey && !e.metaKey && Math.abs(e.deltaY) < 10 ? 0.02 : 0.0025));
        ctx.setView(zoomAt(ctx.view, factor, at, ctx.width, ctx.height));
      } else {
        const dx = (e.shiftKey ? e.deltaY : e.deltaX) * scaleDelta;
        const dy = (e.shiftKey ? 0 : e.deltaY) * scaleDelta;
        panBy(ctx, { screen: { x: 0, y: 0 }, view: ctx.view }, { x: -dx, y: -dy });
      }
    },
    [makeCtx],
  );

  useEffect(() => {
    const c = overlayRef.current;
    if (!c) return;
    c.addEventListener("wheel", onWheel, { passive: false });
    return () => c.removeEventListener("wheel", onWheel);
  }, [onWheel]);

  // ----------------------------------------------------------- drag & drop
  const [dropping, setDropping] = useState(false);
  const onDrop = (e: ReactDragEvent) => {
    e.preventDefault();
    setDropping(false);
    const files = [...e.dataTransfer.files];
    if (!files.length) return;
    if (active !== null && !e.shiftKey) for (const f of files) void placeFile(f, false);
    else void openFiles(files);
  };

  return (
    <div
      ref={wrapRef}
      className="relative min-h-0 min-w-0 flex-1 overflow-hidden bg-workspace"
      onDragOver={(e) => {
        if (e.dataTransfer.types.includes("Files")) {
          e.preventDefault();
          setDropping(true);
        }
      }}
      onDragLeave={() => setDropping(false)}
      onDrop={onDrop}
    >
      <canvas key={`${attachMode}:${canvasEpoch}`} ref={canvasRef} data-testid="render-canvas" className="absolute inset-0 h-full w-full" style={{ visibility: entry ? "visible" : "hidden" }} aria-hidden />
      <canvas
        ref={overlayRef}
        data-testid="viewport"
        className="absolute inset-0 h-full w-full touch-none"
        style={{ cursor: entry ? cursor : "default", visibility: entry ? "visible" : "hidden" }}
        onPointerDown={onPointerDown}
        onPointerMove={onPointerMove}
        onPointerUp={onPointerUp}
        onPointerCancel={onPointerUp}
        onPointerLeave={() => {
          useUi.getState().set({ pointer: null });
          redraw();
        }}
        onContextMenu={(e) => e.preventDefault()}
        role="img"
        aria-label={entry ? `Canvas: ${entry.info.name}, ${entry.info.width} × ${entry.info.height} pixels` : "Canvas"}
      />
      {entry && <TextEditor ctxFactory={makeCtx} />}
      {!entry && <Welcome />}
      {dropping && (
        <div className="pointer-events-none absolute inset-3 flex items-center justify-center rounded-lg border-2 border-dashed border-accent bg-accent/10 text-sm text-fg">
          {active !== null ? "Drop to place as layers (hold Shift to open as documents)" : "Drop images or .rvl projects to open"}
        </div>
      )}
    </div>
  );
}

// -------------------------------------------------------------- drawing

function drawCanvasBorder(g: CanvasRenderingContext2D, ctx: ToolContext): void {
  const corners = [
    { x: 0, y: 0 },
    { x: ctx.info.width, y: 0 },
    { x: ctx.info.width, y: ctx.info.height },
    { x: 0, y: ctx.info.height },
  ].map(ctx.toScreen);
  g.save();
  g.strokeStyle = "rgba(0,0,0,0.6)";
  g.lineWidth = 1;
  g.beginPath();
  corners.forEach((p, i) => (i ? g.lineTo(p.x, p.y) : g.moveTo(p.x, p.y)));
  g.closePath();
  g.stroke();
  g.restore();
}

function drawSelection(g: CanvasRenderingContext2D, ctx: ToolContext, outline: { doc: number; path: Path2D | null; complex: boolean } | null, phase: number): void {
  if (!ctx.info.selection.active || !outline || outline.doc !== ctx.doc) return;
  const m = ctx.docToScreen;
  const z = Math.hypot(m[0], m[1]);
  let path = outline.path;
  if (!path && outline.complex && ctx.info.selection.bounds) {
    const b = ctx.info.selection.bounds;
    path = new Path2D();
    path.rect(b.x, b.y, b.w, b.h);
  }
  if (!path) return;
  g.save();
  g.transform(m[0], m[1], m[2], m[3], m[4], m[5]);
  g.lineWidth = 1 / z;
  g.strokeStyle = "#000";
  g.setLineDash([]);
  g.stroke(path);
  g.strokeStyle = "#fff";
  g.setLineDash([4 / z, 4 / z]);
  g.lineDashOffset = -phase / z;
  g.stroke(path);
  g.restore();
}

function drawGuides(g: CanvasRenderingContext2D, ctx: ToolContext): void {
  const guides = ctx.info.guides.map((x) => ({ horizontal: x.horizontal, pos: x.position }));
  const p = guidePreview();
  if (p) guides.push(p);
  if (!guides.length) return;
  g.save();
  g.strokeStyle = "rgba(0, 220, 255, 0.9)";
  g.lineWidth = 1;
  const far = 1e6;
  for (const gd of guides) {
    const a = ctx.toScreen(gd.horizontal ? { x: -far, y: gd.pos } : { x: gd.pos, y: -far });
    const b = ctx.toScreen(gd.horizontal ? { x: far, y: gd.pos } : { x: gd.pos, y: far });
    g.beginPath();
    g.moveTo(a.x, a.y);
    g.lineTo(b.x, b.y);
    g.stroke();
  }
  g.restore();
}

function niceStep(pxPerUnit: number): number {
  const target = 60 / pxPerUnit;
  const pow = 10 ** Math.floor(Math.log10(target));
  for (const m of [1, 2, 5, 10]) if (pow * m >= target) return pow * m;
  return pow * 10;
}

function drawRulers(g: CanvasRenderingContext2D, ctx: ToolContext): void {
  const z = ctx.view.zoom;
  const step = niceStep(z);
  g.save();
  g.fillStyle = "#2b2d30";
  g.fillRect(0, 0, ctx.width, RULER);
  g.fillRect(0, 0, RULER, ctx.height);
  g.strokeStyle = "#5c5f66";
  g.fillStyle = "#9aa0a6";
  g.font = "9px system-ui, sans-serif";
  g.lineWidth = 1;
  g.beginPath();
  const x0 = ctx.toDoc({ x: RULER, y: 0 }).x;
  const x1 = ctx.toDoc({ x: ctx.width, y: 0 }).x;
  for (let v = Math.floor(x0 / step) * step; v <= x1; v += step) {
    const sx = Math.round(ctx.toScreen({ x: v, y: 0 }).x) + 0.5;
    g.moveTo(sx, RULER - 7);
    g.lineTo(sx, RULER);
    g.fillText(String(Math.round(v)), sx + 2, 9);
    for (let k = 1; k < 5; k++) {
      const mx = Math.round(ctx.toScreen({ x: v + (step * k) / 5, y: 0 }).x) + 0.5;
      g.moveTo(mx, RULER - 3);
      g.lineTo(mx, RULER);
    }
  }
  const y0 = ctx.toDoc({ x: 0, y: RULER }).y;
  const y1 = ctx.toDoc({ x: 0, y: ctx.height }).y;
  for (let v = Math.floor(y0 / step) * step; v <= y1; v += step) {
    const sy = Math.round(ctx.toScreen({ x: 0, y: v }).y) + 0.5;
    g.moveTo(RULER - 7, sy);
    g.lineTo(RULER, sy);
    g.save();
    g.translate(9, sy + 2);
    g.rotate(-Math.PI / 2);
    g.fillText(String(Math.round(v)), 0, 0);
    g.restore();
    for (let k = 1; k < 5; k++) {
      const my = Math.round(ctx.toScreen({ x: 0, y: v + (step * k) / 5 }).y) + 0.5;
      g.moveTo(RULER - 3, my);
      g.lineTo(RULER, my);
    }
  }
  g.stroke();
  g.fillStyle = "#2b2d30";
  g.fillRect(0, 0, RULER, RULER);
  g.strokeStyle = "#3c3f41";
  g.strokeRect(0.5, 0.5, ctx.width - 1, RULER - 1);
  g.restore();
}
