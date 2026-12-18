import type { BitDepth } from "@rasterveil/wasm-bridge";
import { useRef, useState } from "react";
import { runBatch, type BatchControl, type BatchDestination, type BatchProgress, type BatchResult } from "../automation/batch";
import { answerStop } from "../automation/player";
import { startRecording } from "../automation/recorder";
import { newId } from "../automation/steps";
import { useActions } from "../automation/store";
import { IMAGE_ACCEPT, pickFiles } from "../menus/files";
import { useDocs } from "../state/docs";
import { useTools } from "../state/tools";
import { useUi } from "../state/ui";
import { Button, Check, Dialog, Field, Select } from "../ui/controls";
import { EXPORT_FORMATS } from "./DocumentDialogs";

const close = () => useUi.getState().closeDialog();
const inputClass = "w-56 rounded border border-line bg-input px-2 py-0.5 text-xs text-fg outline-none focus:border-accent";

function TextField({ label, value, onChange, onEnter }: { label: string; value: string; onChange: (v: string) => void; onEnter?: () => void }) {
  return (
    <Field label={label}>
      <input
        aria-label={label}
        value={value}
        maxLength={120}
        autoFocus
        onChange={(e) => onChange(e.currentTarget.value)}
        onKeyDown={(e) => {
          e.stopPropagation();
          if (e.key === "Enter") onEnter?.();
        }}
        className={inputClass}
      />
    </Field>
  );
}

function nextName(prefix: string, taken: string[]): string {
  for (let i = 1; ; i++) if (!taken.includes(`${prefix} ${i}`)) return `${prefix} ${i}`;
}

export function NewActionDialog({ set }: { set?: string }) {
  const sets = useActions((s) => s.sets);
  const [target, setTarget] = useState(set ?? sets.find((x) => !x.name.startsWith("Default Actions"))?.id ?? sets[0]?.id ?? "");
  const [name, setName] = useState(() => nextName("Action", sets.flatMap((x) => x.actions.map((a) => a.name))));
  const record = () => {
    const s = useActions.getState();
    const setId = s.sets.some((x) => x.id === target) ? target : s.addSet("Set 1");
    const id = s.addAction(setId, name.trim() || "Action");
    close();
    startRecording(setId, id, null);
  };
  return (
    <Dialog
      open
      onClose={close}
      title="New Action"
      footer={
        <>
          <Button onClick={close}>Cancel</Button>
          <Button variant="primary" onClick={record}>
            Record
          </Button>
        </>
      }
    >
      <div className="grid gap-3">
        <TextField label="Name" value={name} onChange={setName} onEnter={record} />
        {sets.length > 0 && (
          <Field label="Set">
            <Select ariaLabel="Set" value={target} onChange={setTarget} options={sets.map((x) => [x.id, x.name] as const)} />
          </Field>
        )}
        <p className="text-[11px] text-muted">Recording adds each command you run (filters, adjustments, layer and selection commands, image size…) as a step. Press Stop in the Actions panel when done.</p>
      </div>
    </Dialog>
  );
}

export function NewActionSetDialog() {
  const sets = useActions((s) => s.sets);
  const [name, setName] = useState(() => nextName("Set", sets.map((x) => x.name)));
  const ok = () => {
    useActions.getState().addSet(name.trim() || "Set");
    close();
  };
  return (
    <Dialog
      open
      onClose={close}
      title="New Set"
      footer={
        <>
          <Button onClick={close}>Cancel</Button>
          <Button variant="primary" onClick={ok}>
            OK
          </Button>
        </>
      }
    >
      <TextField label="Name" value={name} onChange={setName} onEnter={ok} />
    </Dialog>
  );
}

export function ActionOptionsDialog({ set, action }: { set: string; action: string | null }) {
  const s = useActions.getState();
  const x = s.sets.find((v) => v.id === set);
  const a = action ? x?.actions.find((v) => v.id === action) : null;
  const [name, setName] = useState(a?.name ?? x?.name ?? "");
  if (!x || (action && !a)) return null;
  const ok = () => {
    if (name.trim()) useActions.getState().rename(set, action, name.trim());
    close();
  };
  return (
    <Dialog
      open
      onClose={close}
      title={action ? "Action Options" : "Set Options"}
      footer={
        <>
          <Button onClick={close}>Cancel</Button>
          <Button variant="primary" onClick={ok}>
            OK
          </Button>
        </>
      }
    >
      <TextField label="Name" value={name} onChange={setName} onEnter={ok} />
    </Dialog>
  );
}

