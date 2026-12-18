// Dialogs for Auto-Align Layers, Auto-Blend Layers, Photomerge, Focus Stack and Merge to HDR.

import type { AlignProjection, AutoBlendMode, DocInfo, HdrMergeMode, LayerInfo } from "@rasterveil/wasm-bridge";
import { FolderPlus, Trash2 } from "lucide-react";
import { useState } from "react";
import { IMAGE_ACCEPT, pickFiles } from "../menus/files";
import { openFilesAsStack, runOn } from "../state/actions";
import { activeDoc } from "../state/docs";
import { notifyError, useUi } from "../state/ui";
import { Button, Check, Dialog, Field, NumberInput, Segmented, Select } from "../ui/controls";

const close = () => useUi.getState().closeDialog();

const PROJECTIONS: [AlignProjection, string][] = [
  ["auto", "Auto"],
  ["perspective", "Perspective"],
  ["cylindrical", "Cylindrical"],
  ["reposition", "Reposition"],
  ["similarity", "Similarity (Scale & Rotate)"],
];

/**
 * Candidate raster layers from the active document: selected raster layers
 * when at least 2 are selected, otherwise all visible raster layers.
 */
function candidateLayers(info: DocInfo | undefined): LayerInfo[] {
  if (!info) return [];
  const raster = info.layers.filter((l) => l.kind === "raster");
  const selected = raster.filter((l) => info.selectedLayers.includes(l.id));
  if (selected.length >= 2) return selected;
  const visible = raster.filter((l) => l.visible);
  return visible.length >= 2 ? visible : raster;
}

// ------------------------------------------------------------------ Auto-Align Layers

export function AutoAlignDialog() {
  const d = activeDoc();
  const layers = candidateLayers(d?.info);
  const [projection, setProjection] = useState<AlignProjection>("auto");
  const [expandCanvas, setExpandCanvas] = useState(true);
  const [running, setRunning] = useState(false);

  const apply = async () => {
    if (!d || layers.length < 2) return;
    setRunning(true);
    try {
      const r = await runOn(
        d.id,
        { cmd: "auto-align-layers", ids: layers.map((l) => l.id), options: { projection, expand_canvas: expandCanvas } },
        { busy: "Aligning layers…" },
      );
      if (r) close();
    } finally {
      setRunning(false);
    }
  };

  return (
    <Dialog
      open
      onClose={close}
      title="Auto-Align Layers"
      width="w-96"
      footer={
        <>
          <Button onClick={close} disabled={running}>
            Cancel
          </Button>
          <Button variant="primary" disabled={running || layers.length < 2} onClick={() => void apply()}>
            {running ? "Aligning…" : "OK"}
          </Button>
        </>
      }
    >
      <div className="grid gap-3 text-xs">
        <Field label="Projection">
          <Select ariaLabel="Projection" value={projection} onChange={setProjection} options={PROJECTIONS} />
        </Field>
        <Check label="Expand canvas to fit aligned layers" checked={expandCanvas} onChange={setExpandCanvas} />
        <p className="text-[11px] text-muted">
          {layers.length >= 2
            ? `Aligning ${layers.length} raster layers (${layers.map((l) => l.name).join(", ")}).`
            : "At least two raster layers are required."}
        </p>
      </div>
    </Dialog>
  );
}

// ------------------------------------------------------------------ Auto-Blend Layers

