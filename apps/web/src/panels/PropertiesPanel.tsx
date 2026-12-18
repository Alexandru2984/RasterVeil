import type { Adjustment, Artboard, FillContent, LayerInfo, Rgba, StrokeStyle } from "@rasterveil/wasm-bridge";
import { AlertTriangle } from "lucide-react";
import { useEffect, useState } from "react";
import { adjustmentDef } from "../menus/catalog";
import { run } from "../state/actions";
import { layerById, useActiveDoc, type DocEntry } from "../state/docs";
import { setActivePath } from "../state/paths";
import { useUi } from "../state/ui";
import { AdjustmentEditor } from "../dialogs/editors";
import { ArtboardBackground, RectFields } from "../dialogs/ArtboardDialogs";
import { ColorPicker } from "../ui/ColorPicker";
import { Button, Check, NumberInput, Section, Segmented, Select, Slider } from "../ui/controls";
import { colorSpaceLabel, toCss } from "../lib/color";
import { applyStylePatch, spliceRuns, WARP_LABELS, type TextStylePatch } from "../lib/textRuns";
import { useLiveEdit } from "./textControl";

function AdjustmentProps({ layer }: { layer: LayerInfo }) {
  const adj = layer.adjustment;
  const def = adj ? adjustmentDef(adj.type) : undefined;
  const [value, setValue] = useState<Adjustment | undefined>(adj);
  useEffect(() => setValue(adj), [adj]);
  const live = useLiveEdit(`Edit ${def?.label ?? "Adjustment"}`);
  if (!value || !def) return null;
  return (
    <div className="p-3">
      <div className="mb-2 text-xs font-medium text-fg">{def.label}</div>
      <AdjustmentEditor
        value={value}
        params={def.params}
        custom={def.custom}
        onChange={(v, final) => {
          setValue(v);
          live({ cmd: "edit-adjustment", id: layer.id, adjustment: v }, final);
        }}
      />
    </div>
  );
}

function FillProps({ layer }: { layer: LayerInfo }) {
  const fill = layer.fill;
  const [value, setValue] = useState<FillContent | undefined>(fill);
  useEffect(() => setValue(fill), [fill]);
  const live = useLiveEdit("Edit Fill");
  if (!value) return null;
  const set = (f: FillContent, final: boolean) => {
    setValue(f);
    live({ cmd: "edit-fill", id: layer.id, fill: f }, final);
  };
  if (value.type === "solid") {
    return (
      <div className="p-3">
        <ColorPicker value={value.color} onChange={(color, final) => set({ type: "solid", color }, final)} />
      </div>
    );
  }
  return (
    <div className="grid gap-3 p-3">
      <label className="flex items-center justify-between text-[11px] text-muted">
        Style
        <Select ariaLabel="Gradient style" value={value.shape} onChange={(shape) => set({ ...value, shape }, true)} options={[["linear", "Linear"], ["radial", "Radial"], ["angle", "Angle"], ["reflected", "Reflected"], ["diamond", "Diamond"]]} />
      </label>
      <Check label="Reverse" checked={!!value.reverse} onChange={(reverse) => set({ ...value, reverse }, true)} />
      <Check label="Dither" checked={value.dither !== false} onChange={(dither) => set({ ...value, dither }, true)} />
      <p className="text-[11px] text-muted">
        From ({Math.round(value.start.x)}, {Math.round(value.start.y)}) to ({Math.round(value.end.x)}, {Math.round(value.end.y)})
      </p>
    </div>
  );
}