export function DeleteActionDialog({ set, action }: { set: string; action: string | null }) {
  const x = useActions.getState().sets.find((v) => v.id === set);
  const a = action ? x?.actions.find((v) => v.id === action) : null;
  if (!x || (action && !a)) return null;
  return (
    <Dialog
      open
      onClose={close}
      title={a ? "Delete Action" : "Delete Set"}
      footer={
        <>
          <Button onClick={close}>Cancel</Button>
          <Button
            variant="danger"
            onClick={() => {
              useActions.getState().remove(set, action, null);
              close();
            }}
          >
            Delete
          </Button>
        </>
      }
    >
      <p className="text-xs">{a ? `Delete the action “${a.name}”?` : `Delete the set “${x.name}” and its ${x.actions.length} actions?`} This cannot be undone; save the set first (Save Actions…) to keep a copy.</p>
    </Dialog>
  );
}

export function InsertStopDialog({ set, action, after }: { set: string; action: string; after: string | null }) {
  const [message, setMessage] = useState("");
  const [allow, setAllow] = useState(true);
  const ok = () => {
    useActions.getState().insertStep(set, action, { kind: "stop", id: newId(), label: "Stop", enabled: true, message: message.trim(), allowContinue: allow }, after);
    close();
  };
  return (
    <Dialog
      open
      onClose={close}
      title="Record Stop"
      footer={
        <>
          <Button onClick={close}>Cancel</Button>
          <Button variant="primary" onClick={ok}>
            OK
          </Button>
        </>
      }
    >
      <div className="grid gap-3">
        <Field label="Message">
          <textarea aria-label="Message" value={message} maxLength={2000} rows={3} autoFocus onChange={(e) => setMessage(e.currentTarget.value)} onKeyDown={(e) => e.stopPropagation()} className={`${inputClass} w-full resize-none`} />
        </Field>
        <Check label="Allow Continue" checked={allow} onChange={setAllow} />
        <p className="text-[11px] text-muted">Playback pauses at this step and shows the message, for example to make a selection by hand before the next steps.</p>
      </div>
    </Dialog>
  );
}

/** The message of a Stop step during playback. */
export function ActionStopDialog({ message, allowContinue }: { message: string; allowContinue: boolean }) {
  const answer = (go: boolean) => {
    close();
    answerStop(go);
  };
  return (
    <Dialog
      open
      onClose={() => answer(false)}
      title="Action Paused"
      footer={
        <>
          <Button onClick={() => answer(false)}>Stop</Button>
          {allowContinue && (
            <Button variant="primary" onClick={() => answer(true)}>
              Continue
            </Button>
          )}
        </>
      }
    >
      <p className="whitespace-pre-wrap text-xs">{message || "The action paused here."}</p>
      {!allowContinue && <p className="mt-2 text-[11px] text-muted">Select the next step in the Actions panel and press Play to go on.</p>}
    </Dialog>
  );
}

// ------------------------------------------------------------------ batch

const BATCH_FORMATS = EXPORT_FORMATS.filter((f) => ["jpeg", "png", "webp", "tiff", "psd"].includes(f.value));
const hasFolderPicker = () => typeof (window as { showDirectoryPicker?: unknown }).showDirectoryPicker === "function";

/** Directory pickers return files in OS filesystem order; sort deterministically by path/name. */
function sortBatchFiles(picked: File[]): File[] {
  return [...picked].sort((a, b) => (a.webkitRelativePath || a.name).localeCompare(b.webkitRelativePath || b.name, "en"));
}

