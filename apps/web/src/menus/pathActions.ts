// Commands of the Paths panel and the path menus, on the active path.

import type { CombineMode, FillOptions, FillSourceSpec } from "@rasterveil/wasm-bridge";
import { layerById, useDocs, type DocEntry, type PathTarget } from "../state/docs";
import { runOn } from "../state/actions";
import { activeTarget, loadPath, setActivePath } from "../state/paths";
import { useTools } from "../state/tools";
import { strokeParamsFor, type StrokeToolId } from "../tools/paint";
import { useUi } from "../state/ui";

/** The active path as a command source. */
export function activePathRef(d: DocEntry): PathTarget | null {
  return activeTarget(d);
}

function paintLayer(d: DocEntry): number | null {
  const id = d.info.activeLayer;
  // Alpha channels and Quick Mask need no layer.
  if (typeof d.target === "object" || d.target === "selection") return id ?? 0;
  if (id === null) {
    useUi.getState().notify("info", "Select a layer to paint the path on.");
    return null;
  }
  return id;
}

export async function fillPath(d: DocEntry, fill?: FillSourceSpec, extra?: { options: FillOptions; feather: number; antialias: boolean }): Promise<boolean> {
  const source = activePathRef(d);
  const id = paintLayer(d);
  if (!source || id === null) return false;
  const color = useTools.getState().foreground;
  const r = await runOn(d.id, {
    cmd: "fill-path",
    source,
    id,
    target: d.target,
    fill: fill ?? { type: "color", color },
    ...extra,
  });
  return r !== null;
}

export async function strokePath(d: DocEntry, tool: StrokeToolId = "brush", simulatePressure = false): Promise<boolean> {
  const source = activePathRef(d);
  const id = paintLayer(d);
  if (!source || id === null) return false;
  const vp = await loadPath(d, source);
  const first = vp?.commands[0];
  const start = first && first.op !== "close" ? { x: first.x, y: first.y } : { x: 0, y: 0 };
  const params = strokeParamsFor(tool, d.target, start);
  if (!params) return false;
  const r = await runOn(d.id, { cmd: "stroke-path", source, id, params, simulate_pressure: simulatePressure });
  return r !== null;
}

export async function loadPathSelection(d: DocEntry, mode: CombineMode = "replace", feather = 0, antialias = true): Promise<boolean> {
  const source = activePathRef(d);
  if (!source) return false;
  const r = await runOn(d.id, { cmd: "path-to-selection", source, mode, feather, antialias });
  return r !== null;
}

export async function makeWorkPath(d: DocEntry, tolerance = 2): Promise<boolean> {
  const r = await runOn(d.id, { cmd: "selection-to-path", tolerance });
  if (r && typeof r.value === "number") setActivePath(d.id, { doc: r.value });
  return r !== null;
}

/** Adds a vector mask from the active path to the active layer. */
export async function addVectorMaskFromPath(d: DocEntry): Promise<boolean> {
  const source = activePathRef(d);
  const id = d.info.activeLayer;
  if (!source || id === null) return false;
  const r = await runOn(d.id, { cmd: "add-vector-mask", id, mask: { path: source } });
  if (r) setActivePath(d.id, { "vector-mask": id });
  return r !== null;
}

/** Whether the active layer can take a vector mask. */
export function canAddVectorMask(d: DocEntry | null): boolean {
  if (!d || d.info.session !== "none") return false;
  const l = layerById(d.info, d.info.activeLayer);
  return !!l && !l.background && !l.vectorMask;
}

export async function newPath(d: DocEntry): Promise<void> {
  const r = await runOn(d.id, { cmd: "new-path" });
  if (r && typeof r.value === "number") setActivePath(d.id, { doc: r.value });
}

export async function deleteActivePath(d: DocEntry): Promise<void> {
  const t = activeTarget(d);
  if (!t) return;
  let r;
  if ("doc" in t) r = await runOn(d.id, { cmd: "delete-path", path: t.doc });
  else if ("vector-mask" in t) r = await runOn(d.id, { cmd: "delete-vector-mask", id: t["vector-mask"] });
  else return;
  if (r) setActivePath(d.id, null);
}

export async function duplicateActivePath(d: DocEntry): Promise<void> {
  const t = activeTarget(d);
  if (!t || !("doc" in t)) return;
  const r = await runOn(d.id, { cmd: "duplicate-path", path: t.doc });
  if (r && typeof r.value === "number") setActivePath(d.id, { doc: r.value });
}

/** The document entry as it is now (after earlier awaits). */
export function freshDoc(id: number): DocEntry | null {
  return useDocs.getState().docs[id] ?? null;
}
