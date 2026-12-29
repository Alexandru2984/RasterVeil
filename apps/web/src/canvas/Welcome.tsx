import { FilePlus, FolderOpen, Library, Sparkles } from "lucide-react";
import { useEffect, useState } from "react";
import { formatDate } from "../lib/format";
import { openSampleDocument, SAMPLES } from "../lib/samples";
import { openFromLibrary } from "../state/actions";
import { useDocs } from "../state/docs";
import { useUi } from "../state/ui";
import { listProjects, type ProjectMeta } from "../storage/projects";
import { Button } from "../ui/controls";
import { openFilePicker } from "../menus/files";
import { ProjectThumb } from "../dialogs/ProjectThumb";

export function Welcome() {
  const ready = useDocs((s) => s.ready);
  const fatal = useDocs((s) => s.fatal);
  const [recent, setRecent] = useState<ProjectMeta[]>([]);
  useEffect(() => {
    void listProjects()
      .then((p) => setRecent(p.slice(0, 6)))
      .catch(() => setRecent([]));
  }, []);
  const open = useUi((s) => s.openDialog);
  return (
    // Centered with an auto margin: "items-center" cuts off the top of a page taller than the window, out of reach of the scrollbar.
    <div className="absolute inset-0 flex overflow-auto p-6">
      <div className="m-auto w-full max-w-2xl">
        <h1 className="text-2xl font-semibold text-fg">RasterVeil</h1>
        <p className="mt-1 text-sm text-muted">A layered image editor that runs entirely in your browser. Your images stay on this device unless you choose to upload them.</p>
        {fatal ? (
          <p role="alert" className="mt-4 rounded border border-danger/50 bg-danger/10 p-3 text-sm text-fg">
            The engine could not start: {fatal}. RasterVeil requires WebAssembly with SIMD support (current Chrome, Edge, Firefox or Safari).
          </p>
        ) : (
          <div className="mt-6 flex flex-wrap gap-2">
            <Button variant="primary" disabled={!ready} onClick={() => open({ kind: "new-document" })}>
              <FilePlus size={14} /> New…
            </Button>
            <Button disabled={!ready} onClick={() => openFilePicker()}>
              <FolderOpen size={14} /> Open…
            </Button>
            <Button disabled={!ready} onClick={() => open({ kind: "projects" })}>
              <Library size={14} /> Projects
            </Button>
            {!ready && <span className="self-center text-xs text-muted">Loading engine…</span>}
          </div>
        )}
        {!fatal && (
          <>
            <h2 className="mt-7 flex items-center gap-1.5 text-xs font-semibold uppercase tracking-wide text-muted">
              <Sparkles size={12} /> Try a sample document
            </h2>
            <ul className="mt-2 grid grid-cols-1 gap-2.5 sm:grid-cols-2">
              {SAMPLES.map((s) => (
                <li key={s.id}>
                  <button
                    type="button"
                    disabled={!ready}
                    onClick={() => void openSampleDocument(s.id)}
                    className="group flex w-full items-center gap-3 rounded border border-line bg-panel p-2.5 text-left transition-colors hover:border-accent disabled:opacity-50"
                  >
                    <span aria-hidden className="h-12 w-12 shrink-0 rounded border border-line/70" style={{ background: s.accent }} />
                    <span className="min-w-0 flex-1">
                      <span className="block truncate text-xs font-medium text-fg">{s.name}</span>
                      <span className="mt-0.5 line-clamp-2 block text-[11px] leading-tight text-muted">{s.subtitle}</span>
                      <span className="mt-0.5 block text-[10px] text-muted">{s.size} px</span>
                    </span>
                  </button>
                </li>
              ))}
            </ul>
          </>
        )}
        {recent.length > 0 && (
          <>
            <h2 className="mt-8 text-xs font-semibold uppercase tracking-wide text-muted">Recent projects</h2>
            <ul className="mt-2 grid grid-cols-2 gap-3 sm:grid-cols-3">
              {recent.map((p) => (
                <li key={p.id}>
                  <button type="button" disabled={!ready} onClick={() => void openFromLibrary(p.id)} className="group w-full rounded border border-line bg-panel p-2 text-left hover:border-accent disabled:opacity-50">
                    <ProjectThumb blob={p.thumbnail} className="h-24 w-full" />
                    <div className="mt-1.5 truncate text-xs text-fg">
                      {p.name}
                      {p.autosave && <span className="ml-1 text-warning">(recovered)</span>}
                    </div>
                    <div className="text-[10px] text-muted">
                      {p.width} × {p.height} · {formatDate(p.updated)}
                    </div>
                  </button>
                </li>
              ))}
            </ul>
          </>
        )}
        <p className="mt-8 text-xs text-muted">Tip: drop image files anywhere on this window, or paste an image from the clipboard.</p>
      </div>
    </div>
  );
}