export function AutoBlendDialog() {
  const d = activeDoc();
  const layers = candidateLayers(d?.info);
  const [mode, setMode] = useState<AutoBlendMode>("panorama");
  const [seamlessTones, setSeamlessTones] = useState(true);
  const [running, setRunning] = useState(false);

  const apply = async () => {
    if (!d || layers.length < 2) return;
    setRunning(true);
    try {
      const r = await runOn(
        d.id,
        { cmd: "auto-blend-layers", ids: layers.map((l) => l.id), options: { mode, seamless_tones: seamlessTones } },
        { busy: mode === "panorama" ? "Blending panorama…" : "Stacking focus planes…" },
      );
      if (r) close();
    } finally {
      setRunning(false);
    }
  };

  return (
    <Dialog
      open
      onClose={close}
      title="Auto-Blend Layers"
      width="w-96"
      footer={
        <>
          <Button onClick={close} disabled={running}>
            Cancel
          </Button>
          <Button variant="primary" disabled={running || layers.length < 2} onClick={() => void apply()}>
            {running ? "Blending…" : "OK"}
          </Button>
        </>
      }
    >
      <div className="grid gap-3 text-xs">
        <Field label="Blend Method">
          <Segmented<AutoBlendMode>
            ariaLabel="Blend method"
            value={mode}
            onChange={setMode}
            options={[
              { value: "panorama", label: "Panorama" },
              { value: "stack", label: "Stack Images" },
            ]}
          />
        </Field>
        <Check label="Seamless Tones and Colors" checked={seamlessTones} onChange={setSeamlessTones} />
        <p className="text-[11px] text-muted">
          {mode === "panorama"
            ? "Computes optimal seam boundaries and merges overlapping layers via multiband Laplacian pyramid blending."
            : "Focus stacking: selects the sharpest local regions across every layer and fuses them without halos."}
        </p>
        <p className="text-[11px] text-muted">
          {layers.length >= 2 ? `Using ${layers.length} raster layers.` : "At least two raster layers are required."}
        </p>
      </div>
    </Dialog>
  );
}

// ------------------------------------------------------------------ Shared source picker (open layers or files)

type MergeSource = "layers" | "files";

function SourcePicker({
  source,
  setSource,
  files,
  setFiles,
  layerCount,
}: {
  source: MergeSource;
  setSource: (s: MergeSource) => void;
  files: File[];
  setFiles: (f: File[]) => void;
  layerCount: number;
}) {
  return (
    <div className="grid gap-2">
      <Field label="Source">
        <Segmented<MergeSource>
          ariaLabel="Source"
          value={source}
          onChange={setSource}
          options={[
            { value: "layers", label: `Open Layers (${layerCount})` },
            { value: "files", label: `Image Files (${files.length})` },
          ]}
        />
      </Field>
      {source === "files" && (
        <div className="grid gap-1.5 rounded border border-line bg-panel-2 p-2">
          <div className="flex items-center justify-between">
            <span className="text-[11px] text-muted">{files.length} {files.length === 1 ? "file" : "files"} selected</span>
            <Button
              onClick={() =>
                pickFiles({ accept: IMAGE_ACCEPT, multiple: true }, (picked) => {
                  setFiles([...files, ...picked]);
                })
              }
            >
              <FolderPlus size={13} /> Add Files…
            </Button>
          </div>
          {files.length > 0 && (
            <ul className="max-h-28 overflow-y-auto text-[11px]">
              {files.map((f, i) => (
                <li key={`${f.name}-${i}`} className="flex items-center justify-between gap-2 py-0.5">
                  <span className="truncate">{f.name}</span>
                  <button
                    type="button"
                    aria-label={`Remove ${f.name}`}
                    className="rounded p-0.5 text-muted hover:bg-hover hover:text-fg"
                    onClick={() => setFiles(files.filter((_, j) => j !== i))}
                  >
                    <Trash2 size={12} />
                  </button>
                </li>
              ))}
            </ul>
          )}
        </div>
      )}
    </div>
  );
}

// ------------------------------------------------------------------ Photomerge

