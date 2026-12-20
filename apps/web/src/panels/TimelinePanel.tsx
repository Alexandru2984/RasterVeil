// Window ▸ Timeline: frame animation dock at the bottom of the workspace.

import type { TimelineFrameInfo } from "@rasterveil/wasm-bridge";
import {
  ArrowLeft,
  ArrowRight,
  CopyPlus,
  Download,
  Film,
  Layers,
  Pause,
  Play,
  RefreshCw,
  SkipBack,
  SkipForward,
  Sparkles,
  Trash2,
  X,
} from "lucide-react";
import { useEffect, useRef, useState } from "react";
import { engine } from "../engine/client";
import { baseName } from "../lib/format";
import { exportImage, run } from "../state/actions";
import { useActiveDoc } from "../state/docs";
import { useUi } from "../state/ui";
import { Button, Check, cx, IconButton, NumberInput, Select } from "../ui/controls";

const DELAY_OPTIONS: readonly (readonly [string, string])[] = [
  ["50", "0.05 s"],
  ["100", "0.1 s"],
  ["200", "0.2 s"],
  ["500", "0.5 s"],
  ["1000", "1.0 s"],
  ["2000", "2.0 s"],
];

const LOOP_OPTIONS: readonly (readonly [string, string])[] = [
  ["0", "Forever"],
  ["1", "Once"],
  ["3", "3 times"],
];

const EMPTY_FRAMES: readonly TimelineFrameInfo[] = [];

