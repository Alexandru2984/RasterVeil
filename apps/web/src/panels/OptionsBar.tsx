import { BLEND_MODES, type BlendMode, type CombineMode, type ReplaceMode, type Sampling, type SpotHealMode } from "@rasterveil/wasm-bridge";
import { Check as CheckIcon, X } from "lucide-react";
import type { ReactNode } from "react";
import { useTools, type BrushOptions, type ToolOptions } from "../state/tools";
import { brushKey, gradientPreset, type BrushKey } from "../tools/paint";
import { gradientCss } from "../dialogs/editors";
import { PatternPicker, TipPicker } from "./BrushPanels";
import { useUi } from "../state/ui";
import { cancelTransform, commitTransform, setTransformParams, useTransformUi } from "../tools/move";
import { cancelCrop, commitCrop, useCropUi } from "../tools/crop";
import { endLiquify, resetLiquify, useLiquifyUi } from "../tools/retouch";
import {
  endPerspectiveWarp,
  endPuppetWarp,
  resetPerspectiveWarp,
  resetPuppetPins,
  setPerspectiveMode,
  setPuppetOptions,
  setSelectedPinProp,
  straightenPerspectiveWarp,
  usePerspectiveUi,
  usePuppetUi,
} from "../tools/warpTools";
import { toolLabel } from "../tools";
import { TOOL_ICONS } from "./Toolbar";
import { Button, Check, IconButton, NumberInput, Segmented, Select } from "../ui/controls";
import { useState } from "react";
import { ACTIONS, isEnabled, runAction, type ActionId } from "../menus/actions";
import { FontPicker, useActiveText } from "./textControl";
import { WARP_LABELS } from "../lib/textRuns";
import {
  AlignCenterHorizontal,
  AlignCenterVertical,
  AlignEndHorizontal,
  AlignEndVertical,
  AlignHorizontalDistributeCenter,
  AlignHorizontalDistributeEnd,
  AlignHorizontalDistributeStart,
  AlignHorizontalSpaceAround,
  AlignStartHorizontal,
  AlignStartVertical,
  AlignVerticalDistributeCenter,
  AlignVerticalDistributeEnd,
  AlignVerticalDistributeStart,
  AlignVerticalSpaceAround,
  type LucideIcon,
} from "lucide-react";
import { useDocs } from "../state/docs";
import type { PathOp } from "@rasterveil/wasm-bridge";
import { setSelectedOp } from "../tools/pathTools";

const PATH_OPS: [PathOp, string][] = [
  ["combine", "Combine Shapes"],
  ["subtract", "Subtract Front Shape"],
  ["intersect", "Intersect Shape Areas"],
  ["exclude", "Exclude Overlapping Shapes"],
];

export const BLEND_OPTIONS = BLEND_MODES.map((m) => [m, m.replace(/-/g, " ").replace(/\b\w/g, (c) => c.toUpperCase())] as const);

function Num({ label, value, onChange, min, max, step = 1, decimals = 0, unit, scale = 1, width = "w-14" }: { label: string; value: number; onChange: (v: number) => void; min: number; max: number; step?: number; decimals?: number; unit?: string; scale?: number; width?: string }) {
  return (
    <label className="flex items-center gap-1.5 text-[11px] text-muted">
      {label}
      <NumberInput ariaLabel={label} className={width} value={value * scale} min={min * scale} max={max * scale} step={step * scale} decimals={decimals} unit={unit} onChange={(v) => onChange(v / scale)} />
      <input
        type="range"
        aria-hidden
        tabIndex={-1}
        className="w-16 accent-accent"
        min={min}
        max={max}
        step={step}
        value={value}
        onChange={(e) => onChange(Number(e.currentTarget.value))}
      />
    </label>
  );
}

const Sep = () => <span className="mx-1 h-5 w-px bg-line" />;

function Group({ children }: { children: ReactNode }) {
  return <div className="flex items-center gap-3">{children}</div>;
}

