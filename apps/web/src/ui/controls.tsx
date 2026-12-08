// Shared UI primitives (dark, dense, keyboard accessible).

import * as RadixDialog from "@radix-ui/react-dialog";
import * as RadixSlider from "@radix-ui/react-slider";
import * as RadixTooltip from "@radix-ui/react-tooltip";
import { X } from "lucide-react";
import { useEffect, useId, useRef, useState, type ButtonHTMLAttributes, type ReactNode } from "react";
import { clamp, round } from "../lib/format";

export function cx(...c: (string | false | null | undefined)[]): string {
  return c.filter(Boolean).join(" ");
}

type Variant = "default" | "primary" | "ghost" | "danger";

export function Button({ variant = "default", className, ...rest }: ButtonHTMLAttributes<HTMLButtonElement> & { variant?: Variant }) {
  return (
    <button
      type="button"
      {...rest}
      className={cx(
        "inline-flex h-7 items-center justify-center gap-1.5 rounded px-3 text-xs font-medium transition-colors disabled:cursor-not-allowed disabled:opacity-40",
        "focus-visible:outline focus-visible:outline-2 focus-visible:outline-accent",
        variant === "primary" && "bg-accent text-white hover:bg-accent-hover",
        variant === "default" && "border border-line bg-raised text-fg hover:bg-hover",
        variant === "ghost" && "text-fg hover:bg-hover",
        variant === "danger" && "bg-danger text-white hover:brightness-110",
        className,
      )}
    />
  );
}

export function Tip({ label, children, side = "bottom" }: { label: ReactNode; children: ReactNode; side?: "top" | "bottom" | "left" | "right" }) {
  return (
    <RadixTooltip.Root delayDuration={400}>
      <RadixTooltip.Trigger asChild>{children}</RadixTooltip.Trigger>
      <RadixTooltip.Portal>
        <RadixTooltip.Content side={side} sideOffset={6} className="z-50 rounded border border-line bg-panel-2 px-2 py-1 text-[11px] text-fg shadow-lg">
          {label}
        </RadixTooltip.Content>
      </RadixTooltip.Portal>
    </RadixTooltip.Root>
  );
}

export function IconButton({
  label,
  shortcut,
  active,
  className,
  children,
  side,
  ...rest
}: ButtonHTMLAttributes<HTMLButtonElement> & { label: string; shortcut?: string; active?: boolean; side?: "top" | "bottom" | "left" | "right" }) {
  return (
    <Tip
      side={side}
      label={
        <span>
          {label}
          {shortcut && <span className="ml-2 text-muted">{shortcut}</span>}
        </span>
      }
    >
      <button
        type="button"
        aria-label={label}
        aria-pressed={active}
        {...rest}
        className={cx(
          "inline-flex h-7 w-7 items-center justify-center rounded text-fg transition-colors disabled:opacity-30",
          "focus-visible:outline focus-visible:outline-2 focus-visible:outline-accent",
          active ? "bg-accent/25 text-white" : "hover:bg-hover",
          className,
        )}
      >
        {children}
      </button>
    </Tip>
  );
}

/** Numeric input that accepts typed values, arrow keys, and validates on commit. */
export function NumberInput({
  value,
  onChange,
  min = -Infinity,
  max = Infinity,
  step = 1,
  decimals = 0,
  unit,
  className,
  ariaLabel,
  disabled,
}: {
  value: number;
  onChange: (v: number) => void;
  min?: number;
  max?: number;
  step?: number;
  decimals?: number;
  unit?: string;
  className?: string;
  ariaLabel?: string;
  disabled?: boolean;
}) {
  const [text, setText] = useState(String(round(value, decimals)));
  const focused = useRef(false);
  useEffect(() => {
    if (!focused.current) setText(String(round(value, decimals)));
  }, [value, decimals]);
  const commit = (t: string) => {
    const v = Number(t.replace(",", "."));
    if (Number.isFinite(v)) {
      const c = clamp(round(v, decimals), min, max);
      onChange(c);
      setText(String(c));
    } else setText(String(round(value, decimals)));
  };
  return (
    <span className={cx("inline-flex items-center rounded border border-line bg-input focus-within:border-accent", className)}>
      <input
        aria-label={ariaLabel}
        disabled={disabled}
        inputMode="decimal"
        className="w-full min-w-0 bg-transparent px-1.5 py-0.5 text-right text-xs tabular-nums text-fg outline-none disabled:opacity-50"
        value={text}
        onFocus={(e) => {
          focused.current = true;
          e.currentTarget.select();
        }}
        onBlur={(e) => {
          focused.current = false;
          commit(e.currentTarget.value);
        }}
        onChange={(e) => setText(e.currentTarget.value)}
        onKeyDown={(e) => {
          if (e.key === "Enter") {
            commit(e.currentTarget.value);
            e.currentTarget.blur();
          } else if (e.key === "Escape") {
            setText(String(round(value, decimals)));
            e.currentTarget.blur();
          } else if (e.key === "ArrowUp" || e.key === "ArrowDown") {
            e.preventDefault();
            const k = (e.shiftKey ? 10 : 1) * step * (e.key === "ArrowUp" ? 1 : -1);
            const v = clamp(round(value + k, decimals), min, max);
            onChange(v);
            setText(String(v));
          }
          e.stopPropagation();
        }}
      />
      {unit && <span className="pr-1.5 text-[10px] text-muted">{unit}</span>}
    </span>
  );
}

