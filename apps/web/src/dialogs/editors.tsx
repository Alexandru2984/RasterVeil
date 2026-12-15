// Parameter editors shared by filter/adjustment dialogs and the Properties panel.

import type { Adjustment, AutoOptions, Curve, Gradient, Histogram, LevelsChannel, Target } from "@rasterveil/wasm-bridge";
import { useEffect, useRef, useState, type PointerEvent as ReactPointerEvent } from "react";
import { engine } from "../engine/client";
import { useDocs } from "../state/docs";
import { fromRgb3, rgb3, toCss } from "../lib/color";
import { getPath, parseCube, setPath, type Param } from "../menus/catalog";
import { Button, Check, Segmented, Select, Slider } from "../ui/controls";
import { ColorPicker } from "../ui/ColorPicker";
import { notifyError } from "../state/ui";

type Change<T> = (v: T, final: boolean) => void;

function displayOf(p: Extract<Param, { kind: "number" }>) {
  if (p.display === "percent") return { to: (v: number) => v * 100, from: (v: number) => v / 100, decimals: 0 };
  if (p.display === "byte") return { to: (v: number) => v * 255, from: (v: number) => v / 255, decimals: 0 };
  return undefined;
}

export function ParamEditor<T extends object>({ params, value, onChange }: { params: Param[]; value: T; onChange: Change<T> }) {
  return (
    <div className="grid gap-3">
      {params.map((p, i) => {
        if (p.kind === "heading")
          return (
            <div key={i} className="-mb-1 mt-1 text-[11px] font-semibold uppercase tracking-wide text-muted">
              {p.label}
            </div>
          );
        const v = getPath(value, p.path);
        switch (p.kind) {
          case "number":
            return (
              <Slider
                key={p.path}
                label={p.label}
                value={typeof v === "number" ? v : 0}
                min={p.min}
                max={p.max}
                step={p.step ?? 1}
                decimals={p.decimals ?? 0}
                unit={p.unit}
                display={displayOf(p)}
                onChange={(x) => onChange(setPath(value, p.path, x), false)}
                onCommit={(x) => onChange(setPath(value, p.path, x), true)}
              />
            );
          case "bool":
            return <Check key={p.path} label={p.label} checked={!!v} onChange={(x) => onChange(setPath(value, p.path, x), true)} />;
          case "select":
            return (
              <label key={p.path} className="flex items-center justify-between gap-3 text-[11px] text-muted">
                {p.label}
                <Select ariaLabel={p.label} value={String(v)} onChange={(x) => onChange(setPath(value, p.path, p.numeric ? Number(x) : x), true)} options={p.options} />
              </label>
            );
          case "seed":
            return (
              <div key={p.path} className="flex items-center justify-between text-[11px] text-muted">
                {p.label} <span className="tabular-nums text-fg">{String(v)}</span>
                <Button onClick={() => onChange(setPath(value, p.path, Math.floor(Math.random() * 2 ** 31)), true)}>Randomize</Button>
              </div>
            );
          case "color": {
            const c = Array.isArray(v) ? fromRgb3(v as [number, number, number]) : { r: 0, g: 0, b: 0, a: 1 };
            return (
              <div key={p.path} className="grid gap-1">
                <span className="text-[11px] text-muted">{p.label}</span>
                <ColorPicker value={c} onChange={(x, final) => onChange(setPath(value, p.path, rgb3(x)), final)} />
              </div>
            );
          }
          case "matrix":
            return <MatrixEditor key={p.path} param={p} value={Array.isArray(v) ? (v as number[]) : []} onChange={(m) => onChange(setPath(value, p.path, m), true)} />;
          case "pins":
            return <PinsEditor key={p.path} label={p.label} value={Array.isArray(v) ? (v as Pin[]) : []} onChange={(pins, final) => onChange(setPath(value, p.path, pins), final)} />;
          case "curve": {
            const pts = (v as Curve | undefined)?.points ?? [
              [0, 0],
              [1, 1],
            ];
            return (
              <fieldset key={p.path} className="grid gap-1">
                <legend className="mb-1 text-[11px] text-muted">{p.label}</legend>
                <CurveCanvas points={pts} label={p.label} onChange={(points, final) => onChange(setPath(value, p.path, { points }), final)} />
              </fieldset>
            );
          }
          case "colors":
            return <ColorsEditor key={p.path} label={p.label} value={Array.isArray(v) ? (v as [number, number, number][]) : []} onChange={(c) => onChange(setPath(value, p.path, c), true)} />;
        }
        return null;
      })}
    </div>
  );
}

