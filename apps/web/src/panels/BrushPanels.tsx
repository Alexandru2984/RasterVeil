// Brushes (presets) and Brush Settings panels, and the tip and pattern pickers.

import type { AngleControl, DualMode, TextureMode } from "@rasterveil/wasm-bridge";
import * as Popover from "@radix-ui/react-popover";
import { FolderInput, Plus, Trash } from "lucide-react";
import { useEffect, useState, type ReactNode } from "react";
import { engine } from "../engine/client";
import { baseName } from "../lib/format";
import { pickFiles } from "../menus/files";
import { deletePreset, importAbr, presetOf, useBrushes, type AssetEntry, type BrushPreset } from "../state/brushes";
import { useTools, type BrushEngine, type BrushOptions } from "../state/tools";
import { notifyError, useUi } from "../state/ui";
import { getAsset, type AssetKind } from "../storage/assets";
import { brushKey, type BrushKey } from "../tools/paint";
import { Check, cx, IconButton, percent, Section, Select, Slider } from "../ui/controls";

// ---------------------------------------------------------------- thumbnails

const thumbCache = new Map<string, Promise<string | null>>();

/** A data URL of a stored tip (black on white) or pattern, at most `size` px. */
function thumbUrl(kind: AssetKind, key: string, size: number): Promise<string | null> {
  const id = `${kind}:${key}:${size}`;
  let p = thumbCache.get(id);
  if (!p) {
    p = getAsset(kind, key)
      .then((a) => {
        if (!a) return null;
        const src = document.createElement("canvas");
        src.width = a.width;
        src.height = a.height;
        const bytes = new Uint8Array(a.data);
        const rgba = new Uint8ClampedArray(a.width * a.height * 4);
        if (kind === "pattern") rgba.set(bytes);
        else bytes.forEach((v, i) => rgba.set([255 - v, 255 - v, 255 - v, 255], i * 4));
        src.getContext("2d")?.putImageData(new ImageData(rgba, a.width, a.height), 0, 0);
        const k = Math.min(1, size / Math.max(a.width, a.height));
        const out = document.createElement("canvas");
        out.width = Math.max(1, Math.round(a.width * k));
        out.height = Math.max(1, Math.round(a.height * k));
        const g = out.getContext("2d");
        if (!g) return null;
        g.imageSmoothingQuality = "high";
        g.drawImage(src, 0, 0, out.width, out.height);
        return out.toDataURL();
      })
      .catch(() => null);
    thumbCache.set(id, p);
  }
  return p;
}

export function AssetThumb({ kind, assetKey, size = 32, hardness = 1 }: { kind: AssetKind; assetKey: string | null; size?: number; hardness?: number }) {
  const [url, setUrl] = useState<string | null>(null);
  useEffect(() => {
    let live = true;
    setUrl(null);
    if (assetKey) void thumbUrl(kind, assetKey, size * 2).then((u) => live && setUrl(u));
    return () => {
      live = false;
    };
  }, [kind, assetKey, size]);
  const box = "flex shrink-0 items-center justify-center overflow-hidden rounded-[2px] border border-line bg-white";
  if (!assetKey) {
    // The computed round tip.
    const edge = 50 + 20 * hardness;
    return (
      <span className={box} style={{ width: size, height: size }} aria-hidden>
        <span className="block rounded-full" style={{ width: size * 0.7, height: size * 0.7, background: `radial-gradient(circle, #000 ${Math.round(hardness * 68)}%, transparent ${edge}%)` }} />
      </span>
    );
  }
  return (
    <span className={box} style={{ width: size, height: size }} aria-hidden>
      {url ? <img src={url} alt="" className="max-h-full max-w-full" draggable={false} /> : <span className="text-[9px] text-muted">…</span>}
    </span>
  );
}

// ------------------------------------------------------------------ pickers

