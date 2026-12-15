# Security

## Reporting a vulnerability

Report security issues privately through GitHub's "Report a vulnerability" (private security advisory) on this repository. Do not open a public issue.

Please include:
- reproduction steps;
- the affected component (web app, engine, API, deployment);
- the impact you observed.

You will get an acknowledgement within a few days. Please give us reasonable time to ship a fix before you disclose the issue.

## Security model in brief

### Local first

Image editing happens entirely in the browser, inside a WebAssembly engine running in a dedicated worker.

Files are opened from the local disk and stay local. Nothing is uploaded unless a signed-in user explicitly chooses **Save to Cloud**. The app loads no third-party scripts, fonts, analytics or telemetry.

HTML responses carry `Cache-Control: no-transform`, so a CDN must not inject scripts. The CSP would block such scripts anyway. A CDN can still add reporting headers of its own, such as Cloudflare's report-only CSP and Network Error Logging; see the [deployment guide](docs/deployment/README.md).

### Browser hardening

The web container sends the following headers:
- A strict CSP. Only same-origin scripts are allowed, plus `'wasm-unsafe-eval'` for the engine; there is no `eval` and no inline script.
- `frame-ancestors 'none'`.
- COOP `same-origin` and COEP `require-corp`, which make the app cross-origin isolated.
- CORP `same-origin`.
- `nosniff`, `Referrer-Policy: no-referrer`, a restrictive `Permissions-Policy`, and HSTS.

API responses carry their own CSP (`default-src 'none'; sandbox`) and `no-store`.

### Untrusted input

Every parser for untrusted bytes is bounded:
- Image decoders enforce dimension, pixel and allocation limits.
- The `.rvl` container uses checksums, an index and size limits.
- `.cube` LUTs and fonts are also bounded.
- Embedded ICC profiles are limited to 4 MiB, with caps on lookup-table and curve sizes. Device-link, abstract and named-color profiles are refused.

All of these parsers are memory-safe Rust and are fuzzed (`fuzz/`). The server validates uploaded projects with the same container reader before storing them.

### Authentication (optional accounts)

| Area | Design |
|---|---|
| Passwords | Argon2id (19 MiB, t=2, p=1), bounded concurrency, equal-time handling of unknown accounts |
| Two-factor | TOTP: RFC 6238, replay-protected; secrets encrypted with AES-256-GCM. 10 single-use recovery codes, stored hashed |
| Sessions | Server-side PostgreSQL sessions; the cookie is `__Host-`, `Secure`, `HttpOnly`, `SameSite=Strict` |
| Session lifetime | 14-day idle and 30-day absolute; the session ID rotates at login |
| Session revocation | A password change, reset or 2FA change rotates a security stamp, which invalidates other sessions. Each device can be revoked individually |
| CSRF | `SameSite=Strict`, plus a required `X-Requested-With` header (forces a CORS preflight that is never granted), plus an `Origin` check |
| Enumeration | Registration and password reset answer identically for known and unknown addresses; login failures share one error |
| Tokens | 256-bit random tokens for email verification and reset; stored as SHA-256; single-use; they expire after 24 h and 1 h respectively |
| Rate limits | Per IP (IPv6 per /64) and per account for login, 2FA, registration, email and uploads, plus a general limit |
| Authorization | Every project query is scoped by owner. Other users' resources return 404 (no existence oracle). Integration tests cover cross-account access |
| Logging | No passwords, tokens, cookies, image data or query strings. Audit events record security-relevant actions with the client IP |

### Infrastructure

| Area | Design |
|---|---|
| Database | PostgreSQL on an internal Docker network, with no published port |
| Web container | Bound to loopback only |
| Containers | Run as non-root with read-only root filesystems, all capabilities dropped, `no-new-privileges`, and memory and PID limits |
| Secrets | Docker secrets (files), never stored in images or the repository |
| Dependencies | `cargo deny` checks advisories, licenses and sources; `pnpm audit` runs in CI |

More detail is in [docs/security/](docs/security/) and [docs/architecture/authentication.md](docs/architecture/authentication.md).
