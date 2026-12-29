#!/usr/bin/env bash
# Backs up the RasterVeil database and project storage.
#
#   scripts/backup.sh            # writes to $BACKUP_DIR (default ./backups)
#
# Produces <timestamp>/db.dump (pg_dump custom format), storage.tar.gz and
# SHA256SUMS. Keeps the newest $BACKUP_KEEP (default 14) backups.
set -euo pipefail

root="$(cd "$(dirname "$0")/.." && pwd)"
project="${RASTERVEIL_PROJECT:-rasterveil}"
dir="${BACKUP_DIR:-$root/backups}"
keep="${BACKUP_KEEP:-14}"
ts="$(date -u +%Y%m%dT%H%M%SZ)"
out="$dir/$ts"

umask 077
mkdir -p "$out"

echo "Backing up database…"
docker exec "$project-db" pg_dump -U rasterveil_backup -d rasterveil -Fc --no-owner > "$out/db.dump"

echo "Backing up project storage…"
docker cp "$project-api:/data/storage" - | gzip -6 > "$out/storage.tar.gz"

(cd "$out" && sha256sum db.dump storage.tar.gz > SHA256SUMS)
echo "Backup written to $out ($(du -sh "$out" | cut -f1))"

# Retention: newest $keep timestamped directories survive.
mapfile -t old < <(find "$dir" -mindepth 1 -maxdepth 1 -type d -name '20*Z' | sort -r | tail -n +"$((keep + 1))")
for d in "${old[@]}"; do rm -rf -- "$d"; echo "Removed old backup $(basename "$d")"; done
