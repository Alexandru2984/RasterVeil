import { describe, expect, it } from "vitest";
import { apply, applyMatrix3, docToScreen, fitView, multiply, nextZoomStep, pinchPanView, rectToQuad, screenToDoc, zoomAt, ZOOM_STEPS, type ViewParams } from "./geometry";

const close = (a: number, b: number, eps = 1e-6) => expect(Math.abs(a - b)).toBeLessThan(eps);

describe("view transforms", () => {
  const v: ViewParams = { zoom: 2.5, cx: 400, cy: 300, rotation: 0.3 };

  it("maps the view center to the viewport center", () => {
    const p = apply(docToScreen(v, 1000, 800), { x: v.cx, y: v.cy });
    close(p.x, 500);
    close(p.y, 400);
  });

  it("screenToDoc inverts docToScreen", () => {
    const m = multiply(screenToDoc(v, 1000, 800), docToScreen(v, 1000, 800));
    [1, 0, 0, 1, 0, 0].forEach((x, i) => close(m[i] ?? NaN, x, 1e-9));
  });

  it("zoomAt keeps the anchor point fixed", () => {
    const anchor = { x: 123, y: 456 };
    const before = apply(screenToDoc(v, 1000, 800), anchor);
    const next = zoomAt(v, 1.7, anchor, 1000, 800);
    const after = apply(screenToDoc(next, 1000, 800), anchor);
    close(before.x, after.x, 1e-6);
    close(before.y, after.y, 1e-6);
    close(next.zoom, v.zoom * 1.7);
  });

  it("fitView fits the whole document with a margin", () => {
    const f = fitView(4000, 1000, 800, 600);
    expect(f.zoom * 4000).toBeLessThanOrEqual(800);
    expect(f.zoom * 1000).toBeLessThanOrEqual(600);
    expect(f.cx).toBe(2000);
  });

  it("zoom steps move strictly up and down", () => {
    for (const z of [0.013, 0.5, 1, 7, 63]) {
      expect(nextZoomStep(z, 1)).toBeGreaterThan(z);
      expect(nextZoomStep(z, -1)).toBeLessThan(z);
    }
    expect(nextZoomStep(ZOOM_STEPS.at(-1) ?? 64, 1)).toBe(64);
  });

  it("pinchPanView keeps the initial midpoint pinned under the current midpoint while zooming", () => {
    const startA = { x: 300, y: 300 };
    const startB = { x: 400, y: 300 };
    const curA = { x: 260, y: 340 };
    const curB = { x: 460, y: 340 };
    const docAnchor = apply(screenToDoc(v, 1000, 800), { x: 350, y: 300 });
    const next = pinchPanView(v, startA, startB, curA, curB, 1000, 800);
    close(next.zoom, v.zoom * 2);
    const landed = apply(docToScreen(next, 1000, 800), docAnchor);
    close(landed.x, 360, 1e-5);
    close(landed.y, 340, 1e-5);
  });
});

describe("homography", () => {
  it("maps rectangle corners onto the quad", () => {
    const r = { x: 10, y: 20, w: 200, h: 100 };
    const q: [{ x: number; y: number }, { x: number; y: number }, { x: number; y: number }, { x: number; y: number }] = [
      { x: 0, y: 0 },
      { x: 300, y: 30 },
      { x: 280, y: 250 },
      { x: -20, y: 200 },
    ];
    const m = rectToQuad(r, q);
    const corners = [
      { x: 10, y: 20 },
      { x: 210, y: 20 },
      { x: 210, y: 120 },
      { x: 10, y: 120 },
    ];
    corners.forEach((c, i) => {
      const p = applyMatrix3(m, c);
      close(p.x, q[i]?.x ?? NaN, 1e-6);
      close(p.y, q[i]?.y ?? NaN, 1e-6);
    });
  });
});
