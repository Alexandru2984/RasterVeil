import type { Histogram } from "@rasterveil/wasm-bridge";
import { History } from "lucide-react";
import { useEffect, useRef, useState, type PointerEvent as ReactPointerEvent } from "react";
import { engine } from "../engine/client";
import { toCss, toHex } from "../lib/color";
import { formatBytes, modeLabel } from "../lib/format";
import { fitView, screenToDoc, apply } from "../lib/geometry";
import { run } from "../state/actions";
import { useActiveDoc, useDocs } from "../state/docs";
import { useTools } from "../state/tools";
import { useProof } from "../state/proof";
import { useHistorySource } from "../tools/paint";
import { useUi } from "../state/ui";
import { HistogramChart } from "../dialogs/editors";
import { ColorPicker } from "../ui/ColorPicker";
import { cx, Section, Segmented } from "../ui/controls";

// ------------------------------------------------------------------ history

/** Sets the History Brush source to a state (Photoshop's left column). */
function SourceMark({ doc, state, index, label, current }: { doc: number; state: number; index: number; label: string; current: boolean }) {
  return (
    <button
      type="button"
      // Numbered, so that the name does not contain the state's (other code finds states by name).
      aria-label={`History Brush source ${index}`}
      aria-pressed={current}
      title={`Paint from “${label}” with the History Brush`}
      onClick={() => useHistorySource.getState().set(doc, state)}
      className={cx("flex w-6 shrink-0 items-center justify-center self-stretch", current ? "text-fg" : "text-transparent hover:text-muted")}
    >
      <History size={11} />
    </button>
  );
}

export function HistoryPanel() {
  const d = useActiveDoc();
  const listRef = useRef<HTMLOListElement>(null);
  const h = d?.info.history;
  const stored = useHistorySource((s) => (d ? s.source[d.id] : undefined));
  // A state that left the history leaves the source on the oldest one.
  const source = h && stored !== undefined && h.states.includes(stored) ? stored : h?.states[0];
  useEffect(() => {
    // Scroll inside the list only (scrollIntoView would also scroll the dock).
    const list = listRef.current;
    const item = list?.querySelector<HTMLElement>("[aria-current=step]");
    if (!list || !item) return;
    const top = item.offsetTop - list.offsetTop;
    if (top < list.scrollTop) list.scrollTop = top;
    else if (top + item.offsetHeight > list.scrollTop + list.clientHeight) list.scrollTop = top + item.offsetHeight - list.clientHeight;
  }, [h?.cursor, h?.labels.length]);
  return (
    <Section title="History">
      {d && h ? (
        <ol ref={listRef} className="max-h-48 overflow-y-auto py-0.5 text-xs" aria-label="History states">
          <li className="flex">
            <SourceMark doc={d.id} state={h.states[0] ?? 0} index={0} label="Opened" current={source === h.states[0]} />
            <button type="button" aria-current={h.cursor === 0 ? "step" : undefined} disabled={d.info.session !== "none"} onClick={() => void run({ cmd: "jump-history", index: 0 })} className={cx("min-w-0 flex-1 py-1 pr-3 text-left", h.cursor === 0 ? "bg-accent/25 text-fg" : "text-muted hover:bg-hover")}>
              <i>Opened</i>
            </button>
          </li>
          {h.labels.map((label, i) => (
            <li key={i} className="flex">
              <SourceMark doc={d.id} state={h.states[i + 1] ?? 0} index={i + 1} label={label} current={source === h.states[i + 1]} />
              <button
                type="button"
                aria-current={h.cursor === i + 1 ? "step" : undefined}
                disabled={d.info.session !== "none"}
                onClick={() => void run({ cmd: "jump-history", index: i + 1 })}
                className={cx("min-w-0 flex-1 truncate py-1 pr-3 text-left", h.cursor === i + 1 ? "bg-accent/25 text-fg" : i + 1 > h.cursor ? "text-muted/50 hover:bg-hover" : "text-fg hover:bg-hover")}
              >
                {label}
              </button>
            </li>
          ))}
          <li className="px-3 pt-1 text-[10px] text-muted">{formatBytes(h.bytes)} of undo data</li>
        </ol>
      ) : (
        <p className="p-3 text-xs text-muted">No document open.</p>
      )}
    </Section>
  );
}

// ------------------------------------------------------------------ color

