import type { BrushDynamics, BrushTip, Gradient, Rgba, StrokeKind, StrokeParams, StrokePoint, Target } from "@rasterveil/wasm-bridge";
import { create } from "zustand";
import { engine } from "../engine/client";
import { constrainAngle, type Vec } from "../lib/geometry";
import { run, runOn } from "../state/actions";
import { activeDoc, activeLayer, isPlaneTarget, useDocs } from "../state/docs";
import { useTools, type BrushOptions, type ToolId } from "../state/tools";
import { notifyError, useUi } from "../state/ui";
import { circle, contrastPath, crosshair, polyPath } from "./draw";
import type { Tool, ToolContext, ToolEvent } from "./types";

// ------------------------------------------------------------ stroke session

/**
 * Streams pointer samples to the engine. Points are batched per animation
 * frame; the engine composites dabs into a stroke buffer so overlapping
 * dabs never exceed the stroke opacity.
 */
class StrokeSession {
  private readonly points: StrokePoint[] = [];
  private readonly started: Promise<boolean>;
  private raf = 0;
  /** Quick Mask and channel strokes: the overlay must follow each batch. */
  private readonly plane: boolean;

  constructor(
    private readonly doc: number,
    layer: number,
    params: StrokeParams,
  ) {
    this.plane = isPlaneTarget(params.target ?? "pixels");
    this.started = runOn(doc, { cmd: "stroke-begin", layer, params }, { quiet: true }).then((r) => r !== null);
  }

  add(p: StrokePoint): void {
    this.points.push(p);
    if (!this.raf) this.raf = requestAnimationFrame(() => this.flush());
  }

  private flush(): void {
    this.raf = 0;
    if (this.points.length === 0) return;
    const pts = this.points.splice(0);
    void this.started.then(async (ok) => {
      if (!ok) return;
      await runOn(this.doc, { cmd: "stroke-add", points: pts }, { quiet: true, silent: true });
      if (this.plane) window.dispatchEvent(new Event("rv-planes-changed"));
    });
  }

  async end(): Promise<void> {
    if (this.raf) cancelAnimationFrame(this.raf);
    this.flush();
    if (await this.started) await runOn(this.doc, { cmd: "stroke-end" });
  }

  async cancel(): Promise<void> {
    if (this.raf) cancelAnimationFrame(this.raf);
    this.points.length = 0;
    if (await this.started) await runOn(this.doc, { cmd: "stroke-cancel" });
  }
}

export type StrokeToolId =
  | "brush"
  | "pencil"
  | "color-replace"
  | "mixer"
  | "history-brush"
  | "eraser"
  | "background-eraser"
  | "clone"
  | "pattern-stamp"
  | "heal"
  | "spot-heal"
  | "blur"
  | "sharpen"
  | "smudge"
  | "dodge"
  | "burn"
  | "sponge";

/** Brush options key in the tool store for each stroke tool. */
const BRUSH_KEYS = {
  brush: "brush",
  pencil: "pencil",
  "color-replace": "colorReplace",
  mixer: "mixer",
  "history-brush": "historyBrush",
  eraser: "eraser",
  "background-eraser": "backgroundEraser",
  clone: "clone",
  "pattern-stamp": "patternStamp",
  heal: "heal",
  "spot-heal": "spotHeal",
  blur: "retouch",
  sharpen: "retouch",
  smudge: "retouch",
  dodge: "tone",
  burn: "tone",
  sponge: "tone",
} as const satisfies Record<StrokeToolId, keyof ReturnType<typeof useTools.getState>["options"]>;

export type BrushKey = (typeof BRUSH_KEYS)[StrokeToolId];

function optionsFor(id: StrokeToolId): BrushOptions {
  return useTools.getState().options[BRUSH_KEYS[id]];
}

/** Brush options key in the tool store for a stroke tool. */
export function brushKey(id: ToolId): BrushKey | null {
  return id in BRUSH_KEYS ? BRUSH_KEYS[id as StrokeToolId] : null;
}

