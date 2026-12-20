// Message protocol between the UI thread and the engine worker.
//
// Requests carry an id and receive exactly one response. The worker also
// posts unsolicited events (rendered frames, fatal errors).

import type { CalcOptions, Command, ImageSource, Target } from "./commands";
import type {
  AbrImport,
  Adjustment,
  AutoOptions,
  BitDepth,
  ColorStats,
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
  ProfilePolicy,
  PathRef,
  ProofView,
  VectorPath,
  Rgba,
  ViewState,
} from "./types";

export type RendererBackend = "webgpu" | "cpu";
/** "auto" uses WebGPU when the browser provides a usable adapter. */
export type RendererPreference = "auto" | "cpu";

export interface RenderStats {
  tiles_composited: number;
  cache_tiles: number;
  backend?: RendererBackend;
  /** Set when the GPU frame was not drawn (surface outdated or occluded). */
  skipped?: boolean;
  /** Set when the GPU failed during this frame (the renderer was detached). */
  gpuError?: string;
}

/** WebGPU adapter description reported by the engine. */
export interface GpuAdapterInfo {
  backend: string;
  adapter: string;
  driver: string;
  deviceType: string;
  /** True for software rasterizers (e.g. SwiftShader, llvmpipe). */
  software: boolean;
  maxTextureDimension2d: number;
  maxStorageBufferBindingSize: number;
  maxBufferSize: number;
  maxComputeInvocationsPerWorkgroup: number;
  maxComputeWorkgroupsPerDimension: number;
}

export interface GpuStatus {
  renderer: "webgpu";
  adapter: GpuAdapterInfo;
  budget: { arenaBytes: number; cacheBytes: number; stackBytes: number };
  allocatedBytes?: number;
  cacheTiles?: number;
  /** Processing submitted to the GPU since the renderer started. */
  work?: { filterChunks: number; histograms: number; offscreenFrames: number };
  format: string;
}

export interface RendererState {
  backend: RendererBackend;
  gpu: GpuStatus | null;
  /** Why the CPU renderer is used although WebGPU was allowed (null otherwise). */
  fallbackReason: string | null;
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
  /**
   * `threads`: worker threads for the engine (default: chosen from the
   * cores); 1 selects the single-threaded engine. Only the first call loads
   * the engine; later calls update the memory budget. `threadsNote` says why
   * the single-threaded engine runs when threads were possible.
   */
  init: { args: { memoryBudget: number; threads?: number }; result: { version: string; threads: number; threadsNote: string | null } };
  /**
   * Attaches the viewport canvas. With `renderer: "auto"` and a transferred
   * canvas the worker tries WebGPU first and falls back to the CPU renderer.
   * `gpuBudget` is the GPU memory budget in bytes.
   */
  "attach-canvas": {
    /**
     * `allowSoftwareGpu`: also use software WebGPU adapters (diagnostics and
     * tests; they are slower than the CPU renderer).
     */
    args: { canvas: OffscreenCanvas | null; renderer: RendererPreference; gpuBudget: number; allowSoftwareGpu?: boolean };
    result: { offscreen: boolean } & RendererState;
  };
  "renderer-state": { args: Record<string, never>; result: RendererState };
  /** Diagnostics: destroys the GPU device as a driver reset would. */
  "lose-gpu": { args: Record<string, never>; result: null };
  /** View ▸ Proof Setup: loads a CMYK profile; returns its description. */
  "set-proof-profile": { args: { bytes: ArrayBuffer }; result: string };
  /** Forgets the CMYK profile and turns every proof off. */
  "clear-proof-profile": { args: Record<string, never>; result: null };
  /** Proof Colors and Gamut Warning of a document's view. */
  "set-proof": { args: { doc: number; view: ProofView }; result: null };
  /** CMYK ink amounts (0–1) of a color in the document's space; null without a profile outside CMYK mode. */
  "cmyk-of": { args: { doc: number; rgb: [number, number, number] }; result: [number, number, number, number] | null };
  /** CIE L*a*b* values ([L, a, b]) of a color in the document's working space. */
  "lab-of": { args: { doc: number; rgb: [number, number, number] }; result: [number, number, number] };
  "path-data": { args: { doc: number; source: PathRef }; result: VectorPath };
  "create-document": {
    args: { name: string; width: number; height: number; depth: BitDepth; background: Rgba | null };
    result: OpenResult;
  };
  "open-image": { args: { bytes: ArrayBuffer; name: string; profiles: ProfilePolicy }; result: OpenResult };
  /** Image ▸ Calculations with Result: New Document. */
  "calculations-document": {
    args: { doc: number; source1: ImageSource; source2: ImageSource; mask: ImageSource | null; options: CalcOptions };
    result: OpenResult;
  };
  "open-project": { args: { bytes: ArrayBuffer }; result: OpenResult };
  "import-layer": {
    args: { doc: number; bytes: ArrayBuffer; name: string; smart: boolean; profiles: ProfilePolicy };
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
  /** The Levels that Auto Tone, Auto Contrast or Auto Color would apply to a layer. */
  "auto-levels": { args: { doc: number; layer: LayerId; target: Target; options: AutoOptions }; result: Adjustment };
  /** Lab statistics of a layer, or of the merged image when `layer` is null (Match Color). */
  "color-stats": { args: { doc: number; layer: LayerId | null; useSelection: boolean }; result: ColorStats };
  "selection-outline": { args: { doc: number; rect: IRect }; result: Int32Array<ArrayBuffer> | null };
  /** Coverage bytes of the selection (`channel` null) or an alpha channel, sampled over `rect`. */
  "mask-image": {
    args: { doc: number; channel: number | null; rect: IRect; width: number; height: number };
    result: Uint8Array<ArrayBuffer>;
  };
  "register-font": { args: { bytes: ArrayBuffer }; result: FaceInfo[] };
  fonts: { args: Record<string, never>; result: FaceInfo[] };
  /** Straight-alpha RGBA8 pattern for brush textures, the Pattern Stamp and pattern fills. */
  "register-pattern": { args: { key: string; width: number; height: number; rgba: ArrayBuffer }; result: null };
  /** Sampled brush tip: one coverage byte a pixel, 255 paints fully. */
  "register-brush-tip": { args: { key: string; width: number; height: number; coverage: ArrayBuffer }; result: null };
  "has-asset": { args: { kind: "pattern" | "brush-tip"; key: string }; result: boolean };
  "read-abr": { args: { bytes: ArrayBuffer }; result: AbrImport };
  /** The merged image in the selection's bounds (straight RGBA8, transparent outside the selection). */
  "selection-pixels": { args: { doc: number; maxSide: number }; result: { rect: IRect; rgba: Uint8Array<ArrayBuffer> } };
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
  /** The renderer backend changed (e.g. after a GPU device loss). */
  | ({ event: "renderer" } & RendererState)
  /**
   * The attached canvas holds a WebGPU context that can no longer be used:
   * the UI must attach a new canvas (the CPU renderer needs a 2D context).
   */
  | { event: "canvas-reset"; reason: string }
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
