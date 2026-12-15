import { describe, expect, it } from "vitest";
import { fromHex, hsvToRgb, MAX_SAMPLED_COLORS, rgbToHsv, sampledColors, toHex } from "./color";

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

describe("Replace Color sampling", () => {
  const red: [number, number, number] = [1, 0, 0];
  const blue: [number, number, number] = [0, 0, 1];
  const none = { shift: false, alt: false };
  it("replaces, adds with Shift and removes the closest with Alt", () => {
    expect(sampledColors([red], blue, none)).toEqual([blue]);
    const two = sampledColors([red], blue, { shift: true, alt: false });
    expect(two).toEqual([red, blue]);
    expect(sampledColors(two, [0.9, 0.1, 0], { shift: false, alt: true })).toEqual([blue]);
    // The last color is never removed, and the list is capped.
    expect(sampledColors([red], red, { shift: false, alt: true })).toEqual([red]);
    const full = Array.from({ length: MAX_SAMPLED_COLORS }, () => red);
    expect(sampledColors(full, blue, { shift: true, alt: false })).toHaveLength(MAX_SAMPLED_COLORS);
  });
});
