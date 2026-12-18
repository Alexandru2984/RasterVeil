// Actions: recorded engine commands that replay against any document.
//
// Commands name layers and alpha channels by id, which only mean something
// in the document they were recorded in. Recording replaces each id with a
// reference that replay resolves against the target document, as Photoshop
// does: the active layer (or the selected layers), a layer or channel made by
// an earlier step of the same action, or else a layer or channel by name.

import type { Command, DocInfo } from "@rasterveil/wasm-bridge";

export type LayerRef = { $layer: "active" } | { $layer: "selected" } | { $layer: "created"; step: string; index: number } | { $layer: "name"; name: string };
export type ChannelRef = { $channel: "created"; step: string; index: number } | { $channel: "name"; name: string };
/** A path of the Paths panel: made by an earlier step, the work path, or by name. */
export type PathIdRef = { $path: "created"; step: string; index: number } | { $path: "work" } | { $path: "name"; name: string };
/** A layer comp: made by an earlier step, or by name. */
export type CompRef = { $comp: "created"; step: string; index: number } | { $comp: "name"; name: string };
/** Another open document, by name (Apply Image and Calculations sources). */
export type DocRef = { $doc: string };

/** A command whose layer and channel ids are replaced by references. */
export type RecordedCommand = Record<string, unknown> & { cmd: string };

export interface CommandStep {
  kind: "command";
  id: string;
  label: string;
  enabled: boolean;
  /** Show the step's dialog during playback (filters and adjustments). */
  dialog: boolean;
  /** One command, or a tool session (begin, points, end). */
  commands: RecordedCommand[];
}

export interface StopStep {
  kind: "stop";
  id: string;
  label: string;
  enabled: boolean;
  message: string;
  /** Offer Continue next to Stop. */
  allowContinue: boolean;
}

export type Step = CommandStep | StopStep;

export interface Action {
  id: string;
  name: string;
  steps: Step[];
}

export interface ActionSet {
  id: string;
  name: string;
  actions: Action[];
}

/** Layers, channels and paths each step created, by step id (replay and recording). */
export type Created = Map<string, { layers: number[]; channels: number[]; paths?: number[]; comps?: number[] }>;

/** Where recording found each id: the step that created it. */
export interface RecordContext {
  layers: Map<number, { step: string; index: number }>;
  channels: Map<number, { step: string; index: number }>;
  paths?: Map<number, { step: string; index: number }>;
  comps?: Map<number, { step: string; index: number }>;
  /** Other open documents, for sources that name one. */
  docs?: (id: number) => { name: string; info: DocInfo } | null;
}

/** Looks up an open document by name at replay. */
export type FindDoc = (name: string) => { id: number; info: DocInfo } | null;

/** Keys of Apply Image and Calculations commands that hold an image source. */
const SOURCE_KEYS = ["source", "source1", "source2", "mask"] as const;
const SOURCE_COMMANDS = new Set(["apply-image", "calculations"]);

function generalizeSource(src: unknown, before: DocInfo, ctx: RecordContext): unknown {
  if (!isObj(src)) return src;
  const out = { ...src };
  const alpha = isObj(out.channel) && "alpha" in out.channel ? out.channel.alpha : undefined;
  if (typeof out.doc !== "number") {
    if ("layer" in out) out.layer = layerRef(out.layer, before, ctx);
    if (alpha !== undefined) out.channel = { alpha: channelRef(alpha, before, ctx) };
    return out;
  }
  const other = ctx.docs?.(out.doc);
  if (!other) return out;
  out.doc = { $doc: other.name } satisfies DocRef;
  if (typeof out.layer === "number") out.layer = { $layer: "name", name: layerName(other.info, out.layer) } satisfies LayerRef;
  const ch = other.info.channels.find((c) => c.id === alpha);
  if (ch) out.channel = { alpha: { $channel: "name", name: ch.name } satisfies ChannelRef };
  return out;
}

