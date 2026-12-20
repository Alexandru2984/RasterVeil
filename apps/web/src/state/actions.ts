// Operations that talk to the engine and keep the stores in sync.

import type { BitDepth, CalcOptions, Command, DocInfo, ExecuteResult, ExportOptions, ImageFormat, ImageSource, Rgba } from "@rasterveil/wasm-bridge";
import { ensureAssets } from "../storage/assets";
import { engine, memoryBudget } from "../engine/client";
import { baseName } from "../lib/format";
import { deleteProject, getProject, getProjectBytes, newProjectId, putProject } from "../storage/projects";
import { recordCommand } from "../automation/recorder";
import { useDocs, type DocEntry } from "./docs";
import { notifyError, notifyWarnings, useUi } from "./ui";
import { threadsOverride, usePrefs } from "./prefs";
import { restoreProofProfile } from "./proof";

export async function initEngine(): Promise<void> {
  const client = engine();
  client.on((e) => {
    const docs = useDocs.getState();
    if (e.event === "fatal") docs.set({ fatal: e.message });
    else if (e.event === "frame") docs.set({ frame: { ms: e.ms, tiles: e.stats.tiles_composited } });
    else if (e.event === "renderer") {
      const { backend, gpu, fallbackReason } = e;
      docs.set({ renderer: { backend, gpu, fallbackReason } });
      if (fallbackReason) notifyWarnings([fallbackReason]);
    } else if (e.event === "canvas-reset") {
      // The viewport remounts its canvas and attaches it for the CPU path.
      docs.set({ canvasEpoch: docs.canvasEpoch + 1 });
    }
  });
  try {
    const r = await client.call("init", { memoryBudget: memoryBudget(usePrefs.getState().memoryBudgetMiB), threads: threadsOverride() ?? undefined });
    useDocs.getState().set({ ready: true, version: r.version, threads: { count: r.threads, note: r.threadsNote } });
    void restoreProofProfile();
  } catch (e) {
    useDocs.getState().set({ fatal: e instanceof Error ? e.message : String(e) });
  }
}

function addDoc(doc: number, info: DocInfo, extra: Partial<DocEntry> = {}): void {
  useDocs.getState().add({ id: doc, info, projectId: null, ...extra });
}

export async function newDocument(opts: { name: string; width: number; height: number; depth: BitDepth; background: Rgba | null; dpi: number }): Promise<void> {
  try {
    const r = await engine().call("create-document", { name: opts.name, width: opts.width, height: opts.height, depth: opts.depth, background: opts.background });
    let info = r.info;
    if (Math.abs(opts.dpi - info.dpi) > 1e-6) {
      const s = await engine().call("execute", { doc: r.doc, command: { cmd: "set-dpi", dpi: opts.dpi } });
      await engine().call("execute", { doc: r.doc, command: { cmd: "clear-history" } });
      const m = await engine().call("execute", { doc: r.doc, command: { cmd: "mark-saved" } });
      info = m.info ?? s.info ?? info;
    }
    addDoc(r.doc, info);
  } catch (e) {
    notifyError(e, "Could not create the document");
  }
}

/** Image ▸ Calculations with Result: New Document. */
export async function calculationsDocument(doc: number, spec: { source1: ImageSource; source2: ImageSource; mask: ImageSource | null; options: CalcOptions }): Promise<void> {
  try {
    const r = await engine().call("calculations-document", { doc, ...spec });
    addDoc(r.doc, r.info);
  } catch (e) {
    notifyError(e, "Calculations failed");
  }
}

const RVL_MAGIC = [0x52, 0x56, 0x4c, 0x50, 0x52, 0x4f, 0x4a, 0x00];

function isProject(bytes: ArrayBuffer): boolean {
  const b = new Uint8Array(bytes, 0, Math.min(8, bytes.byteLength));
  return RVL_MAGIC.every((v, i) => b[i] === v);
}