export function PhotomergeDialog() {
  const d = activeDoc();
  const layers = candidateLayers(d?.info);
  const [source, setSource] = useState<MergeSource>(layers.length >= 2 ? "layers" : "files");
  const [files, setFiles] = useState<File[]>([]);
  const [projection, setProjection] = useState<AlignProjection>("auto");
  const [blend, setBlend] = useState(true);
  const [seamlessTones, setSeamlessTones] = useState(true);
  const [running, setRunning] = useState(false);

  const ready = source === "layers" ? !!d && layers.length >= 2 : files.length >= 2;

  const apply = async () => {
    if (!ready) return;
    setRunning(true);
    try {
      let targetDoc: number;
      let ids: number[];
      if (source === "files") {
        const stacked = await openFilesAsStack(files, "Panorama");
        targetDoc = stacked.doc;
        ids = stacked.ids;
      } else {
        targetDoc = d!.id;
        ids = layers.map((l) => l.id);
      }
      const r = await runOn(
        targetDoc,
        { cmd: "photomerge", ids, options: { projection, blend, seamless_tones: seamlessTones } },
        { busy: "Stitching panorama…" },
      );
      if (r) close();
    } catch (e) {
      notifyError(e, "Photomerge failed");
    } finally {
      setRunning(false);
    }
  };

  return (
    <Dialog
      open
      onClose={close}
      title="Photomerge"
      width="w-[28rem]"
      footer={
        <>
          <Button onClick={close} disabled={running}>
            Cancel
          </Button>
          <Button variant="primary" disabled={running || !ready} onClick={() => void apply()}>
            {running ? "Stitching…" : "Stitch"}
          </Button>
        </>
      }
    >
      <div className="grid gap-3 text-xs">
        <SourcePicker source={source} setSource={setSource} files={files} setFiles={setFiles} layerCount={layers.length} />
        <Field label="Layout">
          <Select ariaLabel="Layout" value={projection} onChange={setProjection} options={PROJECTIONS} />
        </Field>
        <Check label="Blend Images Together" checked={blend} onChange={setBlend} />
        <Check label="Seamless Tones and Colors" checked={seamlessTones} disabled={!blend} onChange={setSeamlessTones} />
        <p className="text-[11px] text-muted">Matches keypoints across overlapping photos with RANSAC, expands the canvas, and stitches seams with multiband Laplacian blending.</p>
      </div>
    </Dialog>
  );
}

// ------------------------------------------------------------------ Focus Stack

export function FocusStackDialog() {
  const d = activeDoc();
  const layers = candidateLayers(d?.info);
  const [source, setSource] = useState<MergeSource>(layers.length >= 2 ? "layers" : "files");
  const [files, setFiles] = useState<File[]>([]);
  const [autoAlign, setAutoAlign] = useState(true);
  const [seamlessTones, setSeamlessTones] = useState(true);
  const [running, setRunning] = useState(false);

  const ready = source === "layers" ? !!d && layers.length >= 2 : files.length >= 2;

  const apply = async () => {
    if (!ready) return;
    setRunning(true);
    try {
      let targetDoc: number;
      let ids: number[];
      if (source === "files") {
        const stacked = await openFilesAsStack(files, "Focus Stack");
        targetDoc = stacked.doc;
        ids = stacked.ids;
      } else {
        targetDoc = d!.id;
        ids = layers.map((l) => l.id);
      }
      if (autoAlign) {
        // Attempt alignment; proceed even if frames are already aligned or low-corner.
        await runOn(
          targetDoc,
          { cmd: "auto-align-layers", ids, options: { projection: "reposition", expand_canvas: true } },
          { busy: "Aligning focus planes…", silent: true },
        );
      }
      const r = await runOn(
        targetDoc,
        { cmd: "auto-blend-layers", ids, options: { mode: "stack", seamless_tones: seamlessTones } },
        { busy: "Merging sharpest focus…" },
      );
      if (r) close();
    } catch (e) {
      notifyError(e, "Focus Stack failed");
    } finally {
      setRunning(false);
    }
  };

  return (
    <Dialog
      open
      onClose={close}
      title="Focus Stack"
      width="w-[28rem]"
      footer={
        <>
          <Button onClick={close} disabled={running}>
            Cancel
          </Button>
          <Button variant="primary" disabled={running || !ready} onClick={() => void apply()}>
            {running ? "Stacking…" : "Merge Focus"}
          </Button>
        </>
      }
    >
      <div className="grid gap-3 text-xs">
        <SourcePicker source={source} setSource={setSource} files={files} setFiles={setFiles} layerCount={layers.length} />
        <Check label="Auto-Align Source Images" checked={autoAlign} onChange={setAutoAlign} />
        <Check label="Seamless Tones and Colors" checked={seamlessTones} onChange={setSeamlessTones} />
        <p className="text-[11px] text-muted">Evaluates local modified-Laplacian sharpness on every exposure plane and fuses the sharpest areas using a Laplacian pyramid.</p>
      </div>
    </Dialog>
  );
}

// ------------------------------------------------------------------ Merge to HDR

