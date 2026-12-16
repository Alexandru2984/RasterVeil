// @vitest-environment node
import type { Command, DocInfo, LayerInfo } from "@rasterveil/wasm-bridge";
import { FILTERS } from "../menus/catalog";
import { describe, expect, it } from "vitest";
import { outputName } from "./batch";
import { DEFAULT_SETS } from "./defaults";
import { copyAction, createdBy, generalize, parseSetFile, resolve, serializeSet, shouldRecord, type Created, type RecordContext } from "./steps";
import { crc32, zip } from "./zip";

function layer(id: number, name: string): LayerInfo {
  return { id, name, kind: "raster" } as LayerInfo;
}

function doc(layers: [number, string][], active: number | null, opts: Partial<DocInfo> = {}): DocInfo {
  return {
    layers: layers.map(([id, name]) => layer(id, name)),
    activeLayer: active,
    selectedLayers: active === null ? [] : [active],
    channels: [],
    history: { labels: [], states: [0], cursor: 0, canUndo: false, canRedo: false, bytes: 0 },
    ...opts,
  } as DocInfo;
}

const ctx = (): RecordContext => ({ layers: new Map(), channels: new Map() });

describe("recorded commands", () => {
  it("refer to the active layer, created layers and names, and resolve in another document", () => {
    const before = doc(
      [
        [1, "Background"],
        [7, "Sky"],
      ],
      7,
    );
    const c = ctx();
    // The active layer.
    const blur = generalize({ cmd: "apply-filter", id: 7, target: "pixels", filter: { type: "gaussian-blur", radius: 3 } }, before, c);
    expect(blur.id).toEqual({ $layer: "active" });
    // Another layer, by name.
    const sel = generalize({ cmd: "set-active-layer", id: 1 }, before, c);
    expect(sel.id).toEqual({ $layer: "name", name: "Background" });
    // A layer made by an earlier step.
    c.layers.set(9, { step: "s1", index: 0 });
    const withCopy = doc(
      [
        [1, "Background"],
        [7, "Sky"],
        [9, "Sky copy"],
      ],
      1,
    );
    const props = generalize({ cmd: "set-layer-props", id: 9, props: { opacity: 0.5 } }, withCopy, c);
    expect(props.id).toEqual({ $layer: "created", step: "s1", index: 0 });
    // Ids that are not layers stay as they are (the selection plane).
    expect(generalize({ cmd: "apply-filter", id: 0, target: "selection", filter: { type: "invert" } } as unknown as Command, before, c).id).toBe(0);

    // Replay in a document with different ids.
    const other = doc(
      [
        [40, "Background"],
        [41, "Layer 1"],
        [42, "Layer 1 copy"],
      ],
      41,
    );
    const created: Created = new Map([["s1", { layers: [42], channels: [] }]]);
    expect(resolve(blur, other, created)).toMatchObject({ id: 41 });
    expect(resolve(sel, other, created)).toMatchObject({ id: 40 });
    expect(resolve(props, other, created)).toMatchObject({ id: 42 });
    // A missing layer is reported by name.
    expect(() => resolve(generalize({ cmd: "set-active-layer", id: 7 }, withCopy, ctx()), other, created)).toThrow(/Sky/);
    // A step that did not run.
    expect(() => resolve(props, other, new Map())).toThrow(/earlier step/);
  });

  it("turn the selected layers into the target document's selection", () => {
    const before = doc(
      [
        [1, "A"],
        [2, "B"],
        [3, "C"],
      ],
      2,
      { selectedLayers: [2, 3] },
    );
    const g = generalize({ cmd: "duplicate-layers", ids: [3, 2] }, before, ctx());
    expect(g.ids).toEqual([{ $layer: "selected" }]);
    const partial = generalize({ cmd: "duplicate-layers", ids: [1] }, before, ctx());
    expect(partial.ids).toEqual([{ $layer: "name", name: "A" }]);
    const other = doc(
      [
        [5, "X"],
        [6, "Y"],
      ],
      6,
      { selectedLayers: [5, 6] },
    );
    expect(resolve(g, other, new Map())).toMatchObject({ ids: [5, 6] });
  });

  it("refer to channels by name or by the step that made them", () => {
    const before = doc([[1, "Background"]], 1, { channels: [{ id: 3, name: "Alpha 1", color: [255, 0, 0], opacity: 0.5 }] });
    const c = ctx();
    const load = generalize({ cmd: "load-channel", channel: 3 }, before, c);
    expect(load.channel).toEqual({ $channel: "name", name: "Alpha 1" });
    c.channels.set(3, { step: "save", index: 0 });
    const fill = generalize({ cmd: "fill", id: 1, target: { channel: 3 }, source: { type: "color", color: { r: 1, g: 1, b: 1, a: 1 } } }, before, c);
    expect(fill.target).toEqual({ channel: { $channel: "created", step: "save", index: 0 } });
    const other = doc([[8, "Background"]], 8, { channels: [{ id: 11, name: "Alpha 1", color: [255, 0, 0], opacity: 0.5 }] });
    expect(resolve(load, other, new Map())).toMatchObject({ channel: 11 });
    expect(resolve(fill, other, new Map([["save", { layers: [], channels: [11] }]]))).toMatchObject({ id: 8, target: { channel: 11 } });
    // Lens Blur's depth channel.
    const lens = FILTERS.find((f) => f.type === "lens-blur")?.make(10, 10);
    if (lens?.type !== "lens-blur") throw new Error("no lens blur");
    const blur = generalize({ cmd: "apply-filter", id: 1, target: "pixels", filter: { ...lens, depth_source: "channel", depth_channel: 3 } }, before, ctx());
    expect(blur.filter).toMatchObject({ depth_channel: { $channel: "name", name: "Alpha 1" } });
    expect(resolve(blur, other, new Map())).toMatchObject({ filter: { depth_channel: 11 } });
  });

  it("refer to paths by name, as the work path or by the step that made them", () => {
    const paths = [
      { id: 3, name: "Outline", work: false, subpaths: 1 },
      { id: 4, name: "Work Path", work: true, subpaths: 2 },
    ];
    const before = doc([[1, "Background"], [2, "Logo"]], 1, { paths });
    const c = { ...ctx(), paths: new Map<number, { step: string; index: number }>() };
    const sel = generalize({ cmd: "path-to-selection", source: { doc: 3 } }, before, c);
    expect(sel.source).toEqual({ doc: { $path: "name", name: "Outline" } });
    const rename = generalize({ cmd: "rename-path", path: 4, name: "Saved" }, before, c);
    expect(rename.path).toEqual({ $path: "work" });
    // Vector masks and shapes are named by their layer; path ids never become layers.
    const mask = generalize({ cmd: "add-vector-mask", id: 2, mask: { path: { "vector-mask": 2 } } }, before, c);
    expect(mask).toMatchObject({ id: { $layer: "name", name: "Logo" }, mask: { path: { "vector-mask": { $layer: "name", name: "Logo" } } } });
    c.paths.set(3, { step: "make", index: 0 });
    const fill = generalize({ cmd: "fill-path", source: { doc: 3 }, id: 1, fill: { type: "color", color: { r: 0, g: 0, b: 0, a: 1 } } }, before, c);
    expect(fill.source).toEqual({ doc: { $path: "created", step: "make", index: 0 } });
    const other = doc([[7, "Logo"], [8, "Background"]], 8, {
      paths: [
        { id: 20, name: "Outline", work: false, subpaths: 1 },
        { id: 21, name: "Work Path", work: true, subpaths: 1 },
      ],
    });
    expect(resolve(sel, other, new Map())).toMatchObject({ source: { doc: 20 } });
    expect(resolve(rename, other, new Map())).toMatchObject({ path: 21 });
    expect(resolve(mask, other, new Map())).toMatchObject({ id: 7, mask: { path: { "vector-mask": 7 } } });
    expect(resolve(fill, other, new Map([["make", { layers: [], channels: [], paths: [21] }]]))).toMatchObject({ id: 8, source: { doc: 21 } });
    expect(() => resolve(sel, doc([[1, "Background"]], 1, { paths: [] }), new Map())).toThrow("no path named");
    expect(createdBy(before, other).paths).toEqual([20, 21]);
    // Layer comps by name.
    const comps = { layerComps: [{ id: 5, name: "Day", comment: "", visibility: true, position: true, appearance: true, missing: 0 }] };
    const apply = generalize({ cmd: "apply-layer-comp", comp: 5 }, doc([[1, "Background"]], 1, comps), ctx());
    expect(apply.comp).toEqual({ $comp: "name", name: "Day" });
    expect(resolve(apply, doc([[1, "Background"]], 1, { layerComps: [{ ...comps.layerComps[0]!, id: 9 }] }), new Map())).toMatchObject({ comp: 9 });
  });

  it("refer to Apply Image and Calculations sources by name, in this or another document", () => {
    const before = doc(
      [
        [1, "Background"],
        [2, "Texture"],
      ],
      1,
      { channels: [{ id: 3, name: "Alpha 1", color: [255, 0, 0], opacity: 0.5 }] },
    );
    const source = doc([[5, "Paper"]], 5, { name: "paper.png", channels: [{ id: 9, name: "Grain", color: [255, 0, 0], opacity: 0.5 }] });
    const c: RecordContext = { ...ctx(), docs: (id) => (id === 40 ? { name: "paper.png", info: source } : null) };
    const cmd: Command = {
      cmd: "apply-image",
      id: 1,
      source: { doc: 40, layer: 5, channel: { alpha: 9 } },
      mask: { layer: 2, channel: { alpha: 3 } },
      options: { blend: "multiply", opacity: 1 },
    };
    const rec = generalize(cmd, before, c);
    expect(rec.source).toEqual({ doc: { $doc: "paper.png" }, layer: { $layer: "name", name: "Paper" }, channel: { alpha: { $channel: "name", name: "Grain" } } });
    expect(rec.mask).toEqual({ layer: { $layer: "name", name: "Texture" }, channel: { alpha: { $channel: "name", name: "Alpha 1" } } });
    const target = doc(
      [
        [7, "Background"],
        [8, "Texture"],
      ],
      7,
      { channels: [{ id: 4, name: "Alpha 1", color: [255, 0, 0], opacity: 0.5 }] },
    );
    const paper = doc([[6, "Paper"]], 6, { channels: [{ id: 2, name: "Grain", color: [255, 0, 0], opacity: 0.5 }] });
    const find = (name: string) => (name === "paper.png" ? { id: 12, info: paper } : null);
    expect(resolve(rec, target, new Map(), find)).toMatchObject({ id: 7, source: { doc: 12, layer: 6, channel: { alpha: 2 } }, mask: { layer: 8, channel: { alpha: 4 } } });
    expect(() => resolve(rec, target, new Map(), () => null)).toThrow(/paper\.png/);
  });

  it("drop document-specific History Brush states", () => {
    const before = doc([[1, "Background"]], 1);
    const stroke: Command = {
      cmd: "stroke-begin",
      layer: 1,
      params: { tip: { diameter: 10, hardness: 1, roundness: 1, angle: 0, spacing: 0.25 }, dynamics: {}, opacity: 1, flow: 1, color: { r: 0, g: 0, b: 0, a: 1 }, background: { r: 1, g: 1, b: 1, a: 1 }, blend_mode: "normal", kind: { type: "history-brush", state: 7 } },
    };
    expect(generalize(stroke, before, ctx())).toMatchObject({ layer: { $layer: "active" }, params: { kind: { type: "history-brush", state: null } } });
  });

  it("are recorded when they add a history state, or select layers", () => {
    const before = doc([[1, "Background"]], 1);
    const after = doc([[1, "Background"]], 1, { history: { labels: ["Gaussian Blur"], states: [0, 1], cursor: 1, canUndo: true, canRedo: false, bytes: 0 } });
    const blur: Command = { cmd: "apply-filter", id: 1, target: "pixels", filter: { type: "gaussian-blur", radius: 2 } };
    expect(shouldRecord(blur, before, after)).toBe(true);
    expect(shouldRecord(blur, before, before)).toBe(false);
    expect(shouldRecord({ cmd: "undo" }, before, after)).toBe(false);
    expect(shouldRecord({ cmd: "set-active-layer", id: 1 }, before, before)).toBe(true);
    expect(shouldRecord({ cmd: "set-layer-props", id: 1, props: { expanded: true } }, before, after)).toBe(false);
  });

  it("find the layers a step created", () => {
    const before = doc([[1, "Background"]], 1);
    const after = doc(
      [
        [4, "Copy"],
        [1, "Background"],
      ],
      4,
      { channels: [{ id: 2, name: "Alpha 1", color: [0, 0, 0], opacity: 1 }] },
    );
    expect(createdBy(before, after)).toEqual({ layers: [4], channels: [2], paths: [], comps: [] });
  });
});

