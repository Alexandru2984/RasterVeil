// Client for the optional account / cloud API (same origin, cookie session).
//
// CSRF protection: the session cookie is SameSite=Strict and every
// state-changing request carries the `X-Requested-With` header, which forces a
// CORS preflight for cross-origin callers; the server also verifies Origin.

export interface User {
  id: string;
  email: string;
  display_name: string;
  email_verified: boolean;
  totp_enabled: boolean;
  created_at: string;
}

export interface SessionInfo {
  id: string;
  created_at: string;
  last_seen_at: string;
  user_agent: string | null;
  current: boolean;
}

export interface CloudProject {
  id: string;
  title: string;
  width: number;
  height: number;
  size_bytes: number;
  current_version: number;
  has_thumbnail: boolean;
  created_at: string;
  updated_at: string;
}

export interface CloudVersion {
  version: number;
  size_bytes: number;
  sha256: string;
  created_at: string;
}

export interface StorageUsage {
  used_bytes: number;
  quota_bytes: number;
  max_upload_bytes: number;
}

export interface TotpSetup {
  secret: string;
  otpauth_uri: string;
  qr_svg: string;
}

export class ApiError extends Error {
  constructor(
    readonly status: number,
    readonly code: string,
    message: string,
    readonly details?: unknown,
  ) {
    super(message);
    this.name = "ApiError";
  }
}

const BASE = "/api/v1";

async function parseError(res: Response): Promise<ApiError> {
  let code = "http_error";
  let message = `Request failed (${res.status})`;
  let details: unknown;
  try {
    const body = (await res.json()) as { error?: { code?: string; message?: string; details?: unknown } };
    if (body.error?.code) code = body.error.code;
    if (body.error?.message) message = body.error.message;
    details = body.error?.details;
  } catch {
    if (res.status === 502 || res.status === 503 || res.status === 504) message = "The account service is unavailable. Editing keeps working offline.";
  }
  if (res.status === 429) {
    const retry = res.headers.get("retry-after");
    if (retry) message = `${message} Try again in ${retry} s.`;
  }
  return new ApiError(res.status, code, message, details);
}

export async function api<T>(method: string, path: string, body?: unknown, init: RequestInit = {}): Promise<T> {
  const headers: Record<string, string> = { "X-Requested-With": "rasterveil", Accept: "application/json" };
  if (body !== undefined) headers["Content-Type"] = "application/json";
  let res: Response;
  try {
    res = await fetch(`${BASE}${path}`, {
      method,
      credentials: "same-origin",
      headers,
      body: body === undefined ? undefined : JSON.stringify(body),
      ...init,
    });
  } catch {
    throw new ApiError(0, "network", "Cannot reach the server. Check your connection; local editing keeps working.");
  }
  if (!res.ok) throw await parseError(res);
  if (res.status === 204) return undefined as T;
  const type = res.headers.get("content-type") ?? "";
  return (type.includes("json") ? await res.json() : await res.text()) as T;
}

export interface Transfer<T> {
  promise: Promise<T>;
  abort: () => void;
}

/** Binary upload/download with progress (fetch cannot report upload progress). */
export function transfer<T>(method: string, path: string, opts: { body?: Blob | ArrayBuffer | Uint8Array<ArrayBuffer>; headers?: Record<string, string>; onProgress?: (done: number, total: number) => void; responseType?: "json" | "arraybuffer" }): Transfer<T> {
  const xhr = new XMLHttpRequest();
  const promise = new Promise<T>((resolve, reject) => {
    xhr.open(method, `${BASE}${path}`);
    xhr.withCredentials = true;
    xhr.responseType = opts.responseType ?? "json";
    xhr.setRequestHeader("X-Requested-With", "rasterveil");
    for (const [k, v] of Object.entries(opts.headers ?? {})) xhr.setRequestHeader(k, v);
    const progress = (e: ProgressEvent) => opts.onProgress?.(e.loaded, e.lengthComputable ? e.total : 0);
    if (opts.body) xhr.upload.onprogress = progress;
    else xhr.onprogress = progress;
    xhr.onload = () => {
      if (xhr.status >= 200 && xhr.status < 300) {
        resolve(xhr.response as T);
        return;
      }
      let code = "http_error";
      let message = `Request failed (${xhr.status})`;
      let details: unknown;
      const r: unknown = xhr.responseType === "json" ? xhr.response : null;
      if (r && typeof r === "object" && "error" in r) {
        const e = (r as { error: { code?: string; message?: string; details?: unknown } }).error;
        code = e.code ?? code;
        message = e.message ?? message;
        details = e.details;
      } else if (xhr.status === 413) {
        code = "payload_too_large";
        message = "The project is too large to upload.";
      }
      reject(new ApiError(xhr.status, code, message, details));
    };
    xhr.onerror = () => reject(new ApiError(0, "network", "The transfer failed because of a network error."));
    xhr.onabort = () => reject(new ApiError(0, "aborted", "Transfer cancelled."));
    const body = opts.body instanceof Uint8Array ? new Blob([opts.body]) : (opts.body ?? null);
    xhr.send(body);
  });
  return { promise, abort: () => xhr.abort() };
}

