import * as DropdownMenu from "@radix-ui/react-dropdown-menu";
import type { CombineMode, VectorPath } from "@rasterveil/wasm-bridge";
import { ArrowDown, ArrowUp, Brush, CircleDotDashed, Copy, Ellipsis, PaintBucket, Plus, Spline, SquareDashed, Trash } from "lucide-react";
import { useEffect, useState, type MouseEvent } from "react";
import { svgPath } from "../lib/pathModel";
import { addVectorMaskFromPath, canAddVectorMask, deleteActivePath, duplicateActivePath, fillPath, loadPathSelection, makeWorkPath, newPath, strokePath } from "../menus/pathActions";
import { runOn } from "../state/actions";
import { layerById, useActiveDoc, type DocEntry, type PathTarget } from "../state/docs";
import { activeTarget, cachedPath, loadPath, sameTarget, setActivePath, targetLabel, targetRevision } from "../state/paths";
import { useUi } from "../state/ui";
import { cx, IconButton, Section } from "../ui/controls";

const THUMB = 32;

function modeFor(e: MouseEvent): CombineMode {
  if (e.shiftKey && e.altKey) return "intersect";
  if (e.shiftKey) return "add";
  if (e.altKey) return "subtract";
  return "replace";
}

/** Outline of a path over the document's area; as a vector mask, white
 *  shows where the layer is visible. */