describe("action files", () => {
  it("round-trip with new ids and remapped step references", () => {
    const [set] = DEFAULT_SETS();
    if (!set) throw new Error("no default set");
    const back = parseSetFile(serializeSet(set));
    expect(back.name).toBe(set.name);
    expect(back.id).not.toBe(set.id);
    const glow = back.actions[0];
    const dup = glow?.steps[0];
    const blur = glow?.steps[1];
    expect(dup?.id).not.toBe(set.actions[0]?.steps[0]?.id);
    expect(blur?.kind === "command" && blur.commands[0]?.id).toEqual({ $layer: "created", step: dup?.id, index: 0 });
    // Copies keep their internal references too.
    const copy = copyAction(set.actions[0] ?? { id: "", name: "", steps: [] }, "Copy");
    const s1 = copy.steps[1];
    expect(s1?.kind === "command" && s1.commands[0]?.id).toEqual({ $layer: "created", step: copy.steps[0]?.id, index: 0 });
  });

  it("reject other files", () => {
    expect(() => parseSetFile("not json")).toThrow(/not an actions file/);
    expect(() => parseSetFile(JSON.stringify({ format: "other", version: 1, set: {} }))).toThrow(/atn/);
    expect(() => parseSetFile(JSON.stringify({ format: "rasterveil-actions", version: 1, set: { name: "x", actions: [{ name: "a", steps: [{ kind: "command", label: "x", commands: [] }] }] } }))).toThrow(/Invalid step/);
    expect(() => parseSetFile(JSON.stringify({ format: "rasterveil-actions", version: 1, set: { name: "x", actions: [{ name: "a", steps: [{ kind: "command", label: "x", commands: [{ nocmd: 1 }] }] }] } }))).toThrow(/Invalid command/);
  });
});

