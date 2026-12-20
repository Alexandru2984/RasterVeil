// Every user-invokable action, shared by menus, shortcuts and buttons.

import type { AlignEdge, AlignTo, AutoOptions, Command, DistributeMode, NewMask, Rotation } from "@rasterveil/wasm-bridge";
import { engine } from "../engine/client";
import { fitView, nextZoomStep, zoomAt } from "../lib/geometry";
import { closeDocument, runOn, saveProject, saveProjectFile } from "../state/actions";
import { activeDoc, activeLayer, isPlaneTarget, siblingsOf, parentOf, useDocs, type DocEntry } from "../state/docs";
import { useTools } from "../state/tools";
import { brushKey, gradientPreset } from "../tools/paint";
import { usePresets } from "../state/presets";
import { notifyError, useUi } from "../state/ui";
import { openSampleDocument } from "../lib/samples";
import { openFilePicker, pasteFromClipboard, placeFilePicker } from "./files";
import { saveToCloud } from "../state/account";
import { setDocProof, useProof } from "../state/proof";
import { activeTarget, loadPath, setActivePath } from "../state/paths";
import { addVectorMaskFromPath, canAddVectorMask } from "./pathActions";
import { loadUserFont } from "../lib/fonts";
import { useTextEdit } from "../tools/vector";

export interface Action {
  label: string;
  /** e.g. "Mod+Shift+Z"; Mod = Ctrl (Cmd on macOS). */
  shortcut?: string;
  /** Alternative shortcuts (not shown in menus). */
  alt?: string[];
  enabled?: () => boolean;
  checked?: () => boolean;
  run: () => unknown;
}

const hasDoc = () => activeDoc() !== null;
const idle = () => {
  const d = activeDoc();
  return d !== null && d.info.session === "none";
};
const mode = () => activeDoc()?.info.mode.type;
const hasLayer = () => {
  const d = activeDoc();
  return !!d && d.info.session === "none" && d.info.activeLayer !== null;
};
const rasterLayer = () => {
  const d = activeDoc();
  return !!d && d.info.session === "none" && activeLayer(d.info)?.kind === "raster";
};
const multiRasterLayers = () => {
  const d = activeDoc();
  return !!d && d.info.session === "none" && d.info.layers.filter((l) => l.kind === "raster").length >= 2;
};
const textLayer = () => {
  const d = activeDoc();
  return !!d && d.info.session === "none" && activeLayer(d.info)?.kind === "text";
};
const activeTextInfo = () => {
  const d = activeDoc();
  if (!d || d.info.session !== "none") return null;
  const l = activeLayer(d.info);
  return l?.kind === "text" ? (l.text ?? null) : null;
};
const hasSelection = () => !!activeDoc()?.info.selection.active && idle();
/** A raster or smart object layer whose pixels (not a mask) are targeted. */
const photoLayer = () => {
  const d = activeDoc();
  if (!d || d.info.session !== "none" || isPlaneTarget(d.target)) return false;
  const kind = activeLayer(d.info)?.kind;
  return kind === "raster" || kind === "smart-object";
};

function doc(): DocEntry {
  const d = activeDoc();
  if (!d) throw new Error("no document");
  return d;
}

function exec(command: Command, busy?: string): Promise<unknown> {
  return runOn(doc().id, command, { busy });
}

/** Proof Colors and Gamut Warning; without a CMYK profile, Proof Setup opens. */
function toggleProof(which: "colors" | "gamut"): void {
  const d = doc();
  if (!useProof.getState().profile) {
    useUi.getState().openDialog({ kind: "proof-setup" });
    return;
  }
  // The store is current even while earlier toggles are on their way.
  const now = useDocs.getState().docs[d.id]?.proof ?? d.proof;
  const next = { ...now, [which]: !now[which] };
  void setDocProof(d, next.colors, next.gamut);
}

/** Quick Mask: the selection becomes the plane painting and filters edit. */
export function toggleQuickMask(): void {
  const d = doc();
  useDocs.getState().patch(d.id, { target: d.target === "selection" ? "pixels" : "selection" });
}

function layerId(): number {
  const id = doc().info.activeLayer;
  if (id === null) throw new Error("no active layer");
  return id;
}

/** Selected layers (or the active one). */
function targets(): number[] {
  const info = doc().info;
  const a = info.activeLayer;
  if (a === null) return [];
  return info.selectedLayers.includes(a) ? [...info.selectedLayers] : [a];
}

function viewport(): { w: number; h: number } {
  const el = document.querySelector<HTMLCanvasElement>("[data-testid=viewport]");
  const r = el?.getBoundingClientRect();
  return { w: r?.width ?? 800, h: r?.height ?? 600 };
}

function zoomBy(dir: 1 | -1): void {
  const d = activeDoc();
  if (!d?.view) return;
  const { w, h } = viewport();
  const z = nextZoomStep(d.view.zoom, dir);
  useDocs.getState().setView(d.id, zoomAt(d.view, z / d.view.zoom, { x: w / 2, y: h / 2 }, w, h));
}

function zoomTo(z: number): void {
  const d = activeDoc();
  if (!d?.view) return;
  useDocs.getState().setView(d.id, { ...d.view, zoom: z });
}

function fit(): void {
  const d = activeDoc();
  if (!d) return;
  const { w, h } = viewport();
  useDocs.getState().setView(d.id, fitView(d.info.width, d.info.height, w, h));
}

function rotateView(deg: number | null): void {
  const d = activeDoc();
  if (!d?.view) return;
  useDocs.getState().setView(d.id, { ...d.view, rotation: deg === null ? 0 : d.view.rotation + (deg * Math.PI) / 180 });
}

function arrange(where: "front" | "forward" | "backward" | "back"): void {
  const d = doc();
  const id = layerId();
  const sib = siblingsOf(d.info, id);
  const idx = sib.indexOf(id);
  const parent = parentOf(d.info, id);
  // move-layer indices count after removal of the moved layer.
  const n = sib.length - 1;
  const index = where === "front" ? n : where === "back" ? 0 : where === "forward" ? Math.min(n, idx + 1) : Math.max(0, idx - 1);
  if (index === idx) return;
  void exec({ cmd: "move-layer", id, parent, index });
}

function rotateCanvas(rotation: Rotation): void {
  void exec({ cmd: "rotate-canvas", rotation, filter: "bicubic" }, "Rotating…");
}

function addMask(kind: NewMask): void {
  void exec({ cmd: "add-mask", id: layerId(), kind });
}

/** Align target: the canvas when chosen in the Move options, else the
 *  selection when there is one, else the selected layers (a single layer
 *  aligns to the canvas). */
function alignTarget(): AlignTo {
  if (useTools.getState().options.move.alignToCanvas) return "canvas";
  if (doc().info.selection.active) return "selection";
  return targets().length >= 2 ? "layers" : "canvas";
}

