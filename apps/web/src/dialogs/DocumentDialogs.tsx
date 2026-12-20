import type { Anchor, BitDepth, ColorSpace, ImageFormat, Resample } from "@rasterveil/wasm-bridge";
import { Download, FolderOpen, Pencil, Trash } from "lucide-react";
import { useEffect, useState } from "react";
import { COLOR_SPACES, colorSpaceLabel, toCss } from "../lib/color";
import { baseName, formatBytes, formatDate } from "../lib/format";
import { closeDocument, exportImage, newDocument, openFromLibrary, run, saveProject } from "../state/actions";
import { activeDoc, useDocs } from "../state/docs";
import { useTools } from "../state/tools";
import { notifyError, useUi } from "../state/ui";
import { deleteProject, getProjectBytes, listProjects, renameProject, requestPersistence, storageInfo, type ProjectMeta, type StorageInfo } from "../storage/projects";
import { Button, Check, Dialog, Field, NumberInput, Segmented, Select, cx } from "../ui/controls";
import { ProjectThumb } from "./ProjectThumb";
import { INTENTS, useProof } from "../state/proof";

const close = () => useUi.getState().closeDialog();

const PRESETS: { label: string; w: number; h: number; dpi: number }[] = [
  { label: "Default (1920 × 1080)", w: 1920, h: 1080, dpi: 72 },
  { label: "4K UHD (3840 × 2160)", w: 3840, h: 2160, dpi: 72 },
  { label: "Square (2048 × 2048)", w: 2048, h: 2048, dpi: 72 },
  { label: "Instagram post (1080 × 1350)", w: 1080, h: 1350, dpi: 72 },
  { label: "A4 portrait, 300 ppi", w: 2480, h: 3508, dpi: 300 },
  { label: "Letter portrait, 300 ppi", w: 2550, h: 3300, dpi: 300 },
  { label: "Web banner (1500 × 500)", w: 1500, h: 500, dpi: 72 },
];

const MAX_SIDE = 30000;

export function NewDocumentDialog() {
  const [name, setName] = useState("Untitled");
  const [w, setW] = useState(1920);
  const [h, setH] = useState(1080);
  const [dpi, setDpi] = useState(72);
  const [depth, setDepth] = useState<BitDepth>("u8");
  const [bg, setBg] = useState<"white" | "black" | "background" | "transparent">("white");
  const bgColor = useTools((s) => s.background);
  const mp = (w * h) / 1e6;
  const bytes = w * h * 4 * (depth === "u8" ? 1 : depth === "u16" ? 2 : 4);
  const create = () => {
    const background = bg === "transparent" ? null : bg === "white" ? { r: 1, g: 1, b: 1, a: 1 } : bg === "black" ? { r: 0, g: 0, b: 0, a: 1 } : bgColor;
    close();
    void newDocument({ name: name.trim() || "Untitled", width: w, height: h, depth, background, dpi });
  };
  return (
    <Dialog
      open
      onClose={close}
      title="New Document"
      footer={
        <>
          <Button onClick={close}>Cancel</Button>
          <Button variant="primary" onClick={create} disabled={w < 1 || h < 1 || w > MAX_SIDE || h > MAX_SIDE}>
            Create
          </Button>
        </>
      }
    >
      <form
        className="grid gap-3"
        onSubmit={(e) => {
          e.preventDefault();
          create();
        }}
      >
        <Field label="Name">
          <input aria-label="Document name" value={name} onChange={(e) => setName(e.currentTarget.value)} maxLength={120} className="w-48 rounded border border-line bg-input px-2 py-0.5 text-xs text-fg outline-none focus:border-accent" />
        </Field>
        <Field label="Preset">
          <Select
            ariaLabel="Preset"
            value=""
            onChange={(v) => {
              const p = PRESETS[Number(v)];
              if (p) {
                setW(p.w);
                setH(p.h);
                setDpi(p.dpi);
              }
            }}
            options={[["", "Choose…"], ...PRESETS.map((p, i) => [String(i), p.label] as const)]}
            className="w-48"
          />
        </Field>
        <Field label="Width">
          <NumberInput ariaLabel="Width" className="w-28" value={w} min={1} max={MAX_SIDE} unit="px" onChange={setW} />
        </Field>
        <Field label="Height">
          <NumberInput ariaLabel="Height" className="w-28" value={h} min={1} max={MAX_SIDE} unit="px" onChange={setH} />
        </Field>
        <Field label="Resolution">
          <NumberInput ariaLabel="Resolution" className="w-28" value={dpi} min={1} max={10000} unit="ppi" onChange={setDpi} />
        </Field>
        <Field label="Bit depth">
          <Segmented<BitDepth> ariaLabel="Bit depth" value={depth} onChange={setDepth} options={[{ value: "u8", label: "8-bit" }, { value: "u16", label: "16-bit" }, { value: "f32", label: "32-bit float" }]} />
        </Field>
        <Field label="Background">
          <Select ariaLabel="Background" value={bg} onChange={setBg} options={[["white", "White"], ["black", "Black"], ["background", "Background color"], ["transparent", "Transparent"]]} className="w-48" />
        </Field>
        <p className="text-[11px] text-muted">
          {mp.toFixed(1)} megapixels · about {formatBytes(bytes)} per full layer
          {bg === "background" && (
            <>
              {" "}
              · <span className="inline-block h-2.5 w-2.5 rounded-sm border border-line align-middle" style={{ background: toCss(bgColor) }} />
            </>
          )}
        </p>
        <button type="submit" className="hidden" />
      </form>
    </Dialog>
  );
}