function BrushControls({ k, blend }: { k: BrushKey; blend?: boolean }) {
  const o = useTools((s) => s.options[k]) as BrushOptions;
  const set = (p: Partial<BrushOptions>) => useTools.getState().setOptions(k, p as Partial<ToolOptions[typeof k]>);
  const settingsOpen = useUi((s) => s.panels["brush-settings"]);
  return (
    <Group>
      <TipPicker value={o.engine.tip} name={o.engine.tipName} hardness={o.hardness} onChange={(tip) => set({ engine: { ...o.engine, tip: tip?.key ?? null, tipName: tip?.name ?? "Round" } })} />
      <Button aria-pressed={settingsOpen} onClick={() => useUi.getState().togglePanel("brush-settings")} title="Brush Settings (F5)">
        Settings…
      </Button>
      <Num label="Size" value={o.size} onChange={(size) => set({ size })} min={1} max={2500} unit="px" />
      <Num label="Hardness" value={o.hardness} onChange={(hardness) => set({ hardness })} min={0} max={1} step={0.01} scale={100} unit="%" />
      <Num label="Opacity" value={o.opacity} onChange={(opacity) => set({ opacity })} min={0.01} max={1} step={0.01} scale={100} unit="%" />
      <Num label="Flow" value={o.flow} onChange={(flow) => set({ flow })} min={0.01} max={1} step={0.01} scale={100} unit="%" />
      <Num label="Smoothing" value={o.smoothing} onChange={(smoothing) => set({ smoothing })} min={0} max={1} step={0.01} scale={100} unit="%" />
      {blend && (
        <label className="flex items-center gap-1.5 text-[11px] text-muted">
          Mode
          <Select<BlendMode> ariaLabel="Blend mode" value={o.blendMode} onChange={(blendMode) => set({ blendMode })} options={BLEND_OPTIONS} />
        </label>
      )}
      <Check label="Pressure size" checked={o.pressureSize} onChange={(pressureSize) => set({ pressureSize })} title="Pen pressure controls size" />
      <Check label="Pressure opacity" checked={o.pressureOpacity} onChange={(pressureOpacity) => set({ pressureOpacity })} title="Pen pressure controls opacity" />
      <details className="relative text-[11px] text-muted">
        <summary className="cursor-pointer select-none hover:text-fg">Tip…</summary>
        <div className="absolute left-0 top-6 z-30 grid w-64 gap-2 rounded border border-line bg-panel p-3 shadow-xl">
          <Num label="Angle" value={o.angle} onChange={(angle) => set({ angle })} min={-180} max={180} unit="°" />
          <Num label="Roundness" value={o.roundness} onChange={(roundness) => set({ roundness })} min={0.05} max={1} step={0.01} scale={100} unit="%" />
          <Num label="Spacing" value={o.spacing} onChange={(spacing) => set({ spacing })} min={0.01} max={2} step={0.01} scale={100} unit="%" />
          <span>Jitter, scattering, texture and more: Brush Settings (F5).</span>
        </div>
      </details>
    </Group>
  );
}

function ModeControl({ value, onChange, intersect = true }: { value: CombineMode; onChange: (m: CombineMode) => void; intersect?: boolean }) {
  return (
    <Segmented<CombineMode>
      ariaLabel="Selection mode"
      value={value}
      onChange={onChange}
      options={[
        { value: "replace", label: "New", title: "New selection" },
        { value: "add", label: "Add", title: "Add to selection (Shift)" },
        { value: "subtract", label: "Sub", title: "Subtract from selection (Alt)" },
        ...(intersect ? [{ value: "intersect" as const, label: "Int", title: "Intersect with selection (Shift+Alt)" }] : []),
      ]}
    />
  );
}

/** Opens Select and Mask, as from the selection tools' options in common editors. */
function SelectAndMaskButton() {
  const active = useDocs((s) => (s.active === null ? false : !!s.docs[s.active]?.info.selection.active));
  return (
    <Button onClick={() => runAction("select.select-and-mask")} disabled={!active}>
      Select and Mask…
    </Button>
  );
}

function TextOptions() {
  const ctrl = useActiveText();
  const st = ctrl.style;
  const charOpen = useUi((s) => s.panels.character);
  const paraOpen = useUi((s) => s.panels.paragraph);
  const canWarp = ctrl.textInfo !== null && !ctrl.textInfo.path;
  return (
    <Group>
      <FontPicker compact value={st.font_family} onChange={(font_family) => ctrl.applyStyle({ font_family })} />
      <Num label="Size" value={st.font_size} onChange={(font_size) => ctrl.applyStyle({ font_size })} min={0.5} max={5000} decimals={1} step={0.5} unit="px" />
      <Segmented
        ariaLabel="Alignment"
        value={st.align}
        onChange={(align) => ctrl.applyStyle({ align })}
        options={[
          { value: "left", label: "L", title: "Align Left" },
          { value: "center", label: "C", title: "Align Center" },
          { value: "right", label: "R", title: "Align Right" },
        ]}
      />
      <Check label="Bold" checked={st.bold} onChange={(bold) => ctrl.applyStyle({ bold })} />
      <Check label="Italic" checked={st.italic} onChange={(italic) => ctrl.applyStyle({ italic })} />
      <Num label="Leading" value={st.line_height} onChange={(line_height) => ctrl.applyStyle({ line_height })} min={0.1} max={10} step={0.05} decimals={2} />
      <Num label="Tracking" value={st.tracking} onChange={(tracking) => ctrl.applyStyle({ tracking })} min={-1000} max={10000} step={10} decimals={0} />
      <Button
        disabled={!canWarp}
        onClick={() => useUi.getState().openDialog({ kind: "warp-text", layer: ctrl.mode === "layer" ? ctrl.layer?.id : undefined })}
        title="Warp Text"
      >
        {ctrl.textInfo?.warp ? `Warp: ${WARP_LABELS[ctrl.textInfo.warp.style]}` : "Warp Text…"}
      </Button>
      <Button aria-pressed={charOpen} onClick={() => useUi.getState().togglePanel("character")} title="Toggle Character panel">
        Character
      </Button>
      <Button aria-pressed={paraOpen} onClick={() => useUi.getState().togglePanel("paragraph")} title="Toggle Paragraph panel">
        Paragraph
      </Button>
    </Group>
  );
}

