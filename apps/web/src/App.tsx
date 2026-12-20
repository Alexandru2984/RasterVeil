import * as Tooltip from "@radix-ui/react-tooltip";
import { useEffect } from "react";
import { DocTabs, RightDock, StatusBar, Toasts } from "./app/Shell";
import { Viewport } from "./canvas/Viewport";
import { DialogHost } from "./dialogs/DialogHost";
import { loadBundledFonts } from "./lib/fonts";
import { MenuBar } from "./menus/MenuBar";
import { installShortcuts } from "./menus/actions";
import { installPasteHandler } from "./menus/files";
import { OptionsBar } from "./panels/OptionsBar";
import { TimelinePanel } from "./panels/TimelinePanel";
import { Toolbar } from "./panels/Toolbar";
import { useAccount } from "./state/account";
import { autosave, initEngine, openFiles } from "./state/actions";
import { seedDefaults } from "./state/brushes";
import { missingFeatures, unsupportedMessage } from "./lib/support";
import { useDocs } from "./state/docs";
import { usePrefs } from "./state/prefs";
import { usePresets } from "./state/presets";
import { useUi } from "./state/ui";
import { listProjects } from "./storage/projects";

type LaunchParams = { files: readonly FileSystemFileHandle[] };
type LaunchQueue = { setConsumer: (fn: (p: LaunchParams) => void) => void };

/** Email links carry tokens in the fragment so they never reach server logs. */
function consumeEmailToken(): void {
  const m = /^#(verify-email|reset-password)=([A-Za-z0-9_-]{16,128})$/.exec(window.location.hash);
  if (!m) return;
  history.replaceState(null, "", window.location.pathname + window.location.search);
  useUi.getState().openDialog({ kind: "account", token: { purpose: m[1] as "verify-email" | "reset-password", value: m[2] ?? "" } });
}

async function announceRecovery(): Promise<void> {
  try {
    const recovered = (await listProjects()).filter((p) => p.autosave);
    if (recovered.length) useUi.getState().notify("info", `${recovered.length} unsaved document${recovered.length === 1 ? " was" : "s were"} recovered from a previous session. Open them from File ▸ Projects.`);
  } catch {
    // Storage unavailable (private mode); nothing to recover.
  }
}

export function App() {
  const ready = useDocs((s) => s.ready);
  const fatal = useDocs((s) => s.fatal);
  const autosaveMinutes = usePrefs((s) => s.autosaveMinutes);
  const showTimeline = useUi((s) => s.panels.timeline);

  useEffect(() => {
    const missing = missingFeatures();
    if (missing.length) useDocs.getState().set({ fatal: unsupportedMessage(missing) });
    else void initEngine();
    consumeEmailToken();
    usePresets.getState().resetActiveWorkspace();
    void announceRecovery();
    void useAccount.getState().refresh();
    const offKeys = installShortcuts();
    const offPaste = installPasteHandler();
    const lq = (window as Window & { launchQueue?: LaunchQueue }).launchQueue;
    lq?.setConsumer((p) => {
      void Promise.all(p.files.map((h) => h.getFile())).then((files) => openFiles(files));
    });
    window.addEventListener("hashchange", consumeEmailToken);
    return () => {
      offKeys();
      offPaste();
      window.removeEventListener("hashchange", consumeEmailToken);
    };
  }, []);

  useEffect(() => {
    if (!ready) return;
    void loadBundledFonts();
    // The generated default brush tips and patterns, stored once on this device.
    seedDefaults().catch((e: unknown) => console.warn("Could not store the default brushes", e));
  }, [ready]);

  useEffect(() => {
    if (!autosaveMinutes) return;
    const t = setInterval(() => {
      for (const id of useDocs.getState().order) void autosave(id);
    }, autosaveMinutes * 60_000);
    return () => clearInterval(t);
  }, [autosaveMinutes]);

  useEffect(() => {
    const onUnload = (e: BeforeUnloadEvent) => {
      if (!usePrefs.getState().warnOnUnload) return;
      if (Object.values(useDocs.getState().docs).some((d) => d.info.modified)) e.preventDefault();
    };
    window.addEventListener("beforeunload", onUnload);
    return () => window.removeEventListener("beforeunload", onUnload);
  }, []);

  return (
    <Tooltip.Provider delayDuration={400}>
      <div className="flex h-full flex-col bg-panel text-fg">
        <MenuBar />
        <OptionsBar />
        <div className="flex min-h-0 flex-1">
          <Toolbar />
          <main className="flex min-w-0 flex-1 flex-col">
            <DocTabs />
            <Viewport />
            {showTimeline && <TimelinePanel />}
          </main>
          <RightDock />
        </div>
        <StatusBar />
        <DialogHost />
        <Toasts />
        {fatal && (
          <div role="alertdialog" aria-labelledby="fatal-title" className="fixed inset-0 z-[70] flex items-center justify-center bg-black/70">
            <div className="max-w-md rounded-md border border-line bg-panel p-5 text-sm">
              <h2 id="fatal-title" className="mb-2 font-semibold text-danger">
                {fatal.startsWith("This browser lacks") ? "Unsupported browser" : "The image engine stopped"}
              </h2>
              <p className="mb-2 text-xs text-muted">{fatal}</p>
              <p className="mb-4 text-xs">Reload to restart it. Documents with recovery snapshots can be reopened from File ▸ Projects.</p>
              <button type="button" className="rounded bg-accent px-3 py-1 text-xs text-white hover:bg-accent-hover" onClick={() => window.location.reload()}>
                Reload
              </button>
            </div>
          </div>
        )}
      </div>
    </Tooltip.Provider>
  );
}
