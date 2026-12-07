import { useEffect, useState } from "react";
import { cx } from "../ui/controls";

/** Renders a thumbnail Blob over a checkerboard. */
export function ProjectThumb({ blob, className }: { blob: Blob | null; className?: string }) {
  const [url, setUrl] = useState<string | null>(null);
  useEffect(() => {
    if (!blob) {
      setUrl(null);
      return;
    }
    const u = URL.createObjectURL(blob);
    setUrl(u);
    return () => URL.revokeObjectURL(u);
  }, [blob]);
  return <div className={cx("checker flex items-center justify-center overflow-hidden rounded-sm", className)}>{url && <img src={url} alt="" className="max-h-full max-w-full object-contain" />}</div>;
}