export function MergeHdrDialog() {
  const d = activeDoc();
  const layers = candidateLayers(d?.info);
  const [source, setSource] = useState<MergeSource>(layers.length >= 2 ? "layers" : "files");
  const [files, setFiles] = useState<File[]>([]);
  const [mode, setMode] = useState<HdrMergeMode>("linear32-bit");
  const [autoAlign, setAutoAlign] = useState(true);
  const [removeGhosts, setRemoveGhosts] = useState(false);
  const [manualEv, setManualEv] = useState(false);
  const [evs, setEvs] = useState<number[]>([]);
  const [running, setRunning] = useState(false);

  const count = source === "layers" ? layers.length : files.length;
  const itemNames = source === "layers" ? layers.map((l) => l.name) : files.map((f) => f.name);
  const ready = source === "layers" ? !!d && layers.length >= 2 : files.length >= 2;

  const evAt = (i: number): number => {
    if (i < evs.length) return evs[i]!;
    if (count <= 1) return 0;
    // Default symmetric 2 EV bracket spread centered at 0.
    return Math.round((i - (count - 1) / 2) * 2 * 10) / 10;
  };

  const setEvAt = (i: number, v: number) => {
    const next = Array.from({ length: count }, (_, idx) => evAt(idx));
    next[i] = v;
    setEvs(next);
  };

  const apply = async () => {
    if (!ready) return;
    setRunning(true);
    try {
      let targetDoc: number;
      let ids: number[];
      if (source === "files") {
        const stacked = await openFilesAsStack(files, "HDR Merge");
        targetDoc = stacked.doc;
        ids = stacked.ids;
      } else {
        targetDoc = d!.id;
        ids = layers.map((l) => l.id);
      }
      const evOffsets = manualEv ? Array.from({ length: ids.length }, (_, i) => evAt(i)) : [];
      const r = await runOn(
        targetDoc,
        {
          cmd: "merge-hdr",
          ids,
          options: {
            mode,
            auto_align: autoAlign,
            remove_ghosts: removeGhosts,
            ev_offsets: evOffsets,
          },
        },
        { busy: "Merging HDR…" },
      );
      if (r) close();
    } catch (e) {
      notifyError(e, "Merge to HDR failed");
    } finally {
      setRunning(false);
    }
  };

  return (
    <Dialog
      open
      onClose={close}
      title="Merge to HDR"
      width="w-[29rem]"
      footer={
        <>
          <Button onClick={close} disabled={running}>
            Cancel
          </Button>
          <Button variant="primary" disabled={running || !ready} onClick={() => void apply()}>
            {running ? "Merging…" : "Merge"}
          </Button>
        </>
      }
    >
      <div className="grid gap-3 text-xs">
        <SourcePicker source={source} setSource={setSource} files={files} setFiles={setFiles} layerCount={layers.length} />
        <Field label="Output Mode">
          <Segmented<HdrMergeMode>
            ariaLabel="HDR mode"
            value={mode}
            onChange={setMode}
            options={[
              { value: "linear32-bit", label: "32-Bit Linear HDR" },
              { value: "exposure-fusion", label: "Exposure Fusion" },
            ]}
          />
        </Field>
        <Check label="Attempt to Automatically Align Source Images" checked={autoAlign} onChange={setAutoAlign} />
        <Check label="Remove Ghosts" checked={removeGhosts} onChange={setRemoveGhosts} />
        <Check label="Specify Exposure (EV) Offsets Manually" checked={manualEv} onChange={setManualEv} />
        {manualEv && count > 0 && (
          <div className="grid max-h-32 gap-1.5 overflow-y-auto rounded border border-line bg-panel-2 p-2">
            {itemNames.map((name, i) => (
              <div key={`${name}-${i}`} className="flex items-center justify-between gap-2 text-[11px]">
                <span className="truncate">{name}</span>
                <NumberInput ariaLabel={`EV for ${name}`} className="w-20" value={evAt(i)} min={-12} max={12} step={0.5} decimals={1} unit="EV" onChange={(v) => setEvAt(i, v)} />
              </div>
            ))}
          </div>
        )}
        <p className="text-[11px] text-muted">
          {mode === "linear32-bit"
            ? "Reconstructs full-range 32-bit floating-point linear radiance. Use Image ▸ Adjustments ▸ HDR Toning… afterwards for local tone mapping."
            : "Mertens exposure fusion: combines contrast, saturation and well-exposedness weights directly into a display-ready image via Laplacian pyramid."}
        </p>
      </div>
    </Dialog>
  );
}
