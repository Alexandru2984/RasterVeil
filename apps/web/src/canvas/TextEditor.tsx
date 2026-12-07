import { Check as CheckIcon, X } from "lucide-react";
import { useEffect, useRef } from "react";
import { useTools } from "../state/tools";
import { cancelText, commitText, setSessionText, updateTextPreview, useTextEdit } from "../tools/vector";
import type { ToolContext } from "../tools/types";

/**
 * Floating text entry for the Type tool. The engine renders the real
 * result on the canvas as you type (live preview); this box is the input.
 */
export function TextEditor({ ctxFactory }: { ctxFactory: () => ToolContext | null }) {
  const session = useTextEdit((s) => s.session);
  const options = useTools((s) => s.options.text);
  const foreground = useTools((s) => s.foreground);
  const ref = useRef<HTMLTextAreaElement>(null);

  useEffect(() => {
    if (session) ref.current?.focus();
    // Focus once per session.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [session?.preview]);

  // Option and color changes restyle the text being edited.
  useEffect(() => {
    updateTextPreview();
  }, [options]);
  useEffect(() => {
    const s = useTextEdit.getState().session;
    if (s && s.layer === null) {
      s.color = foreground;
      updateTextPreview();
    }
  }, [foreground]);

  if (!session) return null;
  const ctx = ctxFactory();
  if (!ctx || ctx.doc !== session.doc) return null;
  const at = ctx.toScreen(session.origin);
  const top = Math.min(Math.max(8, at.y - 74), ctx.height - 120);
  const left = Math.min(Math.max(8, at.x), ctx.width - 300);
  return (
    <div className="absolute z-10 w-72 rounded-md border border-line bg-panel/95 p-2 shadow-xl" style={{ left, top }} onPointerDown={(e) => e.stopPropagation()}>
      <textarea
        ref={ref}
        aria-label="Text"
        value={session.text}
        rows={2}
        placeholder="Type text…"
        onChange={(e) => setSessionText(e.currentTarget.value)}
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
      <div className="mt-1.5 flex items-center justify-between text-[10px] text-muted">
        <span>
          {session.layer === null ? "New text layer" : "Editing text"} · Ctrl+Enter to commit
        </span>
        <span className="flex gap-1">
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