/** A square grid of number fields (Custom filter kernels). */
function MatrixEditor({ param, value, onChange }: { param: Extract<Param, { kind: "matrix" }>; value: number[]; onChange: (m: number[]) => void }) {
  const n = param.size;
  return (
    <fieldset className="grid gap-1">
      <legend className="mb-1 text-[11px] text-muted">{param.label}</legend>
      <div className="grid gap-1" style={{ gridTemplateColumns: `repeat(${n}, minmax(0, 1fr))` }}>
        {Array.from({ length: n * n }, (_, i) => (
          <input
            key={i}
            type="number"
            aria-label={`${param.label} row ${Math.floor(i / n) + 1}, column ${(i % n) + 1}`}
            className="h-7 w-full min-w-0 rounded border border-line bg-input px-1 text-center text-xs tabular-nums text-fg outline-none focus:border-accent"
            min={param.min}
            max={param.max}
            step={1}
            value={value[i] ?? 0}
            onChange={(e) => {
              const x = Number(e.target.value);
              if (!Number.isFinite(x)) return;
              const m = Array.from({ length: n * n }, (_, j) => value[j] ?? 0);
              m[i] = Math.max(param.min, Math.min(param.max, Math.round(x)));
              onChange(m);
            }}
          />
        ))}
      </div>
    </fieldset>
  );
}

interface Pin {
  x: number;
  y: number;
  blur: number;
}

/** Field Blur pins: each one's blur; pins are added and moved on the canvas. */
function PinsEditor({ label, value, onChange }: { label: string; value: Pin[]; onChange: (pins: Pin[], final: boolean) => void }) {
  return (
    <fieldset className="grid gap-2">
      <legend className="mb-1 text-[11px] text-muted">{label}</legend>
      <p className="text-[11px] text-muted">Click the image to add a pin; drag a pin to move it.</p>
      {value.map((pin, i) => (
        <div key={i} className="flex items-end gap-2">
          <div className="min-w-0 flex-1">
            <Slider
              label={`Pin ${i + 1} blur`}
              value={pin.blur}
              min={0}
              max={500}
              step={1}
              decimals={0}
              unit="px"
              onChange={(b) => onChange(value.map((p, j) => (j === i ? { ...p, blur: b } : p)), false)}
              onCommit={(b) => onChange(value.map((p, j) => (j === i ? { ...p, blur: b } : p)), true)}
            />
          </div>
          <Button aria-label={`Remove pin ${i + 1}`} disabled={value.length <= 1} onClick={() => onChange(value.filter((_, j) => j !== i), true)}>
            Remove
          </Button>
        </div>
      ))}
    </fieldset>
  );
}

/** Replace Color's sampled colors; they are sampled by clicking the canvas. */
function ColorsEditor({ label, value, onChange }: { label: string; value: [number, number, number][]; onChange: (c: [number, number, number][]) => void }) {
  return (
    <fieldset className="grid gap-2">
      <legend className="mb-1 text-[11px] text-muted">{label}</legend>
      <p className="text-[11px] text-muted">Click the image to sample a color. Shift-click adds a color; Alt-click removes the closest one.</p>
      <ul className="flex flex-wrap gap-1.5" aria-label={label}>
        {value.map((c, i) => (
          <li key={i} className="flex items-center gap-1 rounded border border-line py-0.5 pl-0.5 pr-1 text-[11px] text-muted">
            <span className="h-4 w-4 rounded-sm border border-line" style={{ background: toCss(fromRgb3(c)) }} title={`R ${Math.round(c[0] * 255)} G ${Math.round(c[1] * 255)} B ${Math.round(c[2] * 255)}`} />
            <button type="button" aria-label={`Remove color ${i + 1}`} disabled={value.length <= 1} className="px-0.5 text-fg disabled:text-muted/50" onClick={() => onChange(value.filter((_, j) => j !== i))}>
              ×
            </button>
          </li>
        ))}
      </ul>
    </fieldset>
  );
}

// ------------------------------------------------------------ histogram

