import type { GpuStatus } from "@rasterveil/wasm-bridge";

export interface BenchOptions {
  width: number;
  height: number;
  iterations: number;
  warmup: number;
  /** Also measure the WebGPU paths when the browser provides an adapter. */
  gpu: boolean;
  /**
   * Engine threads: 1 runs the single-threaded engine, more the
   * multithreaded one with a pool of that many workers (it needs a
   * cross-origin isolated page); 0 picks like the editor.
   */
  threads: number;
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
  wasm: {
    bytes: number;
    fetchMs: number;
    compileMs: number;
    instantiateMs: number;
    engine: string;
    /** Threads the CPU column ran on (1: the single-threaded engine). */
    threads: number;
    /** Starting the worker pool (multithreaded engine only). */
    poolMs: number | null;
  };
  gpu: GpuStatus | null;
  gpuError: string | null;
  rows: BenchRow[];
}

export type WorkerMessage = { type: "progress"; text: string } | { type: "result"; result: BenchResult } | { type: "error"; message: string };