function resolveSource(src: unknown, info: DocInfo, created: Created, findDoc: FindDoc | undefined): unknown {
  if (!isObj(src)) return src;
  const out = { ...src };
  const alpha = isObj(out.channel) && "alpha" in out.channel ? out.channel.alpha : undefined;
  if (!isObj(out.doc)) {
    if ("layer" in out) out.layer = resolveLayer(out.layer, info, created);
    if (alpha !== undefined) out.channel = { alpha: resolveChannel(alpha, info, created) };
    return out;
  }
  const name = String((out.doc as DocRef).$doc);
  const other = findDoc?.(name);
  if (!other) throw new ReplayError(`There is no open document named “${name}” to use as a source.`);
  out.doc = other.id;
  if (out.layer !== undefined) out.layer = resolveLayer(out.layer, other.info, new Map());
  if (alpha !== undefined) out.channel = { alpha: resolveChannel(alpha, other.info, new Map()) };
  return out;
}

export function newId(): string {
  return crypto.randomUUID();
}

// Top-level command fields that hold layer ids. Every command uses these
// names for layers only.
const LAYER_KEYS = ["id", "layer", "above", "parent", "map"] as const;
const LAYER_LIST_KEYS = ["ids"] as const;

/** Commands whose `path` field holds a path id. */
const PATH_ID_COMMANDS = new Set(["set-path", "rename-path", "delete-path", "duplicate-path", "move-path"]);
/** Commands whose `source` is a path (of the Paths panel, a vector mask or a shape). */
const PATH_SOURCE_COMMANDS = new Set(["path-to-selection", "fill-path", "stroke-path"]);

/** Commands that never become steps. */
const NOT_RECORDED = new Set(["undo", "redo", "jump-history", "clear-history", "mark-saved"]);
/** Commands recorded even though they add no history state. */
const LAYER_SELECTION = new Set(["set-active-layer", "set-selected-layers"]);

/** Begin and end commands of tool sessions, which record as one step. */
export const SESSIONS: Record<string, { inner: string[]; end: string; cancel: string; label: string }> = {
  "stroke-begin": { inner: ["stroke-add"], end: "stroke-end", cancel: "stroke-cancel", label: "Brush Stroke" },
  "quick-select-begin": { inner: ["quick-select-add"], end: "quick-select-end", cancel: "quick-select-cancel", label: "Quick Selection" },
  "liquify-begin": { inner: ["liquify-dab", "liquify-end-stroke", "liquify-reset"], end: "liquify-commit", cancel: "liquify-cancel", label: "Liquify" },
};

/** Commands inside a tool session (points, dabs), which run quietly. */
export const SESSION_INNER = new Set(Object.values(SESSIONS).flatMap((s) => s.inner));

export function isRecordable(cmd: Command): boolean {
  if (NOT_RECORDED.has(cmd.cmd) || cmd.cmd.startsWith("preview-")) return false;
  // Expanding a group in the Layers panel is view state.
  if (cmd.cmd === "set-layer-props" && Object.keys(cmd.props).every((k) => k === "expanded")) return false;
  return true;
}

/** Whether `after` has a history state that `before` did not. */
export function historyChanged(before: DocInfo, after: DocInfo): boolean {
  const a = before.history;
  const b = after.history;
  return a.cursor !== b.cursor || a.labels.length !== b.labels.length || a.labels.join("\u0000") !== b.labels.join("\u0000");
}

/** The selected layers as commands use them: the selection when it includes the active layer, otherwise the active layer. */
export function targetLayers(info: DocInfo): number[] {
  const a = info.activeLayer;
  if (a === null) return [];
  return info.selectedLayers.includes(a) ? [...info.selectedLayers] : [a];
}

function layerName(info: DocInfo, id: number): string {
  return info.layers.find((l) => l.id === id)?.name ?? `#${id}`;
}

