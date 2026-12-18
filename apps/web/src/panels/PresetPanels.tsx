// Swatches, Gradients, Patterns and Styles preset panels with ASE/GRD/PAT/ASL import.

import type { Gradient, LayerEffect } from "@rasterveil/wasm-bridge";
import { Ban, Download, FolderInput, Layers, Plus, RotateCcw, Trash } from "lucide-react";
import { useState, type CSSProperties } from "react";
import { gradientCss } from "../dialogs/editors";
import { parseAse, parseAsl, parseGrd, parsePat, serializeAse } from "../lib/adobePresets";
import { fromRgb3, rgb3, toCss, toHex } from "../lib/color";
import { pickFiles } from "../menus/files";
import { run } from "../state/actions";
import { addAsset, useBrushes, type AssetEntry } from "../state/brushes";
import { activeLayer, useActiveDoc } from "../state/docs";
import { usePresets, type GradientPreset, type StylePreset, type SwatchPreset } from "../state/presets";
import { useTools } from "../state/tools";
import { notifyError, useUi } from "../state/ui";
import { gradientPreset } from "../tools/paint";
import { Button, cx, IconButton, Section } from "../ui/controls";
import { AssetThumb } from "./BrushPanels";

const MAX_PRESET_FILE_BYTES = 128 * 1024 * 1024;

function downloadBytes(bytes: Uint8Array<ArrayBuffer>, fileName: string, mime = "application/octet-stream"): void {
  const blob = new Blob([bytes], { type: mime });
  const url = URL.createObjectURL(blob);
  const a = document.createElement("a");
  a.href = url;
  a.download = fileName;
  a.click();
  setTimeout(() => URL.revokeObjectURL(url), 10_000);
}

async function readPresetBytes(file: File): Promise<Uint8Array> {
  if (file.size > MAX_PRESET_FILE_BYTES) throw new Error("The preset file is larger than 128 MB.");
  return new Uint8Array(await file.arrayBuffer());
}

// ------------------------------------------------------------------ Swatches

export async function importAseFile(file: File): Promise<void> {
  const ui = useUi.getState();
  try {
    const bytes = await readPresetBytes(file);
    const parsed = parseAse(bytes);
    const added = usePresets.getState().importSwatches(parsed.map((s) => ({ name: s.name, color: fromRgb3(s.color) })));
    ui.notify(
      added ? "success" : "warning",
      added ? `Imported ${added} ${added === 1 ? "swatch" : "swatches"} from ${file.name}.` : `${file.name} has no readable swatches.`,
    );
  } catch (e) {
    notifyError(e, "Could not import .ase");
  }
}

