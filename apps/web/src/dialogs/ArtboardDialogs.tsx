import type { IRect, Rgba } from "@rasterveil/wasm-bridge";
import { Download } from "lucide-react";
import { useState } from "react";
import { zip } from "../automation/zip";
import { engine } from "../engine/client";
import { download, runOn } from "../state/actions";
import { activeDoc, useDocs, type DocEntry } from "../state/docs";
import { notifyError, notifyWarnings, useUi } from "../state/ui";
import { toHex, fromHex } from "../lib/color";
import { artboardLayers, DEFAULT_ARTBOARD_BACKGROUND, nextArtboardRect } from "../tools/artboard";
import { Button, Dialog, Field, NumberInput, Select } from "../ui/controls";

export type BackgroundChoice = "white" | "black" | "transparent" | "other";

export function backgroundChoice(c: Rgba | null): BackgroundChoice {
  if (!c) return "transparent";
  if (c.r === 1 && c.g === 1 && c.b === 1) return "white";
  if (c.r === 0 && c.g === 0 && c.b === 0) return "black";
  return "other";
}

export function backgroundColor(choice: BackgroundChoice, other: Rgba): Rgba | null {
  switch (choice) {
    case "white":
      return { r: 1, g: 1, b: 1, a: 1 };
    case "black":
      return { r: 0, g: 0, b: 0, a: 1 };
    case "transparent":
      return null;
    case "other":
      return { ...other, a: 1 };
  }
}

/** Background menu with a color well for “Other”. */
export function ArtboardBackground({ value, onChange }: { value: Rgba | null; onChange: (v: Rgba | null) => void }) {
  const choice = backgroundChoice(value);
  const [other, setOther] = useState<Rgba>(value && choice === "other" ? value : { r: 0.5, g: 0.5, b: 0.5, a: 1 });
  return (
    <span className="flex items-center gap-1.5">
      <Select
        ariaLabel="Artboard background"
        value={choice}
        onChange={(c) => onChange(backgroundColor(c, other))}
        options={[
          ["white", "White"],
          ["black", "Black"],
          ["transparent", "Transparent"],
          ["other", "Other"],
        ]}
      />
      {choice === "other" && (
        <input
          type="color"
          aria-label="Artboard background color"
          value={`#${toHex(other)}`}
          onChange={(e) => {
            const c = fromHex(e.currentTarget.value);
            if (!c) return;
            setOther(c);
            onChange({ ...c, a: 1 });
          }}
          className="h-6 w-8 cursor-pointer rounded border border-line bg-transparent"
        />
      )}
    </span>
  );
}

const PRESETS: { label: string; w: number; h: number }[] = [
  { label: "1920 × 1080 (HD)", w: 1920, h: 1080 },
  { label: "1280 × 720", w: 1280, h: 720 },
  { label: "1080 × 1080 (square)", w: 1080, h: 1080 },
  { label: "1080 × 1350 (portrait)", w: 1080, h: 1350 },
  { label: "1080 × 1920 (story)", w: 1080, h: 1920 },
  { label: "2480 × 3508 (A4, 300 ppi)", w: 2480, h: 3508 },
];

/** Bounds of the selected top-level layers, or null. */
function selectedBounds(d: DocEntry): { ids: number[]; rect: IRect | null } {
  const root = new Set(d.info.root);
  const sel = d.info.selectedLayers.length ? d.info.selectedLayers : d.info.activeLayer !== null ? [d.info.activeLayer] : [];
  const layers = d.info.layers.filter((l) => sel.includes(l.id) && root.has(l.id) && !l.background && l.artboard === null);
  const rects = layers.map((l) => l.bounds).filter((b): b is IRect => !!b && b.w > 0 && b.h > 0);
  if (!rects.length) return { ids: layers.map((l) => l.id), rect: null };
  const x0 = Math.max(0, Math.min(...rects.map((r) => r.x)));
  const y0 = Math.max(0, Math.min(...rects.map((r) => r.y)));
  const x1 = Math.max(...rects.map((r) => r.x + r.w));
  const y1 = Math.max(...rects.map((r) => r.y + r.h));
  return { ids: layers.map((l) => l.id), rect: x1 > x0 && y1 > y0 ? { x: x0, y: y0, w: x1 - x0, h: y1 - y0 } : null };
}