/** Labeled slider with a numeric field. `onCommit` fires when dragging ends. */
export function Slider({
  label,
  value,
  onChange,
  onCommit,
  min,
  max,
  step = 1,
  decimals = 0,
  unit,
  display,
  className,
  disabled,
}: {
  label: string;
  value: number;
  onChange: (v: number) => void;
  onCommit?: (v: number) => void;
  min: number;
  max: number;
  step?: number;
  decimals?: number;
  unit?: string;
  /** Maps the value to the number shown in the field (e.g. 0–1 → 0–100 %). */
  display?: { to: (v: number) => number; from: (v: number) => number; decimals?: number };
  className?: string;
  disabled?: boolean;
}) {
  const id = useId();
  const shown = display ? display.to(value) : value;
  return (
    <div className={cx("grid grid-cols-[1fr_4.5rem] items-center gap-x-2 gap-y-1", className)}>
      <label htmlFor={id} className="truncate text-[11px] text-muted">
        {label}
      </label>
      <NumberInput
        ariaLabel={label}
        disabled={disabled}
        value={shown}
        decimals={display?.decimals ?? decimals}
        min={display ? Math.min(display.to(min), display.to(max)) : min}
        max={display ? Math.max(display.to(min), display.to(max)) : max}
        step={display ? Math.abs(display.to(step) - display.to(0)) || 1 : step}
        unit={unit}
        onChange={(v) => {
          const x = display ? display.from(v) : v;
          onChange(x);
          onCommit?.(x);
        }}
      />
      <RadixSlider.Root
        id={id}
        disabled={disabled}
        className="relative col-span-2 flex h-3.5 touch-none select-none items-center"
        min={min}
        max={max}
        step={step}
        value={[clamp(value, min, max)]}
        onValueChange={(v) => onChange(v[0] ?? value)}
        onValueCommit={(v) => onCommit?.(v[0] ?? value)}
        aria-label={label}
      >
        <RadixSlider.Track className="relative h-[3px] grow rounded bg-line">
          <RadixSlider.Range className="absolute h-full rounded bg-accent" />
        </RadixSlider.Track>
        <RadixSlider.Thumb className="block h-3 w-3 rounded-full border border-white/70 bg-fg shadow focus-visible:outline focus-visible:outline-2 focus-visible:outline-accent" />
      </RadixSlider.Root>
    </div>
  );
}

export const percent = { to: (v: number) => v * 100, from: (v: number) => v / 100, decimals: 0 };

export function Select<T extends string>({
  value,
  onChange,
  options,
  className,
  ariaLabel,
  disabled,
}: {
  value: T;
  onChange: (v: T) => void;
  options: readonly (readonly [T, string] | { value: T; label: string; divider?: boolean })[];
  className?: string;
  ariaLabel?: string;
  disabled?: boolean;
}) {
  return (
    <select
      aria-label={ariaLabel}
      disabled={disabled}
      value={value}
      onChange={(e) => onChange(e.currentTarget.value as T)}
      onKeyDown={(e) => e.stopPropagation()}
      className={cx("h-6 rounded border border-line bg-input px-1 text-xs text-fg outline-none focus:border-accent disabled:opacity-50", className)}
    >
      {options.map((o) => {
        const [v, l] = Array.isArray(o) ? o : [(o as { value: T }).value, (o as { label: string }).label];
        return (
          <option key={v} value={v}>
            {l}
          </option>
        );
      })}
    </select>
  );
}