const ALIGN_BUTTONS: [ActionId, LucideIcon][] = [
  ["layer.align-left", AlignStartVertical],
  ["layer.align-hcenter", AlignCenterVertical],
  ["layer.align-right", AlignEndVertical],
  ["layer.align-top", AlignStartHorizontal],
  ["layer.align-vcenter", AlignCenterHorizontal],
  ["layer.align-bottom", AlignEndHorizontal],
];
const DISTRIBUTE_BUTTONS: [ActionId, LucideIcon][] = [
  ["layer.distribute-left", AlignHorizontalDistributeStart],
  ["layer.distribute-hcenter", AlignHorizontalDistributeCenter],
  ["layer.distribute-right", AlignHorizontalDistributeEnd],
  ["layer.distribute-hspace", AlignHorizontalSpaceAround],
  ["layer.distribute-top", AlignVerticalDistributeStart],
  ["layer.distribute-vcenter", AlignVerticalDistributeCenter],
  ["layer.distribute-bottom", AlignVerticalDistributeEnd],
  ["layer.distribute-vspace", AlignVerticalSpaceAround],
];

/** Align and Distribute buttons of the Move tool (the Layer menu's commands). */
function AlignButtons() {
  // Re-render when the layers or the selection change, for the enabled state.
  useDocs((s) => (s.active === null ? null : s.docs[s.active]?.info));
  const button = ([id, I]: [ActionId, LucideIcon], kind: string) => (
    <IconButton key={id} label={`${kind} ${ACTIONS[id].label}`} side="bottom" disabled={!isEnabled(id)} onClick={() => runAction(id)} className="h-6 w-6">
      <I size={14} />
    </IconButton>
  );
  return (
    <span className="flex items-center gap-0.5" role="group" aria-label="Align and distribute">
      {ALIGN_BUTTONS.map((b) => button(b, "Align"))}
      <span className="mx-1 h-4 w-px bg-line" />
      {DISTRIBUTE_BUTTONS.map((b) => button(b, "Distribute"))}
    </span>
  );
}

function GradientOptions() {
  const o = useTools((s) => s.options.gradient);
  const fg = useTools((s) => s.foreground);
  const bg = useTools((s) => s.background);
  const set = (patch: Partial<ToolOptions["gradient"]>) => useTools.getState().setOptions("gradient", patch);
  const curGrad = gradientPreset(o.preset, fg, bg, o.custom);
  const gradOpts: [ToolOptions["gradient"]["preset"], string][] = [
    ["fg-bg", "Foreground to background"],
    ["fg-transparent", "Foreground to transparent"],
    ["black-white", "Black, white"],
    ["spectrum", "Spectrum"],
    ...(o.custom ? ([["custom", o.customName || "Custom preset"]] as [ToolOptions["gradient"]["preset"], string][]) : []),
  ];
  return (
    <Group>
      <span className="h-4 w-12 shrink-0 rounded-sm border border-line" style={{ background: gradientCss(curGrad) }} aria-hidden />
      <Select ariaLabel="Gradient" value={o.preset} onChange={(preset) => set({ preset })} options={gradOpts} />
      <Segmented
        ariaLabel="Gradient shape"
        value={o.shape}
        onChange={(shape) => set({ shape })}
        options={[
          { value: "linear", label: "Lin", title: "Linear" },
          { value: "radial", label: "Rad", title: "Radial" },
          { value: "angle", label: "Ang", title: "Angle" },
          { value: "reflected", label: "Ref", title: "Reflected" },
          { value: "diamond", label: "Dia", title: "Diamond" },
        ]}
      />
      <Num label="Opacity" value={o.opacity} onChange={(opacity) => set({ opacity })} min={0.01} max={1} step={0.01} scale={100} unit="%" />
      <Select<BlendMode> ariaLabel="Blend mode" value={o.blendMode} onChange={(blendMode) => set({ blendMode })} options={BLEND_OPTIONS} />
      <Check label="Reverse" checked={o.reverse} onChange={(reverse) => set({ reverse })} />
      <Check label="Dither" checked={o.dither} onChange={(dither) => set({ dither })} />
    </Group>
  );
}

