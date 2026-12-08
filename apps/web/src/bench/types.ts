import type { GpuStatus } from "@rasterveil/wasm-bridge";

export interface BenchOptions {
  width: number;
  height: number;
  iterations: number;
  warmup: number;
  /** Also measure the WebGPU paths when the browser provides an adapter. */
  gpu: boolean;
}

/** Milliseconds. */
export interface Stat {
  n: number;
  min: number;
  median: number;
  p95: number;
  max: number;
  mean: number;
}

export interface BenchRow {
  key: string;
  label: string;
  cpu: Stat;
  gpu: Stat | null;
  gpuError?: string;
}

export interface BenchResult {
  startedAt: string;
  options: BenchOptions;
  environment: {
    userAgent: string;
    hardwareConcurrency: number;
    deviceMemory: number | null;
    crossOriginIsolated: boolean;
  };
  wasm: { bytes: number; fetchMs: number; compileMs: number; instantiateMs: number; engine: string };
  gpu: GpuStatus | null;
  gpuError: string | null;
  rows: BenchRow[];
}

export type WorkerMessage = { type: "progress"; text: string } | { type: "result"; result: BenchResult } | { type: "error"; message: string };