function TextProps({ layer }: { layer: LayerInfo }) {
  const d = useActiveDoc();
  const t = layer.text;
  const [text, setText] = useState(t?.text ?? "");
  useEffect(() => setText(t?.text ?? ""), [t?.text]);
  const live = useLiveEdit("Edit Type");
  if (!t) return null;
  const style = t.style;
  const setStyle = (p: TextStylePatch, final = true) => {
    const next = applyStylePatch(t.text, style, t.runs ?? [], p, null);
    live({ cmd: "edit-text", id: layer.id, style: next.style, runs: next.runs }, final);
  };
  const commitContent = () => {
    if (text === t.text || !text.trim()) return;
    const runs = spliceRuns(t.runs ?? [], t.text, text, style);
    void run({ cmd: "edit-text", id: layer.id, text, runs });
  };
  const createWorkPath = () => {
    void run({ cmd: "text-to-work-path", id: layer.id }).then((r) => {
      if (d && r && typeof r.value === "number") setActivePath(d.id, { doc: r.value });
    });
  };
  return (
    <div className="grid gap-2 p-3">
      <textarea
        aria-label="Text content"
        rows={3}
        value={text}
        onChange={(e) => setText(e.currentTarget.value)}
        onBlur={commitContent}
        onKeyDown={(e) => e.stopPropagation()}
        className="w-full resize-y rounded border border-line bg-input px-2 py-1 text-xs text-fg outline-none focus:border-accent"
      />
      <div className="grid grid-cols-2 gap-2 text-[11px] text-muted">
        <label className="flex items-center gap-1">
          Size
          <NumberInput ariaLabel="Font size" value={style.font_size} min={0.5} max={5000} decimals={1} unit="px" onChange={(font_size) => setStyle({ font_size })} />
        </label>
        <label className="flex items-center gap-1">
          Leading
          <NumberInput ariaLabel="Line height" value={style.line_height} min={0.1} max={10} step={0.05} decimals={2} onChange={(line_height) => setStyle({ line_height })} />
        </label>
        <label className="flex items-center gap-1">
          Tracking
          <NumberInput ariaLabel="Tracking" value={style.tracking} min={-1000} max={10000} step={10} decimals={0} onChange={(tracking) => setStyle({ tracking })} />
        </label>
        <label className="flex items-center gap-1">
          Shift
          <NumberInput ariaLabel="Baseline shift" value={style.baseline_shift} min={-10000} max={10000} decimals={1} unit="px" onChange={(baseline_shift) => setStyle({ baseline_shift })} />
        </label>
      </div>
      <div className="flex items-center gap-2">
        <Segmented
          ariaLabel="Alignment"
          value={style.align}
          onChange={(align) => setStyle({ align })}
          options={[
            { value: "left", label: "Left" },
            { value: "center", label: "Center" },
            { value: "right", label: "Right" },
          ]}
        />
        <Check label="Bold" checked={style.bold} onChange={(bold) => setStyle({ bold })} />
        <Check label="Italic" checked={style.italic} onChange={(italic) => setStyle({ italic })} />
      </div>
      <div className="text-[11px] text-muted">
        Font: <span className="text-fg">{style.font_family}</span> ·{" "}
        {t.path
          ? "type on a path"
          : t.boxWidth !== null
            ? `paragraph ${Math.round(t.boxWidth)}${t.boxHeight !== null ? ` × ${Math.round(t.boxHeight)}` : ""} px`
            : "point text"}
        {t.warp && ` · ${WARP_LABELS[t.warp.style]}`}
        {(t.runs?.length ?? 0) > 0 && ` · ${t.runs.length} styled ${t.runs.length === 1 ? "run" : "runs"}`}
      </div>
      {t.layout?.overset && (
        <div className="flex items-center gap-1.5 rounded bg-danger/15 px-2 py-1 text-[11px] text-fg" role="status">
          <AlertTriangle size={12} className="shrink-0 text-danger" />
          <span>Overset text: hidden lines below the box.</span>
        </div>
      )}
      {t.path && (
        <div className="grid gap-2 rounded border border-line bg-panel-2 p-2 text-[11px] text-muted">
          <div className="flex items-center justify-between gap-2">
            <label className="flex items-center gap-1.5">
              Path offset
              <NumberInput
                ariaLabel="Path offset"
                className="w-16"
                value={t.path.offset}
                min={-100000}
                max={100000}
                step={5}
                decimals={0}
                unit="px"
                onChange={(offset) => t.path && live({ cmd: "edit-text", id: layer.id, path: { ...t.path, offset }, label: "Text Path Offset" }, true)}
              />
            </label>
            <Check
              label="Flip"
              checked={t.path.flip}
              onChange={(flip) => t.path && void run({ cmd: "edit-text", id: layer.id, path: { ...t.path, flip }, label: "Flip Text on Path" })}
            />
          </div>
          <Button onClick={() => void run({ cmd: "edit-text", id: layer.id, path: null, label: "Release Text from Path" })}>
            Release from path
          </Button>
        </div>
      )}
      <div className="flex flex-wrap gap-1.5">
        {!t.path && (
          <Button onClick={() => useUi.getState().openDialog({ kind: "warp-text", layer: layer.id })}>
            {t.warp ? `Warp: ${WARP_LABELS[t.warp.style]}…` : "Warp Text…"}
          </Button>
        )}
        <Button onClick={() => !useUi.getState().panels.character && useUi.getState().togglePanel("character")}>Character</Button>
        <Button onClick={() => !useUi.getState().panels.paragraph && useUi.getState().togglePanel("paragraph")}>Paragraph</Button>
        <Button onClick={createWorkPath}>Create Work Path</Button>
        <Button onClick={() => void run({ cmd: "text-to-shape", id: layer.id })}>Convert to Shape</Button>
      </div>
      <ColorPicker value={style.color} onChange={(color, final) => setStyle({ color }, final)} />
    </div>
  );
}

