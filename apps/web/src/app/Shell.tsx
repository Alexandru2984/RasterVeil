import { AlertTriangle, CheckCircle2, Info, X, XCircle } from "lucide-react";
import { BrushesPanel, BrushSettingsPanel } from "../panels/BrushPanels";
import { useEffect, useRef, type ReactNode } from "react";
import { formatBytes, formatZoom, modeLabel } from "../lib/format";
import { closeDocument } from "../state/actions";
import { useAccount } from "../state/account";
import { useActiveDoc, useDocs } from "../state/docs";
import { useTools } from "../state/tools";
import { useProof } from "../state/proof";
import { useUi, type PanelId } from "../state/ui";
import { toolLabel } from "../tools";
import { ActionsPanel } from "../panels/ActionsPanel";
import { ChannelsPanel } from "../panels/ChannelsPanel";
import { PathsPanel } from "../panels/PathsPanel";
import { LayerCompsPanel } from "../panels/LayerCompsPanel";
import { LayersPanel } from "../panels/LayersPanel";
import { ColorPanel, HistogramPanel, HistoryPanel, InfoPanel, NavigatorPanel } from "../panels/Panels";
import { PropertiesPanel } from "../panels/PropertiesPanel";
import { GradientsPanel, PatternsPanel, StylesPanel, SwatchesPanel } from "../panels/PresetPanels";
import { CharacterPanel, ParagraphPanel } from "../panels/TypePanels";
import { cx } from "../ui/controls";

export function DocTabs() {
  const order = useDocs((s) => s.order);
  const docs = useDocs((s) => s.docs);
  const active = useDocs((s) => s.active);
  if (order.length === 0) return null;
  return (
    <div role="tablist" aria-label="Open documents" className="flex h-7 shrink-0 items-end gap-px overflow-x-auto border-b border-line bg-panel-2 px-1">
      {order.map((id) => {
        const d = docs[id];
        if (!d) return null;
        const on = id === active;
        return (
          <div key={id} role="tab" aria-selected={on} className={cx("group flex h-6 max-w-[16rem] items-center gap-1 rounded-t border border-b-0 px-2 text-xs", on ? "border-line bg-panel text-fg" : "border-transparent text-muted hover:bg-hover")}>
            <button type="button" className="truncate" title={d.info.name} onClick={() => useDocs.getState().setActive(id)} onAuxClick={(e) => e.button === 1 && void closeDocument(id)}>
              {d.info.name}
              {d.info.modified && <span aria-label="modified"> •</span>}
              {d.view && <span className="ml-1 text-muted">@ {formatZoom(d.view.zoom)}</span>}
            </button>
            <button type="button" aria-label={`Close ${d.info.name}`} onClick={() => void closeDocument(id)} className="rounded p-0.5 text-muted opacity-60 hover:bg-hover hover:text-fg group-hover:opacity-100">
              <X size={11} />
            </button>
          </div>
        );
      })}
    </div>
  );
}

export function StatusBar() {
  const d = useActiveDoc();
  const proofName = useProof((s) => s.profile?.description ?? null);
  const frame = useDocs((s) => s.frame);
  const renderer = useDocs((s) => s.renderer);
  const tool = useTools((s) => s.tool);
  const user = useAccount((s) => s.user);
  const transfer = useAccount((s) => s.transfer);
  return (
    <footer className="flex h-6 shrink-0 items-center gap-4 border-t border-line bg-panel-2 px-3 text-[11px] text-muted" aria-label="Status">
      <span>{toolLabel(tool)}</span>
      {d && (
        <>
          <span>
            {d.info.width} × {d.info.height} px · {modeLabel(d.info.mode)} · {d.info.depth === "u8" ? "8" : d.info.depth === "u16" ? "16" : "32"}-bit
          </span>
          {d.view && <span>{formatZoom(d.view.zoom)}</span>}
          {(d.proof.colors || d.proof.gamut) && proofName && <span title={`Soft proof with “${proofName}”`}>{d.proof.colors ? "Proof" : "Gamut warning"}: {proofName}</span>}
          <span>{formatBytes(d.info.memory.total)}</span>
          {d.busy && (
            <span className="flex items-center gap-1 text-fg" role="status">
              <span className="h-2 w-2 animate-pulse rounded-full bg-accent" /> {d.busy}
            </span>
          )}
        </>
      )}
      {transfer && (
        <span className="text-fg" role="status">
          {transfer.label} {transfer.total ? `${Math.round((transfer.done / transfer.total) * 100)}%` : ""}
        </span>
      )}
      <span className="ml-auto flex items-center gap-4">
        {renderer && (
          <span
            data-testid="renderer-badge"
            title={renderer.backend === "webgpu" ? `WebGPU · ${renderer.gpu?.adapter.adapter ?? "adapter"}${renderer.gpu?.adapter.software ? " (software rasterizer)" : ""}` : (renderer.fallbackReason ?? "CPU renderer (WebAssembly)")}
          >
            {renderer.backend === "webgpu" ? "WebGPU" : "CPU"}
          </span>
        )}
        {frame && <span title="Last canvas render">{frame.ms.toFixed(0)} ms</span>}
        <button type="button" className="hover:text-fg" onClick={() => useUi.getState().openDialog({ kind: "account" })}>
          {user ? user.display_name || user.email : "Local only · Sign in"}
        </button>
      </span>
    </footer>
  );
}

