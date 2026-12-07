/// <reference lib="webworker" />
// Engine worker: hosts the WebAssembly engine, executes requests from the
// UI thread and renders the viewport into a transferred OffscreenCanvas
// (or posts ImageBitmaps when OffscreenCanvas is unavailable).

import init, { Engine, type InitOutput } from "@rasterveil/wasm-bridge/pkg";
import wasmUrl from "@rasterveil/wasm-bridge/pkg/wasm?url";
import {
  toErrorPayload,
  type Api,
  type Args,
  type DocInfo,
  type EventMessage,
  type Op,
  type RenderStats,
  type RequestMessage,
  type ResponseMessage,
  type Result,
  type ViewState,
} from "@rasterveil/wasm-bridge";

declare const self: DedicatedWorkerGlobalScope;

let wasm: InitOutput | null = null;
let engine: Engine | null = null;
let crashed = false;

let canvas: OffscreenCanvas | null = null;
let ctx: OffscreenCanvasRenderingContext2D | null = null;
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
  const pixels = new Uint8ClampedArray(wasm.memory.buffer, engine.framePtr(), engine.frameLen());
  if (canvas && ctx) {
    if (canvas.width !== v.width || canvas.height !== v.height) {
      canvas.width = v.width;
      canvas.height = v.height;
    }
    ctx.putImageData(new ImageData(pixels, v.width, v.height), 0, 0);
    post({ event: "frame", doc, stats, ms: performance.now() - t0, bitmap: null });
  } else {
    const copy = new ImageData(pixels.slice(), v.width, v.height);
    void createImageBitmap(copy).then((bitmap) => {
      post({ event: "frame", doc, stats, ms: performance.now() - t0, bitmap }, [bitmap]);
    });
  }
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
  async init({ memoryBudget }) {
    if (!engine) {
      wasm = await init({ module_or_path: wasmUrl });
      engine = new Engine();
    }
    engine.setMemoryBudget(memoryBudget);
    return { version: Engine.version() };
  },
  "attach-canvas"({ canvas: c }) {
    canvas = c;
    ctx = c ? c.getContext("2d", { alpha: false, desynchronized: true }) : null;
    scheduleRender();
    return { offscreen: ctx !== null };
  },
  "create-document"({ name, width, height, depth, background }) {
    const doc = need().createDocument(name, width, height, depth, JSON.stringify(background));
    return { doc, info: info(doc), warnings: [] };
  },
  "open-image"({ bytes, name }) {
    const r = JSON.parse(need().openImage(new Uint8Array(bytes), name)) as { doc: number; warnings: string[] };
    return { doc: r.doc, info: info(r.doc), warnings: r.warnings };
  },
  "open-project"({ bytes }) {
    const r = JSON.parse(need().openProject(new Uint8Array(bytes))) as { doc: number; warnings: string[] };
    return { doc: r.doc, info: info(r.doc), warnings: r.warnings };
  },
  "import-layer"({ doc, bytes, name, smart }) {
    const r = JSON.parse(need().importLayer(doc, new Uint8Array(bytes), name, smart)) as { layer: number; warnings: string[] };
    if (doc === viewDoc) scheduleRender();
    return { layer: r.layer, warnings: r.warnings, info: info(doc) };
  },
  "save-project"({ doc }) {
    const bytes = keep(need().saveProject(doc) as Uint8Array<ArrayBuffer>);
    const thumb = Engine.projectThumbnail(bytes) as Uint8Array<ArrayBuffer> | undefined;
    return { bytes, thumbnail: thumb ? keep(thumb) : null };
  },
  "close-document"({ doc }) {
    need().closeDocument(doc);
    if (viewDoc === doc) viewDoc = null;
    return null;
  },
  execute({ doc, command, info: withInfo = true }) {
    const r = JSON.parse(need().execute(doc, JSON.stringify(command))) as Omit<Result<"execute">, "info">;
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
  "thumbnail-png"({ doc, size }) {
    return keep(need().thumbnailPng(doc, size) as Uint8Array<ArrayBuffer>);
  },
  export({ doc, options }) {
    const r = need().export(doc, JSON.stringify(options));
    const meta = JSON.parse(r.meta()) as { mime: string; warnings: string[] };
    const bytes = keep(r.takeBytes() as Uint8Array<ArrayBuffer>);
    r.free();
    return { bytes, mime: meta.mime, warnings: meta.warnings };
  },
  histogram({ doc }) {
    return JSON.parse(need().histogram(doc)) as Result<"histogram">;
  },
  "sample-color"({ doc, x, y, radius, merged, layer }) {
    return JSON.parse(need().sampleColor(doc, x, y, radius, merged, layer ?? undefined)) as Result<"sample-color">;
  },
  "selection-outline"({ doc, rect }) {
    const r = need().selectionOutline(doc, rect.x, rect.y, rect.w, rect.h) as Int32Array<ArrayBuffer> | undefined;
    return r ? keep(r) : null;
  },
  "register-font"({ bytes }) {
    const faces = JSON.parse(need().registerFont(new Uint8Array(bytes))) as Result<"register-font">;
    if (viewDoc !== null) scheduleRender();
    return faces;
  },
  fonts() {
    return JSON.parse(need().fonts()) as Result<"fonts">;
  },
  "register-pattern"({ width, height, rgba }) {
    return need().registerPattern(width, height, new Uint8Array(rgba));
  },
  "memory-stats"() {
    return JSON.parse(need().memoryStats()) as Result<"memory-stats">;
  },
  sniff({ bytes }) {
    return JSON.parse(Engine.sniff(new Uint8Array(bytes))) as Result<"sniff">;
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