function ShapeProps({ layer }: { layer: LayerInfo }) {
  const s = layer.shape;
  const live = useLiveEdit("Edit Shape");
  if (!s) return null;
  const stroke: StrokeStyle | null = s.stroke;
  const setFill = (fill: Rgba | null, final: boolean) => live({ cmd: "edit-shape", id: layer.id, fill }, final);
  const setStroke = (st: StrokeStyle | null, final: boolean) => live({ cmd: "edit-shape", id: layer.id, stroke: st }, final);
  return (
    <div className="grid gap-3 p-3">
      <Check label="Fill" checked={s.fill !== null} onChange={(on) => setFill(on ? { r: 0.5, g: 0.5, b: 0.5, a: 1 } : null, true)} />
      {s.fill && <ColorPicker value={s.fill} alpha onChange={(c, final) => setFill(c, final)} />}
      <Check label="Stroke" checked={stroke !== null} onChange={(on) => setStroke(on ? { color: { r: 0, g: 0, b: 0, a: 1 }, width: 2, join: "round" } : null, true)} />
      {stroke && (
        <>
          <Slider label="Stroke width" value={stroke.width} min={0.5} max={200} step={0.5} decimals={1} unit="px" onChange={(width) => setStroke({ ...stroke, width }, false)} onCommit={(width) => setStroke({ ...stroke, width }, true)} />
          <label className="flex items-center justify-between text-[11px] text-muted">
            Join
            <Select ariaLabel="Line join" value={stroke.join ?? "miter"} onChange={(join) => setStroke({ ...stroke, join }, true)} options={[["miter", "Miter"], ["round", "Round"], ["bevel", "Bevel"]]} />
          </label>
          <ColorPicker value={stroke.color} alpha onChange={(color, final) => setStroke({ ...stroke, color }, final)} />
        </>
      )}
    </div>
  );
}

