import * as DropdownMenu from "@radix-ui/react-dropdown-menu";
import { AppWindow, ChevronDown, ChevronRight, Circle, Ellipsis, Folder, FolderPlus, Hand, Play, Plus, Square, Trash } from "lucide-react";
import { useEffect, useState, type KeyboardEvent, type ReactNode } from "react";
import { modalDialog, playAction, stopPlayback } from "../automation/player";
import { startRecording, stopRecording } from "../automation/recorder";
import { parseSetFile, serializeSet, type Action, type ActionSet, type Step } from "../automation/steps";
import { useActions, type ActionsSelection } from "../automation/store";
import { pickFiles } from "../menus/files";
import { useActiveDoc } from "../state/docs";
import { notifyError, useUi } from "../state/ui";
import { cx, IconButton, Section } from "../ui/controls";

function downloadText(text: string, name: string): void {
  const url = URL.createObjectURL(new Blob([text], { type: "application/json" }));
  const a = document.createElement("a");
  a.href = url;
  a.download = name;
  a.rel = "noopener";
  document.body.append(a);
  a.click();
  a.remove();
  setTimeout(() => URL.revokeObjectURL(url), 30_000);
}

export function loadActionsFile(): void {
  pickFiles({ accept: ".json,application/json" }, ([file]) => {
    if (!file) return;
    file
      .text()
      .then((t) => {
        const set = parseSetFile(t);
        useActions.getState().importSet(set);
        useUi.getState().notify("success", `Loaded “${set.name}” (${set.actions.length} actions).`);
      })
      .catch((e: unknown) => notifyError(e, `Could not load ${file.name}`));
  });
}

export function saveActionsFile(set: ActionSet): void {
  downloadText(serializeSet(set), `${set.name.replace(/[\\/:*?"<>|]/g, "_") || "actions"}.json`);
}

/** Starts recording into the selected action, after the selected step. */
export function recordSelected(): void {
  const s = useActions.getState();
  const sel = s.selection;
  if (s.recording || s.playing) return;
  if (!sel?.action) {
    useUi.getState().openDialog({ kind: "new-action", set: sel?.set });
    return;
  }
  const action = s.sets.find((x) => x.id === sel.set)?.actions.find((a) => a.id === sel.action);
  if (!action) return;
  startRecording(sel.set, sel.action, sel.step ?? action.steps.at(-1)?.id ?? null);
}

/** Deletes the selected step at once, or asks before deleting an action or set. */
export function deleteSelection(): void {
  const s = useActions.getState();
  const sel = s.selection;
  if (!sel || s.recording || s.playing) return;
  if (sel.step && sel.action) s.remove(sel.set, sel.action, sel.step);
  else useUi.getState().openDialog({ kind: "delete-action", set: sel.set, action: sel.action });
}

export function playSelected(): void {
  const s = useActions.getState();
  const sel = s.selection;
  if (!sel?.action || s.recording) return;
  void playAction(sel.set, sel.action, { from: sel.step });
}

const rowBase = "flex h-6 w-full min-w-0 items-center gap-1 pr-2 text-left text-xs outline-none focus-visible:ring-1 focus-visible:ring-inset focus-visible:ring-accent";

function MenuItem({ children, onSelect, disabled }: { children: ReactNode; onSelect: () => void; disabled?: boolean }) {
  return (
    <DropdownMenu.Item
      disabled={disabled}
      onSelect={onSelect}
      className="flex h-7 cursor-default items-center gap-2 rounded-sm px-2 text-xs text-fg outline-none data-[disabled]:opacity-40 data-[highlighted]:bg-accent data-[highlighted]:text-white"
    >
      {children}
    </DropdownMenu.Item>
  );
}