export function SwatchesPanel() {
  const swatches = usePresets((s) => s.swatches);
  const [selected, setSelected] = useState<string | null>(null);
  const sel = swatches.find((s) => s.id === selected) ?? null;

  const pick = (sw: SwatchPreset, asBackground: boolean) => {
    setSelected(sw.id);
    if (asBackground) useTools.getState().setBackground(sw.color);
    else useTools.getState().setForeground(sw.color);
  };

  const addForeground = () => {
    const fg = useTools.getState().foreground;
    const id = usePresets.getState().addSwatch(toHex(fg).toUpperCase(), fg);
    setSelected(id);
  };

  const exportAse = () => {
    const bytes = serializeAse(swatches.map((s) => ({ name: s.name, color: rgb3(s.color) })));
    downloadBytes(bytes, "rasterveil-swatches.ase");
  };

  return (
    <Section
      title="Swatches"
      actions={
        <div className="flex">
          <IconButton label="Import Swatches… (.ase)" onClick={() => pickFiles({ accept: ".ase" }, ([f]) => f && void importAseFile(f))}>
            <FolderInput size={14} />
          </IconButton>
          <IconButton label="Export Swatches (.ase)" disabled={swatches.length === 0} onClick={exportAse}>
            <Download size={14} />
          </IconButton>
          <IconButton label="Add foreground color to Swatches" onClick={addForeground}>
            <Plus size={14} />
          </IconButton>
          <IconButton label="Delete swatch" disabled={!sel} onClick={() => sel && (usePresets.getState().removeSwatch(sel.id), setSelected(null))}>
            <Trash size={14} />
          </IconButton>
          <IconButton label="Reset default swatches" onClick={() => (usePresets.getState().resetSwatches(), setSelected(null))}>
            <RotateCcw size={13} />
          </IconButton>
        </div>
      }
    >
      <div className="grid gap-1.5 p-2">
        <div className="grid max-h-48 grid-cols-8 gap-1 overflow-y-auto" role="group" aria-label="Color swatches">
          {swatches.map((sw) => (
            <button
              key={sw.id}
              type="button"
              aria-label={`Swatch ${sw.name}`}
              aria-pressed={selected === sw.id}
              title={`${sw.name} (${toHex(sw.color).toUpperCase()}) · Click: foreground, Alt-click: background`}
              onClick={(e) => pick(sw, e.altKey)}
              className={cx("h-6 w-full rounded-[2px] border border-line/80 transition-transform hover:scale-105", selected === sw.id && "ring-1 ring-accent")}
              style={{ background: toCss(sw.color) }}
            />
          ))}
        </div>
        <div className="flex items-center justify-between text-[10px] text-muted">
          <span className="truncate">{sel ? `${sel.name} · ${toHex(sel.color).toUpperCase()}` : "Click: foreground · Alt-click: background"}</span>
          <span>{swatches.length}</span>
        </div>
      </div>
    </Section>
  );
}

// ------------------------------------------------------------------ Gradients

export async function importGrdFile(file: File): Promise<void> {
  const ui = useUi.getState();
  try {
    const bytes = await readPresetBytes(file);
    const gradients = parseGrd(bytes);
    const added = usePresets.getState().importGradients(gradients);
    ui.notify(
      added ? "success" : "warning",
      added ? `Imported ${added} ${added === 1 ? "gradient" : "gradients"} from ${file.name}.` : `${file.name} has no readable gradients.`,
    );
  } catch (e) {
    notifyError(e, "Could not import .grd");
  }
}

