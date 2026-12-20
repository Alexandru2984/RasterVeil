import type { CalcOptions, Command, DocInfo, ImageSource, SourceChannel, TrimBasis } from "@rasterveil/wasm-bridge";
import { useState } from "react";
import { calculationsDocument, run } from "../state/actions";
import { activeDoc, layerById, targetLabel, useDocs, type DocEntry } from "../state/docs";
import { useUi } from "../state/ui";
import { BLEND_OPTIONS } from "../panels/OptionsBar";
import { compositeChannelLabel } from "../lib/format";
import { Button, Check, Dialog, Field, Select, Slider } from "../ui/controls";
import { PreviewFooter, useDialogPreview } from "./EffectDialogs";

const PERCENT = { to: (v: number) => v * 100, from: (v: number) => v / 100 };

type CalcBlend = CalcOptions["blend"];

/** Apply Image and Calculations blending, in Photoshop's order (Dissolve,
 *  which needs a noise pattern, and the HSL modes are not offered). */
const CALC_BLENDS: readonly (readonly [CalcBlend, string])[] = (
  ["normal", "darken", "multiply", "color-burn", "linear-burn", "darker-color", "lighten", "screen", "color-dodge", "linear-dodge", "lighter-color", "overlay", "soft-light", "hard-light", "vivid-light", "linear-light", "pin-light", "hard-mix", "add", "subtract", "difference", "exclusion", "divide"] as const
).map((m) => [m, m === "add" ? "Add" : m === "linear-dodge" ? "Linear Dodge (Add)" : (BLEND_OPTIONS.find(([v]) => v === m)?.[1] ?? m)] as const);

function channelKey(c: SourceChannel): string {
  return typeof c === "object" ? `alpha:${c.alpha}` : c;
}

function parseChannel(k: string): SourceChannel {
  return k.startsWith("alpha:") ? { alpha: Number(k.slice(6)) } : (k as SourceChannel);
}

/** Channels a source offers, as Photoshop lists them. */
function channelOptions(info: DocInfo, layer: number | undefined, color: "rgb" | "gray"): [string, string][] {
  const l = layer === undefined ? null : layerById(info, layer);
  let out: [string, string][];
  switch (info.mode.type) {
    case "rgb":
      out = [color === "rgb" ? ["rgb", "RGB"] : ["gray", "Gray"], ["red", "Red"], ["green", "Green"], ["blue", "Blue"]];
      break;
    case "lab":
      out = [color === "rgb" ? ["rgb", "Lab"] : ["gray", "Gray"], ["lightness", "Lightness"], ["lab-a", "a"], ["lab-b", "b"]];
      break;
    case "cmyk":
      out = [color === "rgb" ? ["rgb", "CMYK"] : ["gray", "Gray"], ["cyan", "Cyan"], ["magenta", "Magenta"], ["yellow", "Yellow"], ["black", "Black"]];
      break;
    default:
      out = [[color, compositeChannelLabel(info.mode)]];
      break;
  }
  if (l) out.push(["transparency", "Transparency"]);
  if (info.selection.active) out.push(["selection", "Selection"]);
  if (l?.mask) out.push(["mask", "Layer Mask"]);
  for (const c of info.channels) out.push([`alpha:${c.id}`, c.name]);
  return out;
}

/** Document, layer, channel and invert of one source. */
function SourceFields({ label, target, value, onChange, color }: { label: string; target: DocEntry; value: ImageSource; onChange: (v: ImageSource) => void; color: "rgb" | "gray" }) {
  const docs = useDocs((s) => s.docs);
  const same = Object.values(docs).filter((x) => x.info.width === target.info.width && x.info.height === target.info.height);
  const docId = value.doc ?? target.id;
  const src = docs[docId] ?? target;
  const channels = channelOptions(src.info, value.layer, color);
  const key = channelKey(value.channel);
  // Keep the channel valid when the layer or document changes.
  const set = (patch: Partial<ImageSource>) => {
    const next = { ...value, ...patch };
    const s = docs[next.doc ?? target.id] ?? target;
    const opts = channelOptions(s.info, next.layer, color);
    if (!opts.some(([k]) => k === channelKey(next.channel))) next.channel = color;
    onChange(next);
  };
  const layers = src.info.layers.filter((l) => l.kind !== "adjustment");
  return (
    <fieldset className="grid gap-2 rounded border border-line p-2">
      <legend className="px-1 text-[11px] font-semibold uppercase tracking-wide text-muted">{label}</legend>
      <Field label="Document">
        <Select ariaLabel={`${label} document`} value={String(docId)} onChange={(v) => set({ doc: Number(v) === target.id ? undefined : Number(v), layer: undefined })} options={same.map((x) => [String(x.id), x.info.name] as const)} />
      </Field>
      <Field label="Layer">
        <Select ariaLabel={`${label} layer`} value={value.layer === undefined ? "merged" : String(value.layer)} onChange={(v) => set({ layer: v === "merged" ? undefined : Number(v) })} options={[["merged", "Merged"] as const, ...layers.map((l) => [String(l.id), l.name] as const)]} />
      </Field>
      <Field label="Channel">
        <span className="flex items-center gap-3">
          <Select ariaLabel={`${label} channel`} value={key} onChange={(v) => set({ channel: parseChannel(v) })} options={channels} />
          <Check label="Invert" checked={!!value.invert} onChange={(invert) => set({ invert })} />
        </span>
      </Field>
    </fieldset>
  );
}