/** Label of a recorded step: the new history state, or a description. */
export function stepLabel(cmd: Command, before: DocInfo, after: DocInfo | null): string {
  if (cmd.cmd === "set-active-layer") return cmd.id === null ? "Select No Layers" : `Select Layer “${layerName(before, cmd.id)}”`;
  if (cmd.cmd === "set-selected-layers") return cmd.ids.length === 1 ? `Select Layer “${layerName(before, cmd.ids[0] ?? -1)}”` : `Select ${cmd.ids.length} Layers`;
  const h = after?.history;
  return (h && h.cursor > 0 ? h.labels[h.cursor - 1] : undefined) ?? cmd.cmd.replace(/-/g, " ").replace(/^\w/, (c) => c.toUpperCase());
}

/** Whether a command run outside a session should become a step. */
export function shouldRecord(cmd: Command, before: DocInfo, after: DocInfo | null): boolean {
  if (!isRecordable(cmd)) return false;
  if (LAYER_SELECTION.has(cmd.cmd)) return true;
  return after !== null && historyChanged(before, after);
}

function layerRef(id: unknown, before: DocInfo, ctx: RecordContext): unknown {
  if (typeof id !== "number" || !before.layers.some((l) => l.id === id)) return id;
  if (id === before.activeLayer) return { $layer: "active" } satisfies LayerRef;
  const c = ctx.layers.get(id);
  if (c) return { $layer: "created", step: c.step, index: c.index } satisfies LayerRef;
  return { $layer: "name", name: layerName(before, id) } satisfies LayerRef;
}

function channelRef(id: unknown, before: DocInfo, ctx: RecordContext): unknown {
  if (typeof id !== "number") return id;
  const ch = before.channels.find((c) => c.id === id);
  if (!ch) return id;
  const c = ctx.channels.get(id);
  if (c) return { $channel: "created", step: c.step, index: c.index } satisfies ChannelRef;
  return { $channel: "name", name: ch.name } satisfies ChannelRef;
}

function pathRef(id: unknown, before: DocInfo, ctx: RecordContext): unknown {
  if (typeof id !== "number") return id;
  const p = (before.paths ?? []).find((x) => x.id === id);
  if (!p) return id;
  const c = ctx.paths?.get(id);
  if (c) return { $path: "created", step: c.step, index: c.index } satisfies PathIdRef;
  if (p.work) return { $path: "work" } satisfies PathIdRef;
  return { $path: "name", name: p.name } satisfies PathIdRef;
}

function resolvePath(v: unknown, info: DocInfo, created: Created): unknown {
  if (!isObj(v) || !("$path" in v)) return v;
  const r = v as PathIdRef;
  const paths = info.paths ?? [];
  if (r.$path === "created") {
    const id = created.get(r.step)?.paths?.[r.index];
    if (id === undefined || !paths.some((p) => p.id === id)) throw new ReplayError("The path made by an earlier step of this action is missing.");
    return id;
  }
  if (r.$path === "work") {
    const p = paths.find((x) => x.work);
    if (!p) throw new ReplayError("There is no work path.");
    return p.id;
  }
  if (r.$path === "name") {
    const p = paths.find((x) => x.name === r.name);
    if (!p) throw new ReplayError(`There is no path named “${r.name}”.`);
    return p.id;
  }
  throw new ReplayError("Unknown path reference.");
}

/** A path source: paths by reference, vector masks and shapes by layer. */
function mapPathSource(src: unknown, path: (v: unknown) => unknown, layer: (v: unknown) => unknown): unknown {
  if (!isObj(src)) return src;
  if ("doc" in src) return { doc: path(src.doc) };
  if ("vector-mask" in src) return { "vector-mask": layer(src["vector-mask"]) };
  if ("shape" in src) return { shape: layer(src.shape) };
  return src;
}

