/// <reference lib="webworker" />
// Engine worker: hosts the WebAssembly engine, executes requests from the
// UI thread and renders the viewport into a transferred OffscreenCanvas
// (or posts ImageBitmaps when OffscreenCanvas is unavailable).
//
// Rendering backends: WebGPU (engine-gpu, presenting into the canvas'
// WebGPU context) when allowed and available, otherwise the CPU renderer
// drawing through a 2D context. The GPU holds only derived data, so a lost
// device costs nothing but a recomposite: the worker re-initializes WebGPU
// on the same canvas, or asks the UI for a fresh canvas for the CPU path
// (a canvas that has a WebGPU context cannot provide a 2D one).

import * as singleThreaded from "@rasterveil/wasm-bridge/pkg";
import type { Engine } from "@rasterveil/wasm-bridge/pkg";
import wasmUrl from "@rasterveil/wasm-bridge/pkg/wasm?url";
import wasmMtUrl from "@rasterveil/wasm-bridge/pkg-mt/wasm?url";
import {
  toErrorPayload,
  type Api,
  type Args,
  type DocInfo,
  type IRect,
  type EventMessage,
  type Op,
  type GpuStatus,
  type RenderStats,
  type RendererPreference,
  type RendererState,
  type RequestMessage,
  type ResponseMessage,
  type Result,
  type ViewState,
} from "@rasterveil/wasm-bridge";

declare const self: DedicatedWorkerGlobalScope;

/** The engine build in use; both builds export the same API. */
type EngineModule = Pick<typeof singleThreaded, "Engine" | "requestGpu">;
let api: EngineModule = singleThreaded;
/** The instance's linear memory (frames are read from it). */
let wasm: { memory: WebAssembly.Memory } | null = null;
let engine: Engine | null = null;
let threads = { count: 1, note: null as string | null };
let crashed = false;

let canvas: OffscreenCanvas | null = null;
let ctx: OffscreenCanvasRenderingContext2D | null = null;
let gpuBudget = 0;
/** Whether software WebGPU adapters may be used (`?gpu=software`). */
let softwareGpu = false;
let renderer: RendererState = { backend: "cpu", gpu: null, fallbackReason: null };
/** Device re-initializations after losses; bounded to avoid a reset loop. */
let gpuRecoveries = 0;
const MAX_GPU_RECOVERIES = 3;
let gpuWatch: ReturnType<typeof setInterval> | null = null;
let viewDoc: number | null = null;
let view: ViewState | null = null;
let renderQueued = false;

function post(m: ResponseMessage | EventMessage, transfer: Transferable[] = []): void {
  self.postMessage(m, transfer);
}

function need(): Engine {
  if (crashed) throw new Error(JSON.stringify({ code: "engine_crashed", message: "The engine stopped after an internal error. Reload to continue; autosaved work can be recovered." }));
  if (!engine) throw new Error(JSON.stringify({ code: "not_ready", message: "The engine is still loading." }));
  return engine;
}

function info(doc: number): DocInfo {
  return JSON.parse(need().info(doc)) as DocInfo;
}

function scheduleRender(): void {
  if (renderQueued) return;
  renderQueued = true;
  setTimeout(renderNow, 0);
}

function message(e: unknown): string {
  const p = toErrorPayload(e);
  return p.message;
}

/** Worker threads by default: every core but the one the UI keeps, capped
 *  because each worker costs memory and gains flatten beyond about 8. */
const MAX_THREADS = 8;
/** A pool whose workers never report ready must not block the engine. */
const POOL_TIMEOUT_MS = 10_000;

/**
 * Loads the multithreaded engine when the page is cross-origin isolated
 * (shared WebAssembly memory needs SharedArrayBuffer) and more than one
 * thread is useful; otherwise, or when it fails to start, the
 * single-threaded engine.
 */
