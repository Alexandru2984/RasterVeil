// Points that an open dialog places on the canvas: the center of Lens Flare,
// Lighting Effects, Iris Blur or Tilt-Shift, the pins of Field Blur, and the
// colors Replace Color samples.
// While a pick is registered, the viewport sends presses on the canvas here
// instead of to the current tool, and draws the points on its overlay.

import type { Vec } from "../lib/geometry";
import type { ToolContext } from "../tools/types";

export interface CanvasPick {
  /** Points in document coordinates. */
  marks: Vec[];
  /** A press away from every point: returns the point to drag, if any. */
  place: (p: Vec, keys: { shift: boolean; alt: boolean }) => number | null;
  /** Point `i` dragged to `p`. */
  move: (i: number, p: Vec, final: boolean) => void;
}

let current: CanvasPick | null = null;

const redraw = () => window.dispatchEvent(new Event("rv-redraw"));

export function setCanvasPick(p: CanvasPick | null): void {
  current = p;
  redraw();
}

export function canvasPick(): CanvasPick | null {
  return current;
}

/** The point within `radius` screen pixels of `screen`, if any. */
export function pickAt(ctx: ToolContext, screen: Vec, radius = 9): number | null {
  if (!current) return null;
  let best: number | null = null;
  let dist = radius;
  current.marks.forEach((m, i) => {
    const s = ctx.toScreen(m);
    const d = Math.hypot(s.x - screen.x, s.y - screen.y);
    if (d <= dist) {
      dist = d;
      best = i;
    }
  });
  return best;
}

export function drawPickMarks(g: CanvasRenderingContext2D, ctx: ToolContext): void {
  if (!current) return;
  for (const m of current.marks) {
    const s = ctx.toScreen(m);
    g.beginPath();
    g.arc(s.x, s.y, 6, 0, Math.PI * 2);
    g.lineWidth = 3;
    g.strokeStyle = "rgba(0,0,0,0.7)";
    g.stroke();
    g.lineWidth = 1.5;
    g.strokeStyle = "#fff";
    g.stroke();
    g.beginPath();
    g.arc(s.x, s.y, 1.5, 0, Math.PI * 2);
    g.fillStyle = "#fff";
    g.fill();
  }
}
