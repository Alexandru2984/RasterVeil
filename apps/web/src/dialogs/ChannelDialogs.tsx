import type { Command, CombineMode, CompositeChannel } from "@rasterveil/wasm-bridge";
import { useState } from "react";
import { run } from "../state/actions";
import { activeDoc, activeLayer } from "../state/docs";
import { useUi } from "../state/ui";
import { ColorPicker } from "../ui/ColorPicker";
import { Button, Check, Dialog, Field, Select, Slider } from "../ui/controls";
import { PreviewFooter, useDialogPreview } from "./EffectDialogs";

const OPERATIONS: readonly (readonly [CombineMode, string])[] = [
  ["replace", "New selection"],
  ["add", "Add to selection"],
  ["subtract", "Subtract from selection"],
  ["intersect", "Intersect with selection"],
];

/** Select ▸ Save Selection: to a new channel, or combined into an existing one. */
export function SaveSelectionDialog() {
  const d = activeDoc();
  const close = useUi((s) => s.closeDialog);
  const [dest, setDest] = useState("new");
  const [name, setName] = useState("");
  const [mode, setMode] = useState<CombineMode>("replace");
  if (!d) return null;
  const channel = dest === "new" ? null : Number(dest);
  const save = () => {
    close();
    void run({ cmd: "save-selection", channel, name: channel === null ? name : null, mode });
  };
  return (
    <Dialog
      open
      onClose={close}
      title="Save Selection"
      footer={
        <>
          <Button onClick={close}>Cancel</Button>
          <Button variant="primary" onClick={save}>
            OK
          </Button>
        </>
      }
    >
      <div className="grid gap-3">
        <Field label="Channel">
          <Select ariaLabel="Channel" value={dest} onChange={setDest} options={[["new", "New"], ...d.info.channels.map((c) => [String(c.id), c.name] as const)]} />
        </Field>
        {channel === null ? (
          <Field label="Name">
            <input
              aria-label="Name"
              value={name}
              placeholder="Alpha"
              onChange={(e) => setName(e.currentTarget.value)}
              onKeyDown={(e) => {
                e.stopPropagation();
                if (e.key === "Enter") save();
              }}
              className="h-6 w-48 rounded border border-line bg-input px-1.5 text-xs text-fg outline-none focus:border-accent"
            />
          </Field>
        ) : (
          <Field label="Operation">
            <Select
              ariaLabel="Operation"
              value={mode}
              onChange={setMode}
              options={[
                ["replace", "Replace channel"],
                ["add", "Add to channel"],
                ["subtract", "Subtract from channel"],
                ["intersect", "Intersect with channel"],
              ]}
            />
          </Field>
        )}
      </div>
    </Dialog>
  );
}

const COMPOSITE_RGB: readonly (readonly [CompositeChannel, string])[] = [
  ["rgb", "Luminosity (RGB)"],
  ["red", "Red"],
  ["green", "Green"],
  ["blue", "Blue"],
];

const COMPOSITE_LAB: readonly (readonly [CompositeChannel, string])[] = [
  ["lightness", "Lightness"],
  ["lab-a", "a"],
  ["lab-b", "b"],
];

const COMPOSITE_CMYK: readonly (readonly [CompositeChannel, string])[] = [
  ["rgb", "Luminosity (CMYK)"],
  ["cyan", "Cyan"],
  ["magenta", "Magenta"],
  ["yellow", "Yellow"],
  ["black", "Black"],
];

const ALL_COMPOSITE: readonly CompositeChannel[] = ["rgb", "red", "green", "blue", "lightness", "lab-a", "lab-b", "cyan", "magenta", "yellow", "black"];

/**
 * Select ▸ Load Selection: from an alpha channel, the luminosity or a color
 * channel of the image, or the active layer's transparency or mask.
 */