function compRef(id: unknown, before: DocInfo, ctx: RecordContext): unknown {
  if (typeof id !== "number") return id;
  const c = (before.layerComps ?? []).find((x) => x.id === id);
  if (!c) return id;
  const made = ctx.comps?.get(id);
  if (made) return { $comp: "created", step: made.step, index: made.index } satisfies CompRef;
  return { $comp: "name", name: c.name } satisfies CompRef;
}

function resolveComp(v: unknown, info: DocInfo, created: Created): unknown {
  if (!isObj(v) || !("$comp" in v)) return v;
  const r = v as CompRef;
  const comps = info.layerComps ?? [];
  if (r.$comp === "created") {
    const id = created.get(r.step)?.comps?.[r.index];
    if (id === undefined || !comps.some((c) => c.id === id)) throw new ReplayError("The layer comp made by an earlier step of this action is missing.");
    return id;
  }
  if (r.$comp === "name") {
    const c = comps.find((x) => x.name === r.name);
    if (!c) throw new ReplayError(`There is no layer comp named “${r.name}”.`);
    return c.id;
  }
  throw new ReplayError("Unknown layer comp reference.");
}

function mapPaths(out: Record<string, unknown>, path: (v: unknown) => unknown, layer: (v: unknown) => unknown): void {
  const cmd = String(out.cmd);
  if (PATH_ID_COMMANDS.has(cmd) && "path" in out) out.path = path(out.path);
  if (PATH_SOURCE_COMMANDS.has(cmd) && "source" in out) out.source = mapPathSource(out.source, path, layer);
  if (cmd === "add-vector-mask" && isObj(out.mask) && "path" in out.mask) out.mask = { path: mapPathSource(out.mask.path, path, layer) };
}

/** Replaces the layer and channel ids of `cmd` with references valid in any document. */
export function generalize(cmd: Command, before: DocInfo, ctx: RecordContext): RecordedCommand {
  const out: RecordedCommand = { ...(structuredClone(cmd) as RecordedCommand) };
  for (const k of LAYER_KEYS) if (k in out) out[k] = layerRef(out[k], before, ctx);
  for (const k of LAYER_LIST_KEYS) {
    const ids = out[k];
    if (!Array.isArray(ids)) continue;
    const sel = targetLayers(before);
    const same = ids.length > 0 && ids.length === sel.length && ids.every((i) => sel.includes(i as number));
    out[k] = same ? [{ $layer: "selected" }] : ids.map((i) => layerRef(i, before, ctx));
  }
  if ("channel" in out) out.channel = channelRef(out.channel, before, ctx);
  if (out.cmd === "content-aware-scale" && typeof out.protect_channel === "number") out.protect_channel = channelRef(out.protect_channel, before, ctx);
  if (SOURCE_COMMANDS.has(out.cmd)) for (const k of SOURCE_KEYS) if (out[k]) out[k] = generalizeSource(out[k], before, ctx);
  const t = out.target;
  if (t && typeof t === "object" && "channel" in t) out.target = { channel: channelRef((t as { channel: unknown }).channel, before, ctx) };
  // Lens Blur can read depth from an alpha channel.
  const f = out.filter;
  if (isObj(f) && f.type === "lens-blur" && f.depth_source === "channel") out.filter = { ...f, depth_channel: channelRef(f.depth_channel, before, ctx) };
  mapPaths(
    out,
    (v) => pathRef(v, before, ctx),
    (v) => layerRef(v, before, ctx),
  );
  if ("comp" in out) out.comp = compRef(out.comp, before, ctx);
  // History state ids belong to one document: a replayed History Brush paints from the oldest state.
  const params = out.params;
  if ((out.cmd === "stroke-begin" || out.cmd === "stroke-path") && isObj(params) && isObj(params.kind) && params.kind.type === "history-brush") out.params = { ...params, kind: { ...params.kind, state: null } };
  return out;
}

/** A step's dependence on earlier steps, for error messages. */
export class ReplayError extends Error {}

function isObj(v: unknown): v is Record<string, unknown> {
  return typeof v === "object" && v !== null && !Array.isArray(v);
}