/** Formats decoded natively by the engine. */
const NATIVE: ReadonlySet<ImageFormat> = new Set(["png", "jpeg", "webp", "bmp", "gif", "tiff", "exr", "psd", "ora", "dng", "raw"]);
/** Formats that fall back to the browser's own decoder (8-bit sRGB). */
const BROWSER: ReadonlySet<ImageFormat> = new Set(["avif", "heif", "jxl", "svg"]);

/** Rasterizes an image the engine cannot decode using the browser, as PNG. */
async function browserDecode(file: Blob, format: ImageFormat): Promise<ArrayBuffer> {
  const url = URL.createObjectURL(file);
  try {
    const img = new Image();
    img.decoding = "async";
    img.src = url;
    await img.decode();
    let w = img.naturalWidth;
    let h = img.naturalHeight;
    if (format === "svg" && (!w || !h)) {
      w = 1024;
      h = 1024;
    }
    if (!w || !h) throw new Error("the browser could not decode this image");
    const canvas = new OffscreenCanvas(w, h);
    const ctx = canvas.getContext("2d");
    if (!ctx) throw new Error("2D canvas is unavailable");
    ctx.drawImage(img, 0, 0, w, h);
    const blob = await canvas.convertToBlob({ type: "image/png" });
    return await blob.arrayBuffer();
  } finally {
    URL.revokeObjectURL(url);
  }
}

async function readForEngine(file: File): Promise<{ bytes: ArrayBuffer; warnings: string[]; project: boolean }> {
  const bytes = await file.arrayBuffer();
  if (isProject(bytes)) return { bytes, warnings: [], project: true };
  const format = await engine().call("sniff", { bytes: bytes.slice(0, 64) });
  if (NATIVE.has(format)) return { bytes, warnings: [], project: false };
  if (BROWSER.has(format) || (format === "unknown" && /\.svg$/i.test(file.name))) {
    const png = await browserDecode(file, format === "unknown" ? "svg" : format);
    const what = format === "svg" || format === "unknown" ? "SVG was rasterized" : `${format.toUpperCase()} was decoded by the browser`;
    return { bytes: png, warnings: [`${what} at 8 bits per channel; embedded color profiles and metadata are not preserved.`], project: false };
  }
  throw new Error(`${file.name} is not a supported image format.`);
}

/**
 * Opens one file as a new document (without the dialogs `openFiles` may
 * show). Errors are thrown; warnings are shown.
 */
export async function openFile(file: File): Promise<{ doc: number; info: DocInfo }> {
  const { bytes, warnings, project } = await readForEngine(file);
  if (project) {
    const r = await engine().call("open-project", { bytes }, [bytes]);
    addDoc(r.doc, r.info);
    notifyWarnings(r.warnings);
    return r;
  }
  const r = await engine().call("open-image", { bytes, name: file.name, profiles: usePrefs.getState().colorProfiles }, [bytes]);
  addDoc(r.doc, r.info);
  notifyWarnings([...warnings, ...r.warnings]);
  return r;
}

export async function openFiles(files: Iterable<File>): Promise<void> {
  let raw: number | null = null;
  for (const file of files) {
    try {
      const r = await openFile(file);
      raw = r.info.sourceFormat === "dng" || r.info.sourceFormat === "raw" ? r.doc : null;
    } catch (e) {
      notifyError(e, `Could not open ${file.name}`);
    }
  }
  // Like Photoshop, a camera raw file opens into Camera Raw.
  if (raw !== null && useDocs.getState().active === raw && useUi.getState().dialog === null) {
    useUi.getState().openDialog({ kind: "camera-raw" });
  }
}

/** Places an image file as a new layer (or smart object) in the active document. */
export async function placeFile(file: File, smart: boolean): Promise<void> {
  const doc = useDocs.getState().active;
  if (doc === null) {
    await openFiles([file]);
    return;
  }
  try {
    const { bytes, warnings, project } = await readForEngine(file);
    if (project) throw new Error("Projects cannot be placed as layers; open them instead.");
    const r = await engine().call("import-layer", { doc, bytes, name: baseName(file.name), smart, profiles: usePrefs.getState().colorProfiles }, [bytes]);
    useDocs.getState().setInfo(doc, r.info);
    notifyWarnings([...warnings, ...r.warnings]);
  } catch (e) {
    notifyError(e, `Could not place ${file.name}`);
  }
}

