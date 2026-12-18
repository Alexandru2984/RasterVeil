import { Check as CheckIcon, X } from "lucide-react";
import { useEffect, useRef } from "react";
import { WARP_LABELS } from "../lib/textRuns";
import { useTools } from "../state/tools";
import { useUi } from "../state/ui";
import {
  cancelText,
  commitText,
  patchSessionStyle,
  setSessionPath,
  setSessionSelection,
  setSessionText,
  useTextEdit,
} from "../tools/vector";
import type { ToolContext } from "../tools/types";
import { Check, NumberInput } from "../ui/controls";

/**
 * Floating text entry for the Type tool. The engine renders the real
 * result on the canvas as you type (live preview); this box is the input.
 * Selecting text inside the box scopes Character panel edits to that range.
 */
export function TextEditor({ ctxFactory }: { ctxFactory: () => ToolContext | null }) {
  const session = useTextEdit((s) => s.session);
  const foreground = useTools((s) => s.foreground);
  const ref = useRef<HTMLTextAreaElement>(null);
  const prevFg = useRef(foreground);

  useEffect(() => {
    if (session) ref.current?.focus();
    // Focus once per session.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [session?.preview]);

  // Track selection changes inside the textarea reliably across keyboard, mouse, and programmatic selection.
  const active = session !== null;
  useEffect(() => {
    if (!active) return;
    const onSelChange = () => {
      const el = ref.current;
      if (el && document.activeElement === el) {
        setSessionSelection(el.selectionStart ?? 0, el.selectionEnd ?? 0);
      }
    };
    document.addEventListener("selectionchange", onSelChange);
    return () => document.removeEventListener("selectionchange", onSelChange);
  }, [active]);

  // Changing the foreground color while creating new text updates the text color.
  useEffect(() => {
    if (prevFg.current === foreground) return;
    prevFg.current = foreground;
    const s = useTextEdit.getState().session;
    if (s && s.layer === null) patchSessionStyle({ color: foreground });
  }, [foreground]);

  if (!session) return null;
  const ctx = ctxFactory();
  if (!ctx || ctx.doc !== session.doc) return null;
  const at = ctx.toScreen(session.origin);
  const top = Math.min(Math.max(8, at.y - 96), Math.max(8, ctx.height - 156));
  const left = Math.min(Math.max(8, at.x), Math.max(8, ctx.width - 316));
  const selected = Math.max(0, session.selEnd - session.selStart);
  const kindLabel = session.path ? "Text on a path" : session.boxWidth !== null ? "Paragraph text" : "Point text";

  const syncSelection = (el: HTMLTextAreaElement) => {
    setSessionSelection(el.selectionStart ?? 0, el.selectionEnd ?? 0);
  };

  return (
    <div
      className="absolute z-10 w-76 rounded-md border border-line bg-panel/95 p-2 shadow-xl"
      style={{ left, top }}
      onPointerDown={(e) => e.stopPropagation()}
    >
      <textarea
        ref={ref}
        aria-label="Text"
        value={session.text}
        rows={2}
        placeholder="Type text…"
        onChange={(e) => {
          setSessionText(e.currentTarget.value);
          syncSelection(e.currentTarget);
        }}
        onSelect={(e) => syncSelection(e.currentTarget)}
        onKeyUp={(e) => syncSelection(e.currentTarget)}
        onMouseUp={(e) => syncSelection(e.currentTarget)}
        onKeyDown={(e) => {
          e.stopPropagation();
          if (e.key === "Enter" && (e.ctrlKey || e.metaKey)) {
            e.preventDefault();
            void commitText();
          } else if (e.key === "Escape") {
            e.preventDefault();
            void cancelText();
          }
        }}
        className="block w-full resize-y rounded border border-line bg-input px-2 py-1 text-sm text-fg outline-none focus:border-accent"
      />
      {session.path && (
        <div className="mt-1.5 flex flex-wrap items-center gap-2 text-[11px] text-muted">
          <label className="flex items-center gap-1">
            Offset
            <NumberInput
              ariaLabel="Path offset"
              className="w-16"
              value={session.path.offset}
              min={-100000}
              max={100000}
              step={5}
              decimals={0}
              unit="px"
              onChange={(offset) => session.path && setSessionPath({ ...session.path, offset })}
            />
          </label>
          <Check
            label="Flip"
            checked={session.path.flip}
            onChange={(flip) => session.path && setSessionPath({ ...session.path, flip })}
          />
          <button
            type="button"
            className="ml-auto rounded px-1.5 py-0.5 text-[10px] text-muted hover:bg-hover hover:text-fg"
            onClick={() => setSessionPath(null)}
          >
            Release
          </button>
        </div>
      )}
      <div className="mt-1.5 flex items-center justify-between gap-2 text-[10px] text-muted">
        <span className="truncate">
          {selected > 0 ? `${selected} ${selected === 1 ? "char" : "chars"} selected` : kindLabel} · Ctrl+Enter
        </span>
        <span className="flex shrink-0 items-center gap-1">
          {!session.path && (
            <button
              type="button"
              className="rounded border border-line px-1.5 py-0.5 text-[10px] text-fg hover:bg-hover"
              onClick={() => useUi.getState().openDialog({ kind: "warp-text" })}
              title="Warp Text"
            >
              {session.warp ? WARP_LABELS[session.warp.style] : "Warp…"}
            </button>
          )}
          <button type="button" aria-label="Cancel text" className="rounded p-1 hover:bg-hover" onClick={() => void cancelText()}>
            <X size={13} />
          </button>
          <button type="button" aria-label="Commit text" className="rounded bg-accent p-1 text-white hover:bg-accent-hover" onClick={() => void commitText()}>
            <CheckIcon size={13} />
          </button>
        </span>
      </div>
    </div>
  );
}