async function loadEngine(requested: number | undefined): Promise<{ count: number; note: string | null }> {
  const n = requested ?? Math.min(Math.max((navigator.hardwareConcurrency || 1) - 1, 1), MAX_THREADS);
  let note: string | null;
  if (n < 2) {
    note = requested !== undefined ? "one thread requested" : "only one core is available";
  } else if (!self.crossOriginIsolated || typeof SharedArrayBuffer !== "function") {
    note = "the page is not cross-origin isolated, so shared memory is unavailable";
  } else {
    try {
      const mt = await import("@rasterveil/wasm-bridge/pkg-mt");
      wasm = await mt.default({ module_or_path: wasmMtUrl });
      let timer: ReturnType<typeof setTimeout> | undefined;
      const timeout = new Promise<never>((_, reject) => {
        timer = setTimeout(() => reject(new Error(`the worker pool did not start within ${POOL_TIMEOUT_MS / 1000} s`)), POOL_TIMEOUT_MS);
      });
      try {
        await Promise.race([mt.initThreadPool(n), timeout]);
      } finally {
        clearTimeout(timer);
      }
      api = mt;
      return { count: n, note: null };
    } catch (e) {
      note = `the multithreaded engine failed to start: ${message(e)}`;
      console.warn(`RasterVeil: ${note}; using the single-threaded engine.`);
    }
  }
  api = singleThreaded;
  wasm = await singleThreaded.default({ module_or_path: wasmUrl });
  return { count: 1, note };
}

/** Tries to present through WebGPU on the attached canvas. */
async function startGpu(c: OffscreenCanvas): Promise<RendererState> {
  const eng = need();
  if (!("gpu" in navigator) || !navigator.gpu) {
    return { backend: "cpu", gpu: null, fallbackReason: "This browser does not provide WebGPU." };
  }
  let handle;
  try {
    handle = await api.requestGpu();
  } catch (e) {
    return { backend: "cpu", gpu: null, fallbackReason: message(e) };
  }
  const adapter = JSON.parse(handle.info()) as { adapter?: string; software?: boolean } | null;
  if (adapter?.software && !softwareGpu) {
    // Measured: software rasterizers composite one to two orders of
    // magnitude slower than the WebAssembly renderer (docs/performance).
    handle.free();
    const name = adapter.adapter ? ` (${adapter.adapter})` : "";
    return { backend: "cpu", gpu: null, fallbackReason: `WebGPU is only available through a software rasterizer${name}, which is slower than the CPU renderer.` };
  }
  try {
    eng.attachGpu(handle, c, gpuBudget);
  } catch (e) {
    handle.free();
    return { backend: "cpu", gpu: null, fallbackReason: message(e) };
  }
  handle.free();
  return { backend: "webgpu", gpu: JSON.parse(eng.gpuInfo()) as GpuStatus, fallbackReason: null };
}

function switchToCpu(c: OffscreenCanvas | null, reason: string | null): boolean {
  engine?.detachGpu();
  stopGpuWatch();
  ctx = c ? c.getContext("2d", { alpha: false, desynchronized: true }) : null;
  renderer = { backend: "cpu", gpu: null, fallbackReason: reason };
  // A canvas that already holds a WebGPU context cannot provide a 2D one.
  return c === null || ctx !== null;
}

function startGpuWatch(): void {
  stopGpuWatch();
  // Device loss is reported asynchronously; poll the engine's health flag
  // so that an idle viewport recovers without waiting for user input.
  gpuWatch = setInterval(() => {
    if (engine?.gpuFailed()) scheduleRender();
  }, 1000);
}

function stopGpuWatch(): void {
  if (gpuWatch !== null) clearInterval(gpuWatch);
  gpuWatch = null;
}

/** Called after the GPU renderer failed and was detached by the engine. */
async function recoverGpu(reason: string): Promise<void> {
  const c = canvas;
  if (!c) return;
  if (gpuRecoveries < MAX_GPU_RECOVERIES) {
    gpuRecoveries++;
    const next = await startGpu(c);
    if (c !== canvas) return; // replaced meanwhile
    if (next.backend === "webgpu") {
      renderer = next;
      startGpuWatch();
      post({ event: "renderer", ...renderer });
      scheduleRender();
      return;
    }
  }
  const why = `The GPU renderer stopped (${reason}); using the CPU renderer.`;
  if (switchToCpu(c, why)) {
    post({ event: "renderer", ...renderer });
    scheduleRender();
  } else {
    canvas = null;
    post({ event: "renderer", ...renderer });
    post({ event: "canvas-reset", reason: why });
  }
}

