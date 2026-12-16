import { describe, expect, it } from "vitest";
import type { VectorPath } from "@rasterveil/wasm-bridge";
import { bezierPoint, dragHandle, isSmooth, nearestOnSegment, segment, splitSegment, svgPath, toSubpaths, toVectorPath } from "./pathModel";

const path: VectorPath = {
  commands: [
    { op: "move-to", x: 0, y: 0 },
    { op: "cubic-to", x1: 10, y1: -10, x2: 30, y2: -10, x: 40, y: 0 },
    { op: "line-to", x: 40, y: 40 },
    { op: "line-to", x: 0, y: 0 },
    { op: "close" },
    { op: "move-to", x: 100, y: 100 },
    { op: "quad-to", x1: 130, y1: 70, x: 160, y: 100 },
  ],
  ops: ["combine", "subtract"],
};

describe("path model", () => {
  it("converts command lists to knots and back", () => {
    const subs = toSubpaths(path);
    expect(subs.map((s) => [s.knots.length, s.closed, s.op])).toEqual([
      [3, true, "combine"],
      [2, false, "subtract"],
    ]);
    // The explicit segment back to the start merged into the first knot.
    expect(subs[0]!.knots[0]!.hin).toBeNull();
    const back = toVectorPath(subs);
    expect(back.ops).toEqual(["combine", "subtract"]);
    // The closing line is implied by `close` again.
    expect(back.commands.slice(0, 5)).toEqual([
      { op: "move-to", x: 0, y: 0 },
      { op: "cubic-to", x1: 10, y1: -10, x2: 30, y2: -10, x: 40, y: 0 },
      { op: "line-to", x: 40, y: 40 },
      { op: "line-to", x: 0, y: 0 },
      { op: "close" },
    ]);
    // Quadratic segments become the equivalent cubic.
    const q = back.commands[6]!;
    expect(q.op).toBe("cubic-to");
    if (q.op === "cubic-to") expect([q.x1, q.y1, q.x2, q.y2]).toEqual([120, 80, 140, 80]);
  });

  it("splits curves without changing their shape", () => {
    const subs = toSubpaths(path);
    const s = subs[0]!;
    const before = segment(s, 0);
    const mid = bezierPoint(before, 0.3);
    const at = splitSegment(s, 0, 0.3);
    expect(at).toBe(1);
    expect(s.knots[1]!.p.x).toBeCloseTo(mid.x, 9);
    expect(s.knots[1]!.p.y).toBeCloseTo(mid.y, 9);
    for (const t of [0.1, 0.2]) {
      const p = bezierPoint(segment(s, 0), t);
      const q = bezierPoint(before, t * 0.3);
      expect(p.x).toBeCloseTo(q.x, 9);
      expect(p.y).toBeCloseTo(q.y, 9);
    }
    expect(isSmooth(s.knots[1]!)).toBe(true);
    // Straight segments split without handles.
    const line = splitSegment(s, 2, 0.5);
    expect(s.knots[line]).toEqual({ p: { x: 40, y: 20 }, hin: null, hout: null });
  });

  it("finds the nearest point of a segment", () => {
    const s = toSubpaths(path)[0]!;
    const r = nearestOnSegment(segment(s, 1), { x: 45, y: 10 });
    expect(r.d).toBeCloseTo(5, 3);
    expect(bezierPoint(segment(s, 1), r.t).y).toBeCloseTo(10, 3);
  });

  it("keeps smooth points smooth while a handle moves", () => {
    const k = { p: { x: 0, y: 0 }, hin: { x: -10, y: 0 }, hout: { x: 5, y: 0 } };
    dragHandle(k, "hout", { x: 0, y: 8 }, false);
    expect(k.hin.x).toBeCloseTo(0, 9);
    expect(k.hin.y).toBeCloseTo(-10, 9);
    dragHandle(k, "hout", { x: 3, y: 3 }, true);
    expect(isSmooth(k)).toBe(false);
  });

  it("writes SVG path data", () => {
    expect(svgPath(path.commands.slice(0, 3))).toBe("M0 0C10 -10 30 -10 40 0L40 40");
  });
});
