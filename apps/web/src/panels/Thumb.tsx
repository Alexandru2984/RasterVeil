import { useEffect, useRef, type MouseEvent } from "react";
import { engine } from "../engine/client";
import { cx } from "../ui/controls";

/** Layer or mask thumbnail, re-fetched when the layer revision changes. */
export function Thumb({ doc, layer, revision, mask, size = 36, className, onClick, selected, title }: { doc: number; layer: number; revision: number; mask: boolean; size?: number; className?: string; onClick?: (e: MouseEvent) => void; selected?: boolean; title?: string }) {
  const ref = useRef<HTMLCanvasElement>(null);
  useEffect(() => {
    let cancelled = false;
    const t = setTimeout(() => {
      const px = Math.round(size * Math.min(2, window.devicePixelRatio || 1));
      engine()
        .call("layer-thumbnail", { doc, layer, size: px, mask })
        .then((th) => {
          const c = ref.current;
          if (cancelled || !c) return;
          c.width = th.width;
          c.height = th.height;
          c.getContext("2d")?.putImageData(new ImageData(th.data, th.width, th.height), 0, 0);
        })
        .catch(() => undefined);
    }, 120);
    return () => {
      cancelled = true;
      clearTimeout(t);
    };
  }, [doc, layer, revision, mask, size]);
  return (
    <span
      title={title}
      onClick={onClick}
      className={cx("checker flex shrink-0 items-center justify-center overflow-hidden rounded-[2px] border", selected ? "border-white" : "border-line", className)}
      style={{ width: size, height: size }}
    >
      <canvas ref={ref} className="max-h-full max-w-full" style={{ imageRendering: "auto" }} />
    </span>
  );
}
