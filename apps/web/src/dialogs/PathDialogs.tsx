import type { BlendMode, CombineMode, FillSourceSpec, Rgba } from "@rasterveil/wasm-bridge";
import { useState, type ReactNode } from "react";
import { fillPath, loadPathSelection, makeWorkPath, strokePath } from "../menus/pathActions";
import { BLEND_OPTIONS } from "../panels/OptionsBar";
import { PatternPicker } from "../panels/BrushPanels";
import { runOn } from "../state/actions";
import { useBrushes } from "../state/brushes";
import { activeDoc } from "../state/docs";
import { activeTarget, targetLabel } from "../state/paths";
import { useTools } from "../state/tools";
import { useUi } from "../state/ui";
import type { StrokeToolId } from "../tools/paint";
import { ColorPicker } from "../ui/ColorPicker";
import { Button, Check, Dialog, Field, NumberInput, Select, Slider } from "../ui/controls";

function OkDialog({ title, onOk, disabled, children }: { title: string; onOk: () => void; disabled?: boolean; children: ReactNode }) {
  const close = useUi((s) => s.closeDialog);
  return (
    <Dialog
      open
      onClose={close}
      title={title}
      footer={
        <>
          <Button onClick={close}>Cancel</Button>
          <Button
            variant="primary"
            disabled={disabled}
            onClick={() => {
              close();
              onOk();
            }}
          >
            OK
          </Button>
        </>
      }
    >
      <div className="grid gap-3">{children}</div>
    </Dialog>
  );
}

/** Saves the work path under a name. */
export function SavePathDialog({ path }: { path: number }) {
  const d = activeDoc();
  const close = useUi((s) => s.closeDialog);
  const [name, setName] = useState(() => {
    const used = new Set(d?.info.paths.map((p) => p.name));
    let n = 1;
    while (used.has(`Path ${n}`)) n++;
    return `Path ${n}`;
  });
  if (!d) return null;
  const save = () => {
    close();
    if (name.trim()) void runOn(d.id, { cmd: "rename-path", path, name: name.trim() });
  };
  return (
    <OkDialog title="Save Path" onOk={save} disabled={!name.trim()}>
      <Field label="Name">
        <input
          autoFocus
          aria-label="Name"
          value={name}
          maxLength={255}
          onChange={(e) => setName(e.currentTarget.value)}
          onKeyDown={(e) => {
            e.stopPropagation();
            if (e.key === "Enter") save();
          }}
          className="h-6 w-48 rounded border border-line bg-input px-1.5 text-xs text-fg outline-none focus:border-accent"
        />
      </Field>
    </OkDialog>
  );
}

function PathName() {
  const d = activeDoc();
  const t = d ? activeTarget(d) : null;
  return d && t ? <p className="text-[11px] text-muted">{targetLabel(d, t)}</p> : null;
}

export function FillPathDialog() {
  const d = activeDoc();
  const t = useTools();
  const [source, setSource] = useState<"foreground" | "background" | "color" | "pattern" | "white" | "black" | "50-gray">("foreground");
  const [custom, setCustom] = useState<Rgba>(t.foreground);
  const [pattern, setPattern] = useState<{ key: string; name: string } | null>(() => {
    const p = useBrushes.getState().patterns[0];
    return p ? { key: p.key, name: p.name } : null;
  });
  const [opacity, setOpacity] = useState(1);
  const [mode, setMode] = useState<BlendMode>("normal");
  const [preserve, setPreserve] = useState(false);
  const [feather, setFeather] = useState(0);
  const [antialias, setAntialias] = useState(true);
  if (!d) return null;
  const color =
    source === "foreground"
      ? t.foreground
      : source === "background"
        ? t.background
        : source === "white"
          ? { r: 1, g: 1, b: 1, a: 1 }
          : source === "black"
            ? { r: 0, g: 0, b: 0, a: 1 }
            : source === "50-gray"
              ? { r: 0.5, g: 0.5, b: 0.5, a: 1 }
              : custom;
  const fill: FillSourceSpec | null = source === "pattern" ? (pattern ? { type: "pattern", id: pattern.key } : null) : { type: "color", color };
  return (
    <OkDialog title="Fill Path" disabled={!fill} onOk={() => fill && void fillPath(d, fill, { options: { opacity, blend_mode: mode, preserve_transparency: preserve }, feather, antialias })}>
      <PathName />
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
          ]}
        />
      </Field>
      {source === "color" && <ColorPicker value={custom} onChange={(c) => setCustom(c)} />}
      {source === "pattern" && (
        <Field label="Custom Pattern">
          <PatternPicker value={pattern?.key ?? null} name={pattern?.name ?? ""} onChange={(p) => setPattern({ key: p.key, name: p.name })} />
        </Field>
      )}
      <Field label="Mode">
        <Select ariaLabel="Blend mode" value={mode} onChange={setMode} options={BLEND_OPTIONS} />
      </Field>
      <Slider label="Opacity" value={opacity} min={0} max={1} step={0.01} display={{ to: (v) => v * 100, from: (v) => v / 100 }} unit="%" onChange={setOpacity} onCommit={setOpacity} />
      <Check label="Preserve transparency" checked={preserve} onChange={setPreserve} />
      <Field label="Feather Radius">
        <NumberInput ariaLabel="Feather radius" className="w-24" value={feather} min={0} max={250} step={0.5} decimals={1} unit="px" onChange={setFeather} />
      </Field>
      <Check label="Anti-alias" checked={antialias} onChange={setAntialias} />
    </OkDialog>
  );
}