function SmartProps({ layer }: { layer: LayerInfo }) {
  const s = layer.smart;
  if (!s) return null;
  const t = s.transform;
  const sx = Math.hypot(t.a, t.b);
  const sy = Math.hypot(t.c, t.d);
  return (
    <div className="grid gap-2 p-3 text-[11px] text-muted">
      <div>
        Source: <span className="text-fg">{s.sourceName}</span> ({s.sourceWidth} × {s.sourceHeight} px)
      </div>
      <div>
        Scale {Math.round(sx * 100)}% × {Math.round(sy * 100)}% · rotation {((Math.atan2(t.b, t.a) * 180) / Math.PI).toFixed(1)}° · {s.interpolation}
      </div>
      <div>
        {s.filters.length} smart filter{s.filters.length === 1 ? "" : "s"}
        {s.filters.length > 0 && `: ${s.filters.map((f) => f.filter.type).join(", ")}`}
      </div>
      <div className="flex gap-2">
        <Button onClick={() => useUi.getState().openDialog({ kind: "smart-filters", layer: layer.id })}>Smart filters…</Button>
        <Button onClick={() => void run({ cmd: "rasterize", id: layer.id })}>Rasterize</Button>
      </div>
      <p>Transforms applied to a smart object are re-rendered from the original pixels, so scaling down and back up loses no detail.</p>
    </div>
  );
}

function MaskProps({ layer }: { layer: LayerInfo }) {
  const m = layer.mask;
  const live = useLiveEdit("Mask Properties");
  const [enabled, setEnabled] = useState(m?.enabled ?? true);
  const [linked, setLinked] = useState(m?.linked ?? true);
  useEffect(() => {
    if (!m) return;
    setEnabled(m.enabled);
    setLinked(m.linked);
  }, [m]);
  if (!m) return null;
  const toggleEnabled = (next: boolean) => {
    setEnabled(next);
    void run({ cmd: "set-mask-props", id: layer.id, props: { enabled: next } }).then((r) => {
      if (!r) setEnabled(m.enabled);
    });
  };
  const toggleLinked = (next: boolean) => {
    setLinked(next);
    void run({ cmd: "set-mask-props", id: layer.id, props: { linked: next } }).then((r) => {
      if (!r) setLinked(m.linked);
    });
  };
  return (
    <Section title="Mask">
      <div className="grid gap-3 p-3">
        <Slider label="Density" value={m.density} min={0} max={1} step={0.01} display={{ to: (v) => v * 100, from: (v) => v / 100 }} unit="%" onChange={(density) => live({ cmd: "set-mask-props", id: layer.id, props: { density } }, false)} onCommit={(density) => live({ cmd: "set-mask-props", id: layer.id, props: { density } }, true)} />
        <Slider label="Feather" value={m.feather} min={0} max={250} step={0.5} decimals={1} unit="px" onChange={(feather) => live({ cmd: "set-mask-props", id: layer.id, props: { feather } }, false)} onCommit={(feather) => live({ cmd: "set-mask-props", id: layer.id, props: { feather } }, true)} />
        <div className="flex flex-wrap gap-2">
          <Check label="Enabled" checked={enabled} onChange={toggleEnabled} />
          <Check label="Linked" checked={linked} onChange={toggleLinked} />
        </div>
        <div className="flex flex-wrap gap-2">
          <Button onClick={() => void run({ cmd: "load-selection", id: layer.id, from_mask: true })}>Load as selection</Button>
          {layer.kind === "raster" && <Button onClick={() => void run({ cmd: "delete-mask", id: layer.id, apply: true })}>Apply</Button>}
          <Button onClick={() => void run({ cmd: "delete-mask", id: layer.id, apply: false })}>Delete</Button>
        </div>
      </div>
    </Section>
  );
}