export function GradientsPanel() {
  const gradients = usePresets((s) => s.gradients);
  const doc = useActiveDoc();
  const [selected, setSelected] = useState<string | null>(null);
  const sel = gradients.find((g) => g.id === selected) ?? null;

  const selectGradient = (p: GradientPreset) => {
    setSelected(p.id);
    useTools.getState().setOptions("gradient", { preset: "custom", custom: structuredClone(p.gradient), customName: p.name });
    const d = doc;
    const layer = d ? activeLayer(d.info) : null;
    if (d && d.info.session === "none" && layer?.kind === "fill" && layer.fill?.type === "gradient") {
      void run({ cmd: "edit-fill", id: layer.id, fill: { ...layer.fill, gradient: structuredClone(p.gradient) } });
    }
  };

  const addCurrent = () => {
    const t = useTools.getState();
    const g: Gradient = gradientPreset(t.options.gradient.preset, t.foreground, t.background, t.options.gradient.custom);
    const name = t.options.gradient.preset === "custom" && t.options.gradient.customName ? `${t.options.gradient.customName} Copy` : `Gradient ${gradients.length + 1}`;
    const id = usePresets.getState().addGradient(name, g);
    setSelected(id);
  };

  const applyAsFillLayer = () => {
    if (!sel || !doc || doc.info.session !== "none") return;
    void run({
      cmd: "add-fill-layer",
      fill: {
        type: "gradient",
        gradient: structuredClone(sel.gradient),
        shape: useTools.getState().options.gradient.shape,
        start: { x: 0, y: doc.info.height / 2 },
        end: { x: doc.info.width, y: doc.info.height / 2 },
      },
    });
  };

  return (
    <Section
      title="Gradients"
      actions={
        <div className="flex">
          <IconButton label="Import Gradients… (.grd)" onClick={() => pickFiles({ accept: ".grd" }, ([f]) => f && void importGrdFile(f))}>
            <FolderInput size={14} />
          </IconButton>
          <IconButton label="New Gradient Fill Layer from selected" disabled={!sel || !doc || doc.info.session !== "none"} onClick={applyAsFillLayer}>
            <Layers size={14} />
          </IconButton>
          <IconButton label="Save current gradient preset" onClick={addCurrent}>
            <Plus size={14} />
          </IconButton>
          <IconButton label="Delete gradient preset" disabled={!sel} onClick={() => sel && (usePresets.getState().removeGradient(sel.id), setSelected(null))}>
            <Trash size={14} />
          </IconButton>
        </div>
      }
    >
      <div className="grid max-h-56 grid-cols-2 gap-1.5 overflow-y-auto p-2" role="group" aria-label="Gradient presets">
        {gradients.map((p) => (
          <button
            key={p.id}
            type="button"
            aria-label={`Gradient ${p.name}`}
            aria-pressed={selected === p.id}
            title={`${p.name} · Click to use with Gradient tool`}
            onClick={() => selectGradient(p)}
            className={cx("rounded border border-line bg-panel-2 p-1 text-left text-[10px] hover:border-accent", selected === p.id && "border-accent ring-1 ring-accent")}
          >
            <span className="mb-1 block h-4 w-full rounded-[2px] border border-line/50" style={{ background: gradientCss(p.gradient) }} />
            <span className="block truncate text-fg">{p.name}</span>
          </button>
        ))}
      </div>
    </Section>
  );
}

// ------------------------------------------------------------------ Patterns

export async function importPatFile(file: File): Promise<void> {
  const ui = useUi.getState();
  try {
    const bytes = await readPresetBytes(file);
    const patterns = parsePat(bytes);
    let added = 0;
    for (const p of patterns) {
      await addAsset("pattern", p.name, p.width, p.height, p.rgba);
      added++;
    }
    ui.notify(
      added ? "success" : "warning",
      added ? `Imported ${added} ${added === 1 ? "pattern" : "patterns"} from ${file.name}.` : `${file.name} has no readable patterns.`,
    );
  } catch (e) {
    notifyError(e, "Could not import .pat");
  }
}