/**
 * Opens multiple image files stacked as raster layers in a new document
 * (used by Photomerge, Focus Stack and Merge to HDR).
 */
export async function openFilesAsStack(files: readonly File[], docName: string): Promise<{ doc: number; ids: number[] }> {
  if (files.length < 2) throw new Error("Select at least two image files.");
  const first = files[0]!;
  const f0 = await readForEngine(first);
  if (f0.project) throw new Error("Project (.rvl) files cannot be stacked; choose image files.");
  const opened = await engine().call("open-image", { bytes: f0.bytes, name: docName, profiles: usePrefs.getState().colorProfiles }, [f0.bytes]);
  addDoc(opened.doc, opened.info);
  notifyWarnings([...f0.warnings, ...opened.warnings]);
  const ids: number[] = opened.info.layers.filter((l) => l.kind === "raster").map((l) => l.id);
  for (let i = 1; i < files.length; i++) {
    const file = files[i]!;
    const fi = await readForEngine(file);
    if (fi.project) throw new Error(`${file.name} is a project file; choose image files.`);
    const r = await engine().call("import-layer", { doc: opened.doc, bytes: fi.bytes, name: baseName(file.name), smart: false, profiles: usePrefs.getState().colorProfiles }, [fi.bytes]);
    useDocs.getState().setInfo(opened.doc, r.info);
    notifyWarnings([...fi.warnings, ...r.warnings]);
    if (typeof r.layer === "number") ids.push(r.layer);
    else if (r.info.activeLayer !== null) ids.push(r.info.activeLayer);
  }
  return { doc: opened.doc, ids };
}

export interface RunOptions {
  /** Skip the document snapshot (high-frequency commands). */
  quiet?: boolean;
  /** Do not show errors as notifications. */
  silent?: boolean;
  /** Status-bar label while the command runs. */
  busy?: string;
}

/**
 * Executes a command on a document and syncs its info; errors are thrown.
 * Commands are offered to the Actions recorder.
 */
export async function execOn(doc: number, command: Command, opts: RunOptions = {}): Promise<ExecuteResult> {
  const docs = useDocs.getState();
  if (!docs.docs[doc]) throw new Error("The document is closed.");
  // Brush tips and patterns are registered with the engine on first use.
  const assets = ensureAssets(command);
  if (assets) await assets;
  const record = recordCommand(doc, command);
  if (opts.busy) docs.patch(doc, { busy: opts.busy });
  try {
    const r = await engine().call("execute", { doc, command, info: !opts.quiet || record !== null });
    if (r.info) useDocs.getState().setInfo(doc, r.info);
    notifyWarnings(r.warnings);
    record?.(r.info);
    return r;
  } catch (e) {
    record?.(null);
    // Keep the UI consistent with the engine after a failure.
    void refreshInfo(doc);
    throw e;
  } finally {
    if (opts.busy) useDocs.getState().patch(doc, { busy: null });
  }
}

/** Executes a command on a document and syncs its info. Returns null on error. */
export async function runOn(doc: number, command: Command, opts: RunOptions = {}): Promise<ExecuteResult | null> {
  if (!useDocs.getState().docs[doc]) return null;
  try {
    return await execOn(doc, command, opts);
  } catch (e) {
    if (!opts.silent) notifyError(e);
    return null;
  }
}

/** Executes a command on the active document. */
export function run(command: Command, opts: RunOptions = {}): Promise<ExecuteResult | null> {
  const doc = useDocs.getState().active;
  if (doc === null) return Promise.resolve(null);
  return runOn(doc, command, opts);
}

export async function refreshInfo(doc: number): Promise<void> {
  try {
    const info = await engine().call("info", { doc });
    useDocs.getState().setInfo(doc, info);
  } catch {
    // Document closed meanwhile.
  }
}

// ---------------------------------------------------------------- previews

/** Documents with an open preview session, and who waits for its end. */
const openPreviews = new Map<number, ((r: "commit" | "cancel") => void)[]>();

