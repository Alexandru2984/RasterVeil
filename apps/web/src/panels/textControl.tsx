// Shared state/editing controller for Character, Paragraph, Properties and Options bar.

import type { Command, FaceInfo, LayerInfo, LayerTextInfo, TextPath, TextStyle } from "@rasterveil/wasm-bridge";
import { useEffect, useRef, useState } from "react";
import { engine } from "../engine/client";
import { loadUserFont, useFonts } from "../lib/fonts";
import { applyStylePatch, normalizeStyle, styleAt, type TextStylePatch } from "../lib/textRuns";
import { Preview, run } from "../state/actions";
import { layerById, useActiveDoc } from "../state/docs";
import { useTools } from "../state/tools";
import {
  patchSessionStyle,
  setSessionBox,
  setSessionPath,
  syncToolOptionsFromStyle,
  textStyle,
  useTextEdit,
} from "../tools/vector";
import { Select } from "../ui/controls";

/** Live preview runner for panel controls: coalesces rapid edits into one undo step. */
export function useLiveEdit(label: string) {
  const ref = useRef<Preview | null>(null);
  const timer = useRef<ReturnType<typeof setTimeout> | null>(null);
  useEffect(
    () => () => {
      void ref.current?.commit();
    },
    [],
  );
  return (cmd: Command, final: boolean) => {
    if (timer.current) clearTimeout(timer.current);
    // Discrete one-shot change with no drag preview open: run directly
    // instead of opening a 3-step preview session that can race with the next click.
    if (final && !ref.current) {
      void run(cmd);
      return;
    }
    if (!ref.current) {
      const p = new Preview(label);
      ref.current = p;
      void p.begin().then((ok) => ok && p.update(cmd));
    } else ref.current.update(cmd);
    if (final) {
      timer.current = setTimeout(() => {
        const p = ref.current;
        ref.current = null;
        void p?.commit();
      }, 0);
    }
  };
}

export interface ActiveTextControl {
  /** Editing live text session, selected text layer, or tool defaults. */
  mode: "session" | "layer" | "defaults";
  style: TextStyle;
  layer: LayerInfo | null;
  textInfo: LayerTextInfo | null;
  /** Number of UTF-16 characters selected inside the active TextEditor session (0 if none). */
  selectionCount: number;
  applyStyle: (patch: TextStylePatch, final?: boolean) => void;
  editBox: (boxWidth: number | null, boxHeight: number | null) => void;
  editPath: (path: TextPath | null, final?: boolean) => void;
}

