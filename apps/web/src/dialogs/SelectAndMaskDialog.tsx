import type { Command, RefineOptions, RefineOutput } from "@rasterveil/wasm-bridge";
import { useEffect, useRef, useState } from "react";
import { Preview } from "../state/actions";
import { activeDoc, activeLayer, useDocs, type SelectionView } from "../state/docs";
import { useUi } from "../state/ui";
import { Check, Dialog, Field, Select, Slider } from "../ui/controls";
import { PreviewFooter } from "./EffectDialogs";

type Settings = Required<RefineOptions>;

const DEFAULTS: Settings = {
  radius: 0,
  smooth: 0,
  feather: 0,
  contrast: 0,
  shiftEdge: 0,
  decontaminate: false,
  decontaminateAmount: 100,
  sampleAllLayers: false,
  output: "selection",
};

/** Settings of the last use in this session (as with "Remember Settings"). */
let remembered: { settings: Settings; view: SelectionView } = { settings: DEFAULTS, view: "overlay" };

const VIEWS: readonly (readonly [SelectionView, string])[] = [
  ["overlay", "Overlay"],
  ["on-black", "On Black"],
  ["on-white", "On White"],
  ["black-white", "Black & White"],
  ["marching-ants", "Marching Ants"],
  ["on-layers", "On Layers"],
];

const PIXEL_KINDS = new Set(["raster", "text", "shape", "smart-object"]);

/**
 * Select ▸ Select and Mask: edge refinement by matting, global
 * refinements, color decontamination and output, with a live preview.
 */
export function SelectAndMaskDialog() {
  const d = activeDoc();
  const doc = d?.id ?? null;
  const layer = d ? activeLayer(d.info) : null;
  const hasPixels = !!layer && PIXEL_KINDS.has(layer.kind);
  const [s, setS] = useState<Settings>(remembered.settings);
  const [view, setView] = useState<SelectionView>(remembered.view);
  const set = (patch: Partial<Settings>) => setS((v) => ({ ...v, ...patch }));

  // Outputs the active layer allows; decontamination needs a new layer.
  const outputs: (readonly [RefineOutput, string])[] = [
    ...(!s.decontaminate ? ([["selection", "Selection"]] as const) : []),
    ...(layer && !s.decontaminate ? ([["layer-mask", "Layer Mask"]] as const) : []),
    ...(hasPixels ? ([["new-layer", "New Layer"], ["new-layer-with-mask", "New Layer with Layer Mask"]] as const) : []),
  ];
  const decontaminate = s.decontaminate && hasPixels;
  // As in common editors, decontamination switches to a new layer with a mask.
  const output = outputs.some(([o]) => o === s.output) ? s.output : decontaminate ? "new-layer-with-mask" : (outputs[0]?.[0] ?? "selection");
  const command = (out: RefineOutput): Command => ({
    cmd: "select-and-mask",
    layer: layer?.id ?? null,
    options: {
      ...s,
      output: out,
      // Colors only change on layer outputs; selection previews leave them.
      decontaminate: decontaminate && (out === "new-layer" || out === "new-layer-with-mask"),
      sampleAllLayers: s.sampleAllLayers || !hasPixels,
    },
  });
  // The views draw the refined selection; "On Layers" previews the output itself.
  const previewCommand = command(view === "on-layers" ? output : "selection");

  const preview = useRef<Preview | null>(null);
  const done = useRef(false);
  const [ready, setReady] = useState(false);
  useEffect(() => {
    let p: Preview;
    try {
      p = new Preview("Select and Mask", true);
    } catch {
      return;
    }
    preview.current = p;
    void p.begin().then(setReady);
    return () => {
      if (!done.current) void p.cancel();
    };
  }, []);
  const key = JSON.stringify(previewCommand);
  useEffect(() => {
    if (ready) preview.current?.update(previewCommand);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [key, ready]);
  useEffect(() => {
    if (doc === null) return;
    useDocs.getState().patch(doc, { selectionView: view });
    return () => useDocs.getState().patch(doc, { selectionView: null });
  }, [doc, view]);

  const finish = async (apply: boolean) => {
    const p = preview.current;
    done.current = true;
    useUi.getState().closeDialog();
    if (!p) return;
    if (!apply) return p.cancel();
    remembered = { settings: { ...s, output }, view };
    p.update(command(output));
    await p.commit();
  };

  if (!d) return null;
  return (
    <Dialog
      open
      modal={false}
      onClose={() => void finish(false)}
      title="Select and Mask"
      footer={<PreviewFooter onCancel={() => void finish(false)} onApply={() => void finish(true)} disabled={!ready} />}
    >
      <div className="grid gap-3">
        <Field label="View">
          <Select ariaLabel="View" value={view} onChange={setView} options={VIEWS} />
        </Field>
        <Section title="Edge Detection">
          <Slider label="Radius" value={s.radius} min={0} max={250} step={1} unit="px" onChange={(radius) => set({ radius })} />
        </Section>
        <Section title="Global Refinements">
          <Slider label="Smooth" value={s.smooth} min={0} max={100} step={1} onChange={(smooth) => set({ smooth })} />
          <Slider label="Feather" value={s.feather} min={0} max={250} step={0.1} decimals={1} unit="px" onChange={(feather) => set({ feather })} />
          <Slider label="Contrast" value={s.contrast} min={0} max={100} step={1} unit="%" onChange={(contrast) => set({ contrast })} />
          <Slider label="Shift Edge" value={s.shiftEdge} min={-100} max={100} step={1} unit="%" onChange={(shiftEdge) => set({ shiftEdge })} />
        </Section>
        <Section title="Output Settings">
          <Check
            label="Decontaminate Colors"
            checked={s.decontaminate && hasPixels}
            disabled={!hasPixels}
            title={hasPixels ? undefined : "Needs a layer with pixels"}
            onChange={(decontaminate) => set({ decontaminate })}
          />
          {s.decontaminate && hasPixels && (
            <Slider label="Amount" value={s.decontaminateAmount} min={0} max={100} step={1} unit="%" onChange={(decontaminateAmount) => set({ decontaminateAmount })} />
          )}
          <Field label="Output To">
            <Select ariaLabel="Output To" value={output} onChange={(o) => set({ output: o })} options={outputs} />
          </Field>
        </Section>
        <Check
          label="Sample All Layers"
          checked={s.sampleAllLayers || !hasPixels}
          disabled={!hasPixels}
          title="Refine against the merged image instead of the active layer"
          onChange={(sampleAllLayers) => set({ sampleAllLayers })}
        />
      </div>
    </Dialog>
  );
}

function Section({ title, children }: { title: string; children: React.ReactNode }) {
  return (
    <fieldset className="grid gap-2 border-t border-line pt-2">
      <legend className="pr-2 text-[11px] font-medium uppercase tracking-wide text-muted">{title}</legend>
      {children}
    </fieldset>
  );
}