function VectorMaskProps({ layer }: { layer: LayerInfo }) {
  const m = layer.vectorMask;
  const live = useLiveEdit("Vector Mask Properties");
  const [enabled, setEnabled] = useState(m?.enabled ?? true);
  const [linked, setLinked] = useState(m?.linked ?? true);
  const [invert, setInvert] = useState(m?.invert ?? false);
  useEffect(() => {
    if (!m) return;
    setEnabled(m.enabled);
    setLinked(m.linked);
    setInvert(m.invert);
  }, [m]);
  if (!m) return null;
  const toggleEnabled = (next: boolean) => {
    setEnabled(next);
    void run({ cmd: "set-vector-mask", id: layer.id, enabled: next }).then((r) => {
      if (!r) setEnabled(m.enabled);
    });
  };
  const toggleLinked = (next: boolean) => {
    setLinked(next);
    void run({ cmd: "set-vector-mask", id: layer.id, linked: next }).then((r) => {
      if (!r) setLinked(m.linked);
    });
  };
  const toggleInvert = (next: boolean) => {
    setInvert(next);
    void run({ cmd: "set-vector-mask", id: layer.id, invert: next }).then((r) => {
      if (!r) setInvert(m.invert);
    });
  };
  return (
    <Section title="Vector Mask">
      <div className="grid gap-3 p-3">
        <Slider label="Density" value={m.density} min={0} max={1} step={0.01} display={{ to: (v) => v * 100, from: (v) => v / 100 }} unit="%" onChange={(density) => live({ cmd: "set-vector-mask", id: layer.id, density }, false)} onCommit={(density) => live({ cmd: "set-vector-mask", id: layer.id, density }, true)} />
        <Slider label="Feather" value={m.feather} min={0} max={250} step={0.5} decimals={1} unit="px" onChange={(feather) => live({ cmd: "set-vector-mask", id: layer.id, feather }, false)} onCommit={(feather) => live({ cmd: "set-vector-mask", id: layer.id, feather }, true)} />
        <div className="flex flex-wrap gap-2">
          <Check label="Enabled" checked={enabled} onChange={toggleEnabled} />
          <Check label="Linked" checked={linked} onChange={toggleLinked} />
          <Check label="Invert" checked={invert} onChange={toggleInvert} />
        </div>
        <div className="flex flex-wrap gap-2">
          <Button onClick={() => void run({ cmd: "path-to-selection", source: { "vector-mask": layer.id } })}>Load as selection</Button>
          <Button onClick={() => void run({ cmd: "rasterize-vector-mask", id: layer.id })}>Rasterize</Button>
          <Button onClick={() => void run({ cmd: "delete-vector-mask", id: layer.id })}>Delete</Button>
        </div>
      </div>
    </Section>
  );
}

function ArtboardProps({ layer }: { layer: LayerInfo }) {
  const a = layer.artboard;
  if (!a) return null;
  const set = (artboard: Artboard) => {
    const same = JSON.stringify(artboard) === JSON.stringify(a);
    if (!same) void run({ cmd: "set-artboard", id: layer.id, artboard });
  };
  return (
    <Section title="Artboard">
      <div className="grid gap-3 p-3">
        <RectFields rect={a.rect} onChange={(rect) => set({ ...a, rect })} />
        <div className="flex items-center gap-2 text-[11px] text-muted">
          Background
          <ArtboardBackground value={a.background} onChange={(background) => set({ ...a, background })} />
        </div>
        <div className="flex flex-wrap gap-2">
          <Button onClick={() => void run({ cmd: "set-artboard", id: layer.id, artboard: null })}>Convert to group</Button>
          <Button onClick={() => useUi.getState().openDialog({ kind: "export-artboards" })}>Export artboards…</Button>
        </div>
      </div>
    </Section>
  );
}

