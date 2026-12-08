# ADR-0010: Object storage

**Status:** accepted

## Context

Cloud projects are immutable, versioned binary objects of up to about 95 MiB. The deployment is a single host.

## Decision

- Objects are stored on a filesystem volume, behind a narrow interface: `stage` (stream, size-limit, SHA-256), `commit` (fsync and rename), `open_read`, `delete`.
- Only the server generates keys, and keys are validated by pattern.
- Deletions go through a database queue, enqueued in the same transaction as the row changes.

## Alternatives

| Alternative | Why not |
|---|---|
| S3-compatible storage (Cloudflare R2) now | Adds credentials and an external dependency the single-host deployment does not need. It remains the intended backend for multi-host setups, and the interface was designed so it can be added |
| Blobs in PostgreSQL | Simple, but bloats backups and WAL, and streaming is awkward |

## Trade-offs

Capacity is bounded by the host disk, and per-user quotas enforce fairness. Backups must include the volume; `scripts/backup.sh` does this.

## Consequences

Uploads are crash-safe: a file becomes visible only after both the rename and the database commit succeed.