function PickerGrid({ children }: { children: ReactNode }) {
  return <div className="grid max-h-56 grid-cols-5 gap-1 overflow-y-auto">{children}</div>;
}

function PickerItem({ label, selected, onPick, children }: { label: string; selected: boolean; onPick: () => void; children: ReactNode }) {
  return (
    <Popover.Close asChild>
      <button type="button" aria-label={label} title={label} aria-pressed={selected} onClick={onPick} className={cx("rounded p-0.5 hover:bg-hover", selected && "outline outline-1 outline-accent")}>
        {children}
      </button>
    </Popover.Close>
  );
}

/** `value` is the visible text: it is part of the accessible name, so voice control finds the button by what it shows. */
function PickerButton({ label, value, children, menu }: { label: string; value: string; children: ReactNode; menu: ReactNode }) {
  return (
    <Popover.Root>
      <Popover.Trigger asChild>
        <button type="button" aria-label={`${label}: ${value}`} className="flex items-center gap-1.5 rounded border border-line bg-input px-1 py-0.5 text-[11px] text-fg hover:border-accent">
          {children}
          <span aria-hidden className="text-muted">▾</span>
        </button>
      </Popover.Trigger>
      <Popover.Portal>
        <Popover.Content side="bottom" align="start" sideOffset={4} className="z-50 w-64 rounded border border-line bg-panel p-2 shadow-xl" onKeyDown={(e) => e.stopPropagation()}>
          {menu}
        </Popover.Content>
      </Popover.Portal>
    </Popover.Root>
  );
}

/** The round tip or one of the stored sampled tips. */
export function TipPicker({ value, name, hardness, onChange, label = "Brush tip" }: { value: string | null; name: string; hardness: number; onChange: (tip: AssetEntry | null) => void; label?: string }) {
  const tips = useBrushes((s) => s.tips);
  return (
    <PickerButton
      label={label}
      value={value ? name : "Round"}
      menu={
        <PickerGrid>
          <PickerItem label="Round" selected={value === null} onPick={() => onChange(null)}>
            <AssetThumb kind="brush-tip" assetKey={null} hardness={hardness} />
          </PickerItem>
          {tips.map((t) => (
            <PickerItem key={t.key} label={t.name} selected={value === t.key} onPick={() => onChange(t)}>
              <AssetThumb kind="brush-tip" assetKey={t.key} />
            </PickerItem>
          ))}
        </PickerGrid>
      }
    >
      <AssetThumb kind="brush-tip" assetKey={value} hardness={hardness} size={20} />
      <span className="max-w-28 truncate">{value ? name : "Round"}</span>
    </PickerButton>
  );
}

/** One of the stored patterns (Edit ▸ Define Pattern adds more). */
export function PatternPicker({ value, name, onChange, label = "Pattern" }: { value: string | null; name: string; onChange: (p: AssetEntry) => void; label?: string }) {
  const patterns = useBrushes((s) => s.patterns);
  const removePattern = useBrushes((s) => s.removePattern);
  return (
    <PickerButton
      label={label}
      value={value ? name || "Pattern" : "Choose…"}
      menu={
        patterns.length === 0 ? (
          <p className="text-[11px] text-muted">No patterns yet: select an area and choose Edit ▸ Define Pattern.</p>
        ) : (
          <>
            <PickerGrid>
              {patterns.map((p) => (
                <PickerItem key={p.key} label={p.name} selected={value === p.key} onPick={() => onChange(p)}>
                  <AssetThumb kind="pattern" assetKey={p.key} />
                </PickerItem>
              ))}
            </PickerGrid>
            {value && patterns.some((p) => p.key === value) && (
              <div className="mt-2 flex justify-end gap-1 border-t border-line pt-1">
                <button type="button" className="rounded px-1.5 py-0.5 text-[11px] text-muted hover:bg-hover hover:text-fg" onClick={() => useUi.getState().openDialog({ kind: "rename-asset", asset: "pattern", id: value })}>
                  Rename…
                </button>
                <button type="button" className="rounded px-1.5 py-0.5 text-[11px] text-muted hover:bg-hover hover:text-fg" onClick={() => removePattern(value)}>
                  Delete
                </button>
              </div>
            )}
          </>
        )
      }
    >
      {value ? <AssetThumb kind="pattern" assetKey={value} size={20} /> : <span className="h-5 w-5 rounded-[2px] border border-dashed border-line" />}
      <span className="max-w-28 truncate">{value ? name || "Pattern" : "Choose…"}</span>
    </PickerButton>
  );
}

