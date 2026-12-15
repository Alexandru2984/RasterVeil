// Brush tips and patterns: their pixels live in IndexedDB on this device;
// the engine holds a session copy, registered under the same key when a
// command first needs it.

import type { Command } from "@rasterveil/wasm-bridge";
import { openDB, type DBSchema, type IDBPDatabase } from "idb";
import { engine } from "../engine/client";

export type AssetKind = "brush-tip" | "pattern";

/** Tip coverage (one byte a pixel) or pattern RGBA (four bytes a pixel, straight alpha). */
export interface AssetPixels {
  key: string;
  width: number;
  height: number;
  data: ArrayBuffer;
}

interface Schema extends DBSchema {
  "brush-tip": { key: string; value: AssetPixels };
  pattern: { key: string; value: AssetPixels };
}

let dbPromise: Promise<IDBPDatabase<Schema>> | null = null;

function db(): Promise<IDBPDatabase<Schema>> {
  dbPromise ??= openDB<Schema>("rasterveil-assets", 1, {
    upgrade(d) {
      d.createObjectStore("brush-tip", { keyPath: "key" });
      d.createObjectStore("pattern", { keyPath: "key" });
    },
  });
  return dbPromise;
}

export function newAssetKey(): string {
  return crypto.randomUUID();
}

/** Stores the pixels; the engine gets them when a command first needs them. */
export async function putAsset(kind: AssetKind, a: AssetPixels): Promise<void> {
  await (await db()).put(kind, a);
}

export async function getAsset(kind: AssetKind, key: string): Promise<AssetPixels | undefined> {
  return (await db()).get(kind, key);
}

export async function deleteAsset(kind: AssetKind, key: string): Promise<void> {
  await (await db()).delete(kind, key);
}

function register(kind: AssetKind, a: AssetPixels): Promise<null> {
  // The engine takes its own copy; keep ours.
  const data = a.data.slice(0);
  return kind === "pattern"
    ? engine().call("register-pattern", { key: a.key, width: a.width, height: a.height, rgba: data }, [data])
    : engine().call("register-brush-tip", { key: a.key, width: a.width, height: a.height, coverage: data }, [data]);
}

const NAMES: Record<AssetKind, string> = { "brush-tip": "brush tip", pattern: "pattern" };

/** Registers `key` with the engine unless it already holds it. */
export async function ensureAsset(kind: AssetKind, key: string): Promise<void> {
  if (await engine().call("has-asset", { kind, key })) return;
  const a = await getAsset(kind, key);
  if (!a) throw new Error(`The ${NAMES[kind]} this needs is no longer stored in this browser.`);
  await register(kind, a);
}

/** The tips and patterns a command uses. */
export function assetsOf(cmd: Command): [AssetKind, string][] {
  const out: [AssetKind, string][] = [];
  switch (cmd.cmd) {
    case "stroke-begin": {
      const p = cmd.params;
      if (p.tip.sampled) out.push(["brush-tip", p.tip.sampled]);
      if (p.dual?.tip.sampled) out.push(["brush-tip", p.dual.tip.sampled]);
      if (p.texture) out.push(["pattern", p.texture.pattern]);
      if (p.kind.type === "pattern-stamp") out.push(["pattern", p.kind.pattern]);
      break;
    }
    case "fill":
    case "bucket-fill":
      if (cmd.source.type === "pattern") out.push(["pattern", cmd.source.id]);
      break;
    case "preview-set":
      if (cmd.command) out.push(...assetsOf(cmd.command));
      break;
  }
  return out;
}

/**
 * Makes sure the engine holds everything `cmd` uses. Null when it uses
 * nothing, so that callers send other commands without yielding first.
 */
export function ensureAssets(cmd: Command): Promise<void> | null {
  const needs = assetsOf(cmd);
  if (needs.length === 0) return null;
  return (async () => {
    for (const [kind, key] of needs) await ensureAsset(kind, key);
  })();
}