export async function sha256Hex(bytes: Uint8Array<ArrayBuffer>): Promise<string> {
  const h = await crypto.subtle.digest("SHA-256", bytes);
  return [...new Uint8Array(h)].map((b) => b.toString(16).padStart(2, "0")).join("");
}

// ------------------------------------------------------------------ endpoints

export const auth = {
  me: () => api<{ user: User | null }>("GET", "/auth/me"),
  register: (email: string, password: string, display_name: string) => api<{ message: string }>("POST", "/auth/register", { email, password, display_name }),
  login: (email: string, password: string) => api<{ user: User | null; two_factor_required: boolean }>("POST", "/auth/login", { email, password }),
  loginTwoFactor: (input: { code: string } | { recovery_code: string }) => api<{ user: User }>("POST", "/auth/login/2fa", input),
  logout: () => api<void>("POST", "/auth/logout"),
  verifyEmail: (token: string) => api<{ message: string }>("POST", "/auth/verify-email", { token }),
  resendVerification: () => api<{ message: string }>("POST", "/auth/resend-verification"),
  forgotPassword: (email: string) => api<{ message: string }>("POST", "/auth/forgot-password", { email }),
  resetPassword: (token: string, password: string) => api<{ message: string }>("POST", "/auth/reset-password", { token, password }),
};

export const account = {
  update: (display_name: string) => api<{ user: User }>("PATCH", "/account", { display_name }),
  changePassword: (current_password: string, new_password: string) => api<void>("POST", "/account/password", { current_password, new_password }),
  remove: (password: string) => api<void>("DELETE", "/account", { password }),
  exportData: () => api<unknown>("GET", "/account/export"),
  storage: () => api<StorageUsage>("GET", "/account/storage"),
  totpSetup: (password: string) => api<TotpSetup>("POST", "/account/2fa/setup", { password }),
  totpEnable: (code: string) => api<{ recovery_codes: string[] }>("POST", "/account/2fa/enable", { code }),
  totpDisable: (password: string, code: string) => api<void>("POST", "/account/2fa/disable", { password, code }),
  regenerateRecoveryCodes: (password: string) => api<{ recovery_codes: string[] }>("POST", "/account/2fa/recovery-codes", { password }),
};

export const sessions = {
  list: () => api<SessionInfo[]>("GET", "/sessions"),
  revoke: (id: string) => api<void>("DELETE", `/sessions/${encodeURIComponent(id)}`),
  revokeOthers: () => api<{ revoked: number }>("POST", "/sessions/revoke-others"),
};

export const preferences = {
  get: () => api<{ preferences: Record<string, unknown> }>("GET", "/preferences"),
  put: (prefs: Record<string, unknown>) => api<{ preferences: Record<string, unknown> }>("PUT", "/preferences", { preferences: prefs }),
};

const uuid = (id: string) => {
  if (!/^[0-9a-f-]{36}$/i.test(id)) throw new ApiError(0, "invalid_id", "Invalid project id.");
  return id;
};

export const cloud = {
  list: () => api<CloudProject[]>("GET", "/projects"),
  create: (title: string, width: number, height: number) => api<CloudProject>("POST", "/projects", { title, width, height }),
  rename: (id: string, title: string) => api<CloudProject>("PATCH", `/projects/${uuid(id)}`, { title }),
  remove: (id: string) => api<void>("DELETE", `/projects/${uuid(id)}`),
  versions: (id: string) => api<CloudVersion[]>("GET", `/projects/${uuid(id)}/versions`),
  /** Uploads a new version; `base` is the version the client started from (optimistic concurrency). */
  upload: (id: string, bytes: Uint8Array<ArrayBuffer>, sha256: string, base: number, meta: { width: number; height: number }, onProgress?: (done: number, total: number) => void) =>
    transfer<CloudVersion>("POST", `/projects/${uuid(id)}/versions`, {
      body: bytes,
      headers: { "Content-Type": "application/x-rasterveil", "X-Content-SHA256": sha256, "X-Base-Version": String(base), "X-Image-Width": String(meta.width), "X-Image-Height": String(meta.height) },
      onProgress,
    }),
  download: (id: string, version: number, onProgress?: (done: number, total: number) => void) => transfer<ArrayBuffer>("GET", `/projects/${uuid(id)}/versions/${version}/content`, { responseType: "arraybuffer", onProgress }),
  putThumbnail: (id: string, png: Uint8Array<ArrayBuffer>) => transfer<void>("PUT", `/projects/${uuid(id)}/thumbnail`, { body: png, headers: { "Content-Type": "image/png" } }).promise,
  thumbnailUrl: (id: string, updated: string) => `${BASE}/projects/${uuid(id)}/thumbnail?v=${encodeURIComponent(updated)}`,
};