/** Blending, Opacity and, for Add and Subtract, Scale and Offset. */
function BlendFields({ value, onChange }: { value: CalcOptions; onChange: (v: CalcOptions) => void }) {
  const arith = value.blend === "add" || value.blend === "subtract";
  return (
    <>
      <Field label="Blending">
        <Select<CalcBlend> ariaLabel="Blending" value={value.blend} onChange={(blend) => onChange({ ...value, blend })} options={CALC_BLENDS} />
      </Field>
      <Slider label="Opacity" value={value.opacity} min={0} max={1} step={0.01} display={PERCENT} unit="%" onChange={(opacity) => onChange({ ...value, opacity })} onCommit={(opacity) => onChange({ ...value, opacity })} />
      {arith && (
        <>
          <Slider label="Scale" value={value.scale ?? 1} min={1} max={2} step={0.001} decimals={3} onChange={(scale) => onChange({ ...value, scale })} onCommit={(scale) => onChange({ ...value, scale })} />
          <Slider label="Offset" value={value.offset ?? 0} min={-255} max={255} step={1} onChange={(offset) => onChange({ ...value, offset })} onCommit={(offset) => onChange({ ...value, offset })} />
        </>
      )}
    </>
  );
}

function blendOptions(o: CalcOptions): CalcOptions {
  return o.blend === "add" || o.blend === "subtract" ? { blend: o.blend, opacity: o.opacity, scale: o.scale ?? 1, offset: o.offset ?? 0 } : { blend: o.blend, opacity: o.opacity };
}

/** Image ▸ Apply Image: blends a layer or channel of a same-size document
 *  into the active layer, mask or channel. */
export function ApplyImageDialog() {
  const d = activeDoc();
  const [source, setSource] = useState<ImageSource>({ channel: "rgb" });
  const [options, setOptions] = useState<CalcOptions>({ blend: "multiply", opacity: 1 });
  const [preserve, setPreserve] = useState(false);
  const [useMask, setUseMask] = useState(false);
  const [mask, setMask] = useState<ImageSource>({ channel: "gray" });
  const [preview, setPreview] = useState(true);
  const layer = d ? layerById(d.info, d.info.activeLayer) : null;
  const pixels = d?.target === "pixels";
  const command: Command | null =
    d && (layer || !pixels) ? { cmd: "apply-image", id: layer?.id ?? 0, target: d.target, source, mask: useMask ? mask : null, options: blendOptions(options), preserve_transparency: pixels && preserve } : null;
  const p = useDialogPreview("Apply Image", command, preview);
  if (!d) return null;
  const on = targetLabel(d);
  return (
    <Dialog
      open
      modal={false}
      width="w-[30rem]"
      onClose={() => void p.cancel()}
      title="Apply Image"
      footer={<PreviewFooter preview={preview} setPreview={setPreview} onCancel={() => void p.cancel()} onApply={() => void p.apply()} disabled={!p.ready || !command} />}
    >
      <div className="grid gap-3">
        <SourceFields label="Source" target={d} value={source} onChange={setSource} color="rgb" />
        <p className="text-[11px] text-muted">
          Target: {d.info.name}
          {layer ? ` (${layer.name}${on ? `, ${on}` : ""})` : on ? ` (${on})` : ""}
        </p>
        <BlendFields value={options} onChange={setOptions} />
        {pixels && <Check label="Preserve Transparency" checked={preserve} onChange={setPreserve} />}
        <Check label="Mask" checked={useMask} onChange={setUseMask} />
        {useMask && <SourceFields label="Mask" target={d} value={mask} onChange={setMask} color="gray" />}
      </div>
    </Dialog>
  );
}

