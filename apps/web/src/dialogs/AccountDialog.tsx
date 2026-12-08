import * as Tabs from "@radix-ui/react-tabs";
import { Clock, Cloud, Download, FolderOpen, LogOut, RefreshCw, Trash } from "lucide-react";
import { useEffect, useState, type FormEvent, type ReactNode } from "react";
import { account, auth, cloud, sessions, type CloudProject, type CloudVersion, type SessionInfo, type StorageUsage, type TotpSetup } from "../api/client";
import { formatBytes, formatDate } from "../lib/format";
import { openFromCloud, useAccount } from "../state/account";
import { notifyError, useUi } from "../state/ui";
import { Button, Dialog, cx } from "../ui/controls";

const close = () => useUi.getState().closeDialog();
const notify = (m: string) => useUi.getState().notify("success", m);

function Input({ label, type = "text", value, onChange, autoComplete, required = true, minLength, maxLength, inputMode, autoFocus }: { label: string; type?: string; value: string; onChange: (v: string) => void; autoComplete?: string; required?: boolean; minLength?: number; maxLength?: number; inputMode?: "numeric" | "text"; autoFocus?: boolean }) {
  return (
    <label className="grid gap-1 text-[11px] text-muted">
      {label}
      <input
        type={type}
        value={value}
        required={required}
        minLength={minLength}
        maxLength={maxLength}
        inputMode={inputMode}
        autoComplete={autoComplete}
        autoFocus={autoFocus}
        onKeyDown={(e) => e.stopPropagation()}
        onChange={(e) => onChange(e.currentTarget.value)}
        className="rounded border border-line bg-input px-2 py-1 text-xs text-fg outline-none focus:border-accent"
      />
    </label>
  );
}

function useSubmit<T>(fn: () => Promise<T>, onDone?: (r: T) => void) {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  return {
    busy,
    error,
    setError,
    submit: async (e?: FormEvent) => {
      e?.preventDefault();
      setBusy(true);
      setError(null);
      try {
        const r = await fn();
        onDone?.(r);
      } catch (err) {
        setError(err instanceof Error ? err.message : String(err));
      } finally {
        setBusy(false);
      }
    },
  };
}

function ErrorText({ error }: { error: string | null }) {
  return error ? (
    <p role="alert" className="text-[11px] text-danger">
      {error}
    </p>
  ) : null;
}

const PASSWORD_HINT = "At least 10 characters. Long passphrases and password managers are welcome; there is no maximum below 1024 characters.";

// ------------------------------------------------------------------ signed out

function SignIn({ onForgot }: { onForgot: () => void }) {
  const [email, setEmail] = useState("");
  const [password, setPassword] = useState("");
  const [step, setStep] = useState<"password" | "2fa">("password");
  const [code, setCode] = useState("");
  const [useRecovery, setUseRecovery] = useState(false);
  const setUser = useAccount((s) => s.setUser);
  const login = useSubmit(
    () => auth.login(email, password),
    (r) => {
      if (r.two_factor_required) setStep("2fa");
      else if (r.user) {
        setUser(r.user);
        notify(`Signed in as ${r.user.email}.`);
      }
    },
  );
  const second = useSubmit(
    () => auth.loginTwoFactor(useRecovery ? { recovery_code: code.trim() } : { code: code.replace(/\s/g, "") }),
    (r) => {
      setUser(r.user);
      notify(`Signed in as ${r.user.email}.`);
    },
  );
  if (step === "2fa") {
    return (
      <form className="grid gap-3" onSubmit={(e) => void second.submit(e)}>
        <p className="text-xs">{useRecovery ? "Enter one of your recovery codes. Each code works once." : "Enter the 6-digit code from your authenticator app."}</p>
        <Input label={useRecovery ? "Recovery code" : "Authentication code"} value={code} onChange={setCode} autoComplete="one-time-code" inputMode={useRecovery ? "text" : "numeric"} maxLength={useRecovery ? 32 : 8} autoFocus />
        <ErrorText error={second.error} />
        <div className="flex items-center justify-between">
          <button type="button" className="text-[11px] text-accent hover:underline" onClick={() => setUseRecovery(!useRecovery)}>
            {useRecovery ? "Use an authenticator code" : "Use a recovery code"}
          </button>
          <Button variant="primary" type="submit" disabled={second.busy}>
            Verify
          </Button>
        </div>
      </form>
    );
  }
  return (
    <form className="grid gap-3" onSubmit={(e) => void login.submit(e)}>
      <Input label="Email" type="email" value={email} onChange={setEmail} autoComplete="username" maxLength={254} autoFocus />
      <Input label="Password" type="password" value={password} onChange={setPassword} autoComplete="current-password" maxLength={1024} />
      <ErrorText error={login.error} />
      <div className="flex items-center justify-between">
        <button type="button" className="text-[11px] text-accent hover:underline" onClick={onForgot}>
          Forgot password?
        </button>
        <Button variant="primary" type="submit" disabled={login.busy}>
          {login.busy ? "Signing in…" : "Sign in"}
        </Button>
      </div>
    </form>
  );
}

