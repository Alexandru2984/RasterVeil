/// <reference lib="webworker" />
// In-browser benchmark: the same engine operations on the CPU (WebAssembly)
// and on WebGPU, on deterministic fixtures, with transfers included in the
// GPU timings (uploads, read-back and the CPU write-back of results).
// See docs/performance/benchmark-methodology.md.

import * as singleThreaded from "@rasterveil/wasm-bridge/pkg";
import type { Engine } from "@rasterveil/wasm-bridge/pkg";
import wasmUrl from "@rasterveil/wasm-bridge/pkg/wasm?url";
import wasmMtUrl from "@rasterveil/wasm-bridge/pkg-mt/wasm?url";
import type { BenchOptions, BenchResult, BenchRow, Stat, WorkerMessage } from "./types";

declare const self: DedicatedWorkerGlobalScope;

function post(m: WorkerMessage): void {
  self.postMessage(m);
}

const channel = new MessageChannel();
const waiters: (() => void)[] = [];
channel.port1.onmessage = () => waiters.shift()?.();

/** Yields to the event loop without the 4 ms clamp of nested timers. */
function yieldTask(): Promise<void> {
  return new Promise((resolve) => {
    waiters.push(resolve);
    channel.port2.postMessage(0);
  });
}

async function until<T>(poll: () => T | undefined | false): Promise<T> {
  for (;;) {
    const r = poll();
    if (r !== undefined && r !== false) return r;
    await yieldTask();
  }
}

function stats(samples: number[]): Stat {
  const s = [...samples].sort((a, b) => a - b);
  const at = (i: number) => s[Math.max(0, Math.min(s.length - 1, i))] ?? NaN;
  const mid = (s.length - 1) / 2;
  return {
    n: s.length,
    min: at(0),
    median: (at(Math.floor(mid)) + at(Math.ceil(mid))) / 2,
    // Nearest-rank percentile.
    p95: at(Math.ceil(0.95 * s.length) - 1),
    max: at(s.length - 1),
    mean: s.reduce((a, b) => a + b, 0) / s.length,
  };
}

// ----------------------------------------------------------------- fixtures

/** xorshift32: deterministic noise independent of the browser. */
function rng(seed: number): () => number {
  let x = seed >>> 0 || 1;
  return () => {
    x ^= x << 13;
    x >>>= 0;
    x ^= x >>> 17;
    x ^= x << 5;
    x >>>= 0;
    return x / 4294967296;
  };
}

/** A photograph-like image: smooth gradients, grain and hard edges. */
function photo(w: number, h: number, seed: number, alpha: boolean): ImageData {
  const r = rng(seed);
  const img = new ImageData(w, h);
  const d = img.data;
  const fx = 1 + (seed % 5);
  for (let y = 0; y < h; y++) {
    for (let x = 0; x < w; x++) {
      const u = x / w;
      const v = y / h;
      const n = (r() - 0.5) * 24;
      const stripe = ((x >> 5) + (y >> 6)) % 7 === 0 ? 60 : 0;
      const i = (y * w + x) * 4;
      d[i] = 128 + 100 * Math.sin(u * fx * 3.1 + v) + n + stripe;
      d[i + 1] = 110 + 90 * Math.cos(v * fx * 2.3 - u) + n;
      d[i + 2] = 90 + 80 * Math.sin((u + v) * fx * 1.7) + n - stripe;
      d[i + 3] = alpha ? 255 * Math.min(1, Math.max(0, 1.2 - Math.hypot(u - 0.5, v - 0.5) * 1.6)) : 255;
    }
  }
  return img;
}

async function png(img: ImageData): Promise<Uint8Array> {
  const c = new OffscreenCanvas(img.width, img.height);
  c.getContext("2d")!.putImageData(img, 0, 0);
  const blob = await c.convertToBlob({ type: "image/png" });
  return new Uint8Array(await blob.arrayBuffer());
}

interface Fixture {
  doc: number;
  photoLayer: number;
  topLayer: number;
}

