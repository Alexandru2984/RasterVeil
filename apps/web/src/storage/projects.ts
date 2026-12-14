// Local project library in IndexedDB. Project bytes never leave the device
// unless the user explicitly uploads them.

import { openDB, type DBSchema, type IDBPDatabase } from "idb";

export interface ProjectMeta {
  id: string;
  name: string;
  width: number;
  height: number;
  created: number;
  updated: number;
  size: number;
  /** PNG thumbnail. */
  thumbnail: Blob | null;
  /** True for automatic recovery snapshots of unsaved work. */
  autosave: boolean;
}

/**
 * Stored form of the records. Bytes are written as ArrayBuffers: WebKit
 * refuses Blobs in IndexedDB in ephemeral sessions (Safari private
 * windows). Libraries written by earlier versions hold Blobs, which are
 * still read.
 */
interface StoredMeta extends Omit<ProjectMeta, "thumbnail"> {
  thumbnail: Blob | ArrayBuffer | null;
}

interface Schema extends DBSchema {
  projects: { key: string; value: StoredMeta; indexes: { updated: number } };
  data: { key: string; value: { id: string; bytes: Blob | ArrayBuffer } };
}

const DB_NAME = "rasterveil";
const DB_VERSION = 1;

let dbPromise: Promise<IDBPDatabase<Schema>> | null = null;

function db(): Promise<IDBPDatabase<Schema>> {
  dbPromise ??= openDB<Schema>(DB_NAME, DB_VERSION, {
    upgrade(d) {
      const p = d.createObjectStore("projects", { keyPath: "id" });
      p.createIndex("updated", "updated");
      d.createObjectStore("data", { keyPath: "id" });
    },
  });
  return dbPromise;
}

export function newProjectId(): string {
  return crypto.randomUUID();
}

function toMeta(rec: StoredMeta): ProjectMeta {
  const t = rec.thumbnail;
  return { ...rec, thumbnail: t instanceof ArrayBuffer ? new Blob([t], { type: "image/png" }) : t };
}

/** The view's bytes as an ArrayBuffer, without a copy when it spans its buffer. */
function ownBuffer(v: Uint8Array<ArrayBuffer>): ArrayBuffer {
  return v.byteOffset === 0 && v.byteLength === v.buffer.byteLength ? v.buffer : v.slice().buffer;
}

export async function listProjects(): Promise<ProjectMeta[]> {
  const all = await (await db()).getAll("projects");
  return all.map(toMeta).sort((a, b) => b.updated - a.updated);
}

export async function putProject(
  meta: Omit<ProjectMeta, "created" | "updated" | "size">,
  bytes: Uint8Array<ArrayBuffer>,
  thumbnail: Uint8Array<ArrayBuffer> | null,
): Promise<ProjectMeta> {
  const d = await db();
  const tx = d.transaction(["projects", "data"], "readwrite");
  const existing = await tx.objectStore("projects").get(meta.id);
  const now = Date.now();
  const record: StoredMeta = {
    ...meta,
    created: existing?.created ?? now,
    updated: now,
    size: bytes.byteLength,
    thumbnail: thumbnail ? ownBuffer(thumbnail) : null,
  };
  await tx.objectStore("projects").put(record);
  await tx.objectStore("data").put({ id: meta.id, bytes: ownBuffer(bytes) });
  await tx.done;
  return toMeta(record);
}

export async function getProjectBytes(id: string): Promise<ArrayBuffer | null> {
  const rec = await (await db()).get("data", id);
  if (!rec) return null;
  return rec.bytes instanceof ArrayBuffer ? rec.bytes : await rec.bytes.arrayBuffer();
}

export async function getProject(id: string): Promise<ProjectMeta | null> {
  const rec = await (await db()).get("projects", id);
  return rec ? toMeta(rec) : null;
}

export async function deleteProject(id: string): Promise<void> {
  const d = await db();
  const tx = d.transaction(["projects", "data"], "readwrite");
  await tx.objectStore("projects").delete(id);
  await tx.objectStore("data").delete(id);
  await tx.done;
}

export async function renameProject(id: string, name: string): Promise<void> {
  const d = await db();
  const rec = await d.get("projects", id);
  if (rec) await d.put("projects", { ...rec, name });
}

export interface StorageInfo {
  usage: number | null;
  quota: number | null;
  persisted: boolean;
}

export async function storageInfo(): Promise<StorageInfo> {
  const est = navigator.storage?.estimate ? await navigator.storage.estimate() : {};
  const persisted = navigator.storage?.persisted ? await navigator.storage.persisted() : false;
  return { usage: est.usage ?? null, quota: est.quota ?? null, persisted };
}

/** Asks the browser not to evict the library under storage pressure. */
export async function requestPersistence(): Promise<boolean> {
  return navigator.storage?.persist ? await navigator.storage.persist() : false;
}