export function TimelinePanel() {
  const d = useActiveDoc();
  const togglePanel = useUi((s) => s.togglePanel);
  const [playing, setPlaying] = useState(false);
  const [exporting, setExporting] = useState(false);
  const [tweenOpen, setTweenOpen] = useState(false);
  const [tweenCount, setTweenCount] = useState(2);
  const [tweenOpacity, setTweenOpacity] = useState(true);
  const [tweenPosition, setTweenPosition] = useState(true);
  const [thumbs, setThumbs] = useState<Record<number, string>>({});
  const thumbsRef = useRef<Record<number, string>>({});
  const loopRunRef = useRef(0);

  const docId = d?.id ?? null;
  const tl = d?.info.timeline ?? null;
  const frames = tl?.frames ?? EMPTY_FRAMES;
  const activeId = tl?.activeFrame ?? null;
  const activeIdx = activeId === null ? -1 : frames.findIndex((f) => f.id === activeId);
  const idle = d?.info.session === "none";
  const rev = d ? `${d.id}:${d.info.history.cursor}:${d.info.timelineRevision}:${activeId}` : "";

  // Revoke cached thumbnails on document switch or unmount.
  useEffect(() => {
    setPlaying(false);
    setTweenOpen(false);
    for (const url of Object.values(thumbsRef.current)) URL.revokeObjectURL(url);
    thumbsRef.current = {};
    setThumbs({});
  }, [docId]);

  useEffect(
    () => () => {
      for (const url of Object.values(thumbsRef.current)) URL.revokeObjectURL(url);
      thumbsRef.current = {};
    },
    [],
  );

  // Refresh the active frame's thumbnail after edits or frame switches.
  useEffect(() => {
    if (docId === null || activeId === null) return;
    let cancelled = false;
    const t = setTimeout(() => {
      engine()
        .call("thumbnail-png", { doc: docId, size: 96 })
        .then((png) => {
          if (cancelled) return;
          const url = URL.createObjectURL(new Blob([png], { type: "image/png" }));
          const prev = thumbsRef.current[activeId];
          if (prev) URL.revokeObjectURL(prev);
          thumbsRef.current = { ...thumbsRef.current, [activeId]: url };
          setThumbs(thumbsRef.current);
        })
        .catch(() => undefined);
    }, 80);
    return () => {
      cancelled = true;
      clearTimeout(t);
    };
  }, [docId, activeId, rev]);

  // Frame playback loop respecting per-frame delayMs and loopCount.
  useEffect(() => {
    if (!playing || docId === null || frames.length < 2) {
      if (playing && frames.length < 2) setPlaying(false);
      return;
    }
    const idx = activeIdx >= 0 ? activeIdx : 0;
    const cur = frames[idx]!;
    const delay = Math.max(20, cur.delayMs);
    let cancelled = false;
    const timer = setTimeout(() => {
      if (cancelled) return;
      const nextIdx = idx + 1;
      if (nextIdx >= frames.length) {
        const loopCount = tl?.loopCount ?? 0;
        loopRunRef.current += 1;
        if (loopCount > 0 && loopRunRef.current >= loopCount) {
          setPlaying(false);
          return;
        }
        const first = frames[0];
        if (first) void run({ cmd: "timeline-select-frame", frame: first.id });
      } else {
        const next = frames[nextIdx];
        if (next) void run({ cmd: "timeline-select-frame", frame: next.id });
      }
    }, delay);
    return () => {
      cancelled = true;
      clearTimeout(timer);
    };
  }, [playing, docId, activeIdx, frames, tl?.loopCount]);

  if (!d || !tl) {
    return (
      <section aria-label="Timeline" data-panel="timeline" className="flex h-36 shrink-0 flex-col border-t border-line bg-panel">
        <div className="flex h-7 items-center justify-between border-b border-line px-2 text-xs font-medium">
          <span className="flex items-center gap-1.5">
            <Film size={13} className="text-muted" /> Timeline
          </span>
          <IconButton label="Close Timeline" onClick={() => togglePanel("timeline")}>
            <X size={13} />
          </IconButton>
        </div>
        <p className="flex flex-1 items-center justify-center text-xs text-muted">Open or create a document to animate frames.</p>
      </section>
    );
  }

  const selectFrame = (id: number) => {
    setPlaying(false);
    void run({ cmd: "timeline-select-frame", frame: id });
  };

  const togglePlay = () => {
    if (playing) {
      setPlaying(false);
    } else if (frames.length >= 2) {
      loopRunRef.current = 0;
      setPlaying(true);
    }
  };

  const stepFrame = (delta: number) => {
    if (!frames.length) return;
    setPlaying(false);
    const cur = activeIdx >= 0 ? activeIdx : 0;
    const next = frames[(cur + delta + frames.length) % frames.length];
    if (next) void run({ cmd: "timeline-select-frame", frame: next.id });
  };

  const applyTween = () => {
    if (frames.length < 2 || activeIdx < 0) return;
    const from = frames[activeIdx]!;
    const to = frames[activeIdx + 1] ?? frames[activeIdx - 1];
    if (!to) return;
    const [a, b] = activeIdx + 1 < frames.length ? [from.id, to.id] : [to.id, from.id];
    setTweenOpen(false);
    void run({ cmd: "timeline-tween", from: a, to: b, count: tweenCount, opacity: tweenOpacity, position: tweenPosition });
  };

  const exportGif = async () => {
    setPlaying(false);
    setExporting(true);
    await exportImage(d.id, { format: "gif", animated: true }, `${baseName(d.info.name)}.gif`);
    setExporting(false);
  };

  return (
    <section aria-label="Timeline" data-panel="timeline" className="flex h-44 shrink-0 flex-col border-t border-line bg-panel">
      <div className="flex h-8 items-center gap-1 border-b border-line px-2 text-xs">
        <span className="mr-2 flex items-center gap-1.5 font-medium">
          <Film size={13} className="text-muted" /> Timeline
        </span>

        {frames.length > 0 && (
          <>
            <IconButton label="First frame" disabled={!idle || frames.length < 2} onClick={() => frames[0] && selectFrame(frames[0].id)}>
              <SkipBack size={13} />
            </IconButton>
            <IconButton label="Previous frame" disabled={!idle || frames.length < 2} onClick={() => stepFrame(-1)}>
              <ArrowLeft size={13} />
            </IconButton>
            <IconButton label={playing ? "Pause animation" : "Play animation"} disabled={!idle || frames.length < 2} active={playing} onClick={togglePlay}>
              {playing ? <Pause size={13} /> : <Play size={13} />}
            </IconButton>
            <IconButton label="Next frame" disabled={!idle || frames.length < 2} onClick={() => stepFrame(1)}>
              <SkipForward size={13} />
            </IconButton>

            <span className="mx-1 h-4 w-px bg-line" />

            <Select
              ariaLabel="Loop count"
              value={String(tl.loopCount === 0 || tl.loopCount === 1 || tl.loopCount === 3 ? tl.loopCount : 0)}
              onChange={(v) => void run({ cmd: "timeline-set-loop", loop_count: Number(v) })}
              options={LOOP_OPTIONS}
              className="h-6 w-24"
            />

            <span className="mx-1 h-4 w-px bg-line" />

            <IconButton
              label="Duplicate selected frame"
              disabled={!idle || activeId === null}
              onClick={() => activeId !== null && void run({ cmd: "timeline-duplicate-frame", frame: activeId })}
            >
              <CopyPlus size={13} />
            </IconButton>
            <IconButton
              label="Update selected frame from layers"
              disabled={!idle || activeId === null}
              onClick={() => activeId !== null && void run({ cmd: "timeline-update-frame", frame: activeId })}
            >
              <RefreshCw size={13} />
            </IconButton>
            <IconButton label="Tween frames" disabled={!idle || frames.length < 2} active={tweenOpen} onClick={() => setTweenOpen((o) => !o)}>
              <Sparkles size={13} />
            </IconButton>
            <IconButton
              label="Make frames from layers"
              disabled={!idle || d.info.root.length === 0}
              onClick={() => void run({ cmd: "timeline-make-from-layers", delay_ms: 100 })}
            >
              <Layers size={13} />
            </IconButton>
            <IconButton
              label="Move frame left"
              disabled={!idle || activeIdx <= 0}
              onClick={() => activeId !== null && activeIdx > 0 && void run({ cmd: "timeline-move-frame", frame: activeId, index: activeIdx - 1 })}
            >
              <ArrowLeft size={12} />
            </IconButton>
            <IconButton
              label="Move frame right"
              disabled={!idle || activeIdx < 0 || activeIdx >= frames.length - 1}
              onClick={() => activeId !== null && activeIdx < frames.length - 1 && void run({ cmd: "timeline-move-frame", frame: activeId, index: activeIdx + 1 })}
            >
              <ArrowRight size={12} />
            </IconButton>
            <IconButton
              label="Delete selected frame"
              disabled={!idle || activeId === null}
              onClick={() => activeId !== null && void run({ cmd: "timeline-delete-frame", frame: activeId })}
            >
              <Trash2 size={13} />
            </IconButton>

            <span className="ml-auto flex items-center gap-2">
              <span className="text-[11px] text-muted tabular-nums">
                {frames.length} frame{frames.length === 1 ? "" : "s"}
              </span>
              <Button variant="primary" disabled={!idle || exporting} onClick={() => void exportGif()}>
                <Download size={12} /> {exporting ? "Exporting…" : "Export GIF…"}
              </Button>
            </span>
          </>
        )}

        <IconButton label="Close Timeline" className={frames.length === 0 ? "ml-auto" : "ml-1"} onClick={() => togglePanel("timeline")}>
          <X size={13} />
        </IconButton>
      </div>

      {tweenOpen && frames.length >= 2 && (
        <div className="flex items-center gap-3 border-b border-line bg-input/60 px-3 py-1 text-xs">
          <span className="font-medium text-fg">Tween frames</span>
          <label className="flex items-center gap-1.5 text-muted">
            Add
            <NumberInput ariaLabel="Tween frame count" className="w-16" value={tweenCount} min={1} max={50} onChange={setTweenCount} />
          </label>
          <Check label="Position" checked={tweenPosition} onChange={setTweenPosition} />
          <Check label="Opacity" checked={tweenOpacity} onChange={setTweenOpacity} />
          <Button variant="primary" disabled={!idle} onClick={applyTween}>
            Apply Tween
          </Button>
          <Button onClick={() => setTweenOpen(false)}>Cancel</Button>
        </div>
      )}

      {frames.length === 0 ? (
        <div className="flex flex-1 items-center justify-center gap-2">
          <Button variant="primary" disabled={!idle} onClick={() => void run({ cmd: "timeline-add-frame", delay_ms: 100 })}>
            Create Frame Animation
          </Button>
          <Button disabled={!idle || d.info.root.length === 0} onClick={() => void run({ cmd: "timeline-make-from-layers", delay_ms: 100 })}>
            Make Frames From Layers
          </Button>
        </div>
      ) : (
        <ul aria-label="Animation frames" className="flex min-h-0 flex-1 items-center gap-2 overflow-x-auto px-3 py-2">
          {frames.map((frame, i) => {
            const active = frame.id === activeId;
            const thumb = thumbs[frame.id];
            const delayVal = DELAY_OPTIONS.some(([v]) => Number(v) === frame.delayMs) ? String(frame.delayMs) : "100";
            return (
              <li
                key={frame.id}
                data-frame={frame.id}
                aria-current={active ? "true" : undefined}
                tabIndex={0}
                onClick={() => selectFrame(frame.id)}
                onKeyDown={(e) => {
                  if (e.key === "Enter" || e.key === " ") {
                    e.preventDefault();
                    selectFrame(frame.id);
                  }
                }}
                className={cx(
                  "flex w-24 shrink-0 cursor-pointer flex-col items-center gap-1 rounded border p-1.5 transition-colors",
                  active ? "border-accent bg-accent/20" : "border-line bg-input/40 hover:bg-hover",
                )}
              >
                <div className="flex w-full items-center justify-between text-[10px] text-muted tabular-nums">
                  <span>{i + 1}</span>
                  <span>{(frame.delayMs / 1000).toFixed(frame.delayMs % 100 === 0 ? 1 : 2)}s</span>
                </div>
                <div className="checker flex h-14 w-20 items-center justify-center overflow-hidden rounded-[2px] border border-line">
                  {thumb ? <img src={thumb} alt={`Frame ${i + 1}`} className="max-h-full max-w-full object-contain" draggable={false} /> : <span className="text-[10px] text-muted">#{i + 1}</span>}
                </div>
                <select
                  aria-label={`Frame ${i + 1} delay`}
                  value={delayVal}
                  onClick={(e) => e.stopPropagation()}
                  onChange={(e) => void run({ cmd: "timeline-set-delay", frame: frame.id, delay_ms: Number(e.currentTarget.value) })}
                  className="h-5 w-full rounded border border-line bg-input px-1 text-[10px] text-fg outline-none focus:border-accent"
                >
                  {DELAY_OPTIONS.map(([v, label]) => (
                    <option key={v} value={v}>
                      {label}
                    </option>
                  ))}
                </select>
              </li>
            );
          })}
        </ul>
      )}
    </section>
  );
}
