import { BLEND_MODES, type Adjustment, type BlendMode, type Command, type CombineMode, type ContentAwareFillOptions, type Filter, type LayerEffect, type Resample, type Rgba, type SmartFilter, type StrokeLocation } from "@rasterveil/wasm-bridge";
import { PatternPicker } from "../panels/BrushPanels";
import { useBrushes } from "../state/brushes";
import { ArrowDown, ArrowUp, Plus, Trash } from "lucide-react";
import { useEffect, useRef, useState } from "react";
import { rgb3, sampledColors, toCss } from "../lib/color";
import { setCanvasPick } from "../canvas/pick";
import { engine } from "../engine/client";
import { adjustmentDef, filterDef, FILTERS, SHADOWS_HIGHLIGHTS, type FilterColors, type FilterDef, type Param } from "../menus/catalog";
import { BLEND_OPTIONS } from "../panels/OptionsBar";
import { Preview } from "../state/actions";
import { activeDoc, isPlaneTarget, layerById, targetLabel, useActiveDoc } from "../state/docs";
import { useTools } from "../state/tools";
import { useUi } from "../state/ui";
import { ColorPicker } from "../ui/ColorPicker";
import { Button, Check, cx, Dialog, Field, NumberInput, Segmented, Select, Slider } from "../ui/controls";
import { CAMERA_RAW_DEFAULTS, CameraRawPanels, cameraRawFilter, cameraRawSettings } from "./CameraRawPanels";
import { AdjustmentEditor, gradientCss, GRADIENT_PRESETS, ParamEditor } from "./editors";

const close = () => useUi.getState().closeDialog();

/**
 * Runs a dialog's command as a live preview while the dialog is open.
 * Returns `apply` (commit) and `cancel`; unmounting without either cancels.
 */