export function HistogramChart({ hist, channel, className, markers }: { hist: Histogram | null; channel: "luminance" | "red" | "green" | "blue"; className?: string; markers?: number[] }) {
  const ref = useRef<HTMLCanvasElement>(null);
  useEffect(() => {
    const c = ref.current;
    const g = c?.getContext("2d");
    if (!c || !g) return;
    const w = (c.width = 256);
    const h = (c.height = 100);
    g.clearRect(0, 0, w, h);
    g.fillStyle = "#1b1c1f";
    g.fillRect(0, 0, w, h);
    if (!hist) return;
    const data = hist[channel];
    // Square-root scale keeps small populations visible.
    const max = Math.sqrt(Math.max(1, ...data));
    g.fillStyle = channel === "red" ? "#e06c6c" : channel === "green" ? "#6cc070" : channel === "blue" ? "#6c9be0" : "#c8cbd0";
    for (let i = 0; i < 256; i++) {
      const v = Math.sqrt(data[i] ?? 0) / max;
      g.fillRect(i, h - v * h, 1, v * h);
    }
    if (markers) {
      g.strokeStyle = "rgba(255,255,255,0.6)";
      for (const m of markers) {
        g.beginPath();
        g.moveTo(Math.round(m * 255) + 0.5, 0);
        g.lineTo(Math.round(m * 255) + 0.5, h);
        g.stroke();
      }
    }
  }, [hist, channel, markers]);
  return <canvas ref={ref} className={className ?? "h-24 w-full rounded-sm"} aria-label={`${channel} histogram`} />;
}

// ------------------------------------------------------------ levels

type Channel = "master" | "red" | "green" | "blue";

/** Where the Auto button of Levels measures, and how to read it without the preview. */
export interface AutoSource {
  doc: number;
  layer: number;
  target: Target;
  withoutPreview: (f: () => Promise<void>) => Promise<void>;
}

const AUTO_METHODS = [
  ["tone", "Enhance per channel contrast"],
  ["contrast", "Enhance monochromatic contrast"],
  ["color", "Find dark & light colors"],
] as const;

/** Levels' Auto button and its algorithm (Photoshop's Auto Color Correction Options). */
function AutoLevels({ source, onChange }: { source: AutoSource; onChange: (a: Adjustment) => void }) {
  const [method, setMethod] = useState<AutoOptions["method"]>("tone");
  const [snap, setSnap] = useState(false);
  const [busy, setBusy] = useState(false);
  const run = () => {
    setBusy(true);
    const options: AutoOptions = { method, snap_neutral: snap, clip_shadows: 0.001, clip_highlights: 0.001 };
    void source
      .withoutPreview(async () => {
        try {
          onChange(await engine().call("auto-levels", { doc: source.doc, layer: source.layer, target: source.target, options }));
        } catch (e) {
          notifyError(e, "Auto failed");
        }
      })
      .finally(() => setBusy(false));
  };
  return (
    <fieldset className="grid gap-2 rounded border border-line p-2">
      <legend className="px-1 text-[11px] text-muted">Auto</legend>
      <label className="flex items-center justify-between gap-3 text-[11px] text-muted">
        Algorithm
        <Select ariaLabel="Auto algorithm" value={method} onChange={setMethod} options={AUTO_METHODS} />
      </label>
      <div className="flex items-center justify-between gap-2">
        <Check label="Snap neutral midtones" checked={snap} onChange={setSnap} />
        <Button onClick={run} disabled={busy}>
          Auto
        </Button>
      </div>
      <p className="text-[11px] text-muted">Clips 0.1 % of the pixels at each end.</p>
    </fieldset>
  );
}

