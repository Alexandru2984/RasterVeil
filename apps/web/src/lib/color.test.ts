import { describe, expect, it } from "vitest";
import { fromHex, hsvToRgb, rgbToHsv, toHex } from "./color";

describe("color conversions", () => {
  it("round-trips hex", () => {
    for (const hex of ["000000", "ffffff", "3b82f6", "7f0010"]) expect(toHex(fromHex(hex) ?? { r: 0, g: 0, b: 0, a: 1 })).toBe(hex);
    expect(fromHex("#abc")).toEqual(fromHex("aabbcc"));
    expect(fromHex("zzz")).toBeNull();
    expect(fromHex("12345")).toBeNull();
  });

  it("round-trips HSV", () => {
    for (let i = 0; i < 200; i++) {
      const c = { r: ((i * 37) % 256) / 255, g: ((i * 91) % 256) / 255, b: ((i * 13) % 256) / 255, a: 1 };
      expect(toHex(hsvToRgb(rgbToHsv(c)))).toBe(toHex(c));
    }
  });

  it("clamps out-of-range channels when formatting", () => {
    expect(toHex({ r: 2, g: -1, b: 0.5, a: 1 })).toBe("ff0080");
  });
});