export function useActiveText(): ActiveTextControl {
  const d = useActiveDoc();
  const session = useTextEdit((s) => s.session);
  const toolText = useTools((s) => s.options.text);
  const foreground = useTools((s) => s.foreground);
  const live = useLiveEdit("Edit Type");

  const activeSession = session && d && session.doc === d.id ? session : null;
  const activeLayer = !activeSession && d ? layerById(d.info, d.info.activeLayer) : null;
  const textLayer = activeLayer && activeLayer.kind === "text" && activeLayer.text ? activeLayer : null;

  // Keep a local draft of the active text layer's style+runs during rapid slider drags
  // so consecutive preview updates build on the latest values instead of stale props.
  const draftKey = textLayer ? `${d?.id}:${textLayer.id}:${textLayer.revision}` : "";
  const draftRef = useRef<{ key: string; style: TextStyle; runs: LayerTextInfo["runs"] }>({
    key: "",
    style: textStyle(foreground),
    runs: [],
  });
  if (textLayer?.text && draftRef.current.key !== draftKey) {
    const base = normalizeStyle(textLayer.text.style);
    draftRef.current = {
      key: draftKey,
      style: base,
      runs: textLayer.text.runs ?? [],
    };
  }

  if (activeSession) {
    const previewLayer =
      activeSession.layer !== null
        ? layerById(d!.info, activeSession.layer)
        : layerById(d!.info, d!.info.activeLayer);
    const layout = previewLayer?.kind === "text" ? (previewLayer.text?.layout ?? null) : null;
    const displayStyle = styleAt(activeSession.text, activeSession.style, activeSession.runs, activeSession.selStart);
    const textInfo: LayerTextInfo = {
      text: activeSession.text,
      style: activeSession.style,
      origin: [activeSession.origin.x, activeSession.origin.y],
      boxWidth: activeSession.boxWidth,
      boxHeight: activeSession.boxHeight,
      runs: activeSession.runs,
      path: activeSession.path,
      warp: activeSession.warp,
      layout,
    };
    return {
      mode: "session",
      style: displayStyle,
      layer: activeSession.layer !== null ? layerById(d!.info, activeSession.layer) : null,
      textInfo,
      selectionCount: Math.max(0, activeSession.selEnd - activeSession.selStart),
      applyStyle: (patch) => patchSessionStyle(patch),
      editBox: (w, h) => setSessionBox(w, h),
      editPath: (p) => setSessionPath(p),
    };
  }

  if (textLayer?.text) {
    const t = textLayer.text;
    const base = draftRef.current.style;
    return {
      mode: "layer",
      style: base,
      layer: textLayer,
      textInfo: t,
      selectionCount: 0,
      applyStyle: (patch, final = true) => {
        const next = applyStylePatch(t.text, draftRef.current.style, draftRef.current.runs, patch, null);
        draftRef.current = { key: draftKey, style: next.style, runs: next.runs };
        syncToolOptionsFromStyle(next.style);
        live({ cmd: "edit-text", id: textLayer.id, style: next.style, runs: next.runs }, final);
      },
      editBox: (boxWidth, boxHeight) => {
        void run({
          cmd: "edit-text",
          id: textLayer.id,
          box_width: boxWidth,
          box_height: boxWidth === null ? null : boxHeight,
          label: boxWidth === null ? "Convert to Point Text" : "Paragraph Box",
        });
      },
      editPath: (path, final = true) => {
        live(
          {
            cmd: "edit-text",
            id: textLayer.id,
            path,
            label: path === null ? "Release Text from Path" : "Text on a Path",
          },
          final,
        );
      },
    };
  }

  // Tool defaults (no active text layer or session).
  const defaultStyle = textStyle(foreground);
  // Referencing toolText ensures reactive updates when tool options change.
  void toolText;
  return {
    mode: "defaults",
    style: defaultStyle,
    layer: null,
    textInfo: null,
    selectionCount: 0,
    applyStyle: (patch, final = true) => {
      if (patch.color) {
        if (final) useTools.getState().setForeground(patch.color);
        else useTools.setState({ foreground: patch.color });
      }
      const next = applyStylePatch("", defaultStyle, [], patch, null).style;
      syncToolOptionsFromStyle(next);
    },
    editBox: () => undefined,
    editPath: () => undefined,
  };
}

/** Font family dropdown with local TTF/OTF/TTC loader, shared by Options bar and Character panel. */
export function FontPicker({
  value,
  onChange,
  compact = false,
}: {
  value: string;
  onChange: (family: string) => void;
  compact?: boolean;
}) {
  const revision = useFonts((s) => s.revision);
  const [faces, setFaces] = useState<FaceInfo[]>([]);
  useEffect(() => {
    void engine()
      .call("fonts", {})
      .then(setFaces)
      .catch(() => setFaces([]));
  }, [revision]);
  const families = [...new Set(faces.map((f) => f.family))].sort();
  if (!families.includes(value)) families.unshift(value);
  return (
    <span className="flex min-w-0 items-center gap-1">
      <Select
        ariaLabel="Font family"
        value={value}
        onChange={onChange}
        options={families.map((f) => [f, f] as const)}
        className={compact ? "w-36" : "min-w-0 flex-1"}
      />
      <label
        className="shrink-0 cursor-pointer rounded px-1.5 py-0.5 text-[11px] text-muted hover:bg-hover hover:text-fg"
        title="Load a TTF/OTF font from your computer for this session"
      >
        Load font…
        <input
          type="file"
          accept=".ttf,.otf,.ttc,font/ttf,font/otf,font/collection"
          className="sr-only"
          onChange={(e) => {
            const f = e.currentTarget.files?.[0];
            e.currentTarget.value = "";
            if (f)
              void loadUserFont(f).then((fam) => {
                if (fam) onChange(fam);
              });
          }}
        />
      </label>
    </span>
  );
}