const canAlign = () => hasLayer();
const canDistribute = () => hasLayer() && targets().length >= 3;

function align(edge: AlignEdge, label: string): Action {
  return { label, enabled: canAlign, run: () => exec({ cmd: "align-layers", ids: targets(), to: alignTarget(), edge }) };
}

function distribute(how: DistributeMode, label: string): Action {
  return { label, enabled: canDistribute, run: () => exec({ cmd: "distribute-layers", ids: targets(), how }) };
}

function addVectorMask(mask: "reveal-all" | "hide-all"): void {
  const d = doc();
  const id = layerId();
  void runOn(d.id, { cmd: "add-vector-mask", id, mask }).then((r) => r && setActivePath(d.id, { "vector-mask": id }));
}

/** Copies pixels (selection bounds of the active layer, or merged) as PNG. */
async function copyPixels(merged: boolean, cut: boolean): Promise<void> {
  const d = doc();
  if (!navigator.clipboard?.write || typeof ClipboardItem === "undefined") {
    notifyError(new Error("This browser does not allow writing images to the clipboard."));
    return;
  }
  const region = d.info.selection.active ? d.info.selection.bounds : null;
  try {
    const r = await engine().call("export", { doc: d.id, options: { format: "png", region, layers: merged ? null : [layerId()], compression: 1 } });
    await navigator.clipboard.write([new ClipboardItem({ "image/png": new Blob([r.bytes], { type: "image/png" }) })]);
    if (cut) await exec({ cmd: "clear", id: layerId(), background: useTools.getState().background });
    useUi.getState().notify("info", merged ? "Copied the merged image." : "Copied.");
  } catch (e) {
    notifyError(e, "Copy failed");
  }
}

async function duplicateDocument(): Promise<void> {
  const d = doc();
  try {
    const { bytes } = await engine().call("save-project", { doc: d.id });
    const r = await engine().call("open-project", { bytes: bytes.buffer }, [bytes.buffer]);
    await runOn(r.doc, { cmd: "rename-document", name: `${d.info.name} copy` });
    useDocs.getState().add({ id: r.doc, info: (await engine().call("info", { doc: r.doc })) ?? r.info, projectId: null });
  } catch (e) {
    notifyError(e, "Could not duplicate the document");
  }
}

const open = (d: Parameters<ReturnType<typeof useUi.getState>["openDialog"]>[0]) => () => useUi.getState().openDialog(d);

/** A raster layer's pixels, or a mask or channel being edited. */
const pixelPlane = () => {
  const d = activeDoc();
  if (!d || d.info.session !== "none") return false;
  return isPlaneTarget(d.target) || activeLayer(d.info)?.kind === "raster";
};
const target = () => ({ id: doc().info.activeLayer ?? 0, target: doc().target });

