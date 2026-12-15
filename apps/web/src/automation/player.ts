// Plays actions on a document.

import type { Adjustment, DocInfo, Filter } from "@rasterveil/wasm-bridge";
import { adjustmentDef, filterDef } from "../menus/catalog";
import { execOn, previewSettled } from "../state/actions";
import { useDocs } from "../state/docs";
import { notifyError, useUi } from "../state/ui";
import { pauseRecording, resumeRecording } from "./recorder";
import { createdBy, historyChanged, ReplayError, resolve, SESSION_INNER, type Action, type CommandStep, type Created, type StopStep } from "./steps";
import { findAction, useActions } from "./store";

let stopRequested = false;
let stopPrompt: ((go: boolean) => void) | null = null;

/** Stops playback after the step that is running. */
export function stopPlayback(): void {
  stopRequested = true;
  answerStop(false);
}

/** Answers the dialog of a Stop step. */
export function answerStop(go: boolean): void {
  const f = stopPrompt;
  stopPrompt = null;
  f?.(go);
}

function info(doc: number): DocInfo {
  const i = useDocs.getState().docs[doc]?.info;
  if (!i) throw new ReplayError("The document was closed.");
  return i;
}

/** A step whose dialog can be shown during playback, and the dialog to open. */
export function modalDialog(step: CommandStep): { kind: "filter"; filter: Filter } | { kind: "adjustment"; adjustment: Adjustment; asLayer: boolean } | null {
  if (step.commands.length !== 1) return null;
  const c = step.commands[0];
  if (c?.cmd === "apply-filter") {
    const f = c.filter as Filter;
    return filterDef(f.type) || f.type === "match-color" ? { kind: "filter", filter: f } : null;
  }
  if (c?.cmd === "apply-adjustment" || c?.cmd === "add-adjustment-layer") {
    const a = c.adjustment as Adjustment;
    return adjustmentDef(a.type) ? { kind: "adjustment", adjustment: a, asLayer: c.cmd === "add-adjustment-layer" } : null;
  }
  return null;
}

/** Resolves once no dialog is open. */
function dialogClosed(): Promise<void> {
  return new Promise((done) => {
    const unsub = useUi.subscribe((s) => {
      if (s.dialog === null) {
        unsub();
        done();
      }
    });
    if (useUi.getState().dialog === null) {
      unsub();
      done();
    }
  });
}

/**
 * Shows the step's dialog with its recorded settings. The dialog applies
 * them (to the active layer, like any filter or adjustment); cancelling it
 * stops the action.
 */
async function playModal(doc: number, m: NonNullable<ReturnType<typeof modalDialog>>): Promise<boolean> {
  const before = info(doc);
  useDocs.getState().setActive(doc);
  useUi.getState().openDialog(m.kind === "filter" ? { kind: "filter", filter: m.filter.type, initial: m.filter } : { kind: "adjustment", adjustment: m.adjustment.type, asLayer: m.asLayer, initial: m.adjustment });
  await dialogClosed();
  const r = await previewSettled(doc);
  const after = useDocs.getState().docs[doc]?.info;
  return r === "commit" && !!after && historyChanged(before, after);
}

async function playStop(step: StopStep): Promise<boolean> {
  return new Promise((go) => {
    stopPrompt = go;
    useUi.getState().openDialog({ kind: "action-stop", message: step.message, allowContinue: step.allowContinue });
  });
}

async function runCommands(doc: number, step: CommandStep, created: Created): Promise<void> {
  for (const rec of step.commands) {
    const cmd = resolve(rec, info(doc), created, (name) => {
      const d = Object.values(useDocs.getState().docs).find((x) => x.id !== doc && x.info.name === name);
      return d ? { id: d.id, info: d.info } : null;
    });
    await execOn(doc, cmd, { quiet: SESSION_INNER.has(cmd.cmd), busy: `Playing “${step.label}”…` });
  }
}

/**
 * Plays an action's steps (from `from`, or the first) on `doc`. Returns
 * whether it ran to the end. Errors stop playback and are reported unless
 * `throwErrors` is set (batch processing).
 */
export async function playAction(setId: string, actionId: string, opts: { doc?: number; from?: string | null; throwErrors?: boolean } = {}): Promise<boolean> {
  const action: Action | null = findAction(setId, actionId);
  const doc = opts.doc ?? useDocs.getState().active;
  const store = useActions.getState();
  if (!action) return false;
  if (doc === null || !useDocs.getState().docs[doc]) {
    if (opts.throwErrors) throw new Error("No document is open.");
    notifyError(new Error("Open a document to play an action."));
    return false;
  }
  if (store.playing) return false;
  const start = Math.max(0, opts.from ? action.steps.findIndex((s) => s.id === opts.from) : 0);
  const created: Created = new Map();
  stopRequested = false;
  pauseRecording();
  let index = start;
  try {
    for (; index < action.steps.length; index++) {
      const step = action.steps[index];
      if (!step) break;
      if (stopRequested) return false;
      store.setPlaying({ set: setId, action: actionId, step: step.id });
      if (!step.enabled) continue;
      if (step.kind === "stop") {
        if (!(await playStop(step))) return false;
        continue;
      }
      if (info(doc).session !== "none") throw new ReplayError("Finish the current tool or dialog first.");
      const before = info(doc);
      const modal = step.dialog ? modalDialog(step) : null;
      if (modal) {
        if (!(await playModal(doc, modal))) return false;
      } else {
        await runCommands(doc, step, created);
      }
      created.set(step.id, createdBy(before, info(doc)));
    }
    return true;
  } catch (e) {
    const step = action.steps[index];
    const msg = e instanceof Error ? e.message : String(e);
    const err = new Error(`“${action.name}” stopped at step ${index + 1}${step ? ` (${step.label})` : ""}: ${msg}`);
    if (opts.throwErrors) throw err;
    notifyError(err);
    return false;
  } finally {
    useActions.getState().setPlaying(null);
    resumeRecording();
    stopRequested = false;
    if (stopPrompt) answerStop(false);
  }
}
