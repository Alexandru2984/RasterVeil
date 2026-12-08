import { create } from "zustand";
import { ApiError, auth, cloud, sha256Hex, type CloudProject, type Transfer, type User } from "../api/client";
import { engine } from "../engine/client";
import { runOn } from "./actions";
import { useDocs } from "./docs";
import { notifyError, notifyWarnings, useUi } from "./ui";

interface AccountState {
  user: User | null;
  /** The session state has been fetched at least once. */
  checked: boolean;
  /** The account service answered (false when offline or not deployed). */
  available: boolean;
  transfer: { label: string; done: number; total: number; abort: () => void } | null;
  setUser: (u: User | null) => void;
  refresh: () => Promise<void>;
}

export const useAccount = create<AccountState>((set) => ({
  user: null,
  checked: false,
  available: true,
  transfer: null,
  setUser: (user) => set({ user }),
  refresh: async () => {
    try {
      const r = await auth.me();
      set({ user: r.user, checked: true, available: true });
    } catch (e) {
      set({ user: null, checked: true, available: !(e instanceof ApiError && (e.status === 0 || e.status >= 500 || e.status === 404)) });
    }
  },
}));

async function track<T>(label: string, t: Transfer<T>): Promise<T> {
  useAccount.setState({ transfer: { label, done: 0, total: 0, abort: t.abort } });
  try {
    return await t.promise;
  } finally {
    useAccount.setState({ transfer: null });
  }
}

export function setTransferProgress(done: number, total: number): void {
  const t = useAccount.getState().transfer;
  if (t) useAccount.setState({ transfer: { ...t, done, total } });
}

/**
 * Uploads the document as a new cloud version. Fails with a conflict instead
 * of overwriting when the cloud copy changed since this document was based on it.
 */
export async function saveToCloud(doc: number, opts: { asNew?: boolean } = {}): Promise<boolean> {
  const d = useDocs.getState().docs[doc];
  if (!d) return false;
  if (!useAccount.getState().user) {
    useUi.getState().openDialog({ kind: "account" });
    return false;
  }
  if (d.info.session !== "none") {
    useUi.getState().notify("warning", "Finish the current operation before saving.");
    return false;
  }
  try {
    useDocs.getState().patch(doc, { busy: "Preparing upload…" });
    const { bytes, thumbnail } = await engine().call("save-project", { doc });
    const hash = await sha256Hex(bytes);
    let link = opts.asNew ? null : d.cloud;
    if (!link) {
      const p = await cloud.create(d.info.name, d.info.width, d.info.height);
      link = { id: p.id, version: 0 };
    }
    useDocs.getState().patch(doc, { busy: null });
    const target = link;
    const v = await track(
      `Uploading “${d.info.name}”`,
      cloud.upload(target.id, bytes, hash, target.version, { width: d.info.width, height: d.info.height }, setTransferProgress),
    );
    useDocs.getState().patch(doc, { cloud: { id: target.id, version: v.version } });
    if (thumbnail) await cloud.putThumbnail(target.id, thumbnail).catch(() => undefined);
    await runOn(doc, { cmd: "mark-saved" });
    useUi.getState().notify("success", `Saved “${d.info.name}” to your account (version ${v.version}).`);
    return true;
  } catch (e) {
    if (e instanceof ApiError && e.code === "version_conflict") {
      useUi.getState().notify("warning", "The cloud copy changed since you opened it (another device or tab saved a newer version). Use File ▸ Save to Cloud as New to keep both, or open the newer version from Account ▸ Cloud.");
    } else if (!(e instanceof ApiError && e.code === "aborted")) notifyError(e, "Cloud save failed");
    return false;
  } finally {
    useDocs.getState().patch(doc, { busy: null });
  }
}

export async function openFromCloud(p: CloudProject, version = p.current_version): Promise<void> {
  try {
    const bytes = await track(`Downloading “${p.title}”`, cloud.download(p.id, version, setTransferProgress));
    const r = await engine().call("open-project", { bytes }, [bytes]);
    // Older versions open unlinked so saving them never overwrites newer work silently.
    useDocs.getState().add({ id: r.doc, info: r.info, projectId: null, cloud: version === p.current_version ? { id: p.id, version } : null });
    notifyWarnings(r.warnings);
  } catch (e) {
    if (!(e instanceof ApiError && e.code === "aborted")) notifyError(e, "Could not open the cloud project");
  }
}