type CalcTarget = "new-channel" | "new-document" | "selection";

/** Image ▸ Calculations: blends two single channels into a new channel,
 *  document or selection. */
export function CalculationsDialog() {
  const d = activeDoc();
  const close = useUi((s) => s.closeDialog);
  const [source1, setSource1] = useState<ImageSource>({ channel: "gray" });
  const [source2, setSource2] = useState<ImageSource>({ channel: "gray" });
  const [options, setOptions] = useState<CalcOptions>({ blend: "multiply", opacity: 1 });
  const [useMask, setUseMask] = useState(false);
  const [mask, setMask] = useState<ImageSource>({ channel: "gray" });
  const [result, setResult] = useState<CalcTarget>("new-channel");
  if (!d) return null;
  const ok = () => {
    close();
    const m = useMask ? mask : null;
    if (result === "new-document") void calculationsDocument(d.id, { source1, source2, mask: m, options: blendOptions(options) });
    else void run({ cmd: "calculations", source1, source2, mask: m, options: blendOptions(options), result });
  };
  return (
    <Dialog
      open
      onClose={close}
      width="w-[30rem]"
      title="Calculations"
      footer={
        <>
          <Button onClick={close}>Cancel</Button>
          <Button variant="primary" onClick={ok}>
            OK
          </Button>
        </>
      }
    >
      <div className="grid gap-3">
        <SourceFields label="Source 1" target={d} value={source1} onChange={setSource1} color="gray" />
        <SourceFields label="Source 2" target={d} value={source2} onChange={setSource2} color="gray" />
        <BlendFields value={options} onChange={setOptions} />
        <Check label="Mask" checked={useMask} onChange={setUseMask} />
        {useMask && <SourceFields label="Mask" target={d} value={mask} onChange={setMask} color="gray" />}
        <Field label="Result">
          <Select<CalcTarget>
            ariaLabel="Result"
            value={result}
            onChange={setResult}
            options={[
              ["new-channel", "New Channel"],
              ["new-document", "New Document"],
              ["selection", "Selection"],
            ]}
          />
        </Field>
        <p className="text-[11px] text-muted">Source 1 is blended onto Source 2. Color sources count as their luminosity.</p>
      </div>
    </Dialog>
  );
}

/** Image ▸ Trim: crops away a transparent or corner-colored border. */
export function TrimDialog() {
  const close = useUi((s) => s.closeDialog);
  const [basis, setBasis] = useState<TrimBasis>("transparent");
  const [sides, setSides] = useState({ top: true, bottom: true, left: true, right: true });
  const ok = () => {
    close();
    void run({ cmd: "trim", basis, sides });
  };
  const radio = (v: TrimBasis, label: string) => (
    <label className="inline-flex items-center gap-1.5 text-xs text-fg">
      <input type="radio" name="trim-basis" checked={basis === v} onChange={() => setBasis(v)} />
      {label}
    </label>
  );
  return (
    <Dialog
      open
      onClose={close}
      title="Trim"
      footer={
        <>
          <Button onClick={close}>Cancel</Button>
          <Button variant="primary" onClick={ok} disabled={!sides.top && !sides.bottom && !sides.left && !sides.right}>
            OK
          </Button>
        </>
      }
    >
      <div className="grid gap-3">
        <fieldset className="grid gap-1.5">
          <legend className="mb-1 text-[11px] font-semibold uppercase tracking-wide text-muted">Based On</legend>
          {radio("transparent", "Transparent Pixels")}
          {radio("top-left", "Top Left Pixel Color")}
          {radio("bottom-right", "Bottom Right Pixel Color")}
        </fieldset>
        <fieldset className="grid grid-cols-2 gap-1.5">
          <legend className="mb-1 text-[11px] font-semibold uppercase tracking-wide text-muted">Trim Away</legend>
          {(
            [
              ["top", "Top"],
              ["bottom", "Bottom"],
              ["left", "Left"],
              ["right", "Right"],
            ] as const
          ).map(([k, label]) => (
            <Check key={k} label={label} checked={sides[k]} onChange={(v) => setSides((s) => ({ ...s, [k]: v }))} />
          ))}
        </fieldset>
      </div>
    </Dialog>
  );
}