export function LevelsEditor({ value, onChange, hist, auto }: { value: Extract<Adjustment, { type: "levels" }>; onChange: Change<Adjustment>; hist: Histogram | null; auto?: AutoSource }) {
  const [ch, setCh] = useState<Channel>("master");
  const c: LevelsChannel = value[ch];
  const set = (p: Partial<LevelsChannel>, final: boolean) => onChange({ ...value, [ch]: { ...c, ...p } }, final);
  const byte = { to: (v: number) => v * 255, from: (v: number) => v / 255, decimals: 0 };
  return (
    <div className="grid gap-3">
      <Segmented<Channel>
        ariaLabel="Channel"
        value={ch}
        onChange={setCh}
        options={[
          { value: "master", label: "RGB" },
          { value: "red", label: "Red" },
          { value: "green", label: "Green" },
          { value: "blue", label: "Blue" },
        ]}
      />
      <HistogramChart hist={hist} channel={ch === "master" ? "luminance" : ch} markers={[c.in_black, c.in_white]} />
      <Slider label="Input black" value={c.in_black} min={0} max={Math.max(0, c.in_white - 1 / 255)} step={1 / 255} display={byte} onChange={(v) => set({ in_black: v }, false)} onCommit={(v) => set({ in_black: v }, true)} />
      <Slider label="Gamma" value={c.gamma} min={0.1} max={9.99} step={0.01} decimals={2} onChange={(v) => set({ gamma: v }, false)} onCommit={(v) => set({ gamma: v }, true)} />
      <Slider label="Input white" value={c.in_white} min={Math.min(1, c.in_black + 1 / 255)} max={1} step={1 / 255} display={byte} onChange={(v) => set({ in_white: v }, false)} onCommit={(v) => set({ in_white: v }, true)} />
      <Slider label="Output black" value={c.out_black} min={0} max={1} step={1 / 255} display={byte} onChange={(v) => set({ out_black: v }, false)} onCommit={(v) => set({ out_black: v }, true)} />
      <Slider label="Output white" value={c.out_white} min={0} max={1} step={1 / 255} display={byte} onChange={(v) => set({ out_white: v }, false)} onCommit={(v) => set({ out_white: v }, true)} />
      <Button onClick={() => set({ in_black: 0, in_white: 1, gamma: 1, out_black: 0, out_white: 1 }, true)}>Reset channel</Button>
      {auto && <AutoLevels source={auto} onChange={(a) => onChange(a, true)} />}
    </div>
  );
}

// ------------------------------------------------------------ curves

/** Monotone cubic interpolation (matches the engine's curve evaluation shape). */
function sampleCurve(points: [number, number][], n = 128): [number, number][] {
  const p = [...points].sort((a, b) => a[0] - b[0]);
  if (p.length < 2) return [
    [0, 0],
    [1, 1],
  ];
  const k = p.length;
  const d: number[] = [];
  const m: number[] = [];
  for (let i = 0; i < k - 1; i++) {
    const a = p[i] ?? [0, 0];
    const b = p[i + 1] ?? [1, 1];
    d.push((b[1] - a[1]) / Math.max(1e-6, b[0] - a[0]));
  }
  m.push(d[0] ?? 0);
  for (let i = 1; i < k - 1; i++) {
    const a = d[i - 1] ?? 0;
    const b = d[i] ?? 0;
    m.push(a * b <= 0 ? 0 : (a + b) / 2);
  }
  m.push(d[k - 2] ?? 0);
  // Fritsch–Carlson monotonicity constraint (as in the engine).
  for (let i = 0; i < k - 1; i++) {
    const di = d[i] ?? 0;
    if (di === 0) {
      m[i] = 0;
      m[i + 1] = 0;
      continue;
    }
    const a = (m[i] ?? 0) / di;
    const b = (m[i + 1] ?? 0) / di;
    const r = a * a + b * b;
    if (r > 9) {
      const t = 3 / Math.sqrt(r);
      m[i] = t * a * di;
      m[i + 1] = t * b * di;
    }
  }
  const out: [number, number][] = [];
  for (let s = 0; s <= n; s++) {
    const x = s / n;
    let i = 0;
    while (i < k - 2 && x > (p[i + 1]?.[0] ?? 1)) i++;
    const a = p[i] ?? [0, 0];
    const b = p[i + 1] ?? [1, 1];
    if (x <= a[0]) out.push([x, a[1]]);
    else if (x >= b[0]) out.push([x, b[1]]);
    else {
      const h = b[0] - a[0];
      const t = (x - a[0]) / h;
      const t2 = t * t;
      const t3 = t2 * t;
      const y = (2 * t3 - 3 * t2 + 1) * a[1] + (t3 - 2 * t2 + t) * h * (m[i] ?? 0) + (-2 * t3 + 3 * t2) * b[1] + (t3 - t2) * h * (m[i + 1] ?? 0);
      out.push([x, Math.min(1, Math.max(0, y))]);
    }
  }
  return out;
}

/**
 * An editable tone curve: click to add a point, drag to move it, drag it out
 * or press Delete to remove it.
 */