export function ColorPanel() {
  const fg = useTools((s) => s.foreground);
  const bg = useTools((s) => s.background);
  const recent = useTools((s) => s.recentColors);
  const [target, setTarget] = useState<"fg" | "bg">("fg");
  const t = useTools.getState();
  return (
    <Section title="Color">
      <div className="grid gap-2 p-2">
        <Segmented
          ariaLabel="Color target"
          value={target}
          onChange={setTarget}
          options={[
            {
              value: "fg",
              label: (
                <span className="flex items-center gap-1">
                  <span className="h-2.5 w-2.5 rounded-sm border border-white/50" style={{ background: toCss(fg) }} /> Foreground
                </span>
              ),
            },
            {
              value: "bg",
              label: (
                <span className="flex items-center gap-1">
                  <span className="h-2.5 w-2.5 rounded-sm border border-white/50" style={{ background: toCss(bg) }} /> Background
                </span>
              ),
            },
          ]}
        />
        <ColorPicker value={target === "fg" ? fg : bg} onChange={(c, final) => (target === "fg" ? (final ? t.setForeground(c) : useTools.setState({ foreground: c })) : t.setBackground(c))} />
        {recent.length > 0 && (
          <div className="flex flex-wrap gap-1" aria-label="Recent colors">
            {recent.map((hex) => (
              <button
                key={hex}
                type="button"
                title={`#${hex}`}
                aria-label={`Use #${hex}`}
                className="h-4 w-4 rounded-sm border border-line"
                style={{ background: `#${hex}` }}
                onClick={() => {
                  const n = parseInt(hex, 16);
                  const c = { r: ((n >> 16) & 255) / 255, g: ((n >> 8) & 255) / 255, b: (n & 255) / 255, a: 1 };
                  if (target === "fg") t.setForeground(c);
                  else t.setBackground(c);
                }}
              />
            ))}
          </div>
        )}
      </div>
    </Section>
  );
}

// ------------------------------------------------------------------ histogram

