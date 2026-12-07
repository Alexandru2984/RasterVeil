// Message protocol between the UI thread and the engine worker.
//
// Requests carry an id and receive exactly one response. The worker also
// posts unsolicited events (rendered frames, fatal errors).

import type { Command } from "./commands";
import type {
  BitDepth,
  CommandResult,
  DocInfo,
  EngineErrorPayload,
  ExportOptions,
  FaceInfo,
  Histogram,
  ImageFormat,
  IRect,
  LayerId,
  MemoryStats,
  Rgba,
  ViewState,
} from "./types";

export interface RenderStats {
  tiles_composited: number;
  cache_tiles: number;
}

export interface Thumbnail {
  width: number;
  height: number;
  /** Straight RGBA8. */
  data: Uint8ClampedArray<ArrayBuffer>;
}

export interface OpenResult {
  doc: number;
  info: DocInfo;
  warnings: string[];
}

export interface ExecuteResult<T = unknown> extends CommandResult<T> {
  /** Fresh document snapshot after the command (`null` when not requested). */
  info: DocInfo | null;
}

/** Request arguments and results, keyed by operation name. */
export interface Api {
  init: { args: { memoryBudget: number }; result: { version: string } };
  "attach-canvas": { args: { canvas: OffscreenCanvas | null }; result: { offscreen: boolean } };
  "create-document": {
    args: { name: string; width: number; height: number; depth: BitDepth; background: Rgba | null };
    result: OpenResult;
  };
  "open-image": { args: { bytes: ArrayBuffer; name: string }; result: OpenResult };
  "open-project": { args: { bytes: ArrayBuffer }; result: OpenResult };
  "import-layer": {
    args: { doc: number; bytes: ArrayBuffer; name: string; smart: boolean };
    result: { layer: LayerId; warnings: string[]; info: DocInfo };
  };
  "save-project": { args: { doc: number }; result: { bytes: Uint8Array<ArrayBuffer>; thumbnail: Uint8Array<ArrayBuffer> | null } };
  "close-document": { args: { doc: number }; result: null };
  /** `info: false` skips the document snapshot (e.g. for stroke batches). */
  execute: { args: { doc: number; command: Command; info?: boolean }; result: ExecuteResult };
  info: { args: { doc: number }; result: DocInfo };
  /** Sets what the attached canvas shows; rendering is scheduled by the worker. */
  view: { args: { doc: number | null; view: ViewState }; result: null };
  "layer-thumbnail": { args: { doc: number; layer: LayerId; size: number; mask: boolean }; result: Thumbnail };
  "thumbnail-png": { args: { doc: number; size: number }; result: Uint8Array<ArrayBuffer> };
  export: {
    args: { doc: number; options: ExportOptions };
    result: { bytes: Uint8Array<ArrayBuffer>; mime: string; warnings: string[] };
  };
  histogram: { args: { doc: number }; result: Histogram };
  "sample-color": {
    args: { doc: number; x: number; y: number; radius: number; merged: boolean; layer: LayerId | null };
    result: [number, number, number, number];
  };
  "selection-outline": { args: { doc: number; rect: IRect }; result: Int32Array<ArrayBuffer> | null };
  "register-font": { args: { bytes: ArrayBuffer }; result: FaceInfo[] };
  fonts: { args: Record<string, never>; result: FaceInfo[] };
  "register-pattern": { args: { width: number; height: number; rgba: ArrayBuffer }; result: number };
  "memory-stats": { args: Record<string, never>; result: MemoryStats };
  sniff: { args: { bytes: ArrayBuffer }; result: ImageFormat };
}

export type Op = keyof Api;
export type Args<K extends Op> = Api[K]["args"];
export type Result<K extends Op> = Api[K]["result"];

export interface RequestMessage<K extends Op = Op> {
  id: number;
  op: K;
  args: Args<K>;
}

export type ResponseMessage =
  | { id: number; ok: true; result: unknown }
  | { id: number; ok: false; error: EngineErrorPayload };

export type EventMessage =
  | { event: "frame"; doc: number; stats: RenderStats; ms: number; bitmap: ImageBitmap | null }
  | { event: "fatal"; message: string };

export type WorkerMessage = ResponseMessage | EventMessage;

export function isEvent(m: WorkerMessage): m is EventMessage {
  return "event" in m;
}

export class EngineError extends Error {
  readonly code: string;

  constructor(payload: EngineErrorPayload) {
    super(payload.message);
    this.name = "EngineError";
    this.code = payload.code;
  }
}

/** Parses the JSON error payload thrown by the WASM bindings. */
export function toErrorPayload(e: unknown): EngineErrorPayload {
  if (e instanceof Error) {
    try {
      const parsed = JSON.parse(e.message) as Partial<EngineErrorPayload>;
      if (typeof parsed.code === "string" && typeof parsed.message === "string") {
        return { code: parsed.code, message: parsed.message };
      }
    } catch {
      // Not a structured engine error.
    }
    return { code: e.name === "RuntimeError" ? "engine_crashed" : "internal", message: e.message };
  }
  return { code: "internal", message: String(e) };
}