export const ACTIONS = {
  // ---- file
  "file.new": { label: "New…", shortcut: "Mod+N", alt: ["Alt+N"], run: open({ kind: "new-document" }) },
  "file.open": { label: "Open…", shortcut: "Mod+O", run: () => openFilePicker() },
  "file.sample-tone": { label: "Tone & Color Study", enabled: () => useDocs.getState().ready, run: () => void openSampleDocument("tone-study") },
  "file.sample-poster": { label: "Poster Layout", enabled: () => useDocs.getState().ready, run: () => void openSampleDocument("poster-layout") },
  "file.sample-panorama": { label: "Panorama Stitch Pair", enabled: () => useDocs.getState().ready, run: () => void openSampleDocument("panorama-pair") },
  "file.sample-hdr": { label: "HDR Bracket Stack", enabled: () => useDocs.getState().ready, run: () => void openSampleDocument("hdr-brackets") },
  "file.projects": { label: "Projects…", shortcut: "Mod+Shift+O", run: open({ kind: "projects" }) },
  "file.place": { label: "Place Embedded…", enabled: idle, run: () => placeFilePicker(true) },
  "file.import-layer": { label: "Import as Layer…", enabled: idle, run: () => placeFilePicker(false) },
  "file.save": { label: "Save", shortcut: "Mod+S", enabled: idle, run: () => void saveProject(doc().id) },
  "file.save-file": { label: "Save Project File (.rvl)…", shortcut: "Mod+Shift+S", enabled: idle, run: () => saveProjectFile(doc().id) },
  "file.save-cloud": { label: "Save to Cloud", enabled: idle, run: () => void saveToCloud(doc().id) },
  "file.save-cloud-new": { label: "Save to Cloud as New", enabled: idle, run: () => void saveToCloud(doc().id, { asNew: true }) },
  "file.export": { label: "Export As…", shortcut: "Mod+Alt+Shift+W", enabled: idle, run: open({ kind: "export" }) },
  "file.export-artboards": {
    label: "Artboards to Files…",
    enabled: () => idle() && doc().info.layers.some((l) => l.artboard !== null),
    run: open({ kind: "export-artboards" }),
  },
  "file.batch": { label: "Batch…", run: open({ kind: "batch" }) },
  "file.photomerge": { label: "Photomerge…", run: open({ kind: "photomerge" }) },
  "file.focus-stack": { label: "Focus Stack…", run: open({ kind: "focus-stack" }) },
  "file.merge-hdr": { label: "Merge to HDR…", run: open({ kind: "merge-hdr" }) },
  "file.duplicate": { label: "Duplicate Document", enabled: idle, run: duplicateDocument },
  "file.close": { label: "Close", shortcut: "Alt+W", enabled: hasDoc, run: () => closeDocument(doc().id) },

  // ---- edit
  "edit.undo": { label: "Undo", shortcut: "Mod+Z", enabled: () => idle() && doc().info.history.canUndo, run: () => exec({ cmd: "undo" }) },
  "edit.redo": { label: "Redo", shortcut: "Mod+Shift+Z", enabled: () => idle() && doc().info.history.canRedo, run: () => exec({ cmd: "redo" }) },
  "edit.cut": { label: "Cut", shortcut: "Mod+X", enabled: rasterLayer, run: () => copyPixels(false, true) },
  "edit.copy": { label: "Copy", shortcut: "Mod+C", enabled: rasterLayer, run: () => copyPixels(false, false) },
  "edit.copy-merged": { label: "Copy Merged", shortcut: "Mod+Shift+C", enabled: idle, run: () => copyPixels(true, false) },
  "edit.paste": { label: "Paste", enabled: () => useDocs.getState().ready, run: () => pasteFromClipboard(false) },
  "edit.paste-new": { label: "Paste as New Document", enabled: () => useDocs.getState().ready, run: () => pasteFromClipboard(true) },
  "edit.clear": { label: "Clear", shortcut: "Delete", alt: ["Backspace"], enabled: hasLayer, run: () => exec({ cmd: "clear", id: layerId(), target: doc().target, background: useTools.getState().background }) },
  "edit.fill": { label: "Fill…", shortcut: "Shift+F5", enabled: hasLayer, run: open({ kind: "fill" }) },
  "edit.content-aware-fill": { label: "Content-Aware Fill…", enabled: () => rasterLayer() && hasSelection(), run: open({ kind: "fill", contents: "content-aware" }) },
  "edit.fill-fg": { label: "Fill with Foreground", shortcut: "Alt+Backspace", enabled: hasLayer, run: () => exec({ cmd: "fill", id: layerId(), target: doc().target, source: { type: "color", color: useTools.getState().foreground } }) },
  "edit.fill-bg": { label: "Fill with Background", shortcut: "Mod+Backspace", enabled: hasLayer, run: () => exec({ cmd: "fill", id: layerId(), target: doc().target, source: { type: "color", color: useTools.getState().background } }) },
  "edit.stroke": { label: "Stroke…", enabled: () => rasterLayer() && hasSelection(), run: open({ kind: "stroke" }) },
  "edit.free-transform": {
    label: "Free Transform",
    shortcut: "Mod+T",
    enabled: hasLayer,
    run: () => useTools.getState().setTool("transform"),
  },
  "edit.content-aware-scale": {
    label: "Content-Aware Scale…",
    shortcut: "Mod+Alt+Shift+C",
    enabled: rasterLayer,
    run: open({ kind: "content-aware-scale" }),
  },
  "edit.puppet-warp": {
    label: "Puppet Warp",
    enabled: rasterLayer,
    run: () => useTools.getState().setTool("puppet-warp"),
  },
  "edit.perspective-warp": {
    label: "Perspective Warp",
    enabled: rasterLayer,
    run: () => useTools.getState().setTool("perspective-warp"),
  },
  "edit.auto-align": {
    label: "Auto-Align Layers…",
    enabled: multiRasterLayers,
    run: open({ kind: "auto-align" }),
  },
  "edit.auto-blend": {
    label: "Auto-Blend Layers…",
    enabled: multiRasterLayers,
    run: open({ kind: "auto-blend" }),
  },
  "edit.flip-h": { label: "Flip Layer Horizontal", enabled: hasLayer, run: () => exec({ cmd: "flip-layers", ids: targets(), horizontal: true }) },
  "edit.flip-v": { label: "Flip Layer Vertical", enabled: hasLayer, run: () => exec({ cmd: "flip-layers", ids: targets(), horizontal: false }) },
  "edit.define-brush": { label: "Define Brush Preset…", enabled: () => !!activeDoc(), run: open({ kind: "define-asset", asset: "brush" }) },
  "edit.define-pattern": { label: "Define Pattern…", enabled: () => !!activeDoc(), run: open({ kind: "define-asset", asset: "pattern" }) },
  "edit.shortcuts": { label: "Keyboard Shortcuts…", shortcut: "Mod+Alt+Shift+K", run: open({ kind: "shortcuts" }) },
  "edit.preferences": { label: "Preferences…", shortcut: "Mod+K", run: open({ kind: "preferences" }) },
  "edit.history-clear": { label: "Clear History", enabled: idle, run: () => exec({ cmd: "clear-history" }) },

  // ---- image
  "image.mode-grayscale": {
    label: "Grayscale",
    enabled: () => idle() && mode() !== "grayscale",
    checked: () => mode() === "grayscale",
    // Duotone inks are dropped without asking; color is discarded on request.
    run: () => (mode() === "duotone" ? exec({ cmd: "convert-mode", mode: { type: "grayscale" } }, "Converting…") : useUi.getState().openDialog({ kind: "grayscale" })),
  },
  "image.mode-duotone": { label: "Duotone…", enabled: () => idle() && (mode() === "grayscale" || mode() === "duotone"), checked: () => mode() === "duotone", run: open({ kind: "duotone" }) },
  "image.mode-indexed": { label: "Indexed Color…", enabled: () => idle() && (mode() === "rgb" || mode() === "grayscale" || mode() === "lab" || mode() === "cmyk"), checked: () => mode() === "indexed", run: open({ kind: "indexed-color" }) },
  "image.mode-rgb": { label: "RGB Color", enabled: () => idle() && mode() !== "rgb", checked: () => mode() === "rgb", run: () => exec({ cmd: "convert-mode", mode: { type: "rgb" } }, "Converting…") },
  "image.mode-cmyk": { label: "CMYK Color", enabled: () => idle() && mode() !== "cmyk", checked: () => mode() === "cmyk", run: () => exec({ cmd: "convert-mode", mode: { type: "cmyk" } }, "Converting…") },
  "image.mode-lab": { label: "Lab Color", enabled: () => idle() && mode() !== "lab", checked: () => mode() === "lab", run: () => exec({ cmd: "convert-mode", mode: { type: "lab" } }, "Converting…") },
  "image.depth-8": { label: "8 Bits/Channel", enabled: idle, checked: () => activeDoc()?.info.depth === "u8", run: () => exec({ cmd: "set-depth", depth: "u8" }, "Converting…") },
  "image.depth-16": { label: "16 Bits/Channel", enabled: () => idle() && mode() !== "indexed", checked: () => activeDoc()?.info.depth === "u16", run: () => exec({ cmd: "set-depth", depth: "u16" }, "Converting…") },
  "image.depth-32": { label: "32 Bits/Channel (float)", enabled: () => idle() && mode() !== "indexed", checked: () => activeDoc()?.info.depth === "f32", run: () => exec({ cmd: "set-depth", depth: "f32" }, "Converting…") },
  "image.color-table": { label: "Color Table…", enabled: () => idle() && mode() === "indexed", run: open({ kind: "color-table" }) },
  "image.size": { label: "Image Size…", shortcut: "Mod+Alt+I", enabled: idle, run: open({ kind: "image-size" }) },
  "image.canvas-size": { label: "Canvas Size…", shortcut: "Mod+Alt+C", enabled: idle, run: open({ kind: "canvas-size" }) },
  "image.rotate-180": { label: "180°", enabled: idle, run: () => rotateCanvas({ type: "r180" }) },
  "image.rotate-cw": { label: "90° Clockwise", enabled: idle, run: () => rotateCanvas({ type: "cw90" }) },
  "image.rotate-ccw": { label: "90° Counter Clockwise", enabled: idle, run: () => rotateCanvas({ type: "ccw90" }) },
  "image.rotate-arbitrary": { label: "Arbitrary…", enabled: idle, run: open({ kind: "rotate-arbitrary" }) },
  "image.color-space": { label: "Color Space…", enabled: idle, run: open({ kind: "color-space" }) },
  "image.flip-h": { label: "Flip Canvas Horizontal", enabled: idle, run: () => exec({ cmd: "flip-canvas", horizontal: true }) },
  "image.flip-v": { label: "Flip Canvas Vertical", enabled: idle, run: () => exec({ cmd: "flip-canvas", horizontal: false }) },
  "image.auto-tone": { label: "Auto Tone", shortcut: "Mod+Shift+L", enabled: pixelPlane, run: () => exec({ cmd: "auto-adjust", ...target(), options: autoOptions("tone") }) },
  "image.auto-contrast": { label: "Auto Contrast", shortcut: "Mod+Alt+Shift+L", enabled: pixelPlane, run: () => exec({ cmd: "auto-adjust", ...target(), options: autoOptions("contrast") }) },
  "image.auto-color": { label: "Auto Color", shortcut: "Mod+Shift+B", enabled: pixelPlane, run: () => exec({ cmd: "auto-adjust", ...target(), options: autoOptions("color") }) },
  "image.desaturate": { label: "Desaturate", shortcut: "Mod+Shift+U", enabled: pixelPlane, run: () => exec({ cmd: "desaturate", ...target() }) },
  "image.equalize": {
    label: "Equalize",
    enabled: pixelPlane,
    // With a selection, ask whether to change only the selection.
    run: () => (doc().info.selection.active && doc().target !== "selection" ? useUi.getState().openDialog({ kind: "equalize" }) : exec({ cmd: "equalize", ...target() })),
  },
  "image.match-color": { label: "Match Color…", enabled: pixelPlane, run: open({ kind: "filter", filter: "match-color" }) },
  "image.replace-color": { label: "Replace Color…", enabled: pixelPlane, run: open({ kind: "filter", filter: "replace-color" }) },
  "image.hdr-toning": { label: "HDR Toning…", enabled: pixelPlane, run: open({ kind: "filter", filter: "hdr-toning" }) },
  "image.crop-selection": {
    label: "Crop to Selection",
    enabled: hasSelection,
    run: () => {
      const b = doc().info.selection.bounds;
      if (b) void exec({ cmd: "crop", rect: b, delete_cropped: true });
    },
  },
  "image.reveal-all": { label: "Reveal All", enabled: idle, run: () => exec({ cmd: "reveal-all" }) },
  "image.trim": { label: "Trim…", enabled: idle, run: open({ kind: "trim" }) },
  "image.apply-image": { label: "Apply Image…", enabled: () => pixelPlane() || (idle() && activeDoc()?.target === "mask"), run: open({ kind: "apply-image" }) },
  "image.calculations": { label: "Calculations…", enabled: idle, run: open({ kind: "calculations" }) },

  // ---- layer
  "layer.new": { label: "New Layer", shortcut: "Mod+Shift+N", enabled: idle, run: () => exec({ cmd: "new-layer" }) },
  "layer.new-group": { label: "New Group", enabled: idle, run: () => exec({ cmd: "new-group" }) },
  "layer.new-artboard": { label: "Artboard…", enabled: idle, run: open({ kind: "new-artboard" }) },
  "layer.artboard-from-layers": {
    label: "Artboard from Layers…",
    enabled: () => {
      const l = hasLayer() ? activeLayer(doc().info) : null;
      return !!l && doc().info.root.includes(l.id) && !l.background && l.artboard === null;
    },
    run: open({ kind: "new-artboard", fromLayers: true }),
  },
  "layer.duplicate": { label: "Duplicate Layer", enabled: hasLayer, run: () => exec({ cmd: "duplicate-layers", ids: targets() }) },
  "layer.delete": { label: "Delete Layer", enabled: hasLayer, run: () => exec({ cmd: "delete-layers", ids: targets() }) },
  "layer.properties": { label: "Layer Properties…", enabled: hasLayer, run: () => useUi.getState().openDialog({ kind: "layer-properties", layer: layerId() }) },
  "layer.style": { label: "Layer Style…", enabled: hasLayer, run: () => useUi.getState().openDialog({ kind: "layer-style", layer: layerId() }) },
  "layer.fill-solid": {
    label: "Solid Color…",
    enabled: idle,
    run: () => exec({ cmd: "add-fill-layer", fill: { type: "solid", color: useTools.getState().foreground } }),
  },
  "layer.fill-gradient": {
    label: "Gradient…",
    enabled: idle,
    run: () => {
      const t = useTools.getState();
      const d = doc().info;
      const g = gradientPreset(t.options.gradient.preset, t.foreground, t.background, t.options.gradient.custom);
      return exec({
        cmd: "add-fill-layer",
        fill: {
          type: "gradient",
          gradient: structuredClone(g),
          shape: t.options.gradient.shape,
          start: { x: 0, y: d.height / 2 },
          end: { x: d.width, y: d.height / 2 },
        },
      });
    },
  },
  "layer.via-copy": { label: "Layer via Copy", shortcut: "Mod+J", enabled: rasterLayer, run: () => exec({ cmd: "layer-via", id: layerId(), cut: false }) },
  "layer.via-cut": { label: "Layer via Cut", shortcut: "Mod+Shift+J", enabled: rasterLayer, run: () => exec({ cmd: "layer-via", id: layerId(), cut: true }) },
  "layer.mask-reveal": { label: "Reveal All", enabled: hasLayer, run: () => addMask("reveal-all") },
  "layer.mask-hide": { label: "Hide All", enabled: hasLayer, run: () => addMask("hide-all") },
  "layer.mask-reveal-sel": { label: "Reveal Selection", enabled: hasSelection, run: () => addMask("reveal-selection") },
  "layer.mask-hide-sel": { label: "Hide Selection", enabled: hasSelection, run: () => addMask("hide-selection") },
  "layer.mask-transparency": { label: "From Transparency", enabled: rasterLayer, run: () => addMask("from-transparency") },
  "layer.mask-delete": { label: "Delete", enabled: () => hasLayer() && !!activeLayer(doc().info)?.mask, run: () => exec({ cmd: "delete-mask", id: layerId(), apply: false }) },
  "layer.mask-apply": { label: "Apply", enabled: () => rasterLayer() && !!activeLayer(doc().info)?.mask, run: () => exec({ cmd: "delete-mask", id: layerId(), apply: true }) },
  "layer.mask-toggle": {
    label: "Disable",
    enabled: () => hasLayer() && !!activeLayer(doc().info)?.mask,
    checked: () => (activeDoc() ? activeLayer(doc().info)?.mask?.enabled === false : false),
    run: () => {
      const m = activeLayer(doc().info)?.mask;
      if (m) void exec({ cmd: "set-mask-props", id: layerId(), props: { enabled: !m.enabled } });
    },
  },
  "layer.vmask-reveal": { label: "Reveal All", enabled: () => canAddVectorMask(activeDoc()), run: () => addVectorMask("reveal-all") },
  "layer.vmask-hide": { label: "Hide All", enabled: () => canAddVectorMask(activeDoc()), run: () => addVectorMask("hide-all") },
  "layer.vmask-path": { label: "Current Path", enabled: () => canAddVectorMask(activeDoc()) && activeTarget(doc()) !== null, run: () => addVectorMaskFromPath(doc()) },
  "layer.vmask-delete": { label: "Delete", enabled: () => hasLayer() && !!activeLayer(doc().info)?.vectorMask, run: () => exec({ cmd: "delete-vector-mask", id: layerId() }) },
  "layer.vmask-toggle": {
    label: "Disable",
    enabled: () => hasLayer() && !!activeLayer(doc().info)?.vectorMask,
    checked: () => (activeDoc() ? activeLayer(doc().info)?.vectorMask?.enabled === false : false),
    run: () => {
      const m = activeLayer(doc().info)?.vectorMask;
      if (m) void exec({ cmd: "set-vector-mask", id: layerId(), enabled: !m.enabled });
    },
  },
  "layer.rasterize-vmask": { label: "Rasterize Vector Mask", enabled: () => hasLayer() && !!activeLayer(doc().info)?.vectorMask, run: () => exec({ cmd: "rasterize-vector-mask", id: layerId() }) },
  "layer.align-top": align("top", "Top Edges"),
  "layer.align-vcenter": align("vertical-center", "Vertical Centers"),
  "layer.align-bottom": align("bottom", "Bottom Edges"),
  "layer.align-left": align("left", "Left Edges"),
  "layer.align-hcenter": align("horizontal-center", "Horizontal Centers"),
  "layer.align-right": align("right", "Right Edges"),
  "layer.distribute-top": distribute("top", "Top Edges"),
  "layer.distribute-vcenter": distribute("vertical-center", "Vertical Centers"),
  "layer.distribute-bottom": distribute("bottom", "Bottom Edges"),
  "layer.distribute-left": distribute("left", "Left Edges"),
  "layer.distribute-hcenter": distribute("horizontal-center", "Horizontal Centers"),
  "layer.distribute-right": distribute("right", "Right Edges"),
  "layer.distribute-hspace": distribute("horizontal-spacing", "Horizontal Spacing"),
  "layer.distribute-vspace": distribute("vertical-spacing", "Vertical Spacing"),
  "layer.clip": {
    label: "Create Clipping Mask",
    shortcut: "Mod+Alt+G",
    enabled: hasLayer,
    checked: () => (activeDoc() ? !!activeLayer(doc().info)?.clipped : false),
    run: () => {
      const l = activeLayer(doc().info);
      if (l) void exec({ cmd: "set-layer-props", id: l.id, props: { clipped: !l.clipped } });
    },
  },
  "layer.smart-convert": { label: "Convert to Smart Object", enabled: hasLayer, run: () => exec({ cmd: "convert-to-smart-object", id: layerId() }) },
  "layer.smart-filters": { label: "Edit Smart Filters…", enabled: () => hasLayer() && activeLayer(doc().info)?.kind === "smart-object", run: () => useUi.getState().openDialog({ kind: "smart-filters", layer: layerId() }) },
  "layer.rasterize": { label: "Rasterize Layer", enabled: () => hasLayer() && activeLayer(doc().info)?.kind !== "raster", run: () => exec({ cmd: "rasterize", id: layerId() }) },
  "layer.group": { label: "Group Layers", shortcut: "Mod+G", enabled: hasLayer, run: () => exec({ cmd: "group-layers", ids: targets() }) },
  "layer.ungroup": { label: "Ungroup Layers", shortcut: "Mod+Shift+G", enabled: () => hasLayer() && activeLayer(doc().info)?.kind === "group", run: () => exec({ cmd: "ungroup", id: layerId() }) },
  "layer.convert-artboard": {
    label: "Convert Group to Artboard",
    enabled: () => {
      const l = hasLayer() ? activeLayer(doc().info) : null;
      return !!l && l.kind === "group" && l.artboard === null && doc().info.root.includes(l.id);
    },
    run: () => {
      const info = doc().info;
      const l = activeLayer(info);
      if (!l) return;
      const b = l.bounds && l.bounds.w > 0 && l.bounds.h > 0 ? l.bounds : { x: 0, y: 0, w: info.width, h: info.height };
      const x = Math.max(0, b.x);
      const y = Math.max(0, b.y);
      const rect = { x, y, w: Math.max(1, b.x + b.w - x), h: Math.max(1, b.y + b.h - y) };
      return exec({ cmd: "set-artboard", id: l.id, artboard: { rect, background: { r: 1, g: 1, b: 1, a: 1 } } });
    },
  },
  "layer.convert-group": {
    label: "Convert Artboard to Group",
    enabled: () => hasLayer() && activeLayer(doc().info)?.artboard != null,
    run: () => exec({ cmd: "set-artboard", id: layerId(), artboard: null }),
  },
  "layer.front": { label: "Bring to Front", shortcut: "Mod+Shift+]", enabled: hasLayer, run: () => arrange("front") },
  "layer.forward": { label: "Bring Forward", shortcut: "Mod+]", enabled: hasLayer, run: () => arrange("forward") },
  "layer.backward": { label: "Send Backward", shortcut: "Mod+[", enabled: hasLayer, run: () => arrange("backward") },
  "layer.back": { label: "Send to Back", shortcut: "Mod+Shift+[", enabled: hasLayer, run: () => arrange("back") },
  "layer.merge-down": { label: "Merge Down", shortcut: "Mod+E", enabled: hasLayer, run: () => exec({ cmd: "merge-down", id: layerId() }, "Merging…") },
  "layer.merge-visible": { label: "Merge Visible", shortcut: "Mod+Shift+E", enabled: idle, run: () => exec({ cmd: "merge-visible" }, "Merging…") },
  "layer.stamp-visible": { label: "Stamp Visible", shortcut: "Mod+Alt+Shift+E", enabled: idle, run: () => exec({ cmd: "stamp-visible" }, "Merging…") },
  "layer.flatten": { label: "Flatten Image", enabled: idle, run: () => exec({ cmd: "flatten", matte: useTools.getState().background }, "Flattening…") },

  // ---- type
  "type.warp": {
    label: "Warp Text…",
    enabled: () => {
      const s = useTextEdit.getState().session;
      const d = activeDoc();
      if (s && d && s.doc === d.id) return s.path === null;
      const t = activeTextInfo();
      return t !== null && t.path === null;
    },
    run: () => {
      const s = useTextEdit.getState().session;
      const d = activeDoc();
      useUi.getState().openDialog({ kind: "warp-text", layer: s && d && s.doc === d.id ? undefined : (d?.info.activeLayer ?? undefined) });
    },
  },
  "type.to-paragraph": {
    label: "Convert to Paragraph Text",
    enabled: () => {
      const t = activeTextInfo();
      return t !== null && t.path === null && t.boxWidth === null;
    },
    run: () => {
      const t = activeTextInfo();
      if (!t) return;
      const b = t.layout?.bounds;
      const w = Math.max(120, Math.ceil((b?.[2] ?? 240) + 16));
      const h = Math.max(48, Math.ceil((b?.[3] ?? t.style.font_size * t.style.line_height * 2) + 16));
      return exec({ cmd: "edit-text", id: layerId(), box_width: w, box_height: h, label: "Convert to Paragraph Text" });
    },
  },
  "type.to-point": {
    label: "Convert to Point Text",
    enabled: () => {
      const t = activeTextInfo();
      return t !== null && t.path === null && t.boxWidth !== null;
    },
    run: () => exec({ cmd: "edit-text", id: layerId(), box_width: null, box_height: null, label: "Convert to Point Text" }),
  },
  "type.on-path": {
    label: "Put Text on Active Path",
    enabled: () => {
      const d = activeDoc();
      return textLayer() && !!d && activeTarget(d) !== null;
    },
    run: async () => {
      const d = doc();
      const target = activeTarget(d);
      if (!target) return;
      const vp = await loadPath(d, target);
      if (!vp || vp.commands.length < 2) {
        useUi.getState().notify("warning", "The active path has no segments.");
        return;
      }
      await exec({ cmd: "edit-text", id: layerId(), path: { path: vp, offset: 0, flip: false }, box_width: null, box_height: null, warp: null, label: "Type on a Path" });
    },
  },
  "type.release-path": {
    label: "Release Text from Path",
    enabled: () => {
      const t = activeTextInfo();
      return t !== null && t.path !== null;
    },
    run: () => exec({ cmd: "edit-text", id: layerId(), path: null, label: "Release Text from Path" }),
  },
  "type.work-path": {
    label: "Create Work Path",
    enabled: textLayer,
    run: async () => {
      const d = doc();
      const r = await runOn(d.id, { cmd: "text-to-work-path", id: layerId() });
      if (r && typeof r.value === "number") setActivePath(d.id, { doc: r.value });
    },
  },
  "type.to-shape": {
    label: "Convert to Shape",
    enabled: textLayer,
    run: () => exec({ cmd: "text-to-shape", id: layerId() }),
  },
  "type.rasterize": {
    label: "Rasterize Type Layer",
    enabled: textLayer,
    run: () => exec({ cmd: "rasterize", id: layerId() }),
  },
  "type.load-font": {
    label: "Load Font…",
    run: () => {
      const input = document.createElement("input");
      input.type = "file";
      input.accept = ".ttf,.otf,.ttc,font/ttf,font/otf,font/collection";
      input.onchange = () => {
        const f = input.files?.[0];
        if (f) void loadUserFont(f);
      };
      input.click();
    },
  },

  // ---- select
  "select.all": { label: "All", shortcut: "Mod+A", enabled: idle, run: () => exec({ cmd: "select-all" }) },
  "select.deselect": { label: "Deselect", shortcut: "Mod+D", enabled: hasSelection, run: () => exec({ cmd: "deselect" }) },
  "select.reselect": { label: "Reselect", shortcut: "Mod+Shift+D", enabled: () => idle() && doc().info.selection.canReselect, run: () => exec({ cmd: "reselect" }) },
  "select.inverse": { label: "Inverse", shortcut: "Mod+Shift+I", enabled: hasSelection, run: () => exec({ cmd: "invert-selection" }) },
  "select.color-range": { label: "Color Range…", enabled: idle, run: open({ kind: "color-range" }) },
  "select.select-and-mask": { label: "Select and Mask…", shortcut: "Mod+Alt+R", enabled: hasSelection, run: open({ kind: "select-and-mask" }) },
  "select.feather": { label: "Feather…", shortcut: "Shift+F6", enabled: hasSelection, run: open({ kind: "modify-selection", op: "feather" }) },
  "select.expand": { label: "Expand…", enabled: hasSelection, run: open({ kind: "modify-selection", op: "expand" }) },
  "select.contract": { label: "Contract…", enabled: hasSelection, run: open({ kind: "modify-selection", op: "contract" }) },
  "select.border": { label: "Border…", enabled: hasSelection, run: open({ kind: "modify-selection", op: "border" }) },
  "select.smooth": { label: "Smooth…", enabled: hasSelection, run: open({ kind: "modify-selection", op: "smooth" }) },
  "select.load-transparency": { label: "Load Layer Transparency", enabled: hasLayer, run: () => exec({ cmd: "load-selection", id: layerId(), from_mask: false }) },
  "select.save": { label: "Save Selection…", enabled: hasSelection, run: open({ kind: "save-selection" }) },
  "select.load": { label: "Load Selection…", enabled: idle, run: open({ kind: "load-selection" }) },
  "select.quick-mask": {
    label: "Edit in Quick Mask Mode",
    shortcut: "Q",
    enabled: idle,
    checked: () => activeDoc()?.target === "selection",
    run: () => toggleQuickMask(),
  },
  "select.load-mask": { label: "Load Layer Mask", enabled: () => hasLayer() && !!activeLayer(doc().info)?.mask, run: () => exec({ cmd: "load-selection", id: layerId(), from_mask: true }) },

  // ---- filter
  "filter.camera-raw": { label: "Camera Raw Filter…", shortcut: "Mod+Shift+A", enabled: photoLayer, run: open({ kind: "camera-raw" }) },
  "filter.liquify": { label: "Liquify", shortcut: "Mod+Shift+X", enabled: rasterLayer, run: () => useTools.getState().setTool("liquify") },
  "filter.repair": { label: "Repair Selection (Diffusion)", enabled: () => rasterLayer() && hasSelection(), run: () => exec({ cmd: "repair", id: layerId() }, "Repairing…") },
  "filter.displace": { label: "Displace…", enabled: rasterLayer, run: open({ kind: "displace" }) },

  // ---- view
  "view.zoom-in": { label: "Zoom In", shortcut: "Mod+=", alt: ["Mod++", "Mod+Shift+="], enabled: hasDoc, run: () => zoomBy(1) },
  "view.zoom-out": { label: "Zoom Out", shortcut: "Mod+-", enabled: hasDoc, run: () => zoomBy(-1) },
  "view.fit": { label: "Fit on Screen", shortcut: "Mod+0", enabled: hasDoc, run: fit },
  "view.actual": { label: "100%", shortcut: "Mod+1", enabled: hasDoc, run: () => zoomTo(1) },
  "view.200": { label: "200%", enabled: hasDoc, run: () => zoomTo(2) },
  "view.rotate-cw": { label: "Rotate View 15° Clockwise", enabled: hasDoc, run: () => rotateView(15) },
  "view.rotate-ccw": { label: "Rotate View 15° Counter Clockwise", enabled: hasDoc, run: () => rotateView(-15) },
  "view.rotate-reset": { label: "Reset View Rotation", enabled: hasDoc, run: () => rotateView(null) },
  "view.proof-setup": { label: "Proof Setup…", run: open({ kind: "proof-setup" }) },
  "view.proof-colors": { label: "Proof Colors", shortcut: "Mod+Y", enabled: hasDoc, checked: () => !!activeDoc()?.proof.colors, run: () => toggleProof("colors") },
  "view.gamut-warning": { label: "Gamut Warning", shortcut: "Mod+Shift+Y", enabled: hasDoc, checked: () => !!activeDoc()?.proof.gamut, run: () => toggleProof("gamut") },
  "view.rulers": { label: "Rulers", shortcut: "Mod+R", checked: () => useUi.getState().showRulers, run: () => useUi.getState().set({ showRulers: !useUi.getState().showRulers }) },
  "view.guides": { label: "Guides", shortcut: "Mod+;", checked: () => useUi.getState().showGuides, run: () => useUi.getState().set({ showGuides: !useUi.getState().showGuides }) },
  "view.selection-edges": { label: "Selection Edges", shortcut: "Mod+H", checked: () => useUi.getState().showSelection, run: () => useUi.getState().set({ showSelection: !useUi.getState().showSelection }) },
  "view.clear-guides": { label: "Clear Guides", enabled: () => idle() && doc().info.guides.length > 0, run: () => exec({ cmd: "clear-guides" }) },

  // ---- window / help
  "window.layers": { label: "Layers", shortcut: "F7", checked: () => useUi.getState().panels.layers, run: () => useUi.getState().togglePanel("layers") },
  "window.actions": { label: "Actions", shortcut: "Alt+F9", checked: () => useUi.getState().panels.actions, run: () => useUi.getState().togglePanel("actions") },
  "window.brushes": { label: "Brushes", checked: () => useUi.getState().panels.brushes, run: () => useUi.getState().togglePanel("brushes") },
  "window.brush-settings": { label: "Brush Settings", shortcut: "F5", checked: () => useUi.getState().panels["brush-settings"], run: () => useUi.getState().togglePanel("brush-settings") },
  "window.history": { label: "History", checked: () => useUi.getState().panels.history, run: () => useUi.getState().togglePanel("history") },
  "window.properties": { label: "Properties", checked: () => useUi.getState().panels.properties, run: () => useUi.getState().togglePanel("properties") },
  "window.character": { label: "Character", checked: () => useUi.getState().panels.character, run: () => useUi.getState().togglePanel("character") },
  "window.paragraph": { label: "Paragraph", checked: () => useUi.getState().panels.paragraph, run: () => useUi.getState().togglePanel("paragraph") },
  "window.color": { label: "Color", shortcut: "F6", checked: () => useUi.getState().panels.color, run: () => useUi.getState().togglePanel("color") },
  "window.swatches": { label: "Swatches", checked: () => useUi.getState().panels.swatches, run: () => useUi.getState().togglePanel("swatches") },
  "window.gradients": { label: "Gradients", checked: () => useUi.getState().panels.gradients, run: () => useUi.getState().togglePanel("gradients") },
  "window.patterns": { label: "Patterns", checked: () => useUi.getState().panels.patterns, run: () => useUi.getState().togglePanel("patterns") },
  "window.styles": { label: "Styles", checked: () => useUi.getState().panels.styles, run: () => useUi.getState().togglePanel("styles") },
  "window.histogram": { label: "Histogram", checked: () => useUi.getState().panels.histogram, run: () => useUi.getState().togglePanel("histogram") },
  "window.navigator": { label: "Navigator", checked: () => useUi.getState().panels.navigator, run: () => useUi.getState().togglePanel("navigator") },
  "window.channels": { label: "Channels", checked: () => useUi.getState().panels.channels, run: () => useUi.getState().togglePanel("channels") },
  "window.layer-comps": { label: "Layer Comps", checked: () => useUi.getState().panels["layer-comps"], run: () => useUi.getState().togglePanel("layer-comps") },
  "window.paths": { label: "Paths", checked: () => useUi.getState().panels.paths, run: () => useUi.getState().togglePanel("paths") },
  "window.info": { label: "Info", shortcut: "F8", checked: () => useUi.getState().panels.info, run: () => useUi.getState().togglePanel("info") },
  "window.timeline": { label: "Timeline", checked: () => useUi.getState().panels.timeline, run: () => useUi.getState().togglePanel("timeline") },
  "workspace.new": { label: "New Workspace…", run: open({ kind: "new-workspace" }) },
  "workspace.reset": { label: "Reset Active Workspace", run: () => usePresets.getState().resetActiveWorkspace() },
  "help.shortcuts": { label: "Keyboard Shortcuts", shortcut: "Mod+/", run: open({ kind: "shortcuts" }) },
  "help.about": { label: "About RasterVeil", run: open({ kind: "about" }) },
  "help.account": { label: "Account…", run: open({ kind: "account" }) },

  // ---- tools & colors (shortcut-only)
  "color.swap": { label: "Swap Colors", shortcut: "X", run: () => useTools.getState().swapColors() },
  "color.reset": { label: "Default Colors", shortcut: "D", run: () => useTools.getState().resetColors() },
  "brush.smaller": { label: "Decrease Brush Size", shortcut: "[", run: () => resizeBrush(1 / 1.2) },
  "brush.larger": { label: "Increase Brush Size", shortcut: "]", run: () => resizeBrush(1.2) },
} satisfies Record<string, Action>;

