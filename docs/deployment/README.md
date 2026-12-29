# Deployment

RasterVeil runs as three containers behind the host's reverse proxy:

```text
browser ──HTTPS──▶ CDN / tunnel ──▶ host NGINX (TLS, rate limits)
                                       │  127.0.0.1:18850
                                       ▼
                              rasterveil-web (NGINX, static app, /api proxy)
                                       │  edge network
                                       ▼
                              rasterveil-api (Rust/Axum) ──▶ Resend (HTTPS)
                                       │  backend network (internal: no egress)
                                       ▼
                              rasterveil-db (PostgreSQL 18)
```

- Only `rasterveil-web` publishes a port, and only on loopback.
- PostgreSQL sits on an `internal` network: no published port and no outbound access.
- The API is on the internal network and on the `edge` network, because it needs outbound HTTPS for email.
- Images are edited entirely in the browser. The server only stores projects that a signed-in user explicitly saves to the cloud.

## Prerequisites

- Docker Engine with Compose v2.20 or newer (for `env_file.required` and `up --wait`).
- A host reverse proxy that terminates TLS. The NGINX templates live in `infra/nginx/`.
- Optional: a Resend account with a verified sender domain.

## Configuration

Non-secret settings go in `.env`. Copy them from `.env.example`; the file is git-ignored.

Secrets are files. Compose mounts them as Docker secrets under `/run/secrets/`:

| File (`infra/secrets/`) | Contents |
|---|---|
| `db_password` | PostgreSQL superuser password for the first start (random, 32+ characters) |
| `db_owner_password`, `db_app_password` | Passwords of the database roles below; `scripts/deploy.sh` creates them |
| `totp_key` | base64 of 32 random bytes; encrypts TOTP secrets at rest |
| `resend_api_key` | Resend API key (may be empty when `EMAIL_TRANSPORT=disabled`) |

Generate them without echoing the values:

```sh
umask 077; mkdir -p infra/secrets; chmod 700 infra/secrets
head -c 32 /dev/urandom | base64 | tr -d '/+=\n' > infra/secrets/db_password
head -c 32 /dev/urandom | base64 | tr -d '\n'    > infra/secrets/totp_key
: > infra/secrets/resend_api_key
chmod 644 infra/secrets/*   # readable by the container users; the directory stays 700
```

The secrets directory is git-ignored and excluded from the Docker build context. Images never contain credentials.

To move the secrets outside the checkout, set `RASTERVEIL_SECRETS_DIR`.

**Do not lose `totp_key`.** Without it, existing two-factor enrollments cannot be decrypted, and affected users would have to sign in with recovery codes.

### Email

- `EMAIL_TRANSPORT=resend` needs a key in `resend_api_key`, plus `RESEND_API_KEY_FILE=/run/secrets/resend_api_key` and `EMAIL_FROM` set in `.env`.
- `EMAIL_TRANSPORT=disabled` keeps the service honest when no key is configured:
  - registration and password reset are refused with a clear message;
  - the editor and local projects are unaffected.
- `EMAIL_TRANSPORT=log` exists for development and is refused in production.

## First deployment

```sh
cp .env.example .env    # then edit PUBLIC_APP_URL, EMAIL_*
# create infra/secrets/* as above
scripts/deploy.sh
```

`scripts/deploy.sh` does the following:

1. Refuses to run with uncommitted changes.
2. Takes a backup if the stack is already running.
3. Builds images tagged with the commit id.
4. Runs the migrations.
5. Starts the new release beside the running one, without a public port, and runs `scripts/smoke.sh` against it. If this fails, the running release stays as it is.
6. Switches to the new release, waits for the health checks and runs the smoke test again. If this fails, it returns to the previous release.

### Database roles

| Role | Used by | Rights |
|---|---|---|
| `rasterveil_app` | `api` | Read and change data. No DDL; cannot read the migration history or edit audit events |
| `rasterveil_owner` | `migrate` | Owns the schemas; not a superuser |
| `rasterveil_backup` | `scripts/backup.sh` | Read only; no password, local socket only |
| `rasterveil` | administration | Superuser without a password after the first deployment: `docker exec -it rasterveil-db psql -U rasterveil` |

`infra/db/roles.sql` defines them and `scripts/deploy.sh` applies them, so an older installation is converted by its next deployment.

The one-shot `migrate` service runs the migrations embedded in the binary (`rasterveil-api migrate`) before each new API starts. Outside this stack the API still migrates at startup unless `MIGRATE_ON_START=false`.

## Host reverse proxy

`infra/nginx/` contains three files:

