// The CMYK profile of View ▸ Proof Setup, kept on this device so proofs
// and CMYK exports work again after a reload. It never leaves the browser.

import { openDB, type DBSchema, type IDBPDatabase } from "idb";

export interface StoredProfile {
  key: "cmyk";
  /** The file name it was loaded from. */
  name: string;
  bytes: ArrayBuffer;
}

interface Schema extends DBSchema {
  profiles: { key: string; value: StoredProfile };
}

let dbPromise: Promise<IDBPDatabase<Schema>> | null = null;

function db(): Promise<IDBPDatabase<Schema>> {
  dbPromise ??= openDB<Schema>("rasterveil-proof", 1, {
    upgrade(d) {
      d.createObjectStore("profiles", { keyPath: "key" });
    },
  });
  return dbPromise;
}

export async function putProofProfile(name: string, bytes: ArrayBuffer): Promise<void> {
  await (await db()).put("profiles", { key: "cmyk", name, bytes });
}

export async function getProofProfile(): Promise<StoredProfile | undefined> {
  return (await db()).get("profiles", "cmyk");
}

export async function deleteProofProfile(): Promise<void> {
  await (await db()).delete("profiles", "cmyk");
}
