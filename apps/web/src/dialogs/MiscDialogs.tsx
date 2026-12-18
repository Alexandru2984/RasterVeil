import { useEffect, useState } from "react";
import { engine, memoryBudget } from "../engine/client";
import { formatBytes } from "../lib/format";
import { ACTIONS, effectiveShortcut, findShortcutConflict, normalizeKeyEvent, shortcutLabel, TOOL_KEYS, type Action, type ActionId } from "../menus/actions";
import { useDocs } from "../state/docs";
import { BUILTIN_WORKSPACES, usePresets } from "../state/presets";
import { DEFAULT_PREFS, rendererOverride, usePrefs, type CheckerTone } from "../state/prefs";
import type { ProfilePolicy, RendererPreference } from "@rasterveil/wasm-bridge";
import type { ToolId } from "../state/tools";
import { useUi } from "../state/ui";
import { toolLabel } from "../tools";
import { Button, Check, cx, Dialog, Field, NumberInput, Segmented, Select } from "../ui/controls";

const close = () => useUi.getState().closeDialog();

const GROUPS: { title: string; match: (id: string) => boolean }[] = [
  { title: "File", match: (id) => id.startsWith("file.") },
  { title: "Edit", match: (id) => id.startsWith("edit.") },
  { title: "Image", match: (id) => id.startsWith("image.") },
  { title: "Layer", match: (id) => id.startsWith("layer.") },
  { title: "Type", match: (id) => id.startsWith("type.") },
  { title: "Select", match: (id) => id.startsWith("select.") },
  { title: "Filter", match: (id) => id.startsWith("filter.") },
  { title: "View", match: (id) => id.startsWith("view.") },
  { title: "Window & Help", match: (id) => id.startsWith("window.") || id.startsWith("workspace.") || id.startsWith("help.") },
  { title: "Color & Brush", match: (id) => id.startsWith("color.") || id.startsWith("brush.") },
];

