import * as DropdownMenu from "@radix-ui/react-dropdown-menu";
import {
  BrushCleaning,
  Grid2x2,
  History,
  Palette,
  Pencil,
  Replace,
  Wand,
  Bandage,
  Blend,
  Brush,
  Circle,
  Combine,
  Crop,
  Droplet,
  Droplets,
  Eraser,
  FingerprintPattern,
  Flame,
  Hand,
  Hexagon,
  Lasso,
  LassoSelect,
  Frame,
  Move,
  PaintBucket,
  PaintbrushVertical,
  PenTool,
  MousePointer,
  MousePointer2,
  Pipette,
  RectangleHorizontal,
  RotateCcw,
  ArrowLeftRight,
  Box,
  CircleDotDashed,
  MoveDiagonal,
  Pin,
  Scaling,
  Slash,
  Sparkles,
  Square,
  Stamp,
  Sun,
  Triangle,
  Type,
  WandSparkles,
  WavesHorizontal,
  ZoomIn,
  type LucideIcon,
} from "lucide-react";
import { useState } from "react";
import { toCss } from "../lib/color";
import { useDocs } from "../state/docs";
import { useTools, type ToolId } from "../state/tools";
import { useUi } from "../state/ui";
import { TOOL_GROUPS } from "../tools";
import { toggleQuickMask } from "../menus/actions";
import { cx, Tip } from "../ui/controls";

export const TOOL_ICONS: Record<ToolId, LucideIcon> = {
  move: Move,
  artboard: Frame,
  transform: Scaling,
  "puppet-warp": Pin,
  "perspective-warp": Box,
  "marquee-rect": Square,
  "marquee-ellipse": Circle,
  lasso: Lasso,
  "polygon-lasso": LassoSelect,
  "magic-wand": WandSparkles,
  "quick-selection": PaintbrushVertical,
  crop: Crop,
  eyedropper: Pipette,
  "spot-heal": Sparkles,
  heal: Bandage,
  patch: Combine,
  "content-aware-move": MoveDiagonal,
  brush: Brush,
  pencil: Pencil,
  "color-replace": Replace,
  mixer: Palette,
  "history-brush": History,
  "pattern-stamp": Grid2x2,
  "background-eraser": BrushCleaning,
  "magic-eraser": Wand,
  clone: Stamp,
  eraser: Eraser,
  gradient: Blend,
  bucket: PaintBucket,
  blur: Droplet,
  sharpen: Triangle,
  smudge: FingerprintPattern,
  dodge: Sun,
  burn: Flame,
  sponge: Droplets,
  pen: PenTool,
  "path-select": MousePointer2,
  "direct-select": MousePointer,
  text: Type,
  "shape-rect": RectangleHorizontal,
  "shape-ellipse": Circle,
  "shape-polygon": Hexagon,
  "shape-line": Slash,
  hand: Hand,
  zoom: ZoomIn,
  liquify: WavesHorizontal,
};