/** The tip, dynamics, texture and dual brush of a stroke, from the Brush Settings. */
export function brushParams(o: BrushOptions): Pick<StrokeParams, "tip" | "dynamics" | "texture" | "dual"> {
  const e = o.engine;
  const tip: BrushTip = { diameter: o.size, hardness: o.hardness, roundness: o.roundness, angle: o.angle, spacing: o.spacing, flip_x: e.flipX, flip_y: e.flipY };
  if (e.tip) tip.sampled = e.tip;
  const dynamics: BrushDynamics = { pressure_size: o.pressureSize, pressure_opacity: o.pressureOpacity, min_size: 0.1 };
  if (e.shape.on) {
    const s = e.shape;
    Object.assign(dynamics, {
      size_jitter: o.sizeJitter,
      size_fade: s.sizeFade,
      min_size: s.minSize,
      angle_jitter: s.angleJitter,
      angle_control: s.angleControl,
      roundness_jitter: s.roundnessJitter,
      min_roundness: s.minRoundness,
      flip_x_jitter: s.flipXJitter,
      flip_y_jitter: s.flipYJitter,
    } satisfies BrushDynamics);
  }
  if (e.scattering.on) Object.assign(dynamics, { scatter: o.scatter, scatter_both_axes: e.scattering.bothAxes, count: e.scattering.count, count_jitter: e.scattering.countJitter } satisfies BrushDynamics);
  if (e.transfer.on) {
    const t = e.transfer;
    Object.assign(dynamics, { opacity_jitter: t.opacityJitter, flow_jitter: t.flowJitter, pressure_flow: t.pressureFlow, opacity_fade: t.opacityFade, flow_fade: t.flowFade } satisfies BrushDynamics);
  }
  if (e.color.on) {
    const c = e.color;
    dynamics.color = { per_tip: c.perTip, fg_bg_jitter: c.fgBgJitter, fg_bg_pressure: c.fgBgPressure, hue_jitter: c.hue, saturation_jitter: c.saturation, brightness_jitter: c.brightness, purity: c.purity };
  }
  const out: Pick<StrokeParams, "tip" | "dynamics" | "texture" | "dual"> = { tip, dynamics };
  const t = e.texture;
  if (t.on && t.pattern) out.texture = { pattern: t.pattern, scale: t.scale, brightness: t.brightness, contrast: t.contrast, mode: t.mode, depth: t.depth, depth_jitter: t.depthJitter, invert: t.invert, each_tip: t.eachTip };
  const d = e.dual;
  if (d.on) {
    const dt: BrushTip = { diameter: d.size, hardness: d.hardness, roundness: d.roundness, angle: d.angle, spacing: d.spacing, flip_x: d.flip };
    if (d.tip) dt.sampled = d.tip;
    out.dual = { tip: dt, mode: d.mode, scatter: d.scatter, both_axes: d.bothAxes, count: d.count };
  }
  return out;
}

/** History Brush source state per document (a history state id); none means the oldest state. */
export const useHistorySource = create<{ source: Record<number, number>; set: (doc: number, state: number | null) => void }>()((set) => ({
  source: {},
  set: (doc, state) =>
    set((s) => {
      const source = { ...s.source };
      if (state === null) delete source[doc];
      else source[doc] = state;
      return { source };
    }),
}));


/** Clone/heal source, set with Alt-click. */
let source: { doc: number; point: Vec } | null = null;
/** Offset kept between strokes in aligned mode. */
let alignedOffset: { doc: number; offset: Vec } | null = null;

function kindFor(id: StrokeToolId, start: Vec): StrokeKind | null {
  const o = useTools.getState().options;
  switch (id) {
    case "brush":
      return { type: "paint" };
    case "pencil":
      return { type: "pencil", auto_erase: o.pencil.autoErase };
    case "color-replace": {
      const c = o.colorReplace;
      return { type: "color-replace", tolerance: c.tolerance, mode: c.mode, sampling: c.sampling, contiguous: c.contiguous };
    }
    case "mixer":
      return { type: "mixer", wet: o.mixer.wet, load: o.mixer.load, mix: o.mixer.mix };
    case "history-brush": {
      const d = activeDoc();
      const state = d ? useHistorySource.getState().source[d.id] : undefined;
      // A source state that left the history falls back to the oldest one, as the panel shows.
      return { type: "history-brush", state: state !== undefined && d?.info.history.states.includes(state) ? state : null };
    }
    case "pattern-stamp":
      if (!o.patternStamp.pattern) {
        useUi.getState().notify("info", "Choose a pattern in the options bar first.");
        return null;
      }
      return { type: "pattern-stamp", pattern: o.patternStamp.pattern, aligned: o.patternStamp.aligned };
    case "eraser":
      return { type: "erase" };
    case "background-eraser": {
      const b = o.backgroundEraser;
      return { type: "background-eraser", tolerance: b.tolerance, sampling: b.sampling, contiguous: b.contiguous, protect_foreground: b.protectForeground };
    }
    case "clone":
    case "heal": {
      const opts = id === "clone" ? o.clone : o.heal;
      const doc = useDocs.getState().active;
      if (!source || source.doc !== doc) {
        useUi.getState().notify("info", "Alt-click to set the source point first.");
        return null;
      }
      let offset: Vec;
      if (opts.aligned && alignedOffset && alignedOffset.doc === doc) offset = alignedOffset.offset;
      else {
        offset = { x: source.point.x - start.x, y: source.point.y - start.y };
        alignedOffset = { doc: doc ?? -1, offset };
      }
      return { type: id, offset: [offset.x, offset.y], sample_merged: opts.sampleMerged };
    }
    case "spot-heal":
      return { type: "spot-heal", mode: o.spotHeal.mode };
    case "blur":
    case "sharpen":
    case "smudge":
      return { type: id, strength: o.retouch.strength };
    case "dodge":
    case "burn":
      return { type: id, range: o.tone.range, exposure: o.tone.exposure };
    case "sponge":
      return { type: "sponge", saturate: o.tone.saturate };
  }
}

