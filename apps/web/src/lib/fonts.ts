import { create } from "zustand";
import { engine } from "../engine/client";
import { notifyError, useUi } from "../state/ui";

const BUNDLED = ["Roboto-Regular", "Roboto-Bold", "Roboto-Italic", "Roboto-BoldItalic", "Lato-Regular", "Lato-Bold", "Lato-Italic", "Lato-BoldItalic"];

/** Bumped whenever the engine's font set changes (font pickers re-query). */
export const useFonts = create<{ revision: number; loading: boolean }>(() => ({ revision: 0, loading: false }));

let bundled: Promise<void> | null = null;

/** Registers the bundled fonts once; text layers re-render when they arrive. */
export function loadBundledFonts(): Promise<void> {
  bundled ??= (async () => {
    useFonts.setState({ loading: true });
    // Regular weights first so default text renders as early as possible.
    for (const name of BUNDLED) {
      try {
        const res = await fetch(`/fonts/${name}.ttf`);
        if (!res.ok) throw new Error(`HTTP ${res.status}`);
        const bytes = await res.arrayBuffer();
        await engine().call("register-font", { bytes }, [bytes]);
        useFonts.setState((s) => ({ revision: s.revision + 1 }));
      } catch (e) {
        console.warn(`font ${name} failed to load`, e);
      }
    }
    useFonts.setState({ loading: false });
  })();
  return bundled;
}

const MAX_FONT = 32 * 1024 * 1024;

/** Registers a user-provided TTF/OTF/TTC for this session (not uploaded anywhere). */
export async function loadUserFont(file: File): Promise<string | null> {
  if (file.size > MAX_FONT) {
    notifyError(new Error("Font files larger than 32 MB are not supported."));
    return null;
  }
  try {
    const bytes = await file.arrayBuffer();
    const faces = await engine().call("register-font", { bytes }, [bytes]);
    useFonts.setState((s) => ({ revision: s.revision + 1 }));
    const family = faces[0]?.family ?? null;
    useUi.getState().notify("success", family ? `Loaded font “${family}” for this session.` : "Font loaded.");
    return family;
  } catch (e) {
    notifyError(e, `Could not load ${file.name}`);
    return null;
  }
}
