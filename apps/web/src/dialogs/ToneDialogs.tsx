// Match Color and Equalize, from Image ▸ Adjustments.

import type { ColorStats, Command, Filter } from "@rasterveil/wasm-bridge";
import { useEffect, useState } from "react";
import { engine } from "../engine/client";
import { runOn } from "../state/actions";
import { activeDoc, layerById, targetLabel, useDocs } from "../state/docs";
import { useUi } from "../state/ui";
import { Button, Check, Dialog, Field, Select, Slider } from "../ui/controls";
import { PreviewFooter, useDialogPreview } from "./EffectDialogs";

type MatchColorFilter = Extract<Filter, { type: "match-color" }>;

/** "none", "recorded" (statistics from an action) or an open document's id. */
type SourceChoice = "none" | "recorded" | `${number}`;

const ONE = { to: (v: number) => v * 100, from: (v: number) => v / 100, decimals: 0 };

export function MatchColorDialog({ initial }: { initial?: Filter }) {
  const d = activeDoc();
  const docs = useDocs((s) => s.docs);
  const start = initial?.type === "match-color" ? initial : null;
  const [source, setSource] = useState<SourceChoice>(start?.source ? "recorded" : "none");
  const [sourceLayer, setSourceLayer] = useState<string>("merged");
  const [useSourceSelection, setUseSourceSelection] = useState(true);
  const [stats, setStats] = useState<ColorStats | null>(start?.source ?? null);
  const [error, setError] = useState<string | null>(null);
  const [value, setValue] = useState<Omit<MatchColorFilter, "type" | "source">>({
    use_target_selection: start?.use_target_selection ?? true,
    luminance: start?.luminance ?? 1,
    intensity: start?.intensity ?? 1,
    fade: start?.fade ?? 0,
    neutralize: start?.neutralize ?? false,
  });
  const [preview, setPreview] = useState(true);
  const sourceDoc = source === "none" || source === "recorded" ? null : docs[Number(source)];

  const layer = d ? layerById(d.info, d.info.activeLayer) : null;
  const waiting = source !== "none" && !stats;
  const command: Command | null = d && (layer || d.target !== "pixels") && !waiting ? { cmd: "apply-filter", id: layer?.id ?? 0, target: d.target, filter: { type: "match-color", source: source === "none" ? null : stats, ...value } } : null;
  const p = useDialogPreview("Match Color", command, preview);

  // Measure the source when it changes, without the preview (the source may
  // be the target document).
  const sourceId = sourceDoc?.id ?? null;
  const { withoutPreview } = p;
  useEffect(() => {
    if (sourceId === null) {
      setStats(source === "recorded" ? (start?.source ?? null) : null);
      return;
    }
    let live = true;
    setStats(null);
    setError(null);
    void withoutPreview(async () => {
      try {
        const s = await engine().call("color-stats", { doc: sourceId, layer: sourceLayer === "merged" ? null : Number(sourceLayer), useSelection: useSourceSelection });
        if (live) setStats(s);
      } catch (e) {
        if (live) setError(e instanceof Error ? e.message : String(e));
      }
    });
    return () => {
      live = false;
    };
    // `withoutPreview` is recreated on every render.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [sourceId, source, sourceLayer, useSourceSelection]);

  if (!d) return null;
  const on = targetLabel(d);
  const set = (patch: Partial<typeof value>) => setValue((v) => ({ ...v, ...patch }));
  const otherLayers = sourceDoc ? sourceDoc.info.layers.filter((l) => l.kind === "raster") : [];
  return (
    <Dialog open modal={false} onClose={() => void p.cancel()} title={`Match Color${on ? ` (${on})` : ""}`} footer={<PreviewFooter preview={preview} setPreview={setPreview} onCancel={() => void p.cancel()} onApply={() => void p.apply()} disabled={!p.ready || !command} />}>
      <div className="grid gap-3">
        <p className="text-[11px] text-muted">
          Target: {d.info.name}
          {layer ? ` (${layer.name})` : ""}
        </p>
        <div className="-mb-1 mt-1 text-[11px] font-semibold uppercase tracking-wide text-muted">Image Options</div>
        <Slider label="Luminance" value={value.luminance} min={0.01} max={2} step={0.01} display={ONE} onChange={(luminance) => set({ luminance })} onCommit={(luminance) => set({ luminance })} />
        <Slider label="Color Intensity" value={value.intensity} min={0.01} max={2} step={0.01} display={ONE} onChange={(intensity) => set({ intensity })} onCommit={(intensity) => set({ intensity })} />
        <Slider label="Fade" value={value.fade} min={0} max={1} step={0.01} display={ONE} onChange={(fade) => set({ fade })} onCommit={(fade) => set({ fade })} />
        <Check label="Neutralize" checked={value.neutralize} onChange={(neutralize) => set({ neutralize })} />
        <div className="-mb-1 mt-1 text-[11px] font-semibold uppercase tracking-wide text-muted">Image Statistics</div>
        <Check label="Use selection in source to calculate colors" checked={useSourceSelection} onChange={setUseSourceSelection} />
        <Check label="Use selection in target to calculate adjustment" checked={value.use_target_selection} onChange={(use_target_selection) => set({ use_target_selection })} />
        <Field label="Source">
          <Select<SourceChoice>
            ariaLabel="Source"
            value={source}
            onChange={(s) => {
              setSource(s);
              setSourceLayer("merged");
            }}
            options={[["none", "None"] as const, ...(start?.source ? [["recorded", "Recorded statistics"] as const] : []), ...Object.values(docs).map((x) => [`${x.id}`, x.info.name] as const)]}
          />
        </Field>
        {sourceDoc && (
          <Field label="Layer">
            <Select ariaLabel="Source layer" value={sourceLayer} onChange={setSourceLayer} options={[["merged", "Merged"] as const, ...otherLayers.map((l) => [`${l.id}`, l.name] as const)]} />
          </Field>
        )}
        {error ? <p className="text-[11px] text-danger">{error}</p> : waiting && <p className="text-[11px] text-muted">Measuring the source…</p>}
        <p className="text-[11px] text-muted">With no source, Neutralize removes the target's color cast.</p>
      </div>
    </Dialog>
  );
}

export function EqualizeDialog() {
  const d = activeDoc();
  const [only, setOnly] = useState(true);
  const close = () => useUi.getState().closeDialog();
  if (!d) return null;
  const layer = layerById(d.info, d.info.activeLayer);
  return (
    <Dialog
      open
      onClose={close}
      title="Equalize"
      footer={
        <>
          <Button onClick={close}>Cancel</Button>
          <Button
            variant="primary"
            onClick={() => {
              close();
              void runOn(d.id, { cmd: "equalize", id: layer?.id ?? 0, target: d.target, selection_only: only });
            }}
          >
            OK
          </Button>
        </>
      }
    >
      <fieldset className="grid gap-2 text-xs text-fg">
        <label className="flex items-center gap-2">
          <input type="radio" name="equalize" checked={only} onChange={() => setOnly(true)} />
          Equalize selected area only
        </label>
        <label className="flex items-center gap-2">
          <input type="radio" name="equalize" checked={!only} onChange={() => setOnly(false)} />
          Equalize entire image based on selected area
        </label>
      </fieldset>
    </Dialog>
  );
}
