// Records the commands the user runs into the action being recorded.

import type { Command, DocInfo } from "@rasterveil/wasm-bridge";
import { useDocs } from "../state/docs";
import { createdBy, generalize, isRecordable, newId, SESSION_INNER, SESSIONS, shouldRecord, stepLabel, type CommandStep, type RecordContext } from "./steps";
import { useActions } from "./store";

const SESSION_END = new Map(Object.entries(SESSIONS).map(([begin, s]) => [s.end, begin] as const));
const SESSION_CANCEL = new Map(Object.entries(SESSIONS).map(([begin, s]) => [s.cancel, begin] as const));

/** Per document: ids made by recorded steps, an open preview, an open tool session. */
const contexts = new Map<number, RecordContext>();
const previews = new Map<number, { before: DocInfo; command: Command | null }>();
const sessions = new Map<number, { begin: string; before: DocInfo; commands: Command[] }>();
let paused = 0;

export function startRecording(set: string, action: string, after: string | null): void {
  contexts.clear();
  previews.clear();
  sessions.clear();
  useActions.getState().setRecording({ set, action, after });
}

export function stopRecording(): void {
  useActions.getState().setRecording(null);
  contexts.clear();
  previews.clear();
  sessions.clear();
}

/** Playback runs commands that must not be recorded again. */
export function pauseRecording(): void {
  paused++;
}

export function resumeRecording(): void {
  paused = Math.max(0, paused - 1);
}

function context(doc: number): RecordContext {
  let c = contexts.get(doc);
  if (!c) {
    c = {
      layers: new Map(),
      channels: new Map(),
      paths: new Map(),
      comps: new Map(),
      docs: (id) => {
        const d = useDocs.getState().docs[id];
        return d ? { name: d.info.name, info: d.info } : null;
      },
    };
    contexts.set(doc, c);
  }
  return c;
}

function addStep(doc: number, commands: Command[], label: string, before: DocInfo, after: DocInfo | null): void {
  const rec = useActions.getState().recording;
  if (!rec) return;
  const ctx = context(doc);
  const id = newId();
  const step: CommandStep = { kind: "command", id, label, enabled: true, dialog: false, commands: commands.map((c) => generalize(c, before, ctx)) };
  if (after) {
    const made = createdBy(before, after);
    made.layers.forEach((l, index) => ctx.layers.set(l, { step: id, index }));
    made.channels.forEach((c, index) => ctx.channels.set(c, { step: id, index }));
    made.paths.forEach((p, index) => ctx.paths?.set(p, { step: id, index }));
    made.comps.forEach((c, index) => ctx.comps?.set(c, { step: id, index }));
  }
  const store = useActions.getState();
  store.insertStep(rec.set, rec.action, step, rec.after);
  store.setRecording({ ...rec, after: id });
  store.select({ set: rec.set, action: rec.action, step: id });
}

/**
 * Called before a command runs on `doc`. Returns a function to call with the
 * document info after the command (null when it failed), or null when the
 * command is not recorded.
 */
export function recordCommand(doc: number, cmd: Command): ((after: DocInfo | null) => void) | null {
  const state = useActions.getState();
  if (!state.recording || paused > 0) return null;
  const before = useDocs.getState().docs[doc]?.info;
  if (!before) return null;
  switch (cmd.cmd) {
    case "preview-begin":
      return (after) => {
        if (after) previews.set(doc, { before, command: null });
      };
    case "preview-set": {
      const p = previews.get(doc);
      if (p) p.command = cmd.command ?? null;
      return null;
    }
    case "preview-cancel":
      previews.delete(doc);
      return null;
    case "preview-commit": {
      const p = previews.get(doc);
      previews.delete(doc);
      if (!p?.command || !isRecordable(p.command)) return null;
      const command = p.command;
      return (after) => {
        if (after && shouldRecord(command, p.before, after)) addStep(doc, [command], stepLabel(command, p.before, after), p.before, after);
      };
    }
  }
  if (cmd.cmd in SESSIONS) {
    if (!state.allowToolRecording) return null;
    return (after) => {
      if (after) sessions.set(doc, { begin: cmd.cmd, before, commands: [cmd] });
    };
  }
  const session = sessions.get(doc);
  const begin = SESSION_END.get(cmd.cmd);
  if (begin !== undefined) {
    sessions.delete(doc);
    if (!session || session.begin !== begin) return null;
    return (after) => {
      if (after && shouldRecord(cmd, session.before, after)) addStep(doc, [...session.commands, cmd], SESSIONS[begin]?.label ?? "Tool", session.before, after);
    };
  }
  if (SESSION_CANCEL.has(cmd.cmd)) {
    sessions.delete(doc);
    return null;
  }
  if (SESSION_INNER.has(cmd.cmd)) {
    // Points and dabs of a tool session.
    session?.commands.push(cmd);
    return null;
  }
  if (!isRecordable(cmd)) return null;
  return (after) => {
    if (after && shouldRecord(cmd, before, after)) addStep(doc, [cmd], stepLabel(cmd, before, after), before, after);
  };
}
