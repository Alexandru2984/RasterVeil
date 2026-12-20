// Built-in procedural sample documents created directly through engine
// commands (zero network dependency, zero binary repository bloat).

import type { Command, DocInfo, GradientFill, TextStyle } from "@rasterveil/wasm-bridge";
import { engine } from "../engine/client";
import { useDocs } from "../state/docs";
import { notifyError } from "../state/ui";

export type SampleId = "tone-study" | "poster-layout" | "panorama-pair" | "hdr-brackets";

export interface SampleSpec {
  id: SampleId;
  name: string;
  subtitle: string;
  size: string;
  accent: string;
}

export const SAMPLES: readonly SampleSpec[] = [
  {
    id: "tone-study",
    name: "Tone & Color Study",
    subtitle: "Gradients, tonal patches and color targets for Camera Raw, Curves & Lab/CMYK",
    size: "960 × 640",
    accent: "linear-gradient(135deg, #1b3b6f 0%, #c85a32 55%, #f4c95d 100%)",
  },
  {
    id: "poster-layout",
    name: "Poster Layout",
    subtitle: "Vector shapes, Arc-warped display type, drop shadow and paragraph layout",
    size: "800 × 1000",
    accent: "linear-gradient(135deg, #171923 0%, #3b2d66 55%, #e04f5f 100%)",
  },
  {
    id: "panorama-pair",
    name: "Panorama Stitch Pair",
    subtitle: "Two overlapping offset frames ready for Photomerge or Auto-Align / Auto-Blend",
    size: "900 × 520",
    accent: "linear-gradient(135deg, #1d4e89 0%, #00b2ca 50%, #7dcfb6 100%)",
  },
  {
    id: "hdr-brackets",
    name: "HDR Bracket Stack",
    subtitle: "Three exposure-bracketed layers (−2 EV, 0 EV, +2 EV) ready for Merge to HDR",
    size: "800 × 540",
    accent: "linear-gradient(135deg, #11131a 0%, #4a5568 50%, #f6ad55 100%)",
  },
];

function textStyle(patch: Partial<TextStyle>): TextStyle {
  return {
    font_family: "Roboto",
    font_size: 32,
    color: { r: 1, g: 1, b: 1, a: 1 },
    line_height: 1.25,
    letter_spacing: 0,
    align: "left",
    bold: false,
    italic: false,
    baseline_shift: 0,
    tracking: 0,
    horizontal_scale: 1,
    vertical_scale: 1,
    kerning: "metrics",
    caps: "normal",
    position: "normal",
    underline: false,
    strikethrough: false,
    features: {
      ligatures: true,
      contextual: true,
      discretionary: false,
      swash: false,
      stylistic: false,
      titling: false,
      ordinals: false,
      fractions: false,
      oldstyle: false,
      tabular: false,
      stylistic_sets: 0,
    },
    indent_left: 0,
    indent_right: 0,
    indent_first: 0,
    space_before: 0,
    space_after: 0,
    ...patch,
  };
}

async function exec(doc: number, command: Command): Promise<{ value: unknown; info: DocInfo | null }> {
  const r = await engine().call("execute", { doc, command, info: false });
  return { value: r.value, info: r.info };
}

async function finishDoc(doc: number): Promise<DocInfo> {
  await exec(doc, { cmd: "clear-history" });
  const r = await engine().call("execute", { doc, command: { cmd: "mark-saved" }, info: true });
  return r.info ?? (await engine().call("info", { doc }));
}

