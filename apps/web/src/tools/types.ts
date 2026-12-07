import type { DocInfo } from "@rasterveil/wasm-bridge";
import type { Mat2D, ViewParams, Vec } from "../lib/geometry";
import type { ToolId } from "../state/tools";

export interface ToolEvent {
  /** Document coordinates (continuous; pixel (i, j) covers [i, i+1)). */
  doc: Vec;
  /** Viewport coordinates in CSS pixels. */
  screen: Vec;
  /** 0–1; mouse input reports 1. */
  pressure: number;
  tiltX: number;
  tiltY: number;
  shift: boolean;
  alt: boolean;
  /** Ctrl on Windows/Linux, Cmd on macOS. */
  mod: boolean;
  button: number;
  pointerType: string;
  detail: number;
}

export interface ToolContext {
  doc: number;
  info: DocInfo;
  view: ViewParams;
  /** Viewport size in CSS pixels. */
  width: number;
  height: number;
  toDoc: (p: Vec) => Vec;
  toScreen: (p: Vec) => Vec;
  /** Document → viewport (CSS px) transform. */
  docToScreen: Mat2D;
  setView: (v: ViewParams) => void;
  /** Requests an overlay repaint. */
  redraw: () => void;
}

export interface Tool {
  id: ToolId;
  cursor: (ctx: ToolContext, at: ToolEvent | null) => string;
  down?: (e: ToolEvent, ctx: ToolContext) => void;
  /** Pointer moved while pressed. `batch` holds coalesced events. */
  drag?: (e: ToolEvent, ctx: ToolContext, batch: ToolEvent[]) => void;
  up?: (e: ToolEvent, ctx: ToolContext) => void;
  /** Pointer moved without buttons. */
  hover?: (e: ToolEvent, ctx: ToolContext) => void;
  /** Keyboard while this tool is active; return true if handled. */
  key?: (e: KeyboardEvent, ctx: ToolContext) => boolean;
  /** Called when the tool is activated for a document. */
  activate?: (ctx: ToolContext) => void;
  /** Tool switched away or document changed: finish or abandon work. */
  deactivate?: (ctx: ToolContext | null) => void;
  /** Draws in viewport CSS pixels. */
  overlay?: (g: CanvasRenderingContext2D, ctx: ToolContext) => void;
}
