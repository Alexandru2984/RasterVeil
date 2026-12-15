import type { CameraRawSettings, CameraRawWheel, Filter } from "@rasterveil/wasm-bridge";
import { type ReactNode, useState } from "react";
import { Section, Segmented, Slider } from "../ui/controls";

const WHEEL: CameraRawWheel = { hue: 0, saturation: 0, luminance: 0 };

/** Settings that leave the image unchanged. */
export const CAMERA_RAW_DEFAULTS: CameraRawSettings = {
  temperature: 0,
  tint: 0,
  exposure: 0,
  contrast: 0,
  highlights: 0,
  shadows: 0,
  whites: 0,
  blacks: 0,
  texture: 0,
  clarity: 0,
  dehaze: 0,
  vibrance: 0,
  saturation: 0,
  hsl: Array.from({ length: 8 }, () => [0, 0, 0] as [number, number, number]),
  grading: { shadows: WHEEL, midtones: WHEEL, highlights: WHEEL, global: WHEEL, blending: 50, balance: 0 },
  sharpening: { amount: 0, radius: 1, detail: 25, masking: 0 },
  noiseReduction: 0,
  colorNoiseReduction: 0,
  vignette: { amount: 0, midpoint: 50, roundness: 0, feather: 50, highlights: 0 },
};

export function cameraRawFilter(s: CameraRawSettings): Filter {
  return { type: "camera-raw", ...s };
}

/** The settings of a Camera Raw filter, completed with defaults. */
export function cameraRawSettings(f: Filter): CameraRawSettings {
  if (f.type !== "camera-raw") return CAMERA_RAW_DEFAULTS;
  const { type: _type, ...settings } = f;
  return { ...CAMERA_RAW_DEFAULTS, ...settings };
}

const BANDS = ["Red", "Orange", "Yellow", "Green", "Aqua", "Blue", "Purple", "Magenta"] as const;
type MixerMode = "hue" | "saturation" | "luminance";
type WheelKey = "shadows" | "midtones" | "highlights" | "global";

function Group({ label, children }: { label: string; children: ReactNode }) {
  return (
    <div className="grid gap-1.5">
      <div className="text-[10px] font-semibold uppercase tracking-wide text-muted">{label}</div>
      {children}
    </div>
  );
}

function Reset({ onClick, label }: { onClick: () => void; label: string }) {
  return (
    <button type="button" aria-label={`Reset ${label}`} className="rounded px-1.5 text-[10px] text-muted hover:bg-hover hover:text-fg" onClick={onClick}>
      Reset
    </button>
  );
}

