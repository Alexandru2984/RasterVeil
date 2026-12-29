#!/usr/bin/env bash
# Restores a backup made by scripts/backup.sh.  DESTRUCTIVE: replaces the
# current database contents and project storage.
#
#   scripts/restore.sh backups/20260101T000000Z --yes
set -euo pipefail

src="${1:-}"
if [[ -z "$src" || ! -f "$src/db.dump" || ! -f "$src/storage.tar.gz" ]]; then
  echo "usage: $0 <backup-dir> --yes" >&2
  exit 2
fi
if [[ "${2:-}" != "--yes" ]]; then
  echo "This replaces the current database and storage with $src. Re-run with --yes to continue." >&2
  exit 2
fi
(cd "$src" && sha256sum -c SHA256SUMS)

root="$(cd "$(dirname "$0")/.." && pwd)"
cd "$root"
source scripts/lib/release.sh
# A deployment would migrate the database or start the API in the middle of the restore.
lock_releases "restore of $src"

echo "Stopping the API…"
docker compose stop web api

echo "Restoring database…"
docker exec -i "$project-db" pg_restore -U rasterveil -d rasterveil --clean --if-exists --no-owner < "$src/db.dump"
scripts/database-roles.sh apply # the restored tables belong to the superuser until this runs

echo "Restoring project storage…"
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
tar -xzf "$src/storage.tar.gz" -C "$tmp"
# The archive holds a single top-level "storage" directory.
docker cp "$tmp/storage/." "$project-api:/data/storage/"

echo "Starting the stack…"
docker compose up -d --wait
echo "Restore complete."