function Register() {
  const [email, setEmail] = useState("");
  const [name, setName] = useState("");
  const [password, setPassword] = useState("");
  const [confirm, setConfirm] = useState("");
  const [done, setDone] = useState<string | null>(null);
  const reg = useSubmit(() => {
    if (password !== confirm) throw new Error("The passwords do not match.");
    return auth.register(email, password, name);
  }, (r) => setDone(r.message));
  if (done) return <p className="text-xs">{done}</p>;
  return (
    <form className="grid gap-3" onSubmit={(e) => void reg.submit(e)}>
      <Input label="Email" type="email" value={email} onChange={setEmail} autoComplete="email" maxLength={254} autoFocus />
      <Input label="Display name" value={name} onChange={setName} autoComplete="nickname" maxLength={80} />
      <Input label="Password" type="password" value={password} onChange={setPassword} autoComplete="new-password" minLength={10} maxLength={1024} />
      <Input label="Confirm password" type="password" value={confirm} onChange={setConfirm} autoComplete="new-password" minLength={10} maxLength={1024} />
      <p className="text-[11px] text-muted">{PASSWORD_HINT}</p>
      <ErrorText error={reg.error} />
      <div className="flex justify-end">
        <Button variant="primary" type="submit" disabled={reg.busy}>
          Create account
        </Button>
      </div>
    </form>
  );
}

function Forgot({ onBack }: { onBack: () => void }) {
  const [email, setEmail] = useState("");
  const [done, setDone] = useState<string | null>(null);
  const f = useSubmit(() => auth.forgotPassword(email), (r) => setDone(r.message));
  return done ? (
    <div className="grid gap-3 text-xs">
      <p>{done}</p>
      <Button onClick={onBack}>Back to sign in</Button>
    </div>
  ) : (
    <form className="grid gap-3" onSubmit={(e) => void f.submit(e)}>
      <p className="text-xs">We'll email a link to reset your password if an account exists for this address.</p>
      <Input label="Email" type="email" value={email} onChange={setEmail} autoComplete="email" maxLength={254} autoFocus />
      <ErrorText error={f.error} />
      <div className="flex justify-between">
        <Button type="button" variant="ghost" onClick={onBack}>
          Back
        </Button>
        <Button variant="primary" type="submit" disabled={f.busy}>
          Send reset link
        </Button>
      </div>
    </form>
  );
}

function ResetPassword({ token }: { token: string }) {
  const [password, setPassword] = useState("");
  const [confirm, setConfirm] = useState("");
  const [done, setDone] = useState<string | null>(null);
  const r = useSubmit(() => {
    if (password !== confirm) throw new Error("The passwords do not match.");
    return auth.resetPassword(token, password);
  }, (x) => setDone(x.message));
  return done ? (
    <p className="text-xs">{done}</p>
  ) : (
    <form className="grid gap-3" onSubmit={(e) => void r.submit(e)}>
      <p className="text-xs">Choose a new password. All other sessions will be signed out.</p>
      <Input label="New password" type="password" value={password} onChange={setPassword} autoComplete="new-password" minLength={10} maxLength={1024} autoFocus />
      <Input label="Confirm password" type="password" value={confirm} onChange={setConfirm} autoComplete="new-password" minLength={10} maxLength={1024} />
      <p className="text-[11px] text-muted">{PASSWORD_HINT}</p>
      <ErrorText error={r.error} />
      <div className="flex justify-end">
        <Button variant="primary" type="submit" disabled={r.busy}>
          Set password
        </Button>
      </div>
    </form>
  );
}

