import { useEffect, useRef, useState } from "react";
import { engine } from "../engine/client";
import { addAsset, presetOf, tipCoverage, useBrushes } from "../state/brushes";
import { activeDoc } from "../state/docs";
import { useTools, type BrushOptions } from "../state/tools";
import { notifyError, useUi } from "../state/ui";
import { brushKey } from "../tools/paint";
import { Button, Dialog, Field } from "../ui/controls";

const close = () => useUi.getState().closeDialog();
const inputClass = "w-56 rounded border border-line bg-input px-2 py-0.5 text-xs text-fg outline-none focus:border-accent";

/** Largest tip and pattern sides the engine accepts. */
const MAX_SIDE = { brush: 5000, pattern: 4096 } as const;

function NameField({ value, onChange, onEnter }: { value: string; onChange: (v: string) => void; onEnter: () => void }) {
  return (
    <Field label="Name">
      <input
        aria-label="Name"
        value={value}
        maxLength={120}
        autoFocus
        onChange={(e) => onChange(e.currentTarget.value)}
        onKeyDown={(e) => {
          e.stopPropagation();
          if (e.key === "Enter") onEnter();
        }}
        className={inputClass}
      />
    </Field>
  );
}

function nextName(prefix: string, taken: string[]): string {
  for (let i = 1; ; i++) if (!taken.includes(`${prefix} ${i}`)) return `${prefix} ${i}`;
}

interface Grab {
  width: number;
  height: number;
  rgba: Uint8Array<ArrayBuffer>;
}

/** The brush options Define Brush Preset starts from: the active painting tool's, or the Brush's. */
function currentBrush(): BrushOptions {
  const t = useTools.getState();
  return t.options[brushKey(t.tool) ?? "brush"];
}

/**
 * Edit ▸ Define Brush Preset / Define Pattern: the merged image inside the
 * selection (or the whole canvas) becomes a tip or a pattern.
 */
export function DefineAssetDialog({ kind }: { kind: "brush" | "pattern" }) {
  const presets = useBrushes((s) => s.presets);
  const patterns = useBrushes((s) => s.patterns);
  const [name, setName] = useState(() => (kind === "brush" ? nextName("Sampled Brush", presets.map((p) => p.name)) : nextName("Pattern", patterns.map((p) => p.name))));
  const [grab, setGrab] = useState<Grab | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);
  const canvas = useRef<HTMLCanvasElement>(null);

  useEffect(() => {
    const d = activeDoc();
    if (!d) return;
    let cancelled = false;
    engine()
      .call("selection-pixels", { doc: d.id, maxSide: MAX_SIDE[kind] })
      .then(({ rect, rgba }) => {
        if (cancelled) return;
        if (kind === "brush" && tipCoverage(rgba).every((v) => v === 0)) {
          setError("The area has nothing a brush could paint: Define Brush Preset uses dark, opaque pixels.");
          return;
        }
        setGrab({ width: rect.w, height: rect.h, rgba });
      })
      .catch((e: unknown) => {
        if (!cancelled) setError(e instanceof Error ? e.message : String(e));
      });
    return () => {
      cancelled = true;
    };
  }, [kind]);

  useEffect(() => {
    const c = canvas.current;
    if (!c || !grab) return;
    c.width = grab.width;
    c.height = grab.height;
    let rgba = grab.rgba;
    if (kind === "brush") {
      // Show the tip as it paints: coverage in black on white.
      const cov = tipCoverage(grab.rgba);
      rgba = new Uint8Array(cov.length * 4);
      cov.forEach((v, i) => rgba.set([255 - v, 255 - v, 255 - v, 255], i * 4));
    }
    c.getContext("2d")?.putImageData(new ImageData(new Uint8ClampedArray(rgba.buffer, rgba.byteOffset, rgba.byteLength), grab.width, grab.height), 0, 0);
  }, [grab, kind]);

  const ok = async () => {
    if (!grab || saving) return;
    setSaving(true);
    const label = name.trim() || (kind === "brush" ? "Sampled Brush" : "Pattern");
    try {
      if (kind === "brush") {
        const tip = await addAsset("brush-tip", label, grab.width, grab.height, tipCoverage(grab.rgba));
        const base = presetOf(currentBrush());
        useBrushes.getState().addPreset(label, {
          ...base,
          size: Math.min(2500, Math.max(grab.width, grab.height)),
          hardness: 1,
          roundness: 1,
          angle: 0,
          engine: { ...base.engine, tip: tip.key, tipName: label, flipX: false, flipY: false },
        });
        useUi.getState().notify("info", `Brush preset “${label}” added to the Brushes panel.`);
      } else {
        await addAsset("pattern", label, grab.width, grab.height, grab.rgba);
        useUi.getState().notify("info", `Pattern “${label}” defined.`);
      }
      close();
    } catch (e) {
      notifyError(e);
      setSaving(false);
    }
  };

  const title = kind === "brush" ? "Brush Name" : "Pattern Name";
  return (
    <Dialog
      open
      onClose={close}
      title={title}
      footer={
        <>
          <Button onClick={close}>Cancel</Button>
          <Button variant="primary" onClick={() => void ok()} disabled={!grab || saving}>
            OK
          </Button>
        </>
      }
    >
      <div className="flex items-start gap-3">
        <div className="flex h-24 w-24 shrink-0 items-center justify-center overflow-hidden rounded border border-line bg-[repeating-conic-gradient(#ccc_0_25%,#fff_0_50%)] bg-[length:12px_12px]">
          {grab && <canvas ref={canvas} aria-label="Preview" className="max-h-full max-w-full object-contain" />}
        </div>
        <div className="grid gap-2">
          <NameField value={name} onChange={setName} onEnter={() => void ok()} />
          {grab && (
            <p className="text-[11px] text-muted">
              {grab.width} × {grab.height} px
            </p>
          )}
          {error && (
            <p role="alert" className="max-w-64 text-[11px] text-danger">
              {error}
            </p>
          )}
        </div>
      </div>
    </Dialog>
  );
}

export function RenameAssetDialog({ kind, id }: { kind: "preset" | "pattern"; id: string }) {
  const current = useBrushes((s) => (kind === "preset" ? s.presets.find((p) => p.id === id)?.name : s.patterns.find((p) => p.key === id)?.name));
  const [name, setName] = useState(current ?? "");
  const ok = () => {
    const n = name.trim();
    if (n) {
      if (kind === "preset") useBrushes.getState().renamePreset(id, n);
      else useBrushes.getState().renamePattern(id, n);
    }
    close();
  };
  if (current === undefined) return null;
  return (
    <Dialog
      open
      onClose={close}
      title={kind === "preset" ? "Rename Brush" : "Rename Pattern"}
      footer={
        <>
          <Button onClick={close}>Cancel</Button>
          <Button variant="primary" onClick={ok}>
            OK
          </Button>
        </>
      }
    >
      <NameField value={name} onChange={setName} onEnter={ok} />
    </Dialog>
  );
}