export function paintColor(target: Target, c: Rgba): Rgba {
  if (target === "pixels") return c;
  // Masks store luminance.
  const l = 0.2126 * c.r + 0.7152 * c.g + 0.0722 * c.b;
  return { r: l, g: l, b: l, a: 1 };
}

let stroke: StrokeSession | null = null;
let strokeStart: Vec | null = null;
let lastPoint: Vec | null = null;
let hoverAt: ToolEvent | null = null;

function point(e: ToolEvent): StrokePoint {
  return { x: e.doc.x, y: e.doc.y, pressure: e.pointerType === "mouse" ? 1 : Math.max(0.01, e.pressure), tilt_x: e.tiltX, tilt_y: e.tiltY };
}

/** Stroke parameters of a painting or retouching tool from its current
 *  options (also used by Stroke Path); `null` when the tool cannot paint yet. */
export function strokeParamsFor(id: StrokeToolId, target: Target, start: Vec): StrokeParams | null {
  const t = useTools.getState();
  const o = optionsFor(id);
  const kind = kindFor(id, start);
  if (!kind) return null;
  return {
    ...brushParams(o),
    opacity: o.opacity,
    flow: o.flow,
    color: paintColor(target, t.foreground),
    background: paintColor(target, t.background),
    blend_mode: id === "brush" || id === "pencil" ? o.blendMode : "normal",
    kind,
    target,
    smoothing: o.smoothing,
    seed: Math.floor(Math.random() * 2 ** 31),
  };
}

function makeStrokeTool(id: StrokeToolId): Tool {
  return {
    id,
    cursor: () => "none",
    down(e, ctx) {
      if (e.alt && (id === "clone" || id === "heal")) {
        source = { doc: ctx.doc, point: e.doc };
        alignedOffset = null;
        useUi.getState().notify("info", `Source set at ${Math.round(e.doc.x)}, ${Math.round(e.doc.y)}.`);
        ctx.redraw();
        return;
      }
      const docEntry = useDocs.getState().docs[ctx.doc];
      const target: Target = docEntry?.target ?? "pixels";
      const layerId = requireRaster(ctx);
      if (layerId === null) return;
      // Shift-click draws a straight line from the last point.
      const from = e.shift && lastPoint ? lastPoint : null;
      const params = strokeParamsFor(id, target, from ?? e.doc);
      if (!params) return;
      stroke = new StrokeSession(ctx.doc, layerId, params);
      strokeStart = e.doc;
      if (from) stroke.add({ x: from.x, y: from.y, pressure: 1 });
      stroke.add(point(e));
      lastPoint = e.doc;
    },
    drag(e, ctx, batch) {
      hoverAt = e;
      if (!stroke) return;
      if (e.shift && strokeStart) {
        // Straight segments constrained to 45° steps.
        const p = constrainAngle(strokeStart, e.doc);
        stroke.add({ x: p.x, y: p.y, pressure: point(e).pressure });
        lastPoint = p;
      } else {
        for (const b of batch) stroke.add(point(b));
        lastPoint = e.doc;
      }
      ctx.redraw();
    },
    up() {
      const s = stroke;
      stroke = null;
      strokeStart = null;
      void s?.end();
    },
    hover(e, ctx) {
      hoverAt = e;
      ctx.redraw();
    },
    key(e) {
      if (e.key === "Escape" && stroke) {
        void stroke.cancel();
        stroke = null;
        return true;
      }
      return false;
    },
    deactivate() {
      if (stroke) void stroke.end();
      stroke = null;
      hoverAt = null;
    },
    overlay(g, ctx) {
      const o = optionsFor(id);
      if (hoverAt) {
        const c = ctx.toScreen(hoverAt.doc);
        circle(g, c, (o.size / 2) * ctx.view.zoom);
        if (o.size * ctx.view.zoom < 8) crosshair(g, c, 4);
        if ((id === "clone" || id === "heal") && source && source.doc === ctx.doc) {
          const off = alignedOffset?.doc === ctx.doc ? alignedOffset.offset : null;
          const at = stroke && off ? { x: hoverAt.doc.x + off.x, y: hoverAt.doc.y + off.y } : source.point;
          crosshair(g, ctx.toScreen(at), 8);
        }
      }
    },
  };
}