function resolveLayer(v: unknown, info: DocInfo, created: Created): unknown {
  if (!isObj(v) || !("$layer" in v)) return v;
  const r = v as LayerRef;
  switch (r.$layer) {
    case "active":
    case "selected":
      if (info.activeLayer === null) throw new ReplayError("There is no active layer.");
      return info.activeLayer;
    case "created": {
      const id = created.get(r.step)?.layers[r.index];
      if (id === undefined || !info.layers.some((l) => l.id === id)) throw new ReplayError("The layer made by an earlier step of this action is missing (was that step turned off?).");
      return id;
    }
    case "name": {
      const l = info.layers.find((x) => x.name === r.name);
      if (!l) throw new ReplayError(`There is no layer named “${r.name}”.`);
      return l.id;
    }
    default:
      throw new ReplayError("Unknown layer reference.");
  }
}

function resolveChannel(v: unknown, info: DocInfo, created: Created): unknown {
  if (!isObj(v) || !("$channel" in v)) return v;
  const r = v as ChannelRef;
  if (r.$channel === "created") {
    const id = created.get(r.step)?.channels[r.index];
    if (id === undefined || !info.channels.some((c) => c.id === id)) throw new ReplayError("The channel made by an earlier step of this action is missing.");
    return id;
  }
  if (r.$channel === "name") {
    const c = info.channels.find((x) => x.name === r.name);
    if (!c) throw new ReplayError(`There is no channel named “${r.name}”.`);
    return c.id;
  }
  throw new ReplayError("Unknown channel reference.");
}

/** Turns a recorded command back into a command for the document `info`. */
export function resolve(rec: RecordedCommand, info: DocInfo, created: Created, findDoc?: FindDoc): Command {
  const out: Record<string, unknown> = { ...structuredClone(rec) };
  for (const k of LAYER_KEYS) if (k in out) out[k] = resolveLayer(out[k], info, created);
  for (const k of LAYER_LIST_KEYS) {
    const ids = out[k];
    if (!Array.isArray(ids)) continue;
    out[k] = ids.flatMap((i) => (isObj(i) && i.$layer === "selected" ? targetLayers(info) : [resolveLayer(i, info, created)]));
  }
  if ("channel" in out) out.channel = resolveChannel(out.channel, info, created);
  if (out.cmd === "content-aware-scale" && out.protect_channel != null) out.protect_channel = resolveChannel(out.protect_channel, info, created);
  if (SOURCE_COMMANDS.has(String(out.cmd))) for (const k of SOURCE_KEYS) if (out[k]) out[k] = resolveSource(out[k], info, created, findDoc);
  const t = out.target;
  if (isObj(t) && "channel" in t) out.target = { channel: resolveChannel(t.channel, info, created) };
  const f = out.filter;
  if (isObj(f) && f.type === "lens-blur" && f.depth_source === "channel") out.filter = { ...f, depth_channel: resolveChannel(f.depth_channel, info, created) };
  mapPaths(
    out,
    (v) => resolvePath(v, info, created),
    (v) => resolveLayer(v, info, created),
  );
  if ("comp" in out) out.comp = resolveComp(out.comp, info, created);
  return out as unknown as Command;
}

/** Layers, channels and paths present in `after` but not in `before`, in panel order. */
export function createdBy(before: DocInfo, after: DocInfo): { layers: number[]; channels: number[]; paths: number[]; comps: number[] } {
  const layers = new Set(before.layers.map((l) => l.id));
  const channels = new Set(before.channels.map((c) => c.id));
  const paths = new Set((before.paths ?? []).map((p) => p.id));
  const comps = new Set((before.layerComps ?? []).map((c) => c.id));
  return {
    layers: after.layers.filter((l) => !layers.has(l.id)).map((l) => l.id),
    channels: after.channels.filter((c) => !channels.has(c.id)).map((c) => c.id),
    paths: (after.paths ?? []).filter((p) => !paths.has(p.id)).map((p) => p.id),
    comps: (after.layerComps ?? []).filter((c) => !comps.has(c.id)).map((c) => c.id),
  };
}