async function buildToneStudy(): Promise<{ doc: number; info: DocInfo }> {
  const { doc } = await engine().call("create-document", {
    name: "Tone & Color Study",
    width: 960,
    height: 640,
    depth: "u16",
    background: { r: 0.08, g: 0.1, b: 0.16, a: 1 },
  });
  const bg = (await engine().call("info", { doc })).root[0]!;
  const skyGrad: GradientFill = {
    shape: "linear",
    start: { x: 0, y: 0 },
    end: { x: 960, y: 640 },
    gradient: {
      color_stops: [
        { pos: 0, color: [0.09, 0.19, 0.38] },
        { pos: 0.52, color: [0.68, 0.34, 0.25] },
        { pos: 1, color: [0.95, 0.78, 0.36] },
      ],
      opacity_stops: [
        { pos: 0, opacity: 1 },
        { pos: 1, opacity: 1 },
      ],
    },
  };
  await exec(doc, { cmd: "gradient", id: bg, gradient: skyGrad });

  // Midground sphere + tonal swatch strip.
  const swatches: [number, number, number][] = [
    [0.06, 0.06, 0.07],
    [0.24, 0.24, 0.25],
    [0.5, 0.5, 0.5],
    [0.78, 0.78, 0.78],
    [0.96, 0.96, 0.95],
    [0.85, 0.2, 0.18],
    [0.18, 0.72, 0.32],
    [0.15, 0.42, 0.88],
    [0.12, 0.78, 0.85],
    [0.86, 0.24, 0.68],
    [0.95, 0.82, 0.14],
  ];
  const swLayer = (await exec(doc, { cmd: "new-layer", name: "Color Patches" })).value as number;
  for (let i = 0; i < swatches.length; i++) {
    const [r, g, b] = swatches[i]!;
    await exec(doc, { cmd: "select", shape: { type: "rect", x: 70 + i * 74, y: 480, w: 62, h: 90 }, mode: "replace" });
    await exec(doc, { cmd: "fill", id: swLayer, source: { type: "color", color: { r, g, b, a: 1 } } });
  }
  await exec(doc, { cmd: "deselect" });

  await exec(doc, {
    cmd: "add-shape",
    name: "Highlight Disc",
    shape: { type: "ellipse", x: 570, y: 100, w: 240, h: 240 },
    fill: { r: 0.98, g: 0.88, b: 0.62, a: 0.92 },
    stroke: null,
  });
  const labelId = (
    await exec(doc, {
      cmd: "add-text",
      text: "TONE & COLOR STUDY",
      origin: [70, 90],
      box_width: null,
      style: textStyle({
        font_family: "Roboto",
        font_size: 46,
        color: { r: 0.98, g: 0.97, b: 0.94, a: 1 },
        bold: true,
        tracking: 40,
      }),
    })
  ).value as number;
  await exec(doc, { cmd: "set-layer-props", id: labelId, props: { name: "Label" } });
  return { doc, info: await finishDoc(doc) };
}

async function buildPosterLayout(): Promise<{ doc: number; info: DocInfo }> {
  const { doc } = await engine().call("create-document", {
    name: "Poster Layout",
    width: 800,
    height: 1000,
    depth: "u8",
    background: { r: 0.08, g: 0.09, b: 0.13, a: 1 },
  });
  const bg = (await engine().call("info", { doc })).root[0]!;
  await exec(doc, {
    cmd: "gradient",
    id: bg,
    gradient: {
      shape: "radial",
      start: { x: 400, y: 360 },
      end: { x: 760, y: 900 },
      gradient: {
        color_stops: [
          { pos: 0, color: [0.24, 0.17, 0.42] },
          { pos: 0.6, color: [0.11, 0.11, 0.18] },
          { pos: 1, color: [0.05, 0.06, 0.09] },
        ],
        opacity_stops: [
          { pos: 0, opacity: 1 },
          { pos: 1, opacity: 1 },
        ],
      },
    },
  });

  await exec(doc, {
    cmd: "add-shape",
    name: "Accent Disc",
    shape: { type: "ellipse", x: 190, y: 250, w: 420, h: 420 },
    fill: { r: 0.9, g: 0.3, b: 0.38, a: 0.95 },
    stroke: null,
  });
  await exec(doc, {
    cmd: "add-shape",
    name: "Frame Rule",
    shape: { type: "rectangle", x: 70, y: 740, w: 660, h: 4 },
    fill: { r: 0.95, g: 0.82, b: 0.46, a: 0.9 },
    stroke: null,
  });

  const headline = (
    await exec(doc, {
      cmd: "add-text",
      text: "RASTERVEIL",
      origin: [110, 120],
      box_width: null,
      style: textStyle({
        font_family: "Roboto",
        font_size: 92,
        color: { r: 0.98, g: 0.96, b: 0.92, a: 1 },
        bold: true,
        tracking: 60,
      }),
      warp: { style: "arc", vertical: false, bend: 0.22, horizontal_distortion: 0, vertical_distortion: 0 },
    })
  ).value as number;
  await exec(doc, { cmd: "set-layer-props", id: headline, props: { name: "Headline" } });
  await exec(doc, {
    cmd: "set-effects",
    id: headline,
    enabled: true,
    effects: [
      {
        type: "drop-shadow",
        enabled: true,
        blend_mode: "multiply",
        color: [0, 0, 0],
        opacity: 0.55,
        angle: 120,
        distance: 10,
        spread: 0,
        size: 16,
      },
    ],
  });

  const body = (
    await exec(doc, {
      cmd: "add-text",
      text: "Layered vector shapes, warped display typography, drop shadows and editable PSD Type export.",
      origin: [70, 775],
      box_width: 660,
      box_height: 150,
      style: textStyle({
        font_family: "Lato",
        font_size: 26,
        line_height: 1.45,
        color: { r: 0.85, g: 0.87, b: 0.92, a: 1 },
        align: "center",
      }),
    })
  ).value as number;
  await exec(doc, { cmd: "set-layer-props", id: body, props: { name: "Body Copy" } });
  return { doc, info: await finishDoc(doc) };
}