export const brushTool = makeStrokeTool("brush");
export const pencilTool = makeStrokeTool("pencil");
export const colorReplaceTool = makeStrokeTool("color-replace");
export const mixerTool = makeStrokeTool("mixer");
export const historyBrushTool = makeStrokeTool("history-brush");
export const eraserTool = makeStrokeTool("eraser");
export const backgroundEraserTool = makeStrokeTool("background-eraser");
export const cloneTool = makeStrokeTool("clone");
export const patternStampTool = makeStrokeTool("pattern-stamp");
export const healTool = makeStrokeTool("heal");
export const spotHealTool = makeStrokeTool("spot-heal");
export const blurTool = makeStrokeTool("blur");
export const sharpenTool = makeStrokeTool("sharpen");
export const smudgeTool = makeStrokeTool("smudge");
export const dodgeTool = makeStrokeTool("dodge");
export const burnTool = makeStrokeTool("burn");
export const spongeTool = makeStrokeTool("sponge");

// ------------------------------------------------------------------ bucket

/** The layer a pixel tool edits. The Quick Mask and alpha channels are document planes: any layer (or none) may be active while editing them. */
function requireRaster(ctx: ToolContext): number | null {
  if (isPlaneTarget(useDocs.getState().docs[ctx.doc]?.target ?? "pixels")) return ctx.info.activeLayer ?? 0;
  const layer = activeLayer(ctx.info);
  if (!layer) {
    useUi.getState().notify("warning", "Select a layer first.");
    return null;
  }
  if (layer.kind !== "raster") {
    useUi.getState().notify("warning", `“${layer.name}” is a ${layer.kind} layer; rasterize it first.`);
    return null;
  }
  return layer.id;
}

export const bucketTool: Tool = {
  id: "bucket",
  cursor: () => "crosshair",
  down(e, ctx) {
    const id = requireRaster(ctx);
    if (id === null) return;
    const x = Math.floor(e.doc.x);
    const y = Math.floor(e.doc.y);
    if (x < 0 || y < 0 || x >= ctx.info.width || y >= ctx.info.height) return;
    const t = useTools.getState();
    const o = t.options.bucket;
    const target = useDocs.getState().docs[ctx.doc]?.target ?? "pixels";
    void run(
      {
        cmd: "bucket-fill",
        id,
        x,
        y,
        target,
        source: o.fill === "pattern" && o.pattern ? { type: "pattern", id: o.pattern } : { type: "color", color: paintColor(target, t.foreground) },
        tolerance: Math.round(o.tolerance),
        contiguous: o.contiguous,
        anti_alias: o.antiAlias,
        sample_merged: o.sampleMerged,
        options: { opacity: o.opacity, blend_mode: o.blendMode, preserve_transparency: false },
      },
      { busy: "Filling…" },
    );
  },
};

// ------------------------------------------------------------ magic eraser

export const magicEraserTool: Tool = {
  id: "magic-eraser",
  cursor: () => "crosshair",
  down(e, ctx) {
    if (isPlaneTarget(useDocs.getState().docs[ctx.doc]?.target ?? "pixels")) {
      useUi.getState().notify("warning", "The Magic Eraser works on layer pixels; leave the mask or channel first.");
      return;
    }
    const id = requireRaster(ctx);
    if (id === null) return;
    const x = Math.floor(e.doc.x);
    const y = Math.floor(e.doc.y);
    if (x < 0 || y < 0 || x >= ctx.info.width || y >= ctx.info.height) return;
    const t = useTools.getState();
    const o = t.options.magicEraser;
    void run(
      {
        cmd: "magic-erase",
        id,
        x,
        y,
        options: { tolerance: Math.round(o.tolerance), contiguous: o.contiguous, anti_alias: o.antiAlias, sample_merged: o.sampleMerged, opacity: o.opacity, background: t.background },
      },
      { busy: "Erasing…" },
    );
  },
};

