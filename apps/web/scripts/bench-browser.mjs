#!/usr/bin/env node
// Runs the in-browser benchmark (/bench.html) with Playwright and writes the
// JSON result. Serve a production build first (`npx vite build && npx vite
// preview`), or point --url at a deployment.
//
//   node scripts/bench-browser.mjs [--url http://127.0.0.1:4173] [--size 1920x1080]
//        [--iterations 10] [--warmup 2] [--no-gpu] [--threads N] [--out result.json]
//        [--channel chrome] [--headed] [--swiftshader]
//
// Physical GPU numbers need a machine with a GPU and a browser that exposes
// it: typically `--channel chrome --headed`. `--swiftshader` enables
// Chromium's software WebGPU adapter (CPU emulation; correctness only).
// `--threads 1` measures the single-threaded engine, `--threads N` the
// multithreaded one with N workers (default: as the editor picks).

import { writeFileSync } from "node:fs";
import { chromium } from "@playwright/test";

const args = process.argv.slice(2);
const flag = (name) => args.includes(`--${name}`);
const value = (name, fallback) => {
  const i = args.indexOf(`--${name}`);
  return i >= 0 && i + 1 < args.length ? args[i + 1] : fallback;
};

const url = value("url", "http://127.0.0.1:4173").replace(/\/$/, "");
const [width, height] = value("size", "1920x1080").split("x").map(Number);
const options = {
  width,
  height,
  iterations: Number(value("iterations", "10")),
  warmup: Number(value("warmup", "2")),
  gpu: !flag("no-gpu"),
  threads: Number(value("threads", "0")),
};
const out = value("out", `bench-${width}x${height}.json`);
const launchArgs = ["--enable-unsafe-webgpu"];
if (flag("swiftshader")) launchArgs.push("--enable-features=Vulkan", "--use-vulkan=swiftshader", "--use-angle=swiftshader");

const browser = await chromium.launch({ channel: value("channel", undefined), headless: !flag("headed"), args: launchArgs });
try {
  const page = await browser.newPage();
  page.on("console", (m) => {
    if (m.type() === "error") console.error(`[page] ${m.text()}`);
  });
  await page.goto(`${url}/bench.html`);
  page.setDefaultTimeout(0);
  const result = await page.evaluate((o) => window.rvBench.run(o), options);
  writeFileSync(out, `${JSON.stringify(result, null, 2)}\n`);
  const f = (s) => (s ? s.median.toFixed(s.median < 10 ? 2 : 1).padStart(8) : "       –");
  console.log(`${result.wasm.engine} · ${result.environment.userAgent}`);
  console.log(`WebGPU: ${result.gpu ? `${result.gpu.adapter.adapter} (${result.gpu.adapter.backend}${result.gpu.adapter.software ? ", SOFTWARE adapter: not GPU performance" : ""})` : result.gpuError ?? "not measured"}`);
  console.log(`Engine threads: ${result.wasm.threads}${result.wasm.threads > 1 ? ` (pool started in ${result.wasm.poolMs.toFixed(0)} ms)` : " (single-threaded engine)"}`);
  console.log(`WASM ${(result.wasm.bytes / 1048576).toFixed(2)} MiB, compile ${result.wasm.compileMs.toFixed(0)} ms, instantiate ${result.wasm.instantiateMs.toFixed(0)} ms`);
  console.log(`${"operation".padEnd(52)} cpu med  gpu med  (ms)`);
  for (const r of result.rows) console.log(`${r.label.padEnd(52)}${f(r.cpu)} ${f(r.gpu)}${r.gpuError ? `  ${r.gpuError}` : ""}`);
  console.log(`wrote ${out}`);
} finally {
  await browser.close();
}