function renderNow(): void {
  renderQueued = false;
  if (!engine || !wasm || crashed || viewDoc === null || !view) return;
  const doc = viewDoc;
  const v = view;
  const t0 = performance.now();
  let stats: RenderStats;
  try {
    stats = JSON.parse(engine.render(doc, JSON.stringify(v))) as RenderStats;
  } catch (e) {
    handleCrash(e);
    return;
  }
  if (stats.backend === "webgpu") {
    if (stats.gpuError !== undefined) {
      stopGpuWatch();
      void recoverGpu(stats.gpuError);
    } else if (stats.skipped) {
      // Surface reconfigured; draw again on the next turn.
      setTimeout(scheduleRender, 16);
    } else {
      post({ event: "frame", doc, stats, ms: performance.now() - t0, bitmap: null });
    }
    return;
  }
  stats.backend = "cpu";
  // The multithreaded engine's memory is shared, and ImageData cannot wrap
  // shared memory: the frame is copied out then.
  const shared = !(wasm.memory.buffer instanceof ArrayBuffer);
  let pixels = new Uint8ClampedArray(wasm.memory.buffer, engine.framePtr(), engine.frameLen());
  if (shared) pixels = pixels.slice();
  if (canvas && ctx) {
    if (canvas.width !== v.width || canvas.height !== v.height) {
      canvas.width = v.width;
      canvas.height = v.height;
    }
    ctx.putImageData(new ImageData(pixels, v.width, v.height), 0, 0);
    post({ event: "frame", doc, stats, ms: performance.now() - t0, bitmap: null });
  } else {
    const copy = new ImageData(shared ? pixels : pixels.slice(), v.width, v.height);
    void createImageBitmap(copy).then((bitmap) => {
      post({ event: "frame", doc, stats, ms: performance.now() - t0, bitmap }, [bitmap]);
    });
  }
}

/**
 * Waits for GPU work started by the engine. Buffer read-backs complete on
 * the worker's event loop, so the engine is polled between turns.
 */
async function untilDone<T>(poll: () => T | undefined): Promise<T> {
  for (;;) {
    const r = poll();
    if (r !== undefined) return r;
    await new Promise((resolve) => setTimeout(resolve, 2));
  }
}

function gpuActive(): boolean {
  return renderer.backend === "webgpu" && engine !== null;
}

function handleCrash(e: unknown): boolean {
  if (e instanceof WebAssembly.RuntimeError) {
    crashed = true;
    post({ event: "fatal", message: e.message });
    return true;
  }
  return false;
}

type Handler<K extends Op> = (args: Args<K>) => Result<K> | Promise<Result<K>>;
type Handlers = { [K in Op]: Handler<K> };

const transfers: Transferable[] = [];
function keep<T extends { buffer: ArrayBufferLike }>(v: T): T {
  if (v.buffer instanceof ArrayBuffer) transfers.push(v.buffer);
  return v;
}

