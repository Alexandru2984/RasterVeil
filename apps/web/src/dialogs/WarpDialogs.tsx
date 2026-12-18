// Content-Aware Scale dialog (Edit ▸ Content-Aware Scale…).

import type { Command } from "@rasterveil/wasm-bridge";
import { useState } from "react";
import { activeLayer, useActiveDoc } from "../state/docs";
import { useUi } from "../state/ui";
import { Check, Dialog, Field, NumberInput, percent, Select, Slider } from "../ui/controls";
import { PreviewFooter, useDialogPreview } from "./EffectDialogs";

export function ContentAwareScaleDialog() {
  const d = useActiveDoc();
  const layer = d ? activeLayer(d.info) : null;
  const initW = Math.max(1, layer?.bounds?.w ?? d?.info.width ?? 100);
  const initH = Math.max(1, layer?.bounds?.h ?? d?.info.height ?? 100);

  const [width, setWidth] = useState(initW);
  const [height, setHeight] = useState(initH);
  const [lockRatio, setLockRatio] = useState(false);
  const [amount, setAmount] = useState(1);
  const [protectChannel, setProtectChannel] = useState<string>("none");
  const [protectSkin, setProtectSkin] = useState(false);
  const [preview, setPreview] = useState(true);

  const changed = width !== initW || height !== initH;
  const cmd: Command | null =
    layer && changed
      ? {
          cmd: "content-aware-scale",
          id: layer.id,
          width,
          height,
          amount,
          protect_channel: protectChannel === "none" ? null : Number(protectChannel),
          protect_skin: protectSkin,
        }
      : null;

  const p = useDialogPreview("Content-Aware Scale", cmd, preview && changed);
  if (!d || !layer || layer.kind !== "raster") return null;

  const channels: [string, string][] = [
    ["none", "None"],
    ...d.info.channels.map((c): [string, string] => [String(c.id), c.name]),
  ];

  const onWidth = (w: number) => {
    const nw = Math.max(1, Math.round(w));
    setWidth(nw);
    if (lockRatio) setHeight(Math.max(1, Math.round((nw * initH) / initW)));
  };
  const onHeight = (h: number) => {
    const nh = Math.max(1, Math.round(h));
    setHeight(nh);
    if (lockRatio) setWidth(Math.max(1, Math.round((nh * initW) / initH)));
  };

  return (
    <Dialog
      open
      modal={false}
      onClose={() => void (changed ? p.cancel() : useUi.getState().closeDialog())}
      title="Content-Aware Scale"
      width="w-80"
      footer={
        <PreviewFooter
          onCancel={() => void p.cancel()}
          onApply={() => void p.apply()}
          disabled={!changed}
          preview={preview}
          setPreview={setPreview}
        />
      }
    >
      <div className="grid gap-3">
        <div className="text-[11px] text-muted">
          Original layer content: {initW} × {initH} px
        </div>
        <div className="grid grid-cols-2 gap-2">
          <Field label="Width">
            <NumberInput ariaLabel="Target width" className="w-20" value={width} min={1} max={8192} unit="px" onChange={onWidth} />
          </Field>
          <Field label="Height">
            <NumberInput ariaLabel="Target height" className="w-20" value={height} min={1} max={8192} unit="px" onChange={onHeight} />
          </Field>
        </div>
        <Check label="Keep aspect ratio" checked={lockRatio} onChange={setLockRatio} />
        <Slider label="Amount" value={amount} min={0} max={1} step={0.01} display={percent} unit="%" onChange={setAmount} />
        <Field label="Protect">
          <Select ariaLabel="Protect channel" value={protectChannel} onChange={setProtectChannel} options={channels} className="w-40" />
        </Field>
        <Check label="Protect Skin Tones" checked={protectSkin} onChange={setProtectSkin} />
      </div>
    </Dialog>
  );
}