export function PathThumb({
  d,
  t,
  size = THUMB,
  mask,
  className,
  title,
  onClick,
}: {
  d: DocEntry;
  t: PathTarget;
  size?: number;
  mask?: { invert: boolean };
  className?: string;
  title?: string;
  onClick?: (e: MouseEvent) => void;
}) {
  const rev = targetRevision(d, t);
  const [path, setPath] = useState<VectorPath | null>(() => cachedPath(d, t));
  useEffect(() => {
    let cancelled = false;
    void loadPath(d, t).then((p) => !cancelled && setPath(p));
    return () => {
      cancelled = true;
    };
    // `rev` stands for the target's content.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [d.id, rev, JSON.stringify(t)]);
  const { width: w, height: h } = d.info;
  const k = size / Math.max(w, h);
  const inside = mask ? (mask.invert ? "#808080" : "#ffffff") : "#808080";
  const outside = mask ? (mask.invert ? "#ffffff" : "#808080") : "#ffffff";
  return (
    <span title={title} onClick={onClick} className={cx("flex shrink-0 items-center justify-center rounded-[2px] border border-line bg-[#d9d9d9]", className)} style={{ width: size, height: size }}>
      <svg aria-hidden width={Math.max(1, w * k)} height={Math.max(1, h * k)} viewBox={`0 0 ${w} ${h}`} style={{ background: outside }}>
        {path && <path d={svgPath(path.commands)} fill={inside} fillRule="evenodd" stroke="#202020" strokeWidth={1 / k} />}
      </svg>
    </span>
  );
}

function Row({ d, t, name, work, temporary }: { d: DocEntry; t: PathTarget; name: string; work?: boolean; temporary?: boolean }) {
  const open = useUi((s) => s.openDialog);
  const [renaming, setRenaming] = useState(false);
  const active = sameTarget(activeTarget(d), t);
  const saved = "doc" in t && !work;
  return (
    <li
      aria-current={active ? "true" : undefined}
      className={cx("flex h-10 cursor-default items-center gap-2 px-2 text-xs", active ? "bg-accent/25" : "hover:bg-hover")}
      onClick={(e) => {
        e.stopPropagation();
        setActivePath(d.id, t);
        if (e.ctrlKey || e.metaKey) {
          const now = { ...d, activePath: t };
          void loadPathSelection(now, modeFor(e));
        }
      }}
      onDoubleClick={(e) => {
        e.stopPropagation();
        if ("doc" in t && work) open({ kind: "save-path", path: t.doc });
        else if (saved) setRenaming(true);
      }}
    >
      <PathThumb d={d} t={t} />
      {renaming && "doc" in t ? (
        <input
          autoFocus
          aria-label="Path name"
          defaultValue={name}
          className="w-full rounded border border-accent bg-input px-1 text-xs text-fg outline-none"
          onClick={(e) => e.stopPropagation()}
          onKeyDown={(e) => {
            e.stopPropagation();
            if (e.key === "Enter") e.currentTarget.blur();
            if (e.key === "Escape") setRenaming(false);
          }}
          onBlur={(e) => {
            const v = e.currentTarget.value.trim();
            setRenaming(false);
            if (v && v !== name) void runOn(d.id, { cmd: "rename-path", path: t.doc, name: v });
          }}
        />
      ) : (
        <span
          className={cx("min-w-0 flex-1 truncate", (work || temporary) && "italic")}
          title={work ? "The work path: double-click to save it" : saved ? "Double-click to rename, Ctrl-click to load as a selection" : "Ctrl-click to load as a selection"}
        >
          {name}
        </span>
      )}
    </li>
  );
}

function MenuItem({ label, disabled, onSelect }: { label: string; disabled?: boolean; onSelect: () => void }) {
  return (
    <DropdownMenu.Item
      disabled={disabled}
      onSelect={onSelect}
      className="flex h-7 cursor-default items-center rounded-sm px-2 text-xs text-fg outline-none data-[disabled]:opacity-40 data-[highlighted]:bg-accent data-[highlighted]:text-white"
    >
      {label}
    </DropdownMenu.Item>
  );
}

export function PathsPanel() {
  const d = useActiveDoc();
  const open = useUi((s) => s.openDialog);
  if (!d) {
    return (
      <Section title="Paths">
        <p className="p-3 text-xs text-muted">No document open.</p>
      </Section>
    );
  }
  const idle = d.info.session === "none";
  const t = activeTarget(d);
  const layer = layerById(d.info, d.info.activeLayer);
  const docIndex = t && "doc" in t ? d.info.paths.findIndex((p) => p.id === t.doc) : -1;
  const isWork = docIndex >= 0 && d.info.paths[docIndex]!.work;
  const has = idle && t !== null;
  const menu = (
    <DropdownMenu.Root modal={false}>
      <DropdownMenu.Trigger asChild>
        <button type="button" aria-label="Paths panel menu" className="flex h-5 w-5 items-center justify-center rounded text-muted hover:bg-hover hover:text-fg">
          <Ellipsis size={14} />
        </button>
      </DropdownMenu.Trigger>
      <DropdownMenu.Portal>
        <DropdownMenu.Content align="end" sideOffset={4} className="z-50 min-w-[11rem] rounded-md border border-line bg-panel p-1 shadow-xl">
          <MenuItem label="New Path" disabled={!idle} onSelect={() => void newPath(d)} />
          <MenuItem label="Save Path…" disabled={!idle || !isWork} onSelect={() => t && "doc" in t && open({ kind: "save-path", path: t.doc })} />
          <MenuItem label="Duplicate Path" disabled={!idle || docIndex < 0 || isWork} onSelect={() => void duplicateActivePath(d)} />
          <MenuItem label="Delete Path" disabled={!has || (t !== null && "shape" in t)} onSelect={() => void deleteActivePath(d)} />
          <DropdownMenu.Separator className="my-1 h-px bg-line" />
          <MenuItem label="Make Work Path…" disabled={!idle || !d.info.selection.active} onSelect={() => open({ kind: "make-work-path" })} />
          <MenuItem label="Make Selection…" disabled={!has} onSelect={() => open({ kind: "make-selection" })} />
          <MenuItem label="Fill Path…" disabled={!has} onSelect={() => open({ kind: "fill-path" })} />
          <MenuItem label="Stroke Path…" disabled={!has} onSelect={() => open({ kind: "stroke-path" })} />
        </DropdownMenu.Content>
      </DropdownMenu.Portal>
    </DropdownMenu.Root>
  );
  return (
    <Section title="Paths" actions={menu}>
      <ul aria-label="Paths" className="min-h-6 py-0.5" onClick={() => setActivePath(d.id, null)}>
        {d.info.paths.map((p) => (
          <Row key={p.id} d={d} t={{ doc: p.id }} name={p.name} work={p.work} />
        ))}
        {layer?.kind === "shape" && <Row d={d} t={{ shape: layer.id }} name={targetLabel(d, { shape: layer.id })} temporary />}
        {layer?.vectorMask && <Row d={d} t={{ "vector-mask": layer.id }} name={targetLabel(d, { "vector-mask": layer.id })} temporary />}
      </ul>
      {d.info.paths.length === 0 && !layer?.vectorMask && layer?.kind !== "shape" && (
        <p className="px-3 pb-2 text-[11px] text-muted">Draw with the Pen in Path mode, or make a work path from a selection.</p>
      )}
      <div className="flex items-center justify-end gap-0.5 border-t border-line px-1 py-0.5">
        <IconButton label="Fill path with foreground color (Alt: options)" side="top" disabled={!has} onClick={(e) => (e.altKey ? open({ kind: "fill-path" }) : void fillPath(d))}>
          <PaintBucket size={14} />
        </IconButton>
        <IconButton label="Stroke path with brush (Alt: options)" side="top" disabled={!has} onClick={(e) => (e.altKey ? open({ kind: "stroke-path" }) : void strokePath(d))}>
          <Brush size={14} />
        </IconButton>
        <IconButton label="Load path as a selection (Alt: options)" side="top" disabled={!has} onClick={(e) => (e.altKey ? open({ kind: "make-selection" }) : void loadPathSelection(d))}>
          <CircleDotDashed size={14} />
        </IconButton>
        <IconButton
          label="Make work path from selection (Alt: options)"
          side="top"
          disabled={!idle || !d.info.selection.active}
          onClick={(e) => (e.altKey ? open({ kind: "make-work-path" }) : void makeWorkPath(d))}
        >
          <Spline size={14} />
        </IconButton>
        <IconButton label="Add vector mask from path" side="top" disabled={!has || !canAddVectorMask(d)} onClick={() => void addVectorMaskFromPath(d)}>
          <SquareDashed size={14} />
        </IconButton>
        <IconButton label="Move path up" side="top" disabled={!idle || docIndex <= 0} onClick={() => t && "doc" in t && void runOn(d.id, { cmd: "move-path", path: t.doc, index: docIndex - 1 })}>
          <ArrowUp size={14} />
        </IconButton>
        <IconButton
          label="Move path down"
          side="top"
          disabled={!idle || docIndex < 0 || docIndex >= d.info.paths.length - 1}
          onClick={() => t && "doc" in t && void runOn(d.id, { cmd: "move-path", path: t.doc, index: docIndex + 1 })}
        >
          <ArrowDown size={14} />
        </IconButton>
        <IconButton label="Duplicate path" side="top" disabled={!idle || docIndex < 0 || isWork} onClick={() => void duplicateActivePath(d)}>
          <Copy size={14} />
        </IconButton>
        <IconButton label="Create new path" side="top" disabled={!idle} onClick={() => void newPath(d)}>
          <Plus size={14} />
        </IconButton>
        <IconButton label="Delete path" side="top" disabled={!has || (t !== null && "shape" in t)} onClick={() => void deleteActivePath(d)}>
          <Trash size={14} />
        </IconButton>
      </div>
    </Section>
  );
}