/** The panels of the Camera Raw Filter, editing `value`. */
export function CameraRawPanels({ value, onChange }: { value: CameraRawSettings; onChange: (v: CameraRawSettings) => void }) {
  const [mixer, setMixer] = useState<MixerMode>("hue");
  const [wheel, setWheel] = useState<WheelKey>("midtones");
  const set = (patch: Partial<CameraRawSettings>) => onChange({ ...value, ...patch });
  type Scalar = { [K in keyof CameraRawSettings]: CameraRawSettings[K] extends number ? K : never }[keyof CameraRawSettings];
  const s = (key: Scalar, label: string, min = -100, max = 100, step = 1, decimals = 0, unit?: string) => (
    <Slider label={label} value={value[key]} min={min} max={max} step={step} decimals={decimals} unit={unit} onChange={(v) => set({ [key]: v })} />
  );
  const d = CAMERA_RAW_DEFAULTS;
  const mixerIndex = mixer === "hue" ? 0 : mixer === "saturation" ? 1 : 2;
  const grade = value.grading[wheel];
  const setGrade = (patch: Partial<CameraRawWheel>) => set({ grading: { ...value.grading, [wheel]: { ...grade, ...patch } } });
  const sharp = value.sharpening;
  const vig = value.vignette;
  return (
    <div className="-mx-4 -my-3">
      <Section title="Basic" actions={<Reset label="Basic" onClick={() => set({ temperature: 0, tint: 0, exposure: 0, contrast: 0, highlights: 0, shadows: 0, whites: 0, blacks: 0, texture: 0, clarity: 0, dehaze: 0, vibrance: 0, saturation: 0 })} />}>
        <div className="grid gap-3 px-4 py-3">
          <Group label="White balance">
            {s("temperature", "Temperature")}
            {s("tint", "Tint")}
          </Group>
          <Group label="Tone">
            {s("exposure", "Exposure", -5, 5, 0.05, 2)}
            {s("contrast", "Contrast")}
            {s("highlights", "Highlights")}
            {s("shadows", "Shadows")}
            {s("whites", "Whites")}
            {s("blacks", "Blacks")}
          </Group>
          <Group label="Presence">
            {s("texture", "Texture")}
            {s("clarity", "Clarity")}
            {s("dehaze", "Dehaze")}
            {s("vibrance", "Vibrance")}
            {s("saturation", "Saturation")}
          </Group>
        </div>
      </Section>
      <Section title="Detail" defaultOpen={false} actions={<Reset label="Detail" onClick={() => set({ sharpening: d.sharpening, noiseReduction: 0, colorNoiseReduction: 0 })} />}>
        <div className="grid gap-3 px-4 py-3">
          <Group label="Sharpening">
            <Slider label="Sharpening" value={sharp.amount} min={0} max={150} onChange={(amount) => set({ sharpening: { ...sharp, amount } })} />
            <Slider label="Radius" value={sharp.radius} min={0.5} max={3} step={0.1} decimals={1} unit="px" onChange={(radius) => set({ sharpening: { ...sharp, radius } })} />
            <Slider label="Detail" value={sharp.detail} min={0} max={100} onChange={(detail) => set({ sharpening: { ...sharp, detail } })} />
            <Slider label="Masking" value={sharp.masking} min={0} max={100} onChange={(masking) => set({ sharpening: { ...sharp, masking } })} />
          </Group>
          <Group label="Noise reduction">
            {s("noiseReduction", "Noise reduction", 0, 100)}
            {s("colorNoiseReduction", "Color noise reduction", 0, 100)}
          </Group>
        </div>
      </Section>
      <Section title="Color Mixer" defaultOpen={false} actions={<Reset label="Color Mixer" onClick={() => set({ hsl: d.hsl })} />}>
        <div className="grid gap-2 px-4 py-3">
          <Segmented
            ariaLabel="Color mixer adjustment"
            value={mixer}
            onChange={setMixer}
            options={[
              { value: "hue", label: "Hue" },
              { value: "saturation", label: "Saturation" },
              { value: "luminance", label: "Luminance" },
            ]}
          />
          {BANDS.map((band, i) => (
            <Slider
              key={band}
              label={`${band} ${mixer}`}
              value={value.hsl[i]?.[mixerIndex] ?? 0}
              min={-100}
              max={100}
              onChange={(v) => set({ hsl: value.hsl.map((b, j) => (j === i ? (b.map((x, k) => (k === mixerIndex ? v : x)) as [number, number, number]) : b)) })}
            />
          ))}
        </div>
      </Section>
      <Section title="Color Grading" defaultOpen={false} actions={<Reset label="Color Grading" onClick={() => set({ grading: d.grading })} />}>
        <div className="grid gap-2 px-4 py-3">
          <Segmented
            ariaLabel="Color grading range"
            value={wheel}
            onChange={setWheel}
            options={[
              { value: "shadows", label: "Shadows" },
              { value: "midtones", label: "Midtones" },
              { value: "highlights", label: "Highlights" },
              { value: "global", label: "Global" },
            ]}
          />
          <div className="h-2 rounded" aria-hidden style={{ background: "linear-gradient(to right, #f00, #ff0, #0f0, #0ff, #00f, #f0f, #f00)" }} />
          <Slider label="Hue" value={grade.hue} min={0} max={360} unit="°" onChange={(hue) => setGrade({ hue })} />
          <Slider label="Saturation" value={grade.saturation} min={0} max={100} onChange={(saturation) => setGrade({ saturation })} />
          <Slider label="Luminance" value={grade.luminance} min={-100} max={100} onChange={(luminance) => setGrade({ luminance })} />
          <div className="mt-1 border-t border-line pt-2" />
          <Slider label="Blending" value={value.grading.blending} min={0} max={100} onChange={(blending) => set({ grading: { ...value.grading, blending } })} />
          <Slider label="Balance" value={value.grading.balance} min={-100} max={100} onChange={(balance) => set({ grading: { ...value.grading, balance } })} />
        </div>
      </Section>
      <Section title="Effects" defaultOpen={false} actions={<Reset label="Effects" onClick={() => set({ vignette: d.vignette })} />}>
        <div className="grid gap-2 px-4 py-3">
          <Group label="Vignette">
            <Slider label="Vignette" value={vig.amount} min={-100} max={100} onChange={(amount) => set({ vignette: { ...vig, amount } })} />
            <Slider label="Midpoint" value={vig.midpoint} min={0} max={100} onChange={(midpoint) => set({ vignette: { ...vig, midpoint } })} />
            <Slider label="Roundness" value={vig.roundness} min={-100} max={100} onChange={(roundness) => set({ vignette: { ...vig, roundness } })} />
            <Slider label="Feather" value={vig.feather} min={0} max={100} onChange={(feather) => set({ vignette: { ...vig, feather } })} />
            <Slider label="Highlights" value={vig.highlights} min={0} max={100} onChange={(highlights) => set({ vignette: { ...vig, highlights } })} />
          </Group>
        </div>
      </Section>
    </div>
  );
}