const RESAMPLE: readonly (readonly [Resample, string])[] = [
  ["bicubic", "Bicubic (smooth)"],
  ["lanczos3", "Lanczos (sharpest)"],
  ["bilinear", "Bilinear"],
  ["nearest", "Nearest neighbor (hard edges)"],
];

export function ImageSizeDialog() {
  const d = activeDoc();
  const [w, setW] = useState(d?.info.width ?? 1);
  const [h, setH] = useState(d?.info.height ?? 1);
  const [dpi, setDpi] = useState(d?.info.dpi ?? 72);
  const [link, setLink] = useState(true);
  const [resample, setResample] = useState(true);
  const [filter, setFilter] = useState<Resample>("bicubic");
  if (!d) return null;
  const ratio = d.info.width / d.info.height;
  const apply = () => {
    close();
    void run({ cmd: "image-size", width: resample ? w : d.info.width, height: resample ? h : d.info.height, filter, dpi }, { busy: "Resizing…" });
  };
  return (
    <Dialog
      open
      onClose={close}
      title="Image Size"
      footer={
        <>
          <Button onClick={close}>Cancel</Button>
          <Button variant="primary" onClick={apply}>
            OK
          </Button>
        </>
      }
    >
      <div className="grid gap-3">
        <p className="text-[11px] text-muted">
          Current: {d.info.width} × {d.info.height} px at {Math.round(d.info.dpi)} ppi
        </p>
        <Check label="Resample pixels" checked={resample} onChange={setResample} />
        <Field label="Width">
          <NumberInput
            ariaLabel="Width"
            className="w-28"
            disabled={!resample}
            value={w}
            min={1}
            max={MAX_SIDE}
            unit="px"
            onChange={(v) => {
              setW(v);
              if (link) setH(Math.max(1, Math.round(v / ratio)));
            }}
          />
        </Field>
        <Field label="Height">
          <NumberInput
            ariaLabel="Height"
            className="w-28"
            disabled={!resample}
            value={h}
            min={1}
            max={MAX_SIDE}
            unit="px"
            onChange={(v) => {
              setH(v);
              if (link) setW(Math.max(1, Math.round(v * ratio)));
            }}
          />
        </Field>
        <Check label="Constrain proportions" checked={link} onChange={setLink} />
        <Field label="Resolution">
          <NumberInput ariaLabel="Resolution" className="w-28" value={dpi} min={1} max={10000} decimals={1} unit="ppi" onChange={setDpi} />
        </Field>
        <Field label="Resampling">
          <Select ariaLabel="Resampling" value={filter} onChange={setFilter} options={RESAMPLE} disabled={!resample} />
        </Field>
        <p className="text-[11px] text-muted">
          Print size: {((w / dpi) * 2.54).toFixed(2)} × {((h / dpi) * 2.54).toFixed(2)} cm. Smart objects, shapes and text are re-rendered rather than resampled.
        </p>
      </div>
    </Dialog>
  );
}

const ANCHORS: Anchor[] = ["top-left", "top", "top-right", "left", "center", "right", "bottom-left", "bottom", "bottom-right"];