const handlers: Handlers = {
  async init({ memoryBudget, threads: requested }) {
    if (!engine) {
      threads = await loadEngine(requested);
      engine = new api.Engine();
    }
    engine.setMemoryBudget(memoryBudget);
    return { version: api.Engine.version(), threads: threads.count, threadsNote: threads.note };
  },
  async "attach-canvas"({ canvas: c, renderer: pref, gpuBudget: budget, allowSoftwareGpu = false }) {
    const eng = need();
    eng.detachGpu();
    stopGpuWatch();
    canvas = c;
    ctx = null;
    gpuBudget = budget;
    softwareGpu = allowSoftwareGpu;
    gpuRecoveries = 0;
    let state: RendererState = { backend: "cpu", gpu: null, fallbackReason: null };
    if (c && pref === ("auto" satisfies RendererPreference)) {
      state = await startGpu(c);
    } else if (!c && pref === "auto") {
      state.fallbackReason = "The browser cannot transfer the canvas to a worker.";
    }
    if (state.backend === "webgpu") {
      renderer = state;
      startGpuWatch();
    } else if (!switchToCpu(c, state.fallbackReason)) {
      // WebGPU configured the canvas and then failed.
      canvas = null;
      post({ event: "canvas-reset", reason: state.fallbackReason ?? "WebGPU setup failed." });
    }
    scheduleRender();
    return { offscreen: c !== null, ...renderer };
  },
  "renderer-state"() {
    if (renderer.backend === "webgpu" && engine) {
      const gpu = JSON.parse(engine.gpuInfo()) as GpuStatus | null;
      return { ...renderer, gpu };
    }
    return renderer;
  },
  "lose-gpu"() {
    need().loseGpu();
    scheduleRender();
    return null;
  },
  "set-proof-profile"({ bytes }) {
    const description = need().setProofProfile(new Uint8Array(bytes));
    scheduleRender();
    return description;
  },
  "clear-proof-profile"() {
    need().clearProofProfile();
    scheduleRender();
    return null;
  },
  "set-proof"({ doc, view }) {
    need().setProof(doc, JSON.stringify(view));
    scheduleRender();
    return null;
  },
  "cmyk-of"({ doc, rgb }) {
    return JSON.parse(need().cmykOf(doc, rgb[0], rgb[1], rgb[2])) as Result<"cmyk-of">;
  },
  "lab-of"({ doc, rgb }) {
    return JSON.parse(need().labOf(doc, rgb[0], rgb[1], rgb[2])) as Result<"lab-of">;
  },
  "path-data"({ doc, source }) {
    return JSON.parse(need().pathData(doc, JSON.stringify(source))) as Result<"path-data">;
  },
  "create-document"({ name, width, height, depth, background }) {
    const doc = need().createDocument(name, width, height, depth, JSON.stringify(background));
    return { doc, info: info(doc), warnings: [] };
  },
  "calculations-document"({ doc, source1, source2, mask, options }) {
    const id = need().calculationsDocument(doc, JSON.stringify({ source1, source2, mask, options }));
    return { doc: id, info: info(id), warnings: [] };
  },
  "open-image"({ bytes, name, profiles }) {
    const r = JSON.parse(need().openImage(new Uint8Array(bytes), name, profiles)) as { doc: number; warnings: string[] };
    return { doc: r.doc, info: info(r.doc), warnings: r.warnings };
  },
  "open-project"({ bytes }) {
    const r = JSON.parse(need().openProject(new Uint8Array(bytes))) as { doc: number; warnings: string[] };
    return { doc: r.doc, info: info(r.doc), warnings: r.warnings };
  },
  "import-layer"({ doc, bytes, name, smart, profiles }) {
    const r = JSON.parse(need().importLayer(doc, new Uint8Array(bytes), name, smart, profiles)) as { layer: number; warnings: string[] };
    if (doc === viewDoc) scheduleRender();
    return { layer: r.layer, warnings: r.warnings, info: info(doc) };
  },
  "save-project"({ doc }) {
    const bytes = keep(need().saveProject(doc) as Uint8Array<ArrayBuffer>);
    const thumb = api.Engine.projectThumbnail(bytes) as Uint8Array<ArrayBuffer> | undefined;
    return { bytes, thumbnail: thumb ? keep(thumb) : null };
  },
  "close-document"({ doc }) {
    need().closeDocument(doc);
    if (viewDoc === doc) viewDoc = null;
    return null;
  },
  async execute({ doc, command, info: withInfo = true }) {
    const eng = need();
    const json = JSON.stringify(command);
    // Filters with a GPU path run there while WebGPU presents the view; the
    // engine falls back to the CPU per chunk when the GPU cannot take one.
    const out = gpuActive() && eng.executeGpu(doc, json) ? await untilDone(() => eng.executeStep()) : eng.execute(doc, json);
    const r = JSON.parse(out) as Omit<Result<"execute">, "info">;
    if (doc === viewDoc) scheduleRender();
    return { ...r, info: withInfo ? info(doc) : null };
  },
  info({ doc }) {
    return info(doc);
  },
  view({ doc, view: v }) {
    viewDoc = doc;
    view = v;
    scheduleRender();
    return null;
  },
  "layer-thumbnail"({ doc, layer, size, mask }) {
    const raw = need().layerThumbnail(doc, layer, size, mask);
    const dv = new DataView(raw.buffer, raw.byteOffset, 8);
    const width = dv.getUint32(0, true);
    const height = dv.getUint32(4, true);
    const data = new Uint8ClampedArray(raw.slice(8).buffer);
    transfers.push(data.buffer);
    return { width, height, data };
  },
  async "thumbnail-png"({ doc, size }) {
    const eng = need();
    // With WebGPU the composite cache lives on the GPU: render there rather
    // than recompositing on the CPU.
    const png = gpuActive() && eng.thumbnailBegin(doc, size) ? await untilDone(() => eng.thumbnailPoll(doc, size)) : eng.thumbnailPng(doc, size);
    return keep(png as Uint8Array<ArrayBuffer>);
  },
  export({ doc, options }) {
    const r = need().export(doc, JSON.stringify(options));
    const meta = JSON.parse(r.meta()) as { mime: string; warnings: string[] };
    const bytes = keep(r.takeBytes() as Uint8Array<ArrayBuffer>);
    r.free();
    return { bytes, mime: meta.mime, warnings: meta.warnings };
  },
  async histogram({ doc }) {
    const eng = need();
    const out = gpuActive() && eng.histogramBegin(doc) ? await untilDone(() => eng.histogramPoll(doc)) : eng.histogram(doc);
    return JSON.parse(out) as Result<"histogram">;
  },
  "sample-color"({ doc, x, y, radius, merged, layer }) {
    return JSON.parse(need().sampleColor(doc, x, y, radius, merged, layer ?? undefined)) as Result<"sample-color">;
  },
  "auto-levels"({ doc, layer, target, options }) {
    return JSON.parse(need().autoLevels(doc, layer, JSON.stringify(target), JSON.stringify(options))) as Result<"auto-levels">;
  },
  "color-stats"({ doc, layer, useSelection }) {
    return JSON.parse(need().colorStats(doc, layer ?? undefined, useSelection)) as Result<"color-stats">;
  },
  "selection-outline"({ doc, rect }) {
    const r = need().selectionOutline(doc, rect.x, rect.y, rect.w, rect.h) as Int32Array<ArrayBuffer> | undefined;
    return r ? keep(r) : null;
  },
  "mask-image"({ doc, channel, rect, width, height }) {
    return keep(need().maskImage(doc, channel ?? undefined, rect.x, rect.y, rect.w, rect.h, width, height) as Uint8Array<ArrayBuffer>);
  },
  "register-font"({ bytes }) {
    const faces = JSON.parse(need().registerFont(new Uint8Array(bytes))) as Result<"register-font">;
    if (viewDoc !== null) scheduleRender();
    return faces;
  },
  fonts() {
    return JSON.parse(need().fonts()) as Result<"fonts">;
  },
  "register-pattern"({ key, width, height, rgba }) {
    need().registerPattern(key, width, height, new Uint8Array(rgba));
    return null;
  },
  "register-brush-tip"({ key, width, height, coverage }) {
    need().registerBrushTip(key, width, height, new Uint8Array(coverage));
    return null;
  },
  "has-asset"({ kind, key }) {
    return need().hasAsset(kind, key);
  },
  "selection-pixels"({ doc, maxSide }) {
    const r = need().selectionPixels(doc, maxSide);
    const rect = JSON.parse(r.meta()) as IRect;
    const rgba = keep(r.takeBytes() as Uint8Array<ArrayBuffer>);
    r.free();
    return { rect, rgba };
  },
  "read-abr"({ bytes }) {
    const r = api.Engine.readAbr(new Uint8Array(bytes));
    const meta = JSON.parse(r.meta()) as Omit<Result<"read-abr">, "tips"> & { tips: { width: number; height: number; offset: number }[] };
    const all = r.takeBytes();
    r.free();
    // One buffer per tip, so each can be stored on its own.
    const tips = meta.tips.map((t) => ({ width: t.width, height: t.height, data: keep(all.slice(t.offset, t.offset + t.width * t.height)) }));
    return { ...meta, tips };
  },
  "memory-stats"() {
    return JSON.parse(need().memoryStats()) as Result<"memory-stats">;
  },
  sniff({ bytes }) {
    return JSON.parse(api.Engine.sniff(new Uint8Array(bytes))) as Result<"sniff">;
  },
};

// Requests are processed strictly in order: an async handler (init) must
// finish before the next request runs.
let chain: Promise<void> = Promise.resolve();

self.onmessage = (ev: MessageEvent<RequestMessage>) => {
  const msg = ev.data;
  chain = chain.then(async () => {
    transfers.length = 0;
    try {
      const handler = handlers[msg.op] as Handler<Op>;
      const result = await handler(msg.args as Args<Op>);
      const t = transfers.splice(0);
      post({ id: msg.id, ok: true, result }, t);
    } catch (e) {
      transfers.length = 0;
      handleCrash(e);
      post({ id: msg.id, ok: false, error: toErrorPayload(e) });
    }
  });
};

export type { Api };
