import { describe, expect, it } from "vitest";
import { grayTable, parseAct, serializeAct, webTable } from "./act";

describe("color table files", () => {
  it("round-trip with the color count and transparency", () => {
    const table: [number, number, number][] = [
      [255, 0, 0],
      [0, 128, 0],
      [1, 2, 3],
    ];
    const bytes = serializeAct(table, true);
    expect(bytes.length).toBe(772);
    expect([...bytes.slice(768)]).toEqual([0, 3, 0, 3]);
    expect(parseAct(bytes)).toEqual(table);
    expect([...serializeAct(table, false).slice(770)]).toEqual([0xff, 0xff]);
  });

  it("read plain 768-byte tables and drop a transparent entry", () => {
    const plain = new Uint8Array(768);
    plain.set([10, 20, 30], 3);
    const t = parseAct(plain);
    expect(t.length).toBe(256);
    expect(t[1]).toEqual([10, 20, 30]);
    const bytes = serializeAct(
      [
        [1, 1, 1],
        [2, 2, 2],
        [3, 3, 3],
      ],
      false,
    );
    bytes.set([0, 1], 770);
    expect(parseAct(bytes)).toEqual([
      [1, 1, 1],
      [3, 3, 3],
    ]);
    expect(() => parseAct(new Uint8Array(100))).toThrow();
  });

  it("build the preset tables", () => {
    expect(grayTable(256)[128]).toEqual([128, 128, 128]);
    expect(grayTable(255).at(-1)).toEqual([255, 255, 255]);
    expect(webTable().length).toBe(216);
  });
});