export function PatternsPanel() {
  const patterns = useBrushes((s) => s.patterns);
  const removePattern = useBrushes((s) => s.removePattern);
  const doc = useActiveDoc();
  const [selected, setSelected] = useState<string | null>(null);
  const sel = patterns.find((p) => p.key === selected) ?? null;

  const selectPattern = (p: AssetEntry) => {
    setSelected(p.key);
    const t = useTools.getState();
    t.setOptions("patternStamp", { pattern: p.key, patternName: p.name });
    t.setOptions("bucket", { fill: "pattern", pattern: p.key, patternName: p.name });
  };

  const fillLayerWithPattern = (p: AssetEntry) => {
    if (!doc || doc.info.session !== "none" || doc.info.activeLayer === null) return;
    void run({ cmd: "fill", id: doc.info.activeLayer, target: doc.target, source: { type: "pattern", id: p.key } }, { busy: "Filling pattern…" });
  };

  return (
    <Section
      title="Patterns"
      actions={
        <div className="flex">
          <IconButton label="Import Patterns… (.pat)" onClick={() => pickFiles({ accept: ".pat" }, ([f]) => f && void importPatFile(f))}>
            <FolderInput size={14} />
          </IconButton>
          <IconButton label="Define Pattern from canvas…" disabled={!doc} onClick={() => useUi.getState().openDialog({ kind: "define-asset", asset: "pattern" })}>
            <Plus size={14} />
          </IconButton>
          <IconButton label="Delete pattern" disabled={!sel} onClick={() => sel && (removePattern(sel.key), setSelected(null))}>
            <Trash size={14} />
          </IconButton>
        </div>
      }
    >
      <div className="grid gap-1.5 p-2">
        {patterns.length === 0 ? (
          <p className="text-[11px] text-muted">No patterns stored. Import a .pat file or use Edit ▸ Define Pattern.</p>
        ) : (
          <div className="grid max-h-48 grid-cols-5 gap-1.5 overflow-y-auto" role="group" aria-label="Pattern presets">
            {patterns.map((p) => (
              <button
                key={p.key}
                type="button"
                aria-label={`Pattern ${p.name}`}
                aria-pressed={selected === p.key}
                title={`${p.name} (${p.width}×${p.height}) · Click to select, double-click to fill layer`}
                onClick={() => selectPattern(p)}
                onDoubleClick={() => fillLayerWithPattern(p)}
                className={cx("flex items-center justify-center rounded border border-line p-0.5 hover:border-accent", selected === p.key && "border-accent ring-1 ring-accent")}
              >
                <AssetThumb kind="pattern" assetKey={p.key} size={38} />
              </button>
            ))}
          </div>
        )}
        {sel && (
          <div className="flex items-center justify-between gap-2 border-t border-line pt-1.5 text-[10px] text-muted">
            <span className="truncate">
              {sel.name} ({sel.width}×{sel.height})
            </span>
            <Button disabled={!doc || doc.info.session !== "none" || doc.info.activeLayer === null} onClick={() => fillLayerWithPattern(sel)}>
              Fill Layer
            </Button>
          </div>
        )}
      </div>
    </Section>
  );
}

// ------------------------------------------------------------------ Styles

export async function importAslFile(file: File): Promise<void> {
  const ui = useUi.getState();
  try {
    const bytes = await readPresetBytes(file);
    const styles = parseAsl(bytes);
    const added = usePresets.getState().importStyles(styles);
    ui.notify(
      added ? "success" : "warning",
      added ? `Imported ${added} ${added === 1 ? "style" : "styles"} from ${file.name}.` : `${file.name} has no readable styles.`,
    );
  } catch (e) {
    notifyError(e, "Could not import .asl");
  }
}

function rgbaCss(c: [number, number, number], a: number): string {
  return `rgba(${Math.round(c[0] * 255)}, ${Math.round(c[1] * 255)}, ${Math.round(c[2] * 255)}, ${a.toFixed(2)})`;
}

/** Lightweight CSS miniature preview approximating a StylePreset's effects. */
function stylePreviewCss(effects: LayerEffect[]): CSSProperties {
  const shadows: string[] = [];
  let background = "linear-gradient(135deg, #64748b, #475569)";
  let border = "1px solid rgba(255,255,255,0.18)";

  for (const fx of effects) {
    if (!fx.enabled) continue;
    switch (fx.type) {
      case "color-overlay":
        background = toCss(fromRgb3(fx.color));
        break;
      case "gradient-overlay":
        background = gradientCss(fx.gradient);
        break;
      case "stroke": {
        const w = Math.max(1, Math.min(4, Math.round(fx.size / 2)));
        border = `${w}px solid ${rgbaCss(fx.color, fx.opacity)}`;
        break;
      }
      case "drop-shadow": {
        const rad = ((180 - fx.angle) * Math.PI) / 180;
        const d = Math.min(6, fx.distance * 0.45);
        const dx = Math.round(Math.cos(rad) * d);
        const dy = Math.round(Math.sin(rad) * d);
        const blur = Math.min(10, Math.round(fx.size * 0.6));
        shadows.push(`${dx}px ${dy}px ${blur}px ${rgbaCss(fx.color, fx.opacity)}`);
        break;
      }
      case "outer-glow":
        shadows.push(`0 0 ${Math.min(12, Math.max(4, Math.round(fx.size * 0.7)))}px ${rgbaCss(fx.color, fx.opacity)}`);
        break;
      case "inner-shadow":
        shadows.push(`inset 2px 2px ${Math.min(8, Math.round(fx.size * 0.6))}px ${rgbaCss(fx.color, fx.opacity)}`);
        break;
      case "inner-glow":
        shadows.push(`inset 0 0 ${Math.min(10, Math.round(fx.size * 0.6))}px ${rgbaCss(fx.color, fx.opacity)}`);
        break;
      case "bevel-emboss":
        shadows.push(`inset 2px 2px 3px ${rgbaCss(fx.highlight_color, fx.highlight_opacity * 0.85)}`);
        shadows.push(`inset -2px -2px 3px ${rgbaCss(fx.shadow_color, fx.shadow_opacity * 0.85)}`);
        break;
      case "satin":
        shadows.push(`inset 0 0 8px ${rgbaCss(fx.color, fx.opacity * 0.7)}`);
        break;
    }
  }

  return {
    background,
    border,
    boxShadow: shadows.length ? shadows.join(", ") : undefined,
  };
}