export function LoadSelectionDialog({ channel }: { channel?: number }) {
  const d = activeDoc();
  const layer = d ? activeLayer(d.info) : null;
  const modeChannels = d?.info.mode.type === "lab" ? COMPOSITE_LAB : d?.info.mode.type === "cmyk" ? COMPOSITE_CMYK : COMPOSITE_RGB;
  const first = channel ?? d?.info.channels[0]?.id;
  const [source, setSource] = useState<string>(first !== undefined ? `c:${first}` : modeChannels[0]![0]);
  const [invert, setInvert] = useState(false);
  const [mode, setMode] = useState<CombineMode>("replace");
  let command: Command | null = null;
  if (source.startsWith("c:")) command = { cmd: "load-channel", channel: Number(source.slice(2)), invert, mode };
  else if ((source === "transparency" || source === "mask") && layer) command = { cmd: "load-selection", id: layer.id, from_mask: source === "mask", invert, mode };
  else if (ALL_COMPOSITE.includes(source as CompositeChannel)) command = { cmd: "load-composite-channel", channel: source as CompositeChannel, invert, mode };
  const p = useDialogPreview("Load Selection", command, true);
  if (!d) return null;
  const options = [
    ...d.info.channels.map((c) => [`c:${c.id}`, c.name] as const),
    ...modeChannels,
    ...(layer ? ([["transparency", `${layer.name} Transparency`]] as const) : []),
    ...(layer?.mask ? ([["mask", `${layer.name} Mask`]] as const) : []),
  ];
  return (
    <Dialog open modal={false} onClose={() => void p.cancel()} title="Load Selection" footer={<PreviewFooter onCancel={() => void p.cancel()} onApply={() => void p.apply()} disabled={!p.ready || !command} />}>
      <div className="grid gap-3">
        <Field label="Channel">
          <Select ariaLabel="Channel" value={source} onChange={setSource} options={options} />
        </Field>
        <Check label="Invert" checked={invert} onChange={setInvert} />
        <Field label="Operation">
          <Select ariaLabel="Operation" value={mode} onChange={setMode} options={d.info.selection.active ? OPERATIONS : OPERATIONS.slice(0, 1)} />
        </Field>
      </div>
    </Dialog>
  );
}

/** Channel Options: name and the overlay's color and opacity. */
export function ChannelOptionsDialog({ channel }: { channel: number }) {
  const d = activeDoc();
  const close = useUi((s) => s.closeDialog);
  const c = d?.info.channels.find((x) => x.id === channel);
  const [name, setName] = useState(c?.name ?? "");
  const [color, setColor] = useState({ r: (c?.color[0] ?? 255) / 255, g: (c?.color[1] ?? 0) / 255, b: (c?.color[2] ?? 0) / 255, a: 1 });
  const [opacity, setOpacity] = useState(c?.opacity ?? 0.5);
  if (!d || !c) return null;
  const ok = () => {
    close();
    const rgb: [number, number, number] = [Math.round(color.r * 255), Math.round(color.g * 255), Math.round(color.b * 255)];
    void run({ cmd: "set-channel-props", channel, props: { name: name.trim() || c.name, color: rgb, opacity } });
  };
  return (
    <Dialog
      open
      onClose={close}
      title="Channel Options"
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
        <Field label="Name">
          <input
            aria-label="Name"
            value={name}
            onChange={(e) => setName(e.currentTarget.value)}
            onKeyDown={(e) => e.stopPropagation()}
            className="h-6 w-48 rounded border border-line bg-input px-1.5 text-xs text-fg outline-none focus:border-accent"
          />
        </Field>
        <p className="text-[11px] text-muted">The overlay color marks masked (unselected) areas when the channel is shown over the image.</p>
        <ColorPicker value={color} onChange={(x) => setColor(x)} />
        <Slider label="Opacity" value={opacity} min={0} max={1} step={0.01} display={{ to: (v) => v * 100, from: (v) => v / 100 }} unit="%" onChange={setOpacity} onCommit={setOpacity} />
      </div>
    </Dialog>
  );
}