async function paintSceneFrame(doc: number, layer: number, shiftX: number, exposure: number): Promise<void> {
  const clamp = (v: number) => Math.min(1, Math.max(0, v * exposure));
  await exec(doc, {
    cmd: "gradient",
    id: layer,
    gradient: {
      shape: "linear",
      start: { x: shiftX, y: 0 },
      end: { x: shiftX + 900, y: 520 },
      gradient: {
        color_stops: [
          { pos: 0, color: [clamp(0.14), clamp(0.32), clamp(0.58)] },
          { pos: 0.55, color: [clamp(0.45), clamp(0.62), clamp(0.75)] },
          { pos: 1, color: [clamp(0.2), clamp(0.36), clamp(0.28)] },
        ],
        opacity_stops: [
          { pos: 0, opacity: 1 },
          { pos: 1, opacity: 1 },
        ],
      },
    },
  });
  // Landmarks with high corner contrast for feature matching.
  const blocks: [number, number, number, number, [number, number, number]][] = [
    [220, 120, 110, 190, [0.88, 0.42, 0.24]],
    [370, 170, 140, 140, [0.92, 0.82, 0.34]],
    [540, 90, 95, 220, [0.22, 0.72, 0.62]],
    [300, 340, 290, 60, [0.16, 0.2, 0.28]],
  ];
  for (const [bx, by, bw, bh, [r, g, b]] of blocks) {
    await exec(doc, { cmd: "select", shape: { type: "rect", x: bx + shiftX, y: by, w: bw, h: bh }, mode: "replace" });
    await exec(doc, { cmd: "fill", id: layer, source: { type: "color", color: { r: clamp(r), g: clamp(g), b: clamp(b), a: 1 } } });
  }
  await exec(doc, { cmd: "deselect" });
}

async function buildPanoramaPair(): Promise<{ doc: number; info: DocInfo }> {
  const { doc } = await engine().call("create-document", {
    name: "Panorama Stitch Pair",
    width: 900,
    height: 520,
    depth: "u8",
    background: null,
  });
  const left = (await engine().call("info", { doc })).root[0]!;
  await exec(doc, { cmd: "set-layer-props", id: left, props: { name: "Left Frame" } });
  await paintSceneFrame(doc, left, -80, 1.0);
  // Crop left frame right margin to transparent so overlap is partial.
  await exec(doc, { cmd: "select", shape: { type: "rect", x: 640, y: 0, w: 260, h: 520 }, mode: "replace" });
  await exec(doc, { cmd: "clear", id: left, background: { r: 0, g: 0, b: 0, a: 0 } });
  await exec(doc, { cmd: "deselect" });

  const right = (await exec(doc, { cmd: "new-layer", name: "Right Frame" })).value as number;
  await paintSceneFrame(doc, right, 90, 0.94);
  await exec(doc, { cmd: "select", shape: { type: "rect", x: 0, y: 0, w: 260, h: 520 }, mode: "replace" });
  await exec(doc, { cmd: "clear", id: right, background: { r: 0, g: 0, b: 0, a: 0 } });
  await exec(doc, { cmd: "deselect" });

  await exec(doc, { cmd: "set-selected-layers", ids: [left, right] });
  return { doc, info: await finishDoc(doc) };
}

async function buildHdrBrackets(): Promise<{ doc: number; info: DocInfo }> {
  const { doc } = await engine().call("create-document", {
    name: "HDR Bracket Stack",
    width: 800,
    height: 540,
    depth: "u8",
    background: null,
  });
  const dark = (await engine().call("info", { doc })).root[0]!;
  await exec(doc, { cmd: "set-layer-props", id: dark, props: { name: "Exposure -2 EV" } });
  await paintSceneFrame(doc, dark, -40, 0.4);

  const mid = (await exec(doc, { cmd: "new-layer", name: "Exposure 0 EV" })).value as number;
  await paintSceneFrame(doc, mid, -40, 1.0);

  const bright = (await exec(doc, { cmd: "new-layer", name: "Exposure +2 EV" })).value as number;
  await paintSceneFrame(doc, bright, -40, 1.85);

  await exec(doc, { cmd: "set-selected-layers", ids: [dark, mid, bright] });
  return { doc, info: await finishDoc(doc) };
}

export async function openSampleDocument(id: SampleId): Promise<void> {
  try {
    const res =
      id === "tone-study"
        ? await buildToneStudy()
        : id === "poster-layout"
          ? await buildPosterLayout()
          : id === "panorama-pair"
            ? await buildPanoramaPair()
            : await buildHdrBrackets();
    useDocs.getState().add({ id: res.doc, info: res.info, projectId: null });
  } catch (e) {
    notifyError(e, "Could not open sample document");
  }
}