export function CurveCanvas({ points: pts, onChange: setPts, hist, color = "#e8eaed", label = "Curve editor" }: { points: [number, number][]; onChange: (p: [number, number][], final: boolean) => void; hist?: number[] | null; color?: string; label?: string }) {
  const [sel, setSel] = useState<number | null>(null);
  const ref = useRef<HTMLCanvasElement>(null);
  const S = 240;

  useEffect(() => {
    const c = ref.current;
    const g = c?.getContext("2d");
    if (!c || !g) return;
    c.width = S;
    c.height = S;
    g.fillStyle = "#1b1c1f";
    g.fillRect(0, 0, S, S);
    if (hist) {
      const max = Math.sqrt(Math.max(1, ...hist));
      g.fillStyle = "rgba(255,255,255,0.08)";
      for (let i = 0; i < 256; i++) {
        const v = (Math.sqrt(hist[i] ?? 0) / max) * S;
        g.fillRect((i / 255) * S, S - v, S / 256 + 0.5, v);
      }
    }
    g.strokeStyle = "rgba(255,255,255,0.1)";
    for (let i = 1; i < 4; i++) {
      g.beginPath();
      g.moveTo((i * S) / 4 + 0.5, 0);
      g.lineTo((i * S) / 4 + 0.5, S);
      g.moveTo(0, (i * S) / 4 + 0.5);
      g.lineTo(S, (i * S) / 4 + 0.5);
      g.stroke();
    }
    g.strokeStyle = "rgba(255,255,255,0.25)";
    g.beginPath();
    g.moveTo(0, S);
    g.lineTo(S, 0);
    g.stroke();
    g.strokeStyle = color;
    g.lineWidth = 1.5;
    g.beginPath();
    sampleCurve(pts).forEach(([x, y], i) => (i ? g.lineTo(x * S, (1 - y) * S) : g.moveTo(x * S, (1 - y) * S)));
    g.stroke();
    pts.forEach(([x, y], i) => {
      g.fillStyle = i === sel ? "#5b9cf6" : "#fff";
      g.fillRect(x * S - 3.5, (1 - y) * S - 3.5, 7, 7);
    });
  }, [pts, hist, sel, color]);

  const onDown = (e: ReactPointerEvent<HTMLCanvasElement>) => {
    const el = e.currentTarget;
    const r = el.getBoundingClientRect();
    const at = (ev: { clientX: number; clientY: number }): [number, number] => [Math.min(1, Math.max(0, (ev.clientX - r.left) / r.width)), Math.min(1, Math.max(0, 1 - (ev.clientY - r.top) / r.height))];
    const p = at(e);
    let idx = pts.findIndex(([x, y]) => Math.hypot((x - p[0]) * r.width, (y - p[1]) * r.height) < 8);
    let cur = [...pts] as [number, number][];
    if (idx < 0) {
      if (cur.length >= 32) return;
      cur.push(p);
      cur.sort((a, b) => a[0] - b[0]);
      idx = cur.findIndex((q) => q === p);
      setPts(cur, false);
    }
    setSel(idx);
    el.setPointerCapture(e.pointerId);
    const move = (ev: PointerEvent) => {
      const q = at(ev);
      const prev = cur[idx - 1];
      const next = cur[idx + 1];
      // Keep points ordered; dragging far outside removes inner points.
      const outside = (ev.clientY - r.top < -30 || ev.clientY - r.bottom > 30) && idx > 0 && idx < cur.length - 1;
      if (outside) {
        cur = cur.filter((_, i) => i !== idx);
        setSel(null);
        setPts(cur, false);
        el.removeEventListener("pointermove", move);
        return;
      }
      const x = Math.min(next ? next[0] - 0.01 : 1, Math.max(prev ? prev[0] + 0.01 : 0, q[0]));
      cur = cur.map((pt, i) => (i === idx ? ([x, q[1]] as [number, number]) : pt));
      setPts(cur, false);
    };
    const up = () => {
      el.removeEventListener("pointermove", move);
      el.removeEventListener("pointerup", up);
      setPts(cur, true);
    };
    el.addEventListener("pointermove", move);
    el.addEventListener("pointerup", up);
  };

  return (
    <div className="grid gap-2">
      <canvas
        ref={ref}
        className="aspect-square w-full max-w-[260px] cursor-crosshair touch-none rounded-sm border border-line"
        onPointerDown={onDown}
        onKeyDown={(e) => {
          if ((e.key === "Delete" || e.key === "Backspace") && sel !== null && sel > 0 && sel < pts.length - 1) {
            e.stopPropagation();
            setPts(
              pts.filter((_, i) => i !== sel),
              true,
            );
            setSel(null);
          }
        }}
        tabIndex={0}
        aria-label={`${label}: click to add points, drag to adjust, drag out or press Delete to remove`}
      />
      <div className="flex items-center justify-between text-[11px] text-muted">
        <span>{sel !== null && pts[sel] ? `Input ${Math.round((pts[sel]?.[0] ?? 0) * 255)} → Output ${Math.round((pts[sel]?.[1] ?? 0) * 255)}` : "Click to add a point"}</span>
        <Button
          onClick={() => {
            setSel(null);
            setPts(
              [
                [0, 0],
                [1, 1],
              ],
              true,
            );
          }}
        >
          Reset
        </Button>
      </div>
    </div>
  );
}

