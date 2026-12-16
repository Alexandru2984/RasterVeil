import { create } from "zustand";
import type { DocInfo, LayerId, LayerInfo, RendererState, Target } from "@rasterveil/wasm-bridge";
import type { ViewParams } from "../lib/geometry";

/** How Select and Mask shows the selection while its dialog is open. */
export type SelectionView = "overlay" | "on-black" | "on-white" | "black-white" | "marching-ants" | "on-layers";

export interface DocEntry {
  id: number;
  info: DocInfo;
  /** Local project library key once saved (or autosaved). */
  projectId: string | null;
  /** File System Access handle for Save to the same file, when available. */
  fileHandle: FileSystemFileHandle | null;
  view: ViewParams | null;
  /** Label of a long-running operation, shown in the status bar. */
  busy: string | null;
  /** History cursor at the last autosave (to skip redundant autosaves). */
  autosavedAt: number | null;
  /** The recovery snapshot was created in this session for unsaved work. */
  ownsAutosave: boolean;
  /**
   * What painting, fills and filters edit: the active layer's pixels or
   * mask, the selection (Quick Mask) or an alpha channel.
   */
  target: Target;
  /** Channels panel view: composite shown, and alpha channels shown over it. */
  channelView: { composite: boolean; shown: number[] };
  /** Select and Mask view mode while its dialog is open. */
  selectionView: SelectionView | null;
  /** Linked cloud project and the version this document is based on. */
  cloud: { id: string; version: number } | null;
  /** View ▸ Proof Colors and Gamut Warning. */
  proof: { colors: boolean; gamut: boolean };
  /** The path shown and edited by the pen and path selection tools. */
  activePath: PathTarget | null;
}

/** A path the tools can edit: one of the Paths panel, a layer's vector
 *  mask or a shape layer's path. */
export type PathTarget = { doc: number } | { "vector-mask": LayerId } | { shape: LayerId };

interface DocsState {
  ready: boolean;
  version: string;
  /** Engine threads, and why only one when more were possible. */
  threads: { count: number; note: string | null } | null;
  fatal: string | null;
  docs: Record<number, DocEntry>;
  order: number[];
  active: number | null;
  frame: { ms: number; tiles: number } | null;
  /** Active viewport renderer (null until the canvas is attached). */
  renderer: RendererState | null;
  /** Incremented when the viewport needs a new canvas element. */
  canvasEpoch: number;
  add: (entry: Omit<DocEntry, "view" | "busy" | "fileHandle" | "autosavedAt" | "ownsAutosave" | "target" | "channelView" | "selectionView" | "cloud" | "proof" | "activePath"> & Partial<DocEntry>) => void;
  remove: (id: number) => void;
  setActive: (id: number | null) => void;
  setInfo: (id: number, info: DocInfo) => void;
  patch: (id: number, patch: Partial<DocEntry>) => void;
  setView: (id: number, view: ViewParams) => void;
  set: (patch: Partial<Pick<DocsState, "ready" | "version" | "threads" | "fatal" | "frame" | "renderer" | "canvasEpoch">>) => void;
}

export const useDocs = create<DocsState>((set) => ({
  ready: false,
  version: "",
  threads: null,
  fatal: null,
  docs: {},
  order: [],
  active: null,
  frame: null,
  renderer: null,
  canvasEpoch: 0,
  add: (entry) =>
    set((s) => ({
      docs: { ...s.docs, [entry.id]: { view: null, busy: null, fileHandle: null, autosavedAt: null, ownsAutosave: false, target: "pixels", channelView: { composite: true, shown: [] }, selectionView: null, cloud: null, proof: { colors: false, gamut: false }, activePath: null, ...entry } },
      order: [...s.order, entry.id],
      active: entry.id,
    })),
  remove: (id) =>
    set((s) => {
      const docs = { ...s.docs };
      delete docs[id];
      const order = s.order.filter((d) => d !== id);
      const idx = s.order.indexOf(id);
      const active = s.active === id ? (order[Math.min(idx, order.length - 1)] ?? null) : s.active;
      return { docs, order, active };
    }),
  setActive: (active) => set({ active }),
  setInfo: (id, info) =>
    set((s) => {
      const d = s.docs[id];
      if (!d) return {};
      // Mask editing ends when the active layer has no mask any more, and
      // channel editing when the channel is gone (deleted, or undone).
      const exists = (c: number) => info.channels.some((x) => x.id === c);
      const t = d.target;
      const target = (t === "mask" && !activeLayer(info)?.mask) || (typeof t === "object" && !exists(t.channel)) ? "pixels" : t;
      let channelView = d.channelView;
      if (channelView.shown.some((c) => !exists(c))) {
        const shown = channelView.shown.filter(exists);
        channelView = { composite: channelView.composite || shown.length === 0, shown };
      }
      return { docs: { ...s.docs, [id]: { ...d, info, target, channelView } } };
    }),
  patch: (id, patch) =>
    set((s) => {
      const d = s.docs[id];
      return d ? { docs: { ...s.docs, [id]: { ...d, ...patch } } } : {};
    }),
  setView: (id, view) =>
    set((s) => {
      const d = s.docs[id];
      return d ? { docs: { ...s.docs, [id]: { ...d, view } } } : {};
    }),
  set: (patch) => set(patch),
}));

/** Quick Mask or an alpha channel: a document plane rather than a layer's. */
export function isPlaneTarget(t: Target): boolean {
  return t === "selection" || typeof t === "object";
}

/** What edits apply to, when not the layer's pixels (for dialog titles). */
export function targetLabel(d: DocEntry): string | null {
  const t = d.target;
  if (t === "mask") return "mask";
  if (t === "selection") return "Quick Mask";
  if (typeof t === "object") return d.info.channels.find((c) => c.id === t.channel)?.name ?? "channel";
  return null;
}

export function activeDoc(): DocEntry | null {
  const s = useDocs.getState();
  return s.active === null ? null : (s.docs[s.active] ?? null);
}

export function useActiveDoc(): DocEntry | null {
  return useDocs((s) => (s.active === null ? null : (s.docs[s.active] ?? null)));
}

export function layerById(info: DocInfo, id: LayerId | null | undefined): LayerInfo | null {
  if (id === null || id === undefined) return null;
  return info.layers.find((l) => l.id === id) ?? null;
}

export function activeLayer(info: DocInfo): LayerInfo | null {
  return layerById(info, info.activeLayer);
}

/** Parent group of a layer (`null` for root). */
export function parentOf(info: DocInfo, id: LayerId): LayerId | null {
  for (const l of info.layers) if (l.children?.includes(id)) return l.id;
  return null;
}

/** Siblings (bottom → top) containing `id`. */
export function siblingsOf(info: DocInfo, id: LayerId): LayerId[] {
  const p = parentOf(info, id);
  if (p === null) return info.root;
  return layerById(info, p)?.children ?? [];
}

/** Layers whose pixels tools can paint on. */
export function isPaintable(l: LayerInfo | null): boolean {
  return l !== null && l.kind === "raster";
}
