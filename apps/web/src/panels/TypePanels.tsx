// Character and Paragraph panels (Window ▸ Character / Paragraph).

import type { OpenTypeFeatures, TextAlign, TextKerning } from "@rasterveil/wasm-bridge";
import {
  AlignCenter,
  AlignJustify,
  AlignLeft,
  AlignRight,
  AlertTriangle,
  Bold,
  Italic,
  Strikethrough,
  Subscript,
  Superscript,
  Underline,
} from "lucide-react";
import { useState, type ReactNode } from "react";
import { toCss } from "../lib/color";
import { WARP_LABELS } from "../lib/textRuns";
import { useUi } from "../state/ui";
import { ColorPicker } from "../ui/ColorPicker";
import { Button, cx, NumberInput, Section, Segmented, Select, Tip } from "../ui/controls";
import { FontPicker, useActiveText } from "./textControl";

function ToggleBtn({
  label,
  active,
  onClick,
  children,
}: {
  label: string;
  active: boolean;
  onClick: () => void;
  children: ReactNode;
}) {
  return (
    <Tip label={label}>
      <button
        type="button"
        aria-label={label}
        aria-pressed={active}
        onClick={onClick}
        className={cx(
          "inline-flex h-6 min-w-6 items-center justify-center rounded border px-1.5 text-[11px] font-medium transition-colors",
          active ? "border-accent bg-accent/25 text-white" : "border-line bg-input text-fg hover:bg-hover",
        )}
      >
        {children}
      </button>
    </Tip>
  );
}

const OPENTYPE_TOGGLES: { key: Exclude<keyof OpenTypeFeatures, "stylistic_sets">; short: string; label: string; tag: string }[] = [
  { key: "ligatures", short: "fi", label: "Standard Ligatures", tag: "liga" },
  { key: "contextual", short: "ct", label: "Contextual Alternates", tag: "calt" },
  { key: "discretionary", short: "st", label: "Discretionary Ligatures", tag: "dlig" },
  { key: "swash", short: "Sw", label: "Swash", tag: "swsh" },
  { key: "stylistic", short: "Alt", label: "Stylistic Alternates", tag: "salt" },
  { key: "titling", short: "Titl", label: "Titling Alternates", tag: "titl" },
  { key: "ordinals", short: "1ˢᵗ", label: "Ordinals", tag: "ordn" },
  { key: "fractions", short: "½", label: "Fractions", tag: "frac" },
  { key: "oldstyle", short: "123", label: "Oldstyle Figures", tag: "onum" },
  { key: "tabular", short: "Tab", label: "Tabular Figures", tag: "tnum" },
];