function settlePreview(doc: number, r: "commit" | "cancel"): void {
  const waiters = openPreviews.get(doc) ?? [];
  openPreviews.delete(doc);
  for (const f of waiters) f(r);
}

/**
 * How the preview session open on `doc` ends: committed or cancelled
 * ("none" when there is none). Dialogs close before their commit finishes.
 */
export function previewSettled(doc: number): Promise<"commit" | "cancel" | "none"> {
  const waiters = openPreviews.get(doc);
  if (!waiters) return Promise.resolve("none");
  return new Promise((done) => waiters.push(done));
}

/** Live preview session: each `update` replaces the previous result. */
export class Preview {
  private open = false;
  private pending: { command: Command | null } | null = null;
  private inflight = false;
  private readonly doc: number;

  /** `withInfo`: refresh document info after each update (selection previews). */
  constructor(
    private readonly label: string,
    private readonly withInfo = false,
  ) {
    const doc = useDocs.getState().active;
    if (doc === null) throw new Error("no document");
    this.doc = doc;
  }

  async begin(): Promise<boolean> {
    const r = await runOn(this.doc, { cmd: "preview-begin", label: this.label }, { quiet: true });
    this.open = r !== null;
    if (this.open) openPreviews.set(this.doc, []);
    return this.open;
  }

  /** Coalesces rapid updates: only the latest pending command is applied. */
  update(command: Command): void {
    this.set(command);
  }

  /** Reverts to the state at begin (keeps the session open). */
  reset(): void {
    this.set(null);
  }

  private set(command: Command | null): void {
    if (!this.open) return;
    this.pending = { command };
    if (!this.inflight) void this.pump();
  }

  private async pump(): Promise<void> {
    this.inflight = true;
    while (this.pending && this.open) {
      const c = this.pending.command;
      this.pending = null;
      useDocs.getState().patch(this.doc, { busy: "Previewing…" });
      await runOn(this.doc, { cmd: "preview-set", command: c }, { quiet: !this.withInfo });
    }
    useDocs.getState().patch(this.doc, { busy: null });
    this.inflight = false;
  }

  /** Resolves when no update is being applied. */
  async idle(): Promise<void> {
    while (this.inflight) await new Promise((r) => setTimeout(r, 10));
  }

  async commit(): Promise<void> {
    if (!this.open) return;
    while (this.inflight) await new Promise((r) => setTimeout(r, 10));
    if (this.pending) await this.pump();
    this.open = false;
    const r = await runOn(this.doc, { cmd: "preview-commit" });
    settlePreview(this.doc, r ? "commit" : "cancel");
  }

  async cancel(): Promise<void> {
    if (!this.open) return;
    this.pending = null;
    while (this.inflight) await new Promise((r) => setTimeout(r, 10));
    this.open = false;
    await runOn(this.doc, { cmd: "preview-cancel" });
    settlePreview(this.doc, "cancel");
  }

  get isOpen(): boolean {
    return this.open;
  }
}

// ---------------------------------------------------------------- saving

export function download(bytes: BlobPart, name: string, mime: string): void {
  const url = URL.createObjectURL(new Blob([bytes], { type: mime }));
  const a = document.createElement("a");
  a.href = url;
  a.download = name;
  a.rel = "noopener";
  document.body.append(a);
  a.click();
  a.remove();
  setTimeout(() => URL.revokeObjectURL(url), 30_000);
}

async function writeProject(doc: number, autosave: boolean): Promise<{ bytes: Uint8Array<ArrayBuffer> } | null> {
  const d = useDocs.getState().docs[doc];
  if (!d) return null;
  if (d.info.session !== "none") return null;
  const { bytes, thumbnail } = await engine().call("save-project", { doc });
  const id = d.projectId ?? newProjectId();
  const existing = d.projectId ? await getProject(d.projectId) : null;
  // An explicit save turns an autosave record into a regular project.
  const isAutosave = autosave ? (existing?.autosave ?? true) : false;
  await putProject({ id, name: d.info.name, width: d.info.width, height: d.info.height, thumbnail: null, autosave: isAutosave }, bytes, thumbnail);
  const owns = autosave ? d.ownsAutosave || d.projectId === null : false;
  useDocs.getState().patch(doc, { projectId: id, autosavedAt: d.info.history.cursor, ownsAutosave: owns });
  return { bytes };
}