// ------------------------------------------------------------------ gradient

export function gradientPreset(preset: string, fg: Rgba, bg: Rgba, custom?: Gradient | null): Gradient {
  if (preset === "custom" && custom && custom.color_stops.length >= 2) return custom;
  const c = (x: Rgba): [number, number, number] => [x.r, x.g, x.b];
  switch (preset) {
    case "fg-transparent":
      return { color_stops: [{ pos: 0, color: c(fg) }, { pos: 1, color: c(fg) }], opacity_stops: [{ pos: 0, opacity: 1 }, { pos: 1, opacity: 0 }] };
    case "black-white":
      return { color_stops: [{ pos: 0, color: [0, 0, 0] }, { pos: 1, color: [1, 1, 1] }], opacity_stops: [{ pos: 0, opacity: 1 }, { pos: 1, opacity: 1 }] };
    case "spectrum": {
      const hues: [number, number, number][] = [
        [1, 0, 0],
        [1, 1, 0],
        [0, 1, 0],
        [0, 1, 1],
        [0, 0, 1],
        [1, 0, 1],
        [1, 0, 0],
      ];
      return { color_stops: hues.map((color, i) => ({ pos: i / (hues.length - 1), color })), opacity_stops: [{ pos: 0, opacity: 1 }, { pos: 1, opacity: 1 }], interpolation: "linear" };
    }
    default:
      return { color_stops: [{ pos: 0, color: c(fg) }, { pos: 1, color: c(bg) }], opacity_stops: [{ pos: 0, opacity: 1 }, { pos: 1, opacity: 1 }] };
  }
}

let gradientDrag: { start: Vec; end: Vec } | null = null;

export const gradientTool: Tool = {
  id: "gradient",
  cursor: () => "crosshair",
  down(e) {
    gradientDrag = { start: e.doc, end: e.doc };
  },
  drag(e, ctx) {
    if (!gradientDrag) return;
    gradientDrag.end = e.shift ? constrainAngle(gradientDrag.start, e.doc) : e.doc;
    ctx.redraw();
  },
  up(_e, ctx) {
    const d = gradientDrag;
    gradientDrag = null;
    ctx.redraw();
    if (!d || Math.hypot(d.end.x - d.start.x, d.end.y - d.start.y) * ctx.view.zoom < 3) return;
    const id = requireRaster(ctx);
    if (id === null) return;
    const t = useTools.getState();
    const o = t.options.gradient;
    const target = useDocs.getState().docs[ctx.doc]?.target ?? "pixels";
    void run(
      {
        cmd: "gradient",
        id,
        target,
        gradient: { gradient: gradientPreset(o.preset, paintColor(target, t.foreground), paintColor(target, t.background), o.custom), shape: o.shape, start: d.start, end: d.end, reverse: o.reverse, dither: o.dither },
        options: { opacity: o.opacity, blend_mode: o.blendMode, preserve_transparency: false },
      },
      { busy: "Rendering gradient…" },
    );
  },
  overlay(g, ctx) {
    if (!gradientDrag) return;
    const a = ctx.toScreen(gradientDrag.start);
    const b = ctx.toScreen(gradientDrag.end);
    contrastPath(g, polyPath([a, b], false), false);
    crosshair(g, a, 5);
    crosshair(g, b, 5);
  },
};

// ---------------------------------------------------------------- eyedropper

async function sample(e: ToolEvent, ctx: ToolContext): Promise<void> {
  const o = useTools.getState().options.eyedropper;
  const x = Math.floor(e.doc.x);
  const y = Math.floor(e.doc.y);
  if (x < 0 || y < 0 || x >= ctx.info.width || y >= ctx.info.height) return;
  try {
    const [r, g, b, a] = await engine().call("sample-color", { doc: ctx.doc, x, y, radius: o.radius, merged: o.merged, layer: ctx.info.activeLayer });
    if (a <= 0) return;
    const c = { r, g, b, a: 1 };
    if (e.alt) useTools.getState().setBackground(c);
    else useTools.getState().setForeground(c);
  } catch (err) {
    notifyError(err);
  }
}

export const eyedropperTool: Tool = {
  id: "eyedropper",
  cursor: () => "crosshair",
  down(e, ctx) {
    void sample(e, ctx);
  },
  drag(e, ctx) {
    void sample(e, ctx);
  },
};