export function ShortcutsDialog() {
  const [q, setQ] = useState("");
  const [onlyBound, setOnlyBound] = useState(false);
  const [capturing, setCapturing] = useState<ActionId | null>(null);
  const [conflict, setConflict] = useState<{ target: ActionId; combo: string; existing: ActionId } | null>(null);
  const overrides = usePresets((s) => s.shortcuts);
  const setShortcut = usePresets((s) => s.setShortcut);
  const resetShortcut = usePresets((s) => s.resetShortcut);
  const resetAllShortcuts = usePresets((s) => s.resetAllShortcuts);

  useEffect(() => {
    if (!capturing) return;
    const onKey = (e: KeyboardEvent) => {
      e.preventDefault();
      e.stopPropagation();
      if (e.key === "Escape") {
        setCapturing(null);
        setConflict(null);
        return;
      }
      if (!e.ctrlKey && !e.metaKey && !e.altKey && !e.shiftKey && (e.key === "Backspace" || e.key === "Delete")) {
        setShortcut(capturing, null);
        setCapturing(null);
        setConflict(null);
        return;
      }
      const combo = normalizeKeyEvent(e);
      if (!combo) return;
      const other = findShortcutConflict(combo, capturing);
      if (other) {
        setConflict({ target: capturing, combo, existing: other });
        setCapturing(null);
        return;
      }
      setShortcut(capturing, combo);
      setCapturing(null);
      setConflict(null);
    };
    window.addEventListener("keydown", onKey, true);
    return () => window.removeEventListener("keydown", onKey, true);
  }, [capturing, setShortcut]);

  const entries = Object.entries(ACTIONS) as [ActionId, Action][];
  const match = (label: string) => label.toLowerCase().includes(q.trim().toLowerCase());
  const hasCustom = Object.keys(overrides).length > 0;

  return (
    <Dialog
      open
      onClose={close}
      title="Keyboard Shortcuts"
      width="w-[50rem]"
      footer={
        <>
          <Button variant="ghost" className="mr-auto" disabled={!hasCustom} onClick={() => (resetAllShortcuts(), setConflict(null), setCapturing(null))}>
            Reset All Defaults
          </Button>
          <Button variant="primary" onClick={close}>
            Done
          </Button>
        </>
      }
    >
      <div className="mb-3 flex items-center gap-3">
        <input
          aria-label="Search shortcuts"
          placeholder="Search commands or tools…"
          value={q}
          autoFocus
          onKeyDown={(e) => e.stopPropagation()}
          onChange={(e) => setQ(e.currentTarget.value)}
          className="flex-1 rounded border border-line bg-input px-2 py-1 text-xs text-fg outline-none focus:border-accent"
        />
        <Check label="Assigned only" checked={onlyBound} onChange={setOnlyBound} />
      </div>
      <p className="mb-2 text-[11px] text-muted">
        Click any command shortcut to reassign it, press Backspace while recording to clear, or Esc to cancel.
      </p>
      {conflict && (
        <div role="alert" className="mb-3 flex items-center justify-between gap-2 rounded border border-warning/60 bg-warning/10 px-2.5 py-1.5 text-xs">
          <span>
            <b>{shortcutLabel(conflict.combo)}</b> is already assigned to <b>{ACTIONS[conflict.existing].label.replace(/…$/, "")}</b>. Reassign it to{" "}
            <b>{ACTIONS[conflict.target].label.replace(/…$/, "")}</b>?
          </span>
          <span className="flex shrink-0 gap-1.5">
            <Button onClick={() => setConflict(null)}>Cancel</Button>
            <Button
              variant="primary"
              onClick={() => {
                setShortcut(conflict.existing, null);
                setShortcut(conflict.target, conflict.combo);
                setConflict(null);
              }}
            >
              Reassign
            </Button>
          </span>
        </div>
      )}
      <div className="grid max-h-[60vh] grid-cols-2 gap-x-6 gap-y-4 overflow-y-auto pr-1 text-xs" data-shortcut-capture={capturing ? "true" : undefined}>
        <section className="col-span-2">
          <h3 className="mb-1 text-[11px] font-semibold uppercase tracking-wide text-muted">Tools</h3>
          <dl className="grid grid-cols-2 gap-x-6">
            {Object.entries(TOOL_KEYS)
              .filter(([, tools]) => tools.some((t) => match(toolLabel(t as ToolId))))
              .map(([key, tools]) => (
                <div key={key} className="flex justify-between gap-2 py-0.5">
                  <dt className="truncate">{tools.map((t) => toolLabel(t as ToolId)).join(" / ")}</dt>
                  <dd>
                    <kbd className="rounded border border-line bg-raised px-1 font-mono text-[10px]">{tools.length > 1 ? `${key} (Shift+${key} cycles)` : key}</kbd>
                  </dd>
                </div>
              ))}
            {[
              ["Temporary Hand tool (hold)", "Space"],
              ["Tool opacity 10–100%", "1 … 0"],
            ]
              .filter(([l]) => match(l ?? ""))
              .map(([l, k]) => (
                <div key={l} className="flex justify-between gap-2 py-0.5">
                  <dt>{l}</dt>
                  <dd>
                    <kbd className="rounded border border-line bg-raised px-1 font-mono text-[10px]">{k}</kbd>
                  </dd>
                </div>
              ))}
          </dl>
        </section>
        {GROUPS.map((g) => {
          const items = entries.filter(([id, a]) => {
            if (!g.match(id)) return false;
            if (!match(a.label)) return false;
            if (onlyBound && !effectiveShortcut(id, overrides)) return false;
            return true;
          });
          if (!items.length) return null;
          return (
            <section key={g.title}>
              <h3 className="mb-1 text-[11px] font-semibold uppercase tracking-wide text-muted">{g.title}</h3>
              <dl>
                {items.map(([id, a]) => {
                  const sc = effectiveShortcut(id, overrides);
                  const customized = id in overrides;
                  const isCap = capturing === id;
                  const cleanLabel = a.label.replace(/…$/, "");
                  return (
                    <div key={id} className="flex items-center justify-between gap-2 py-0.5">
                      <dt className="min-w-0 flex-1 truncate">{cleanLabel}</dt>
                      <dd className="flex shrink-0 items-center gap-1">
                        <button
                          type="button"
                          aria-label={`Shortcut for ${cleanLabel}`}
                          onClick={() => (setConflict(null), setCapturing(isCap ? null : id))}
                          className={cx(
                            "min-w-[4.5rem] rounded border px-1.5 py-0.5 text-center font-mono text-[10px] transition-colors",
                            isCap
                              ? "border-accent bg-accent/20 text-fg"
                              : customized
                                ? "border-accent/60 bg-raised text-fg hover:border-accent"
                                : "border-line bg-raised text-fg hover:border-accent",
                          )}
                        >
                          {isCap ? "Press keys…" : sc ? shortcutLabel(sc) : "—"}
                        </button>
                        {customized && (
                          <button
                            type="button"
                            aria-label={`Reset shortcut for ${cleanLabel}`}
                            title="Restore default shortcut"
                            onClick={() => resetShortcut(id)}
                            className="rounded px-1 text-[10px] text-muted hover:bg-hover hover:text-fg"
                          >
                            ↺
                          </button>
                        )}
                      </dd>
                    </div>
                  );
                })}
              </dl>
            </section>
          );
        })}
      </div>
    </Dialog>
  );
}