/** Layer ▸ New ▸ Artboard, and Artboard from Layers. */
export function NewArtboardDialog({ fromLayers = false }: { fromLayers?: boolean }) {
  const d = activeDoc();
  const close = useUi((s) => s.closeDialog);
  const [init] = useState(() => {
    if (!d) return null;
    const picked = fromLayers ? selectedBounds(d) : { ids: [], rect: null };
    const rect = picked.rect ?? (artboardLayers(d.info).length ? nextArtboardRect(d.info, d.info.width, d.info.height) : { x: 0, y: 0, w: d.info.width, h: d.info.height });
    const used = new Set(d.info.layers.map((l) => l.name));
    let n = 1;
    while (used.has(`Artboard ${n}`)) n++;
    return { ids: picked.ids, rect, name: `Artboard ${n}` };
  });
  const [name, setName] = useState(init?.name ?? "");
  const [rect, setRect] = useState<IRect>(init?.rect ?? { x: 0, y: 0, w: 1, h: 1 });
  const [background, setBackground] = useState<Rgba | null>(DEFAULT_ARTBOARD_BACKGROUND);
  if (!d || !init) return null;
  const ok = () => {
    close();
    void runOn(d.id, { cmd: "new-artboard", name: name.trim() || null, artboard: { rect, background }, ids: init.ids });
  };
  const preset = PRESETS.find((p) => p.w === rect.w && p.h === rect.h);
  return (
    <Dialog
      open
      onClose={close}
      title={fromLayers ? "Artboard from Layers" : "New Artboard"}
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
            autoFocus
            aria-label="Name"
            value={name}
            maxLength={255}
            onChange={(e) => setName(e.currentTarget.value)}
            onKeyDown={(e) => {
              e.stopPropagation();
              if (e.key === "Enter") ok();
            }}
            className="h-6 w-56 rounded border border-line bg-input px-1.5 text-xs text-fg outline-none focus:border-accent"
          />
        </Field>
        {!fromLayers && (
          <Field label="Size">
            <Select
              ariaLabel="Size preset"
              value={preset ? preset.label : "custom"}
              onChange={(v) => {
                const p = PRESETS.find((x) => x.label === v);
                if (p) setRect(artboardLayers(d.info).length ? nextArtboardRect(d.info, p.w, p.h) : { ...rect, w: p.w, h: p.h });
              }}
              options={[["custom", "Custom"] as const, ...PRESETS.map((p) => [p.label, p.label] as const)]}
            />
          </Field>
        )}
        <RectFields rect={rect} onChange={setRect} />
        <Field label="Background">
          <ArtboardBackground value={background} onChange={setBackground} />
        </Field>
        <p className="max-w-72 text-[11px] text-muted">
          {fromLayers ? `${init.ids.length} selected top-level layer${init.ids.length === 1 ? "" : "s"} move onto the artboard. ` : ""}
          The canvas grows to the right and down when the artboard extends past it.
        </p>
      </div>
    </Dialog>
  );
}

export function RectFields({ rect, onChange }: { rect: IRect; onChange: (r: IRect) => void }) {
  const num = (label: string, key: keyof IRect, min: number) => (
    <Field label={label}>
      <NumberInput ariaLabel={`Artboard ${label}`} value={rect[key]} min={min} max={100000} unit="px" onChange={(v) => onChange({ ...rect, [key]: Math.round(v) })} className="w-20" />
    </Field>
  );
  return (
    <div className="grid grid-cols-2 gap-2">
      {num("Width", "w", 1)}
      {num("Height", "h", 1)}
      {num("X", "x", -100000)}
      {num("Y", "y", -100000)}
    </div>
  );
}

const FORMATS = [
  { value: "png", label: "PNG", ext: "png", alpha: true, quality: false },
  { value: "jpeg", label: "JPEG", ext: "jpg", alpha: false, quality: true },
  { value: "webp", label: "WebP (lossless)", ext: "webp", alpha: true, quality: false },
  { value: "tiff", label: "TIFF", ext: "tif", alpha: true, quality: false },
] as const;
type FormatId = (typeof FORMATS)[number]["value"];