async function fixture(engine: Engine, w: number, h: number): Promise<Fixture> {
  const base = JSON.parse(engine.openImage(await png(photo(w, h, 7, false)), "bench.png", "convert")) as { doc: number };
  const doc = base.doc;
  const layers: number[] = [];
  const modes = ["multiply", "screen", "overlay"];
  for (let i = 0; i < modes.length; i++) {
    const r = JSON.parse(engine.importLayer(doc, await png(photo(w, h, 11 + i, true)), `Layer ${i + 1}`, false, "convert")) as { layer: number };
    layers.push(r.layer);
    engine.execute(doc, JSON.stringify({ cmd: "set-layer-props", id: r.layer, props: { blend_mode: modes[i], opacity: 0.8 } }));
  }
  const info = JSON.parse(engine.info(doc)) as { layers: { id: number; name: string }[] };
  const photoLayer = info.layers.find((l) => !layers.includes(l.id))?.id;
  const topLayer = layers.at(-1);
  if (photoLayer === undefined || topLayer === undefined) throw new Error("fixture: missing layers");
  return { doc, photoLayer, topLayer };
}

// --------------------------------------------------------------- operations

interface Op {
  key: string;
  label: string;
  /** Untimed preparation before each sample. */
  setup?: (f: Fixture) => void;
  cpu: (f: Fixture) => void;
  gpu: (f: Fixture) => Promise<void>;
  /** Untimed clean-up after each sample. */
  teardown?: (f: Fixture) => void;
}

function operations(engine: Engine, view: string): Op[] {
  let opacity = 0.8;
  const touch = (f: Fixture) => {
    opacity = opacity === 0.8 ? 0.79 : 0.8;
    engine.execute(f.doc, JSON.stringify({ cmd: "set-layer-props", id: f.topLayer, props: { opacity } }));
  };
  const undo = (f: Fixture) => {
    engine.execute(f.doc, JSON.stringify({ cmd: "undo" }));
  };
  const gpuIdle = async () => {
    if (engine.gpuIdleBegin()) await until(() => engine.gpuIdlePoll());
  };
  const filter = (key: string, label: string, filter: object): Op => {
    const cmd = (f: Fixture) => JSON.stringify({ cmd: "apply-filter", id: f.photoLayer, filter });
    return {
      key,
      label,
      cpu: (f) => {
        engine.execute(f.doc, cmd(f));
      },
      gpu: async (f) => {
        if (!engine.executeGpu(f.doc, cmd(f))) throw new Error(`${label} has no GPU path`);
        await until(() => engine.executeStep());
      },
      teardown: undo,
    };
  };
  return [
    {
      key: "composite",
      label: "Recomposite the view after a document-wide change",
      setup: touch,
      cpu: (f) => {
        engine.render(f.doc, view);
      },
      gpu: async (f) => {
        engine.render(f.doc, view);
        await gpuIdle();
      },
    },
    filter("gaussian-2", "Gaussian blur σ 2", { type: "gaussian-blur", radius: 2 }),
    filter("gaussian-8", "Gaussian blur σ 8", { type: "gaussian-blur", radius: 8 }),
    filter("gaussian-32", "Gaussian blur σ 32 (3 box passes)", { type: "gaussian-blur", radius: 32 }),
    filter("unsharp", "Unsharp mask (amount 1, σ 2)", { type: "unsharp-mask", amount: 1, radius: 2, threshold: 0 }),
    filter("sobel", "Edge detect (Sobel)", { type: "edge-detect", operator: "sobel" }),
    {
      key: "histogram",
      label: "Composite histogram after a change",
      setup: touch,
      cpu: (f) => {
        engine.histogram(f.doc);
      },
      gpu: async (f) => {
        if (!engine.histogramBegin(f.doc)) throw new Error("GPU histogram unavailable");
        await until(() => engine.histogramPoll(f.doc));
      },
    },
    {
      key: "thumbnail",
      label: "256 px composite thumbnail (PNG) after a change",
      setup: touch,
      cpu: (f) => {
        engine.thumbnailPng(f.doc, 256);
      },
      gpu: async (f) => {
        if (!engine.thumbnailBegin(f.doc, 256)) throw new Error("GPU thumbnail unavailable");
        await until(() => engine.thumbnailPoll(f.doc, 256));
      },
    },
  ];
}

async function sample(op: Op, f: Fixture, run: () => void | Promise<void>, opts: BenchOptions): Promise<Stat> {
  const times: number[] = [];
  for (let i = 0; i < opts.warmup + opts.iterations; i++) {
    op.setup?.(f);
    const t0 = performance.now();
    await run();
    const t = performance.now() - t0;
    op.teardown?.(f);
    if (i >= opts.warmup) times.push(t);
    await yieldTask();
  }
  return stats(times);
}

