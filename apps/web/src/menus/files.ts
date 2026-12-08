import { openFiles, placeFile } from "../state/actions";
import { useDocs } from "../state/docs";
import { notifyError } from "../state/ui";

const ACCEPT = "image/*,.rvl,.psd,.psb,.ora,.tif,.tiff,.exr,.avif,.heic,.heif,.jxl,.svg";

function pick(multiple: boolean): Promise<File[]> {
  return new Promise((resolve) => {
    const input = document.createElement("input");
    input.type = "file";
    input.accept = ACCEPT;
    input.multiple = multiple;
    input.onchange = () => resolve([...(input.files ?? [])]);
    input.oncancel = () => resolve([]);
    input.click();
  });
}

export async function openFilePicker(): Promise<void> {
  const files = await pick(true);
  if (files.length) await openFiles(files);
}

export async function placeFilePicker(smart: boolean): Promise<void> {
  const [file] = await pick(false);
  if (file) await placeFile(file, smart);
}

/** Pastes an image from the clipboard as a layer (or a new document). */
export async function pasteFromClipboard(asNewDocument = false): Promise<void> {
  if (!navigator.clipboard?.read) {
    notifyError(new Error("This browser does not allow reading images from the clipboard. Use Ctrl+V on the canvas, or open the file instead."));
    return;
  }
  try {
    const items = await navigator.clipboard.read();
    for (const item of items) {
      const type = item.types.find((t) => t.startsWith("image/"));
      if (!type) continue;
      const blob = await item.getType(type);
      const file = new File([blob], `Pasted.${type.split("/")[1] ?? "png"}`, { type });
      if (asNewDocument || useDocs.getState().active === null) await openFiles([file]);
      else await placeFile(file, false);
      return;
    }
    notifyError(new Error("The clipboard does not contain an image."));
  } catch (e) {
    notifyError(e, "Paste failed");
  }
}

/** Handles native paste events (Ctrl+V) carrying image files. */
export function installPasteHandler(): () => void {
  const onPaste = (e: ClipboardEvent) => {
    const t = e.target as HTMLElement | null;
    if (t && (t.tagName === "INPUT" || t.tagName === "TEXTAREA" || t.isContentEditable)) return;
    const files = [...(e.clipboardData?.files ?? [])].filter((f) => f.type.startsWith("image/"));
    if (!files.length) return;
    e.preventDefault();
    if (useDocs.getState().active === null) void openFiles(files);
    else for (const f of files) void placeFile(f, false);
  };
  window.addEventListener("paste", onPaste);
  return () => window.removeEventListener("paste", onPaste);
}