const CHANNEL_COLORS: Record<Channel, string> = { master: "#e8eaed", red: "#e06c6c", green: "#6cc070", blue: "#6c9be0" };

export function CurvesEditor({ value, onChange, hist }: { value: Extract<Adjustment, { type: "curves" }>; onChange: Change<Adjustment>; hist: Histogram | null }) {
  const [ch, setCh] = useState<Channel>("master");
  const curve: Curve = value[ch];
  return (
    <div className="grid gap-2">
      <Segmented<Channel>
        ariaLabel="Channel"
        value={ch}
        onChange={setCh}
        options={[
          { value: "master", label: "RGB" },
          { value: "red", label: "Red" },
          { value: "green", label: "Green" },
          { value: "blue", label: "Blue" },
        ]}
      />
      <CurveCanvas key={ch} points={curve.points} onChange={(p, final) => onChange({ ...value, [ch]: { points: p } }, final)} hist={hist ? hist[ch === "master" ? "luminance" : ch] : null} color={CHANNEL_COLORS[ch]} />
    </div>
  );
}

// ------------------------------------------------------------ gradient map

export const GRADIENT_PRESETS: { label: string; gradient: Gradient }[] = [
  { label: "Black → White", gradient: { color_stops: [{ pos: 0, color: [0, 0, 0] }, { pos: 1, color: [1, 1, 1] }], opacity_stops: [{ pos: 0, opacity: 1 }, { pos: 1, opacity: 1 }] } },
  { label: "Sepia", gradient: { color_stops: [{ pos: 0, color: [0.1, 0.06, 0.02] }, { pos: 0.5, color: [0.6, 0.42, 0.25] }, { pos: 1, color: [1, 0.96, 0.86] }], opacity_stops: [{ pos: 0, opacity: 1 }, { pos: 1, opacity: 1 }] } },
  { label: "Cool duotone", gradient: { color_stops: [{ pos: 0, color: [0.05, 0.1, 0.3] }, { pos: 1, color: [0.75, 0.95, 1] }], opacity_stops: [{ pos: 0, opacity: 1 }, { pos: 1, opacity: 1 }] } },
  { label: "Warm duotone", gradient: { color_stops: [{ pos: 0, color: [0.25, 0.02, 0.1] }, { pos: 1, color: [1, 0.85, 0.45] }], opacity_stops: [{ pos: 0, opacity: 1 }, { pos: 1, opacity: 1 }] } },
  {
    label: "Infrared",
    gradient: {
      color_stops: [
        { pos: 0, color: [0, 0, 0.2] },
        { pos: 0.35, color: [0.6, 0, 0.6] },
        { pos: 0.65, color: [1, 0.4, 0] },
        { pos: 1, color: [1, 1, 0.6] },
      ],
      opacity_stops: [{ pos: 0, opacity: 1 }, { pos: 1, opacity: 1 }],
    },
  },
];

export function gradientCss(g: Gradient): string {
  return `linear-gradient(to right, ${g.color_stops.map((s) => `${toCss(fromRgb3(s.color))} ${s.pos * 100}%`).join(", ")})`;
}