export type ActionId = keyof typeof ACTIONS;

/** Image ▸ Auto Tone, Auto Contrast and Auto Color settings (Photoshop's defaults). */
function autoOptions(method: AutoOptions["method"]): AutoOptions {
  return { method, snap_neutral: method === "color", clip_shadows: 0.001, clip_highlights: 0.001 };
}

export function action(id: ActionId): Action {
  return ACTIONS[id];
}

export function isEnabled(id: ActionId): boolean {
  const a: Action = ACTIONS[id];
  try {
    return a.enabled ? a.enabled() : true;
  } catch {
    return false;
  }
}

export function runAction(id: ActionId): void {
  if (!isEnabled(id)) return;
  try {
    const r = (ACTIONS[id] as Action).run();
    if (r instanceof Promise) r.catch((e: unknown) => notifyError(e));
  } catch (e) {
    notifyError(e);
  }
}

function resizeBrush(f: number): void {
  const t = useTools.getState();
  const key = brushKey(t.tool);
  if (t.tool === "quick-selection") t.setOptions("quick", { size: Math.round(Math.min(1000, Math.max(1, t.options.quick.size * f))) });
  else if (t.tool === "liquify") t.setOptions("liquify", { size: Math.round(Math.min(2000, Math.max(5, t.options.liquify.size * f))) });
  else if (key) t.setOptions(key, { size: Math.round(Math.min(2500, Math.max(1, t.options[key].size * f))) });
}