describe("batch output", () => {
  it("names files uniquely and safely", () => {
    const taken = new Set<string>();
    expect(outputName("photo.dng", "-web", "jpg", taken)).toBe("photo-web.jpg");
    expect(outputName("photo.tif", "-web", "jpg", taken)).toBe("photo-web-2.jpg");
    expect(outputName('a/b:c"d.png', "", "png", taken)).toBe("a_b_c_d.png");
  });

  it("writes a stored ZIP archive", async () => {
    expect(crc32(new TextEncoder().encode("123456789"))).toBe(0xcbf43926);
    const a = new Uint8Array([1, 2, 3]);
    const b = new TextEncoder().encode("hello");
    const bytes = new Uint8Array(await zip([{ name: "a.bin", data: a }, { name: "ț.txt", data: b }], new Date(2026, 11, 15, 10, 30)).arrayBuffer());
    const v = new DataView(bytes.buffer);
    const end = bytes.length - 22;
    expect(v.getUint32(end, true)).toBe(0x06054b50);
    expect(v.getUint16(end + 10, true)).toBe(2);
    const cd = v.getUint32(end + 16, true);
    expect(v.getUint32(cd, true)).toBe(0x02014b50);
    // First entry: local header, name, data.
    expect(v.getUint32(0, true)).toBe(0x04034b50);
    expect(v.getUint32(14, true)).toBe(crc32(a));
    expect([...bytes.slice(30 + 5, 30 + 5 + 3)]).toEqual([1, 2, 3]);
    // Second entry's name is UTF-8.
    const second = 30 + 5 + 3;
    const nameLen = v.getUint16(second + 26, true);
    expect(new TextDecoder().decode(bytes.slice(second + 30, second + 30 + nameLen))).toBe("ț.txt");
  });
});
