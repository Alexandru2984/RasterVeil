import type { BlendMode, DocInfo, LayerId, LayerInfo, Locks } from "@rasterveil/wasm-bridge";
import * as ContextMenu from "@radix-ui/react-context-menu";
import {
  ChevronDown,
  ChevronRight,
  CornerLeftDown,
  Eye,
  EyeOff,
  Folder,
  Frame,
  FolderPlus,
  Lock,
  Plus,
  Sparkles,
  SquareDashed,
  Trash,
  Type,
  Shapes,
  SlidersHorizontal,
  Box,
  PaintBucket,
  Contrast,
} from "lucide-react";
import { useRef, useState, type DragEvent, type MouseEvent, type ReactNode } from "react";
import { Preview, run } from "../state/actions";
import { activeLayer, layerById, parentOf, useActiveDoc, useDocs, type DocEntry } from "../state/docs";
import { activeTarget, sameTarget, setActivePath } from "../state/paths";
import { PathThumb } from "./PathsPanel";
import { useUi } from "../state/ui";
import { ACTIONS, isEnabled, runAction, type ActionId } from "../menus/actions";
import { cx, IconButton, NumberInput, Section, Select } from "../ui/controls";
import { BLEND_OPTIONS } from "./OptionsBar";
import { Thumb } from "./Thumb";

/** Display order (top first) with depth, respecting collapsed groups. */
function flatten(info: DocInfo): { layer: LayerInfo; depth: number }[] {
  const out: { layer: LayerInfo; depth: number }[] = [];
  const walk = (ids: LayerId[], depth: number) => {
    for (let i = ids.length - 1; i >= 0; i--) {
      const l = layerById(info, ids[i]);
      if (!l) continue;
      out.push({ layer: l, depth });
      if (l.children && l.expanded) walk(l.children, depth + 1);
    }
  };
  walk(info.root, 0);
  return out;
}

const KIND_ICON = { text: Type, shape: Shapes, adjustment: SlidersHorizontal, "smart-object": Box, fill: PaintBucket, group: Folder } as const;

function useSliderPreview(label: string) {
  const ref = useRef<Preview | null>(null);
  return {
    change: (cmd: Parameters<Preview["update"]>[0]) => {
      if (!ref.current) {
        const p = new Preview(label);
        ref.current = p;
        void p.begin().then((ok) => ok && p.update(cmd));
      } else ref.current.update(cmd);
    },
    commit: () => {
      const p = ref.current;
      ref.current = null;
      void p?.commit();
    },
  };
}

function LayerHeader({ d }: { d: DocEntry }) {
  const l = layerById(d.info, d.info.activeLayer);
  const opacity = useSliderPreview("Opacity");
  const fill = useSliderPreview("Fill Opacity");
  const [dragO, setDragO] = useState<number | null>(null);
  const [dragF, setDragF] = useState<number | null>(null);
  if (!l) return <div className="h-[58px] border-b border-line" />;
  const setLocks = (p: Partial<Locks>) => void run({ cmd: "set-layer-props", id: l.id, props: { locks: { ...l.locks, ...p } } });
  const lockBtn = (key: keyof Locks, label: string, icon: ReactNode) => (
    <IconButton label={label} active={l.locks[key]} onClick={() => setLocks({ [key]: !l.locks[key] })} className="h-6 w-6">
      {icon}
    </IconButton>
  );
  return (
    <div className="grid gap-1.5 border-b border-line px-2 py-1.5">
      <div className="flex items-center gap-2">
        <Select<BlendMode>
          ariaLabel="Layer blend mode"
          className="min-w-0 flex-1"
          value={l.blendMode}
          disabled={l.kind === "group" && l.passThrough && !l.artboard}
          onChange={(blend_mode) => void run({ cmd: "set-layer-props", id: l.id, props: { blend_mode } })}
          options={BLEND_OPTIONS}
        />
        <label className="flex items-center gap-1 text-[11px] text-muted">
          Opacity
          <NumberInput ariaLabel="Layer opacity" className="w-14" value={Math.round((dragO ?? l.opacity) * 100)} min={0} max={100} unit="%" onChange={(v) => void run({ cmd: "set-layer-props", id: l.id, props: { opacity: v / 100 } })} />
        </label>
      </div>
      <input
        type="range"
        aria-label="Layer opacity slider"
        className="w-full accent-accent"
        min={0}
        max={100}
        value={Math.round((dragO ?? l.opacity) * 100)}
        onChange={(e) => {
          const v = Number(e.currentTarget.value) / 100;
          setDragO(v);
          opacity.change({ cmd: "set-layer-props", id: l.id, props: { opacity: v } });
        }}
        onPointerUp={() => {
          setDragO(null);
          opacity.commit();
        }}
        onKeyUp={() => {
          setDragO(null);
          opacity.commit();
        }}
      />
      <div className="flex items-center gap-1">
        <span className="text-[11px] text-muted">Lock</span>
        {lockBtn("transparency", "Lock transparent pixels", <SquareDashed size={13} />)}
        {lockBtn("pixels", "Lock image pixels", <Sparkles size={13} />)}
        {lockBtn("position", "Lock position", <CornerLeftDown size={13} />)}
        {lockBtn("all", "Lock all", <Lock size={13} />)}
        <span className="flex-1" />
        <label className="flex items-center gap-1 text-[11px] text-muted">
          Fill
          <input
            type="range"
            aria-label="Fill opacity"
            className="w-16 accent-accent"
            min={0}
            max={100}
            value={Math.round((dragF ?? l.fillOpacity) * 100)}
            onChange={(e) => {
              const v = Number(e.currentTarget.value) / 100;
              setDragF(v);
              fill.change({ cmd: "set-layer-props", id: l.id, props: { fill_opacity: v } });
            }}
            onPointerUp={() => {
              setDragF(null);
              fill.commit();
            }}
            onKeyUp={() => {
              setDragF(null);
              fill.commit();
            }}
          />
          <span className="w-8 text-right tabular-nums">{Math.round((dragF ?? l.fillOpacity) * 100)}%</span>
        </label>
      </div>
    </div>
  );
}

