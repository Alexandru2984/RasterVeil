// Warp Text dialog: 15 envelope styles with live preview on the canvas.

import { WARP_STYLES, type Command, type TextWarp, type WarpStyle } from "@rasterveil/wasm-bridge";
import { useEffect, useRef, useState } from "react";
import { WARP_LABELS } from "../lib/textRuns";
import { layerById, useActiveDoc } from "../state/docs";
import { useUi } from "../state/ui";
import { setSessionWarp, useTextEdit } from "../tools/vector";
import { Dialog, Field, percent, Segmented, Select, Slider } from "../ui/controls";
import { PreviewFooter, useDialogPreview } from "./EffectDialogs";

const close = () => useUi.getState().closeDialog();

type Choice = "none" | WarpStyle;

const STYLE_OPTIONS: [Choice, string][] = [
  ["none", "None"],
  ...WARP_STYLES.map((s): [Choice, string] => [s, WARP_LABELS[s]]),
];

function WarpControls({
  choice,
  warp,
  onChoice,
  onChange,
}: {
  choice: Choice;
  warp: TextWarp;
  onChoice: (c: Choice) => void;
  onChange: (w: TextWarp) => void;
}) {
  const off = choice === "none";
  return (
    <div className="grid gap-3">
      <Field label="Style">
        <Select<Choice> ariaLabel="Warp style" value={choice} onChange={onChoice} options={STYLE_OPTIONS} className="w-44" />
      </Field>
      <Field label="Orientation">
        <Segmented
          ariaLabel="Warp orientation"
          value={warp.vertical ? "vertical" : "horizontal"}
          onChange={(v) => !off && onChange({ ...warp, vertical: v === "vertical" })}
          options={[
            { value: "horizontal", label: "Horizontal" },
            { value: "vertical", label: "Vertical" },
          ]}
        />
      </Field>
      <Slider
        label="Bend"
        disabled={off}
        value={warp.bend}
        min={-1}
        max={1}
        step={0.01}
        display={percent}
        unit="%"
        onChange={(bend) => onChange({ ...warp, bend })}
      />
      <Slider
        label="Horizontal Distortion"
        disabled={off}
        value={warp.horizontal_distortion}
        min={-1}
        max={1}
        step={0.01}
        display={percent}
        unit="%"
        onChange={(horizontal_distortion) => onChange({ ...warp, horizontal_distortion })}
      />
      <Slider
        label="Vertical Distortion"
        disabled={off}
        value={warp.vertical_distortion}
        min={-1}
        max={1}
        step={0.01}
        display={percent}
        unit="%"
        onChange={(vertical_distortion) => onChange({ ...warp, vertical_distortion })}
      />
    </div>
  );
}

const DEFAULT_WARP: TextWarp = {
  style: "arc",
  vertical: false,
  bend: 0.5,
  horizontal_distortion: 0,
  vertical_distortion: 0,
};

function LayerWarpDialog({ layerId, initial }: { layerId: number; initial: TextWarp | null }) {
  const [choice, setChoice] = useState<Choice>(initial?.style ?? "none");
  const [warp, setWarp] = useState<TextWarp>(initial ?? DEFAULT_WARP);
  const [preview, setPreview] = useState(true);

  const value: TextWarp | null = choice === "none" ? null : { ...warp, style: choice };
  const cmd: Command = { cmd: "edit-text", id: layerId, warp: value, label: "Warp Text" };
  const p = useDialogPreview("Warp Text", cmd, preview);

  const onChoice = (c: Choice) => {
    if (c !== "none" && choice === "none" && warp.bend === 0 && warp.horizontal_distortion === 0 && warp.vertical_distortion === 0) {
      setWarp({ ...warp, style: c, bend: 0.5 });
    } else if (c !== "none") {
      setWarp({ ...warp, style: c });
    }
    setChoice(c);
  };

  return (
    <Dialog
      open
      modal={false}
      onClose={() => void p.cancel()}
      title="Warp Text"
      width="w-80"
      footer={<PreviewFooter onCancel={() => void p.cancel()} onApply={() => void p.apply()} preview={preview} setPreview={setPreview} />}
    >
      <WarpControls choice={choice} warp={warp} onChoice={onChoice} onChange={setWarp} />
    </Dialog>
  );
}

/** Warp dialog when editing inside an active TextEditor session (already owns the preview). */
function SessionWarpDialog({ initial }: { initial: TextWarp | null }) {
  const saved = useRef<TextWarp | null>(initial);
  const [choice, setChoice] = useState<Choice>(initial?.style ?? "none");
  const [warp, setWarp] = useState<TextWarp>(initial ?? DEFAULT_WARP);
  const [preview, setPreview] = useState(true);
  const committed = useRef(false);

  const buildValue = (): TextWarp | null => (choice === "none" ? null : { ...warp, style: choice });

  useEffect(() => {
    const next: TextWarp | null = choice === "none" ? null : { style: choice, vertical: warp.vertical, bend: warp.bend, horizontal_distortion: warp.horizontal_distortion, vertical_distortion: warp.vertical_distortion };
    setSessionWarp(preview ? next : saved.current);
  }, [preview, choice, warp.vertical, warp.bend, warp.horizontal_distortion, warp.vertical_distortion]);

  useEffect(
    () => () => {
      if (!committed.current) setSessionWarp(saved.current);
    },
    [],
  );

  const onChoice = (c: Choice) => {
    if (c !== "none" && choice === "none" && warp.bend === 0 && warp.horizontal_distortion === 0 && warp.vertical_distortion === 0) {
      setWarp({ ...warp, style: c, bend: 0.5 });
    } else if (c !== "none") {
      setWarp({ ...warp, style: c });
    }
    setChoice(c);
  };

  const apply = () => {
    committed.current = true;
    setSessionWarp(buildValue());
    close();
  };

  const cancel = () => {
    committed.current = true;
    setSessionWarp(saved.current);
    close();
  };

  return (
    <Dialog
      open
      modal={false}
      onClose={cancel}
      title="Warp Text"
      width="w-80"
      footer={<PreviewFooter onCancel={cancel} onApply={apply} preview={preview} setPreview={setPreview} />}
    >
      <WarpControls choice={choice} warp={warp} onChoice={onChoice} onChange={setWarp} />
    </Dialog>
  );
}

export function WarpTextDialog({ layer }: { layer?: number }) {
  const d = useActiveDoc();
  const session = useTextEdit((s) => s.session);
  if (session && d && session.doc === d.id) {
    return <SessionWarpDialog initial={session.warp} />;
  }
  const targetId = layer ?? d?.info.activeLayer ?? null;
  const l = d && targetId !== null ? layerById(d.info, targetId) : null;
  if (!l || l.kind !== "text" || !l.text || l.text.path) return null;
  return <LayerWarpDialog layerId={l.id} initial={l.text.warp ?? null} />;
}