export function useDialogPreview(label: string, command: Command | null, enabled: boolean) {
  const preview = useRef<Preview | null>(null);
  const done = useRef(false);
  const [ready, setReady] = useState(false);
  // Bumped to apply the current command again after `withoutPreview`.
  const [again, setAgain] = useState(0);
  useEffect(() => {
    let p: Preview;
    try {
      p = new Preview(label);
    } catch {
      return;
    }
    preview.current = p;
    void p.begin().then(setReady);
    return () => {
      if (!done.current) void p.cancel();
    };
    // The session lives as long as the dialog.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);
  const key = JSON.stringify(command);
  useEffect(() => {
    const p = preview.current;
    if (!ready || !p) return;
    if (enabled && command) p.update(command);
    else p.reset();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [key, enabled, ready, again]);
  return {
    ready,
    /** Runs `f` on the document as it was before the preview (to sample it). */
    withoutPreview: async (f: () => Promise<void>) => {
      const p = preview.current;
      if (p) {
        p.reset();
        await p.idle();
      }
      try {
        await f();
      } finally {
        setAgain((n) => n + 1);
      }
    },
    apply: async () => {
      const p = preview.current;
      if (!p || !command) return;
      done.current = true;
      close();
      if (!enabled) p.update(command);
      await p.commit();
    },
    cancel: async () => {
      done.current = true;
      close();
      await preview.current?.cancel();
    },
  };
}

export function PreviewFooter({ onCancel, onApply, disabled, preview, setPreview }: { onCancel: () => void; onApply: () => void; disabled?: boolean; preview?: boolean; setPreview?: (v: boolean) => void }) {
  return (
    <>
      {setPreview && (
        <span className="mr-auto">
          <Check label="Preview" checked={!!preview} onChange={setPreview} />
        </span>
      )}
      <Button onClick={onCancel}>Cancel</Button>
      <Button variant="primary" disabled={disabled} onClick={onApply}>
        OK
      </Button>
    </>
  );
}

// ------------------------------------------------------------------ filters

function centerParams(def: FilterDef): Param[] {
  return def.centered
    ? [
        { kind: "number", path: "center.0", label: "Center X", min: 0, max: 1e5, step: 1, unit: "px" },
        { kind: "number", path: "center.1", label: "Center Y", min: 0, max: 1e5, step: 1, unit: "px" },
      ]
    : [];
}

/** The foreground and background colors, for filters that render with them. */
export function filterColors(): FilterColors {
  const t = useTools.getState();
  return { foreground: rgb3(t.foreground), background: rgb3(t.background) };
}

const MAX_PINS = 32;
type Rgb = [number, number, number];

/**
 * Lets a filter dialog place its center (or Field Blur's pins) by clicking
 * and dragging on the canvas, or sample Replace Color's colors.
 */
function useFilterPoints(def: FilterDef | undefined, value: Filter | null, setValue: (f: (v: Filter | null) => Filter | null) => void, withoutPreview: (f: () => Promise<void>) => Promise<void>) {
  const pins = value?.type === "field-blur" ? value.pins : null;
  const center = value && "center" in value && def?.centered ? value.center : null;
  const sampling = value?.type === "replace-color";
  const key = JSON.stringify(pins ?? center ?? sampling);
  useEffect(() => {
    if (sampling) {
      setCanvasPick({
        marks: [],
        place: (p, keys) => {
          const d = activeDoc();
          if (!d) return null;
          // Sample the layer as it is without the preview.
          void withoutPreview(async () => {
            const [r, g, b, a] = await engine().call("sample-color", { doc: d.id, x: Math.floor(p.x), y: Math.floor(p.y), radius: 0, merged: false, layer: d.info.activeLayer });
            if (a <= 0) return;
            setValue((v) => (v?.type === "replace-color" ? { ...v, colors: sampledColors(v.colors, [r, g, b], keys) } : v));
          });
          return null;
        },
        move: () => undefined,
      });
    } else if (pins) {
      setCanvasPick({
        marks: pins.map((p) => ({ x: p.x, y: p.y })),
        place: () => (pins.length < MAX_PINS ? pins.length : null),
        move: (i, p) =>
          setValue((v) => {
            if (v?.type !== "field-blur") return v;
            const next = [...v.pins];
            next[i] = { x: Math.round(p.x), y: Math.round(p.y), blur: next[i]?.blur ?? next[next.length - 1]?.blur ?? 15 };
            return { ...v, pins: next };
          }),
      });
    } else if (center) {
      setCanvasPick({
        marks: [{ x: center[0], y: center[1] }],
        place: () => 0,
        move: (_i, p) => setValue((v) => (v && "center" in v ? ({ ...v, center: [Math.round(p.x), Math.round(p.y)] } as Filter) : v)),
      });
    } else {
      return;
    }
    return () => setCanvasPick(null);
    // The points are in `key`.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [key]);
}

export function FilterDialog({ filter, initial }: { filter: string; initial?: Filter }) {
  const d = activeDoc();
  const def = filterDef(filter);
  const layer = d ? layerById(d.info, d.info.activeLayer) : null;
  const [value, setValue] = useState<Filter | null>(() => (def && d ? (initial?.type === def.type ? structuredClone(initial) : def.make(d.info.width, d.info.height, filterColors())) : null));
  const [preview, setPreview] = useState(true);
  const plane = !!d && isPlaneTarget(d.target);
  const smart = layer?.kind === "smart-object" && !plane;
  const command: Command | null =
    value && d && (layer || plane)
      ? smart && layer
        ? { cmd: "set-smart-filters", id: layer.id, filters: [...(layer.smart?.filters ?? []), { filter: value, enabled: true, opacity: 1, blend_mode: "normal" }] }
        : { cmd: "apply-filter", id: layer?.id ?? 0, target: d.target, filter: value }
      : null;
  const p = useDialogPreview(def?.label ?? "Filter", command, preview);
  useFilterPoints(def, value, setValue, p.withoutPreview);
  if (!def || !value || !d || !(layer || plane)) return null;
  const on = targetLabel(d);
  const params = [...(def.dynamic ? def.dynamic(d.info, value, def.params) : def.params), ...centerParams(def).map((x) => (x.kind === "number" ? { ...x, max: x.path.endsWith(".0") ? d.info.width : d.info.height } : x))];
  return (
    <Dialog open modal={false} onClose={() => void p.cancel()} title={`${def.label}${smart ? " (smart filter)" : on ? ` (${on})` : ""}`} footer={<PreviewFooter preview={preview} setPreview={setPreview} onCancel={() => void p.cancel()} onApply={() => void p.apply()} disabled={!p.ready} />}>
      {params.length ? <ParamEditor params={params} value={value} onChange={(v) => setValue(def.normalize ? def.normalize(v, d.info) : v)} /> : <p className="text-xs text-muted">This filter has no settings.</p>}
      {def.centered && <p className="mt-3 text-[11px] text-muted">Click or drag on the image to move the center.</p>}
      {d.info.selection.active && d.target !== "selection" && <p className="mt-3 text-[11px] text-muted">Applied inside the selection.</p>}
    </Dialog>
  );
}

// ------------------------------------------------------------------ adjustments

export function AdjustmentDialog({ adjustment, asLayer, initial }: { adjustment: string; asLayer: boolean; initial?: Adjustment }) {
  const d = activeDoc();
  const def = adjustmentDef(adjustment);
  const layer = d ? layerById(d.info, d.info.activeLayer) : null;
  const [value, setValue] = useState<Adjustment | null>(() => (initial && initial.type === def?.type ? structuredClone(initial) : (def?.make() ?? null)));
  const [preview, setPreview] = useState(true);
  const plane = !!d && isPlaneTarget(d.target);
  const command: Command | null = value && d ? (asLayer ? { cmd: "add-adjustment-layer", adjustment: value, above: d.info.activeLayer } : layer || plane ? { cmd: "apply-adjustment", id: layer?.id ?? 0, target: d.target, adjustment: value } : null) : null;
  const p = useDialogPreview(asLayer ? `New ${def?.label ?? "Adjustment"} Layer` : (def?.label ?? "Adjustment"), command, preview || asLayer);
  if (!def || !value || !d) return null;
  return (
    <Dialog
      open
      modal={false}
      onClose={() => void p.cancel()}
      title={asLayer ? `New Adjustment Layer: ${def.label}` : `${def.label}${targetLabel(d) ? ` (${targetLabel(d)})` : ""}`}
      footer={<PreviewFooter preview={preview} setPreview={asLayer ? undefined : setPreview} onCancel={() => void p.cancel()} onApply={() => void p.apply()} disabled={!p.ready || (!asLayer && !layer && !plane)} />}
    >
      <AdjustmentEditor value={value} params={def.params} custom={def.custom} onChange={(v) => setValue(v)} auto={!asLayer && (plane || layer?.kind === "raster") ? { doc: d.id, layer: layer?.id ?? 0, target: d.target, withoutPreview: p.withoutPreview } : undefined} />
      {asLayer && <p className="mt-3 text-[11px] text-muted">Adjustment layers stay editable in the Properties panel.</p>}
    </Dialog>
  );
}

// ------------------------------------------------------------------ layer style

const EFFECTS: { type: LayerEffect["type"]; label: string; make: () => LayerEffect }[] = [
  { type: "drop-shadow", label: "Drop Shadow", make: () => ({ type: "drop-shadow", enabled: true, color: [0, 0, 0], opacity: 0.75, blend_mode: "multiply", angle: 120, distance: 8, spread: 0, size: 10 }) },
  { type: "inner-shadow", label: "Inner Shadow", make: () => ({ type: "inner-shadow", enabled: true, color: [0, 0, 0], opacity: 0.75, blend_mode: "multiply", angle: 120, distance: 5, choke: 0, size: 5 }) },
  { type: "outer-glow", label: "Outer Glow", make: () => ({ type: "outer-glow", enabled: true, color: [1, 1, 0.75], opacity: 0.75, blend_mode: "screen", spread: 0, size: 10 }) },
  { type: "inner-glow", label: "Inner Glow", make: () => ({ type: "inner-glow", enabled: true, color: [1, 1, 0.75], opacity: 0.75, blend_mode: "screen", choke: 0, size: 10 }) },
  { type: "bevel-emboss", label: "Bevel & Emboss", make: () => ({ type: "bevel-emboss", enabled: true, depth: 1, size: 5, angle: 120, altitude: 30, highlight_color: [1, 1, 1], highlight_opacity: 0.75, shadow_color: [0, 0, 0], shadow_opacity: 0.75 }) },
  { type: "satin", label: "Satin", make: () => ({ type: "satin", enabled: true, color: [0, 0, 0], opacity: 0.5, blend_mode: "multiply", angle: 19, distance: 11, size: 14, invert: true }) },
  { type: "color-overlay", label: "Color Overlay", make: () => ({ type: "color-overlay", enabled: true, color: [1, 0, 0], opacity: 1, blend_mode: "normal" }) },
  { type: "gradient-overlay", label: "Gradient Overlay", make: () => ({ type: "gradient-overlay", enabled: true, gradient: GRADIENT_PRESETS[0]?.gradient ?? { color_stops: [], opacity_stops: [] }, shape: "linear", angle: 90, opacity: 1, blend_mode: "normal", reverse: false }) },
  { type: "stroke", label: "Stroke", make: () => ({ type: "stroke", enabled: true, color: [0, 0, 0], opacity: 1, blend_mode: "normal", size: 3, position: "outside" }) },
];

const opacity = (path: string, label = "Opacity"): Param => ({ kind: "number", path, label, min: 0, max: 1, step: 0.01, display: "percent", unit: "%" });
const pxp = (path: string, label: string, max = 250): Param => ({ kind: "number", path, label, min: 0, max, step: 1, unit: "px" });
const angle = (path = "angle", label = "Angle"): Param => ({ kind: "number", path, label, min: -180, max: 180, step: 1, unit: "°" });
const blend: Param = { kind: "select", path: "blend_mode", label: "Blend mode", options: BLEND_MODES.map((m) => [m, BLEND_OPTIONS.find(([v]) => v === m)?.[1] ?? m] as const) };
const color = (path = "color", label = "Color"): Param => ({ kind: "color", path, label });

const EFFECT_PARAMS: Record<LayerEffect["type"], Param[]> = {
  "drop-shadow": [blend, opacity("opacity"), angle(), pxp("distance", "Distance", 1000), opacity("spread", "Spread"), pxp("size", "Size"), color()],
  "inner-shadow": [blend, opacity("opacity"), angle(), pxp("distance", "Distance", 1000), opacity("choke", "Choke"), pxp("size", "Size"), color()],
  "outer-glow": [blend, opacity("opacity"), opacity("spread", "Spread"), pxp("size", "Size"), color()],
  "inner-glow": [blend, opacity("opacity"), opacity("choke", "Choke"), pxp("size", "Size"), color()],
  "bevel-emboss": [
    { kind: "number", path: "depth", label: "Depth", min: 0.01, max: 10, step: 0.01, decimals: 2 },
    pxp("size", "Size"),
    angle(),
    { kind: "number", path: "altitude", label: "Altitude", min: 0, max: 90, step: 1, unit: "°" },
    opacity("highlight_opacity", "Highlight opacity"),
    color("highlight_color", "Highlight color"),
    opacity("shadow_opacity", "Shadow opacity"),
    color("shadow_color", "Shadow color"),
  ],
  satin: [blend, opacity("opacity"), angle(), pxp("distance", "Distance"), pxp("size", "Size"), { kind: "bool", path: "invert", label: "Invert" }, color()],
  "color-overlay": [blend, opacity("opacity"), color()],
  "gradient-overlay": [
    blend,
    opacity("opacity"),
    { kind: "select", path: "shape", label: "Style", options: [["linear", "Linear"], ["radial", "Radial"], ["angle", "Angle"], ["reflected", "Reflected"], ["diamond", "Diamond"]] },
    angle(),
    { kind: "bool", path: "reverse", label: "Reverse" },
  ],
  stroke: [pxp("size", "Size", 250), { kind: "select", path: "position", label: "Position", options: [["outside", "Outside"], ["inside", "Inside"], ["center", "Center"]] }, blend, opacity("opacity"), color()],
};

export function LayerStyleDialog({ layer: id }: { layer: number }) {
  const d = activeDoc();
  const layer = d ? layerById(d.info, id) : null;
  const [effects, setEffects] = useState<LayerEffect[]>(() => layer?.effects ?? []);
  const [enabled, setEnabled] = useState(layer?.effectsEnabled ?? true);
  const [sel, setSel] = useState<LayerEffect["type"]>(() => layer?.effects[0]?.type ?? "drop-shadow");
  const p = useDialogPreview("Layer Style", layer ? { cmd: "set-effects", id: layer.id, effects, enabled } : null, true);
  if (!layer) return null;
  const current = effects.find((e) => e.type === sel);
  const toggle = (type: LayerEffect["type"], on: boolean) => {
    const existing = effects.find((e) => e.type === type);
    if (existing) setEffects(effects.map((e) => (e.type === type ? { ...e, enabled: on } : e)));
    else if (on) {
      const def = EFFECTS.find((e) => e.type === type);
      if (def) setEffects([...effects, def.make()]);
    }
    setSel(type);
  };
  return (
    <Dialog open modal={false} width="w-[36rem]" onClose={() => void p.cancel()} title={`Layer Style — ${layer.name}`} footer={<PreviewFooter onCancel={() => void p.cancel()} onApply={() => void p.apply()} disabled={!p.ready} />}>
      <div className="grid grid-cols-[11rem_1fr] gap-4">
        <ul className="grid content-start gap-0.5" aria-label="Effects">
          {EFFECTS.map((e) => {
            const fx = effects.find((x) => x.type === e.type);
            return (
              <li key={e.type} className={cx("flex items-center gap-2 rounded px-1.5 py-1", sel === e.type ? "bg-accent/25" : "hover:bg-hover")}>
                <input type="checkbox" aria-label={`Enable ${e.label}`} className="accent-accent" checked={!!fx?.enabled} onChange={(ev) => toggle(e.type, ev.currentTarget.checked)} />
                <button type="button" className="flex-1 text-left text-xs" onClick={() => setSel(e.type)}>
                  {e.label}
                </button>
              </li>
            );
          })}
          <li className="mt-2 border-t border-line pt-2">
            <Check label="Show effects" checked={enabled} onChange={setEnabled} />
          </li>
        </ul>
        <div className="min-h-[18rem]">
          {current ? (
            <>
              <ParamEditor params={EFFECT_PARAMS[current.type]} value={current} onChange={(v) => setEffects(effects.map((e) => (e.type === v.type ? v : e)))} />
              {current.type === "gradient-overlay" && (
                <div className="mt-3 grid grid-cols-2 gap-1.5">
                  {GRADIENT_PRESETS.map((g) => (
                    <button key={g.label} type="button" className="rounded border border-line p-1 text-left text-[11px] hover:border-accent" onClick={() => setEffects(effects.map((e) => (e.type === "gradient-overlay" ? { ...e, gradient: g.gradient } : e)))}>
                      <span className="mb-1 block h-3 rounded-sm" style={{ background: gradientCss(g.gradient) }} />
                      {g.label}
                    </button>
                  ))}
                </div>
              )}
              <Button className="mt-3" variant="ghost" onClick={() => setEffects(effects.filter((e) => e.type !== current.type))}>
                <Trash size={12} /> Remove effect
              </Button>
            </>
          ) : (
            <p className="text-xs text-muted">Tick an effect on the left to add it.</p>
          )}
        </div>
      </div>
    </Dialog>
  );
}

// ------------------------------------------------------------------ selection

const MODIFY = {
  feather: { label: "Feather Selection", field: "Feather radius", key: "radius", min: 0.1, max: 1000, decimals: 1, def: 5 },
  expand: { label: "Expand Selection", field: "Expand by", key: "pixels", min: 1, max: 500, decimals: 0, def: 5 },
  contract: { label: "Contract Selection", field: "Contract by", key: "pixels", min: 1, max: 500, decimals: 0, def: 5 },
  border: { label: "Border Selection", field: "Width", key: "width", min: 1, max: 500, decimals: 0, def: 10 },
  smooth: { label: "Smooth Selection", field: "Sample radius", key: "radius", min: 1, max: 500, decimals: 0, def: 5 },
} as const;

export function ModifySelectionDialog({ op }: { op: keyof typeof MODIFY }) {
  const m = MODIFY[op];
  const [v, setV] = useState<number>(m.def);
  const p = useDialogPreview(m.label.replace(" Selection", ""), { cmd: "modify-selection", op: { type: op, [m.key]: v } as never }, true);
  return (
    <Dialog open modal={false} onClose={() => void p.cancel()} title={m.label} footer={<PreviewFooter onCancel={() => void p.cancel()} onApply={() => void p.apply()} disabled={!p.ready} />}>
      <Field label={m.field}>
        <NumberInput ariaLabel={m.field} className="w-24" value={v} min={m.min} max={m.max} decimals={m.decimals} unit="px" onChange={setV} />
      </Field>
    </Dialog>
  );
}

export function ColorRangeDialog() {
  const fg = useTools((s) => s.foreground);
  const [c, setC] = useState<Rgba>(fg);
  const [fuzz, setFuzz] = useState(0.2);
  const [mode, setMode] = useState<CombineMode>("replace");
  // The engine takes the color in 0–255 and fuzziness in 8-bit levels.
  const p = useDialogPreview("Color Range", { cmd: "color-range", color: rgb3(c).map((v) => Math.round(v * 255)) as Rgb, fuzziness: fuzz * 200, mode }, true);
  return (
    <Dialog open modal={false} onClose={() => void p.cancel()} title="Color Range" footer={<PreviewFooter onCancel={() => void p.cancel()} onApply={() => void p.apply()} disabled={!p.ready} />}>
      <div className="grid gap-3">
        <p className="text-[11px] text-muted">Selects pixels similar to the sampled color across the composite image. Starts from the foreground color; use the Eyedropper tool beforehand to sample.</p>
        <ColorPicker value={c} onChange={(x) => setC(x)} />
        <Slider label="Fuzziness" value={fuzz} min={0} max={1} step={0.005} display={{ to: (v) => v * 200, from: (v) => v / 200 }} onChange={setFuzz} onCommit={setFuzz} />
        <Field label="Mode">
          <Select ariaLabel="Mode" value={mode} onChange={setMode} options={[["replace", "New selection"], ["add", "Add"], ["subtract", "Subtract"], ["intersect", "Intersect"]]} />
        </Field>
      </div>
    </Dialog>
  );
}

// ------------------------------------------------------------------ fill & stroke

type FillSource = "foreground" | "background" | "color" | "pattern" | "white" | "black" | "50-gray" | "content-aware" | "repair";

export function FillDialog({ initial }: { initial?: "content-aware" }) {
  const d = activeDoc();
  const t = useTools();
  const [source, setSource] = useState<FillSource>(initial ?? "foreground");
  const [caf, setCaf] = useState<Required<ContentAwareFillOptions>>({ sampling: "around", sample_all_layers: false, new_layer: false, seed: 0 });
  const [custom, setCustom] = useState<Rgba>(t.foreground);
  const [op, setOp] = useState(1);
  const [mode, setMode] = useState<BlendMode>("normal");
  const [preserve, setPreserve] = useState(false);
  const [pattern, setPattern] = useState<{ key: string; name: string } | null>(() => {
    const p = useBrushes.getState().patterns[0];
    return p ? { key: p.key, name: p.name } : null;
  });
  const layer = d ? layerById(d.info, d.info.activeLayer) : null;
  const plane = !!d && isPlaneTarget(d.target);
  const color = source === "foreground" ? t.foreground : source === "background" ? t.background : source === "white" ? { r: 1, g: 1, b: 1, a: 1 } : source === "black" ? { r: 0, g: 0, b: 0, a: 1 } : source === "50-gray" ? { r: 0.5, g: 0.5, b: 0.5, a: 1 } : custom;
  const command: Command | null =
    !d || !(layer || plane)
      ? null
      : layer && !plane && source === "repair"
        ? { cmd: "repair", id: layer.id }
        : layer && !plane && source === "content-aware"
          ? { cmd: "content-aware-fill", id: layer.id, options: caf }
          : source === "pattern" && !pattern
            ? null
            : { cmd: "fill", id: layer?.id ?? 0, target: d.target, source: source === "pattern" && pattern ? { type: "pattern", id: pattern.key } : { type: "color", color }, options: { opacity: op, blend_mode: mode, preserve_transparency: preserve } };
  const needsSelection = source === "repair" || source === "content-aware";
  const p = useDialogPreview(source === "repair" ? "Repair Fill" : source === "content-aware" ? "Content-Aware Fill" : "Fill", needsSelection && !d?.info.selection.active ? null : command, true);
  if (!d || !(layer || plane)) return null;
  const on = targetLabel(d);
  return (
    <Dialog open modal={false} onClose={() => void p.cancel()} title={source === "content-aware" ? "Content-Aware Fill" : `Fill${on ? ` (${on})` : ""}`} footer={<PreviewFooter onCancel={() => void p.cancel()} onApply={() => void p.apply()} disabled={!p.ready || (needsSelection && !d.info.selection.active)} />}>
      <div className="grid gap-3">
        <Field label="Contents">
          <Select
            ariaLabel="Contents"
            value={source}
            onChange={setSource}
            options={[
              ["foreground", "Foreground color"],
              ["background", "Background color"],
              ["color", "Color…"],
              ["pattern", "Pattern"],
              ["white", "White"],
              ["black", "Black"],
              ["50-gray", "50% gray"],
              // Content-aware and repair fills synthesize layer pixels.
              ...(plane
                ? []
                : ([
                    ["content-aware", "Content-Aware"],
                    ["repair", "Repair (smooth inpainting from the edges)"],
                  ] as const)),
            ]}
          />
        </Field>
        {source === "color" && <ColorPicker value={custom} onChange={(c) => setCustom(c)} />}
        {source === "pattern" && (
          <Field label="Custom Pattern">
            <PatternPicker value={pattern?.key ?? null} name={pattern?.name ?? ""} onChange={(p) => setPattern({ key: p.key, name: p.name })} />
          </Field>
        )}
        {source === "content-aware" ? (
          d.info.selection.active ? (
            <>
              <p className="text-[11px] text-muted">Replaces the selection with texture copied from the rest of the image, matched patch by patch. Soft selection edges blend with the original.</p>
              <Field label="Sample">
                <Segmented<"around" | "canvas">
                  ariaLabel="Sampling area"
                  value={caf.sampling}
                  onChange={(sampling) => setCaf({ ...caf, sampling })}
                  options={[
                    { value: "around", label: "Around the selection" },
                    { value: "canvas", label: "Entire image" },
                  ]}
                />
              </Field>
              <Check label="Sample all layers" checked={caf.sample_all_layers} onChange={(sample_all_layers) => setCaf({ ...caf, sample_all_layers })} />
              <Check label="Output to a new layer" checked={caf.new_layer} onChange={(new_layer) => setCaf({ ...caf, new_layer })} />
              <div>
                <Button onClick={() => setCaf({ ...caf, seed: caf.seed + 1 })}>Try another fill</Button>
              </div>
            </>
          ) : (
            <p className="text-[11px] text-muted">Select the area to replace first.</p>
          )
        ) : source === "repair" ? (
          <p className="text-[11px] text-muted">{d.info.selection.active ? "Fills the selection smoothly from its border pixels (diffusion inpainting). Best for small defects such as dust, wires or blemishes; it does not synthesize texture." : "Make a selection around the area to repair first."}</p>
        ) : (
          <>
            <Field label="Mode">
              <Select ariaLabel="Blend mode" value={mode} onChange={setMode} options={BLEND_OPTIONS} />
            </Field>
            <Slider label="Opacity" value={op} min={0} max={1} step={0.01} display={{ to: (v) => v * 100, from: (v) => v / 100 }} unit="%" onChange={setOp} onCommit={setOp} />
            <Check label="Preserve transparency" checked={preserve} onChange={setPreserve} />
          </>
        )}
      </div>
    </Dialog>
  );
}

export function StrokeDialog() {
  const d = activeDoc();
  const fg = useTools((s) => s.foreground);
  const [width, setWidth] = useState(3);
  const [c, setC] = useState<Rgba>(fg);
  const [loc, setLoc] = useState<StrokeLocation>("center");
  const [op, setOp] = useState(1);
  const [mode, setMode] = useState<BlendMode>("normal");
  const [preserve, setPreserve] = useState(false);
  const layer = d ? layerById(d.info, d.info.activeLayer) : null;
  const p = useDialogPreview("Stroke", layer ? { cmd: "stroke-selection", id: layer.id, width, color: c, location: loc, options: { opacity: op, blend_mode: mode, preserve_transparency: preserve } } : null, true);
  if (!layer) return null;
  return (
    <Dialog open modal={false} onClose={() => void p.cancel()} title="Stroke Selection" footer={<PreviewFooter onCancel={() => void p.cancel()} onApply={() => void p.apply()} disabled={!p.ready} />}>
      <div className="grid gap-3">
        <Field label="Width">
          <NumberInput ariaLabel="Width" className="w-24" value={width} min={1} max={250} unit="px" onChange={setWidth} />
        </Field>
        <Field label="Location">
          <Segmented<StrokeLocation> ariaLabel="Location" value={loc} onChange={setLoc} options={[{ value: "inside", label: "Inside" }, { value: "center", label: "Center" }, { value: "outside", label: "Outside" }]} />
        </Field>
        <ColorPicker value={c} onChange={(x) => setC(x)} />
        <Field label="Mode">
          <Select ariaLabel="Blend mode" value={mode} onChange={setMode} options={BLEND_OPTIONS} />
        </Field>
        <Slider label="Opacity" value={op} min={0} max={1} step={0.01} display={{ to: (v) => v * 100, from: (v) => v / 100 }} unit="%" onChange={setOp} onCommit={setOp} />
        <Check label="Preserve transparency" checked={preserve} onChange={setPreserve} />
      </div>
    </Dialog>
  );
}

// ------------------------------------------------------------------ color picker

export function ColorPickerDialog({ target }: { target: "foreground" | "background" }) {
  const t = useTools.getState();
  const initial = target === "foreground" ? t.foreground : t.background;
  const [c, setC] = useState<Rgba>(initial);
  return (
    <Dialog
      open
      onClose={close}
      title={target === "foreground" ? "Foreground Color" : "Background Color"}
      width="w-[22rem]"
      footer={
        <>
          <Button onClick={close}>Cancel</Button>
          <Button
            variant="primary"
            onClick={() => {
              if (target === "foreground") t.setForeground(c);
              else t.setBackground(c);
              close();
            }}
          >
            OK
          </Button>
        </>
      }
    >
      <div className="grid gap-2">
        <ColorPicker value={c} onChange={(x) => setC(x)} />
        <div className="flex items-center gap-2 text-[11px] text-muted">
          <span>New</span>
          <span className="h-5 w-10 rounded-sm border border-line" style={{ background: toCss(c) }} />
          <span>Current</span>
          <button type="button" aria-label="Revert to current" className="h-5 w-10 rounded-sm border border-line" style={{ background: toCss(initial) }} onClick={() => setC(initial)} />
        </div>
      </div>
    </Dialog>
  );
}

// ------------------------------------------------------------------ layer properties

export function LayerPropertiesDialog({ layer: id }: { layer: number }) {
  const d = useActiveDoc();
  const layer = d ? layerById(d.info, id) : null;
  const [name, setName] = useState(layer?.name ?? "");
  const [op, setOp] = useState(layer?.opacity ?? 1);
  const [fill, setFill] = useState(layer?.fillOpacity ?? 1);
  const [mode, setMode] = useState<BlendMode>(layer?.blendMode ?? "normal");
  const [clipped, setClipped] = useState(layer?.clipped ?? false);
  const p = useDialogPreview("Layer Properties", layer ? { cmd: "set-layer-props", id: layer.id, props: { name: name.trim() || layer.name, opacity: op, fill_opacity: fill, blend_mode: mode, clipped } } : null, true);
  if (!layer) return null;
  return (
    <Dialog open modal={false} onClose={() => void p.cancel()} title="Layer Properties" footer={<PreviewFooter onCancel={() => void p.cancel()} onApply={() => void p.apply()} disabled={!p.ready} />}>
      <div className="grid gap-3">
        <Field label="Name">
          <input aria-label="Layer name" value={name} maxLength={255} onKeyDown={(e) => e.stopPropagation()} onChange={(e) => setName(e.currentTarget.value)} className="w-48 rounded border border-line bg-input px-2 py-0.5 text-xs text-fg outline-none focus:border-accent" />
        </Field>
        <Field label="Blend mode">
          <Select ariaLabel="Blend mode" value={mode} onChange={setMode} options={BLEND_OPTIONS} />
        </Field>
        <Slider label="Opacity" value={op} min={0} max={1} step={0.01} display={{ to: (v) => v * 100, from: (v) => v / 100 }} unit="%" onChange={setOp} onCommit={setOp} />
        <Slider label="Fill" value={fill} min={0} max={1} step={0.01} display={{ to: (v) => v * 100, from: (v) => v / 100 }} unit="%" onChange={setFill} onCommit={setFill} />
        {!layer.background && <Check label="Clip to the layer below" checked={clipped} onChange={setClipped} />}
        <p className="text-[11px] text-muted">Fill opacity affects the layer's pixels but not its layer style effects.</p>
      </div>
    </Dialog>
  );
}

// ------------------------------------------------------------------ smart filters

const CAMERA_RAW_TYPE = "camera-raw";

function smartFilterLabel(f: Filter): string {
  if (f.type === CAMERA_RAW_TYPE) return "Camera Raw Filter";
  return filterDef(f.type)?.label ?? f.type;
}

export function SmartFiltersDialog({ layer: id }: { layer: number }) {
  const d = activeDoc();
  const layer = d ? layerById(d.info, id) : null;
  const [filters, setFilters] = useState<SmartFilter[]>(() => layer?.smart?.filters ?? []);
  const [sel, setSel] = useState<number | null>(filters.length ? 0 : null);
  const [add, setAdd] = useState<string>(FILTERS[0]?.type ?? "gaussian-blur");
  const p = useDialogPreview("Smart Filters", layer ? { cmd: "set-smart-filters", id: layer.id, filters } : null, true);
  if (!layer || !d) return null;
  const current = sel !== null ? filters[sel] : undefined;
  const def = current ? filterDef(current.filter.type) : undefined;
  const patch = (i: number, f: Partial<SmartFilter>) => setFilters(filters.map((x, j) => (j === i ? { ...x, ...f } : x)));
  const move = (i: number, dir: -1 | 1) => {
    const j = i + dir;
    if (j < 0 || j >= filters.length) return;
    const next = [...filters];
    const a = next[i];
    const b = next[j];
    if (!a || !b) return;
    next[i] = b;
    next[j] = a;
    setFilters(next);
    setSel(j);
  };
  return (
    <Dialog open modal={false} width="w-[38rem]" onClose={() => void p.cancel()} title={`Smart Filters — ${layer.name}`} footer={<PreviewFooter onCancel={() => void p.cancel()} onApply={() => void p.apply()} disabled={!p.ready} />}>
      <div className="grid grid-cols-[14rem_1fr] gap-4">
        <div className="grid content-start gap-2">
          <ol className="grid gap-0.5" aria-label="Smart filters (applied top to bottom)">
            {filters.length === 0 && <li className="text-xs text-muted">No filters yet.</li>}
            {filters.map((f, i) => (
              <li key={i} className={cx("flex items-center gap-1 rounded px-1.5 py-1", sel === i ? "bg-accent/25" : "hover:bg-hover")}>
                <input type="checkbox" aria-label="Enabled" className="accent-accent" checked={f.enabled} onChange={(e) => patch(i, { enabled: e.currentTarget.checked })} />
                <button type="button" className="flex-1 truncate text-left text-xs" onClick={() => setSel(i)}>
                  {smartFilterLabel(f.filter)}
                </button>
                <button type="button" aria-label="Move up" className="text-muted hover:text-fg" onClick={() => move(i, -1)}>
                  <ArrowUp size={12} />
                </button>
                <button type="button" aria-label="Move down" className="text-muted hover:text-fg" onClick={() => move(i, 1)}>
                  <ArrowDown size={12} />
                </button>
                <button
                  type="button"
                  aria-label="Remove"
                  className="text-muted hover:text-danger"
                  onClick={() => {
                    setFilters(filters.filter((_, j) => j !== i));
                    setSel(null);
                  }}
                >
                  <Trash size={12} />
                </button>
              </li>
            ))}
          </ol>
          <div className="flex gap-1">
            <Select ariaLabel="Filter to add" value={add} onChange={setAdd} options={[[CAMERA_RAW_TYPE, "Camera Raw Filter"] as const, ...[...FILTERS, SHADOWS_HIGHLIGHTS].map((f) => [f.type, f.label] as const)]} className="min-w-0 flex-1" />
            <Button
              aria-label="Add filter"
              onClick={() => {
                const src = layer.smart;
                if (!src) return;
                const f = filterDef(add);
                const filter = add === CAMERA_RAW_TYPE ? cameraRawFilter(CAMERA_RAW_DEFAULTS) : f?.make(src.sourceWidth, src.sourceHeight, filterColors());
                if (!filter) return;
                setFilters([...filters, { filter, enabled: true, opacity: 1, blend_mode: "normal" }]);
                setSel(filters.length);
              }}
            >
              <Plus size={12} />
            </Button>
          </div>
        </div>
        <div>
          {current && (def || current.filter.type === CAMERA_RAW_TYPE) && sel !== null ? (
            <div className="grid gap-3">
              <div className="text-xs font-medium">{smartFilterLabel(current.filter)}</div>
              {current.filter.type === CAMERA_RAW_TYPE ? (
                <div className="max-h-[50vh] overflow-y-auto rounded border border-line px-4 py-3">
                  <CameraRawPanels value={cameraRawSettings(current.filter)} onChange={(v) => patch(sel, { filter: cameraRawFilter(v) })} />
                </div>
              ) : def && def.params.length > 0 ? (
                <ParamEditor params={[...def.params, ...centerParams(def)]} value={current.filter} onChange={(filter) => patch(sel, { filter })} />
              ) : (
                <p className="text-xs text-muted">No settings.</p>
              )}
              <div className="border-t border-line pt-3" />
              <Field label="Blend mode">
                <Select ariaLabel="Filter blend mode" value={current.blend_mode} onChange={(blend_mode) => patch(sel, { blend_mode })} options={BLEND_OPTIONS} />
              </Field>
              <Slider label="Filter opacity" value={current.opacity} min={0} max={1} step={0.01} display={{ to: (v) => v * 100, from: (v) => v / 100 }} unit="%" onChange={(o) => patch(sel, { opacity: o })} onCommit={(o) => patch(sel, { opacity: o })} />
            </div>
          ) : (
            <p className="text-xs text-muted">Smart filters are re-applied to the original pixels whenever they change. Select one to edit it, or add a new one.</p>
          )}
        </div>
      </div>
    </Dialog>
  );
}

// ------------------------------------------------------------------ displace

export function DisplaceDialog() {
  const d = activeDoc();
  const layer = d ? layerById(d.info, d.info.activeLayer) : null;
  const maps = d ? d.info.layers.filter((l) => l.id !== layer?.id && (l.kind === "raster" || l.kind === "smart-object")) : [];
  const [map, setMap] = useState<number | null>(maps[0]?.id ?? null);
  const [sx, setSx] = useState(10);
  const [sy, setSy] = useState(10);
  const [filter, setFilter] = useState<Resample>("bilinear");
  const p = useDialogPreview("Displace", layer && map !== null ? { cmd: "displace", id: layer.id, map, scale_x: sx, scale_y: sy, filter } : null, true);
  if (!layer || !d) return null;
  return (
    <Dialog open modal={false} onClose={() => void p.cancel()} title="Displace" footer={<PreviewFooter onCancel={() => void p.cancel()} onApply={() => void p.apply()} disabled={!p.ready || map === null} />}>
      {maps.length === 0 ? (
        <p className="text-xs text-muted">Displacement needs a second layer to use as the map. Add or place an image layer first.</p>
      ) : (
        <div className="grid gap-3">
          <Field label="Map layer">
            <Select ariaLabel="Map layer" value={String(map ?? "")} onChange={(v) => setMap(Number(v))} options={maps.map((l) => [String(l.id), l.name] as const)} />
          </Field>
          <Slider label="Horizontal scale" value={sx} min={-500} max={500} step={1} unit="px" onChange={setSx} onCommit={setSx} />
          <Slider label="Vertical scale" value={sy} min={-500} max={500} step={1} unit="px" onChange={setSy} onCommit={setSy} />
          <Field label="Resampling">
            <Select ariaLabel="Resampling" value={filter} onChange={setFilter} options={[["bilinear", "Bilinear"], ["bicubic", "Bicubic"], ["nearest", "Nearest"]]} />
          </Field>
          <p className="text-[11px] text-muted">The map's red channel shifts pixels horizontally and green vertically; 50% gray means no shift.</p>
        </div>
      )}
    </Dialog>
  );
}