const STROKE_TOOLS: readonly (readonly [StrokeToolId, string])[] = [
  ["brush", "Brush"],
  ["pencil", "Pencil"],
  ["eraser", "Eraser"],
  ["background-eraser", "Background Eraser"],
  ["clone", "Clone Stamp"],
  ["pattern-stamp", "Pattern Stamp"],
  ["history-brush", "History Brush"],
  ["mixer", "Mixer Brush"],
  ["color-replace", "Color Replacement"],
  ["blur", "Blur"],
  ["sharpen", "Sharpen"],
  ["smudge", "Smudge"],
  ["dodge", "Dodge"],
  ["burn", "Burn"],
  ["sponge", "Sponge"],
];

export function StrokePathDialog() {
  const d = activeDoc();
  const [tool, setTool] = useState<StrokeToolId>("brush");
  const [pressure, setPressure] = useState(false);
  if (!d) return null;
  return (
    <OkDialog title="Stroke Path" onOk={() => void strokePath(d, tool, pressure)}>
      <PathName />
      <Field label="Tool">
        <Select ariaLabel="Tool" value={tool} onChange={setTool} options={STROKE_TOOLS} />
      </Field>
      <p className="text-[11px] text-muted">Uses the tool's current brush and options.</p>
      <Check label="Simulate Pressure" checked={pressure} onChange={setPressure} />
    </OkDialog>
  );
}

export function MakeSelectionDialog() {
  const d = activeDoc();
  const [feather, setFeather] = useState(0);
  const [antialias, setAntialias] = useState(true);
  const [mode, setMode] = useState<CombineMode>("replace");
  if (!d) return null;
  const has = d.info.selection.active;
  return (
    <OkDialog title="Make Selection" onOk={() => void loadPathSelection(d, has ? mode : "replace", feather, antialias)}>
      <PathName />
      <Field label="Feather Radius">
        <NumberInput ariaLabel="Feather radius" className="w-24" value={feather} min={0} max={250} step={0.5} decimals={1} unit="px" onChange={setFeather} />
      </Field>
      <Check label="Anti-aliased" checked={antialias} onChange={setAntialias} />
      {has && (
        <Field label="Operation">
          <Select
            ariaLabel="Operation"
            value={mode}
            onChange={setMode}
            options={[
              ["replace", "New Selection"],
              ["add", "Add to Selection"],
              ["subtract", "Subtract from Selection"],
              ["intersect", "Intersect with Selection"],
            ]}
          />
        </Field>
      )}
    </OkDialog>
  );
}

export function MakeWorkPathDialog() {
  const d = activeDoc();
  const [tolerance, setTolerance] = useState(2);
  if (!d) return null;
  return (
    <OkDialog title="Make Work Path" onOk={() => void makeWorkPath(d, tolerance)}>
      <Field label="Tolerance">
        <NumberInput ariaLabel="Tolerance" className="w-24" value={tolerance} min={0.5} max={10} step={0.5} decimals={1} unit="px" onChange={setTolerance} />
      </Field>
      <p className="text-[11px] text-muted">Traces the selection's outline (at 50%) with curves. Lower values follow it more closely, with more anchors.</p>
    </OkDialog>
  );
}