// --------------------------------------------------------------------- run

async function run(opts: BenchOptions): Promise<BenchResult> {
  const progress = (text: string) => post({ type: "progress", text });
  // Same choice as the editor (src/engine/worker.ts), without its fallback:
  // a benchmark must not silently measure another build.
  const threads = opts.threads > 0 ? opts.threads : Math.min(Math.max(navigator.hardwareConcurrency - 1, 1), 8);
  const multi = threads > 1;
  if (multi && !self.crossOriginIsolated) throw new Error("The multithreaded engine needs a cross-origin isolated page.");
  progress(`Loading the ${multi ? "multithreaded" : "single-threaded"} engine…`);
  const pkg = multi ? await import("@rasterveil/wasm-bridge/pkg-mt") : singleThreaded;
  const t0 = performance.now();
  const res = await fetch(multi ? wasmMtUrl : wasmUrl);
  const bytes = await res.arrayBuffer();
  const t1 = performance.now();
  const module = await WebAssembly.compile(bytes);
  const t2 = performance.now();
  await pkg.default({ module_or_path: module });
  const engine: Engine = new pkg.Engine();
  const t3 = performance.now();
  let poolMs: number | null = null;
  if (multi) {
    progress(`Starting ${threads} worker threads…`);
    await (pkg as typeof import("@rasterveil/wasm-bridge/pkg-mt")).initThreadPool(threads);
    poolMs = performance.now() - t3;
  }

  const result: BenchResult = {
    startedAt: new Date().toISOString(),
    options: opts,
    environment: {
      userAgent: navigator.userAgent,
      hardwareConcurrency: navigator.hardwareConcurrency,
      deviceMemory: (navigator as { deviceMemory?: number }).deviceMemory ?? null,
      crossOriginIsolated: self.crossOriginIsolated,
    },
    wasm: {
      bytes: bytes.byteLength,
      fetchMs: t1 - t0,
      compileMs: t2 - t1,
      instantiateMs: t3 - t2,
      engine: pkg.Engine.version(),
      threads: pkg.Engine.threads(),
      poolMs,
    },
    gpu: null,
    gpuError: null,
    rows: [],
  };

  progress(`Building a ${opts.width} × ${opts.height} document with 4 layers…`);
  const f = await fixture(engine, opts.width, opts.height);
  const vw = Math.min(1920, opts.width);
  const vh = Math.min(1080, opts.height);
  const view = JSON.stringify({ center_x: vw / 2, center_y: vh / 2, zoom: 1, rotation: 0, width: vw, height: vh });
  const ops = operations(engine, view);

  for (const op of ops) {
    progress(`CPU: ${op.label}…`);
    result.rows.push({ key: op.key, label: op.label, cpu: await sample(op, f, () => op.cpu(f), opts), gpu: null });
  }

  if (opts.gpu) {
    progress("Requesting a WebGPU device…");
    try {
      if (!("gpu" in navigator) || !navigator.gpu) throw new Error("This browser does not provide WebGPU.");
      const handle = await pkg.requestGpu();
      const canvas = new OffscreenCanvas(vw, vh);
      engine.attachGpu(handle, canvas, 384 * 1024 * 1024);
      handle.free();
      result.gpu = JSON.parse(engine.gpuInfo()) as BenchResult["gpu"];
    } catch (e) {
      result.gpuError = e instanceof Error ? e.message : String(e);
    }
    if (result.gpu) {
      for (const op of ops) {
        progress(`WebGPU: ${op.label}…`);
        const row = result.rows.find((r: BenchRow) => r.key === op.key);
        if (!row) continue;
        try {
          row.gpu = await sample(op, f, () => op.gpu(f), opts);
        } catch (e) {
          row.gpuError = e instanceof Error ? e.message : String(e);
        }
      }
      result.gpu = JSON.parse(engine.gpuInfo()) as BenchResult["gpu"];
    }
  }
  engine.free();
  return result;
}

self.onmessage = (ev: MessageEvent<{ type: "run"; options: BenchOptions }>) => {
  run(ev.data.options).then(
    (result) => post({ type: "result", result }),
    (e: unknown) => post({ type: "error", message: e instanceof Error ? e.message : String(e) }),
  );
};