export function NewWorkspaceDialog() {
  const [name, setName] = useState("");
  const panels = useUi((s) => s.panels);
  const trimmed = name.trim();
  const isBuiltin = trimmed in BUILTIN_WORKSPACES;
  const visibleCount = Object.values(panels).filter(Boolean).length;

  const save = () => {
    if (!trimmed || isBuiltin) return;
    usePresets.getState().saveWorkspace(trimmed, panels);
    useUi.getState().notify("success", `Saved workspace “${trimmed}”.`);
    close();
  };

  return (
    <Dialog
      open
      onClose={close}
      title="New Workspace"
      width="w-96"
      footer={
        <>
          <Button onClick={close}>Cancel</Button>
          <Button variant="primary" disabled={!trimmed || isBuiltin} onClick={save}>
            Save
          </Button>
        </>
      }
    >
      <div className="grid gap-3 text-xs">
        <Field label="Name">
          <input
            aria-label="Workspace name"
            value={name}
            autoFocus
            placeholder="e.g. Retouching"
            maxLength={60}
            onChange={(e) => setName(e.currentTarget.value)}
            onKeyDown={(e) => {
              e.stopPropagation();
              if (e.key === "Enter") save();
            }}
            className="w-full rounded border border-line bg-input px-2 py-1 text-xs text-fg outline-none focus:border-accent"
          />
        </Field>
        {isBuiltin ? (
          <p className="text-[11px] text-warning">“{trimmed}” is a built-in workspace name. Choose a different name.</p>
        ) : (
          <p className="text-[11px] text-muted">Captures the current panel layout ({visibleCount} visible {visibleCount === 1 ? "panel" : "panels"}) so you can switch back to it from Window ▸ Workspace.</p>
        )}
      </div>
    </Dialog>
  );
}

function RendererInfo() {
  const renderer = useDocs((s) => s.renderer);
  const [status, setStatus] = useState(renderer);
  useEffect(() => {
    let live = true;
    void engine()
      .call("renderer-state", {})
      .then((r) => live && setStatus(r), () => undefined);
    return () => {
      live = false;
    };
  }, [renderer]);
  if (!status) return <dd>Not started</dd>;
  if (status.backend === "cpu") {
    return (
      <dd>
        CPU tile compositor (WebAssembly)
        {status.fallbackReason && <span className="block text-muted">{status.fallbackReason}</span>}
      </dd>
    );
  }
  const g = status.gpu;
  return (
    <dd>
      WebGPU · {g?.adapter.adapter || "unknown adapter"}
      {g?.adapter.software && " (software rasterizer)"}
      {g && (
        <span className="block text-muted">
          {g.adapter.backend} · {g.adapter.deviceType}
          {g.adapter.driver ? ` · ${g.adapter.driver}` : ""} · GPU budget {formatBytes(g.budget.arenaBytes + g.budget.cacheBytes + g.budget.stackBytes)}
          {g.allocatedBytes !== undefined ? `, ${formatBytes(g.allocatedBytes)} allocated` : ""}
        </span>
      )}
      {g?.work && (
        <span className="block text-muted" data-testid="gpu-work">
          GPU work: {g.work.filterChunks} filter {g.work.filterChunks === 1 ? "chunk" : "chunks"}, {g.work.histograms} {g.work.histograms === 1 ? "histogram" : "histograms"}, {g.work.offscreenFrames} {g.work.offscreenFrames === 1 ? "thumbnail" : "thumbnails"}
        </span>
      )}
      <Button variant="ghost" className="mt-1" onClick={() => void engine().call("lose-gpu", {})}>
        Test GPU recovery
      </Button>
    </dd>
  );
}