export function CharacterPanel() {
  const ctrl = useActiveText();
  const st = ctrl.style;
  const [showColor, setShowColor] = useState(false);

  const toggleFeature = (key: Exclude<keyof OpenTypeFeatures, "stylistic_sets">) => {
    ctrl.applyStyle({ features: { [key]: !st.features[key] } });
  };

  const toggleStylisticSet = (bit: number) => {
    const mask = st.features.stylistic_sets ^ (1 << bit);
    ctrl.applyStyle({ features: { stylistic_sets: mask } });
  };

  const activeSets = (() => {
    let n = 0;
    for (let i = 0; i < 20; i++) if ((st.features.stylistic_sets & (1 << i)) !== 0) n++;
    return n;
  })();

  return (
    <Section title="Character">
      <div className="grid gap-2.5 p-2.5 text-[11px] text-muted" aria-label="Character settings">
        {ctrl.mode === "session" && ctrl.selectionCount > 0 && (
          <div className="rounded bg-accent/15 px-2 py-1 text-[10px] text-fg">
            Styling selected range ({ctrl.selectionCount} {ctrl.selectionCount === 1 ? "char" : "chars"})
          </div>
        )}
        {ctrl.mode === "defaults" && (
          <div className="text-[10px] text-muted">Default style for new type layers</div>
        )}

        <FontPicker value={st.font_family} onChange={(font_family) => ctrl.applyStyle({ font_family })} />

        <div className="grid grid-cols-2 gap-2">
          <label className="grid gap-0.5">
            <span>Size</span>
            <NumberInput ariaLabel="Font size" value={st.font_size} min={0.5} max={5000} step={1} decimals={1} unit="px" onChange={(font_size) => ctrl.applyStyle({ font_size })} />
          </label>
          <label className="grid gap-0.5">
            <span>Leading</span>
            <NumberInput ariaLabel="Leading" value={st.line_height} min={0.1} max={10} step={0.05} decimals={2} unit="×" onChange={(line_height) => ctrl.applyStyle({ line_height })} />
          </label>
          <label className="grid gap-0.5">
            <span>Kerning</span>
            <Select<TextKerning>
              ariaLabel="Kerning"
              value={st.kerning}
              onChange={(kerning) => ctrl.applyStyle({ kerning })}
              options={[
                ["metrics", "Metrics"],
                ["none", "0 (None)"],
              ]}
            />
          </label>
          <label className="grid gap-0.5">
            <span>Tracking</span>
            <NumberInput ariaLabel="Tracking" value={st.tracking} min={-1000} max={10000} step={10} decimals={0} onChange={(tracking) => ctrl.applyStyle({ tracking })} />
          </label>
          <label className="grid gap-0.5">
            <span>Vert. scale</span>
            <NumberInput
              ariaLabel="Vertical scale"
              value={st.vertical_scale * 100}
              min={1}
              max={1000}
              step={5}
              decimals={0}
              unit="%"
              onChange={(v) => ctrl.applyStyle({ vertical_scale: v / 100 })}
            />
          </label>
          <label className="grid gap-0.5">
            <span>Horiz. scale</span>
            <NumberInput
              ariaLabel="Horizontal scale"
              value={st.horizontal_scale * 100}
              min={1}
              max={1000}
              step={5}
              decimals={0}
              unit="%"
              onChange={(v) => ctrl.applyStyle({ horizontal_scale: v / 100 })}
            />
          </label>
          <label className="grid gap-0.5">
            <span>Baseline shift</span>
            <NumberInput ariaLabel="Baseline shift" value={st.baseline_shift} min={-10000} max={10000} step={1} decimals={1} unit="px" onChange={(baseline_shift) => ctrl.applyStyle({ baseline_shift })} />
          </label>
          <div className="grid gap-0.5">
            <span>Color</span>
            <button
              type="button"
              aria-label="Text color"
              aria-expanded={showColor}
              onClick={() => setShowColor((v) => !v)}
              className="flex h-6 items-center gap-1.5 rounded border border-line bg-input px-1.5 text-xs text-fg hover:bg-hover"
            >
              <span className="h-3.5 w-3.5 rounded-sm border border-white/30" style={{ background: toCss(st.color) }} />
              <span className="truncate">{showColor ? "Hide" : "Pick…"}</span>
            </button>
          </div>
        </div>

        {showColor && <ColorPicker value={st.color} onChange={(color, final) => ctrl.applyStyle({ color }, final)} />}

        <div className="flex flex-wrap gap-1" role="group" aria-label="Character formatting">
          <ToggleBtn label="Bold" active={st.bold} onClick={() => ctrl.applyStyle({ bold: !st.bold })}>
            <Bold size={12} />
          </ToggleBtn>
          <ToggleBtn label="Italic" active={st.italic} onClick={() => ctrl.applyStyle({ italic: !st.italic })}>
            <Italic size={12} />
          </ToggleBtn>
          <ToggleBtn label="All Caps" active={st.caps === "all"} onClick={() => ctrl.applyStyle({ caps: st.caps === "all" ? "normal" : "all" })}>
            TT
          </ToggleBtn>
          <ToggleBtn label="Small Caps" active={st.caps === "small"} onClick={() => ctrl.applyStyle({ caps: st.caps === "small" ? "normal" : "small" })}>
            Tt
          </ToggleBtn>
          <ToggleBtn
            label="Superscript"
            active={st.position === "superscript"}
            onClick={() => ctrl.applyStyle({ position: st.position === "superscript" ? "normal" : "superscript" })}
          >
            <Superscript size={12} />
          </ToggleBtn>
          <ToggleBtn
            label="Subscript"
            active={st.position === "subscript"}
            onClick={() => ctrl.applyStyle({ position: st.position === "subscript" ? "normal" : "subscript" })}
          >
            <Subscript size={12} />
          </ToggleBtn>
          <ToggleBtn label="Underline" active={st.underline} onClick={() => ctrl.applyStyle({ underline: !st.underline })}>
            <Underline size={12} />
          </ToggleBtn>
          <ToggleBtn label="Strikethrough" active={st.strikethrough} onClick={() => ctrl.applyStyle({ strikethrough: !st.strikethrough })}>
            <Strikethrough size={12} />
          </ToggleBtn>
        </div>

        <div className="grid gap-1.5 border-t border-line pt-2">
          <span className="text-[10px] font-semibold uppercase tracking-wide text-muted">OpenType</span>
          <div className="flex flex-wrap gap-1" role="group" aria-label="OpenType features">
            {OPENTYPE_TOGGLES.map((f) => (
              <ToggleBtn key={f.key} label={`${f.label} (${f.tag})`} active={st.features[f.key]} onClick={() => toggleFeature(f.key)}>
                {f.short}
              </ToggleBtn>
            ))}
          </div>
          <details className="text-[11px]">
            <summary className="cursor-pointer select-none text-muted hover:text-fg">
              Stylistic sets{activeSets > 0 ? ` (${activeSets} active)` : ""}
            </summary>
            <div className="mt-1.5 grid grid-cols-5 gap-1" role="group" aria-label="Stylistic sets">
              {Array.from({ length: 20 }, (_, i) => {
                const n = String(i + 1).padStart(2, "0");
                const on = (st.features.stylistic_sets & (1 << i)) !== 0;
                return (
                  <button
                    key={n}
                    type="button"
                    aria-label={`Stylistic set ss${n}`}
                    aria-pressed={on}
                    onClick={() => toggleStylisticSet(i)}
                    className={cx(
                      "h-5 rounded border text-[10px] tabular-nums",
                      on ? "border-accent bg-accent/25 text-white" : "border-line bg-input text-muted hover:bg-hover hover:text-fg",
                    )}
                  >
                    ss{n}
                  </button>
                );
              })}
            </div>
          </details>
        </div>

        {ctrl.textInfo && !ctrl.textInfo.path && (
          <div className="flex items-center justify-between border-t border-line pt-2">
            <span className="text-[11px] text-muted">
              Warp: <span className="text-fg">{ctrl.textInfo.warp ? WARP_LABELS[ctrl.textInfo.warp.style] : "None"}</span>
            </span>
            <Button
              onClick={() =>
                useUi.getState().openDialog({ kind: "warp-text", layer: ctrl.mode === "layer" ? ctrl.layer?.id : undefined })
              }
            >
              Warp Text…
            </Button>
          </div>
        )}
      </div>
    </Section>
  );
}