// ------------------------------------------------------------ shortcuts

const isMac = typeof navigator !== "undefined" && /Mac|iPhone|iPad/.test(navigator.platform);

export function shortcutLabel(s: string | undefined): string {
  if (!s) return "";
  return s
    .split("+")
    .map((k) => (k === "Mod" ? (isMac ? "⌘" : "Ctrl") : k === "Alt" ? (isMac ? "⌥" : "Alt") : k === "Shift" ? (isMac ? "⇧" : "Shift") : k))
    .join(isMac ? "" : "+")
    .replace(/\+\+$/, "++");
}

const MODIFIER_KEYS = new Set(["Control", "Shift", "Alt", "Meta", "AltGraph", "CapsLock", "NumLock", "ScrollLock", "Dead"]);

/** Converts a KeyboardEvent to a canonical shortcut string, or null for bare modifier keys. */
export function normalizeKeyEvent(e: KeyboardEvent): string | null {
  if (MODIFIER_KEYS.has(e.key)) return null;
  const parts: string[] = [];
  if (isMac ? e.metaKey : e.ctrlKey) parts.push("Mod");
  if (e.altKey) parts.push("Alt");
  if (e.shiftKey) parts.push("Shift");
  let key = e.key;
  if (key.length === 1) key = key.toUpperCase();
  // Layout-independent digits and punctuation.
  if (/^Digit\d$/.test(e.code)) key = e.code.slice(5);
  if (/^Key[A-Z]$/.test(e.code)) key = e.code.slice(3);
  if (e.code === "BracketLeft") key = "[";
  if (e.code === "BracketRight") key = "]";
  if (e.code === "Minus") key = "-";
  if (e.code === "Equal") key = "=";
  if (e.code === "Semicolon") key = ";";
  if (e.code === "Slash") key = "/";
  parts.push(key === " " ? "Space" : key);
  return canonicalShortcut(parts.join("+"));
}

