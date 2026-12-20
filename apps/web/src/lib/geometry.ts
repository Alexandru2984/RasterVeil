// 2-D affine math for the viewport (mirrors engine_render::ViewState).

/** [a, b, c, d, e, f] — x' = a·x + c·y + e, y' = b·x + d·y + f (Canvas 2D order). */
export type Mat2D = [number, number, number, number, number, number];

export interface Vec {
  x: number;
  y: number;
}

/** View of one document: zoom is CSS pixels per document pixel. */
export interface ViewParams {
  zoom: number;
  cx: number;
  cy: number;
  /** Clockwise, radians. */
  rotation: number;
}

export const IDENTITY: Mat2D = [1, 0, 0, 1, 0, 0];

export function multiply(m: Mat2D, n: Mat2D): Mat2D {
  return [
    m[0] * n[0] + m[2] * n[1],
    m[1] * n[0] + m[3] * n[1],
    m[0] * n[2] + m[2] * n[3],
    m[1] * n[2] + m[3] * n[3],
    m[0] * n[4] + m[2] * n[5] + m[4],
    m[1] * n[4] + m[3] * n[5] + m[5],
  ];
}

export function invert(m: Mat2D): Mat2D {
  const det = m[0] * m[3] - m[1] * m[2];
  if (Math.abs(det) < 1e-12) return IDENTITY;
  const id = 1 / det;
  return [m[3] * id, -m[1] * id, -m[2] * id, m[0] * id, (m[2] * m[5] - m[3] * m[4]) * id, (m[1] * m[4] - m[0] * m[5]) * id];
}

export function apply(m: Mat2D, p: Vec): Vec {
  return { x: m[0] * p.x + m[2] * p.y + m[4], y: m[1] * p.x + m[3] * p.y + m[5] };
}

export const translate = (x: number, y: number): Mat2D => [1, 0, 0, 1, x, y];
export const scale = (sx: number, sy = sx): Mat2D => [sx, 0, 0, sy, 0, 0];
export function rotate(rad: number): Mat2D {
  const c = Math.cos(rad);
  const s = Math.sin(rad);
  return [c, s, -s, c, 0, 0];
}

/** Document → CSS-pixel screen transform for a viewport of `w × h` CSS px. */
export function docToScreen(v: ViewParams, w: number, h: number): Mat2D {
  return multiply(multiply(multiply(translate(w / 2, h / 2), rotate(v.rotation)), scale(v.zoom)), translate(-v.cx, -v.cy));
}

export function screenToDoc(v: ViewParams, w: number, h: number): Mat2D {
  return invert(docToScreen(v, w, h));
}

/** Fit a `dw × dh` document into a `w × h` viewport with a margin. */
export function fitView(dw: number, dh: number, w: number, h: number, margin = 0.9): ViewParams {
  const zoom = Math.max(1e-3, Math.min(w / dw, h / dh) * margin);
  return { zoom, cx: dw / 2, cy: dh / 2, rotation: 0 };
}

/** Zoom by `factor` keeping the screen point `anchor` (CSS px) fixed. */
export function zoomAt(v: ViewParams, factor: number, anchor: Vec, w: number, h: number): ViewParams {
  const zoom = clampZoom(v.zoom * factor);
  const before = apply(screenToDoc(v, w, h), anchor);
  const next = { ...v, zoom };
  const after = apply(screenToDoc(next, w, h), anchor);
  return { ...next, cx: v.cx + before.x - after.x, cy: v.cy + before.y - after.y };
}

/**
 * Combined two-finger pinch-zoom and pan: scales `base` by the finger
 * separation ratio while keeping the document point initially under the
 * midpoint of `(startA, startB)` pinned under the current midpoint of
 * `(curA, curB)`.
 */
export function pinchPanView(base: ViewParams, startA: Vec, startB: Vec, curA: Vec, curB: Vec, w: number, h: number): ViewParams {
  const startMid: Vec = { x: (startA.x + startB.x) / 2, y: (startA.y + startB.y) / 2 };
  const curMid: Vec = { x: (curA.x + curB.x) / 2, y: (curA.y + curB.y) / 2 };
  const startDist = distance(startA, startB);
  const curDist = distance(curA, curB);
  const factor = startDist >= 4 && curDist > 0 ? curDist / startDist : 1;
  const zoom = clampZoom(base.zoom * factor);
  const docAnchor = apply(screenToDoc(base, w, h), startMid);
  const next = { ...base, zoom };
  const docAtCurMid = apply(screenToDoc(next, w, h), curMid);
  return { ...next, cx: base.cx + docAnchor.x - docAtCurMid.x, cy: base.cy + docAnchor.y - docAtCurMid.y };
}

export const MIN_ZOOM = 0.01;
export const MAX_ZOOM = 64;
export function clampZoom(z: number): number {
  return Math.min(MAX_ZOOM, Math.max(MIN_ZOOM, z));
}

/** Preset zoom steps used by Zoom In / Zoom Out. */
export const ZOOM_STEPS = [0.01, 0.02, 0.03, 0.05, 0.0667, 0.1, 0.125, 0.1667, 0.25, 0.3333, 0.5, 0.6667, 1, 1.5, 2, 3, 4, 5, 6, 8, 12, 16, 24, 32, 48, 64];

