// Benchmark page: runs src/bench/bench.worker.ts and shows its results.
// Scripts can call `window.rvBench.run(options)` (see scripts/bench-browser.mjs).

import "./bench.css";
import type { BenchOptions, BenchResult, Stat, WorkerMessage } from "./types";

declare global {
  interface Window {
    rvBench: { run(options: BenchOptions): Promise<BenchResult>; last: BenchResult | null };
  }
}

const form = document.querySelector<HTMLFormElement>("#options")!;
const status = document.querySelector<HTMLParagraphElement>("#status")!;
const results = document.querySelector<HTMLElement>("#results")!;
const download = document.querySelector<HTMLButtonElement>("#download")!;
const runButton = form.querySelector<HTMLButtonElement>("button[type=submit]")!;

function el<K extends keyof HTMLElementTagNameMap>(tag: K, text?: string, cls?: string): HTMLElementTagNameMap[K] {
  const e = document.createElement(tag);
  if (text !== undefined) e.textContent = text;
  if (cls) e.className = cls;
  return e;
}

const ms = (v: number) => (v < 10 ? v.toFixed(2) : v < 100 ? v.toFixed(1) : v.toFixed(0));

function table(caption: string, head: string[], rows: string[][]): HTMLTableElement {
  const t = el("table");
  t.append(el("caption", caption));
  const tr = el("tr");
  for (const h of head) {
    const th = el("th", h);
    th.scope = "col";
    tr.append(th);
  }
  t.append(el("thead"));
  t.tHead!.append(tr);
  const body = el("tbody");
  for (const r of rows) {
    const row = el("tr");
    r.forEach((c, i) => {
      const cell = el(i === 0 ? "th" : "td", c);
      if (i === 0) (cell as HTMLTableCellElement).scope = "row";
      row.append(cell);
    });
    body.append(row);
  }
  t.append(body);
  return t;
}

const statCells = (s: Stat | null) => (s ? [ms(s.median), ms(s.p95), ms(s.min), ms(s.max)] : ["–", "–", "–", "–"]);

function show(r: BenchResult): void {
  results.replaceChildren();
  const software = r.gpu?.adapter.software === true;
  const env = [
    ["Engine", r.wasm.engine],
    ["Browser", r.environment.userAgent],
    ["Logical CPUs", String(r.environment.hardwareConcurrency)],
    ["Device memory", r.environment.deviceMemory ? `${r.environment.deviceMemory} GB (browser-rounded)` : "not reported"],
    ["Cross-origin isolated", r.environment.crossOriginIsolated ? "yes" : "no"],
    ["Engine threads", r.wasm.threads > 1 ? `${r.wasm.threads} (multithreaded engine; pool started in ${ms(r.wasm.poolMs ?? 0)} ms)` : "1 (single-threaded engine)"],
    ["WebAssembly", `${(r.wasm.bytes / 1048576).toFixed(2)} MiB; fetch ${ms(r.wasm.fetchMs)} ms, compile ${ms(r.wasm.compileMs)} ms, instantiate ${ms(r.wasm.instantiateMs)} ms`],
    ["WebGPU", r.gpu ? `${r.gpu.adapter.adapter || "unknown"} (${r.gpu.adapter.backend}, ${r.gpu.adapter.deviceType})${software ? " — software adapter" : ""}` : (r.gpuError ?? "not measured")],
  ];
  results.append(table("Environment", ["", "Value"], env));
  if (software) {
    results.append(el("p", "This WebGPU adapter is a software rasterizer: the WebGPU column measures CPU emulation and must not be read as GPU performance.", "warn"));
  }
  const rows = r.rows.map((row) => {
    const ratio = row.gpu ? row.cpu.median / row.gpu.median : null;
    return [row.label, ...statCells(row.cpu), ...statCells(row.gpu), ratio ? `${ratio.toFixed(2)}×` : (row.gpuError ?? "–")];
  });
  results.append(
    table(
      `${r.options.width} × ${r.options.height}, 4 layers, ${r.options.iterations} samples after ${r.options.warmup} warm-up runs (milliseconds)`,
      ["Operation", "CPU median", "CPU p95", "CPU min", "CPU max", "GPU median", "GPU p95", "GPU min", "GPU max", "CPU ÷ GPU"],
      rows,
    ),
  );
  results.append(el("p", "CPU ÷ GPU above 1 means the WebGPU path was faster in this browser on this device, transfers included.", "muted"));
}

function run(options: BenchOptions): Promise<BenchResult> {
  const worker = new Worker(new URL("./bench.worker.ts", import.meta.url), { type: "module" });
  runButton.disabled = true;
  download.disabled = true;
  results.replaceChildren();
  return new Promise<BenchResult>((resolve, reject) => {
    worker.onmessage = (ev: MessageEvent<WorkerMessage>) => {
      const m = ev.data;
      if (m.type === "progress") {
        status.textContent = m.text;
        return;
      }
      worker.terminate();
      runButton.disabled = false;
      if (m.type === "result") {
        window.rvBench.last = m.result;
        status.textContent = `Finished at ${new Date().toLocaleTimeString()}.`;
        download.disabled = false;
        show(m.result);
        resolve(m.result);
      } else {
        status.textContent = `Failed: ${m.message}`;
        reject(new Error(m.message));
      }
    };
    worker.onerror = (e) => {
      worker.terminate();
      runButton.disabled = false;
      status.textContent = `Failed: ${e.message}`;
      reject(new Error(e.message));
    };
    worker.postMessage({ type: "run", options });
  });
}

window.rvBench = { run, last: null };

form.addEventListener("submit", (e) => {
  e.preventDefault();
  const data = new FormData(form);
  const [width = 1920, height = 1080] = String(data.get("size")).split("x").map(Number);
  const clamp = (v: number, lo: number, hi: number) => Math.min(hi, Math.max(lo, Number.isFinite(v) ? v : lo));
  void run({
    width,
    height,
    iterations: clamp(Number(data.get("iterations")), 3, 50),
    warmup: clamp(Number(data.get("warmup")), 0, 10),
    gpu: data.get("gpu") === "on",
    threads: clamp(Number(data.get("threads")), 0, 64),
  }).catch(() => undefined);
});

download.addEventListener("click", () => {
  const r = window.rvBench.last;
  if (!r) return;
  const url = URL.createObjectURL(new Blob([JSON.stringify(r, null, 2)], { type: "application/json" }));
  const a = el("a");
  a.href = url;
  a.download = `rasterveil-bench-${r.startedAt.replace(/[:.]/g, "-")}.json`;
  a.click();
  setTimeout(() => URL.revokeObjectURL(url), 10_000);
});