export function canonicalShortcut(s: string): string {
  const parts = s.split("+");
  const key = parts.pop() ?? "";
  const mods = ["Mod", "Alt", "Shift"].filter((m) => parts.includes(m));
  return [...mods, key.length === 1 ? key.toUpperCase() : key].join("+");
}

/** Active shortcut for an action after applying user overrides. */
export function effectiveShortcut(id: ActionId, overrides: Record<string, string | null> = usePresets.getState().shortcuts): string | undefined {
  if (id in overrides) return overrides[id] ?? undefined;
  return (ACTIONS[id] as Action).shortcut;
}

/** Returns another ActionId currently bound to `combo`, if any. */
export function findShortcutConflict(combo: string, exclude: ActionId, overrides: Record<string, string | null> = usePresets.getState().shortcuts): ActionId | null {
  const want = canonicalShortcut(combo);
  for (const id of Object.keys(ACTIONS) as ActionId[]) {
    if (id === exclude) continue;
    const s = effectiveShortcut(id, overrides);
    if (s && canonicalShortcut(s) === want) return id;
  }
  return null;
}

let cachedOverrides: Record<string, string | null> | null = null;
let table: Map<string, ActionId> | null = null;

function shortcutTable(): Map<string, ActionId> {
  const overrides = usePresets.getState().shortcuts;
  if (table && cachedOverrides === overrides) return table;
  cachedOverrides = overrides;
  table = new Map();
  for (const [id, a] of Object.entries(ACTIONS) as [ActionId, Action][]) {
    if (id in overrides) {
      const custom = overrides[id];
      if (custom) table.set(canonicalShortcut(custom), id);
    } else {
      for (const s of [a.shortcut, ...(a.alt ?? [])]) if (s) table.set(canonicalShortcut(s), id);
    }
  }
  return table;
}