| File | Where it goes |
|---|---|
| `host-vhost.conf` | Virtual host template: replace the hostname and the port |
| `host-limits.conf` | Rate-limit zones, in the `http` context (for example `conf.d/`) |
| `host-proxy.conf` | Shared proxy settings, as `snippets/rasterveil-proxy.conf` |

The host proxy deliberately sets **no** security headers. CSP, COOP/COEP, HSTS and the other headers come from the web container, and API responses carry their own. This keeps the headers consistent instead of duplicated across layers.

To issue a certificate with the HTTP-01 webroot method:

```sh
sudo certbot certonly --webroot -w /var/www/letsencrypt -d rasterveil.example.com --key-type ecdsa
```

Until the certificate exists, the 443 server block can temporarily use any valid certificate on the host, because the ACME challenge location must be reachable first.

Behind Cloudflare, configure `real_ip` so that `$remote_addr` is the visitor address. The proxy forwards it as `X-Real-IP`. The web container trusts this header only from private and loopback addresses, and the API trusts it only from `TRUSTED_PROXIES`.

Cloudflare can also add headers at the edge, depending on the zone's settings. Its script monitor (Page Shield) adds a `Content-Security-Policy-Report-Only` header to a sample of responses, and Network Error Logging adds `NEL` and `Report-To`. Neither blocks anything, but browsers then send reports to Cloudflare: the URLs of the page and of its resources, never image data. Turn both off in the zone if the deployment must not report to a third party. The end-to-end tests ignore report-only violations.

## Operations

| Task | Command |
|---|---|
| Status | `docker compose ps` |
| Logs (JSON, no secrets or query strings) | `docker compose logs -f api` |
| Smoke test | `scripts/smoke.sh [base-url]` |
| Backup | `scripts/backup.sh` (`BACKUP_DIR`, `BACKUP_KEEP`) |
| Restore | `scripts/restore.sh backups/<timestamp> --yes` |
| Check a rollback without changing anything | `scripts/rollback.sh --check [tag]` |
| Roll back the images | `scripts/rollback.sh [tag]` |

### Backups

`scripts/backup.sh` writes a `pg_dump` custom-format archive, a tarball of project storage and `SHA256SUMS` into a mode-700 directory. It keeps the newest 14 backups.

- Keep backups outside any served directory.
- Copy them off the host regularly.
- `.env` and `infra/secrets/` are not included; back them up separately to a secure location.

The restore procedure was validated by restoring a dump into an isolated database and comparing row counts. See the final implementation report.

### One operation at a time

`scripts/deploy.sh`, `scripts/rollback.sh` and `scripts/restore.sh` take the same lock, `.deploy/lock`. While one of them runs, the others stop with exit code 75, name the running operation and change nothing. The kernel releases the lock when the operation ends, also after a crash or `kill -9`, so there is never a stale lock to delete.

A deployment that is interrupted before the switch leaves the running release as it was. The next operation removes the containers that a killed one left behind.

### Rollback and migrations

Images are tagged with the commit id. `.deploy/current` and `.deploy/previous` record the deployed tags.

`scripts/rollback.sh` accepts a release only if all of these are true:

- both of its images are present on the host;
- it contains exactly the migrations that the database has, with the same checksums;
- its `migrate` command works with the current roles, configuration and secrets;
- it starts beside the running release and passes the smoke test there.

Until then the running release is not touched. If the switch itself fails, the script restores the release that was running.

| Exit code | Meaning |
|---|---|
| 0 | Rolled back, or `--check` found the release usable |
| 1 | The switch failed and the earlier release runs again |
| 3 | Refused; nothing was changed |
| 4 | Neither release is healthy; read the output and the logs |

Images from before the separate database roles are refused, because they have no `migrate` command and expect the superuser password. Do not give the API the owner role to run one: deploy a fixed commit instead.

`scripts/test-rollback.sh <api-image> <web-image>` tests all of this on a separate, disposable stack. CI runs it for every change.

Migrations are forward-only and additive where possible. Rolling back across a migration that the older code cannot read requires restoring the backup that `deploy.sh` took before the upgrade.

To remove the public route entirely, disable the host virtual host and reload NGINX. The containers and data are unaffected.

## Resource limits

| Container | Memory | PIDs | Filesystem |
|---|---|---|---|
| API | 1 GiB | 256 | read-only root, no capabilities |
| Web | 256 MiB | 128 | read-only root, no capabilities |
| Database | 1 GiB | 200 | — |

- At most 4 Argon2 hashes run concurrently (`PASSWORD_HASH_CONCURRENCY`).
- At most 2 project uploads are validated at once.
