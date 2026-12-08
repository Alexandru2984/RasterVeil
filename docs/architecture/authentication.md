# Authentication and accounts

Accounts are optional. They add cloud projects, version history and synced preferences. The editor never requires one.

## Credentials

### Email addresses
- Addresses are normalized by trimming and lowercasing, then stored with a unique index on the normalized form. Gmail dots and `+tags` are deliberately not folded, so different addresses stay distinct accounts.
- Validation is syntactic, at most 254 characters. Verification proves ownership.

### Passwords
- Length: 10–1024 characters. Any characters are allowed; there are no composition rules (NIST SP 800-63B).
- Hashing: Argon2id with m=19 MiB, t=2, p=1, run on the blocking pool behind a semaphore (default 4 concurrent hashes).
- Unknown accounts are verified against a dummy hash, so their response time matches real accounts.

## Sessions

Sessions are server-side (tower-sessions with a PostgreSQL store), managed through axum-login.

### Cookie
- Name: `__Host-rv_session`.
- Attributes: `Secure`, `HttpOnly`, `SameSite=Strict`, `Path=/`, no `Domain`.

### Lifetime
- Idle timeout: 14 days (sliding).
- Absolute limit: 30 days from sign-in.
- Login rotates the session ID.

### Devices
- Each sign-in creates a `user_sessions` row: a public ID, the user agent (truncated), and created/last-seen times. The ID is stored in the session.
- Every authenticated request checks that the row still exists, so revoking a device takes effect on its next request. Last-seen is updated at most every 5 minutes.

### Security stamp
- The session's auth hash is the user's random `security_stamp`.
- A password change, a password reset, or any 2FA change rotates the stamp, which invalidates every other session at once.
- The session that made the change is re-established. A reset signs out everywhere.

## Two-factor authentication

### Enrollment
- Requires the current password.
- The server generates a 160-bit secret and stores it encrypted with AES-256-GCM. The key comes from `TOTP_ENCRYPTION_KEY`, and the user ID is the associated data.
- The client shows an `otpauth://` URI and a QR code (SVG generated on the server). Nothing is sent to a third party.

### Enabling
- The user confirms with a current code.
- The server returns 10 single-use recovery codes: 16 Crockford base32 characters each, stored as SHA-256 hashes.

### Verification
- RFC 6238 (SHA-1, 6 digits, 30 s), accepting one step of clock skew.
- The accepted time step is stored with an atomic `UPDATE … WHERE last_used_step < $step`, so a code cannot be replayed, even concurrently.

### Login flow
1. A password login for a 2FA account does **not** create an authenticated session. It stores a pending marker (user ID, expiry 5 minutes) in the anonymous session.
2. `POST /auth/login/2fa` accepts a TOTP code or a recovery code. Recovery codes are consumed atomically.

### Turning 2FA off
Requires the password plus a current code or a recovery code.

## Email flows (Resend)

| Flow | Token | Behavior |
|---|---|---|
| Verify email | 256-bit, single-use, 24 h | Sent at registration; resend is rate-limited |
| Reset password | 256-bit, single-use, 1 h | Also verifies the email, rotates the stamp, and deletes all device sessions |
| Already registered | — | Registering an existing address sends a notice to the owner, and the response is identical to a new registration |

- Tokens are stored as SHA-256 hashes and consumed with `UPDATE … RETURNING`.
- Links use the URL fragment (`/#verify-email=…`), so tokens never appear in server logs or `Referer` headers. The app removes the fragment from the address bar immediately.
- Security notifications are sent when a password changes, 2FA changes, recovery codes are regenerated, or an account is deleted.
- Delivery runs on a background queue, so request latency never depends on delivery. Retries use exponential backoff on 429 and 5xx, and an idempotency key per message prevents duplicates.
- Without a Resend key, `EMAIL_TRANSPORT=disabled` turns registration and resets off explicitly instead of pretending to send.

## CSRF (ADR-0009)

Three independent layers protect cookie-authenticated, state-changing requests:

1. The cookie is `SameSite=Strict`.
2. Every non-GET request must carry `X-Requested-With: rasterveil`. Cross-origin pages cannot add this header without a CORS preflight, and the API never answers preflights with permission.
3. `Origin` must equal `PUBLIC_APP_URL`. When `Origin` is absent, `Sec-Fetch-Site` must be `same-origin`.

## Rate limits

Rate limits use in-process GCRA (`governor`). IPv6 clients are keyed per /64. `X-Real-IP` is trusted only from `TRUSTED_PROXIES`.

| Bucket | Key | Quota |
|---|---|---|
| Login | IP | 60/h, burst 10 |
| Login | account | 20/h, burst 5 |
| Second factor | account | 30/h, burst 5 |
| Registration | IP | 10/h, burst 3 |
| Email flows | IP | 10/h, burst 3 |
| Email flows | account | 4/h, burst 2 |
| Sensitive changes (password re-entry) | account | 30/h, burst 5 |
| Uploads | account | 120/h, burst 20 |
| Everything under `/api` | IP | 3600/h, burst 120 |

Responses use 429 with a `Retry-After` header.

## Account data

- `GET /account/export` returns all account data as JSON: profile, preferences, sessions, project metadata with version checksums, and security events. It contains no hashes or secrets.
- `DELETE /account` requires the password. It queues every stored object for deletion, cascades all rows, ends the session and sends a confirmation email.
