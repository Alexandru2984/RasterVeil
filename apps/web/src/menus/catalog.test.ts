import { describe, expect, it } from "vitest";
import { ADJUSTMENT_FILTERS, ADJUSTMENTS, FILTERS, getPath, parseCube, setPath } from "./catalog";

function identityCube(n: number): string {
  const lines = ["TITLE \"identity\"", `LUT_3D_SIZE ${n}`];
  for (let b = 0; b < n; b++) for (let g = 0; g < n; g++) for (let r = 0; r < n; r++) lines.push(`${r / (n - 1)} ${g / (n - 1)} ${b / (n - 1)}`);
  return lines.join("\n");
}

describe("parseCube", () => {
  it("parses a 3D LUT with red varying fastest", () => {
    const lut = parseCube(identityCube(3));
    expect(lut.size).toBe(3);
    expect(lut.data).toHaveLength(81);
    expect(lut.data.slice(3, 6)).toEqual([0.5, 0, 0]);
  });

  it("rejects malformed files", () => {
    expect(() => parseCube("LUT_1D_SIZE 4")).toThrow(/1D/);
    expect(() => parseCube("LUT_3D_SIZE 2\n0 0 0")).toThrow(/Expected 8/);
    expect(() => parseCube("LUT_3D_SIZE 99")).toThrow(/between/);
    expect(() => parseCube(`DOMAIN_MAX 2 2 2\n${identityCube(2)}`)).toThrow(/domain/);
    expect(() => parseCube("LUT_3D_SIZE 2\n0 0 x")).toThrow(/Invalid/);
  });
});

describe("path helpers", () => {
  it("sets nested values immutably", () => {
    const a = { x: { y: [1, 2, 3] }, z: 1 };
    const b = setPath(a, "x.y.1", 9);
    expect(b.x.y).toEqual([1, 9, 3]);
    expect(a.x.y).toEqual([1, 2, 3]);
    expect(b.z).toBe(1);
    expect(getPath(b, "x.y.1")).toBe(9);
    expect(getPath(b, "x.q.r")).toBeUndefined();
  });
});

describe("catalog schemas", () => {
  it("every filter parameter path exists in its default value", () => {
    for (const f of [...FILTERS, ...ADJUSTMENT_FILTERS]) {
      const v = f.make(1000, 800);
      expect(v.type).toBe(f.type);
      for (const p of f.params) if (p.kind !== "heading") expect(getPath(v, p.path), `${f.type}.${p.path}`).not.toBeUndefined();
    }
  });

  it("every adjustment parameter path exists and defaults lie within range", () => {
    for (const a of ADJUSTMENTS) {
      const v = a.make();
      expect(v.type).toBe(a.type);
      for (const p of a.params) {
        if (p.kind === "heading") continue;
        const x = getPath(v, p.path);
        expect(x, `${a.type}.${p.path}`).not.toBeUndefined();
        if (p.kind === "number" && typeof x === "number") {
          expect(x).toBeGreaterThanOrEqual(p.min);
          expect(x).toBeLessThanOrEqual(p.max);
        }
      }
    }
  });
});
