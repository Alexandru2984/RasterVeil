# HTTP API

The API is optional: it adds accounts and cloud projects. The editor works without it.

- **OpenAPI 3.1 document:** `GET /api/v1/openapi.json`, generated from the handlers with utoipa. Production copy: <https://rasterveil.micutu.com/api/v1/openapi.json>.
- **Base path:** `/api/v1`, same origin as the app.

## Conventions

| Topic | Convention |
|---|---|
| Authentication | Session cookie (`__Host-rv_session`). See `docs/architecture/authentication.md` |
| CSRF | Every non-GET request must send `X-Requested-With: rasterveil` from the app origin |
| Bodies | JSON, at most 64 KiB, except project uploads (`application/x-rasterveil`, up to `MAX_UPLOAD_BYTES`) |
| Errors | `{"error": {"code": "snake_case", "message": "Human readable.", "details": {…}}}`, with the matching HTTP status |
| Rate limits | 429 with a `Retry-After` header |

Common error codes:

| Code | Status | Meaning |
|---|---|---|
| `invalid_credentials` | 401 | Wrong email or password, or a wrong second factor. The response is identical in every case |
| `unauthenticated` | 401 | No valid session |
| `invalid_password` | 403 | Password re-entry failed |
| `forbidden` | 403 | For example, an unverified email when saving to the cloud (`details.reason`) |
| `not_found` | 404 | The resource does not exist or belongs to another user |
| `version_conflict` | 409 | The upload's base version is stale (`details.current_version`) |
| `quota_exceeded` | 409 | The upload would exceed the storage quota |
| `checksum_mismatch` | 400 | The body does not match `X-Content-SHA256` |
| `invalid_project` | 400 | Not a valid `.rvl` container |
| `payload_too_large` | 413 | The upload exceeds the limit |
| `rate_limited` | 429 | Too many requests |
| `unavailable` | 503 | For example, email delivery is not configured |

## Endpoints

| Method and path | Purpose |
|---|---|
| `GET /auth/me` | Current user, or `null` |
| `POST /auth/register` | Create an account (always answers 202 with the same message) |
| `POST /auth/login` | Password sign-in; answers `two_factor_required` when 2FA is on |
| `POST /auth/login/2fa` | Complete sign-in with `code` or `recovery_code` |
| `POST /auth/logout` | End the session |
| `POST /auth/verify-email` | Consume a verification token |
| `POST /auth/resend-verification` | Send a new verification email |
| `POST /auth/forgot-password` | Request a reset email (answers 202 for any address) |
| `POST /auth/reset-password` | Set a new password with a reset token |
| `PATCH /account` | Update the display name |
| `DELETE /account` | Delete the account (password required) |
| `POST /account/password` | Change the password |
| `GET /account/export` | JSON export of all account data |
| `GET /account/storage` | Usage and quota |
| `POST /account/2fa/setup` | Start TOTP enrollment (password required) |
| `POST /account/2fa/enable` | Confirm a code; returns recovery codes |
| `POST /account/2fa/disable` | Turn 2FA off (password plus a code) |
| `POST /account/2fa/recovery-codes` | Regenerate recovery codes |
| `GET /preferences` | Synced preferences (JSON object of at most 16 KiB) |
| `PUT /preferences` | Replace synced preferences |
| `GET /sessions` | Signed-in devices |
| `DELETE /sessions/{id}` | Revoke a device |
| `POST /sessions/revoke-others` | Revoke every other device |
| `GET /projects` | List projects |
| `POST /projects` | Create a project (verified email required) |
| `GET /projects/{id}` | Get a project |
| `PATCH /projects/{id}` | Rename a project |
| `DELETE /projects/{id}` | Delete a project |
| `GET /projects/{id}/versions` | Version history |
| `POST /projects/{id}/versions` | Upload a version. Headers: `X-Base-Version`, `X-Content-SHA256`, optional `X-Image-Width` and `X-Image-Height` |
| `GET /projects/{id}/versions/{n}/content` | Download a version (responds with `X-Content-SHA256`) |
| `GET /projects/{id}/thumbnail` | Thumbnail PNG, extracted on the server from the project |

The health checks `/health` (liveness) and `/ready` (database and storage) are reachable only on the container network; they are not proxied publicly.