// ------------------------------------------------------------ brush target

/** The painting tool whose brush the panels edit: the active one, or the Brush. */
function useBrushTarget(): { key: BrushKey; o: BrushOptions; set: (p: Partial<BrushOptions>) => void; setEngine: (p: Partial<BrushEngine>) => void } {
  const tool = useTools((s) => s.tool);
  const key = brushKey(tool) ?? "brush";
  const o = useTools((s) => s.options[key]);
  const set = (p: Partial<BrushOptions>) => useTools.getState().setOptions(key, p);
  const setEngine = (p: Partial<BrushEngine>) => set({ engine: { ...useTools.getState().options[key].engine, ...p } });
  return { key, o, set, setEngine };
}

// ------------------------------------------------------------- Brushes panel

function presetSize(p: BrushPreset): string {
  return `${Math.round(p.brush.size)}`;
}

export async function importBrushFile(file: File): Promise<void> {
  const ui = useUi.getState();
  try {
    if (file.size > 256 * 1024 * 1024) throw new Error("The brush file is larger than 256 MB.");
    const bytes = await file.arrayBuffer();
    const abr = await engine().call("read-abr", { bytes }, [bytes]);
    const { added, warnings } = await importAbr(abr, baseName(file.name));
    ui.notify(added ? "success" : "warning", added ? `Imported ${added} ${added === 1 ? "brush" : "brushes"} from ${file.name}.` : `${file.name} has no brushes RasterVeil can read.`, warnings.length ? warnings.join("\n") : undefined);
  } catch (e) {
    notifyError(e);
  }
}

export function BrushesPanel() {
  const presets = useBrushes((s) => s.presets);
  const target = useBrushTarget();
  const [selected, setSelected] = useState<string | null>(null);
  const apply = (p: BrushPreset) => {
    setSelected(p.id);
    const t = useTools.getState();
    // As in Photoshop, picking a brush with a non-painting tool active selects the Brush.
    if (!brushKey(t.tool)) t.setTool("brush");
    const k = brushKey(useTools.getState().tool) ?? "brush";
    useTools.getState().setOptions(k, structuredClone(p.brush));
  };
  const add = () => {
    const o = target.o;
    const name = `${o.engine.tip ? o.engine.tipName : o.hardness >= 0.99 ? "Hard Round" : "Soft Round"} ${Math.round(o.size)}`;
    setSelected(useBrushes.getState().addPreset(name, structuredClone(presetOf(o))));
  };
  return (
    <Section
      title="Brushes"
      actions={
        <div className="flex">
          <IconButton label="Import Brushes… (ABR)" onClick={() => pickFiles({ accept: ".abr" }, ([f]) => f && void importBrushFile(f))}>
            <FolderInput size={14} />
          </IconButton>
          <IconButton label="Create new brush preset" onClick={add}>
            <Plus size={14} />
          </IconButton>
          <IconButton label="Delete brush preset" disabled={!selected} onClick={() => selected && (deletePreset(selected), setSelected(null))}>
            <Trash size={14} />
          </IconButton>
        </div>
      }
    >
      <ul aria-label="Brush presets" className="max-h-64 overflow-y-auto py-1">
        {presets.map((p) => (
          <li key={p.id}>
            <button
              type="button"
              aria-pressed={selected === p.id}
              onClick={() => apply(p)}
              onDoubleClick={() => useUi.getState().openDialog({ kind: "rename-asset", asset: "preset", id: p.id })}
              title="Click to use; double-click to rename"
              className={cx("flex w-full items-center gap-2 px-2 py-0.5 text-left text-[11px] hover:bg-hover", selected === p.id && "bg-selected")}
            >
              <AssetThumb kind="brush-tip" assetKey={p.brush.engine.tip} hardness={p.brush.hardness} size={28} />
              <span className="min-w-0 flex-1 truncate">{p.name}</span>
              <span className="text-muted">{presetSize(p)}</span>
            </button>
          </li>
        ))}
      </ul>
    </Section>
  );
}

