import { describe, expect, it } from "vitest";
import {
  applyStylePatch,
  DEFAULT_TEXT_STYLE,
  normalizeRuns,
  paragraphRange,
  pickPathOffset,
  spliceRuns,
  styleAt,
} from "./textRuns";
import type { TextRun, VectorPath } from "@rasterveil/wasm-bridge";

const red = { r: 1, g: 0, b: 0, a: 1 };
const blue = { r: 0, g: 0, b: 1, a: 1 };

describe("textRuns", () => {
  it("applies character patches to a selected UTF-16 range and merges equal neighbors", () => {
    const text = "Hello world";
    const r1 = applyStylePatch(text, DEFAULT_TEXT_STYLE, [], { color: red, bold: true }, { start: 6, end: 11 });
    expect(r1.style.bold).toBe(false);
    expect(r1.runs).toHaveLength(1);
    expect(r1.runs[0]?.start).toBe(6);
    expect(r1.runs[0]?.end).toBe(11);
    expect(r1.runs[0]?.style.color).toEqual(red);
    expect(r1.runs[0]?.style.bold).toBe(true);
    expect(styleAt(text, r1.style, r1.runs, 0).bold).toBe(false);
    expect(styleAt(text, r1.style, r1.runs, 6).bold).toBe(true);
    expect(styleAt(text, r1.style, r1.runs, 11).bold).toBe(true);

    // Extending the same style to cover the adjacent space merges into one run.
    const r2 = applyStylePatch(text, r1.style, r1.runs, { color: red, bold: true }, { start: 5, end: 6 });
    expect(r2.runs).toHaveLength(1);
    expect(r2.runs[0]?.start).toBe(5);
    expect(r2.runs[0]?.end).toBe(11);

    // Reverting a subrange back to base splits cleanly and drops base-identical segments.
    const r3 = applyStylePatch(text, r2.style, r2.runs, { color: DEFAULT_TEXT_STYLE.color, bold: false }, { start: 5, end: 8 });
    expect(r3.runs).toHaveLength(1);
    expect(r3.runs[0]?.start).toBe(8);
    expect(r3.runs[0]?.end).toBe(11);
  });

  it("applies layer-wide patches to base and all runs while preserving run differences", () => {
    const text = "Hello world";
    const r1 = applyStylePatch(text, DEFAULT_TEXT_STYLE, [], { color: red }, { start: 6, end: 11 });
    const r2 = applyStylePatch(text, r1.style, r1.runs, { font_size: 72 }, null);
    expect(r2.style.font_size).toBe(72);
    expect(r2.runs).toHaveLength(1);
    expect(r2.runs[0]?.style.font_size).toBe(72);
    expect(r2.runs[0]?.style.color).toEqual(red);
  });

  it("scopes paragraph patches to the active paragraph in multi-paragraph text", () => {
    const text = "First line\nSecond line\nThird";
    expect(paragraphRange(text, 12, 12)).toEqual({ start: 11, end: 22 });
    const r1 = applyStylePatch(text, DEFAULT_TEXT_STYLE, [], { align: "right", indent_left: 24 }, { start: 14, end: 14 });
    expect(r1.style.align).toBe("left");
    expect(r1.runs).toHaveLength(1);
    expect(r1.runs[0]?.start).toBe(11);
    expect(r1.runs[0]?.end).toBe(22);
    expect(r1.runs[0]?.style.align).toBe("right");
    expect(r1.runs[0]?.style.indent_left).toBe(24);
    expect(styleAt(text, r1.style, r1.runs, 0).align).toBe("left");
    expect(styleAt(text, r1.style, r1.runs, 11).align).toBe("right");
    expect(styleAt(text, r1.style, r1.runs, 23).align).toBe("left");
  });

  it("handles emoji surrogate pairs in UTF-16 offsets", () => {
    const text = "a😀bc"; // UTF-16 length 5: 'a'(0), high(1), low(2), 'b'(3), 'c'(4)
    const r1 = applyStylePatch(text, DEFAULT_TEXT_STYLE, [], { color: blue }, { start: 3, end: 5 });
    expect(r1.runs).toHaveLength(1);
    expect(r1.runs[0]?.start).toBe(3);
    expect(r1.runs[0]?.end).toBe(5);
    const spliced = spliceRuns(r1.runs, text, "a😀!bc", r1.style);
    expect(spliced[0]?.start).toBe(4);
    expect(spliced[0]?.end).toBe(6);
  });

  it("splices runs accurately across insertions, deletions, and replacements", () => {
    const run: TextRun = { start: 6, end: 11, style: { ...DEFAULT_TEXT_STYLE, color: red } };
    // Append at end of run extends it.
    expect(spliceRuns([run], "Hello world", "Hello world!")).toEqual([{ ...run, start: 6, end: 12 }]);
    // Insert before run shifts it right.
    expect(spliceRuns([run], "Hello world", "Hello big world")).toEqual([{ ...run, start: 10, end: 15 }]);
    // Insert inside run grows it.
    expect(spliceRuns([run], "Hello world", "Hello woXrld")).toEqual([{ ...run, start: 6, end: 12 }]);
    // Delete crossing run start trims the head.
    expect(spliceRuns([run], "Hello world", "Helrld")).toEqual([{ ...run, start: 3, end: 6 }]);
    // Delete whole run drops it.
    expect(spliceRuns([run], "Hello world", "Hello ")).toEqual([]);
    // Replace inside run adjusts end.
    expect(spliceRuns([run], "Hello world", "Hello wOR!ld")).toEqual([{ ...run, start: 6, end: 12 }]);
    // Delete across run tail trims the tail ("o wo" removed).
    const head: TextRun = { start: 0, end: 5, style: { ...DEFAULT_TEXT_STYLE, color: blue } };
    expect(spliceRuns([head], "Hello world", "Hellrld")).toEqual([{ ...head, start: 0, end: 4 }]);
  });

  it("normalizes out-of-range and overlapping runs", () => {
    const s1 = { ...DEFAULT_TEXT_STYLE, bold: true };
    const runs: TextRun[] = [
      { start: 0, end: 4, style: s1 },
      { start: 2, end: 6, style: s1 },
      { start: 6, end: 20, style: DEFAULT_TEXT_STYLE },
    ];
    expect(normalizeRuns(DEFAULT_TEXT_STYLE, runs, 8)).toEqual([{ start: 0, end: 6, style: s1 }]);
  });

  it("picks the nearest point and pixel offset along a vector path", () => {
    const vp: VectorPath = {
      commands: [
        { op: "move-to", x: 10, y: 100 },
        { op: "line-to", x: 210, y: 100 },
      ],
      ops: ["combine"],
    };
    const hit = pickPathOffset(vp, { x: 85, y: 103 }, (p) => p, 10);
    expect(hit).not.toBeNull();
    expect(hit?.offset).toBe(75);
    expect(hit?.screenDist).toBeCloseTo(3, 2);
    expect(pickPathOffset(vp, { x: 85, y: 140 }, (p) => p, 10)).toBeNull();
  });
});