function safeName(s: string): string {
  const clean = Array.from(s, (ch) => (ch.charCodeAt(0) < 32 || '\\/:*?"<>|'.includes(ch) ? "_" : ch)).join("");
  return clean.trim() || "artboard";
}

/** File ▸ Export ▸ Artboards to Files: one image per artboard (a ZIP when there are several). */
export function ExportArtboardsDialog() {
  const d = activeDoc();
  const close = useUi((s) => s.closeDialog);
  const [format, setFormat] = useState<FormatId>("png");
  const [quality, setQuality] = useState(90);
  const [prefix, setPrefix] = useState("");
  const [busy, setBusy] = useState(false);
  if (!d) return null;
  const boards = artboardLayers(d.info);
  const f = FORMATS.find((x) => x.value === format) ?? FORMATS[0];
  const go = async () => {
    setBusy(true);
    useDocs.getState().patch(d.id, { busy: "Exporting artboards…" });
    try {
      const canvas = { x: 0, y: 0, w: d.info.width, h: d.info.height };
      const files: { name: string; data: Uint8Array }[] = [];
      const used = new Set<string>();
      for (const b of boards) {
        const r = b.artboard.rect;
        const x0 = Math.max(r.x, canvas.x);
        const y0 = Math.max(r.y, canvas.y);
        const x1 = Math.min(r.x + r.w, canvas.w);
        const y1 = Math.min(r.y + r.h, canvas.h);
        if (x1 <= x0 || y1 <= y0) {
          notifyWarnings([`“${b.name}” is outside the canvas and was not exported.`]);
          continue;
        }
        const out = await engine().call("export", {
          doc: d.id,
          options: {
            format: f.value,
            quality,
            depth: "u8",
            background: { r: 1, g: 1, b: 1, a: 1 },
            flatten_alpha: !f.alpha,
            compression: 6,
            embed_icc: true,
            region: { x: x0, y: y0, w: x1 - x0, h: y1 - y0 },
            layers: [b.id],
            scale: 1,
          },
        });
        notifyWarnings(out.warnings);
        let name = `${safeName(prefix + b.name)}.${f.ext}`;
        for (let i = 2; used.has(name); i++) name = `${safeName(prefix + b.name)} ${i}.${f.ext}`;
        used.add(name);
        files.push({ name, data: out.bytes });
      }
      if (files.length === 1) download(files[0]!.data as BlobPart, files[0]!.name, `image/${f.value}`);
      else if (files.length > 1) download(zip(files), `${safeName(prefix || d.info.name.replace(/\.[^.]+$/, ""))}-artboards.zip`, "application/zip");
      close();
    } catch (e) {
      notifyError(e, "Export failed");
    } finally {
      useDocs.getState().patch(d.id, { busy: null });
      setBusy(false);
    }
  };
  return (
    <Dialog
      open
      onClose={close}
      title="Export Artboards to Files"
      footer={
        <>
          <Button onClick={close}>Cancel</Button>
          <Button variant="primary" disabled={busy || boards.length === 0} onClick={() => void go()}>
            <Download size={13} /> {busy ? "Exporting…" : "Export"}
          </Button>
        </>
      }
    >
      <div className="grid gap-3">
        <Field label="Format">
          <Select ariaLabel="Format" value={format} onChange={setFormat} options={FORMATS.map((x) => [x.value, x.label] as const)} />
        </Field>
        {f.quality && (
          <Field label="Quality">
            <NumberInput ariaLabel="Quality" value={quality} min={1} max={100} onChange={setQuality} className="w-16" />
          </Field>
        )}
        <Field label="File name prefix">
          <input
            aria-label="File name prefix"
            value={prefix}
            onChange={(e) => setPrefix(e.currentTarget.value)}
            onKeyDown={(e) => e.stopPropagation()}
            className="w-40 rounded border border-line bg-input px-2 py-0.5 text-xs text-fg outline-none focus:border-accent"
          />
        </Field>
        <p className="max-w-72 text-[11px] text-muted">
          {boards.length === 0
            ? "This document has no artboards."
            : `${boards.length} artboard${boards.length === 1 ? "" : "s"}, each cropped to its rectangle with its background${boards.length > 1 ? ", in one ZIP archive" : ""}. Layers outside artboards are left out.`}
        </p>
      </div>
    </Dialog>
  );
}