// ------------------------------------------------------------------ files

export const ACTIONS_FORMAT = "rasterveil-actions";
const MAX_FILE_BYTES = 8 * 1024 * 1024;

export function serializeSet(set: ActionSet): string {
  return JSON.stringify({ format: ACTIONS_FORMAT, version: 1, set }, null, 1);
}

function str(v: unknown, what: string, max = 500): string {
  if (typeof v !== "string" || v.length > max) throw new Error(`Invalid ${what}.`);
  return v;
}

function parseStep(v: unknown): Step {
  if (!isObj(v)) throw new Error("Invalid step.");
  const base = { id: newId(), label: str(v.label, "step label"), enabled: v.enabled !== false };
  if (v.kind === "stop") return { ...base, kind: "stop", message: str(v.message ?? "", "stop message", 2000), allowContinue: v.allowContinue === true };
  if (v.kind !== "command" || !Array.isArray(v.commands) || v.commands.length === 0) throw new Error("Invalid step.");
  const commands = v.commands.map((c) => {
    if (!isObj(c) || typeof c.cmd !== "string") throw new Error("Invalid command in a step.");
    return c as RecordedCommand;
  });
  return { ...base, kind: "command", dialog: v.dialog === true, commands };
}

/**
 * Reads an action set file. Commands are checked by the engine when they
 * run; this checks the structure and gives every set, action and step a new
 * id (references between steps are remapped).
 */
export function parseSetFile(text: string): ActionSet {
  if (text.length > MAX_FILE_BYTES) throw new Error("The actions file is too large.");
  let data: unknown;
  try {
    data = JSON.parse(text);
  } catch {
    throw new Error("This is not an actions file.");
  }
  if (!isObj(data) || data.format !== ACTIONS_FORMAT || data.version !== 1 || !isObj(data.set)) throw new Error("This is not a RasterVeil actions file (Photoshop .atn files cannot be read).");
  const set = data.set;
  if (!Array.isArray(set.actions)) throw new Error("Invalid action set.");
  const actions = set.actions.map((a): Action => {
    if (!isObj(a) || !Array.isArray(a.steps)) throw new Error("Invalid action.");
    const ids = new Map<string, string>();
    const steps = a.steps.map((s) => {
      const step = parseStep(s);
      if (isObj(s) && typeof s.id === "string") ids.set(s.id, step.id);
      return step;
    });
    // Point "created by step" references at the new step ids.
    for (const s of steps) {
      if (s.kind !== "command") continue;
      s.commands = s.commands.map((c) => remapSteps(c, ids) as RecordedCommand);
    }
    return { id: newId(), name: str(a.name, "action name"), steps };
  });
  return { id: newId(), name: str(set.name, "set name"), actions };
}

function remapSteps(v: unknown, ids: Map<string, string>): unknown {
  if (Array.isArray(v)) return v.map((x) => remapSteps(x, ids));
  if (!isObj(v)) return v;
  const out: Record<string, unknown> = {};
  for (const [k, x] of Object.entries(v)) out[k] = remapSteps(x, ids);
  if ((out.$layer === "created" || out.$channel === "created") && typeof out.step === "string") out.step = ids.get(out.step) ?? out.step;
  return out;
}

/** A copy of an action with new step ids (references remapped). */
export function copyAction(a: Action, name = a.name): Action {
  const ids = new Map<string, string>();
  const steps = a.steps.map((s) => {
    const id = newId();
    ids.set(s.id, id);
    return { ...structuredClone(s), id };
  });
  for (const s of steps) if (s.kind === "command") s.commands = s.commands.map((c) => remapSteps(c, ids) as RecordedCommand);
  return { id: newId(), name, steps };
}