function VerifyEmail({ token }: { token: string }) {
  const [state, setState] = useState<{ ok: boolean; message: string } | null>(null);
  const refresh = useAccount((s) => s.refresh);
  useEffect(() => {
    auth
      .verifyEmail(token)
      .then((r) => {
        setState({ ok: true, message: r.message });
        void refresh();
      })
      .catch((e: unknown) => setState({ ok: false, message: e instanceof Error ? e.message : String(e) }));
  }, [token, refresh]);
  return <p className={cx("text-xs", state && !state.ok && "text-danger")}>{state ? state.message : "Verifying your email address…"}</p>;
}

// ------------------------------------------------------------------ signed in

function Row({ label, children }: { label: string; children: ReactNode }) {
  return (
    <div className="flex items-center justify-between gap-3 border-b border-line py-2 text-xs last:border-0">
      <span className="text-muted">{label}</span>
      <span className="flex items-center gap-2 text-right">{children}</span>
    </div>
  );
}

function Profile() {
  const user = useAccount((s) => s.user);
  const setUser = useAccount((s) => s.setUser);
  const [name, setName] = useState(user?.display_name ?? "");
  const save = useSubmit(() => account.update(name.trim()), (r) => {
    setUser(r.user);
    notify("Profile updated.");
  });
  const resend = useSubmit(() => auth.resendVerification(), (r) => notify(r.message));
  const logout = useSubmit(() => auth.logout(), () => {
    setUser(null);
    notify("Signed out.");
  });
  if (!user) return null;
  return (
    <div className="grid gap-3">
      <div>
        <Row label="Email">
          {user.email}
          {user.email_verified ? (
            <span className="text-[10px] text-success">verified</span>
          ) : (
            <Button onClick={() => void resend.submit()} disabled={resend.busy}>
              Resend verification
            </Button>
          )}
        </Row>
        <Row label="Member since">{formatDate(Date.parse(user.created_at))}</Row>
        <Row label="Two-factor authentication">{user.totp_enabled ? "On" : "Off"}</Row>
      </div>
      <form className="flex items-end gap-2" onSubmit={(e) => void save.submit(e)}>
        <div className="flex-1">
          <Input label="Display name" value={name} onChange={setName} maxLength={80} />
        </div>
        <Button type="submit" disabled={save.busy || name.trim() === user.display_name}>
          Save
        </Button>
      </form>
      <ErrorText error={save.error ?? resend.error ?? logout.error} />
      <div>
        <Button onClick={() => void logout.submit()} disabled={logout.busy}>
          <LogOut size={12} /> Sign out
        </Button>
      </div>
    </div>
  );
}

function RecoveryCodes({ codes }: { codes: string[] }) {
  return (
    <div className="grid gap-2 rounded border border-warning/50 bg-warning/10 p-2 text-xs">
      <p>Store these recovery codes somewhere safe. Each one signs you in once if you lose your authenticator. They will not be shown again.</p>
      <ul className="grid grid-cols-2 gap-1 font-mono">
        {codes.map((c) => (
          <li key={c}>{c}</li>
        ))}
      </ul>
      <Button
        onClick={() => {
          void navigator.clipboard.writeText(codes.join("\n")).then(() => notify("Recovery codes copied."));
        }}
      >
        Copy codes
      </Button>
    </div>
  );
}