export function BatchDialog() {
  const sets = useActions((s) => s.sets);
  const sel = useActions((s) => s.selection);
  const docCount = useDocs((s) => s.order.length);
  const bg = useTools((s) => s.background);
  const first = sets.find((x) => x.actions.length > 0);
  const [setId, setSetId] = useState(sel?.set && sets.find((x) => x.id === sel.set)?.actions.length ? sel.set : (first?.id ?? ""));
  const set = sets.find((x) => x.id === setId);
  const [actionId, setActionId] = useState(sel?.action ?? set?.actions[0]?.id ?? "");
  const action = set?.actions.find((a) => a.id === actionId) ?? set?.actions[0];
  const [source, setSource] = useState<"files" | "open">("files");
  const [files, setFiles] = useState<File[]>([]);
  const [dest, setDest] = useState<"zip" | "folder" | "none">("zip");
  const [dir, setDir] = useState<FileSystemDirectoryHandle | null>(null);
  const [format, setFormat] = useState("jpeg");
  const [quality, setQuality] = useState(90);
  const [deep, setDeep] = useState(false);
  const [toSrgb, setToSrgb] = useState(false);
  const [suffix, setSuffix] = useState("");
  const [onError, setOnError] = useState<"stop" | "log">("log");
  const [progress, setProgress] = useState<BatchProgress | null>(null);
  const [result, setResult] = useState<BatchResult | null>(null);
  const control = useRef<BatchControl>({ stop: false });
  const running = progress !== null && result === null;
  const f = BATCH_FORMATS.find((x) => x.value === format) ?? BATCH_FORMATS[0];
  const imageFiles = files.filter((file) => /\.(png|jpe?g|webp|gif|bmp|tiff?|exr|psd|psb|ora|rvl|dng|avif|heic|heif|jxl|svg)$/i.test(file.name));
  const ready = !!action && (source === "open" ? docCount > 0 : imageFiles.length > 0) && (dest !== "folder" || dir !== null) && !!f;

  const start = async () => {
    if (!action || !set || !f) return;
    control.current = { stop: false };
    setResult(null);
    setProgress({ done: 0, total: 0, current: null });
    const depth: BitDepth | null = f.layered ? null : deep && f.depths.includes("u16") ? "u16" : "u8";
    const destination: BatchDestination = dest === "folder" && dir ? { kind: "folder", dir } : dest === "zip" ? { kind: "zip" } : { kind: "none" };
    const r = await runBatch(
      {
        set: set.id,
        action: action.id,
        source: source === "files" ? { kind: "files", files: imageFiles } : { kind: "open" },
        destination,
        export: {
          format: f.value,
          quality,
          depth,
          background: { ...bg, a: 1 },
          flatten_alpha: !f.layered && !f.alpha,
          compression: 6,
          embed_icc: ["png", "jpeg", "webp", "tiff"].includes(f.value),
          convert_to_srgb: !f.layered && toSrgb,
        },
        extension: f.ext,
        suffix,
        onError,
      },
      control.current,
      setProgress,
    );
    setResult(r);
    if (r.archive) {
      const url = URL.createObjectURL(r.archive);
      const a = document.createElement("a");
      a.href = url;
      a.download = `${action.name.replace(/[\\/:*?"<>|]/g, "_")}.zip`;
      a.rel = "noopener";
      document.body.append(a);
      a.click();
      a.remove();
      setTimeout(() => URL.revokeObjectURL(url), 60_000);
    }
  };

  const chooseFolder = async () => {
    try {
      const picker = (window as unknown as { showDirectoryPicker: (o: { mode: string }) => Promise<FileSystemDirectoryHandle> }).showDirectoryPicker;
      setDir(await picker({ mode: "readwrite" }));
    } catch {
      // Cancelled.
    }
  };

  return (
    <Dialog
      open
      onClose={() => {
        control.current.stop = true;
        close();
      }}
      title="Batch"
      width="w-[30rem]"
      footer={
        running ? (
          <Button onClick={() => (control.current.stop = true)}>Stop after this image</Button>
        ) : (
          <>
            <Button onClick={close}>{result ? "Done" : "Cancel"}</Button>
            <Button variant="primary" disabled={!ready} onClick={() => void start()}>
              {result ? "Run Again" : "OK"}
            </Button>
          </>
        )
      }
    >
      <div className="grid gap-3 text-xs">
        <fieldset className="grid gap-2" disabled={running}>
          <legend className="mb-1 text-[11px] font-semibold uppercase tracking-wide text-muted">Play</legend>
          <Field label="Set">
            <Select ariaLabel="Set" value={setId} onChange={(v) => (setSetId(v), setActionId(sets.find((x) => x.id === v)?.actions[0]?.id ?? ""))} options={sets.map((x) => [x.id, x.name] as const)} />
          </Field>
          <Field label="Action">
            <Select ariaLabel="Action" value={action?.id ?? ""} onChange={setActionId} options={(set?.actions ?? []).map((a) => [a.id, a.name] as const)} />
          </Field>
        </fieldset>
        <fieldset className="grid gap-2" disabled={running}>
          <legend className="mb-1 text-[11px] font-semibold uppercase tracking-wide text-muted">Source</legend>
          <Field label="Source">
            <Select ariaLabel="Source" value={source} onChange={(v) => setSource(v)} options={[["files", "Files"], ["open", "Opened documents"]] as const} />
          </Field>
          {source === "files" ? (
            <div className="flex items-center gap-2">
              <Button onClick={() => pickFiles({ multiple: true, accept: IMAGE_ACCEPT }, (picked) => setFiles(sortBatchFiles(picked)))}>Choose Files…</Button>
              <Button onClick={() => pickFiles({ directory: true }, (picked) => setFiles(sortBatchFiles(picked)))}>Choose Folder…</Button>
              <span className="text-muted">{imageFiles.length ? `${imageFiles.length} image${imageFiles.length === 1 ? "" : "s"}` : "None chosen"}</span>
            </div>
          ) : (
            <p className="text-muted">{docCount} open document{docCount === 1 ? "" : "s"}. They stay open with the action applied.</p>
          )}
          <p className="text-[11px] text-muted">Files open without dialogs (camera raw files use their default rendering).</p>
        </fieldset>
        <fieldset className="grid gap-2" disabled={running}>
          <legend className="mb-1 text-[11px] font-semibold uppercase tracking-wide text-muted">Destination</legend>
          <Field label="Destination">
            <Select
              ariaLabel="Destination"
              value={dest}
              onChange={(v) => setDest(v)}
              options={[["zip", "ZIP archive (download)"], ...(hasFolderPicker() ? ([["folder", "Folder"]] as const) : []), ["none", "None (leave open)"]] as const}
            />
          </Field>
          {dest === "folder" && (
            <div className="flex items-center gap-2">
              <Button onClick={() => void chooseFolder()}>Choose Folder…</Button>
              <span className="text-muted">{dir ? dir.name : "None chosen"}</span>
            </div>
          )}
          {dest !== "none" && f && (
            <>
              <Field label="Format">
                <Select ariaLabel="Format" value={format} onChange={setFormat} options={BATCH_FORMATS.map((x) => [x.value, x.label] as const)} />
              </Field>
              {f.quality && (
                <Field label="Quality">
                  <input type="number" aria-label="Quality" min={1} max={100} value={quality} onChange={(e) => setQuality(Math.min(100, Math.max(1, Number(e.currentTarget.value) || 90)))} className="w-16 rounded border border-line bg-input px-2 py-0.5 text-xs text-fg outline-none focus:border-accent" />
                </Field>
              )}
              {f.depths.includes("u16") && <Check label="16 bits per channel" checked={deep} onChange={setDeep} />}
              {!f.layered && <Check label="Convert to sRGB" checked={toSrgb} onChange={setToSrgb} />}
              <Field label="Name suffix">
                <input aria-label="Name suffix" value={suffix} maxLength={40} placeholder="e.g. -web" onChange={(e) => setSuffix(e.currentTarget.value)} onKeyDown={(e) => e.stopPropagation()} className="w-32 rounded border border-line bg-input px-2 py-0.5 text-xs text-fg outline-none focus:border-accent" />
              </Field>
            </>
          )}
          <Field label="Errors">
            <Select ariaLabel="Errors" value={onError} onChange={(v) => setOnError(v)} options={[["log", "Log errors and continue"], ["stop", "Stop for errors"]] as const} />
          </Field>
        </fieldset>
        {progress && (
          <div role="status" className="rounded border border-line bg-panel-2 p-2">
            {result ? (
              <>
                <p>
                  {result.processed} of {progress.total} image{progress.total === 1 ? "" : "s"} processed{result.stopped ? " (stopped)" : ""}.
                </p>
                {result.errors.length > 0 && (
                  <ul aria-label="Batch errors" className="mt-1 max-h-32 list-disc overflow-y-auto pl-4 text-danger">
                    {result.errors.map((e, i) => (
                      <li key={i}>{e}</li>
                    ))}
                  </ul>
                )}
              </>
            ) : (
              <p>
                Processing {Math.min(progress.done + 1, Math.max(progress.total, 1))} of {progress.total}
                {progress.current ? `: ${progress.current}` : ""}…
              </p>
            )}
          </div>
        )}
      </div>
    </Dialog>
  );
}