export function StylesPanel() {
  const styles = usePresets((s) => s.styles);
  const doc = useActiveDoc();
  const layer = doc ? activeLayer(doc.info) : null;
  const [selected, setSelected] = useState<string | null>(null);
  const sel = styles.find((s) => s.id === selected) ?? null;

  const canApply = !!doc && doc.info.session === "none" && !!layer;

  const applyStyle = (st: StylePreset) => {
    setSelected(st.id);
    if (!canApply || !layer) return;
    void run({ cmd: "set-effects", id: layer.id, effects: structuredClone(st.effects), enabled: true });
  };

  const saveFromLayer = () => {
    if (!layer || layer.effects.length === 0) return;
    const id = usePresets.getState().addStyle(`${layer.name} Style`, layer.effects);
    setSelected(id);
  };

  const clearLayerStyle = () => {
    if (!canApply || !layer) return;
    void run({ cmd: "set-effects", id: layer.id, effects: [], enabled: true });
  };

  return (
    <Section
      title="Styles"
      actions={
        <div className="flex">
          <IconButton label="Import Styles… (.asl)" onClick={() => pickFiles({ accept: ".asl" }, ([f]) => f && void importAslFile(f))}>
            <FolderInput size={14} />
          </IconButton>
          <IconButton label="Save active layer's effects as style" disabled={!layer || layer.effects.length === 0} onClick={saveFromLayer}>
            <Plus size={14} />
          </IconButton>
          <IconButton label="Clear layer style" disabled={!canApply || !layer || layer.effects.length === 0} onClick={clearLayerStyle}>
            <Ban size={13} />
          </IconButton>
          <IconButton label="Delete style preset" disabled={!sel} onClick={() => sel && (usePresets.getState().removeStyle(sel.id), setSelected(null))}>
            <Trash size={14} />
          </IconButton>
        </div>
      }
    >
      <div className="grid max-h-56 grid-cols-3 gap-1.5 overflow-y-auto p-2" role="group" aria-label="Layer styles">
        {styles.map((st) => (
          <button
            key={st.id}
            type="button"
            aria-label={`Style ${st.name}`}
            aria-pressed={selected === st.id}
            title={`${st.name} (${st.effects.length} ${st.effects.length === 1 ? "effect" : "effects"}) · Click to apply`}
            onClick={() => applyStyle(st)}
            className={cx("flex flex-col items-center gap-1 rounded border border-line bg-panel-2 p-1.5 text-[10px] hover:border-accent", selected === st.id && "border-accent ring-1 ring-accent")}
          >
            <span className="h-7 w-7 rounded" style={stylePreviewCss(st.effects)} aria-hidden />
            <span className="w-full truncate text-center text-fg">{st.name}</span>
          </button>
        ))}
      </div>
    </Section>
  );
}
