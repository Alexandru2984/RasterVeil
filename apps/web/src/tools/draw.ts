// Overlay drawing helpers: high-contrast lines visible on any image.

import type { Vec } from "../lib/geometry";
import type { ToolContext } from "./types";

export function contrastPath(g: CanvasRenderingContext2D, path: Path2D, dashed = true, phase = 0): void {
  g.save();
  g.lineWidth = 1;
  g.setLineDash([]);
  g.strokeStyle = "rgba(0,0,0,0.85)";
  g.stroke(path);
  if (dashed) {
    g.setLineDash([4, 4]);
    g.lineDashOffset = -phase;
  }
  g.strokeStyle = "rgba(255,255,255,0.95)";
  g.stroke(path);
  g.restore();
}

export function polyPath(points: readonly Vec[], close: boolean): Path2D {
  const p = new Path2D();
  points.forEach((pt, i) => (i === 0 ? p.moveTo(pt.x, pt.y) : p.lineTo(pt.x, pt.y)));
  if (close && points.length > 2) p.closePath();
  return p;
}

/** Document-space polygon mapped to the screen. */
export function docPoly(ctx: ToolContext, points: readonly Vec[], close: boolean): Path2D {
  return polyPath(points.map(ctx.toScreen), close);
}

export function docRectPoints(x: number, y: number, w: number, h: number): Vec[] {
  return [
    { x, y },
    { x: x + w, y },
    { x: x + w, y: y + h },
    { x, y: y + h },
  ];
}

export function docEllipse(ctx: ToolContext, x: number, y: number, w: number, h: number, segments = 72): Path2D {
  const pts: Vec[] = [];
  for (let i = 0; i < segments; i++) {
    const a = (i / segments) * Math.PI * 2;
    pts.push({ x: x + w / 2 + (Math.cos(a) * w) / 2, y: y + h / 2 + (Math.sin(a) * h) / 2 });
  }
  return docPoly(ctx, pts, true);
}

export function handle(g: CanvasRenderingContext2D, p: Vec, size = 7, fill = "#ffffff"): void {
  g.save();
  g.fillStyle = fill;
  g.strokeStyle = "rgba(0,0,0,0.9)";
  g.lineWidth = 1;
  g.fillRect(Math.round(p.x - size / 2) + 0.5, Math.round(p.y - size / 2) + 0.5, size - 1, size - 1);
  g.strokeRect(Math.round(p.x - size / 2) + 0.5, Math.round(p.y - size / 2) + 0.5, size - 1, size - 1);
  g.restore();
}

export function circle(g: CanvasRenderingContext2D, c: Vec, r: number, dashed = false): void {
  const p = new Path2D();
  p.arc(c.x, c.y, Math.max(0.5, r), 0, Math.PI * 2);
  contrastPath(g, p, dashed);
}

export function crosshair(g: CanvasRenderingContext2D, c: Vec, size = 6): void {
  const p = new Path2D();
  p.moveTo(c.x - size, c.y);
  p.lineTo(c.x + size, c.y);
  p.moveTo(c.x, c.y - size);
  p.lineTo(c.x, c.y + size);
  contrastPath(g, p, false);
}

/** Small text label with a dark background (dimensions, angles). */
export function label(g: CanvasRenderingContext2D, at: Vec, text: string): void {
  g.save();
  g.font = "11px system-ui, sans-serif";
  const w = g.measureText(text).width + 8;
  g.fillStyle = "rgba(20,20,22,0.85)";
  g.fillRect(at.x + 12, at.y + 12, w, 18);
  g.fillStyle = "#e8eaed";
  g.fillText(text, at.x + 16, at.y + 25);
  g.restore();
}