const ICONS = { info: Info, success: CheckCircle2, warning: AlertTriangle, error: XCircle };

export function Toasts() {
  const toasts = useUi((s) => s.toasts);
  const dismiss = useUi((s) => s.dismiss);
  return (
    <div className="pointer-events-none fixed bottom-8 left-1/2 z-[60] flex w-[min(32rem,90vw)] -translate-x-1/2 flex-col gap-2" aria-live="polite">
      {toasts.map((t) => {
        const Icon = ICONS[t.kind];
        return (
          <div key={t.id} role={t.kind === "error" ? "alert" : "status"} className="pointer-events-auto flex items-start gap-2 rounded-md border border-line bg-raised px-3 py-2 text-xs text-fg shadow-xl">
            <Icon size={14} className={cx("mt-0.5 shrink-0", t.kind === "error" ? "text-danger" : t.kind === "warning" ? "text-warning" : t.kind === "success" ? "text-success" : "text-accent")} />
            <span className="flex-1">
              {t.message}
              {t.detail && <span className="block text-muted">{t.detail}</span>}
            </span>
            <button type="button" aria-label="Dismiss" onClick={() => dismiss(t.id)} className="text-muted hover:text-fg">
              <X size={12} />
            </button>
          </div>
        );
      })}
    </div>
  );
}

const PANELS: { id: PanelId; render: () => ReactNode }[] = [
  { id: "navigator", render: () => <NavigatorPanel /> },
  { id: "color", render: () => <ColorPanel /> },
  { id: "swatches", render: () => <SwatchesPanel /> },
  { id: "gradients", render: () => <GradientsPanel /> },
  { id: "patterns", render: () => <PatternsPanel /> },
  { id: "styles", render: () => <StylesPanel /> },
  { id: "histogram", render: () => <HistogramPanel /> },
  { id: "properties", render: () => <PropertiesPanel /> },
  { id: "character", render: () => <CharacterPanel /> },
  { id: "paragraph", render: () => <ParagraphPanel /> },
  { id: "info", render: () => <InfoPanel /> },
  { id: "history", render: () => <HistoryPanel /> },
  { id: "actions", render: () => <ActionsPanel /> },
  { id: "brush-settings", render: () => <BrushSettingsPanel /> },
  { id: "brushes", render: () => <BrushesPanel /> },
  // Next to Layers, as Photoshop groups them.
  { id: "channels", render: () => <ChannelsPanel /> },
  { id: "paths", render: () => <PathsPanel /> },
  { id: "layer-comps", render: () => <LayerCompsPanel /> },
];

export function RightDock() {
  const panels = useUi((s) => s.panels);
  const shown = useRef(panels);
  useEffect(() => {
    // Bring a panel opened from the Window menu into view.
    const opened = PANELS.find((p) => panels[p.id] && !shown.current[p.id]);
    shown.current = panels;
    if (opened) document.querySelector(`[data-panel="${opened.id}"]`)?.scrollIntoView({ block: "nearest" });
  }, [panels]);
  return (
    <aside className="flex w-80 shrink-0 flex-col overflow-hidden border-l border-line bg-panel" aria-label="Panels">
      <div className="min-h-0 flex-1 overflow-y-auto overflow-x-hidden">
        {PANELS.filter((p) => panels[p.id]).map((p) => (
          <div key={p.id} data-panel={p.id}>
            {p.render()}
          </div>
        ))}
      </div>
      {panels.layers && (
        <div className="flex max-h-[55%] min-h-[12rem] flex-col border-t border-line">
          <LayersPanel />
        </div>
      )}
    </aside>
  );
}