function ToolSlot({ group }: { group: (typeof TOOL_GROUPS)[number] }) {
  const tool = useTools((s) => s.tool);
  const setTool = useTools((s) => s.setTool);
  const ready = useDocs((s) => s.active !== null);
  const inGroup = group.tools.find((t) => t.id === tool);
  const [last, setLast] = useState(group.tools[0]?.id ?? "move");
  const [menuOpen, setMenuOpen] = useState(false);
  const shown = inGroup ?? group.tools.find((t) => t.id === last) ?? group.tools[0];
  if (!shown) return null;
  const Icon = TOOL_ICONS[shown.id];
  const button = (
    <button
      type="button"
      aria-label={shown.label}
      aria-pressed={!!inGroup}
      disabled={!ready && shown.id !== "hand" && shown.id !== "zoom"}
      onClick={() => {
        setTool(shown.id);
        setLast(shown.id);
      }}
      className={cx("relative flex h-8 w-8 items-center justify-center rounded text-fg disabled:opacity-40", inGroup ? "bg-accent/30 text-white" : "hover:bg-hover")}
    >
      <Icon size={16} strokeWidth={1.75} />
      {group.tools.length > 1 && <span className="absolute bottom-0.5 right-0.5 h-0 w-0 border-l-[4px] border-t-[4px] border-l-transparent border-t-muted" style={{ transform: "rotate(-90deg)" }} />}
    </button>
  );
  if (group.tools.length === 1) {
    return (
      <Tip side="right" label={`${shown.label} (${shown.key})`}>
        {button}
      </Tip>
    );
  }
  return (
    <DropdownMenu.Root modal={false} open={menuOpen} onOpenChange={setMenuOpen}>
      <Tip side="right" label={`${shown.label} (${shown.key}) — right-click for more`}>
        <DropdownMenu.Trigger
          asChild
          onPointerDown={(e) => e.button === 0 && e.preventDefault()}
          onContextMenu={(e) => {
            e.preventDefault();
            setMenuOpen(true);
          }}
        >
          {button}
        </DropdownMenu.Trigger>
      </Tip>
      <DropdownMenu.Portal>
        <DropdownMenu.Content side="right" align="start" sideOffset={6} className="z-50 min-w-[11rem] rounded-md border border-line bg-panel p-1 shadow-xl">
          {group.tools.map((t) => {
            const I = TOOL_ICONS[t.id];
            return (
              <DropdownMenu.Item
                key={t.id}
                onSelect={() => {
                  setTool(t.id);
                  setLast(t.id);
                }}
                className="flex h-7 cursor-default items-center gap-2 rounded-sm px-2 text-xs text-fg outline-none data-[highlighted]:bg-accent data-[highlighted]:text-white"
              >
                <I size={14} />
                <span className="flex-1">{t.label}</span>
                <span className="text-[10px] opacity-70">{t.key}</span>
              </DropdownMenu.Item>
            );
          })}
        </DropdownMenu.Content>
      </DropdownMenu.Portal>
    </DropdownMenu.Root>
  );
}

function QuickMaskButton() {
  const on = useDocs((s) => (s.active === null ? false : s.docs[s.active]?.target === "selection"));
  const hasDoc = useDocs((s) => s.active !== null);
  return (
    <Tip side="right" label={on ? "Exit Quick Mask Mode (Q)" : "Edit in Quick Mask Mode (Q)"}>
      <button
        type="button"
        aria-label="Quick Mask"
        aria-pressed={on}
        disabled={!hasDoc}
        onClick={toggleQuickMask}
        className={cx("mt-2 flex h-7 w-7 items-center justify-center rounded", on ? "bg-accent text-white" : "text-muted hover:bg-hover hover:text-fg disabled:opacity-40")}
      >
        <CircleDotDashed size={15} />
      </button>
    </Tip>
  );
}

function ColorWells() {
  const fg = useTools((s) => s.foreground);
  const bg = useTools((s) => s.background);
  const swap = useTools((s) => s.swapColors);
  const reset = useTools((s) => s.resetColors);
  const open = useUi((s) => s.openDialog);
  return (
    <div className="mt-2 w-10">
      <Tip side="right" label="Swap colors (X)">
        <button type="button" aria-label="Swap colors" onClick={swap} className="flex h-6 w-full items-center justify-center text-muted hover:text-fg">
          <ArrowLeftRight size={11} />
        </button>
      </Tip>
      <div className="relative h-12">
        <button type="button" aria-label="Background color" onClick={() => open({ kind: "color-picker", target: "background" })} className="absolute bottom-0 right-0 h-6 w-6 rounded-sm border border-white/60 shadow" style={{ background: toCss(bg) }} />
        <button type="button" aria-label="Foreground color" onClick={() => open({ kind: "color-picker", target: "foreground" })} className="absolute left-0 top-0 h-6 w-6 rounded-sm border border-white/60 shadow" style={{ background: toCss(fg) }} />
      </div>
      <Tip side="right" label="Default colors (D)">
        <button type="button" aria-label="Default colors" onClick={reset} className="flex h-6 w-full items-center justify-center text-muted hover:text-fg">
          <RotateCcw size={11} />
        </button>
      </Tip>
    </div>
  );
}

export function Toolbar() {
  return (
    <nav aria-label="Tools" className="flex w-11 shrink-0 flex-col items-center gap-0.5 overflow-y-auto border-r border-line bg-panel py-1.5">
      {TOOL_GROUPS.map((g, i) => (
        <ToolSlot key={i} group={g} />
      ))}
      <ColorWells />
      <QuickMaskButton />
    </nav>
  );
}