export function CanvasSizeDialog() {
  const d = activeDoc();
  const [w, setW] = useState(d?.info.width ?? 1);
  const [h, setH] = useState(d?.info.height ?? 1);
  const [relative, setRelative] = useState(false);
  const [anchor, setAnchor] = useState<Anchor>("center");
  const [ext, setExt] = useState<"background" | "foreground" | "white" | "black" | "transparent">("background");
  const t = useTools();
  if (!d) return null;
  const W = relative ? d.info.width + w : w;
  const H = relative ? d.info.height + h : h;
  const extension = ext === "background" ? t.background : ext === "foreground" ? t.foreground : ext === "white" ? { r: 1, g: 1, b: 1, a: 1 } : ext === "black" ? { r: 0, g: 0, b: 0, a: 1 } : { r: 0, g: 0, b: 0, a: 0 };
  return (
    <Dialog
      open
      onClose={close}
      title="Canvas Size"
      footer={
        <>
          <Button onClick={close}>Cancel</Button>
          <Button
            variant="primary"
            disabled={W < 1 || H < 1 || W > MAX_SIDE || H > MAX_SIDE}
            onClick={() => {
              close();
              void run({ cmd: "canvas-size", width: W, height: H, anchor, extension });
            }}
          >
            OK
          </Button>
        </>
      }
    >
      <div className="grid gap-3">
        <p className="text-[11px] text-muted">
          Current: {d.info.width} × {d.info.height} px
        </p>
        <Check
          label="Relative"
          checked={relative}
          onChange={(r) => {
            setRelative(r);
            setW(r ? 0 : d.info.width);
            setH(r ? 0 : d.info.height);
          }}
        />
        <Field label="Width">
          <NumberInput ariaLabel="Width" className="w-28" value={w} min={relative ? 1 - d.info.width : 1} max={MAX_SIDE} unit="px" onChange={setW} />
        </Field>
        <Field label="Height">
          <NumberInput ariaLabel="Height" className="w-28" value={h} min={relative ? 1 - d.info.height : 1} max={MAX_SIDE} unit="px" onChange={setH} />
        </Field>
        <Field label="Anchor">
          <div role="radiogroup" aria-label="Anchor" className="grid grid-cols-3 gap-0.5">
            {ANCHORS.map((a) => (
              <button key={a} type="button" role="radio" aria-checked={a === anchor} aria-label={a} onClick={() => setAnchor(a)} className={cx("h-6 w-6 rounded-sm border", a === anchor ? "border-accent bg-accent" : "border-line bg-input hover:bg-hover")} />
            ))}
          </div>
        </Field>
        <Field label="Extension color">
          <Select ariaLabel="Extension color" value={ext} onChange={setExt} options={[["background", "Background"], ["foreground", "Foreground"], ["white", "White"], ["black", "Black"], ["transparent", "Transparent"]]} />
        </Field>
        <p className="text-[11px] text-muted">
          New size: {W} × {H} px. The extension color fills new area on the background layer; other layers extend with transparency.
        </p>
      </div>
    </Dialog>
  );
}


