import type { ToolId } from "../state/tools";
import { cropTool } from "./crop";
import { moveTool, transformTool } from "./move";
import { handTool, zoomTool } from "./navigation";
import {
  backgroundEraserTool,
  blurTool,
  brushTool,
  colorReplaceTool,
  historyBrushTool,
  magicEraserTool,
  mixerTool,
  patternStampTool,
  pencilTool,
  bucketTool,
  burnTool,
  cloneTool,
  dodgeTool,
  eraserTool,
  eyedropperTool,
  gradientTool,
  healTool,
  sharpenTool,
  smudgeTool,
  spongeTool,
  spotHealTool,
} from "./paint";
import { contentAwareMoveTool, liquifyTool, patchTool } from "./retouch";
import { perspectiveWarpTool, puppetWarpTool } from "./warpTools";
import { lassoTool, magicWandTool, marqueeEllipseTool, marqueeRectTool, polygonLassoTool, quickSelectionTool } from "./selection";
import type { Tool } from "./types";
import { ellipseShapeTool, lineShapeTool, penTool, polygonShapeTool, rectShapeTool, textTool } from "./vector";
import { directSelectTool, pathSelectTool } from "./pathTools";
import { artboardTool } from "./artboard";

export const TOOLS: Record<ToolId, Tool> = {
  move: moveTool,
  artboard: artboardTool,
  transform: transformTool,
  "puppet-warp": puppetWarpTool,
  "perspective-warp": perspectiveWarpTool,
  "marquee-rect": marqueeRectTool,
  "marquee-ellipse": marqueeEllipseTool,
  lasso: lassoTool,
  "polygon-lasso": polygonLassoTool,
  "magic-wand": magicWandTool,
  "quick-selection": quickSelectionTool,
  crop: cropTool,
  eyedropper: eyedropperTool,
  "spot-heal": spotHealTool,
  heal: healTool,
  patch: patchTool,
  "content-aware-move": contentAwareMoveTool,
  brush: brushTool,
  pencil: pencilTool,
  "color-replace": colorReplaceTool,
  mixer: mixerTool,
  "history-brush": historyBrushTool,
  clone: cloneTool,
  "pattern-stamp": patternStampTool,
  eraser: eraserTool,
  "background-eraser": backgroundEraserTool,
  "magic-eraser": magicEraserTool,
  gradient: gradientTool,
  bucket: bucketTool,
  blur: blurTool,
  sharpen: sharpenTool,
  smudge: smudgeTool,
  dodge: dodgeTool,
  burn: burnTool,
  sponge: spongeTool,
  text: textTool,
  pen: penTool,
  "path-select": pathSelectTool,
  "direct-select": directSelectTool,
  "shape-rect": rectShapeTool,
  "shape-ellipse": ellipseShapeTool,
  "shape-polygon": polygonShapeTool,
  "shape-line": lineShapeTool,
  hand: handTool,
  zoom: zoomTool,
  liquify: liquifyTool,
};

export interface ToolGroup {
  tools: { id: ToolId; label: string; key: string }[];
}

/** Toolbar layout: one slot per group; the first tool is the default. */
export const TOOL_GROUPS: ToolGroup[] = [
  {
    tools: [
      { id: "move", label: "Move", key: "V" },
      { id: "artboard", label: "Artboard", key: "V" },
      { id: "transform", label: "Free Transform", key: "Ctrl+T" },
    ],
  },
  {
    tools: [
      { id: "marquee-rect", label: "Rectangular Marquee", key: "M" },
      { id: "marquee-ellipse", label: "Elliptical Marquee", key: "M" },
    ],
  },
  {
    tools: [
      { id: "lasso", label: "Lasso", key: "L" },
      { id: "polygon-lasso", label: "Polygonal Lasso", key: "L" },
    ],
  },
  {
    tools: [
      { id: "quick-selection", label: "Quick Selection", key: "W" },
      { id: "magic-wand", label: "Magic Wand", key: "W" },
    ],
  },
  { tools: [{ id: "crop", label: "Crop", key: "C" }] },
  { tools: [{ id: "eyedropper", label: "Eyedropper", key: "I" }] },
  {
    tools: [
      { id: "spot-heal", label: "Spot Healing Brush", key: "J" },
      { id: "heal", label: "Healing Brush", key: "J" },
      { id: "patch", label: "Patch", key: "J" },
      { id: "content-aware-move", label: "Content-Aware Move", key: "J" },
    ],
  },
  {
    tools: [
      { id: "brush", label: "Brush", key: "B" },
      { id: "pencil", label: "Pencil", key: "B" },
      { id: "color-replace", label: "Color Replacement", key: "B" },
      { id: "mixer", label: "Mixer Brush", key: "B" },
    ],
  },
  {
    tools: [
      { id: "clone", label: "Clone Stamp", key: "S" },
      { id: "pattern-stamp", label: "Pattern Stamp", key: "S" },
    ],
  },
  { tools: [{ id: "history-brush", label: "History Brush", key: "Y" }] },
  {
    tools: [
      { id: "eraser", label: "Eraser", key: "E" },
      { id: "background-eraser", label: "Background Eraser", key: "E" },
      { id: "magic-eraser", label: "Magic Eraser", key: "E" },
    ],
  },
  {
    tools: [
      { id: "gradient", label: "Gradient", key: "G" },
      { id: "bucket", label: "Paint Bucket", key: "G" },
    ],
  },
  {
    tools: [
      { id: "blur", label: "Blur", key: "R" },
      { id: "sharpen", label: "Sharpen", key: "R" },
      { id: "smudge", label: "Smudge", key: "R" },
    ],
  },
  {
    tools: [
      { id: "dodge", label: "Dodge", key: "O" },
      { id: "burn", label: "Burn", key: "O" },
      { id: "sponge", label: "Sponge", key: "O" },
    ],
  },
  { tools: [{ id: "pen", label: "Pen", key: "P" }] },
  {
    tools: [
      { id: "path-select", label: "Path Selection", key: "A" },
      { id: "direct-select", label: "Direct Selection", key: "A" },
    ],
  },
  { tools: [{ id: "text", label: "Type", key: "T" }] },
  {
    tools: [
      { id: "shape-rect", label: "Rectangle", key: "U" },
      { id: "shape-ellipse", label: "Ellipse", key: "U" },
      { id: "shape-polygon", label: "Polygon", key: "U" },
      { id: "shape-line", label: "Line", key: "U" },
    ],
  },
  { tools: [{ id: "liquify", label: "Liquify", key: "Shift+Ctrl+X" }] },
  { tools: [{ id: "hand", label: "Hand", key: "H" }] },
  { tools: [{ id: "zoom", label: "Zoom", key: "Z" }] },
];

export function toolLabel(id: ToolId): string {
  if (id === "puppet-warp") return "Puppet Warp";
  if (id === "perspective-warp") return "Perspective Warp";
  for (const g of TOOL_GROUPS) for (const t of g.tools) if (t.id === id) return t.label;
  return id;
}
