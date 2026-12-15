import type { CameraRawSettings, Command } from "@rasterveil/wasm-bridge";
import { useState } from "react";
import { activeDoc, layerById } from "../state/docs";
import { Button, Dialog } from "../ui/controls";
import { CAMERA_RAW_DEFAULTS, CameraRawPanels, cameraRawFilter } from "./CameraRawPanels";
import { PreviewFooter, useDialogPreview } from "./EffectDialogs";

/**
 * Filter ▸ Camera Raw Filter: photographic development of the active layer
 * (or, on a smart object, a new smart filter), previewed on the canvas.
 */
export function CameraRawDialog() {
  const d = activeDoc();
  const layer = d ? layerById(d.info, d.info.activeLayer) : null;
  const [value, setValue] = useState<CameraRawSettings>(CAMERA_RAW_DEFAULTS);
  const [preview, setPreview] = useState(true);
  const smart = layer?.kind === "smart-object";
  const filter = cameraRawFilter(value);
  const command: Command | null =
    d && layer
      ? smart
        ? { cmd: "set-smart-filters", id: layer.id, filters: [...(layer.smart?.filters ?? []), { filter, enabled: true, opacity: 1, blend_mode: "normal" }] }
        : { cmd: "apply-filter", id: layer.id, target: "pixels", filter }
      : null;
  const p = useDialogPreview("Camera Raw Filter", command, preview);
  if (!d || !layer) return null;
  return (
    <Dialog
      open
      modal={false}
      width="w-[22rem]"
      onClose={() => void p.cancel()}
      title={`Camera Raw Filter${smart ? " (smart filter)" : ""}`}
      footer={
        <>
          <Button onClick={() => setValue(CAMERA_RAW_DEFAULTS)}>
            Reset All
          </Button>
          <PreviewFooter preview={preview} setPreview={setPreview} onCancel={() => void p.cancel()} onApply={() => void p.apply()} disabled={!p.ready} />
        </>
      }
    >
      <CameraRawPanels value={value} onChange={setValue} />
      {d.info.selection.active && <p className="mt-3 text-[11px] text-muted">Applied inside the selection; its bounds frame the vignette.</p>}
    </Dialog>
  );
}