export function HistogramPanel() {
  const d = useActiveDoc();
  const [hist, setHist] = useState<Histogram | null>(null);
  const [ch, setCh] = useState<"luminance" | "red" | "green" | "blue">("luminance");
  const rev = d ? `${d.id}:${d.info.history.cursor}:${d.info.history.labels.length}:${d.info.structureRevision}:${d.info.selection.revision}` : "";
  useEffect(() => {
    if (!d) {
      setHist(null);
      return;
    }
    const t = setTimeout(() => {
      engine()
        .call("histogram", { doc: d.id })
        .then(setHist)
        .catch(() => undefined);
    }, 400);
    return () => clearTimeout(t);
    // Recompute when the document content changes.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [rev]);
  const stats = (() => {
    if (!hist) return null;
    const data = hist[ch];
    let n = 0;
    let sum = 0;
    for (let i = 0; i < 256; i++) {
      n += data[i] ?? 0;
      sum += i * (data[i] ?? 0);
    }
    const mean = n ? sum / n : 0;
    let v = 0;
    for (let i = 0; i < 256; i++) v += (data[i] ?? 0) * (i - mean) ** 2;
    let acc = 0;
    let median = 0;
    for (let i = 0; i < 256; i++) {
      acc += data[i] ?? 0;
      if (acc >= n / 2) {
        median = i;
        break;
      }
    }
    return { mean, std: n ? Math.sqrt(v / n) : 0, median, n };
  })();
  return (
    <Section title="Histogram" defaultOpen={false}>
      <div className="grid gap-2 p-2">
        <Segmented ariaLabel="Histogram channel" value={ch} onChange={setCh} options={[{ value: "luminance", label: "Lum" }, { value: "red", label: "R" }, { value: "green", label: "G" }, { value: "blue", label: "B" }]} />
        <HistogramChart hist={hist} channel={ch} />
        {stats && (
          <dl className="grid grid-cols-2 gap-x-3 text-[11px] text-muted">
            <dt>Mean</dt>
            <dd className="text-right tabular-nums text-fg">{stats.mean.toFixed(2)}</dd>
            <dt>Std. dev.</dt>
            <dd className="text-right tabular-nums text-fg">{stats.std.toFixed(2)}</dd>
            <dt>Median</dt>
            <dd className="text-right tabular-nums text-fg">{stats.median}</dd>
            <dt>Pixels{hist && hist.level > 0 ? " (sampled)" : ""}</dt>
            <dd className="text-right tabular-nums text-fg">{stats.n.toLocaleString()}</dd>
          </dl>
        )}
      </div>
    </Section>
  );
}

// ------------------------------------------------------------------ navigator

export function NavigatorPanel() {
  const d = useActiveDoc();
  const [url, setUrl] = useState<string | null>(null);
  const boxRef = useRef<HTMLDivElement>(null);
  const rev = d ? `${d.id}:${d.info.history.cursor}:${d.info.history.labels.length}:${d.info.width}x${d.info.height}` : "";
  useEffect(() => {
    if (!d) {
      setUrl(null);
      return;
    }
    let u: string | null = null;
    const t = setTimeout(() => {
      engine()
        .call("thumbnail-png", { doc: d.id, size: 256 })
        .then((png) => {
          u = URL.createObjectURL(new Blob([png], { type: "image/png" }));
          setUrl(u);
        })
        .catch(() => undefined);
    }, 500);
    return () => {
      clearTimeout(t);
      if (u) URL.revokeObjectURL(u);
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [rev]);

  if (!d) return null;
  const W = 240;
  const H = 150;
  const s = Math.min(W / d.info.width, H / d.info.height);
  const iw = d.info.width * s;
  const ih = d.info.height * s;
  // Visible area: viewport corners mapped into document space.
  const vp = document.querySelector<HTMLCanvasElement>("[data-testid=viewport]")?.getBoundingClientRect();
  let rect: { x: number; y: number; w: number; h: number } | null = null;
  if (d.view && vp) {
    const inv = screenToDoc(d.view, vp.width, vp.height);
    const pts = [
      { x: 0, y: 0 },
      { x: vp.width, y: 0 },
      { x: 0, y: vp.height },
      { x: vp.width, y: vp.height },
    ].map((p) => apply(inv, p));
    const xs = pts.map((p) => p.x);
    const ys = pts.map((p) => p.y);
    rect = { x: Math.min(...xs) * s, y: Math.min(...ys) * s, w: (Math.max(...xs) - Math.min(...xs)) * s, h: (Math.max(...ys) - Math.min(...ys)) * s };
  }
  const centerOn = (e: ReactPointerEvent) => {
    const r = boxRef.current?.getBoundingClientRect();
    if (!r || !d.view) return;
    const x = (e.clientX - r.left - (W - iw) / 2) / s;
    const y = (e.clientY - r.top - (H - ih) / 2) / s;
    useDocs.getState().setView(d.id, { ...d.view, cx: Math.min(d.info.width, Math.max(0, x)), cy: Math.min(d.info.height, Math.max(0, y)) });
  };
  return (
    <Section title="Navigator">
      <div className="p-2">
        <div
          ref={boxRef}
          className="relative mx-auto cursor-pointer touch-none bg-workspace"
          style={{ width: W, height: H }}
          onPointerDown={(e) => {
            e.currentTarget.setPointerCapture(e.pointerId);
            centerOn(e);
          }}
          onPointerMove={(e) => e.buttons === 1 && centerOn(e)}
          role="slider"
          aria-label="Navigator: drag to pan"
        >
          <div className="checker absolute" style={{ left: (W - iw) / 2, top: (H - ih) / 2, width: iw, height: ih }}>
            {url && <img src={url} alt="" className="h-full w-full" draggable={false} />}
          </div>
          {rect && (
            <div
              className="pointer-events-none absolute border border-red-500"
              style={{ left: (W - iw) / 2 + Math.max(0, rect.x), top: (H - ih) / 2 + Math.max(0, rect.y), width: Math.min(iw, rect.x + rect.w) - Math.max(0, rect.x), height: Math.min(ih, rect.y + rect.h) - Math.max(0, rect.y) }}
            />
          )}
        </div>
        <div className="mt-2 flex items-center gap-2">
          <input
            type="range"
            aria-label="Zoom"
            className="flex-1 accent-accent"
            min={Math.log(0.01)}
            max={Math.log(64)}
            step={0.01}
            value={Math.log(d.view?.zoom ?? 1)}
            onChange={(e) => d.view && useDocs.getState().setView(d.id, { ...d.view, zoom: Math.exp(Number(e.currentTarget.value)) })}
          />
          <button
            type="button"
            className="text-[11px] text-muted hover:text-fg"
            onClick={() => {
              if (vp) useDocs.getState().setView(d.id, fitView(d.info.width, d.info.height, vp.width, vp.height));
            }}
          >
            Fit
          </button>
        </div>
      </div>
    </Section>
  );
}

// ------------------------------------------------------------------ info

export function InfoPanel() {
  const d = useActiveDoc();
  const pointer = useUi((s) => s.pointer);
  const [sample, setSample] = useState<[number, number, number, number] | null>(null);
  const [cmyk, setCmyk] = useState<[number, number, number, number] | null>(null);
  const [lab, setLab] = useState<[number, number, number] | null>(null);
  const proofProfile = useProof((s) => s.profile);
  const intent = useProof((s) => s.intent);
  const modeType = d?.info.mode.type ?? "rgb";
  const showCmyk = proofProfile !== null || modeType === "cmyk";
  const showLab = modeType === "lab";
  useEffect(() => {
    if (!d || !pointer) {
      setSample(null);
      setCmyk(null);
      setLab(null);
      return;
    }
    const x = Math.floor(pointer.x);
    const y = Math.floor(pointer.y);
    if (x < 0 || y < 0 || x >= d.info.width || y >= d.info.height) {
      setSample(null);
      setCmyk(null);
      setLab(null);
      return;
    }
    let cancelled = false;
    engine()
      .call("sample-color", { doc: d.id, x, y, radius: 0, merged: true, layer: null })
      .then(async (c) => {
        if (cancelled) return;
        setSample(c);
        const rgb: [number, number, number] = [c[0], c[1], c[2]];
        // CMYK readout (with Proof Setup profile, or analytical in CMYK mode).
        const k = showCmyk && c[3] > 0 ? await engine().call("cmyk-of", { doc: d.id, rgb }) : null;
        // Lab readout in Lab Color mode.
        const l = showLab && c[3] > 0 ? await engine().call("lab-of", { doc: d.id, rgb }) : null;
        if (!cancelled) {
          setCmyk(k);
          setLab(l);
        }
      })
      .catch(() => undefined);
    return () => {
      cancelled = true;
    };
  }, [pointer, d?.id, d?.info.history.cursor, d, proofProfile, intent, showCmyk, showLab]);
  const sel = d?.info.selection.bounds;
  return (
    <Section title="Info">
      <dl className="grid grid-cols-[auto_1fr] gap-x-3 px-3 py-2 text-[11px] text-muted">
        <dt>X, Y</dt>
        <dd className="text-right tabular-nums text-fg">{pointer ? `${Math.floor(pointer.x)}, ${Math.floor(pointer.y)}` : "—"}</dd>
        <dt>RGB</dt>
        <dd className="text-right tabular-nums text-fg">
          {sample && sample[3] > 0 ? (
            <span className="inline-flex items-center gap-1.5">
              <span className="h-2.5 w-2.5 rounded-sm border border-line" style={{ background: toCss({ r: sample[0], g: sample[1], b: sample[2], a: 1 }) }} />
              {sample.slice(0, 3).map((v) => Math.round(v * 255)).join(", ")} · #{toHex({ r: sample[0], g: sample[1], b: sample[2], a: 1 })}
            </span>
          ) : sample ? (
            "transparent"
          ) : (
            "—"
          )}
        </dd>
        {showLab && (
          <>
            <dt title="CIE L*a*b* (D65)">Lab</dt>
            <dd className="text-right tabular-nums text-fg">{lab ? `${Math.round(lab[0])}  ${Math.round(lab[1])}  ${Math.round(lab[2])}` : "—"}</dd>
          </>
        )}
        {showCmyk && (
          <>
            <dt title={proofProfile ? `With “${proofProfile.description}”` : "CMYK separation"}>CMYK</dt>
            <dd className="text-right tabular-nums text-fg">{cmyk ? cmyk.map((v) => `${Math.round(v * 100)}%`).join(" ") : "—"}</dd>
          </>
        )}
        <dt>Alpha</dt>
        <dd className="text-right tabular-nums text-fg">{sample ? `${Math.round(sample[3] * 100)}%` : "—"}</dd>
        <dt>Selection</dt>
        <dd className="text-right tabular-nums text-fg">{sel ? `${sel.w} × ${sel.h} at ${sel.x}, ${sel.y}` : "none"}</dd>
        {d && (
          <>
            <dt>Document</dt>
            <dd className="text-right tabular-nums text-fg">
              {d.info.width} × {d.info.height} · {modeLabel(d.info.mode)} · {d.info.depth === "u8" ? "8" : d.info.depth === "u16" ? "16" : "32"}-bit · {Math.round(d.info.dpi)} ppi
            </dd>
            <dt>Memory</dt>
            <dd className="text-right tabular-nums text-fg">
              {formatBytes(d.info.memory.total)}
              {d.info.memory.budget > 0 && ` of ${formatBytes(d.info.memory.budget)}`}
            </dd>
          </>
        )}
      </dl>
    </Section>
  );
}

