// Image ▸ Mode: Grayscale confirmation, Indexed Color, Duotone and the
// Color Table.

import type { Command, IndexedOptions, Ink } from "@rasterveil/wasm-bridge";
import { useState } from "react";
import { fromRgb3, rgb3, toCss } from "../lib/color";
import { grayTable, parseAct, serializeAct, webTable, type Rgb8 } from "../lib/act";
import { duotoneType } from "../lib/format";
import { pickFiles } from "../menus/files";
import { run } from "../state/actions";
import { activeDoc } from "../state/docs";
import { useTools } from "../state/tools";
import { notifyError, useUi } from "../state/ui";
import { ColorPicker } from "../ui/ColorPicker";
import { Button, Check, cx, Dialog, Field, NumberInput, Select, Slider } from "../ui/controls";
import { PreviewFooter, useDialogPreview } from "./EffectDialogs";

const PERCENT = { to: (v: number) => v * 100, from: (v: number) => v / 100 };

/** RGB Color or Indexed Color ▸ Grayscale: asks before discarding color. */
export function GrayscaleDialog() {
  const close = useUi((s) => s.closeDialog);
  const ok = () => {
    close();
    void run({ cmd: "convert-mode", mode: { type: "grayscale" } });
  };
  return (
    <Dialog
      open
      onClose={close}
      title="Grayscale"
      footer={
        <>
          <Button onClick={close}>Cancel</Button>
          <Button variant="primary" onClick={ok}>
            Discard
          </Button>
        </>
      }
    >
      <p className="text-xs text-fg">Discard color information?</p>
      <p className="mt-2 text-[11px] text-muted">Colors become their luminance in the document's color space. Undo restores them.</p>
    </Dialog>
  );
}

type Matte = "none" | "white" | "black" | "gray" | "foreground" | "background";

function download(bytes: Uint8Array, name: string): void {
  const url = URL.createObjectURL(new Blob([bytes as BlobPart], { type: "application/octet-stream" }));
  const a = document.createElement("a");
  a.href = url;
  a.download = name;
  a.rel = "noopener";
  document.body.append(a);
  a.click();
  a.remove();
  setTimeout(() => URL.revokeObjectURL(url), 30_000);
}

/** Reads a chosen .act file. */
function loadAct(onTable: (t: Rgb8[]) => void): void {
  pickFiles({ accept: ".act" }, ([f]) => {
    if (!f) return;
    if (f.size > 4096) {
      notifyError(new Error("That is not a color table file."));
      return;
    }
    void f
      .arrayBuffer()
      .then((b) => onTable(parseAct(new Uint8Array(b))))
      .catch((e: unknown) => notifyError(e, "Could not load the color table"));
  });
}

/** Image ▸ Mode ▸ Indexed Color: builds a color table of at most 256
 *  colors and maps the flattened image to it. */
