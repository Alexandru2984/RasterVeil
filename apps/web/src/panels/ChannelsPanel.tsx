import type { ChannelInfo, CombineMode, CompositeChannel, ImageMode } from "@rasterveil/wasm-bridge";
import { ArrowDown, ArrowUp, CircleDotDashed, Copy, Eye, EyeOff, Plus, Save, SlidersHorizontal, Trash } from "lucide-react";
import { useEffect, useRef, useState, type MouseEvent } from "react";
import { engine } from "../engine/client";
import { compositeChannelLabel } from "../lib/format";
import { run } from "../state/actions";
import { useActiveDoc, useDocs, type DocEntry } from "../state/docs";
import { useUi } from "../state/ui";
import { cx, IconButton, Section } from "../ui/controls";

const THUMB = 32;

/** Grayscale thumbnail of an alpha channel (or of the selection). */
function ChannelThumb({ doc, channel, revision, width, height }: { doc: number; channel: number | null; revision: number; width: number; height: number }) {
  const ref = useRef<HTMLCanvasElement>(null);
  useEffect(() => {
    let cancelled = false;
    const t = setTimeout(() => {
      const k = Math.min(1, (THUMB * Math.min(2, window.devicePixelRatio || 1)) / Math.max(width, height));
      const w = Math.max(1, Math.round(width * k));
      const h = Math.max(1, Math.round(height * k));
      engine()
        .call("mask-image", { doc, channel, rect: { x: 0, y: 0, w: width, h: height }, width: w, height: h })
        .then((cov) => {
          const c = ref.current;
          if (cancelled || !c) return;
          const rgba = new Uint8ClampedArray(w * h * 4);
          cov.forEach((v, i) => {
            rgba[i * 4] = v;
            rgba[i * 4 + 1] = v;
            rgba[i * 4 + 2] = v;
            rgba[i * 4 + 3] = 255;
          });
          c.width = w;
          c.height = h;
          c.getContext("2d")?.putImageData(new ImageData(rgba, w, h), 0, 0);
        })
        .catch(() => undefined);
    }, 120);
    return () => {
      cancelled = true;
      clearTimeout(t);
    };
  }, [doc, channel, revision, width, height]);
  return (
    <span className="flex shrink-0 items-center justify-center overflow-hidden rounded-[2px] border border-line bg-black" style={{ width: THUMB, height: THUMB }}>
      <canvas ref={ref} className="max-h-full max-w-full" />
    </span>
  );
}

/** Photoshop's modifiers for loading a channel: Shift adds, Alt subtracts, both intersect. */
function modeFor(e: MouseEvent): CombineMode {
  if (e.shiftKey && e.altKey) return "intersect";
  if (e.shiftKey) return "add";
  if (e.altKey) return "subtract";
  return "replace";
}

function patch(d: DocEntry, p: Partial<DocEntry>): void {
  useDocs.getState().patch(d.id, p);
}

/** Edits a channel and shows it alone, in grayscale (as Photoshop does). */
function editChannel(d: DocEntry, id: number): void {
  patch(d, { target: { channel: id }, channelView: { composite: false, shown: [id] } });
}

function AlphaRow({ d, c }: { d: DocEntry; c: ChannelInfo }) {
  const [renaming, setRenaming] = useState(false);
  const active = typeof d.target === "object" && d.target.channel === c.id;
  const shown = d.channelView.shown.includes(c.id);
  const toggle = () => {
    const v = d.channelView;
    const next = shown ? v.shown.filter((x) => x !== c.id) : [...v.shown, c.id];
    // Something must stay visible: hiding the last channel shows the image.
    patch(d, { channelView: { composite: v.composite || next.length === 0, shown: next } });
  };
  return (
    <li
      aria-current={active ? "true" : undefined}
      className={cx("flex h-10 cursor-default items-center gap-2 px-2 text-xs", active ? "bg-accent/25" : "hover:bg-hover")}
      onClick={(e) => {
        if (e.ctrlKey || e.metaKey) void run({ cmd: "load-channel", channel: c.id, mode: modeFor(e) });
        else editChannel(d, c.id);
      }}
      onDoubleClick={() => setRenaming(true)}
    >
      <button
        type="button"
        aria-label={shown ? `Hide ${c.name}` : `Show ${c.name}`}
        aria-pressed={shown}
        className="text-muted hover:text-fg"
        onClick={(e) => {
          e.stopPropagation();
          toggle();
        }}
      >
        {shown ? <Eye size={13} /> : <EyeOff size={13} className="opacity-40" />}
      </button>
      <ChannelThumb doc={d.id} channel={c.id} revision={d.info.channelsRevision} width={d.info.width} height={d.info.height} />
      {renaming ? (
        <input
          autoFocus
          aria-label="Channel name"
          defaultValue={c.name}
          className="w-full rounded border border-accent bg-input px-1 text-xs text-fg outline-none"
          onClick={(e) => e.stopPropagation()}
          onKeyDown={(e) => {
            e.stopPropagation();
            if (e.key === "Enter") e.currentTarget.blur();
            if (e.key === "Escape") setRenaming(false);
          }}
          onBlur={(e) => {
            const name = e.currentTarget.value.trim();
            setRenaming(false);
            if (name && name !== c.name) void run({ cmd: "set-channel-props", channel: c.id, props: { name } });
          }}
        />
      ) : (
        <span className="min-w-0 flex-1 truncate" title={`${c.name}: double-click to rename, Ctrl-click to load as a selection`}>
          {c.name}
        </span>
      )}
      <span className="h-3 w-3 shrink-0 rounded-sm border border-line" style={{ background: `rgb(${c.color.join(",")})`, opacity: 0.4 + 0.6 * c.opacity }} title="Overlay color" />
    </li>
  );
}

