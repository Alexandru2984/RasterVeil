import { openFiles, placeFile } from "../state/actions";
import { useDocs } from "../state/docs";
import { notifyError } from "../state/ui";

export const IMAGE_ACCEPT = "image/*,.rvl,.psd,.psb,.ora,.tif,.tiff,.dng,.cr2,.nef,.arw,.orf,.pef,.rw2,.srw,.raf,.exr,.avif,.heic,.heif,.jxl,.svg";

/**
 * Shows the browser's file picker and passes the chosen files to `onFiles`.
 * Only a change event delivers files: Firefox may report a cancel before
 * the change of a successful pick (observed under Playwright), so a
 * cancel does not end the pick. `directory` picks a folder (all its files).
 */
export function pickFiles(opts: { accept?: string; multiple?: boolean; directory?: boolean }, onFiles: (files: File[]) => void): void {
  const input = document.createElement("input");
  input.type = "file";
  input.accept = opts.accept ?? IMAGE_ACCEPT;
  input.multiple = opts.multiple ?? false;
  if (opts.directory) input.webkitdirectory = true;
  input.onchange = () => {
    const files = [...(input.files ?? [])];
    if (files.length) onFiles(files);
  };
  input.click();
}

function pick(multiple: boolean, onFiles: (files: File[]) => void): void {
  pickFiles({ multiple }, onFiles);
}

export function openFilePicker(): void {
  pick(true, (files) => void openFiles(files));
}

export function placeFilePicker(smart: boolean): void {
  pick(false, ([file]) => {
    if (file) void placeFile(file, smart);
  });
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
