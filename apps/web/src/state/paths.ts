// The active path (Paths panel, vector masks, shape layers): its label,
// its subpaths read from the engine (cached by revision), and edits sent
// back as commands.

import type { LayerId, PathOp, VectorPath } from "@rasterveil/wasm-bridge";
import { engine } from "../engine/client";
import { type Subpath, toSubpaths, toVectorPath } from "../lib/pathModel";
import { runOn } from "./actions";
import { layerById, useDocs, type DocEntry, type PathTarget } from "./docs";

export function targetKey(t: PathTarget): string {
  if ("doc" in t) return `path:${t.doc}`;
  if ("shape" in t) return `shape:${t.shape}`;
  return `vmask:${t["vector-mask"]}`;
}

export function sameTarget(a: PathTarget | null, b: PathTarget | null): boolean {
  return a !== null && b !== null && targetKey(a) === targetKey(b);
}

/** The target's revision, or null when it no longer exists. */
export function targetRevision(d: DocEntry, t: PathTarget): number | null {
  if ("doc" in t) return d.info.paths.some((p) => p.id === t.doc) ? d.info.pathsRevision : null;
  const id = "shape" in t ? t.shape : t["vector-mask"];
  const l = layerById(d.info, id);
  if (!l) return null;
  if ("shape" in t) return l.kind === "shape" ? l.revision : null;
  return l.vectorMask ? l.revision : null;
}

export function targetLabel(d: DocEntry, t: PathTarget): string {
  if ("doc" in t) return d.info.paths.find((p) => p.id === t.doc)?.name ?? "Path";
  const id = "shape" in t ? t.shape : t["vector-mask"];
  const name = layerById(d.info, id)?.name ?? "Layer";
  return "shape" in t ? `${name} Shape Path` : `${name} Vector Mask`;
}

/** The document's active path if it still exists. */
export function activeTarget(d: DocEntry): PathTarget | null {
  const t = d.activePath;
  return t && targetRevision(d, t) !== null ? t : null;
}

export function setActivePath(doc: number, t: PathTarget | null): void {
  useDocs.getState().patch(doc, { activePath: t });
}

const cache = new Map<string, { revision: number; path: VectorPath }>();
const pending = new Map<string, Promise<VectorPath | null>>();

function cacheKey(doc: number, t: PathTarget): string {
  return `${doc}/${targetKey(t)}`;
}

/** A shape layer's path; even-odd shapes combine their subpaths with Exclude. */
function shapePath(d: DocEntry, id: LayerId): VectorPath | null {
  const shape = layerById(d.info, id)?.shape;
  if (!shape) return null;
  const n = shape.path.filter((c) => c.op === "move-to").length;
  return { commands: shape.path, ops: Array<PathOp>(n).fill(shape.fillRule === "even-odd" ? "exclude" : "combine") };
}

/** Subpaths already read for the target's current revision. */
export function cachedPath(d: DocEntry, t: PathTarget): VectorPath | null {
  if ("shape" in t) return shapePath(d, t.shape);
  const rev = targetRevision(d, t);
  const hit = cache.get(cacheKey(d.id, t));
  return rev !== null && hit && hit.revision === rev ? hit.path : null;
}

/** Reads the target's subpaths (shape paths come with the layer info). */
export function loadPath(d: DocEntry, t: PathTarget): Promise<VectorPath | null> {
  const rev = targetRevision(d, t);
  if (rev === null) return Promise.resolve(null);
  if ("shape" in t) return Promise.resolve(shapePath(d, t.shape));
  const key = cacheKey(d.id, t);
  const hit = cache.get(key);
  if (hit && hit.revision === rev) return Promise.resolve(hit.path);
  const wait = pending.get(`${key}@${rev}`);
  if (wait) return wait;
  const p = engine()
    .call("path-data", { doc: d.id, source: t })
    .then((path) => {
      cache.set(key, { revision: rev, path });
      return path;
    })
    .catch(() => null)
    .finally(() => pending.delete(`${key}@${rev}`));
  pending.set(`${key}@${rev}`, p);
  return p;
}

/** Stores edited subpaths in the target; returns whether it worked. */
export async function commitPath(d: DocEntry, t: PathTarget, subs: Subpath[]): Promise<boolean> {
  const path = toVectorPath(subs);
  let r;
  if ("doc" in t) r = await runOn(d.id, { cmd: "set-path", path: t.doc, data: path });
  else if ("shape" in t) r = await runOn(d.id, { cmd: "edit-shape", id: t.shape, path: path.commands });
  else r = await runOn(d.id, { cmd: "set-vector-mask", id: t["vector-mask"], path });
  return r !== null;
}

/** Adds subpaths drawn by the pen to the active path, or to a new work
 *  path when none is active; the result becomes the active path. */
export async function addSubpaths(d: DocEntry, subs: Subpath[]): Promise<void> {
  const t = activeTarget(d);
  if (!t) {
    const r = await runOn(d.id, { cmd: "set-path", path: null, data: toVectorPath(subs) });
    if (r && typeof r.value === "number") setActivePath(d.id, { doc: r.value });
    return;
  }
  const current = await loadPath(d, t);
  const existing = current ? toSubpaths(current) : [];
  await commitPath(d, t, [...existing, ...subs]);
}