interface ComponentChannel {
  channel: CompositeChannel;
  label: string;
  swatch: string;
}

function componentChannels(mode: ImageMode): ComponentChannel[] {
  switch (mode.type) {
    case "rgb":
      return [
        { channel: "red", label: "Red", swatch: "linear-gradient(135deg, #d44 0%, #311 100%)" },
        { channel: "green", label: "Green", swatch: "linear-gradient(135deg, #4b4 0%, #131 100%)" },
        { channel: "blue", label: "Blue", swatch: "linear-gradient(135deg, #47d 0%, #113 100%)" },
      ];
    case "lab":
      return [
        { channel: "lightness", label: "Lightness", swatch: "linear-gradient(135deg, #fff 0%, #111 100%)" },
        { channel: "lab-a", label: "a", swatch: "linear-gradient(135deg, #3a6 0%, #d46 100%)" },
        { channel: "lab-b", label: "b", swatch: "linear-gradient(135deg, #47d 0%, #dc3 100%)" },
      ];
    case "cmyk":
      return [
        { channel: "cyan", label: "Cyan", swatch: "linear-gradient(135deg, #1bc 0%, #134 100%)" },
        { channel: "magenta", label: "Magenta", swatch: "linear-gradient(135deg, #c3a 0%, #313 100%)" },
        { channel: "yellow", label: "Yellow", swatch: "linear-gradient(135deg, #ec3 0%, #431 100%)" },
        { channel: "black", label: "Black", swatch: "linear-gradient(135deg, #888 0%, #111 100%)" },
      ];
    default:
      return [];
  }
}

function compositeSwatch(mode: ImageMode): string {
  switch (mode.type) {
    case "rgb":
      return "linear-gradient(135deg, #c33 0%, #3a3 50%, #36c 100%)";
    case "lab":
      return "linear-gradient(135deg, #fff 0%, #4b7 45%, #d46 75%, #47d 100%)";
    case "cmyk":
      return "linear-gradient(135deg, #1bc 0%, #c3a 35%, #ec3 70%, #222 100%)";
    default:
      return "linear-gradient(135deg, #eee 0%, #222 100%)";
  }
}