function PanelMenu() {
  const s = useActions();
  const sel = s.selection;
  const set = s.sets.find((x) => x.id === sel?.set) ?? null;
  const action = set?.actions.find((a) => a.id === sel?.action) ?? null;
  const step = action?.steps.find((x) => x.id === sel?.step) ?? null;
  const busy = s.recording !== null || s.playing !== null;
  const open = useUi.getState().openDialog;
  const move = (delta: number) => sel && action && step && s.moveStep(sel.set, action.id, step.id, delta);
  return (
    <DropdownMenu.Root modal={false}>
      <DropdownMenu.Trigger asChild>
        <button type="button" aria-label="Actions panel menu" className="inline-flex h-6 w-6 items-center justify-center rounded text-muted hover:bg-hover hover:text-fg">
          <Ellipsis size={14} />
        </button>
      </DropdownMenu.Trigger>
      <DropdownMenu.Portal>
        <DropdownMenu.Content align="end" sideOffset={4} className="z-50 min-w-[13rem] rounded-md border border-line bg-panel p-1 shadow-xl">
          <MenuItem disabled={busy} onSelect={() => open({ kind: "new-action", set: sel?.set })}>
            New Action…
          </MenuItem>
          <MenuItem disabled={busy} onSelect={() => open({ kind: "new-action-set" })}>
            New Set…
          </MenuItem>
          <MenuItem disabled={busy || !action} onSelect={() => sel && action && s.duplicate(sel.set, action.id)}>
            Duplicate
          </MenuItem>
          <MenuItem disabled={busy || !set} onSelect={deleteSelection}>
            Delete
          </MenuItem>
          <MenuItem disabled={busy || !set} onSelect={() => sel && open({ kind: "action-options", set: sel.set, action: action?.id ?? null })}>
            {action ? "Action Options…" : "Set Options…"}
          </MenuItem>
          <DropdownMenu.Separator className="my-1 h-px bg-line" />
          <MenuItem disabled={busy || !action} onSelect={() => sel && action && open({ kind: "insert-stop", set: sel.set, action: action.id, after: step?.id ?? action.steps.at(-1)?.id ?? null })}>
            Insert Stop…
          </MenuItem>
          <MenuItem disabled={busy || !step} onSelect={() => move(-1)}>
            Move Step Up
          </MenuItem>
          <MenuItem disabled={busy || !step} onSelect={() => move(1)}>
            Move Step Down
          </MenuItem>
          <DropdownMenu.CheckboxItem
            checked={s.allowToolRecording}
            onCheckedChange={(v) => s.setAllowToolRecording(v)}
            className="flex h-7 cursor-default items-center gap-2 rounded-sm px-2 text-xs text-fg outline-none data-[highlighted]:bg-accent data-[highlighted]:text-white"
          >
            <span className="w-3">{s.allowToolRecording ? "✓" : ""}</span>
            Allow Tool Recording
          </DropdownMenu.CheckboxItem>
          <DropdownMenu.Separator className="my-1 h-px bg-line" />
          <MenuItem disabled={busy} onSelect={() => open({ kind: "batch" })}>
            Batch…
          </MenuItem>
          <DropdownMenu.Separator className="my-1 h-px bg-line" />
          <MenuItem disabled={busy} onSelect={loadActionsFile}>
            Load Actions…
          </MenuItem>
          <MenuItem disabled={!set} onSelect={() => set && saveActionsFile(set)}>
            Save Actions…
          </MenuItem>
          <MenuItem disabled={busy} onSelect={() => s.resetDefaults()}>
            Reset Default Actions
          </MenuItem>
        </DropdownMenu.Content>
      </DropdownMenu.Portal>
    </DropdownMenu.Root>
  );
}

function isSelected(sel: ActionsSelection | null, set: string, action: string | null, step: string | null): boolean {
  return !!sel && sel.set === set && sel.action === action && sel.step === step;
}