export function ColorSpaceDialog() {
  const d = activeDoc();
  // A kept profile is applied by converting into the space proposed for it.
  const proposed = d?.info.iccProfile?.applied === false ? d.info.iccProfile.suggested : null;
  const [space, setSpace] = useState<ColorSpace>(proposed ?? d?.info.colorSpace ?? "srgb");
  const [mode, setMode] = useState<"convert" | "assign">("convert");
  if (!d) return null;
  const profile = d.info.iccProfile;
  // A kept profile is applied by converting, even into the same space.
  const kept = profile !== null && !profile.applied && profile.kind !== null;
  const unchanged = space === d.info.colorSpace && (mode === "convert" ? !kept : !d.info.hasIccProfile);
  return (
    <Dialog
      open
      onClose={close}
      title="Color Space"
      footer={
        <>
          <Button onClick={close}>Cancel</Button>
          <Button
            variant="primary"
            disabled={unchanged}
            onClick={() => {
              close();
              void run({ cmd: "set-color-space", space, convert: mode === "convert" }, { busy: "Converting…" });
            }}
          >
            OK
          </Button>
        </>
      }
    >
      <div className="grid gap-3">
        <p className="text-xs text-muted">
          Current: {colorSpaceLabel(d.info.colorSpace)}
          {profile && (profile.applied ? ` (profile “${profile.description}”)` : ` (embedded profile “${profile.description}” not applied)`)}
        </p>
        {kept && mode === "convert" && (
          <p className="text-[11px] text-muted">
            Converting applies the embedded profile.{proposed && ` ${colorSpaceLabel(proposed)} is the smallest working space that holds its colors.`}
          </p>
        )}
        <Field label="Working space">
          <Select ariaLabel="Working space" value={space} onChange={setSpace} options={COLOR_SPACES} />
        </Field>
        <Segmented<"convert" | "assign">
          ariaLabel="Mode"
          value={mode}
          onChange={setMode}
          options={[
            { value: "convert", label: "Convert pixels" },
            { value: "assign", label: "Assign only" },
          ]}
        />
        <p className="text-[11px] text-muted">
          {mode === "convert"
            ? `Recomputes every layer's pixels and colors so they keep their appearance in the new space${kept ? ", converting from the embedded profile" : ""} (relative colorimetric; colors outside the new gamut are clipped). Adjustment settings and layer style colors are kept as they are.`
            : "Keeps the pixel values and only changes the document's working space (used for display, conversions and exported profiles)."}{" "}
          An embedded profile is removed. The canvas is shown in sRGB: other working spaces are converted for display, and colors outside sRGB are clipped on screen only.
        </p>
      </div>
    </Dialog>
  );
}

export function RotateArbitraryDialog() {
  const [deg, setDeg] = useState(15);
  const [filter, setFilter] = useState<Resample>("bicubic");
  return (
    <Dialog
      open
      onClose={close}
      title="Rotate Canvas"
      footer={
        <>
          <Button onClick={close}>Cancel</Button>
          <Button
            variant="primary"
            onClick={() => {
              close();
              void run({ cmd: "rotate-canvas", rotation: { type: "arbitrary", degrees: deg }, filter }, { busy: "Rotating…" });
            }}
          >
            OK
          </Button>
        </>
      }
    >
      <div className="grid gap-3">
        <Field label="Angle (clockwise)">
          <NumberInput ariaLabel="Angle" className="w-24" value={deg} min={-359.99} max={359.99} decimals={2} unit="°" onChange={setDeg} />
        </Field>
        <Field label="Resampling">
          <Select ariaLabel="Resampling" value={filter} onChange={setFilter} options={RESAMPLE} />
        </Field>
        <p className="text-[11px] text-muted">The canvas grows to fit the rotated image.</p>
      </div>
    </Dialog>
  );
}

export const EXPORT_FORMATS: { value: ImageFormat; label: string; ext: string; depths: BitDepth[]; quality: boolean; alpha: boolean; layered?: boolean }[] = [
  { value: "png", label: "PNG", ext: "png", depths: ["u8", "u16"], quality: false, alpha: true },
  { value: "jpeg", label: "JPEG", ext: "jpg", depths: ["u8"], quality: true, alpha: false },
  { value: "webp", label: "WebP (lossless)", ext: "webp", depths: ["u8"], quality: false, alpha: true },
  { value: "tiff", label: "TIFF", ext: "tif", depths: ["u8", "u16", "f32"], quality: false, alpha: true },
  { value: "exr", label: "OpenEXR (32-bit float)", ext: "exr", depths: ["f32"], quality: false, alpha: true },
  { value: "bmp", label: "BMP", ext: "bmp", depths: ["u8"], quality: false, alpha: false },
  { value: "gif", label: "GIF (256 colors)", ext: "gif", depths: ["u8"], quality: false, alpha: true },
  { value: "psd", label: "Photoshop (layered PSD)", ext: "psd", depths: [], quality: false, alpha: true, layered: true },
  { value: "ora", label: "OpenRaster (layered ORA)", ext: "ora", depths: [], quality: false, alpha: true, layered: true },
];

