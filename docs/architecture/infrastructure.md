# Infrastructure

Operational details are in [../deployment/README.md](../deployment/README.md). This page explains the design.

## Topology

```text
Internet ─▶ CDN edge (TLS) ─▶ tunnel ─▶ host NGINX :443 (TLS, Let's Encrypt ECDSA)
                                         │  rate limits, origin guard, body limits
                                         ▼  127.0.0.1:18850
                                rasterveil-web  (NGINX, unprivileged, read-only)
                                         │  network "edge"
                                         ▼
                                rasterveil-api  (distroless, uid 65532, read-only)
                                         │  network "backend" (internal)
                                         ▼
                                rasterveil-db   (PostgreSQL 18, volume db-data)
```

| Container | Role | Hardening |
|---|---|---|
| **web** | Serves the hashed Vite bundle, fonts and licenses; proxies `/api/` to the API through Docker DNS, resolved per request so either side can restart. Streams uploads (100 MiB limit, request buffering off, 30-minute timeouts on transfer routes) | Unprivileged NGINX on a read-only filesystem |
| **api** | A single static-like binary. Migrations are embedded and run at start. Health check: `rasterveil-api healthcheck`, a plain TCP request (the image has no shell) | Read-only root, `tmpfs` for `/tmp`, all capabilities dropped, `no-new-privileges`, memory and PID limits |
| **db** | PostgreSQL. Never published; on an internal network without egress | — |

The API keeps its project storage on a named volume.

## Headers and caching

There is a single owner per concern, so headers are never duplicated inconsistently.

| Layer | Owns |
|---|---|
| CDN | TLS to visitors. Must not transform content: HTML carries `Cache-Control: no-transform` |
| Host NGINX | TLS to the CDN, rate limits, client body limits, the origin guard. Sets no security headers |
| Web container | CSP, COOP/COEP/CORP, HSTS, `nosniff`, `X-Frame-Options`, `Referrer-Policy`, `Permissions-Policy`. Cache policy: `/assets/*` immutable for 1 year; fonts 30 days; HTML, `sw.js` and the manifest `no-cache` |
| API | Its own strict CSP, `no-store`, `Vary: Cookie` and `X-Request-Id` |

`.wasm` is served as `application/wasm`, which streaming compilation requires. Text assets and WebAssembly are gzip-compressed.

## Secrets and configuration

- Secrets are files mounted as Docker secrets (`*_FILE` variables): the database password, the TOTP encryption key, and the Resend key.
- Non-secret settings come from `.env`.
- The configuration loader refuses insecure production settings: `http` public URLs, log-only email, non-secure cookies.
- `Debug` output of the configuration redacts every secret.

## Observability

- API logs are JSON lines carrying the request id, method, path (never the query string), status and latency.
- Audit events (sign-in, password and 2FA changes, uploads, deletions) are stored in PostgreSQL for 180 days and included in the user's data export.
- No external monitoring or telemetry is used.

## Maintenance

An in-process task runs every 10 minutes. It deletes:
- expired sessions and device rows;
- old tokens;
- abandoned 2FA enrollments;
- audit events older than 180 days.

It also processes the storage deletion queue, removes abandoned upload temp files, and prunes idle rate-limit keys.

## Delivery

`scripts/deploy.sh` builds images tagged with the commit id, backs up first, starts the stack with health-check gating, runs the smoke test, and rolls back automatically on failure. Backups are `pg_dump` plus a storage tarball with checksums. Restoring was validated into an isolated database.