// ------------------------------------------------------ Brush Settings panel

type Page = "tip" | "shape" | "scattering" | "texture" | "dual" | "color" | "transfer";

const PAGES: { id: Page; label: string; section?: keyof BrushEngine }[] = [
  { id: "tip", label: "Brush Tip Shape" },
  { id: "shape", label: "Shape Dynamics", section: "shape" },
  { id: "scattering", label: "Scattering", section: "scattering" },
  { id: "texture", label: "Texture", section: "texture" },
  { id: "dual", label: "Dual Brush", section: "dual" },
  { id: "color", label: "Color Dynamics", section: "color" },
  { id: "transfer", label: "Transfer", section: "transfer" },
];

type Control = "off" | "fade" | "pressure";

function ControlSelect({ label, value, onChange, fade, onFade, fadeOption = true }: { label: string; value: Control; onChange: (c: Control) => void; fade: number; onFade: (n: number) => void; fadeOption?: boolean }) {
  return (
    <div className="grid gap-1">
      <label className="flex items-center justify-between gap-2 text-[11px] text-muted">
        {label}
        <Select<Control> ariaLabel={label} value={value} onChange={onChange} options={[["off", "Off"], ...(fadeOption ? ([["fade", "Fade"]] as const) : []), ["pressure", "Pen Pressure"]]} />
      </label>
      {value === "fade" && <Slider label={`${label} fade steps`} value={fade} onChange={(v) => onFade(Math.round(v))} min={1} max={9999} />}
    </div>
  );
}

const TEXTURE_MODES: readonly (readonly [TextureMode, string])[] = [
  ["multiply", "Multiply"],
  ["subtract", "Subtract"],
  ["darken", "Darken"],
  ["color-burn", "Color Burn"],
];

const DUAL_MODES: readonly (readonly [DualMode, string])[] = [
  ["multiply", "Multiply"],
  ["darken", "Darken"],
  ["overlay", "Overlay"],
  ["color-dodge", "Color Dodge"],
  ["color-burn", "Color Burn"],
  ["linear-burn", "Linear Burn"],
  ["hard-mix", "Hard Mix"],
];

const ANGLE_CONTROLS: readonly (readonly [AngleControl, string])[] = [
  ["off", "Off"],
  ["direction", "Direction"],
  ["initial-direction", "Initial Direction"],
  ["tilt", "Pen Tilt"],
];