function TwoFactor() {
  const user = useAccount((s) => s.user);
  const refresh = useAccount((s) => s.refresh);
  const [password, setPassword] = useState("");
  const [code, setCode] = useState("");
  const [setup, setSetup] = useState<TotpSetup | null>(null);
  const [codes, setCodes] = useState<string[] | null>(null);
  const start = useSubmit(() => account.totpSetup(password), (s) => {
    setSetup(s);
    setPassword("");
  });
  const enable = useSubmit(() => account.totpEnable(code.replace(/\s/g, "")), (r) => {
    setCodes(r.recovery_codes);
    setSetup(null);
    setCode("");
    void refresh();
  });
  const disable = useSubmit(() => account.totpDisable(password, code.replace(/\s/g, "")), () => {
    setPassword("");
    setCode("");
    notify("Two-factor authentication turned off.");
    void refresh();
  });
  const regen = useSubmit(() => account.regenerateRecoveryCodes(password), (r) => {
    setCodes(r.recovery_codes);
    setPassword("");
  });
  if (!user) return null;
  return (
    <section className="grid gap-2">
      <h3 className="text-xs font-semibold">Two-factor authentication</h3>
      {codes && <RecoveryCodes codes={codes} />}
      {user.totp_enabled ? (
        <form className="grid gap-2" onSubmit={(e) => e.preventDefault()}>
          <p className="text-[11px] text-muted">Two-factor authentication is on. Confirm your password to change it.</p>
          <Input label="Password" type="password" value={password} onChange={setPassword} autoComplete="current-password" maxLength={1024} />
          <Input label="Authentication code (to turn off)" value={code} onChange={setCode} required={false} inputMode="numeric" autoComplete="one-time-code" maxLength={8} />
          <ErrorText error={disable.error ?? regen.error} />
          <div className="flex gap-2">
            <Button onClick={() => void regen.submit()} disabled={regen.busy || !password}>
              New recovery codes
            </Button>
            <Button variant="danger" onClick={() => void disable.submit()} disabled={disable.busy || !password || !code}>
              Turn off
            </Button>
          </div>
        </form>
      ) : setup ? (
        <form className="grid gap-2" onSubmit={(e) => void enable.submit(e)}>
          <p className="text-[11px] text-muted">Scan this code with an authenticator app (or enter the key manually), then type the 6-digit code it shows.</p>
          <div className="mx-auto w-40 rounded bg-white p-2 [&_svg]:h-auto [&_svg]:w-full" dangerouslySetInnerHTML={{ __html: setup.qr_svg }} />
          <code className="select-all break-all text-center text-[11px]">{setup.secret.replace(/(.{4})/g, "$1 ").trim()}</code>
          <Input label="Authentication code" value={code} onChange={setCode} inputMode="numeric" autoComplete="one-time-code" maxLength={8} autoFocus />
          <ErrorText error={enable.error} />
          <div className="flex justify-end gap-2">
            <Button type="button" onClick={() => setSetup(null)}>
              Cancel
            </Button>
            <Button variant="primary" type="submit" disabled={enable.busy}>
              Turn on
            </Button>
          </div>
        </form>
      ) : (
        <form className="grid gap-2" onSubmit={(e) => void start.submit(e)}>
          <p className="text-[11px] text-muted">Protect your account with a time-based code from an authenticator app.</p>
          <Input label="Confirm your password" type="password" value={password} onChange={setPassword} autoComplete="current-password" maxLength={1024} />
          <ErrorText error={start.error} />
          <div>
            <Button type="submit" disabled={start.busy || !password}>
              Set up two-factor authentication
            </Button>
          </div>
        </form>
      )}
    </section>
  );
}