/** Saves to the local project library (and to the linked file, if any). */
export async function saveProject(doc: number): Promise<boolean> {
  try {
    const r = await writeProject(doc, false);
    if (!r) return false;
    const d = useDocs.getState().docs[doc];
    if (d?.fileHandle) {
      const w = await d.fileHandle.createWritable();
      await w.write(r.bytes);
      await w.close();
    }
    await runOn(doc, { cmd: "mark-saved" });
    useUi.getState().notify("success", `Saved “${d?.info.name ?? "document"}” to this browser's project library.`);
    return true;
  } catch (e) {
    notifyError(e, "Save failed");
    return false;
  }
}

/** Saves a .rvl file to disk (file picker when supported, else a download). */
export async function saveProjectFile(doc: number): Promise<void> {
  const d = useDocs.getState().docs[doc];
  if (!d) return;
  try {
    const { bytes } = await engine().call("save-project", { doc });
    const name = `${baseName(d.info.name)}.rvl`;
    const picker = (window as Window & { showSaveFilePicker?: (o: unknown) => Promise<FileSystemFileHandle> }).showSaveFilePicker;
    if (picker) {
      let handle: FileSystemFileHandle;
      try {
        handle = await picker({ suggestedName: name, types: [{ description: "RasterVeil project", accept: { "application/x-rasterveil": [".rvl"] } }] });
      } catch {
        return; // cancelled
      }
      const w = await handle.createWritable();
      await w.write(bytes);
      await w.close();
      useDocs.getState().patch(doc, { fileHandle: handle });
    } else {
      download(bytes, name, "application/x-rasterveil");
    }
    await runOn(doc, { cmd: "mark-saved" });
  } catch (e) {
    notifyError(e, "Could not save the project file");
  }
}

export async function autosave(doc: number): Promise<void> {
  const d = useDocs.getState().docs[doc];
  if (!d || !d.info.modified || d.autosavedAt === d.info.history.cursor || d.info.session !== "none") return;
  try {
    await writeProject(doc, true);
  } catch (e) {
    console.warn("autosave failed", e);
  }
}

export async function openFromLibrary(id: string): Promise<void> {
  try {
    const bytes = await getProjectBytes(id);
    if (!bytes) throw new Error("the project data is missing");
    const r = await engine().call("open-project", { bytes }, [bytes]);
    addDoc(r.doc, r.info, { projectId: id });
    notifyWarnings(r.warnings);
  } catch (e) {
    notifyError(e, "Could not open the project");
  }
}

export async function exportImage(doc: number, options: ExportOptions, fileName: string): Promise<boolean> {
  useDocs.getState().patch(doc, { busy: "Exporting…" });
  try {
    const r = await engine().call("export", { doc, options });
    download(r.bytes, fileName, r.mime);
    notifyWarnings(r.warnings);
    return true;
  } catch (e) {
    notifyError(e, "Export failed");
    return false;
  } finally {
    useDocs.getState().patch(doc, { busy: null });
  }
}

export async function closeDocument(doc: number, force = false): Promise<void> {
  const d = useDocs.getState().docs[doc];
  if (!d) return;
  if (d.info.modified && !force) {
    useUi.getState().openDialog({ kind: "confirm-close", doc });
    return;
  }
  try {
    if (d.info.session === "preview") await runOn(doc, { cmd: "preview-cancel" }, { silent: true });
    await engine().call("close-document", { doc });
  } catch {
    // Already gone.
  }
  // Unsaved work was explicitly discarded: drop the recovery snapshot this
  // session created for it (never one the user opened from the library).
  if (force && d.projectId && d.ownsAutosave) {
    const meta = await getProject(d.projectId);
    if (meta?.autosave) await deleteProject(d.projectId);
  }
  useDocs.getState().remove(doc);
}