function PageBody({ page, t }: { page: Page; t: ReturnType<typeof useBrushTarget> }) {
  const { o, set, setEngine } = t;
  const e = o.engine;
  switch (page) {
    case "tip":
      return (
        <>
          <TipPicker value={e.tip} name={e.tipName} hardness={o.hardness} onChange={(tip) => setEngine({ tip: tip?.key ?? null, tipName: tip?.name ?? "Round" })} />
          <Slider label="Size" value={o.size} onChange={(size) => set({ size })} min={1} max={2500} unit="px" />
          <div className="flex gap-3">
            <Check label="Flip X" checked={e.flipX} onChange={(flipX) => setEngine({ flipX })} />
            <Check label="Flip Y" checked={e.flipY} onChange={(flipY) => setEngine({ flipY })} />
          </div>
          <Slider label="Angle" value={o.angle} onChange={(angle) => set({ angle })} min={-180} max={180} unit="°" />
          <Slider label="Roundness" value={o.roundness} onChange={(roundness) => set({ roundness })} min={0.05} max={1} step={0.01} display={percent} unit="%" />
          <Slider label="Hardness" value={o.hardness} onChange={(hardness) => set({ hardness })} min={0} max={1} step={0.01} display={percent} unit="%" disabled={e.tip !== null} />
          <Slider label="Spacing" value={o.spacing} onChange={(spacing) => set({ spacing })} min={0.01} max={2} step={0.01} display={percent} unit="%" />
        </>
      );
    case "shape": {
      const s = e.shape;
      const put = (p: Partial<BrushEngine["shape"]>) => setEngine({ shape: { ...s, ...p, on: true } });
      const control: Control = o.pressureSize ? "pressure" : s.sizeFade > 0 ? "fade" : "off";
      return (
        <>
          <Slider label="Size Jitter" value={o.sizeJitter} onChange={(sizeJitter) => (set({ sizeJitter }), put({}))} min={0} max={1} step={0.01} display={percent} unit="%" />
          <ControlSelect
            label="Size Control"
            value={control}
            onChange={(c) => {
              set({ pressureSize: c === "pressure" });
              put({ sizeFade: c === "fade" ? s.sizeFade || 25 : 0 });
            }}
            fade={s.sizeFade}
            onFade={(sizeFade) => put({ sizeFade })}
          />
          <Slider label="Minimum Diameter" value={s.minSize} onChange={(minSize) => put({ minSize })} min={0} max={1} step={0.01} display={percent} unit="%" />
          <Slider label="Angle Jitter" value={s.angleJitter} onChange={(angleJitter) => put({ angleJitter })} min={0} max={1} step={0.01} display={percent} unit="%" />
          <label className="flex items-center justify-between gap-2 text-[11px] text-muted">
            Angle Control
            <Select<AngleControl> ariaLabel="Angle Control" value={s.angleControl} onChange={(angleControl) => put({ angleControl })} options={ANGLE_CONTROLS} />
          </label>
          <Slider label="Roundness Jitter" value={s.roundnessJitter} onChange={(roundnessJitter) => put({ roundnessJitter })} min={0} max={1} step={0.01} display={percent} unit="%" />
          <Slider label="Minimum Roundness" value={s.minRoundness} onChange={(minRoundness) => put({ minRoundness })} min={0.01} max={1} step={0.01} display={percent} unit="%" />
          <div className="flex gap-3">
            <Check label="Flip X Jitter" checked={s.flipXJitter} onChange={(flipXJitter) => put({ flipXJitter })} />
            <Check label="Flip Y Jitter" checked={s.flipYJitter} onChange={(flipYJitter) => put({ flipYJitter })} />
          </div>
        </>
      );
    }
    case "scattering": {
      const s = e.scattering;
      const put = (p: Partial<BrushEngine["scattering"]>) => setEngine({ scattering: { ...s, ...p, on: true } });
      return (
        <>
          <Slider label="Scatter" value={o.scatter} onChange={(scatter) => (set({ scatter }), put({}))} min={0} max={10} step={0.01} display={percent} unit="%" />
          <Check label="Both Axes" checked={s.bothAxes} onChange={(bothAxes) => put({ bothAxes })} />
          <Slider label="Count" value={s.count} onChange={(count) => put({ count: Math.round(count) })} min={1} max={16} />
          <Slider label="Count Jitter" value={s.countJitter} onChange={(countJitter) => put({ countJitter })} min={0} max={1} step={0.01} display={percent} unit="%" />
        </>
      );
    }
    case "texture": {
      const s = e.texture;
      const put = (p: Partial<BrushEngine["texture"]>) => setEngine({ texture: { ...s, ...p, on: true } });
      return (
        <>
          <div className="flex items-center justify-between gap-2">
            <PatternPicker value={s.pattern} name={s.patternName} onChange={(p) => put({ pattern: p.key, patternName: p.name })} label="Texture pattern" />
            <Check label="Invert" checked={s.invert} onChange={(invert) => put({ invert })} />
          </div>
          <Slider label="Scale" value={s.scale} onChange={(scale) => put({ scale })} min={0.01} max={10} step={0.01} display={percent} unit="%" />
          <Slider label="Brightness" value={s.brightness} onChange={(brightness) => put({ brightness })} min={-1} max={1} step={0.01} display={{ to: (v) => v * 150, from: (v) => v / 150, decimals: 0 }} />
          <Slider label="Contrast" value={s.contrast} onChange={(contrast) => put({ contrast })} min={-1} max={1} step={0.01} display={{ to: (v) => v * 100, from: (v) => v / 100, decimals: 0 }} />
          <Check label="Texture Each Tip" checked={s.eachTip} onChange={(eachTip) => put({ eachTip })} />
          <label className="flex items-center justify-between gap-2 text-[11px] text-muted">
            Mode
            <Select<TextureMode> ariaLabel="Texture mode" value={s.mode} onChange={(mode) => put({ mode })} options={TEXTURE_MODES} />
          </label>
          <Slider label="Depth" value={s.depth} onChange={(depth) => put({ depth })} min={0} max={1} step={0.01} display={percent} unit="%" />
          <Slider label="Depth Jitter" value={s.depthJitter} onChange={(depthJitter) => put({ depthJitter })} min={0} max={1} step={0.01} display={percent} unit="%" disabled={!s.eachTip} />
        </>
      );
    }
    case "dual": {
      const s = e.dual;
      const put = (p: Partial<BrushEngine["dual"]>) => setEngine({ dual: { ...s, ...p, on: true } });
      return (
        <>
          <label className="flex items-center justify-between gap-2 text-[11px] text-muted">
            Mode
            <Select<DualMode> ariaLabel="Dual brush mode" value={s.mode} onChange={(mode) => put({ mode })} options={DUAL_MODES} />
          </label>
          <div className="flex items-center justify-between gap-2">
            <TipPicker label="Dual brush tip" value={s.tip} name={s.tipName} hardness={s.hardness} onChange={(tip) => put({ tip: tip?.key ?? null, tipName: tip?.name ?? "Round" })} />
            <Check label="Flip" checked={s.flip} onChange={(flip) => put({ flip })} />
          </div>
          <Slider label="Dual Size" value={s.size} onChange={(size) => put({ size })} min={1} max={2500} unit="px" />
          <Slider label="Dual Spacing" value={s.spacing} onChange={(spacing) => put({ spacing })} min={0.01} max={2} step={0.01} display={percent} unit="%" />
          <Slider label="Dual Scatter" value={s.scatter} onChange={(scatter) => put({ scatter })} min={0} max={10} step={0.01} display={percent} unit="%" />
          <Check label="Both Axes" checked={s.bothAxes} onChange={(bothAxes) => put({ bothAxes })} />
          <Slider label="Dual Count" value={s.count} onChange={(count) => put({ count: Math.round(count) })} min={1} max={16} />
        </>
      );
    }
    case "color": {
      const s = e.color;
      const put = (p: Partial<BrushEngine["color"]>) => setEngine({ color: { ...s, ...p, on: true } });
      return (
        <>
          <Check label="Apply Per Tip" checked={s.perTip} onChange={(perTip) => put({ perTip })} />
          <Slider label="Foreground/Background Jitter" value={s.fgBgJitter} onChange={(fgBgJitter) => put({ fgBgJitter })} min={0} max={1} step={0.01} display={percent} unit="%" />
          <ControlSelect label="Foreground/Background Control" value={s.fgBgPressure ? "pressure" : "off"} onChange={(c) => put({ fgBgPressure: c === "pressure" })} fade={0} onFade={() => undefined} fadeOption={false} />
          <Slider label="Hue Jitter" value={s.hue} onChange={(hue) => put({ hue })} min={0} max={1} step={0.01} display={percent} unit="%" />
          <Slider label="Saturation Jitter" value={s.saturation} onChange={(saturation) => put({ saturation })} min={0} max={1} step={0.01} display={percent} unit="%" />
          <Slider label="Brightness Jitter" value={s.brightness} onChange={(brightness) => put({ brightness })} min={0} max={1} step={0.01} display={percent} unit="%" />
          <Slider label="Purity" value={s.purity} onChange={(purity) => put({ purity })} min={-1} max={1} step={0.01} display={percent} unit="%" />
        </>
      );
    }
    case "transfer": {
      const s = e.transfer;
      const put = (p: Partial<BrushEngine["transfer"]>) => setEngine({ transfer: { ...s, ...p, on: true } });
      const opacity: Control = o.pressureOpacity ? "pressure" : s.opacityFade > 0 ? "fade" : "off";
      const flow: Control = s.pressureFlow ? "pressure" : s.flowFade > 0 ? "fade" : "off";
      return (
        <>
          <Slider label="Opacity Jitter" value={s.opacityJitter} onChange={(opacityJitter) => put({ opacityJitter })} min={0} max={1} step={0.01} display={percent} unit="%" />
          <ControlSelect
            label="Opacity Control"
            value={opacity}
            onChange={(c) => {
              set({ pressureOpacity: c === "pressure" });
              put({ opacityFade: c === "fade" ? s.opacityFade || 25 : 0 });
            }}
            fade={s.opacityFade}
            onFade={(opacityFade) => put({ opacityFade })}
          />
          <Slider label="Flow Jitter" value={s.flowJitter} onChange={(flowJitter) => put({ flowJitter })} min={0} max={1} step={0.01} display={percent} unit="%" />
          <ControlSelect label="Flow Control" value={flow} onChange={(c) => put({ pressureFlow: c === "pressure", flowFade: c === "fade" ? s.flowFade || 25 : 0 })} fade={s.flowFade} onFade={(flowFade) => put({ flowFade })} />
        </>
      );
    }
  }
}