export function IndexedColorDialog() {
  const d = activeDoc();
  const foreground = useTools((s) => s.foreground);
  const background = useTools((s) => s.background);
  const [opts, setOpts] = useState<IndexedOptions>({ palette: "adaptive", colors: 256, forced: "black-and-white", transparency: true, dither: "diffusion", amount: 0.75 });
  const [matte, setMatte] = useState<Matte>("none");
  const [custom, setCustom] = useState<Rgb8[] | null>(null);
  const [preview, setPreview] = useState(true);
  const set = (p: Partial<IndexedOptions>) => setOpts((o) => ({ ...o, ...p }));
  const max = opts.transparency ? 255 : 256;
  const matteColor = (): Rgb8 | null => {
    const c = (v: { r: number; g: number; b: number }): Rgb8 => [Math.round(v.r * 255), Math.round(v.g * 255), Math.round(v.b * 255)];
    switch (matte) {
      case "none":
        return null;
      case "white":
        return [255, 255, 255];
      case "black":
        return [0, 0, 0];
      case "gray":
        return [128, 128, 128];
      case "foreground":
        return c(foreground);
      case "background":
        return c(background);
    }
  };
  const customOk = opts.palette !== "custom" || (custom !== null && custom.length <= max);
  const command: Command | null = customOk
    ? { cmd: "convert-mode", mode: { type: "indexed", ...opts, colors: Math.min(opts.colors ?? 256, max), matte: matteColor(), custom: opts.palette === "custom" ? (custom ?? []) : [] } }
    : null;
  const p = useDialogPreview("Indexed Color", command, preview);
  if (!d) return null;
  const counted = opts.palette === "uniform" || opts.palette === "adaptive";
  return (
    <Dialog
      open
      modal={false}
      onClose={() => void p.cancel()}
      title="Indexed Color"
      footer={<PreviewFooter preview={preview} setPreview={setPreview} onCancel={() => void p.cancel()} onApply={() => void p.apply()} disabled={!p.ready || !command} />}
    >
      <div className="grid gap-3">
        <fieldset className="grid gap-2">
          <legend className="mb-1 text-[11px] font-semibold uppercase tracking-wide text-muted">Palette</legend>
          <Field label="Palette">
            <Select
              ariaLabel="Palette"
              value={opts.palette}
              onChange={(palette) => set({ palette })}
              options={[
                ["exact", "Exact"],
                ["web", "Web"],
                ["uniform", "Uniform"],
                ["adaptive", "Local (Adaptive)"],
                ["custom", "Custom"],
              ]}
            />
          </Field>
          {counted && (
            <Field label="Colors">
              <NumberInput ariaLabel="Colors" value={Math.min(opts.colors ?? 256, max)} min={2} max={max} onChange={(colors) => set({ colors })} />
            </Field>
          )}
          {opts.palette === "custom" && (
            <div className="flex items-center gap-2 text-[11px] text-muted">
              <Button onClick={() => loadAct(setCustom)}>Load…</Button>
              <span>{custom ? `${custom.length} colors${custom.length > max ? ` (at most ${max} with transparency)` : ""}` : "Load a color table (.act)."}</span>
            </div>
          )}
          <Field label="Forced">
            <Select
              ariaLabel="Forced"
              value={opts.forced ?? "none"}
              onChange={(forced) => set({ forced })}
              options={[
                ["none", "None"],
                ["black-and-white", "Black and White"],
                ["primaries", "Primaries"],
              ]}
            />
          </Field>
        </fieldset>
        <fieldset className="grid gap-2">
          <legend className="mb-1 text-[11px] font-semibold uppercase tracking-wide text-muted">Options</legend>
          <Check label="Transparency" checked={!!opts.transparency} onChange={(transparency) => set({ transparency })} />
          <Field label="Matte">
            <Select
              ariaLabel="Matte"
              value={matte}
              onChange={setMatte}
              options={[
                ["none", "None"],
                ["foreground", "Foreground Color"],
                ["background", "Background Color"],
                ["white", "White"],
                ["gray", "50% Gray"],
                ["black", "Black"],
              ]}
            />
          </Field>
          <Field label="Dither">
            <Select
              ariaLabel="Dither"
              value={opts.dither ?? "none"}
              onChange={(dither) => set({ dither })}
              options={[
                ["none", "None"],
                ["diffusion", "Diffusion"],
              ]}
            />
          </Field>
          {opts.dither === "diffusion" && (
            <Slider label="Amount" value={opts.amount ?? 1} min={0} max={1} step={0.01} display={PERCENT} unit="%" onChange={(amount) => set({ amount })} onCommit={(amount) => set({ amount })} />
          )}
        </fieldset>
        {d.info.layers.length > 1 && <p className="text-[11px] text-muted">The image is flattened: Indexed Color images have one layer.</p>}
        {d.info.depth !== "u8" && <p className="text-[11px] text-muted">The image is converted to 8 bits per channel.</p>}
      </div>
    </Dialog>
  );
}

/** Curve inputs of the Duotone Curve, in percent. */
const CURVE_STOPS = [0, 5, 10, 20, 30, 40, 50, 60, 70, 80, 90, 95, 100] as const;
const LINEAR: [number, number][] = [
  [0, 0],
  [1, 1],
];
const DEFAULT_INKS: readonly Ink[] = [
  { name: "Black", color: [0, 0, 0], curve: LINEAR },
  { name: "Ink 2", color: [0.85, 0.55, 0.2], curve: LINEAR },
  { name: "Ink 3", color: [0.2, 0.45, 0.75], curve: LINEAR },
  { name: "Ink 4", color: [0.65, 0.2, 0.45], curve: LINEAR },
];

/** Curve fields from a curve: the output at each stop the curve has, the
 *  interpolated output at 0 % and 100 %, blank elsewhere. */
function fieldsOf(curve: [number, number][]): string[] {
  const at = (x: number) => {
    const i = curve.findIndex((p) => p[0] >= x);
    if (i <= 0) return curve[0]![1];
    const [a, b] = [curve[i - 1]!, curve[i]!];
    return a[1] + ((b[1] - a[1]) * (x - a[0])) / (b[0] - a[0]);
  };
  return CURVE_STOPS.map((s) => {
    const x = s / 100;
    const hit = curve.some((p) => Math.abs(p[0] - x) < 1e-4);
    return hit || s === 0 || s === 100 ? String(Math.round(at(x) * 1000) / 10) : "";
  });
}

