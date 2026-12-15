import type { AbrDynamics, AbrPreset } from "@rasterveil/wasm-bridge";
import { describe, expect, it } from "vitest";
import { brushParams } from "../tools/paint";
import { presetFromAbr, tipCoverage } from "./brushes";
import { DEFAULT_BRUSH, DEFAULT_ENGINE, mergeEngine } from "./tools";

const NO_DYNAMICS: AbrDynamics = {
  size: null,
  min_size: 0,
  angle: null,
  roundness: null,
  min_roundness: 0.25,
  flip_x_jitter: false,
  flip_y_jitter: false,
  scatter: null,
  both_axes: false,
  count: 1,
  count_jitter: 0,
  opacity: null,
  flow: null,
  color: null,
  dual: null,
  texture: false,
};

const shape = { tip: 0, diameter: 40, hardness: 1, angle: 30, roundness: 0.5, spacing: 0.2, flip_x: true, flip_y: false };

describe("ABR presets", () => {
  it("map shape, dynamics and the dual brush", () => {
    const p: AbrPreset = {
      name: "Grass",
      shape,
      dynamics: {
        ...NO_DYNAMICS,
        size: { jitter: 0.4, control: "pressure", fade: 0 },
        angle: { jitter: 0.2, control: "tilt", fade: 0 },
        scatter: 1.5,
        count: 3,
        opacity: { jitter: 0.1, control: "fade", fade: 30 },
        dual: { shape: { ...shape, tip: 1, diameter: 12 }, mode: "CBrn", scatter: 0.5, both_axes: true, count: 2 },
        texture: true,
      },
    };
    const { brush, notes } = presetFromAbr(p, ["tip-a", "tip-b"], ["Grass", "Dots"]);
    expect(brush).toMatchObject({ size: 40, angle: 30, roundness: 0.5, spacing: 0.2, sizeJitter: 0.4, scatter: 1.5, pressureSize: true, pressureOpacity: false });
    expect(brush.engine).toMatchObject({ tip: "tip-a", tipName: "Grass", flipX: true });
    expect(brush.engine.shape).toMatchObject({ on: true, angleJitter: 0.2, angleControl: "tilt" });
    expect(brush.engine.scattering).toMatchObject({ on: true, count: 3 });
    expect(brush.engine.transfer).toMatchObject({ on: true, opacityJitter: 0.1, opacityFade: 30 });
    expect(brush.engine.dual).toMatchObject({ on: true, tip: "tip-b", size: 12, mode: "color-burn", bothAxes: true, count: 2 });
    expect(notes).toEqual(["its texture"]);
  });

  it("note what they cannot map", () => {
    const p: AbrPreset = { name: "Odd", shape: { ...shape, tip: null }, dynamics: { ...NO_DYNAMICS, dual: { shape, mode: "linearHeight", scatter: 0, both_axes: false, count: 1 } } };
    const { brush, notes } = presetFromAbr(p, [null], ["x"]);
    expect(brush.engine.tip).toBeNull();
    expect(brush.engine.dual.mode).toBe("multiply");
    expect(notes).toEqual(["the dual brush mode “linearHeight”"]);
  });
});

describe("tip coverage", () => {
  it("is darkness times opacity", () => {
    const rgba = new Uint8Array([0, 0, 0, 255, 255, 255, 255, 255, 0, 0, 0, 0, 0, 0, 0, 128]);
    expect([...tipCoverage(rgba)]).toEqual([255, 0, 0, 128]);
  });
});

describe("brush settings", () => {
  it("apply only the sections that are on", () => {
    const off = brushParams({ ...DEFAULT_BRUSH, sizeJitter: 0.5, scatter: 2 });
    expect(off.dynamics).not.toHaveProperty("size_jitter");
    expect(off.dynamics).not.toHaveProperty("scatter");
    expect(off.texture).toBeUndefined();
    expect(off.dual).toBeUndefined();
    const engine = mergeEngine({
      tip: "t",
      shape: { ...DEFAULT_ENGINE.shape, on: true, angleControl: "direction" },
      scattering: { ...DEFAULT_ENGINE.scattering, on: true, count: 4 },
      texture: { ...DEFAULT_ENGINE.texture, on: true, pattern: "p", depth: 0.5 },
      dual: { ...DEFAULT_ENGINE.dual, on: true, tip: "d", mode: "hard-mix" },
      color: { ...DEFAULT_ENGINE.color, on: true, hue: 0.3 },
    });
    const on = brushParams({ ...DEFAULT_BRUSH, sizeJitter: 0.5, scatter: 2, engine });
    expect(on.tip.sampled).toBe("t");
    expect(on.dynamics).toMatchObject({ size_jitter: 0.5, angle_control: "direction", scatter: 2, count: 4, color: { hue_jitter: 0.3 } });
    expect(on.texture).toMatchObject({ pattern: "p", depth: 0.5 });
    expect(on.dual).toMatchObject({ mode: "hard-mix", tip: { sampled: "d" } });
  });

  it("fill in sections missing from older saves", () => {
    const e = mergeEngine({ tip: "x", shape: { on: true } as never });
    expect(e.shape.angleControl).toBe("off");
    expect(e.dual).toEqual(DEFAULT_ENGINE.dual);
  });
});