export function AboutDialog() {
  const version = useDocs((s) => s.version);
  const threads = useDocs((s) => s.threads);
  return (
    <Dialog open onClose={close} title="About RasterVeil" footer={<Button onClick={close}>Close</Button>}>
      <div className="grid gap-3 text-xs">
        <p>
          <b>RasterVeil</b> is a browser-based, non-destructive raster image editor. Images are processed on your device by a Rust engine compiled to WebAssembly; nothing is uploaded unless you explicitly save a project to your account.
        </p>
        <dl className="grid grid-cols-[auto_1fr] gap-x-3 gap-y-1 text-[11px]">
          <dt className="text-muted">Engine</dt>
          <dd>{version || "not loaded"}</dd>
          <dt className="text-muted">Rendering</dt>
          <RendererInfo />
          <dt className="text-muted">Threads</dt>
          <dd data-testid="engine-threads">
            {!threads
              ? "not loaded"
              : threads.count > 1
                ? `${threads.count} worker threads (multithreaded WebAssembly)`
                : `1 (single-threaded WebAssembly${threads.note ? `: ${threads.note}` : ""})`}
          </dd>
          <dt className="text-muted">Telemetry</dt>
          <dd>None. No analytics or tracking scripts are loaded.</dd>
        </dl>
        <p className="text-[11px] text-muted">
          All image operations use classical, deterministic algorithms (no generative AI or machine learning). Bundled fonts: Roboto (Apache License 2.0) and Lato (SIL Open Font License 1.1); see <a className="text-accent hover:underline" href="/licenses/" target="_blank" rel="noopener">font licenses</a>. Third-party software notices are listed in THIRD_PARTY_NOTICES.md in the source repository.
        </p>
      </div>
    </Dialog>
  );
}