/** The curve of the filled fields; `null` when a field is not a number in
 *  0–100. */
function curveOf(fields: string[]): [number, number][] | null {
  const out: [number, number][] = [];
  for (let i = 0; i < CURVE_STOPS.length; i++) {
    const t = fields[i]!.trim();
    if (t === "") {
      if (i === 0 || i === CURVE_STOPS.length - 1) return null;
      continue;
    }
    const v = Number(t);
    if (!Number.isFinite(v) || v < 0 || v > 100) return null;
    out.push([CURVE_STOPS[i]! / 100, v / 100]);
  }
  return out;
}

function InkRow({ index, ink, fields, onInk, onFields }: { index: number; ink: Ink; fields: string[]; onInk: (i: Ink) => void; onFields: (f: string[]) => void }) {
  const [open, setOpen] = useState<"color" | "curve" | null>(null);
  const n = index + 1;
  return (
    <li className="grid gap-2 rounded border border-line p-2">
      <div className="flex items-center gap-2">
        <span className="w-10 shrink-0 text-[11px] text-muted">Ink {n}</span>
        <button
          type="button"
          aria-label={`Ink ${n} curve`}
          aria-expanded={open === "curve"}
          onClick={() => setOpen(open === "curve" ? null : "curve")}
          className="h-7 w-7 shrink-0 rounded-sm border border-line bg-white hover:border-accent"
        >
          <svg viewBox="0 0 1 1" className="h-full w-full" preserveAspectRatio="none" aria-hidden>
            <polyline fill="none" stroke="#000" strokeWidth={0.06} points={(curveOf(fields) ?? LINEAR).map(([x, y]) => `${x},${1 - y}`).join(" ")} />
          </svg>
        </button>
        <button
          type="button"
          aria-label={`Ink ${n} color`}
          aria-expanded={open === "color"}
          onClick={() => setOpen(open === "color" ? null : "color")}
          className="h-7 w-7 shrink-0 rounded-sm border border-line hover:border-accent"
          style={{ background: toCss(fromRgb3(ink.color)) }}
        />
        <input
          aria-label={`Ink ${n} name`}
          value={ink.name}
          maxLength={64}
          onChange={(e) => onInk({ ...ink, name: e.currentTarget.value })}
          className="h-7 min-w-0 flex-1 rounded border border-line bg-panel px-2 text-xs text-fg"
        />
      </div>
      {open === "color" && <ColorPicker value={fromRgb3(ink.color)} onChange={(c) => onInk({ ...ink, color: rgb3(c) })} />}
      {open === "curve" && (
        <div className="grid grid-cols-[repeat(7,minmax(0,1fr))] gap-1">
          {CURVE_STOPS.map((s, i) => (
            <label key={s} className="grid gap-0.5 text-[10px] text-muted">
              {s}:
              <input
                aria-label={`Ink ${n} curve ${s}%`}
                inputMode="decimal"
                value={fields[i]}
                onChange={(e) => onFields(fields.map((f, j) => (j === i ? e.currentTarget.value : f)))}
                className={cx("h-6 w-full rounded border bg-panel px-1 text-right text-[11px] text-fg", curveOf(fields) ? "border-line" : "border-red-500")}
              />
            </label>
          ))}
        </div>
      )}
    </li>
  );
}

/** Image ▸ Mode ▸ Duotone: one to four inks, each with a curve from the
 *  image's tone to its coverage. */