function StepRow({ set, action, step, index }: { set: string; action: Action; step: Step; index: number }) {
  const s = useActions();
  const selected = isSelected(s.selection, set, action.id, step.id);
  const playing = s.playing?.step === step.id;
  const modal = step.kind === "command" && modalDialog(step) !== null;
  return (
    <li role="treeitem" aria-level={3} aria-selected={selected} className={cx("flex items-center gap-1 pl-7", selected ? "bg-accent/25" : playing ? "bg-success/20" : "hover:bg-hover")}>
      <input
        type="checkbox"
        aria-label={`Include “${step.label}”`}
        checked={step.enabled}
        onChange={(e) => s.patchStep(set, action.id, step.id, { enabled: e.target.checked })}
        className="h-3 w-3 shrink-0 accent-accent"
      />
      {step.kind === "command" ? (
        <button
          type="button"
          aria-label={`Show the dialog of “${step.label}” during playback`}
          aria-pressed={step.dialog}
          disabled={!modal}
          title={modal ? "Toggle dialog: stop at this step to change its settings" : "This step has no dialog"}
          onClick={() => s.patchStep(set, action.id, step.id, { dialog: !step.dialog })}
          className={cx("shrink-0", !modal ? "invisible" : step.dialog ? "text-fg" : "text-muted/40 hover:text-muted")}
        >
          <AppWindow size={12} />
        </button>
      ) : (
        <Hand size={12} className="shrink-0 text-warning" aria-hidden />
      )}
      <button type="button" className={cx(rowBase, !step.enabled && "text-muted line-through")} onClick={() => s.select({ set, action: action.id, step: step.id })} title={step.kind === "stop" ? step.message : step.label}>
        <span className="text-[10px] text-muted">{index + 1}</span>
        <span className="truncate">{step.kind === "stop" ? `Stop: ${step.message || "(no message)"}` : step.label}</span>
      </button>
    </li>
  );
}

function ActionRow({ set, action, expanded, toggle }: { set: string; action: Action; expanded: boolean; toggle: () => void }) {
  const s = useActions();
  const selected = isSelected(s.selection, set, action.id, null);
  const recording = s.recording?.action === action.id;
  const playing = s.playing?.action === action.id;
  return (
    <li role="treeitem" aria-level={2} aria-expanded={expanded} aria-selected={selected}>
      <div className={cx("flex items-center gap-1 pl-3", selected ? "bg-accent/25" : "hover:bg-hover")}>
        <button type="button" aria-label={expanded ? `Collapse ${action.name}` : `Expand ${action.name}`} onClick={toggle} className="text-muted hover:text-fg">
          {expanded ? <ChevronDown size={12} /> : <ChevronRight size={12} />}
        </button>
        <button type="button" className={rowBase} onClick={() => s.select({ set, action: action.id, step: null })} onDoubleClick={() => useUi.getState().openDialog({ kind: "action-options", set, action: action.id })}>
          <span className="truncate">{action.name}</span>
          {recording && <Circle size={8} className="shrink-0 fill-danger text-danger" aria-label="Recording" />}
          {playing && <Play size={9} className="shrink-0 fill-success text-success" aria-label="Playing" />}
        </button>
      </div>
      {expanded && (
        <ul role="group">
          {action.steps.map((st, i) => (
            <StepRow key={st.id} set={set} action={action} step={st} index={i} />
          ))}
          {action.steps.length === 0 && <li className="py-1 pl-9 text-[11px] text-muted">{recording ? "Recording… run commands to add steps." : "No steps. Press Record to add some."}</li>}
        </ul>
      )}
    </li>
  );
}