export function BrushSettingsPanel() {
  const t = useBrushTarget();
  const [page, setPage] = useState<Page>("tip");
  const tool = useTools((s) => s.tool);
  const e = t.o.engine;
  return (
    <Section title="Brush Settings">
      <div className="grid gap-2 p-2">
        <p className="text-[11px] text-muted">
          Editing the brush of the <span className="text-fg">{brushKey(tool) ? tool.replace(/-/g, " ") : "brush"}</span> tool.
        </p>
        <ul aria-label="Brush settings sections" className="grid gap-px">
          {PAGES.map((p) => {
            const section = p.section;
            const on = section ? (e[section] as { on: boolean }).on : true;
            return (
              <li key={p.id} className={cx("flex items-center gap-1.5 rounded px-1", page === p.id && "bg-selected")}>
                {section ? (
                  <input
                    type="checkbox"
                    aria-label={`Use ${p.label}`}
                    checked={on}
                    onChange={(ev) => t.setEngine({ [section]: { ...(e[section] as object), on: ev.currentTarget.checked } } as Partial<BrushEngine>)}
                    className="accent-accent"
                  />
                ) : (
                  <span className="w-[13px]" />
                )}
                <button type="button" aria-pressed={page === p.id} onClick={() => setPage(p.id)} className="flex-1 py-0.5 text-left text-[11px] hover:text-fg">
                  {p.label}
                </button>
              </li>
            );
          })}
        </ul>
        <div role="group" aria-label={PAGES.find((p) => p.id === page)?.label} className="grid gap-2 border-t border-line pt-2">
          <PageBody page={page} t={t} />
        </div>
      </div>
    </Section>
  );
}