export function ExportDialog() {
  const d = activeDoc();
  const bg = useTools((s) => s.background);
  const [format, setFormat] = useState<ImageFormat>("png");
  const [quality, setQuality] = useState(90);
  const [depth, setDepth] = useState<BitDepth>("u8");
  const [scale, setScale] = useState(100);
  const [selectionOnly, setSelectionOnly] = useState(false);
  const [flatten, setFlatten] = useState(false);
  const [icc, setIcc] = useState(true);
  const [toSrgb, setToSrgb] = useState(false);
  const [animatedGif, setAnimatedGif] = useState(true);
  const [color, setColor] = useState<"rgb" | "cmyk">("rgb");
  const proofProfile = useProof((s) => s.profile);
  const intent = useProof((s) => s.intent);
  const [name, setName] = useState(baseName(d?.info.name ?? "image"));
  const [busy, setBusy] = useState(false);
  if (!d) return null;
  const f = EXPORT_FORMATS.find((x) => x.value === format) ?? EXPORT_FORMATS[0];
  if (!f) return null;
  // CMYK separations (TIFF and flattened PSD) with the Proof Setup profile.
  const cmykFormat = format === "tiff" || format === "psd";
  const cmyk = cmykFormat && proofProfile !== null && color === "cmyk";
  const depths: BitDepth[] = cmyk ? ["u8", "u16"] : f.depths;
  const layered = f.layered === true && !cmyk;
  const profile = d.info.iccProfile;
  const kept = profile !== null && !profile.applied && profile.kind !== null;
  // Formats whose files carry an ICC profile (PSD always embeds one).
  const carriesIcc = ["png", "jpeg", "webp", "tiff"].includes(format);
  const srgbChoice = d.info.colorSpace !== "srgb" || kept;
  const effDepth = depths.includes(depth) ? depth : (depths[0] ?? d.info.depth);
  const region = !layered && selectionOnly && d.info.selection.bounds ? d.info.selection.bounds : null;
  const effScale = layered ? 100 : scale;
  const outW = Math.max(1, Math.round(((region?.w ?? d.info.width) * effScale) / 100));
  const outH = Math.max(1, Math.round(((region?.h ?? d.info.height) * effScale) / 100));
  const hasFrames = d.info.timeline.frames.length >= 2;
  const exportAnimated = format === "gif" && hasFrames && animatedGif;
  const go = async () => {
    setBusy(true);
    const ok = await exportImage(
      d.id,
      cmyk
        ? { format, depth: effDepth, background: { ...bg, a: 1 }, embed_icc: icc, region, scale: effScale / 100, cmyk: intent }
        : {
        format,
        quality,
        depth: layered ? null : effDepth,
        background: { ...bg, a: 1 },
        flatten_alpha: !layered && (!f.alpha || flatten),
        compression: 6,
        // For formats without profiles, asking for one makes the engine warn
        // that readers will take the (non-sRGB) pixels as sRGB.
        embed_icc: carriesIcc ? icc : srgbChoice && !toSrgb,
        region,
        scale: layered ? null : effScale / 100,
        convert_to_srgb: !layered && srgbChoice && toSrgb,
        animated: exportAnimated,
      },
      `${baseName(name)}.${f.ext}`,
    );
    setBusy(false);
    if (ok) close();
  };
  return (
    <Dialog
      open
      onClose={close}
      title="Export As"
      footer={
        <>
          <Button onClick={close}>Cancel</Button>
          <Button variant="primary" disabled={busy} onClick={() => void go()}>
            <Download size={13} /> {busy ? "Exporting…" : "Export"}
          </Button>
        </>
      }
    >
      <div className="grid gap-3">
        <Field label="File name">
          <span className="flex items-center gap-1">
            <input aria-label="File name" value={name} onChange={(e) => setName(e.currentTarget.value)} className="w-40 rounded border border-line bg-input px-2 py-0.5 text-xs text-fg outline-none focus:border-accent" />
            <span className="text-xs text-muted">.{f.ext}</span>
          </span>
        </Field>
        <Field label="Format">
          <Select ariaLabel="Format" value={format} onChange={setFormat} options={EXPORT_FORMATS.map((x) => [x.value, x.label] as const)} />
        </Field>
        {cmykFormat &&
          (proofProfile ? (
            <Field label="Color">
              <Segmented<"rgb" | "cmyk">
                ariaLabel="Color"
                value={color}
                onChange={setColor}
                options={[
                  { value: "rgb", label: "RGB" },
                  { value: "cmyk", label: "CMYK", title: `Separations made with “${proofProfile.description}”` },
                ]}
              />
            </Field>
          ) : (
            <p className="text-[11px] text-muted">To export CMYK, load your printer's profile in View ▸ Proof Setup.</p>
          ))}
        {cmyk && proofProfile && (
          <p className="text-[11px] text-muted">
            CMYK separations made with “{proofProfile.description}” ({INTENTS.find(([v]) => v === intent)?.[1] ?? intent}), flattened and without transparency.
          </p>
        )}
        {depths.length > 1 && (
          <Field label="Bit depth">
            <Segmented<BitDepth> ariaLabel="Bit depth" value={effDepth} onChange={setDepth} options={depths.map((x) => ({ value: x, label: x === "u8" ? "8" : x === "u16" ? "16" : "32f" }))} />
          </Field>
        )}
        {f.quality && (
          <Field label="Quality">
            <span className="flex items-center gap-2">
              <input type="range" aria-label="Quality slider" min={1} max={100} value={quality} onChange={(e) => setQuality(Number(e.currentTarget.value))} className="w-28 accent-accent" />
              <NumberInput ariaLabel="Quality" className="w-14" value={quality} min={1} max={100} onChange={setQuality} />
            </span>
          </Field>
        )}
        {layered ? (
          <p className="text-[11px] text-muted">
            Keeps layers, groups, masks, blend modes, opacity and visibility at the document size
            {format === "psd" ? ", in 8 or 16 bits per channel (32-bit documents are saved as 16-bit), with editable Type layers" : ""}. Shapes and smart objects become pixels; layer styles and adjustment layers appear only in the flattened image
            {format === "ora" ? "; OpenRaster has no masks or clipping, so masks are applied to the pixels" : ""}.
          </p>
        ) : (
          <>
          <Field label="Scale">
            <NumberInput ariaLabel="Scale" className="w-24" value={scale} min={1} max={800} unit="%" onChange={setScale} />
          </Field>
          {format === "gif" && hasFrames && (
            <Check label={`Export all animation frames (${d.info.timeline.frames.length} frames)`} checked={animatedGif} onChange={setAnimatedGif} />
          )}
          <Check label="Selection area only" checked={selectionOnly} disabled={!d.info.selection.active} onChange={setSelectionOnly} />
          {cmyk ? null : f.alpha ? <Check label="Flatten transparency onto the background color" checked={flatten} onChange={setFlatten} /> : <p className="text-[11px] text-muted">{f.label} has no transparency: transparent areas are filled with the background color.</p>}
          {srgbChoice && !cmyk && <Check label={`Convert to sRGB (from ${kept && profile ? `“${profile.description}”` : colorSpaceLabel(d.info.colorSpace)})`} checked={toSrgb} onChange={setToSrgb} />}
          {carriesIcc || cmyk ? (
            <Check label="Embed color profile" checked={icc} onChange={setIcc} />
          ) : (
            <p className="text-[11px] text-muted">{f.label} files cannot carry a color profile: readers take the pixels as sRGB{srgbChoice && !toSrgb ? ", so convert to sRGB to keep the colors" : ""}.</p>
          )}
          </>
        )}
        <p className="text-[11px] text-muted">
          Output: {outW} × {outH} px{!layered && effDepth !== d.info.depth && " · bit depth converted"}
          {format === "gif" && " · colors are quantized to a 256-color palette"}
          {format === "jpeg" && " · lossy"}
        </p>
      </div>
    </Dialog>
  );
}