const ALIGN_OPTIONS: { value: TextAlign; label: ReactNode; title: string }[] = [
  { value: "left", label: <AlignLeft size={12} />, title: "Align Left" },
  { value: "center", label: <AlignCenter size={12} />, title: "Align Center" },
  { value: "right", label: <AlignRight size={12} />, title: "Align Right" },
  { value: "justify-left", label: <span className="inline-flex items-center gap-0.5 text-[10px]"><AlignJustify size={11} />L</span>, title: "Justify Last Left" },
  { value: "justify-center", label: <span className="inline-flex items-center gap-0.5 text-[10px]"><AlignJustify size={11} />C</span>, title: "Justify Last Centered" },
  { value: "justify-right", label: <span className="inline-flex items-center gap-0.5 text-[10px]"><AlignJustify size={11} />R</span>, title: "Justify Last Right" },
  { value: "justify-all", label: <AlignJustify size={12} />, title: "Justify All" },
];

export function ParagraphPanel() {
  const ctrl = useActiveText();
  const st = ctrl.style;
  const info = ctrl.textInfo;
  const isParagraph = !!info && info.boxWidth !== null && !info.path;

  const convertToParagraph = () => {
    const b = info?.layout?.bounds;
    const w = Math.max(120, Math.ceil((b?.[2] ?? 240) + 16));
    const h = Math.max(48, Math.ceil((b?.[3] ?? st.font_size * st.line_height * 2) + 16));
    ctrl.editBox(w, h);
  };

  return (
    <Section title="Paragraph">
      <div className="grid gap-2.5 p-2.5 text-[11px] text-muted" aria-label="Paragraph settings">
        <div className="grid gap-1">
          <span>Alignment</span>
          <Segmented<TextAlign> ariaLabel="Paragraph alignment" value={st.align} onChange={(align) => ctrl.applyStyle({ align })} options={ALIGN_OPTIONS} />
        </div>

        <div className="grid grid-cols-2 gap-2">
          <label className="grid gap-0.5">
            <span>Left indent</span>
            <NumberInput ariaLabel="Left indent" value={st.indent_left} min={-10000} max={10000} step={2} decimals={1} unit="px" onChange={(indent_left) => ctrl.applyStyle({ indent_left })} />
          </label>
          <label className="grid gap-0.5">
            <span>Right indent</span>
            <NumberInput ariaLabel="Right indent" value={st.indent_right} min={-10000} max={10000} step={2} decimals={1} unit="px" onChange={(indent_right) => ctrl.applyStyle({ indent_right })} />
          </label>
          <label className="grid gap-0.5">
            <span>First line</span>
            <NumberInput ariaLabel="First line indent" value={st.indent_first} min={-10000} max={10000} step={2} decimals={1} unit="px" onChange={(indent_first) => ctrl.applyStyle({ indent_first })} />
          </label>
          <div />
          <label className="grid gap-0.5">
            <span>Space before</span>
            <NumberInput ariaLabel="Space before paragraph" value={st.space_before} min={0} max={10000} step={2} decimals={1} unit="px" onChange={(space_before) => ctrl.applyStyle({ space_before })} />
          </label>
          <label className="grid gap-0.5">
            <span>Space after</span>
            <NumberInput ariaLabel="Space after paragraph" value={st.space_after} min={0} max={10000} step={2} decimals={1} unit="px" onChange={(space_after) => ctrl.applyStyle({ space_after })} />
          </label>
        </div>

        {info && !info.path && (
          <div className="grid gap-2 border-t border-line pt-2">
            {isParagraph ? (
              <>
                <div className="grid grid-cols-2 gap-2">
                  <label className="grid gap-0.5">
                    <span>Box width</span>
                    <NumberInput
                      ariaLabel="Paragraph box width"
                      value={info.boxWidth ?? 200}
                      min={1}
                      max={100000}
                      step={10}
                      decimals={0}
                      unit="px"
                      onChange={(w) => ctrl.editBox(w, info.boxHeight)}
                    />
                  </label>
                  <label className="grid gap-0.5">
                    <span>Box height</span>
                    <NumberInput
                      ariaLabel="Paragraph box height"
                      value={info.boxHeight ?? Math.max(20, Math.round(info.layout?.bounds[3] ?? 80))}
                      min={1}
                      max={100000}
                      step={10}
                      decimals={0}
                      unit="px"
                      onChange={(h) => ctrl.editBox(info.boxWidth, h)}
                    />
                  </label>
                </div>
                {info.layout?.overset && (
                  <div className="flex items-center gap-1.5 rounded bg-danger/15 px-2 py-1 text-[11px] text-fg" role="status">
                    <AlertTriangle size={12} className="shrink-0 text-danger" />
                    <span>Overset text: enlarge the paragraph box to show hidden lines.</span>
                  </div>
                )}
                <div className="flex flex-wrap gap-1.5">
                  {info.boxHeight !== null && <Button onClick={() => ctrl.editBox(info.boxWidth, null)}>Auto height</Button>}
                  <Button onClick={() => ctrl.editBox(null, null)}>Convert to Point Text</Button>
                </div>
              </>
            ) : (
              <div className="flex items-center justify-between">
                <span>Point text</span>
                <Button onClick={convertToParagraph}>Convert to Paragraph Text</Button>
              </div>
            )}
          </div>
        )}
        {info?.path && (
          <div className="border-t border-line pt-2 text-[11px] text-muted">
            Type on a path · offset {Math.round(info.path.offset)} px{info.path.flip ? " · flipped" : ""}
          </div>
        )}
      </div>
    </Section>
  );
}
