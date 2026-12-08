#!/usr/bin/env bash
# Re-deploys the previously deployed image tag (or the tag given).
# Note: database migrations are forward-only; rolling back across a schema
# change needs scripts/restore.sh with a backup taken before the deploy.
set -euo pipefail

root="$(cd "$(dirname "$0")/.." && pwd)"
cd "$root"
target="${1:-$(cat .deploy/previous 2>/dev/null || true)}"
if [[ -z "$target" ]]; then
  echo "No previous deployment recorded; pass a tag." >&2
  exit 2
fi
docker image inspect "rasterveil-api:$target" "rasterveil-web:$target" >/dev/null
RASTERVEIL_TAG="$target" docker compose up -d --no-build --wait --wait-timeout 180
scripts/smoke.sh
current="$(cat .deploy/current 2>/dev/null || true)"
[[ -n "$current" ]] && echo "$current" > .deploy/previous
echo "$target" > .deploy/current
echo "Rolled back to $target"