export function GradientMapEditor({ value, onChange }: { value: Extract<Adjustment, { type: "gradient-map" }>; onChange: Change<Adjustment> }) {
  const stops = value.gradient.color_stops;
  return (
    <div className="grid gap-3">
      <div className="h-6 w-full rounded-sm border border-line" style={{ background: gradientCss(value.gradient) }} />
      <div className="grid grid-cols-2 gap-1.5">
        {GRADIENT_PRESETS.map((p) => (
          <button key={p.label} type="button" onClick={() => onChange({ ...value, gradient: p.gradient }, true)} className="rounded border border-line p-1 text-left text-[11px] text-fg hover:border-accent">
            <span className="mb-1 block h-3 rounded-sm" style={{ background: gradientCss(p.gradient) }} />
            {p.label}
          </button>
        ))}
      </div>
      <div className="grid gap-2">
        {stops.map((s, i) => (
          <details key={i} className="rounded border border-line p-1.5 text-[11px] text-muted">
            <summary className="flex cursor-pointer items-center gap-2">
              <span className="h-3 w-3 rounded-sm border border-line" style={{ background: toCss(fromRgb3(s.color)) }} /> Stop {i + 1} at {Math.round(s.pos * 100)}%
            </summary>
            <div className="mt-2 grid gap-2">
              <ColorPicker value={fromRgb3(s.color)} onChange={(c, final) => onChange({ ...value, gradient: { ...value.gradient, color_stops: stops.map((x, j) => (j === i ? { ...x, color: rgb3(c) } : x)) } }, final)} />
            </div>
          </details>
        ))}
      </div>
      <Check label="Reverse" checked={value.reverse} onChange={(reverse) => onChange({ ...value, reverse }, true)} />
    </div>
  );
}

// ------------------------------------------------------------ LUT

export function LutEditor({ value, onChange }: { value: Extract<Adjustment, { type: "lut3d" }>; onChange: Change<Adjustment> }) {
  const [name, setName] = useState<string | null>(null);
  return (
    <div className="grid gap-2 text-xs text-muted">
      <p>Load a 3D lookup table in .cube format (Adobe/IRIDAS). The LUT is applied in the document's color space.</p>
      <label className="inline-flex w-fit cursor-pointer items-center rounded border border-line bg-raised px-3 py-1 text-fg hover:bg-hover">
        Choose .cube file…
        <input
          type="file"
          accept=".cube,text/plain"
          className="sr-only"
          onChange={(e) => {
            const f = e.currentTarget.files?.[0];
            if (!f) return;
            if (f.size > 64 * 1024 * 1024) {
              notifyError(new Error("The LUT file is too large."));
              return;
            }
            void f.text().then((t) => {
              try {
                const lut = parseCube(t);
                setName(f.name);
                onChange({ type: "lut3d", size: lut.size, data: lut.data }, true);
              } catch (err) {
                notifyError(err, "Invalid LUT");
              }
            });
          }}
        />
      </label>
      <span>{name ? `${name} — ${value.size}³ entries` : value.size > 2 ? `${value.size}³ LUT loaded` : "Identity (no file loaded)"}</span>
    </div>
  );
}

/** Editor for any adjustment value (dispatches to custom editors). */
export function AdjustmentEditor({ value, onChange, params, custom, auto }: { value: Adjustment; onChange: Change<Adjustment>; params: Param[]; custom?: "levels" | "curves" | "gradient-map" | "lut"; auto?: AutoSource }) {
  const [hist, setHist] = useState<Histogram | null>(null);
  const docId = useDocs((s) => s.active);
  useEffect(() => {
    if ((custom === "levels" || custom === "curves") && docId !== null) {
      engine()
        .call("histogram", { doc: docId })
        .then(setHist)
        .catch(() => setHist(null));
    }
  }, [custom, docId]);
  if (custom === "levels" && value.type === "levels") return <LevelsEditor value={value} onChange={onChange} hist={hist} auto={auto} />;
  if (custom === "curves" && value.type === "curves") return <CurvesEditor value={value} onChange={onChange} hist={hist} />;
  if (custom === "gradient-map" && value.type === "gradient-map") return <GradientMapEditor value={value} onChange={onChange} />;
  if (custom === "lut" && value.type === "lut3d") return <LutEditor value={value} onChange={onChange} />;
  if (params.length === 0) return <p className="text-xs text-muted">This adjustment has no settings.</p>;
  return <ParamEditor params={params} value={value} onChange={onChange} />;
}
