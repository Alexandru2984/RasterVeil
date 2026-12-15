// View ▸ Proof Setup, Proof Colors and Gamut Warning. The CMYK profile is
// loaded by the user (none is built in) and kept in IndexedDB; the intent
// is a preference. Proof Colors and Gamut Warning are per document.

import type { ProofIntent } from "@rasterveil/wasm-bridge";
import { create } from "zustand";
import { persist } from "zustand/middleware";
import { engine } from "../engine/client";
import { deleteProofProfile, getProofProfile, putProofProfile } from "../storage/proof";
import { useDocs, type DocEntry } from "./docs";
import { notifyError } from "./ui";

/** Larger files are not ICC profiles worth loading (the engine also bounds them). */
const MAX_PROFILE_BYTES = 4 << 20;

interface ProofState {
  /** The loaded CMYK profile's description and file name; null without one. */
  profile: { description: string; file: string } | null;
  /** Intent of proofs, CMYK readouts and CMYK exports. */
  intent: ProofIntent;
  set: (p: Partial<Pick<ProofState, "profile" | "intent">>) => void;
}

export const useProof = create<ProofState>()(
  persist(
    (set) => ({
      profile: null,
      intent: "relative-colorimetric",
      set: (p) => set(p),
    }),
    { name: "rasterveil-proof", partialize: (s) => ({ intent: s.intent }) },
  ),
);

export const INTENTS: readonly (readonly [ProofIntent, string])[] = [
  ["perceptual", "Perceptual"],
  ["relative-colorimetric", "Relative Colorimetric"],
  ["saturation", "Saturation"],
];

/** Records a document's proof view and sends it to the engine. The store
 *  changes first, so quick toggles build on each other; the worker applies
 *  the calls in order. A failure restores the previous view. */
export async function setDocProof(d: DocEntry, colors: boolean, gamut: boolean): Promise<void> {
  const docs = useDocs.getState();
  const before = docs.docs[d.id]?.proof ?? d.proof;
  docs.patch(d.id, { proof: { colors, gamut } });
  try {
    await engine().call("set-proof", { doc: d.id, view: { colors, gamut, intent: useProof.getState().intent } });
  } catch (e) {
    useDocs.getState().patch(d.id, { proof: before });
    notifyError(e, "Could not show the proof");
  }
}

async function resendAll(): Promise<void> {
  for (const d of Object.values(useDocs.getState().docs)) {
    if (d.proof.colors || d.proof.gamut) await setDocProof(d, d.proof.colors, d.proof.gamut);
  }
}

export async function setProofIntent(intent: ProofIntent): Promise<void> {
  useProof.getState().set({ intent });
  await resendAll();
}

/** Loads a CMYK profile file, keeps it on this device and re-proofs open documents. */
export async function loadProofProfile(file: File): Promise<void> {
  try {
    if (file.size > MAX_PROFILE_BYTES) throw new Error("The file is too large for a color profile.");
    const bytes = await file.arrayBuffer();
    const description = await engine().call("set-proof-profile", { bytes: bytes.slice(0) });
    useProof.getState().set({ profile: { description, file: file.name } });
    await putProofProfile(file.name, bytes);
    await resendAll();
  } catch (e) {
    notifyError(e, "Could not load the profile");
  }
}

/** Forgets the profile; every proof is turned off. */
export async function clearProofProfile(): Promise<void> {
  try {
    await engine().call("clear-proof-profile", {});
    await deleteProofProfile();
  } catch (e) {
    notifyError(e, "Could not remove the profile");
  }
  useProof.getState().set({ profile: null });
  const docs = useDocs.getState();
  for (const d of Object.values(docs.docs)) docs.patch(d.id, { proof: { colors: false, gamut: false } });
}

/** Gives the engine the profile kept from an earlier visit. */
export async function restoreProofProfile(): Promise<void> {
  try {
    const p = await getProofProfile();
    if (!p) return;
    const description = await engine().call("set-proof-profile", { bytes: p.bytes.slice(0) });
    useProof.getState().set({ profile: { description, file: p.name } });
  } catch (e) {
    // A stored profile the engine no longer reads is dropped.
    console.warn("RasterVeil: the stored CMYK profile could not be loaded", e);
    await deleteProofProfile().catch(() => undefined);
  }
}
