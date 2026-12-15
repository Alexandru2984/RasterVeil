// Quick Mask and alpha channel overlays, drawn on the viewport's 2-D overlay
// canvas above the rendered image (so they work with every renderer).

import type { IRect } from "@rasterveil/wasm-bridge";
import { engine } from "../engine/client";
import { apply, docToScreen, screenToDoc, type ViewParams } from "../lib/geometry";
import type { DocEntry, SelectionView } from "../state/docs";

/** Photoshop's Quick Mask default: masked areas tinted red at 50 %. */
export const QUICK_MASK_COLOR: [number, number, number] = [255, 0, 0];
export const QUICK_MASK_OPACITY = 0.5;

/** Select and Mask view modes drawn as a plane over the image. */
const SELECTION_VIEWS: Partial<Record<SelectionView, Omit<Plane, "key" | "channel">>> = {
  overlay: { gray: false, color: QUICK_MASK_COLOR, opacity: QUICK_MASK_OPACITY },
  "on-black": { gray: false, color: [0, 0, 0], opacity: 1 },
  "on-white": { gray: false, color: [255, 255, 255], opacity: 1 },
  "black-white": { gray: true, color: [0, 0, 0], opacity: 1 },
};

/** Whether the marching ants are hidden for this document's overlays. */
export function hidesAnts(entry: DocEntry): boolean {
  return entry.target === "selection" || (entry.selectionView !== null && entry.selectionView !== "marching-ants");
}

/** Largest overlay bitmap, in pixels (the view is sampled down to fit). */
const MAX_PIXELS = 4 << 20;

interface Plane {
  key: string;
  /** Alpha channel id, or null for the selection (Quick Mask). */
  channel: number | null;
  /** Opaque grayscale (a channel viewed alone) instead of a tint. */
  gray: boolean;
  color: [number, number, number];
  opacity: number;
}

interface Drawn {
  key: string;
  rect: IRect;
  image: HTMLCanvasElement;
}

/** Planes drawn over the image for a document, bottom to top. */
export function overlayPlanes(entry: DocEntry): Plane[] {
  const { composite, shown } = entry.channelView;
  const planes: Plane[] = entry.info.channels
    .filter((c) => shown.includes(c.id))
    .map((c, i) => ({ key: `c${c.id}:${c.color.join()}:${c.opacity}`, channel: c.id, gray: !composite && i === 0, color: c.color, opacity: c.opacity }));
  if (entry.target === "selection") planes.push({ key: "qm", channel: null, gray: false, color: QUICK_MASK_COLOR, opacity: QUICK_MASK_OPACITY });
  const sv = entry.selectionView ? SELECTION_VIEWS[entry.selectionView] : undefined;
  // Without a selection everything counts as selected, as for the Quick Mask.
  if (sv && entry.info.selection.active) planes.push({ key: `sv:${entry.selectionView ?? ""}`, channel: null, ...sv });
  return planes;
}

/** The visible part of the canvas, in document pixels. */
function visibleRect(info: { width: number; height: number }, view: ViewParams, w: number, h: number): IRect | null {
  const m = screenToDoc(view, w, h);
  const pts = [
    { x: 0, y: 0 },
    { x: w, y: 0 },
    { x: w, y: h },
    { x: 0, y: h },
  ].map((p) => apply(m, p));
  const x0 = Math.max(0, Math.floor(Math.min(...pts.map((p) => p.x))));
  const y0 = Math.max(0, Math.floor(Math.min(...pts.map((p) => p.y))));
  const x1 = Math.min(info.width, Math.ceil(Math.max(...pts.map((p) => p.x))));
  const y1 = Math.min(info.height, Math.ceil(Math.max(...pts.map((p) => p.y))));
  return x1 > x0 && y1 > y0 ? { x: x0, y: y0, w: x1 - x0, h: y1 - y0 } : null;
}

function toImage(cov: Uint8Array, w: number, h: number, p: Plane): HTMLCanvasElement {
  const rgba = new Uint8ClampedArray(w * h * 4);
  const [r, g, b] = p.color;
  for (let i = 0; i < cov.length; i++) {
    const v = cov[i] ?? 0;
    const o = i * 4;
    if (p.gray) {
      rgba[o] = v;
      rgba[o + 1] = v;
      rgba[o + 2] = v;
      rgba[o + 3] = 255;
    } else {
      // The tint marks masked (unselected) areas, as in Photoshop.
      rgba[o] = r;
      rgba[o + 1] = g;
      rgba[o + 2] = b;
      rgba[o + 3] = (255 - v) * p.opacity;
    }
  }
  const c = document.createElement("canvas");
  c.width = w;
  c.height = h;
  c.getContext("2d")?.putImageData(new ImageData(rgba, w, h), 0, 0);
  return c;
}

/**
 * Fetches the coverage of the visible area for each plane and keeps the
 * bitmaps for drawing. Requests are coalesced: at most one is in flight,
 * and a request made meanwhile runs once it ends, with the latest state.
 */
export class MaskOverlay {
  private drawn: Drawn[] = [];
  private doc: number | null = null;
  private busy = false;
  private again = false;
  private state: { entry: DocEntry; w: number; h: number; dpr: number } | null = null;

  constructor(private readonly onChange: () => void) {}

  request(entry: DocEntry | null, w: number, h: number, dpr: number): void {
    if (!entry || !entry.view || overlayPlanes(entry).length === 0) {
      this.state = null;
      if (this.drawn.length) {
        this.drawn = [];
        this.onChange();
      }
      return;
    }
    this.state = { entry, w, h, dpr };
    if (this.busy) {
      this.again = true;
      return;
    }
    void this.fetch();
  }

  /** Re-fetches with the last state (pixels changed without new info). */
  refresh(): void {
    if (this.state) this.request(this.state.entry, this.state.w, this.state.h, this.state.dpr);
  }

  private async fetch(): Promise<void> {
    this.busy = true;
    try {
      do {
        this.again = false;
        const st = this.state;
        if (!st?.entry.view) break;
        const { entry, w, h, dpr } = st;
        const view = entry.view;
        if (!view) break;
        const rect = visibleRect(entry.info, view, w, h);
        const out: Drawn[] = [];
        if (rect) {
          let s = Math.min(1, view.zoom * dpr);
          s = Math.min(s, Math.sqrt(MAX_PIXELS / (rect.w * rect.h)));
          const width = Math.max(1, Math.min(rect.w, Math.ceil(rect.w * s)));
          const height = Math.max(1, Math.min(rect.h, Math.ceil(rect.h * s)));
          for (const p of overlayPlanes(entry)) {
            const cov = await engine().call("mask-image", { doc: entry.id, channel: p.channel, rect, width, height });
            out.push({ key: p.key, rect, image: toImage(cov, width, height, p) });
          }
        }
        this.doc = entry.id;
        this.drawn = out;
        this.onChange();
      } while (this.again && this.state);
    } catch {
      // The document closed or the channel was deleted meanwhile; the next
      // info update requests again.
    } finally {
      this.busy = false;
    }
  }

  draw(g: CanvasRenderingContext2D, doc: number, view: ViewParams, w: number, h: number, dpr: number): void {
    if (this.doc !== doc || !this.drawn.length) return;
    const m = docToScreen(view, w, h);
    g.save();
    g.transform(m[0], m[1], m[2], m[3], m[4], m[5]);
    // Smooth when the view samples the plane down; crisp pixels when zoomed in.
    g.imageSmoothingEnabled = view.zoom * dpr < 1;
    for (const d of this.drawn) g.drawImage(d.image, d.rect.x, d.rect.y, d.rect.w, d.rect.h);
    g.restore();
  }
}