function ToolSpecific() {
  const tool = useTools((s) => s.tool);
  const o = useTools((s) => s.options);
  const set = useTools((s) => s.setOptions);
  const tf = useTransformUi();
  const crop = useCropUi();
  const liquify = useLiquifyUi((s) => s.active);
  const puppet = usePuppetUi();
  const persp = usePerspectiveUi();
  const redraw = () => window.dispatchEvent(new Event("rv-redraw"));
  const doc = useDocs((s) => s.active);
  const [pathOp, setPathOp] = useState<PathOp>("combine");

  const k = brushKey(tool);
  if (k) {
    return (
      <Group>
        <BrushControls k={k} blend={tool === "brush" || tool === "pencil"} />
        {tool === "pencil" && <Check label="Auto Erase" checked={o.pencil.autoErase} onChange={(autoErase) => set("pencil", { autoErase })} title="Starting on the foreground color paints the background color" />}
        {tool === "pattern-stamp" && (
          <>
            <Sep />
            <PatternPicker value={o.patternStamp.pattern} name={o.patternStamp.patternName} onChange={(p) => set("patternStamp", { pattern: p.key, patternName: p.name })} />
            <Check label="Aligned" checked={o.patternStamp.aligned} onChange={(aligned) => set("patternStamp", { aligned })} />
          </>
        )}
        {tool === "mixer" && (
          <>
            <Sep />
            <Num label="Wet" value={o.mixer.wet} onChange={(wet) => set("mixer", { wet })} min={0} max={1} step={0.01} scale={100} unit="%" />
            <Num label="Load" value={o.mixer.load} onChange={(load) => set("mixer", { load })} min={0.01} max={1} step={0.01} scale={100} unit="%" />
            <Num label="Mix" value={o.mixer.mix} onChange={(mix) => set("mixer", { mix })} min={0} max={1} step={0.01} scale={100} unit="%" />
          </>
        )}
        {(tool === "color-replace" || tool === "background-eraser") && (
          <>
            <Sep />
            <Select<Sampling>
              ariaLabel="Sampling"
              value={tool === "color-replace" ? o.colorReplace.sampling : o.backgroundEraser.sampling}
              onChange={(sampling) => set(tool === "color-replace" ? "colorReplace" : "backgroundEraser", { sampling })}
              options={[
                ["continuous", "Sampling: Continuous"],
                ["once", "Sampling: Once"],
                ["background-swatch", "Sampling: Background Swatch"],
              ]}
            />
            <Select
              ariaLabel="Limits"
              value={(tool === "color-replace" ? o.colorReplace.contiguous : o.backgroundEraser.contiguous) ? "contiguous" : "discontiguous"}
              onChange={(v) => set(tool === "color-replace" ? "colorReplace" : "backgroundEraser", { contiguous: v === "contiguous" })}
              options={[
                ["contiguous", "Contiguous"],
                ["discontiguous", "Discontiguous"],
              ]}
            />
            <Num
              label="Tolerance"
              value={tool === "color-replace" ? o.colorReplace.tolerance : o.backgroundEraser.tolerance}
              onChange={(tolerance) => set(tool === "color-replace" ? "colorReplace" : "backgroundEraser", { tolerance })}
              min={0}
              max={1}
              step={0.01}
              scale={100}
              unit="%"
            />
          </>
        )}
        {tool === "color-replace" && (
          <Select<ReplaceMode>
            ariaLabel="Color replacement mode"
            value={o.colorReplace.mode}
            onChange={(mode) => set("colorReplace", { mode })}
            options={[
              ["hue", "Hue"],
              ["saturation", "Saturation"],
              ["color", "Color"],
              ["luminosity", "Luminosity"],
            ]}
          />
        )}
        {tool === "background-eraser" && <Check label="Protect Foreground Color" checked={o.backgroundEraser.protectForeground} onChange={(protectForeground) => set("backgroundEraser", { protectForeground })} />}
        {tool === "history-brush" && <span className="text-[11px] text-muted">Set the source state in the History panel</span>}
        {(tool === "clone" || tool === "heal") && (
          <>
            <Sep />
            <Check label="Aligned" checked={o[tool].aligned} onChange={(aligned) => set(tool, { aligned })} />
            <Check label="Sample all layers" checked={o[tool].sampleMerged} onChange={(sampleMerged) => set(tool, { sampleMerged })} />
            <span className="text-[11px] text-muted">Alt-click sets the source</span>
          </>
        )}
        {tool === "spot-heal" && (
          <>
            <Sep />
            <Segmented<SpotHealMode>
              ariaLabel="Spot healing type"
              value={o.spotHeal.mode}
              onChange={(mode) => set("spotHeal", { mode })}
              options={[
                { value: "content-aware", label: "Content-Aware" },
                { value: "proximity-match", label: "Proximity Match" },
              ]}
            />
          </>
        )}
        {(tool === "blur" || tool === "sharpen" || tool === "smudge") && <Num label="Strength" value={o.retouch.strength} onChange={(strength) => set("retouch", { strength })} min={0.01} max={1} step={0.01} scale={100} unit="%" />}
        {(tool === "dodge" || tool === "burn") && (
          <>
            <Select ariaLabel="Range" value={o.tone.range} onChange={(range) => set("tone", { range })} options={[["shadows", "Shadows"], ["midtones", "Midtones"], ["highlights", "Highlights"]]} />
            <Num label="Exposure" value={o.tone.exposure} onChange={(exposure) => set("tone", { exposure })} min={0.01} max={1} step={0.01} scale={100} unit="%" />
          </>
        )}
        {tool === "sponge" && <Segmented ariaLabel="Sponge mode" value={o.tone.saturate ? "sat" : "desat"} onChange={(v) => set("tone", { saturate: v === "sat" })} options={[{ value: "desat", label: "Desaturate" }, { value: "sat", label: "Saturate" }]} />}
      </Group>
    );
  }
  switch (tool) {
    case "magic-eraser": {
      const m = o.magicEraser;
      return (
        <Group>
          <Num label="Tolerance" value={m.tolerance} onChange={(tolerance) => set("magicEraser", { tolerance: Math.round(tolerance) })} min={0} max={255} />
          <Check label="Anti-alias" checked={m.antiAlias} onChange={(antiAlias) => set("magicEraser", { antiAlias })} />
          <Check label="Contiguous" checked={m.contiguous} onChange={(contiguous) => set("magicEraser", { contiguous })} />
          <Check label="Sample All Layers" checked={m.sampleMerged} onChange={(sampleMerged) => set("magicEraser", { sampleMerged })} />
          <Num label="Opacity" value={m.opacity} onChange={(opacity) => set("magicEraser", { opacity })} min={0.01} max={1} step={0.01} scale={100} unit="%" />
        </Group>
      );
    }
    case "marquee-rect":
    case "marquee-ellipse":
      return (
        <Group>
          <ModeControl value={o.marquee.mode} onChange={(mode) => set("marquee", { mode })} />
          <Num label="Feather" value={o.marquee.feather} onChange={(feather) => set("marquee", { feather })} min={0} max={250} step={0.5} decimals={1} unit="px" />
          {tool === "marquee-ellipse" && <Check label="Anti-alias" checked={o.marquee.antiAlias} onChange={(antiAlias) => set("marquee", { antiAlias })} />}
          <Select
            ariaLabel="Aspect ratio"
            value={String(o.marquee.fixedRatio ?? "free")}
            onChange={(v) => set("marquee", { fixedRatio: v === "free" ? null : Number(v) })}
            options={[["free", "Free"], ["1", "1:1"], [String(4 / 3), "4:3"], [String(3 / 2), "3:2"], [String(16 / 9), "16:9"]]}
          />
          <SelectAndMaskButton />
        </Group>
      );
    case "lasso":
    case "polygon-lasso":
      return (
        <Group>
          <ModeControl value={o.lasso.mode} onChange={(mode) => set("lasso", { mode })} />
          <Num label="Feather" value={o.lasso.feather} onChange={(feather) => set("lasso", { feather })} min={0} max={250} step={0.5} decimals={1} unit="px" />
          <Check label="Anti-alias" checked={o.lasso.antiAlias} onChange={(antiAlias) => set("lasso", { antiAlias })} />
          {tool === "polygon-lasso" && <span className="text-[11px] text-muted">Click to add points · double-click or Enter to close · Backspace removes a point</span>}
          <SelectAndMaskButton />
        </Group>
      );
    case "magic-wand":
      return (
        <Group>
          <ModeControl value={o.wand.mode} onChange={(mode) => set("wand", { mode })} />
          <Num label="Tolerance" value={o.wand.tolerance} onChange={(tolerance) => set("wand", { tolerance })} min={0} max={255} />
          <Check label="Anti-alias" checked={o.wand.antiAlias} onChange={(antiAlias) => set("wand", { antiAlias })} />
          <Check label="Contiguous" checked={o.wand.contiguous} onChange={(contiguous) => set("wand", { contiguous })} />
          <Check label="Sample all layers" checked={o.wand.sampleMerged} onChange={(sampleMerged) => set("wand", { sampleMerged })} />
          <SelectAndMaskButton />
        </Group>
      );
    case "quick-selection":
      return (
        <Group>
          <ModeControl value={o.quick.mode} onChange={(mode) => set("quick", { mode })} intersect={false} />
          <Num label="Size" value={o.quick.size} onChange={(size) => set("quick", { size })} min={1} max={1000} unit="px" />
          <Check label="Sample all layers" checked={o.quick.sampleAllLayers} onChange={(sampleAllLayers) => set("quick", { sampleAllLayers })} />
          <Check label="Auto-Enhance" checked={o.quick.autoEnhance} onChange={(autoEnhance) => set("quick", { autoEnhance })} title="Refine the brushed edges when the drag ends" />
          <SelectAndMaskButton />
        </Group>
      );
    case "bucket":
      return (
        <Group>
          <Select
            ariaLabel="Fill source"
            value={o.bucket.fill}
            onChange={(fill) => set("bucket", { fill })}
            options={[
              ["foreground", "Foreground"],
              ["pattern", "Pattern"],
            ]}
          />
          {o.bucket.fill === "pattern" && <PatternPicker value={o.bucket.pattern} name={o.bucket.patternName} onChange={(p) => set("bucket", { pattern: p.key, patternName: p.name })} />}
          <Num label="Tolerance" value={o.bucket.tolerance} onChange={(tolerance) => set("bucket", { tolerance })} min={0} max={255} />
          <Num label="Opacity" value={o.bucket.opacity} onChange={(opacity) => set("bucket", { opacity })} min={0.01} max={1} step={0.01} scale={100} unit="%" />
          <Select<BlendMode> ariaLabel="Blend mode" value={o.bucket.blendMode} onChange={(blendMode) => set("bucket", { blendMode })} options={BLEND_OPTIONS} />
          <Check label="Anti-alias" checked={o.bucket.antiAlias} onChange={(antiAlias) => set("bucket", { antiAlias })} />
          <Check label="Contiguous" checked={o.bucket.contiguous} onChange={(contiguous) => set("bucket", { contiguous })} />
          <Check label="All layers" checked={o.bucket.sampleMerged} onChange={(sampleMerged) => set("bucket", { sampleMerged })} />
        </Group>
      );
    case "gradient":
      return <GradientOptions />;
    case "eyedropper":
      return (
        <Group>
          <Select ariaLabel="Sample size" value={String(o.eyedropper.radius)} onChange={(v) => set("eyedropper", { radius: Number(v) })} options={[["0", "Point sample"], ["1", "3 × 3 average"], ["2", "5 × 5 average"], ["5", "11 × 11 average"], ["15", "31 × 31 average"]]} />
          <Check label="Sample all layers" checked={o.eyedropper.merged} onChange={(merged) => set("eyedropper", { merged })} />
          <span className="text-[11px] text-muted">Alt-click sets the background color</span>
        </Group>
      );
    case "crop":
      return (
        <Group>
          <Select
            ariaLabel="Aspect ratio"
            value={String(o.crop.ratio ?? "free")}
            onChange={(v) => set("crop", { ratio: v === "free" ? null : Number(v) })}
            options={[["free", "Ratio: free"], ["1", "1:1"], [String(4 / 3), "4:3"], [String(3 / 2), "3:2"], [String(16 / 9), "16:9"], [String(3 / 4), "3:4"], [String(2 / 3), "2:3"], [String(9 / 16), "9:16"]]}
          />
          <Check label="Delete cropped pixels" checked={o.crop.deleteCropped} onChange={(deleteCropped) => set("crop", { deleteCropped })} />
          {crop.active && (
            <>
              <span className="text-[11px] tabular-nums text-muted">
                {crop.w} × {crop.h} px
              </span>
              <Button onClick={() => cancelCrop()}>
                <X size={13} /> Cancel
              </Button>
              <Button variant="primary" onClick={() => void commitCrop()}>
                <CheckIcon size={13} /> Crop
              </Button>
            </>
          )}
        </Group>
      );
    case "transform":
      return (
        <Group>
          {tf.active && !tf.free && (
            <>
              <Num label="W" value={tf.sx} onChange={(sx) => setTransformParams({ sx }, redraw)} min={0.01} max={20} step={0.01} scale={100} unit="%" decimals={1} />
              <Num label="H" value={tf.sy} onChange={(sy) => setTransformParams({ sy }, redraw)} min={0.01} max={20} step={0.01} scale={100} unit="%" decimals={1} />
              <Num label="Angle" value={(tf.rot * 180) / Math.PI} onChange={(d) => setTransformParams({ rot: (d * Math.PI) / 180 }, redraw)} min={-180} max={180} step={0.1} decimals={1} unit="°" />
            </>
          )}
          {tf.free && <span className="text-[11px] text-muted">Distort mode (Ctrl-drag corners)</span>}
          <span className="text-[11px] text-muted">Drag corners to scale (Shift: free ratio, Alt: from center) · drag outside to rotate · Ctrl-drag a corner to distort</span>
          <Button
            onClick={() =>
              void cancelTransform().then(() => useTools.getState().setTool("move"))
            }
          >
            <X size={13} /> Cancel
          </Button>
          <Button variant="primary" onClick={() => void commitTransform().then(() => useTools.getState().setTool("move"))}>
            <CheckIcon size={13} /> Apply
          </Button>
        </Group>
      );
    case "text":
      return <TextOptions />;
    case "shape-rect":
    case "shape-ellipse":
    case "shape-polygon":
    case "shape-line":
      return (
        <Group>
          {tool !== "shape-line" ? (
            <>
              <Check label="Fill (foreground)" checked={o.shape.fill} onChange={(fill) => set("shape", { fill })} />
              <Check label="Stroke (background)" checked={o.shape.stroke} onChange={(stroke) => set("shape", { stroke })} />
              <Num label="Stroke width" value={o.shape.strokeWidth} onChange={(strokeWidth) => set("shape", { strokeWidth })} min={0.5} max={500} step={0.5} decimals={1} unit="px" />
            </>
          ) : (
            <Num label="Weight" value={o.shape.lineWidth} onChange={(lineWidth) => set("shape", { lineWidth })} min={0.5} max={500} step={0.5} decimals={1} unit="px" />
          )}
          {tool === "shape-rect" && <Num label="Radius" value={o.shape.radius} onChange={(radius) => set("shape", { radius })} min={0} max={2000} unit="px" />}
          {tool === "shape-polygon" && (
            <>
              <Num label="Sides" value={o.shape.sides} onChange={(sides) => set("shape", { sides })} min={3} max={100} />
              <Check label="Star" checked={o.shape.star} onChange={(star) => set("shape", { star })} />
            </>
          )}
        </Group>
      );
    case "pen":
      return (
        <Group>
          <Segmented
            ariaLabel="Pen mode"
            value={o.pen.mode}
            onChange={(mode) => set("pen", { mode })}
            options={[
              { value: "shape", label: "Shape" },
              { value: "path", label: "Path" },
              { value: "selection", label: "Selection" },
            ]}
          />
          {o.pen.mode === "path" && (
            <>
              <Select ariaLabel="Path operation" value={o.pen.op} onChange={(op) => set("pen", { op })} options={PATH_OPS} />
              <Check label="Auto Add/Delete" checked={o.pen.autoAddDelete} onChange={(autoAddDelete) => set("pen", { autoAddDelete })} title="Clicking a segment of the active path adds an anchor; clicking an anchor deletes it" />
            </>
          )}
          <span className="text-[11px] text-muted">Click to add points, drag to curve · click the first point or press Enter to finish · Esc cancels</span>
        </Group>
      );
    case "path-select":
    case "direct-select":
      return (
        <Group>
          {tool === "path-select" && <Select ariaLabel="Path operation" value={pathOp} onChange={(op) => { if (doc && setSelectedOp(doc, op)) setPathOp(op); }} options={PATH_OPS} />}
          <span className="text-[11px] text-muted">
            {tool === "path-select" ? "Click a subpath to select it, Shift adds · drag moves, Alt-drag copies · Delete removes" : "Click anchors or segments, Shift adds · drag handles, Alt breaks a smooth point · Alt-click an anchor makes a corner, Alt-drag pulls handles"}
          </span>
        </Group>
      );
    case "liquify":
      return (
        <Group>
          <Select
            ariaLabel="Liquify tool"
            value={o.liquify.tool}
            onChange={(t) => set("liquify", { tool: t })}
            options={[
              ["forward-warp", "Forward Warp"],
              ["reconstruct", "Reconstruct"],
              ["smooth", "Smooth"],
              ["twirl-clockwise", "Twirl Clockwise"],
              ["twirl-counter-clockwise", "Twirl Counter-clockwise"],
              ["pucker", "Pucker"],
              ["bloat", "Bloat"],
              ["push-left", "Push Left"],
            ]}
          />
          <Num label="Size" value={o.liquify.size} onChange={(size) => set("liquify", { size })} min={5} max={2000} unit="px" />
          <Num label="Density" value={o.liquify.density} onChange={(density) => set("liquify", { density })} min={0} max={1} step={0.01} scale={100} unit="%" />
          <Num label="Rate" value={o.liquify.rate} onChange={(rate) => set("liquify", { rate })} min={0.01} max={1} step={0.01} scale={100} unit="%" />
          <Num label="Pressure" value={o.liquify.pressure} onChange={(pressure) => set("liquify", { pressure })} min={0.01} max={1} step={0.01} scale={100} unit="%" />
          {liquify && (
            <>
              <Button onClick={() => void resetLiquify()}>Reset</Button>
              <Button onClick={() => void endLiquify(false).then(() => useTools.getState().setTool("move"))}>
                <X size={13} /> Cancel
              </Button>
              <Button variant="primary" onClick={() => void endLiquify(true).then(() => useTools.getState().setTool("move"))}>
                <CheckIcon size={13} /> Apply
              </Button>
            </>
          )}
        </Group>
      );
    case "patch":
      return <span className="text-[11px] text-muted">Draw around the area to repair, then drag the selection onto clean texture.</span>;
    case "content-aware-move":
      return (
        <Group>
          <Segmented
            ariaLabel="Content-Aware Move mode"
            value={o.contentAwareMove.mode}
            onChange={(mode) => set("contentAwareMove", { mode })}
            options={[
              { value: "move", label: "Move" },
              { value: "extend", label: "Extend" },
            ]}
          />
          <Num label="Structure" value={o.contentAwareMove.structure} onChange={(structure) => set("contentAwareMove", { structure: Math.round(structure) })} min={1} max={7} />
          <Num label="Color" value={o.contentAwareMove.color} onChange={(color) => set("contentAwareMove", { color: Math.round(color) })} min={0} max={10} />
          <Check label="Sample All Layers" checked={o.contentAwareMove.sampleAllLayers} onChange={(sampleAllLayers) => set("contentAwareMove", { sampleAllLayers })} />
          <span className="text-[11px] text-muted">Draw around an object, then drag it to a new place</span>
        </Group>
      );
    case "puppet-warp":
      return (
        <Group>
          <Select
            ariaLabel="Puppet mode"
            value={puppet.mode}
            onChange={(mode) => setPuppetOptions({ mode })}
            options={[
              ["rigid", "Rigid"],
              ["normal", "Normal"],
              ["distort", "Distort"],
            ]}
          />
          <Select
            ariaLabel="Mesh density"
            value={puppet.density}
            onChange={(density) => setPuppetOptions({ density })}
            options={[
              ["fewer", "Density: Fewer"],
              ["normal", "Density: Normal"],
              ["more", "Density: More"],
            ]}
          />
          <Check label="Show Mesh" checked={puppet.showMesh} onChange={(showMesh) => setPuppetOptions({ showMesh })} />
          {puppet.selected !== null && (
            <>
              <Num label="Rotate" value={puppet.rotation} onChange={(rotation) => setSelectedPinProp({ rotation })} min={-180} max={180} decimals={1} unit="°" />
              <Button onClick={() => setSelectedPinProp({ depth: puppet.depth - 1 })} title="Send pin backward">
                Depth −
              </Button>
              <Button onClick={() => setSelectedPinProp({ depth: puppet.depth + 1 })} title="Bring pin forward">
                Depth +
              </Button>
            </>
          )}
          <span className="text-[11px] text-muted">{puppet.pinCount} {puppet.pinCount === 1 ? "pin" : "pins"} · Click to add, drag to deform, Delete removes</span>
          <Button onClick={() => resetPuppetPins()}>Reset</Button>
          <Button onClick={() => void endPuppetWarp(false).then(() => useTools.getState().setTool("move"))}>
            <X size={13} /> Cancel
          </Button>
          <Button variant="primary" onClick={() => void endPuppetWarp(true).then(() => useTools.getState().setTool("move"))}>
            <CheckIcon size={13} /> Apply
          </Button>
        </Group>
      );
    case "perspective-warp":
      return (
        <Group>
          <Segmented
            ariaLabel="Perspective Warp mode"
            value={persp.mode}
            onChange={(mode) => setPerspectiveMode(mode)}
            options={[
              { value: "layout", label: "Layout" },
              { value: "warp", label: "Warp" },
            ]}
          />
          {persp.mode === "warp" ? (
            <>
              <Button onClick={() => straightenPerspectiveWarp("vertical")}>Vertical</Button>
              <Button onClick={() => straightenPerspectiveWarp("horizontal")}>Horizontal</Button>
              <Button onClick={() => straightenPerspectiveWarp("both")}>Auto Level</Button>
            </>
          ) : (
            <span className="text-[11px] text-muted">{persp.quadCount} {persp.quadCount === 1 ? "plane" : "planes"} · Drag to draw planes, snap edges, then switch to Warp</span>
          )}
          <Button onClick={() => resetPerspectiveWarp()}>Reset</Button>
          <Button onClick={() => void endPerspectiveWarp(false).then(() => useTools.getState().setTool("move"))}>
            <X size={13} /> Cancel
          </Button>
          <Button variant="primary" disabled={persp.mode !== "warp"} onClick={() => void endPerspectiveWarp(true).then(() => useTools.getState().setTool("move"))}>
            <CheckIcon size={13} /> Apply
          </Button>
        </Group>
      );
    case "move":
      return (
        <Group>
          <AlignButtons />
          <Check label="Align to canvas" checked={o.move.alignToCanvas} onChange={(alignToCanvas) => set("move", { alignToCanvas })} title="Align buttons use the canvas instead of the selection or the selected layers" />
          <span className="text-[11px] text-muted">Drag to move the selected layers (or the selected pixels) · arrow keys nudge by 1 px (Shift: 10 px) · drag from the rulers to add guides</span>
        </Group>
      );
    case "hand":
      return <span className="text-[11px] text-muted">Drag to pan · hold Space with any tool</span>;
    case "zoom":
      return <span className="text-[11px] text-muted">Click to zoom in · Alt-click to zoom out · drag left/right to zoom continuously</span>;
    default:
      return null;
  }
}

export function OptionsBar() {
  const tool = useTools((s) => s.tool);
  const Icon = TOOL_ICONS[tool];
  return (
    <div className="flex h-9 shrink-0 items-center gap-3 overflow-x-auto border-b border-line bg-panel px-3" aria-label="Tool options">
      <span className="flex shrink-0 items-center gap-1.5 text-xs font-medium text-fg">
        <Icon size={14} /> {toolLabel(tool)}
      </span>
      <Sep />
      <ToolSpecific />
    </div>
  );
}