function ChangePassword() {
  const [current, setCurrent] = useState("");
  const [next, setNext] = useState("");
  const [confirm, setConfirm] = useState("");
  const c = useSubmit(() => {
    if (next !== confirm) throw new Error("The new passwords do not match.");
    return account.changePassword(current, next);
  }, () => {
    setCurrent("");
    setNext("");
    setConfirm("");
    notify("Password changed. Other sessions were signed out.");
  });
  return (
    <form className="grid gap-2" onSubmit={(e) => void c.submit(e)}>
      <h3 className="text-xs font-semibold">Change password</h3>
      <Input label="Current password" type="password" value={current} onChange={setCurrent} autoComplete="current-password" maxLength={1024} />
      <Input label="New password" type="password" value={next} onChange={setNext} autoComplete="new-password" minLength={10} maxLength={1024} />
      <Input label="Confirm new password" type="password" value={confirm} onChange={setConfirm} autoComplete="new-password" minLength={10} maxLength={1024} />
      <ErrorText error={c.error} />
      <div>
        <Button type="submit" disabled={c.busy}>
          Change password
        </Button>
      </div>
    </form>
  );
}

function Sessions() {
  const [list, setList] = useState<SessionInfo[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const load = () =>
    void sessions
      .list()
      .then(setList)
      .catch((e: unknown) => setError(e instanceof Error ? e.message : String(e)));
  useEffect(load, []);
  return (
    <section className="grid gap-2">
      <div className="flex items-center justify-between">
        <h3 className="text-xs font-semibold">Signed-in devices</h3>
        <Button
          onClick={() =>
            void sessions
              .revokeOthers()
              .then((r) => {
                notify(`Signed out ${r.revoked} other session${r.revoked === 1 ? "" : "s"}.`);
                load();
              })
              .catch((e: unknown) => notifyError(e))
          }
        >
          Sign out other devices
        </Button>
      </div>
      <ErrorText error={error} />
      <ul className="grid gap-1">
        {list?.map((s) => (
          <li key={s.id} className="flex items-center justify-between gap-2 rounded border border-line px-2 py-1 text-[11px]">
            <span className="min-w-0">
              <span className="block truncate text-fg">
                {s.user_agent ?? "Unknown browser"}
                {s.current && <span className="ml-1 text-success">(this device)</span>}
              </span>
              <span className="text-muted">
                Signed in {formatDate(Date.parse(s.created_at))} · active {formatDate(Date.parse(s.last_seen_at))}
              </span>
            </span>
            {!s.current && (
              <Button
                variant="ghost"
                onClick={() =>
                  void sessions
                    .revoke(s.id)
                    .then(load)
                    .catch((e: unknown) => notifyError(e))
                }
              >
                Sign out
              </Button>
            )}
          </li>
        ))}
      </ul>
    </section>
  );
}

function CloudProjects() {
  const [items, setItems] = useState<CloudProject[] | null>(null);
  const [usage, setUsage] = useState<StorageUsage | null>(null);
  const [versions, setVersions] = useState<{ project: CloudProject; list: CloudVersion[] } | null>(null);
  const [error, setError] = useState<string | null>(null);
  const transfer = useAccount((s) => s.transfer);
  const load = () => {
    cloud
      .list()
      .then(setItems)
      .catch((e: unknown) => setError(e instanceof Error ? e.message : String(e)));
    account
      .storage()
      .then(setUsage)
      .catch(() => undefined);
  };
  useEffect(load, []);
  return (
    <div className="grid gap-3">
      <div className="flex items-center justify-between text-[11px] text-muted">
        <span>{usage ? `${formatBytes(usage.used_bytes)} of ${formatBytes(usage.quota_bytes)} used · max ${formatBytes(usage.max_upload_bytes)} per upload` : "Projects are uploaded only when you choose File ▸ Save to Cloud."}</span>
        <Button aria-label="Refresh" onClick={load}>
          <RefreshCw size={12} />
        </Button>
      </div>
      {usage && (
        <div className="h-1.5 overflow-hidden rounded bg-input" role="progressbar" aria-label="Storage used" aria-valuenow={Math.round((usage.used_bytes / Math.max(1, usage.quota_bytes)) * 100)}>
          <div className="h-full bg-accent" style={{ width: `${Math.min(100, (usage.used_bytes / Math.max(1, usage.quota_bytes)) * 100)}%` }} />
        </div>
      )}
      {transfer && (
        <div className="flex items-center gap-2 text-[11px]">
          <span className="flex-1 truncate">
            {transfer.label} {transfer.total ? `${Math.round((transfer.done / transfer.total) * 100)}%` : formatBytes(transfer.done)}
          </span>
          <Button onClick={transfer.abort}>Cancel</Button>
        </div>
      )}
      <ErrorText error={error} />
      {versions ? (
        <div className="grid gap-2">
          <div className="flex items-center justify-between text-xs">
            <span>
              Versions of <b>{versions.project.title}</b>
            </span>
            <Button onClick={() => setVersions(null)}>Back</Button>
          </div>
          <ul className="grid gap-1">
            {versions.list.map((v) => (
              <li key={v.version} className="flex items-center justify-between rounded border border-line px-2 py-1 text-[11px]">
                <span>
                  Version {v.version}
                  {v.version === versions.project.current_version && <span className="ml-1 text-success">(current)</span>} · {formatBytes(v.size_bytes)} · {formatDate(Date.parse(v.created_at))}
                </span>
                <Button
                  onClick={() => {
                    close();
                    void openFromCloud(versions.project, v.version);
                  }}
                >
                  Open
                </Button>
              </li>
            ))}
          </ul>
        </div>
      ) : items && items.length === 0 ? (
        <p className="text-xs text-muted">No cloud projects yet.</p>
      ) : (
        <ul className="grid grid-cols-3 gap-2">
          {items?.map((p) => (
            <li key={p.id} className="rounded border border-line bg-panel-2 p-2 text-[11px]">
              <div className="checker flex h-20 items-center justify-center overflow-hidden rounded-sm">{p.has_thumbnail ? <img src={cloud.thumbnailUrl(p.id, p.updated_at)} alt="" className="max-h-full max-w-full" /> : <Cloud size={20} className="text-muted" />}</div>
              <div className="mt-1 truncate text-xs text-fg" title={p.title}>
                {p.title}
              </div>
              <div className="text-muted">
                {p.width} × {p.height} · v{p.current_version} · {formatBytes(p.size_bytes)}
              </div>
              <div className="mt-1 flex gap-1">
                <Button
                  variant="primary"
                  className="flex-1"
                  disabled={p.current_version === 0 || !!transfer}
                  onClick={() => {
                    close();
                    void openFromCloud(p);
                  }}
                >
                  <FolderOpen size={12} /> Open
                </Button>
                <Button
                  aria-label="Version history"
                  onClick={() =>
                    void cloud
                      .versions(p.id)
                      .then((list) => setVersions({ project: p, list }))
                      .catch((e: unknown) => notifyError(e))
                  }
                >
                  <Clock size={12} />
                </Button>
                <Button
                  aria-label="Delete"
                  variant="ghost"
                  onClick={() => {
                    if (!window.confirm(`Delete “${p.title}” and all its versions from your account? This cannot be undone.`)) return;
                    void cloud
                      .remove(p.id)
                      .then(load)
                      .catch((e: unknown) => notifyError(e));
                  }}
                >
                  <Trash size={12} />
                </Button>
              </div>
            </li>
          ))}
        </ul>
      )}
    </div>
  );
}

function DataAndDeletion() {
  const setUser = useAccount((s) => s.setUser);
  const [password, setPassword] = useState("");
  const [confirmText, setConfirmText] = useState("");
  const del = useSubmit(() => account.remove(password), () => {
    setUser(null);
    close();
    useUi.getState().notify("info", "Your account and cloud projects were deleted. Projects saved in this browser are untouched.");
  });
  const exp = useSubmit(async () => {
    const data = await account.exportData();
    const url = URL.createObjectURL(new Blob([JSON.stringify(data, null, 2)], { type: "application/json" }));
    const a = document.createElement("a");
    a.href = url;
    a.download = "rasterveil-account-export.json";
    a.click();
    setTimeout(() => URL.revokeObjectURL(url), 30_000);
  });
  return (
    <div className="grid gap-4">
      <section className="grid gap-2">
        <h3 className="text-xs font-semibold">Export your data</h3>
        <p className="text-[11px] text-muted">Downloads your account details, preferences, sessions and cloud project metadata as JSON. Project files can be downloaded individually from the Cloud tab.</p>
        <ErrorText error={exp.error} />
        <div>
          <Button onClick={() => void exp.submit()} disabled={exp.busy}>
            <Download size={12} /> Export account data
          </Button>
        </div>
      </section>
      <form className="grid gap-2 rounded border border-danger/40 p-2" onSubmit={(e) => void del.submit(e)}>
        <h3 className="text-xs font-semibold text-danger">Delete account</h3>
        <p className="text-[11px] text-muted">Permanently deletes your account, sessions and all cloud projects. Type DELETE and confirm your password.</p>
        <Input label="Type DELETE" value={confirmText} onChange={setConfirmText} />
        <Input label="Password" type="password" value={password} onChange={setPassword} autoComplete="current-password" maxLength={1024} />
        <ErrorText error={del.error} />
        <div>
          <Button variant="danger" type="submit" disabled={del.busy || confirmText !== "DELETE" || !password}>
            Delete my account
          </Button>
        </div>
      </form>
    </div>
  );
}

const TAB = "rounded px-2.5 py-1 text-xs text-muted data-[state=active]:bg-raised data-[state=active]:text-fg hover:text-fg";

export function AccountDialog({ token }: { token?: { purpose: "verify-email" | "reset-password"; value: string } }) {
  const { user, checked, available, refresh } = useAccount();
  const [view, setView] = useState<"signin" | "register" | "forgot">("signin");
  useEffect(() => {
    void refresh();
  }, [refresh]);
  let body: ReactNode;
  if (token?.purpose === "reset-password") body = <ResetPassword token={token.value} />;
  else if (token?.purpose === "verify-email") body = <VerifyEmail token={token.value} />;
  else if (!checked) body = <p className="text-xs text-muted">Checking your session…</p>;
  else if (!available) body = <p className="text-xs text-muted">The account service is not reachable right now. Everything else works offline; projects stay in this browser.</p>;
  else if (!user)
    body =
      view === "forgot" ? (
        <Forgot onBack={() => setView("signin")} />
      ) : (
        <Tabs.Root value={view} onValueChange={(v) => setView(v as "signin" | "register")}>
          <Tabs.List className="mb-3 flex gap-1" aria-label="Account">
            <Tabs.Trigger value="signin" className={TAB}>
              Sign in
            </Tabs.Trigger>
            <Tabs.Trigger value="register" className={TAB}>
              Create account
            </Tabs.Trigger>
          </Tabs.List>
          <Tabs.Content value="signin">
            <SignIn onForgot={() => setView("forgot")} />
          </Tabs.Content>
          <Tabs.Content value="register">
            <Register />
          </Tabs.Content>
          <p className="mt-4 text-[11px] text-muted">An account is optional. It adds cloud copies of your projects, version history and synced preferences. Images are never uploaded unless you save to the cloud.</p>
        </Tabs.Root>
      );
  else
    body = (
      <Tabs.Root defaultValue="profile">
        <Tabs.List className="mb-3 flex gap-1" aria-label="Account sections">
          {[
            ["profile", "Profile"],
            ["security", "Security"],
            ["cloud", "Cloud"],
            ["data", "Data"],
          ].map(([v, l]) => (
            <Tabs.Trigger key={v} value={v ?? ""} className={TAB}>
              {l}
            </Tabs.Trigger>
          ))}
        </Tabs.List>
        <Tabs.Content value="profile">
          <Profile />
        </Tabs.Content>
        <Tabs.Content value="security" className="grid gap-5">
          <ChangePassword />
          <TwoFactor />
          <Sessions />
        </Tabs.Content>
        <Tabs.Content value="cloud">
          <CloudProjects />
        </Tabs.Content>
        <Tabs.Content value="data">
          <DataAndDeletion />
        </Tabs.Content>
      </Tabs.Root>
    );
  return (
    <Dialog open onClose={close} title={token?.purpose === "reset-password" ? "Reset Password" : token?.purpose === "verify-email" ? "Verify Email" : "Account"} width="w-[34rem]">
      {body}
    </Dialog>
  );
}