export function nextZoomStep(z: number, dir: 1 | -1): number {
  if (dir > 0) return ZOOM_STEPS.find((s) => s > z * 1.001) ?? MAX_ZOOM;
  for (let i = ZOOM_STEPS.length - 1; i >= 0; i--) {
    const s = ZOOM_STEPS[i];
    if (s !== undefined && s < z * 0.999) return s;
  }
  return MIN_ZOOM;
}

export function distance(a: Vec, b: Vec): number {
  return Math.hypot(a.x - b.x, a.y - b.y);
}

export interface Rect {
  x: number;
  y: number;
  w: number;
  h: number;
}

/** Normalized rectangle spanned by two points. */
export function rectFrom(a: Vec, b: Vec): Rect {
  return { x: Math.min(a.x, b.x), y: Math.min(a.y, b.y), w: Math.abs(b.x - a.x), h: Math.abs(b.y - a.y) };
}

/** Constrains `b` so the rectangle from `a` is square (Shift-drag). */
export function constrainSquare(a: Vec, b: Vec): Vec {
  const dx = b.x - a.x;
  const dy = b.y - a.y;
  const s = Math.max(Math.abs(dx), Math.abs(dy));
  return { x: a.x + Math.sign(dx || 1) * s, y: a.y + Math.sign(dy || 1) * s };
}

/** Snaps the angle of `b` around `a` to 45° steps (Shift-drag of lines). */
export function constrainAngle(a: Vec, b: Vec, step = Math.PI / 4): Vec {
  const d = distance(a, b);
  const ang = Math.round(Math.atan2(b.y - a.y, b.x - a.x) / step) * step;
  return { x: a.x + Math.cos(ang) * d, y: a.y + Math.sin(ang) * d };
}

/** Row-major 3×3 homography from an affine matrix (engine command format). */
export function toMatrix3(m: Mat2D): [number, number, number, number, number, number, number, number, number] {
  return [m[0], m[2], m[4], m[1], m[3], m[5], 0, 0, 1];
}

/** Solves the projective transform mapping the unit square corners to `q`. */
function squareToQuad(q: [Vec, Vec, Vec, Vec]): number[] {
  const [p0, p1, p2, p3] = q;
  const dx1 = p1.x - p2.x;
  const dx2 = p3.x - p2.x;
  const dy1 = p1.y - p2.y;
  const dy2 = p3.y - p2.y;
  const sx = p0.x - p1.x + p2.x - p3.x;
  const sy = p0.y - p1.y + p2.y - p3.y;
  const den = dx1 * dy2 - dx2 * dy1;
  const g = den === 0 ? 0 : (sx * dy2 - dx2 * sy) / den;
  const hh = den === 0 ? 0 : (dx1 * sy - sx * dy1) / den;
  return [p1.x - p0.x + g * p1.x, p3.x - p0.x + hh * p3.x, p0.x, p1.y - p0.y + g * p1.y, p3.y - p0.y + hh * p3.y, p0.y, g, hh, 1];
}

function mul3(a: number[], b: number[]): number[] {
  const r = new Array<number>(9).fill(0);
  for (let i = 0; i < 3; i++)
    for (let j = 0; j < 3; j++) {
      let s = 0;
      for (let k = 0; k < 3; k++) s += (a[i * 3 + k] ?? 0) * (b[k * 3 + j] ?? 0);
      r[i * 3 + j] = s;
    }
  return r;
}

function inv3(m: number[]): number[] {
  const [a = 0, b = 0, c = 0, d = 0, e = 0, f = 0, g = 0, h = 0, i = 1] = m;
  const A = e * i - f * h;
  const B = -(d * i - f * g);
  const C = d * h - e * g;
  const det = a * A + b * B + c * C;
  if (Math.abs(det) < 1e-12) return [1, 0, 0, 0, 1, 0, 0, 0, 1];
  const id = 1 / det;
  return [A * id, -(b * i - c * h) * id, (b * f - c * e) * id, B * id, (a * i - c * g) * id, -(a * f - c * d) * id, C * id, -(a * h - b * g) * id, (a * e - b * d) * id];
}

/** Homography mapping rectangle `r` onto quad `q` (TL, TR, BR, BL). */
export function rectToQuad(r: Rect, q: [Vec, Vec, Vec, Vec]): [number, number, number, number, number, number, number, number, number] {
  const toUnit = inv3(squareToQuad([
    { x: r.x, y: r.y },
    { x: r.x + r.w, y: r.y },
    { x: r.x + r.w, y: r.y + r.h },
    { x: r.x, y: r.y + r.h },
  ]));
  const m = mul3(squareToQuad(q), toUnit);
  const n = m[8] || 1;
  return m.map((v) => v / n) as [number, number, number, number, number, number, number, number, number];
}

export function applyMatrix3(m: readonly number[], p: Vec): Vec {
  const w = (m[6] ?? 0) * p.x + (m[7] ?? 0) * p.y + (m[8] ?? 1);
  return { x: ((m[0] ?? 1) * p.x + (m[1] ?? 0) * p.y + (m[2] ?? 0)) / w, y: ((m[3] ?? 0) * p.x + (m[4] ?? 1) * p.y + (m[5] ?? 0)) / w };
}
