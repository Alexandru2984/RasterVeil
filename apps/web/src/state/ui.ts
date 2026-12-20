import type { Adjustment, Filter } from "@rasterveil/wasm-bridge";
import { create } from "zustand";

export type ToastKind = "info" | "success" | "warning" | "error";

export interface Toast {
  id: number;
  kind: ToastKind;
  message: string;
  detail?: string;
}

/** Dialogs are identified by kind; `props` carries per-dialog input. */
export type DialogState =
  | { kind: "new-document" }
  | { kind: "image-size" }
  | { kind: "canvas-size" }
  | { kind: "apply-image" }
  | { kind: "calculations" }
  | { kind: "trim" }
  | { kind: "grayscale" }
  | { kind: "indexed-color" }
  | { kind: "duotone" }
  | { kind: "color-table" }
  | { kind: "proof-setup" }
  | { kind: "rotate-arbitrary" }
  | { kind: "color-space" }
  | { kind: "export" }
  | { kind: "filter"; filter: string; initial?: Filter }
  | { kind: "adjustment"; adjustment: string; asLayer: boolean; initial?: Adjustment }
  | { kind: "layer-style"; layer: number }
  | { kind: "modify-selection"; op: "feather" | "expand" | "contract" | "border" | "smooth" }
  | { kind: "color-range" }
  | { kind: "equalize" }
  | { kind: "fill"; contents?: "content-aware" }
  | { kind: "stroke" }
  | { kind: "save-path"; path: number }
  | { kind: "fill-path" }
  | { kind: "stroke-path" }
  | { kind: "make-selection" }
  | { kind: "make-work-path" }
  | { kind: "layer-comp"; comp?: number }
  | { kind: "new-artboard"; fromLayers?: boolean }
  | { kind: "export-artboards" }
  | { kind: "color-picker"; target: "foreground" | "background" }
  | { kind: "projects" }
  | { kind: "shortcuts" }
  | { kind: "about" }
  | { kind: "preferences" }
  | { kind: "account"; token?: { purpose: "verify-email" | "reset-password"; value: string } }
  | { kind: "layer-properties"; layer: number }
  | { kind: "smart-filters"; layer: number }
  | { kind: "displace" }
  | { kind: "confirm-close"; doc: number }
  | { kind: "save-selection" }
  | { kind: "select-and-mask" }
  | { kind: "camera-raw" }
  | { kind: "load-selection"; channel?: number }
  | { kind: "channel-options"; channel: number }
  | { kind: "new-action"; set?: string }
  | { kind: "new-action-set" }
  | { kind: "action-options"; set: string; action: string | null }
  | { kind: "insert-stop"; set: string; action: string; after: string | null }
  | { kind: "action-stop"; message: string; allowContinue: boolean }
  | { kind: "delete-action"; set: string; action: string | null }
  | { kind: "batch" }
  | { kind: "define-asset"; asset: "brush" | "pattern" }
  | { kind: "rename-asset"; asset: "preset" | "pattern"; id: string }
  | { kind: "warp-text"; layer?: number }
  | { kind: "content-aware-scale" }
  | { kind: "new-workspace" }
  | { kind: "auto-align" }
  | { kind: "auto-blend" }
  | { kind: "photomerge" }
  | { kind: "focus-stack" }
  | { kind: "merge-hdr" };

export type PanelId =
  | "layers"
  | "channels"
  | "paths"
  | "layer-comps"
  | "history"
  | "actions"
  | "properties"
  | "character"
  | "paragraph"
  | "color"
  | "swatches"
  | "gradients"
  | "patterns"
  | "styles"
  | "histogram"
  | "navigator"
  | "info"
  | "brushes"
  | "brush-settings"
  | "timeline";

interface UiState {
  dialog: DialogState | null;
  toasts: Toast[];
  panels: Record<PanelId, boolean>;
  showGuides: boolean;
  showSelection: boolean;
  showRulers: boolean;
  pointer: { x: number; y: number } | null;
  openDialog: (d: DialogState) => void;
  closeDialog: () => void;
  notify: (kind: ToastKind, message: string, detail?: string) => void;
  dismiss: (id: number) => void;
  togglePanel: (p: PanelId) => void;
  setPanels: (panels: Record<PanelId, boolean>) => void;
  set: (patch: Partial<Pick<UiState, "showGuides" | "showSelection" | "showRulers" | "pointer">>) => void;
}

let toastSeq = 0;

export const DEFAULT_PANELS: Record<PanelId, boolean> = {
  layers: true,
  channels: false,
  paths: false,
  "layer-comps": false,
  history: true,
  actions: false,
  properties: true,
  character: false,
  paragraph: false,
  color: true,
  swatches: false,
  gradients: false,
  patterns: false,
  styles: false,
  histogram: false,
  navigator: true,
  info: true,
  brushes: false,
  "brush-settings": false,
  timeline: false,
};

export const useUi = create<UiState>((set, get) => ({
  dialog: null,
  toasts: [],
  panels: { ...DEFAULT_PANELS },
  showGuides: true,
  showSelection: true,
  showRulers: true,
  pointer: null,
  openDialog: (dialog) => set({ dialog }),
  closeDialog: () => set({ dialog: null }),
  notify: (kind, message, detail) => {
    const id = ++toastSeq;
    // Collapse identical consecutive messages.
    const last = get().toasts.at(-1);
    if (last && last.message === message && last.kind === kind) return;
    set((s) => ({ toasts: [...s.toasts.slice(-4), { id, kind, message, detail }] }));
    const ttl = kind === "error" ? 9000 : kind === "warning" ? 7000 : 4000;
    setTimeout(() => get().dismiss(id), ttl);
  },
  dismiss: (id) => set((s) => ({ toasts: s.toasts.filter((t) => t.id !== id) })),
  togglePanel: (p) => set((s) => ({ panels: { ...s.panels, [p]: !s.panels[p] } })),
  setPanels: (panels) => set({ panels: { ...DEFAULT_PANELS, ...panels } }),
  set: (patch) => set(patch),
}));

/** Browser storage exhaustion (IndexedDB / Cache) surfaces as a DOMException. */
export function isQuotaError(e: unknown): boolean {
  return e instanceof DOMException && (e.name === "QuotaExceededError" || e.name === "NS_ERROR_DOM_QUOTA_REACHED");
}

export function notifyError(e: unknown, prefix?: string): void {
  const msg = isQuotaError(e)
    ? "Browser storage is full. Your open document is unaffected — free space by deleting projects in File ▸ Projects, or export the document to a file."
    : e instanceof Error
      ? e.message
      : String(e);
  const text = prefix ? `${prefix}: ${msg}` : msg;
  useUi.getState().notify("error", capitalize(text));
}

export function notifyWarnings(warnings: readonly string[]): void {
  for (const w of warnings) useUi.getState().notify("warning", w);
}

function capitalize(s: string): string {
  return s.charAt(0).toUpperCase() + s.slice(1);
}