/** Tool shortcuts: repeated presses cycle through the tool group. */
export const TOOL_KEYS: Record<string, string[]> = {
  V: ["move", "artboard"],
  M: ["marquee-rect", "marquee-ellipse"],
  L: ["lasso", "polygon-lasso"],
  W: ["quick-selection", "magic-wand"],
  C: ["crop"],
  I: ["eyedropper"],
  J: ["spot-heal", "heal", "patch", "content-aware-move"],
  B: ["brush", "pencil", "color-replace", "mixer"],
  S: ["clone", "pattern-stamp"],
  Y: ["history-brush"],
  E: ["eraser", "background-eraser", "magic-eraser"],
  G: ["gradient", "bucket"],
  R: ["blur", "sharpen", "smudge"],
  O: ["dodge", "burn", "sponge"],
  P: ["pen"],
  A: ["path-select", "direct-select"],
  T: ["text"],
  U: ["shape-rect", "shape-ellipse", "shape-polygon", "shape-line"],
  H: ["hand"],
  Z: ["zoom"],
};

export function installShortcuts(): () => void {
  const onKey = (e: KeyboardEvent) => {
    const t = e.target as HTMLElement | null;
    // Fields that take typing keep their keys; checkboxes and radios do not.
    const toggle = t instanceof HTMLInputElement && (t.type === "checkbox" || t.type === "radio");
    if (t && !toggle && (t.tagName === "INPUT" || t.tagName === "TEXTAREA" || t.tagName === "SELECT" || t.isContentEditable)) return;
    if (document.querySelector("[data-shortcut-capture]")) return;
    if (document.querySelector("[role=dialog]") && !e.ctrlKey && !e.metaKey) return;
    const combo = normalizeKeyEvent(e);
    if (!combo) return;
    const id = shortcutTable().get(combo);
    if (id) {
      e.preventDefault();
      runAction(id);
      return;
    }
    // Brush opacity: number keys 1–0 = 10–100 %.
    if (!e.ctrlKey && !e.metaKey && !e.altKey && /^Digit\d$/.test(e.code)) {
      const k = brushKey(useTools.getState().tool);
      if (k) {
        const n = Number(e.code.slice(5));
        useTools.getState().setOptions(k, { opacity: n === 0 ? 1 : n / 10 });
        e.preventDefault();
      }
      return;
    }
    if (!e.ctrlKey && !e.metaKey && !e.altKey) {
      const group = TOOL_KEYS[e.key.toUpperCase()];
      if (!group) return;
      e.preventDefault();
      const cur = useTools.getState().tool;
      const i = group.indexOf(cur);
      const next = e.shiftKey && i >= 0 ? group[(i + 1) % group.length] : i >= 0 ? cur : group[0];
      if (next) useTools.getState().setTool(next as Parameters<ReturnType<typeof useTools.getState>["setTool"]>[0]);
    }
  };
  window.addEventListener("keydown", onKey);
  return () => window.removeEventListener("keydown", onKey);
}

