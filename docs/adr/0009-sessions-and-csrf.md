# ADR-0009: Sessions and CSRF

**Status:** accepted

## Context

Accounts need a secure, revocable sign-in from a same-origin single-page app.

## Decision

- **Server-side sessions** in PostgreSQL behind an opaque `__Host-` cookie (`Secure`, `HttpOnly`, `SameSite=Strict`).
  - The idle timeout is 14 days and the absolute limit is 30 days.
  - Each sign-in creates a device row so that sessions can be revoked.
  - A per-user security stamp invalidates every session at once.
- **CSRF** is defended in three layers:
  1. `SameSite=Strict`.
  2. A required custom header (`X-Requested-With: rasterveil`), which needs a CORS preflight that is never granted.
  3. An exact `Origin` check, with a `Sec-Fetch-Site` fallback.

## Alternatives

| Alternative | Why not |
|---|---|
| JWT in `localStorage` | Readable by any injected script and hard to revoke |
| JWT in a cookie | Still needs CSRF protection, and revocation needs server state anyway |
| Synchronizer tokens | Equivalent protection, with more state and plumbing in the SPA |

## Trade-offs

Every authenticated request costs one database lookup for the session and one for the device row, which is negligible at this scale.

## Consequences

- Revocation is immediate.
- The API is same-origin only, with no CORS configuration to get wrong.