export function DuotoneDialog() {
  const d = activeDoc();
  const initial = d?.info.mode.type === "duotone" ? d.info.mode.inks : DEFAULT_INKS.slice(0, 1);
  const [inks, setInks] = useState<Ink[]>(() => initial.map((i) => ({ ...i })));
  const [fields, setFields] = useState<string[][]>(() => initial.map((i) => fieldsOf(i.curve)));
  const [preview, setPreview] = useState(true);
  const curves = fields.map(curveOf);
  const valid = curves.every((c) => c !== null);
  const command: Command | null = valid ? { cmd: "convert-mode", mode: { type: "duotone", inks: inks.map((ink, i) => ({ ...ink, curve: curves[i]! })) } } : null;
  const p = useDialogPreview("Duotone", command, preview);
  if (!d) return null;
  const setCount = (n: number) => {
    setInks((v) => Array.from({ length: n }, (_, i) => v[i] ?? { ...DEFAULT_INKS[i]! }));
    setFields((v) => Array.from({ length: n }, (_, i) => v[i] ?? fieldsOf(LINEAR)));
  };
  return (
    <Dialog
      open
      modal={false}
      width="w-[28rem]"
      onClose={() => void p.cancel()}
      title="Duotone Options"
      footer={<PreviewFooter preview={preview} setPreview={setPreview} onCancel={() => void p.cancel()} onApply={() => void p.apply()} disabled={!p.ready || !command} />}
    >
      <div className="grid gap-3">
        <Field label="Type">
          <Select ariaLabel="Type" value={String(inks.length)} onChange={(v) => setCount(Number(v))} options={[1, 2, 3, 4].map((n) => [String(n), duotoneType(n)] as const)} />
        </Field>
        <ul className="grid gap-2" aria-label="Inks">
          {inks.map((ink, i) => (
            <InkRow
              key={i}
              index={i}
              ink={ink}
              fields={fields[i]!}
              onInk={(x) => setInks((v) => v.map((y, j) => (j === i ? x : y)))}
              onFields={(f) => setFields((v) => v.map((y, j) => (j === i ? f : y)))}
            />
          ))}
        </ul>
        <p className="text-[11px] text-muted">
          Each curve maps the image's tone (0 % white, 100 % black) to ink coverage. Fields left blank are skipped. Inks are applied on screen and when exporting; PSD files store the image as
          Grayscale.
        </p>
      </div>
    </Dialog>
  );
}

/** Image ▸ Mode ▸ Color Table: edits an Indexed Color image's table. */
export function ColorTableDialog() {
  const d = activeDoc();
  const mode = d?.info.mode.type === "indexed" ? d.info.mode : null;
  const [table, setTable] = useState<Rgb8[]>(() => (mode ? mode.palette.map((c) => [...c] as Rgb8) : []));
  const [selected, setSelected] = useState<number | null>(null);
  const [preview, setPreview] = useState(true);
  const max = mode?.transparency ? 255 : 256;
  const command: Command | null = table.length >= 1 && table.length <= max ? { cmd: "set-color-table", palette: table } : null;
  const p = useDialogPreview("Color Table", command, preview);
  if (!d || !mode) return null;
  const preset = (v: string) => {
    if (v === "grayscale") setTable(grayTable(max));
    else if (v === "web") setTable(webTable());
    setSelected(null);
  };
  const sel = selected !== null && selected < table.length ? table[selected]! : null;
  return (
    <Dialog
      open
      modal={false}
      width="w-[24rem]"
      onClose={() => void p.cancel()}
      title="Color Table"
      footer={<PreviewFooter preview={preview} setPreview={setPreview} onCancel={() => void p.cancel()} onApply={() => void p.apply()} disabled={!p.ready || !command} />}
    >
      <div className="grid gap-3">
        <Field label="Table">
          <Select
            ariaLabel="Table"
            value="custom"
            onChange={preset}
            options={[
              ["custom", "Custom"],
              ["grayscale", "Grayscale"],
              ["web", "Web"],
            ]}
          />
        </Field>
        <div role="grid" aria-label="Colors" className="grid grid-cols-16 gap-px rounded border border-line bg-line p-px">
          {Array.from({ length: 256 }, (_, i) => {
            const c = table[i];
            return c ? (
              <button
                key={i}
                type="button"
                aria-label={`Color ${i}: ${c.join(", ")}`}
                aria-pressed={selected === i}
                onClick={() => setSelected(i)}
                className={cx("aspect-square w-full", selected === i && "outline outline-2 -outline-offset-2 outline-accent")}
                style={{ background: `rgb(${c.join(",")})` }}
              />
            ) : (
              <span key={i} aria-hidden className="aspect-square w-full bg-panel" />
            );
          })}
        </div>
        {sel && selected !== null && (
          <ColorPicker
            value={fromRgb3([sel[0] / 255, sel[1] / 255, sel[2] / 255])}
            onChange={(c) => setTable((t) => t.map((x, j) => (j === selected ? (rgb3(c).map((v) => Math.round(v * 255)) as Rgb8) : x)))}
          />
        )}
        <div className="flex items-center gap-2">
          <Button onClick={() => loadAct((t) => setTable(t.slice(0, max)))}>Load…</Button>
          <Button onClick={() => download(serializeAct(table, mode.transparency), "Color Table.act")}>Save…</Button>
          <span className="ml-auto text-[11px] text-muted">
            {table.length} colors{mode.transparency ? " + transparency" : ""}
          </span>
        </div>
      </div>
    </Dialog>
  );
}
