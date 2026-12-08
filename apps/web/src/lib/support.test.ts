import { describe, expect, it } from "vitest";
import { missingFeatures, unsupportedMessage } from "./support";

describe("missingFeatures", () => {
  it("accepts an environment with WebAssembly SIMD, workers and IndexedDB", () => {
    expect(missingFeatures({ WebAssembly, Worker: class {}, indexedDB: {} })).toEqual([]);
  });

  it("reports every missing capability", () => {
    const noSimd = { validate: () => false } as unknown as typeof WebAssembly;
    expect(missingFeatures({ WebAssembly: noSimd })).toEqual(["WebAssembly SIMD", "WebAssembly bulk memory", "Web Workers", "IndexedDB"]);
    expect(missingFeatures({})).toContain("WebAssembly");
    expect(unsupportedMessage(["WebAssembly SIMD"])).toMatch(/lacks WebAssembly SIMD/);
  });
});