export function ConfirmCloseDialog({ doc }: { doc: number }) {
  const d = useDocs((s) => s.docs[doc]);
  if (!d) return null;
  return (
    <Dialog
      open
      onClose={close}
      title="Unsaved Changes"
      footer={
        <>
          <Button onClick={close}>Cancel</Button>
          <Button
            variant="danger"
            onClick={() => {
              close();
              void closeDocument(doc, true);
            }}
          >
            Don't Save
          </Button>
          <Button
            variant="primary"
            onClick={async () => {
              close();
              if (await saveProject(doc)) await closeDocument(doc, true);
            }}
          >
            Save
          </Button>
        </>
      }
    >
      <p className="text-sm">Save changes to “{d.info.name}” before closing?</p>
      <p className="mt-2 text-xs text-muted">Projects are saved in this browser's local library. Use File ▸ Save Project File to keep a copy on disk.</p>
    </Dialog>
  );
}

export function ProjectsDialog() {
  const [items, setItems] = useState<ProjectMeta[] | null>(null);
  const [storage, setStorage] = useState<StorageInfo | null>(null);
  const [renaming, setRenaming] = useState<string | null>(null);
  const refresh = () => {
    void listProjects()
      .then(setItems)
      .catch((e: unknown) => {
        notifyError(e, "Could not read the project library");
        setItems([]);
      });
    void storageInfo().then(setStorage);
  };
  useEffect(refresh, []);
  const docs = useDocs((s) => s.docs);
  const openDocs = Object.values(docs).map((d) => d.projectId);
  return (
    <Dialog open onClose={close} title="Projects" width="w-[44rem]" footer={<Button onClick={close}>Close</Button>}>
      <div className="mb-3 flex items-center justify-between text-[11px] text-muted">
        <span>
          Stored in this browser only.
          {storage?.usage != null && ` ${formatBytes(storage.usage)} used${storage.quota ? ` of ${formatBytes(storage.quota)}` : ""}.`}
          {storage && (storage.persisted ? " Protected from automatic eviction." : " The browser may evict data under storage pressure.")}
        </span>
        {storage && !storage.persisted && (
          <Button
            onClick={async () => {
              const ok = await requestPersistence();
              useUi.getState().notify(ok ? "success" : "warning", ok ? "Storage is now persistent." : "The browser declined persistent storage.");
              refresh();
            }}
          >
            Keep data persistent
          </Button>
        )}
      </div>
      {items === null ? (
        <p className="text-xs text-muted">Loading…</p>
      ) : items.length === 0 ? (
        <p className="text-xs text-muted">No saved projects yet. Use File ▸ Save (Ctrl+S) to save a document here.</p>
      ) : (
        <ul className="grid grid-cols-3 gap-3">
          {items.map((p) => (
            <li key={p.id} className="rounded border border-line bg-panel-2 p-2">
              <ProjectThumb blob={p.thumbnail} className="h-28 w-full" />
              {renaming === p.id ? (
                <input
                  autoFocus
                  aria-label="Project name"
                  defaultValue={p.name}
                  className="mt-1.5 w-full rounded border border-accent bg-input px-1 text-xs text-fg outline-none"
                  onKeyDown={(e) => {
                    e.stopPropagation();
                    if (e.key === "Enter") e.currentTarget.blur();
                    if (e.key === "Escape") setRenaming(null);
                  }}
                  onBlur={async (e) => {
                    const n = e.currentTarget.value.trim();
                    setRenaming(null);
                    if (n && n !== p.name) {
                      await renameProject(p.id, n);
                      refresh();
                    }
                  }}
                />
              ) : (
                <div className="mt-1.5 truncate text-xs text-fg" title={p.name}>
                  {p.name}
                  {p.autosave && <span className="ml-1 text-warning">(recovered)</span>}
                </div>
              )}
              <div className="text-[10px] text-muted">
                {p.width} × {p.height} · {formatBytes(p.size)}
                <br />
                {formatDate(p.updated)}
              </div>
              <div className="mt-1.5 flex gap-1">
                <Button
                  variant="primary"
                  className="flex-1"
                  disabled={openDocs.includes(p.id)}
                  onClick={() => {
                    close();
                    void openFromLibrary(p.id);
                  }}
                >
                  <FolderOpen size={12} /> {openDocs.includes(p.id) ? "Open" : "Open"}
                </Button>
                <Button aria-label="Rename" onClick={() => setRenaming(p.id)}>
                  <Pencil size={12} />
                </Button>
                <Button
                  aria-label="Download .rvl"
                  onClick={async () => {
                    const bytes = await getProjectBytes(p.id);
                    if (!bytes) return;
                    const url = URL.createObjectURL(new Blob([bytes], { type: "application/x-rasterveil" }));
                    const a = document.createElement("a");
                    a.href = url;
                    a.download = `${baseName(p.name)}.rvl`;
                    a.click();
                    setTimeout(() => URL.revokeObjectURL(url), 30_000);
                  }}
                >
                  <Download size={12} />
                </Button>
                <Button
                  aria-label="Delete"
                  variant="ghost"
                  disabled={openDocs.includes(p.id)}
                  onClick={async () => {
                    if (!window.confirm(`Delete “${p.name}” from this browser? This cannot be undone.`)) return;
                    await deleteProject(p.id);
                    refresh();
                  }}
                >
                  <Trash size={12} />
                </Button>
              </div>
            </li>
          ))}
        </ul>
      )}
    </Dialog>
  );
}
