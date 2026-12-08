import type { Rgba } from "@rasterveil/wasm-bridge";
import { useEffect, useRef, useState, type PointerEvent as ReactPointerEvent } from "react";
import { fromHex, hsvToRgb, rgbToHsv, toCss, toHex, type Hsv } from "../lib/color";
import { NumberInput } from "./controls";

/**
 * HSV color picker: saturation/value square, hue strip, hex and RGB fields.
 * `onChange(c, final)` — `final` is true when a drag ends or a field commits.
 */
export function ColorPicker({ value, onChange, alpha = false }: { value: Rgba; onChange: (c: Rgba, final: boolean) => void; alpha?: boolean }) {
  const [hsv, setHsv] = useState<Hsv>(() => rgbToHsv(value));
  const last = useRef(value);
  // Keep hue stable for greys: only resync when the color changes externally.
  useEffect(() => {
    if (toHex(value) !== toHex(last.current) || value.a !== last.current.a) {
      const h = rgbToHsv(value);
      setHsv((cur) => ({ ...h, h: h.s === 0 || h.v === 0 ? cur.h : h.h }));
      last.current = value;
    }
  }, [value]);

  const emit = (next: Hsv, final: boolean) => {
    setHsv(next);
    const c = hsvToRgb(next, value.a);
    last.current = c;
    onChange(c, final);
  };

  const drag = (el: HTMLElement, e: ReactPointerEvent, fn: (x: number, y: number) => Hsv) => {
    el.setPointerCapture(e.pointerId);
    const r = el.getBoundingClientRect();
    const at = (ev: { clientX: number; clientY: number }) => fn(Math.min(1, Math.max(0, (ev.clientX - r.left) / r.width)), Math.min(1, Math.max(0, (ev.clientY - r.top) / r.height)));
    let cur = at(e);
    emit(cur, false);
    const move = (ev: PointerEvent) => {
      cur = at(ev);
      emit(cur, false);
    };
    const up = () => {
      el.removeEventListener("pointermove", move);
      el.removeEventListener("pointerup", up);
      el.removeEventListener("pointercancel", up);
      emit(cur, true);
    };
    el.addEventListener("pointermove", move);
    el.addEventListener("pointerup", up);
    el.addEventListener("pointercancel", up);
  };

  const rgb = [value.r, value.g, value.b].map((v) => Math.round(v * 255));
  const hue = hsvToRgb({ h: hsv.h, s: 1, v: 1 });
  return (
    <div className="grid gap-2">
      <div
        role="slider"
        aria-label="Saturation and brightness"
        aria-valuetext={`saturation ${Math.round(hsv.s * 100)}%, brightness ${Math.round(hsv.v * 100)}%`}
        tabIndex={0}
        className="relative h-32 w-full cursor-crosshair touch-none rounded-sm"
        style={{ background: `linear-gradient(to top, #000, transparent), linear-gradient(to right, #fff, ${toCss(hue)})` }}
        onPointerDown={(e) => drag(e.currentTarget, e, (x, y) => ({ h: hsv.h, s: x, v: 1 - y }))}
        onKeyDown={(e) => {
          const d = e.shiftKey ? 0.1 : 0.01;
          const k: Record<string, Partial<Hsv>> = { ArrowLeft: { s: hsv.s - d }, ArrowRight: { s: hsv.s + d }, ArrowUp: { v: hsv.v + d }, ArrowDown: { v: hsv.v - d } };
          const p = k[e.key];
          if (!p) return;
          e.preventDefault();
          e.stopPropagation();
          emit({ h: hsv.h, s: Math.min(1, Math.max(0, p.s ?? hsv.s)), v: Math.min(1, Math.max(0, p.v ?? hsv.v)) }, true);
        }}
      >
        <span className="pointer-events-none absolute h-3 w-3 -translate-x-1/2 -translate-y-1/2 rounded-full border-2 border-white shadow-[0_0_0_1px_#000]" style={{ left: `${hsv.s * 100}%`, top: `${(1 - hsv.v) * 100}%` }} />
      </div>
      <div
        role="slider"
        aria-label="Hue"
        aria-valuemin={0}
        aria-valuemax={360}
        aria-valuenow={Math.round(hsv.h)}
        tabIndex={0}
        className="relative h-3 w-full cursor-pointer touch-none rounded-sm"
        style={{ background: "linear-gradient(to right, #f00, #ff0, #0f0, #0ff, #00f, #f0f, #f00)" }}
        onPointerDown={(e) => drag(e.currentTarget, e, (x) => ({ ...hsv, h: x * 360 }))}
        onKeyDown={(e) => {
          const d = e.key === "ArrowRight" ? 1 : e.key === "ArrowLeft" ? -1 : 0;
          if (!d) return;
          e.preventDefault();
          e.stopPropagation();
          emit({ ...hsv, h: (hsv.h + d * (e.shiftKey ? 10 : 1) + 360) % 360 }, true);
        }}
      >
        <span className="pointer-events-none absolute top-1/2 h-4 w-1.5 -translate-x-1/2 -translate-y-1/2 rounded-sm border border-white shadow-[0_0_0_1px_#000]" style={{ left: `${(hsv.h / 360) * 100}%` }} />
      </div>
      <div className="flex flex-wrap items-center gap-1.5">
        <span className="checker h-6 w-8 shrink-0 overflow-hidden rounded-sm border border-line">
          <span className="block h-full w-full" style={{ background: toCss(value) }} />
        </span>
        <label className="flex items-center gap-1 text-[11px] text-muted">
          #
          <input
            aria-label="Hex color"
            key={toHex(value)}
            defaultValue={toHex(value)}
            className="w-16 rounded border border-line bg-input px-1 py-0.5 font-mono text-xs text-fg outline-none focus:border-accent"
            onKeyDown={(e) => {
              e.stopPropagation();
              if (e.key === "Enter") e.currentTarget.blur();
            }}
            onBlur={(e) => {
              const c = fromHex(e.currentTarget.value);
              if (c) {
                c.a = value.a;
                last.current = c;
                setHsv(rgbToHsv(c));
                onChange(c, true);
              } else e.currentTarget.value = toHex(value);
            }}
          />
        </label>
        {(["R", "G", "B"] as const).map((ch, i) => (
          <label key={ch} className="flex items-center gap-0.5 text-[11px] text-muted">
            {ch}
            <NumberInput
              ariaLabel={ch}
              className="w-10"
              value={rgb[i] ?? 0}
              min={0}
              max={255}
              onChange={(v) => {
                const c = { ...value, [ch.toLowerCase()]: v / 255 } as Rgba;
                last.current = c;
                setHsv(rgbToHsv(c));
                onChange(c, true);
              }}
            />
          </label>
        ))}
      </div>
      {alpha && (
        <label className="flex items-center gap-2 text-[11px] text-muted">
          Opacity
          <input type="range" className="flex-1 accent-accent" min={0} max={100} value={Math.round(value.a * 100)} onChange={(e) => onChange({ ...value, a: Number(e.currentTarget.value) / 100 }, false)} onPointerUp={() => onChange(value, true)} />
          <span className="w-8 text-right tabular-nums">{Math.round(value.a * 100)}%</span>
        </label>
      )}
    </div>
  );
}
