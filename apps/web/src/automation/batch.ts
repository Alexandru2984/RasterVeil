// File ▸ Automate ▸ Batch: plays an action on many images and saves the results.

import type { ExportOptions } from "@rasterveil/wasm-bridge";
import { engine } from "../engine/client";
import { baseName } from "../lib/format";
import { closeDocument, openFile } from "../state/actions";
import { useDocs } from "../state/docs";
import { playAction } from "./player";
import { zip } from "./zip";

export type BatchSource = { kind: "files"; files: File[] } | { kind: "open" };
export type BatchDestination = { kind: "none" } | { kind: "zip" } | { kind: "folder"; dir: FileSystemDirectoryHandle };

export interface BatchOptions {
  set: string;
  action: string;
  source: BatchSource;
  destination: BatchDestination;
  export: ExportOptions;
  extension: string;
  /** Appended to each output name, before the extension. */
  suffix: string;
  /** Stop at the first error, or note it and go on. */
  onError: "stop" | "log";
}

export interface BatchProgress {
  done: number;
  total: number;
  current: string | null;
}

export interface BatchResult {
  processed: number;
  errors: string[];
  stopped: boolean;
  /** The ZIP archive, for the ZIP destination. */
  archive: Blob | null;
}

/** A handle the caller sets to stop the batch after the current image. */
export interface BatchControl {
  stop: boolean;
}

/** Output names: `name` + suffix + extension, numbered when taken. */
export function outputName(name: string, suffix: string, ext: string, taken: Set<string>): string {
  const clean = [...`${baseName(name)}${suffix}`].map((c) => (c.charCodeAt(0) < 32 || '\\/:*?"<>|'.includes(c) ? "_" : c)).join("");
  const base = clean || "image";
  let out = `${base}.${ext}`;
  for (let i = 2; taken.has(out.toLowerCase()); i++) out = `${base}-${i}.${ext}`;
  taken.add(out.toLowerCase());
  return out;
}

async function save(dest: BatchDestination, name: string, bytes: Uint8Array, files: { name: string; data: Uint8Array }[]): Promise<void> {
  if (dest.kind === "zip") files.push({ name, data: bytes });
  if (dest.kind === "folder") {
    const handle = await dest.dir.getFileHandle(name, { create: true });
    const w = await handle.createWritable();
    try {
      await w.write(bytes as Uint8Array<ArrayBuffer>);
    } finally {
      await w.close();
    }
  }
}

export async function runBatch(o: BatchOptions, control: BatchControl, progress: (p: BatchProgress) => void): Promise<BatchResult> {
  const errors: string[] = [];
  const out: { name: string; data: Uint8Array }[] = [];
  const taken = new Set<string>();
  const items: ({ kind: "file"; file: File } | { kind: "doc"; doc: number })[] =
    o.source.kind === "files" ? o.source.files.map((file) => ({ kind: "file" as const, file })) : useDocs.getState().order.map((doc) => ({ kind: "doc" as const, doc }));
  let processed = 0;
  let stopped = false;
  for (const [i, item] of items.entries()) {
    if (control.stop) {
      stopped = true;
      break;
    }
    const label = item.kind === "file" ? item.file.name : (useDocs.getState().docs[item.doc]?.info.name ?? "document");
    progress({ done: i, total: items.length, current: label });
    let doc: number | null = null;
    try {
      doc = item.kind === "file" ? (await openFile(item.file)).doc : item.doc;
      useDocs.getState().setActive(doc);
      if (!(await playAction(o.set, o.action, { doc, throwErrors: true }))) {
        stopped = true;
        break;
      }
      if (o.destination.kind !== "none") {
        const r = await engine().call("export", { doc, options: o.export });
        await save(o.destination, outputName(label, o.suffix, o.extension, taken), r.bytes, out);
      }
      processed++;
    } catch (e) {
      errors.push(`${label}: ${e instanceof Error ? e.message : String(e)}`);
      if (o.onError === "stop") {
        stopped = true;
        break;
      }
    } finally {
      // Opened by the batch and saved (or failed): close without asking.
      if (item.kind === "file" && doc !== null && o.destination.kind !== "none") await closeDocument(doc, true);
    }
  }
  progress({ done: processed, total: items.length, current: null });
  return { processed, errors, stopped, archive: o.destination.kind === "zip" && out.length > 0 ? zip(out) : null };
}