function DocumentProps({ d }: { d: DocEntry }) {
  const i = d.info;
  return (
    <dl className="grid grid-cols-[auto_1fr] gap-x-3 gap-y-1 p-3 text-[11px] text-muted">
      <dt>Size</dt>
      <dd className="text-right text-fg">
        {i.width} × {i.height} px
      </dd>
      <dt>Resolution</dt>
      <dd className="text-right text-fg">{Math.round(i.dpi)} ppi</dd>
      <dt>Print size</dt>
      <dd className="text-right text-fg">
        {((i.width / i.dpi) * 2.54).toFixed(1)} × {((i.height / i.dpi) * 2.54).toFixed(1)} cm
      </dd>
      <dt>Bit depth</dt>
      <dd className="text-right text-fg">{i.depth === "u8" ? "8 bits/channel" : i.depth === "u16" ? "16 bits/channel" : "32 bits/channel (float)"}</dd>
      <dt>Color space</dt>
      <dd className="text-right text-fg">{colorSpaceLabel(i.colorSpace)}</dd>
      {i.iccProfile && (
        <>
          <dt>Profile</dt>
          <dd className="text-right text-fg" title={i.iccProfile.error ?? (i.iccProfile.version ? `ICC v${i.iccProfile.version}` : undefined)}>
            {i.iccProfile.description}
            {!i.iccProfile.applied && (i.iccProfile.kind ? " (not applied)" : " (unreadable)")}
          </dd>
          {!i.iccProfile.applied && i.iccProfile.kind && <dd className="col-span-2">The pixels are used as if they were in the working space; Image ▸ Color Space applies the profile.</dd>}
        </>
      )}
      {i.sourceFormat && (
        <>
          <dt>Opened from</dt>
          <dd className="text-right uppercase text-fg">{i.sourceFormat}</dd>
        </>
      )}
      <dt>Layers</dt>
      <dd className="text-right text-fg">{i.layers.length}</dd>
    </dl>
  );
}

function LayerSummary({ layer }: { layer: LayerInfo }) {
  return (
    <div className="flex items-center justify-between px-3 pt-2 text-[11px] text-muted">
      <span className="truncate">
        <span className="text-fg">{layer.name}</span> · {layer.kind}
      </span>
      {layer.bounds && (
        <span className="tabular-nums">
          {layer.bounds.w} × {layer.bounds.h} @ {layer.bounds.x}, {layer.bounds.y}
        </span>
      )}
    </div>
  );
}

export function PropertiesPanel() {
  const d = useActiveDoc();
  const layer = d ? layerById(d.info, d.info.activeLayer) : null;
  return (
    <>
      <Section title="Properties">
        {!d ? (
          <p className="p-3 text-xs text-muted">No document open.</p>
        ) : !layer ? (
          <DocumentProps d={d} />
        ) : (
          <div key={layer.id}>
            <LayerSummary layer={layer} />
            {layer.kind === "adjustment" && <AdjustmentProps layer={layer} />}
            {layer.kind === "fill" && <FillProps layer={layer} />}
            {layer.kind === "text" && <TextProps layer={layer} />}
            {layer.kind === "shape" && <ShapeProps layer={layer} />}
            {layer.kind === "smart-object" && <SmartProps layer={layer} />}
            {(layer.kind === "raster" || layer.kind === "group") && (
              <div className="grid gap-2 p-3 text-[11px] text-muted">
                {layer.kind === "group" && !layer.artboard && <Check label="Pass through (blend children with layers below)" checked={!!layer.passThrough} onChange={(pass_through) => void run({ cmd: "set-layer-props", id: layer.id, props: { pass_through } })} />}
                {layer.effects.length > 0 && (
                  <div className="flex items-center gap-2">
                    <span className="italic">fx</span>
                    {layer.effects.map((e) => e.type).join(", ")}
                    <span className="h-2.5 w-2.5 rounded-sm" style={{ background: toCss({ r: 1, g: 1, b: 1, a: layer.effectsEnabled ? 1 : 0.2 }) }} />
                  </div>
                )}
                <Button onClick={() => useUi.getState().openDialog({ kind: "layer-style", layer: layer.id })}>Layer style…</Button>
              </div>
            )}
          </div>
        )}
      </Section>
      {layer?.mask && <MaskProps layer={layer} />}
      {layer?.vectorMask && <VectorMaskProps layer={layer} />}
      {layer?.artboard && <ArtboardProps key={layer.id} layer={layer} />}
    </>
  );
}
