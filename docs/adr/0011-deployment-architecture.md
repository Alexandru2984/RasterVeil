# ADR-0011: Deployment architecture

**Status:** accepted

## Context

The application is deployed on a shared host that already runs a reverse proxy, a CDN tunnel and unrelated services. Deployment must not interfere with them.

## Decision

- A Docker Compose project (`rasterveil`) with three containers (web, api, db).
- Two networks: `edge`, and `backend`, which is internal.
- Only the web container publishes a port, on loopback.
- The host's existing reverse proxy gets one virtual host with its own certificate. The tunnel's existing catch-all route already reaches it, so the tunnel configuration is unchanged.

## Alternatives

| Alternative | Why not |
|---|---|
| A dedicated tunnel route straight to the container | Bypasses the host proxy's rate limits and TLS conventions |
| Running on the host without containers | Dependency conflicts with other services, and weaker isolation |

## Trade-offs

Two NGINX layers (host and container), each with a clearly separated role (see `docs/architecture/infrastructure.md`).

## Consequences

- The deployment is self-contained and reversible: remove the virtual host and run `docker compose down`.
- Deploys, rollbacks and backups are scripted.
