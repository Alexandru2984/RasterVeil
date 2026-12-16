import { useState } from "react";
import { runOn } from "../state/actions";
import { activeDoc } from "../state/docs";
import { useUi } from "../state/ui";
import { useCompsUi } from "../panels/LayerCompsPanel";
import { Button, Check, Dialog, Field } from "../ui/controls";

/** New Layer Comp (without `comp`) and Layer Comp Options. */
export function LayerCompDialog({ comp }: { comp?: number }) {
  const d = activeDoc();
  const close = useUi((s) => s.closeDialog);
  const existing = d?.info.layerComps.find((c) => c.id === comp) ?? null;
  const [name, setName] = useState(() => {
    if (existing) return existing.name;
    const used = new Set(d?.info.layerComps.map((c) => c.name));
    let n = 1;
    while (used.has(`Layer Comp ${n}`)) n++;
    return `Layer Comp ${n}`;
  });
  const [visibility, setVisibility] = useState(existing?.visibility ?? true);
  const [position, setPosition] = useState(existing?.position ?? true);
  const [appearance, setAppearance] = useState(existing?.appearance ?? true);
  const [comment, setComment] = useState(existing?.comment ?? "");
  if (!d || (comp !== undefined && !existing)) return null;
  const ok = () => {
    if (!name.trim()) return;
    close();
    const props = { name: name.trim(), comment, visibility, position, appearance };
    if (existing) void runOn(d.id, { cmd: "set-layer-comp", comp: existing.id, ...props });
    else
      void runOn(d.id, { cmd: "new-layer-comp", ...props }).then((r) => {
        if (r && typeof r.value === "number") useCompsUi.getState().select(d.id, r.value);
      });
  };
  return (
    <Dialog
      open
      onClose={close}
      title={existing ? "Layer Comp Options" : "New Layer Comp"}
      footer={
        <>
          <Button onClick={close}>Cancel</Button>
          <Button variant="primary" disabled={!name.trim()} onClick={ok}>
            OK
          </Button>
        </>
      }
    >
      <div className="grid gap-3">
        <Field label="Name">
          <input
            autoFocus
            aria-label="Name"
            value={name}
            maxLength={255}
            onChange={(e) => setName(e.currentTarget.value)}
            onKeyDown={(e) => {
              e.stopPropagation();
              if (e.key === "Enter") ok();
            }}
            className="h-6 w-56 rounded border border-line bg-input px-1.5 text-xs text-fg outline-none focus:border-accent"
          />
        </Field>
        <div className="grid gap-1">
          <span className="text-[11px] text-muted">Apply to layers:</span>
          <Check label="Visibility" checked={visibility} onChange={setVisibility} />
          <Check label="Position" checked={position} onChange={setPosition} />
          <Check label="Appearance (opacity, blend mode, layer style)" checked={appearance} onChange={setAppearance} />
        </div>
        <Field label="Comment">
          <textarea
            aria-label="Comment"
            value={comment}
            maxLength={4000}
            rows={3}
            onChange={(e) => setComment(e.currentTarget.value)}
            onKeyDown={(e) => e.stopPropagation()}
            className="w-56 rounded border border-line bg-input px-1.5 py-1 text-xs text-fg outline-none focus:border-accent"
          />
        </Field>
        {!existing && <p className="text-[11px] text-muted">Records the current state of every layer.</p>}
      </div>
    </Dialog>
  );
}