function LayerRow({ d, layer, depth, rows }: { d: DocEntry; layer: LayerInfo; depth: number; rows: { layer: LayerInfo }[] }) {
  const info = d.info;
  const active = info.activeLayer === layer.id;
  const selected = info.selectedLayers.includes(layer.id) || active;
  const [editing, setEditing] = useState(false);
  const [drop, setDrop] = useState<"above" | "below" | "into" | null>(null);
  const Icon = layer.artboard ? Frame : layer.kind in KIND_ICON ? KIND_ICON[layer.kind as keyof typeof KIND_ICON] : null;

  const select = (e: MouseEvent) => {
    if (e.shiftKey && info.activeLayer !== null) {
      const ids = rows.map((r) => r.layer.id);
      const a = ids.indexOf(info.activeLayer);
      const b = ids.indexOf(layer.id);
      const range = ids.slice(Math.min(a, b), Math.max(a, b) + 1);
      void run({ cmd: "set-selected-layers", ids: range });
      return;
    }
    if (e.ctrlKey || e.metaKey) {
      const cur = new Set(info.selectedLayers.length ? info.selectedLayers : info.activeLayer !== null ? [info.activeLayer] : []);
      if (cur.has(layer.id)) cur.delete(layer.id);
      else cur.add(layer.id);
      void run({ cmd: "set-selected-layers", ids: [...cur] });
      if (!active) void run({ cmd: "set-active-layer", id: layer.id });
      return;
    }
    void run({ cmd: "set-active-layer", id: layer.id }).then(() => run({ cmd: "set-selected-layers", ids: [layer.id] }));
  };

  const onDrop = (e: DragEvent) => {
    e.preventDefault();
    const where = drop;
    setDrop(null);
    const src = Number(e.dataTransfer.getData("application/x-rasterveil-layer"));
    if (!Number.isFinite(src) || src === layer.id || !where) return;
    let parent: LayerId | null;
    let index: number;
    if (where === "into" && layer.kind === "group") {
      parent = layer.id;
      index = layer.children?.filter((c) => c !== src).length ?? 0;
    } else {
      parent = parentOf(info, layer.id);
      const sib = (parent === null ? info.root : (layerById(info, parent)?.children ?? [])).filter((c) => c !== src);
      const i = sib.indexOf(layer.id);
      index = where === "above" ? i + 1 : i;
    }
    void run({ cmd: "move-layer", id: src, parent, index });
  };

  return (
    <ContextMenu.Root>
      <ContextMenu.Trigger asChild>
        <div
          role="treeitem"
          aria-selected={selected}
          aria-level={depth + 1}
          aria-expanded={layer.kind === "group" ? !!layer.expanded : undefined}
          draggable={!layer.background && !editing}
          onDragStart={(e) => {
            e.dataTransfer.setData("application/x-rasterveil-layer", String(layer.id));
            e.dataTransfer.effectAllowed = "move";
          }}
          onDragOver={(e) => {
            if (!e.dataTransfer.types.includes("application/x-rasterveil-layer")) return;
            e.preventDefault();
            const r = e.currentTarget.getBoundingClientRect();
            const y = (e.clientY - r.top) / r.height;
            setDrop(layer.kind === "group" && y > 0.3 && y < 0.7 ? "into" : y < 0.5 ? "above" : "below");
          }}
          onDragLeave={() => setDrop(null)}
          onDrop={onDrop}
          onClick={select}
          className={cx(
            "relative flex h-11 cursor-default select-none items-center gap-1.5 border-b border-line/60 pr-2",
            active ? "bg-accent/25" : selected ? "bg-accent/10" : "hover:bg-hover/60",
            drop === "into" && "outline outline-1 -outline-offset-1 outline-accent",
          )}
          style={{ paddingLeft: 4 + depth * 14 }}
        >
          {drop === "above" && <span className="absolute inset-x-0 top-0 h-0.5 bg-accent" />}
          {drop === "below" && <span className="absolute inset-x-0 bottom-0 h-0.5 bg-accent" />}
          <button
            type="button"
            aria-label={layer.visible ? "Hide layer" : "Show layer"}
            className="flex h-6 w-6 shrink-0 items-center justify-center rounded text-muted hover:text-fg"
            onClick={(e) => {
              e.stopPropagation();
              void run({ cmd: "set-layer-props", id: layer.id, props: { visible: !layer.visible } });
            }}
          >
            {layer.visible ? <Eye size={13} /> : <EyeOff size={13} className="opacity-50" />}
          </button>
          {layer.clipped && <CornerLeftDown size={12} className="shrink-0 text-muted" aria-label="Clipped" />}
          {layer.kind === "group" ? (
            <button
              type="button"
              aria-label={layer.expanded ? "Collapse group" : "Expand group"}
              className="flex h-6 w-4 items-center justify-center text-muted"
              onClick={(e) => {
                e.stopPropagation();
                void run({ cmd: "set-layer-props", id: layer.id, props: { expanded: !layer.expanded } }, { quiet: false });
              }}
            >
              {layer.expanded ? <ChevronDown size={12} /> : <ChevronRight size={12} />}
            </button>
          ) : null}
          {layer.kind === "group" || layer.kind === "adjustment" ? (
            <span className="flex h-9 w-9 shrink-0 items-center justify-center rounded-[2px] border border-line bg-panel-2 text-muted">{Icon ? <Icon size={16} /> : null}</span>
          ) : (
            <Thumb
              doc={d.id}
              layer={layer.id}
              revision={layer.revision}
              mask={false}
              selected={active && d.target === "pixels" && !!layer.mask}
              title="Edit layer pixels"
              onClick={() => active && useDocs.getState().patch(d.id, { target: "pixels" })}
            />
          )}
          {layer.mask && (
            <Thumb
              doc={d.id}
              layer={layer.id}
              revision={layer.revision}
              mask
              selected={active && d.target === "mask"}
              className={cx(!layer.mask.enabled && "opacity-40")}
              title="Edit layer mask (Shift-click toggles it)"
              onClick={(e) => {
                e.stopPropagation();
                if (e.shiftKey) void run({ cmd: "set-mask-props", id: layer.id, props: { enabled: !layer.mask?.enabled } });
                else {
                  if (!active) void run({ cmd: "set-active-layer", id: layer.id });
                  useDocs.getState().patch(d.id, { target: "mask" });
                }
              }}
            />
          )}
          {layer.vectorMask && (
            <PathThumb
              d={d}
              t={{ "vector-mask": layer.id }}
              size={36}
              mask={layer.vectorMask}
              className={cx(sameTarget(d.activePath, { "vector-mask": layer.id }) && "outline outline-1 outline-offset-1 outline-fg", !layer.vectorMask.enabled && "opacity-40")}
              title="Vector mask: click to edit its path (Shift-click toggles it)"
              onClick={(e) => {
                e.stopPropagation();
                if (e.shiftKey) void run({ cmd: "set-vector-mask", id: layer.id, enabled: !layer.vectorMask?.enabled });
                else {
                  if (!active) void run({ cmd: "set-active-layer", id: layer.id });
                  setActivePath(d.id, { "vector-mask": layer.id });
                }
              }}
            />
          )}
          <div className="min-w-0 flex-1">
            {editing ? (
              <input
                autoFocus
                aria-label="Layer name"
                defaultValue={layer.name}
                className="w-full rounded border border-accent bg-input px-1 text-xs text-fg outline-none"
                onKeyDown={(e) => {
                  e.stopPropagation();
                  if (e.key === "Enter") e.currentTarget.blur();
                  if (e.key === "Escape") setEditing(false);
                }}
                onBlur={(e) => {
                  const name = e.currentTarget.value.trim();
                  setEditing(false);
                  if (name && name !== layer.name) void run({ cmd: "set-layer-props", id: layer.id, props: { name } });
                }}
                onClick={(e) => e.stopPropagation()}
              />
            ) : (
              <div className={cx("truncate text-xs", layer.visible ? "text-fg" : "text-muted")} onDoubleClick={() => setEditing(true)} title={layer.name}>
                {Icon && layer.kind !== "group" && layer.kind !== "adjustment" && <Icon size={11} className="mr-1 inline text-muted" />}
                {layer.background ? <i>{layer.name}</i> : layer.name}
              </div>
            )}
            <div className="flex gap-1.5 text-[10px] text-muted">
              {layer.blendMode !== "normal" && <span>{layer.blendMode}</span>}
              {layer.opacity < 1 && <span>{Math.round(layer.opacity * 100)}%</span>}
            </div>
          </div>
          {layer.effects.length > 0 && (
            <button
              type="button"
              className={cx("text-[10px] font-semibold italic", layer.effectsEnabled ? "text-fg" : "text-muted line-through")}
              title="Layer style"
              onClick={(e) => {
                e.stopPropagation();
                useUi.getState().openDialog({ kind: "layer-style", layer: layer.id });
              }}
            >
              fx
            </button>
          )}
          {(layer.locks.all || layer.locks.pixels || layer.locks.position || layer.locks.transparency || layer.background) && <Lock size={11} className="shrink-0 text-muted" aria-label="Locked" />}
        </div>
      </ContextMenu.Trigger>
      <ContextMenu.Portal>
        <ContextMenu.Content className="z-50 min-w-[12rem] rounded-md border border-line bg-panel p-1 shadow-xl" onPointerDown={() => active || void run({ cmd: "set-active-layer", id: layer.id })}>
          {(["layer.properties", "layer.style", "layer.duplicate", "layer.delete", "-", "layer.group", "layer.ungroup", "-", "layer.mask-reveal", "layer.mask-delete", "layer.mask-apply", "layer.clip", "-", "layer.smart-convert", "layer.rasterize", "-", "layer.merge-down", "layer.merge-visible", "layer.flatten"] as (ActionId | "-")[]).map((id, i) =>
            id === "-" ? (
              <ContextMenu.Separator key={i} className="my-1 h-px bg-line" />
            ) : (
              <ContextMenu.Item key={id} disabled={!isEnabled(id)} onSelect={() => runAction(id)} className="flex h-6 cursor-default items-center rounded-sm px-2 text-xs text-fg outline-none data-[disabled]:text-muted/60 data-[highlighted]:bg-accent data-[highlighted]:text-white">
                {ACTIONS[id].label}
              </ContextMenu.Item>
            ),
          )}
        </ContextMenu.Content>
      </ContextMenu.Portal>
    </ContextMenu.Root>
  );
}