export function Check({ label, checked, onChange, disabled, title }: { label: ReactNode; checked: boolean; onChange: (v: boolean) => void; disabled?: boolean; title?: string }) {
  return (
    <label className={cx("inline-flex cursor-pointer select-none items-center gap-1.5 text-xs text-fg", disabled && "cursor-not-allowed opacity-50")} title={title}>
      <input type="checkbox" className="h-3.5 w-3.5 accent-accent" checked={checked} disabled={disabled} onChange={(e) => onChange(e.currentTarget.checked)} />
      {label}
    </label>
  );
}

export function Field({ label, children, className }: { label: string; children: ReactNode; className?: string }) {
  return (
    <label className={cx("flex items-center justify-between gap-3 text-xs", className)}>
      <span className="text-muted">{label}</span>
      {children}
    </label>
  );
}

export function Dialog({
  open,
  onClose,
  title,
  children,
  footer,
  width = "w-[26rem]",
  modal = true,
}: {
  open: boolean;
  onClose: () => void;
  title: string;
  children: ReactNode;
  footer?: ReactNode;
  width?: string;
  /** Non-modal dialogs leave the canvas visible without a backdrop (previews). */
  modal?: boolean;
}) {
  return (
    <RadixDialog.Root open={open} onOpenChange={(o) => !o && onClose()} modal={modal}>
      <RadixDialog.Portal>
        {modal && <RadixDialog.Overlay className="fixed inset-0 z-40 bg-black/40" />}
        <RadixDialog.Content
          onKeyDown={(e) => e.stopPropagation()}
          onPointerDownOutside={(e) => !modal && e.preventDefault()}
          onInteractOutside={(e) => !modal && e.preventDefault()}
          className={cx(
            "fixed z-50 flex max-h-[90vh] flex-col rounded-md border border-line bg-panel text-fg shadow-2xl focus:outline-none",
            modal ? "left-1/2 top-1/2 -translate-x-1/2 -translate-y-1/2" : "right-[21rem] top-16",
            width,
          )}
        >
          <div className="flex items-center justify-between border-b border-line px-4 py-2.5">
            <RadixDialog.Title className="text-sm font-semibold">{title}</RadixDialog.Title>
            <RadixDialog.Close aria-label="Close" className="rounded p-1 text-muted hover:bg-hover hover:text-fg">
              <X size={14} />
            </RadixDialog.Close>
          </div>
          <RadixDialog.Description className="sr-only">{title}</RadixDialog.Description>
          <div className="min-h-0 flex-1 overflow-y-auto px-4 py-3">{children}</div>
          {footer && <div className="flex justify-end gap-2 border-t border-line px-4 py-2.5">{footer}</div>}
        </RadixDialog.Content>
      </RadixDialog.Portal>
    </RadixDialog.Root>
  );
}

export function Section({ title, children, actions, defaultOpen = true }: { title: string; children: ReactNode; actions?: ReactNode; defaultOpen?: boolean }) {
  const [open, setOpen] = useState(defaultOpen);
  return (
    <section className="border-b border-line">
      <header className="flex h-7 items-center justify-between bg-panel-2 pl-2 pr-1">
        <button type="button" className="flex flex-1 items-center gap-1 text-left text-[11px] font-semibold uppercase tracking-wide text-muted hover:text-fg" onClick={() => setOpen(!open)} aria-expanded={open}>
          <span className={cx("inline-block transition-transform", open ? "rotate-90" : "")}>▸</span>
          {title}
        </button>
        {actions}
      </header>
      {open && children}
    </section>
  );
}

/** Segmented single-choice control. */
export function Segmented<T extends string>({ value, onChange, options, ariaLabel }: { value: T; onChange: (v: T) => void; options: readonly { value: T; label: ReactNode; title?: string }[]; ariaLabel: string }) {
  return (
    <div role="radiogroup" aria-label={ariaLabel} className="inline-flex rounded border border-line bg-input p-0.5">
      {options.map((o) => (
        <button
          type="button"
          role="radio"
          aria-checked={o.value === value}
          // Named explicitly: inside a <label> (Field), the first button
          // would otherwise take the field's label as its name.
          aria-label={typeof o.label === "string" ? o.label : o.title}
          key={o.value}
          title={o.title}
          onClick={() => onChange(o.value)}
          className={cx("inline-flex h-5 min-w-6 items-center justify-center rounded px-1.5 text-[11px]", o.value === value ? "bg-accent text-white" : "text-fg hover:bg-hover")}
        >
          {o.label}
        </button>
      ))}
    </div>
  );
}
