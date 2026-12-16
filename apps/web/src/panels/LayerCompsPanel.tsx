import type { LayerCompInfo } from "@rasterveil/wasm-bridge";
import { ArrowDown, ArrowUp, ChevronLeft, ChevronRight, Copy, Plus, RefreshCw, Trash, TriangleAlert } from "lucide-react";
import { create } from "zustand";
import { runOn } from "../state/actions";
import { useActiveDoc, useDocs, type DocEntry } from "../state/docs";
import { useUi } from "../state/ui";
import { cx, IconButton, Section } from "../ui/controls";

/**
 * Per document: the comp selected in the panel, and the comp last applied
 * with the history state it produced (it is shown as applied until the
 * document changes again).
 */
interface CompsUi {
  selected: Record<number, number>;
  applied: Record<number, { comp: number; cursor: number; length: number }>;
  select: (doc: number, comp: number | null) => void;
  setApplied: (doc: number, value: { comp: number; cursor: number; length: number }) => void;
}

export const useCompsUi = create<CompsUi>()((set) => ({
  selected: {},
  applied: {},
  select: (doc, comp) =>
    set((s) => {
      const selected = { ...s.selected };
      if (comp === null) delete selected[doc];
      else selected[doc] = comp;
      return { selected };
    }),
  setApplied: (doc, value) => set((s) => ({ applied: { ...s.applied, [doc]: value } })),
}));

export async function applyComp(d: DocEntry, comp: number): Promise<void> {
  const r = await runOn(d.id, { cmd: "apply-layer-comp", comp });
  useCompsUi.getState().select(d.id, comp);
  const h = r && (r.info ?? useDocs.getState().docs[d.id]?.info)?.history;
  if (h) useCompsUi.getState().setApplied(d.id, { comp, cursor: h.cursor, length: h.labels.length });
}

function Row({ d, c, selected, applied }: { d: DocEntry; c: LayerCompInfo; selected: boolean; applied: boolean }) {
  const open = useUi((s) => s.openDialog);
  const idle = d.info.session === "none";
  const parts = [c.visibility && "visibility", c.position && "position", c.appearance && "appearance"].filter(Boolean).join(", ");
  return (
    <li
      aria-current={selected ? "true" : undefined}
      className={cx("flex h-8 cursor-default items-center gap-2 px-2 text-xs", selected ? "bg-accent/25" : "hover:bg-hover")}
      onClick={() => useCompsUi.getState().select(d.id, c.id)}
      onDoubleClick={() => open({ kind: "layer-comp", comp: c.id })}
      title={[c.comment, `Restores ${parts || "nothing"}. Double-click for options.`].filter(Boolean).join("\n")}
    >
      <button
        type="button"
        aria-label={`Apply ${c.name}`}
        aria-pressed={applied}
        disabled={!idle}
        className={cx("flex h-5 w-5 shrink-0 items-center justify-center rounded border", applied ? "border-accent bg-accent text-white" : "border-line text-muted hover:text-fg")}
        onClick={(e) => {
          e.stopPropagation();
          void applyComp(d, c.id);
        }}
      >
        <span className="text-[10px] font-semibold">{applied ? "✓" : ""}</span>
      </button>
      <span className="min-w-0 flex-1 truncate">{c.name}</span>
      {c.missing > 0 && (
        <span className="text-warning" title={`${c.missing} layer${c.missing === 1 ? "" : "s"} of this comp ${c.missing === 1 ? "was" : "were"} deleted; the rest still applies`}>
          <TriangleAlert size={13} aria-label="Layers deleted" />
        </span>
      )}
    </li>
  );
}

export function LayerCompsPanel() {
  const d = useActiveDoc();
  const open = useUi((s) => s.openDialog);
  const selectedId = useCompsUi((s) => (d ? s.selected[d.id] : undefined));
  const applied = useCompsUi((s) => (d ? s.applied[d.id] : undefined));
  if (!d) {
    return (
      <Section title="Layer Comps">
        <p className="p-3 text-xs text-muted">No document open.</p>
      </Section>
    );
  }
  const comps = d.info.layerComps;
  const idle = d.info.session === "none";
  const index = comps.findIndex((c) => c.id === selectedId);
  const sel = index >= 0 ? comps[index]! : null;
  const h = d.info.history;
  // Applied until another change is made (or undone past it).
  const appliedId = applied && applied.cursor === h.cursor && applied.length === h.labels.length ? applied.comp : null;
  const step = (dir: 1 | -1) => {
    const n = comps.length;
    if (!n) return;
    const from = comps.findIndex((c) => c.id === (appliedId ?? selectedId));
    const i = from < 0 ? (dir === 1 ? 0 : n - 1) : (from + dir + n) % n;
    void applyComp(d, comps[i]!.id);
  };
  return (
    <Section title="Layer Comps">
      <ul aria-label="Layer comps" className="py-0.5">
        {comps.map((c) => (
          <Row key={c.id} d={d} c={c} selected={c.id === selectedId} applied={c.id === appliedId} />
        ))}
      </ul>
      {comps.length === 0 && (
        <p className="px-3 pb-2 text-[11px] text-muted">A layer comp records which layers are visible, where they are and how they look, to switch between versions of a design.</p>
      )}
      <div className="flex items-center justify-end gap-0.5 border-t border-line px-1 py-0.5">
        <IconButton label="Apply previous layer comp" side="top" disabled={!idle || comps.length === 0} onClick={() => step(-1)}>
          <ChevronLeft size={14} />
        </IconButton>
        <IconButton label="Apply next layer comp" side="top" disabled={!idle || comps.length === 0} onClick={() => step(1)}>
          <ChevronRight size={14} />
        </IconButton>
        <IconButton label="Update layer comp" side="top" disabled={!idle || !sel} onClick={() => sel && void runOn(d.id, { cmd: "update-layer-comp", comp: sel.id })}>
          <RefreshCw size={14} />
        </IconButton>
        <IconButton label="Move layer comp up" side="top" disabled={!idle || index <= 0} onClick={() => sel && void runOn(d.id, { cmd: "move-layer-comp", comp: sel.id, index: index - 1 })}>
          <ArrowUp size={14} />
        </IconButton>
        <IconButton
          label="Move layer comp down"
          side="top"
          disabled={!idle || index < 0 || index >= comps.length - 1}
          onClick={() => sel && void runOn(d.id, { cmd: "move-layer-comp", comp: sel.id, index: index + 1 })}
        >
          <ArrowDown size={14} />
        </IconButton>
        <IconButton
          label="Duplicate layer comp"
          side="top"
          disabled={!idle || !sel}
          onClick={() =>
            sel &&
            void runOn(d.id, { cmd: "duplicate-layer-comp", comp: sel.id }).then((r) => {
              if (r && typeof r.value === "number") useCompsUi.getState().select(d.id, r.value);
            })
          }
        >
          <Copy size={14} />
        </IconButton>
        <IconButton label="New layer comp" side="top" disabled={!idle} onClick={() => open({ kind: "layer-comp" })}>
          <Plus size={14} />
        </IconButton>
        <IconButton
          label="Delete layer comp"
          side="top"
          disabled={!idle || !sel}
          onClick={() =>
            sel &&
            void runOn(d.id, { cmd: "delete-layer-comp", comp: sel.id }).then((r) => {
              if (r) useCompsUi.getState().select(d.id, null);
            })
          }
        >
          <Trash size={14} />
        </IconButton>
      </div>
    </Section>
  );
}