export function ChannelsPanel() {
  const d = useActiveDoc();
  const open = useUi((s) => s.openDialog);
  if (!d) {
    return (
      <Section title="Channels">
        <p className="p-3 text-xs text-muted">No document open.</p>
      </Section>
    );
  }
  const idle = d.info.session === "none";
  const activeChannel = typeof d.target === "object" ? d.target.channel : null;
  const index = activeChannel === null ? -1 : d.info.channels.findIndex((c) => c.id === activeChannel);
  const quickMask = d.target === "selection";
  const composite = d.channelView.composite;
  const canHideComposite = d.channelView.shown.length > 0;
  const components = componentChannels(d.info.mode);
  const compositeLoadChannel: CompositeChannel = d.info.mode.type === "lab" ? "lightness" : "rgb";
  return (
    <Section title="Channels">
      <ul aria-label="Channels" className="py-0.5">
        <li
          aria-current={d.target === "pixels" || d.target === "mask" ? "true" : undefined}
          className={cx("flex h-10 cursor-default items-center gap-2 px-2 text-xs", d.target === "pixels" || d.target === "mask" ? "bg-accent/25" : "hover:bg-hover")}
          onClick={(e) => {
            if (e.ctrlKey || e.metaKey) void run({ cmd: "load-composite-channel", channel: compositeLoadChannel, mode: modeFor(e) });
            else patch(d, { target: "pixels", channelView: { composite: true, shown: [] } });
          }}
        >
          <button
            type="button"
            aria-label={composite ? "Hide the image" : "Show the image"}
            aria-pressed={composite}
            disabled={composite && !canHideComposite}
            className="text-muted hover:text-fg disabled:opacity-40"
            onClick={(e) => {
              e.stopPropagation();
              patch(d, { channelView: { ...d.channelView, composite: !composite } });
            }}
          >
            {composite ? <Eye size={13} /> : <EyeOff size={13} className="opacity-40" />}
          </button>
          <span aria-hidden className="shrink-0 rounded-[2px] border border-line" style={{ width: THUMB, height: THUMB, background: compositeSwatch(d.info.mode) }} />
          <span className="flex-1 truncate" title="The image (Ctrl-click loads its luminosity as a selection)">
            {compositeChannelLabel(d.info.mode)}
          </span>
        </li>
        {components.map((comp) => (
          <li
            key={comp.channel}
            className="flex h-8 cursor-default items-center gap-2 pl-6 pr-2 text-xs text-muted hover:bg-hover hover:text-fg"
            onClick={(e) => {
              if (e.ctrlKey || e.metaKey) void run({ cmd: "load-composite-channel", channel: comp.channel, mode: modeFor(e) });
              else patch(d, { target: "pixels", channelView: { composite: true, shown: [] } });
            }}
          >
            <span aria-hidden className="h-4 w-4 shrink-0 rounded-[2px] border border-line" style={{ background: comp.swatch }} />
            <span className="flex-1 truncate" title={`${comp.label}: Ctrl-click to load as a selection`}>
              {comp.label}
            </span>
          </li>
        ))}
        {quickMask && (
          <li aria-current="true" className="flex h-10 items-center gap-2 bg-accent/25 px-2 text-xs">
            <Eye size={13} className="text-muted" />
            <ChannelThumb doc={d.id} channel={null} revision={d.info.selection.revision} width={d.info.width} height={d.info.height} />
            <span className="flex-1 truncate italic">Quick Mask</span>
          </li>
        )}
        {d.info.channels.map((c) => (
          <AlphaRow key={c.id} d={d} c={c} />
        ))}
      </ul>
      {d.info.channels.length === 0 && !quickMask && <p className="px-3 pb-2 text-[11px] text-muted">Save a selection to keep it as an alpha channel.</p>}
      <div className="flex items-center justify-end gap-0.5 border-t border-line px-1 py-0.5">
        <IconButton label="Load channel as selection" side="top" disabled={!idle || activeChannel === null} onClick={() => activeChannel !== null && void run({ cmd: "load-channel", channel: activeChannel })}>
          <CircleDotDashed size={14} />
        </IconButton>
        <IconButton label="Save selection as channel" side="top" disabled={!idle || !d.info.selection.active} onClick={() => void run({ cmd: "save-selection" })}>
          <Save size={14} />
        </IconButton>
        <IconButton label="Channel options" side="top" disabled={!idle || activeChannel === null} onClick={() => activeChannel !== null && open({ kind: "channel-options", channel: activeChannel })}>
          <SlidersHorizontal size={14} />
        </IconButton>
        <IconButton label="Move channel up" side="top" disabled={!idle || index <= 0} onClick={() => activeChannel !== null && void run({ cmd: "move-channel", channel: activeChannel, index: index - 1 })}>
          <ArrowUp size={14} />
        </IconButton>
        <IconButton label="Move channel down" side="top" disabled={!idle || index < 0 || index >= d.info.channels.length - 1} onClick={() => activeChannel !== null && void run({ cmd: "move-channel", channel: activeChannel, index: index + 1 })}>
          <ArrowDown size={14} />
        </IconButton>
        <IconButton label="Duplicate channel" side="top" disabled={!idle || activeChannel === null} onClick={() => activeChannel !== null && void run({ cmd: "duplicate-channel", channel: activeChannel })}>
          <Copy size={14} />
        </IconButton>
        <IconButton
          label="New channel"
          side="top"
          disabled={!idle}
          onClick={() =>
            void run({ cmd: "new-channel" }).then((r) => {
              if (r && typeof r.value === "number") editChannel(useDocs.getState().docs[d.id] ?? d, r.value);
            })
          }
        >
          <Plus size={14} />
        </IconButton>
        <IconButton label="Delete channel" side="top" disabled={!idle || activeChannel === null} onClick={() => activeChannel !== null && void run({ cmd: "delete-channel", channel: activeChannel })}>
          <Trash size={14} />
        </IconButton>
      </div>
    </Section>
  );
}