export function ActionsPanel() {
  const s = useActions();
  const d = useActiveDoc();
  const [collapsed, setCollapsed] = useState<Set<string>>(new Set());
  const [expanded, setExpanded] = useState<Set<string>>(new Set());
  const sel = s.selection;
  const busy = s.recording !== null || s.playing !== null;
  const flip = (set: Set<string>, id: string, update: (v: Set<string>) => void) => {
    const next = new Set(set);
    if (next.has(id)) next.delete(id);
    else next.add(id);
    update(next);
  };
  const recordingAction = s.recording?.action;
  const playingAction = s.playing?.action;
  useEffect(() => {
    // Show the steps of the action being recorded or played, and keep them shown.
    const id = recordingAction ?? playingAction;
    if (id) setExpanded((prev) => (prev.has(id) ? prev : new Set(prev).add(id)));
  }, [recordingAction, playingAction]);
  const onKeyDown = (e: KeyboardEvent) => {
    if (busy || !sel) return;
    if (e.key === "Delete" || e.key === "Backspace") {
      e.preventDefault();
      deleteSelection();
    }
    if (e.altKey && sel.action && sel.step && (e.key === "ArrowUp" || e.key === "ArrowDown")) {
      e.preventDefault();
      s.moveStep(sel.set, sel.action, sel.step, e.key === "ArrowUp" ? -1 : 1);
    }
  };
  return (
    <Section title="Actions" actions={<PanelMenu />}>
      <ul role="tree" aria-label="Actions" className="max-h-64 overflow-y-auto py-0.5" onKeyDown={onKeyDown}>
        {s.sets.map((set) => {
          const open = !collapsed.has(set.id);
          const selected = isSelected(sel, set.id, null, null);
          return (
            <li key={set.id} role="treeitem" aria-level={1} aria-expanded={open} aria-selected={selected}>
              <div className={cx("flex items-center gap-1 pl-1", selected ? "bg-accent/25" : "hover:bg-hover")}>
                <button type="button" aria-label={open ? `Collapse ${set.name}` : `Expand ${set.name}`} onClick={() => flip(collapsed, set.id, setCollapsed)} className="text-muted hover:text-fg">
                  {open ? <ChevronDown size={12} /> : <ChevronRight size={12} />}
                </button>
                <button type="button" className={rowBase} onClick={() => s.select({ set: set.id, action: null, step: null })} onDoubleClick={() => useUi.getState().openDialog({ kind: "action-options", set: set.id, action: null })}>
                  <Folder size={12} className="shrink-0 text-muted" />
                  <span className="truncate font-medium">{set.name}</span>
                </button>
              </div>
              {open && (
                <ul role="group">
                  {set.actions.map((a) => (
                    <ActionRow key={a.id} set={set.id} action={a} expanded={expanded.has(a.id) || recordingAction === a.id || playingAction === a.id} toggle={() => flip(expanded, a.id, setExpanded)} />
                  ))}
                </ul>
              )}
            </li>
          );
        })}
        {s.sets.length === 0 && <li className="p-3 text-xs text-muted">No actions. Create a set, then a new action.</li>}
      </ul>
      <div role="toolbar" aria-label="Actions controls" className="flex items-center gap-0.5 border-t border-line px-1 py-0.5">
        <IconButton label="Stop playing/recording" disabled={!busy} onClick={() => (s.recording ? stopRecording() : stopPlayback())}>
          <Square size={13} />
        </IconButton>
        <IconButton label="Begin recording" active={s.recording !== null} disabled={busy} onClick={recordSelected} className={s.recording ? "text-danger" : undefined}>
          <Circle size={13} className={s.recording ? "fill-danger" : undefined} />
        </IconButton>
        <IconButton label="Play selection" disabled={busy || !sel?.action || !d} onClick={playSelected}>
          <Play size={13} />
        </IconButton>
        <span className="flex-1" />
        <IconButton label="Create new set" disabled={busy} onClick={() => useUi.getState().openDialog({ kind: "new-action-set" })}>
          <FolderPlus size={13} />
        </IconButton>
        <IconButton label="Create new action" disabled={busy} onClick={() => useUi.getState().openDialog({ kind: "new-action", set: sel?.set })}>
          <Plus size={13} />
        </IconButton>
        <IconButton label="Delete" disabled={busy || !sel} onClick={deleteSelection}>
          <Trash size={13} />
        </IconButton>
      </div>
    </Section>
  );
}
