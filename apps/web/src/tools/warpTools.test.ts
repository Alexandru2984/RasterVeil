import { describe, expect, it } from "vitest";
import { straightenPerspective } from "./warpTools";

describe("straightenPerspective", () => {
  it("aligns near-vertical and near-horizontal quad edges", () => {
    const verts: [number, number][] = [
      [12, 10],
      [110, 18],
      [104, 112],
      [6, 106],
    ];
    const quads: [number, number, number, number][] = [[0, 1, 2, 3]];

    const vOnly = straightenPerspective(verts, quads, "vertical");
    expect(vOnly[0]![0]).toBeCloseTo(vOnly[3]![0], 4);
    expect(vOnly[1]![0]).toBeCloseTo(vOnly[2]![0], 4);

    const hOnly = straightenPerspective(verts, quads, "horizontal");
    expect(hOnly[0]![1]).toBeCloseTo(hOnly[1]![1], 4);
    expect(hOnly[2]![1]).toBeCloseTo(hOnly[3]![1], 4);

    const both = straightenPerspective(verts, quads, "both");
    expect(both[0]![0]).toBeCloseTo(both[3]![0], 4);
    expect(both[1]![0]).toBeCloseTo(both[2]![0], 4);
    expect(both[0]![1]).toBeCloseTo(both[1]![1], 4);
    expect(both[2]![1]).toBeCloseTo(both[3]![1], 4);
  });
});