export function PreferencesDialog() {
  const p = usePrefs();
  const [budget, setBudget] = useState<number>(p.memoryBudgetMiB ?? Math.round(memoryBudget() / 1024 ** 2));
  const auto = p.memoryBudgetMiB === null;
  return (
    <Dialog
      open
      onClose={close}
      title="Preferences"
      footer={
        <>
          <Button
            variant="ghost"
            className="mr-auto"
            onClick={() => {
              p.reset();
              setBudget(Math.round(memoryBudget() / 1024 ** 2));
              void engine().call("init", { memoryBudget: memoryBudget() });
            }}
          >
            Restore defaults
          </Button>
          <Button variant="primary" onClick={close}>
            Done
          </Button>
        </>
      }
    >
      <div className="grid gap-4">
        <section className="grid gap-2">
          <h3 className="text-[11px] font-semibold uppercase tracking-wide text-muted">Recovery</h3>
          <Field label="Recovery snapshot every">
            <Select
              ariaLabel="Autosave interval"
              value={String(p.autosaveMinutes)}
              onChange={(v) => p.setPrefs({ autosaveMinutes: Number(v) })}
              options={[
                ["0", "Off"],
                ["1", "1 minute"],
                ["2", "2 minutes"],
                ["5", "5 minutes"],
                ["10", "10 minutes"],
              ]}
            />
          </Field>
          <Check label="Warn before leaving with unsaved changes" checked={p.warnOnUnload} onChange={(warnOnUnload) => p.setPrefs({ warnOnUnload })} />
          <p className="text-[11px] text-muted">Recovery snapshots of modified documents are stored in this browser's project library.</p>
        </section>
        <section className="grid gap-2">
          <h3 className="text-[11px] font-semibold uppercase tracking-wide text-muted">Performance</h3>
          <Check
            label="Automatic memory budget"
            checked={auto}
            onChange={(on) => {
              const mib = on ? null : budget;
              p.setPrefs({ memoryBudgetMiB: mib });
              void engine().call("init", { memoryBudget: memoryBudget(mib) });
            }}
          />
          <Field label="Memory budget">
            <NumberInput
              ariaLabel="Memory budget"
              className="w-28"
              disabled={auto}
              value={budget}
              min={256}
              max={3072}
              step={64}
              unit="MiB"
              onChange={(v) => {
                setBudget(v);
                p.setPrefs({ memoryBudgetMiB: v });
                void engine().call("init", { memoryBudget: memoryBudget(v) });
              }}
            />
          </Field>
          <p className="text-[11px] text-muted">The engine evicts render caches above this budget. Automatic uses about a third of device memory, up to {formatBytes(2.5 * 1024 ** 3)}.</p>
        </section>
        <section className="grid gap-2">
          <h3 className="text-[11px] font-semibold uppercase tracking-wide text-muted">Rendering</h3>
          <Field label="Viewport renderer">
            <Segmented<RendererPreference>
              ariaLabel="Viewport renderer"
              value={p.renderer}
              onChange={(renderer) => p.setPrefs({ renderer })}
              options={[
                { value: "auto", label: "WebGPU when available" },
                { value: "cpu", label: "CPU only" },
              ]}
            />
          </Field>
          <p className="text-[11px] text-muted">
            The WebGPU renderer composites and displays the canvas on the graphics card, and also runs blurs, sharpening, edge detection, the histogram and the navigator thumbnail there. Layer styles, other filters and exports use the CPU reference engine. Software WebGPU adapters are not used, because the CPU renderer is faster than them.
            {rendererOverride() && ` The page address currently forces “${rendererOverride()}”.`}
          </p>
        </section>
        <section className="grid gap-2">
          <h3 className="text-[11px] font-semibold uppercase tracking-wide text-muted">Color</h3>
          <Field label="Embedded profiles">
            <Segmented<ProfilePolicy>
              ariaLabel="Embedded color profiles"
              value={p.colorProfiles}
              onChange={(colorProfiles) => p.setPrefs({ colorProfiles })}
              options={[
                { value: "convert", label: "Convert" },
                { value: "keep", label: "Keep unmanaged" },
              ]}
            />
          </Field>
          <p className="text-[11px] text-muted">
            Applies to images opened or placed from now on whose profile is not one of the built-in working spaces (sRGB, Display P3, Adobe RGB, Rec. 2020, linear sRGB). Convert maps their colors into the smallest of those spaces that holds them, so they look as intended. Keep uses the pixel values unchanged, as if they were in the working space; an opened document keeps the profile, which Image ▸ Color Space can apply later. Profiles that reproduce a built-in space are always used as is.
          </p>
        </section>
        <section className="grid gap-2">
          <h3 className="text-[11px] font-semibold uppercase tracking-wide text-muted">Transparency</h3>
          <Field label="Grid size">
            <Segmented<string> ariaLabel="Checkerboard size" value={String(p.checkerSize)} onChange={(v) => p.setPrefs({ checkerSize: Number(v) as 4 | 8 | 16 })} options={[{ value: "4", label: "Small" }, { value: "8", label: "Medium" }, { value: "16", label: "Large" }]} />
          </Field>
          <Field label="Grid colors">
            <Segmented<CheckerTone> ariaLabel="Checkerboard colors" value={p.checkerTone} onChange={(checkerTone) => p.setPrefs({ checkerTone })} options={[{ value: "light", label: "Light" }, { value: "medium", label: "Medium" }, { value: "dark", label: "Dark" }]} />
          </Field>
        </section>
        {p.autosaveMinutes !== DEFAULT_PREFS.autosaveMinutes && p.autosaveMinutes === 0 && <p className="text-[11px] text-warning">With recovery snapshots off, a browser crash loses unsaved work.</p>}
      </div>
    </Dialog>
  );
}