export function LayersPanel() {
  const d = useActiveDoc();
  const rows = d ? flatten(d.info) : [];
  return (
    <Section
      title="Layers"
      actions={
        d && (
          <span className="flex">
            <IconButton label="Layer style" onClick={() => runAction("layer.style")} disabled={!isEnabled("layer.style")} className="h-6 w-6">
              <span className="text-[11px] font-semibold italic">fx</span>
            </IconButton>
            <IconButton
              label={activeLayer(d.info)?.mask ? "Add vector mask" : "Add layer mask"}
              onClick={() => (activeLayer(d.info)?.mask ? runAction(activeTarget(d) ? "layer.vmask-path" : "layer.vmask-reveal") : runAction(d.info.selection.active ? "layer.mask-reveal-sel" : "layer.mask-reveal"))}
              disabled={activeLayer(d.info)?.mask ? !isEnabled("layer.vmask-reveal") : !isEnabled("layer.mask-reveal")}
              className="h-6 w-6"
            >
              <Contrast size={13} />
            </IconButton>
            <IconButton label="New group" onClick={() => runAction("layer.new-group")} className="h-6 w-6">
              <FolderPlus size={13} />
            </IconButton>
            <IconButton label="New layer" shortcut="Ctrl+Shift+N" onClick={() => runAction("layer.new")} className="h-6 w-6">
              <Plus size={14} />
            </IconButton>
            <IconButton label="Delete layer" onClick={() => runAction("layer.delete")} disabled={!isEnabled("layer.delete")} className="h-6 w-6">
              <Trash size={13} />
            </IconButton>
          </span>
        )
      }
    >
      {d ? (
        <>
          <LayerHeader d={d} />
          <div role="tree" aria-label="Layers" aria-multiselectable className="max-h-[45vh] min-h-24 overflow-y-auto">
            {rows.map((r) => (
              <LayerRow key={r.layer.id} d={d} layer={r.layer} depth={r.depth} rows={rows} />
            ))}
          </div>
          {d.target === "mask" && <div className="border-t border-line px-2 py-1 text-[11px] text-warning">Painting edits the layer mask (black hides, white reveals).</div>}
        </>
      ) : (
        <p className="p-3 text-xs text-muted">No document open.</p>
      )}
    </Section>
  );
}
