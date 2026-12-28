#!/usr/bin/env bash
# Builds and deploys the current commit, with automatic rollback when the
# smoke test fails.
#
#   scripts/deploy.sh
#
# Images are tagged with the commit id; the previous tag is kept for
# scripts/rollback.sh. A database backup is taken first when the stack is up.
set -euo pipefail

root="$(cd "$(dirname "$0")/.." && pwd)"
cd "$root"

if [[ -n "$(git status --porcelain --untracked-files=no)" ]]; then
  echo "Refusing to deploy with uncommitted changes." >&2
  exit 1
fi
for f in db_password totp_key resend_api_key; do
  [[ -e "${RASTERVEIL_SECRETS_DIR:-infra/secrets}/$f" ]] || { echo "missing secret file: $f (see docs/deployment/README.md)" >&2; exit 1; }
done

tag="$(git rev-parse --short=12 HEAD)"
state="$root/.deploy"
mkdir -p "$state"
previous="$(cat "$state/current" 2>/dev/null || true)"

# Every service signs in to PostgreSQL with its own role.
scripts/database-roles.sh secrets
docker compose up -d --wait db
scripts/database-roles.sh apply

if docker inspect rasterveil-db >/dev/null 2>&1 && docker inspect rasterveil-api >/dev/null 2>&1; then
  scripts/backup.sh
fi

echo "Building $tag…"
RASTERVEIL_TAG="$tag" nice -n 10 docker compose build

echo "Starting $tag…"
if RASTERVEIL_TAG="$tag" docker compose up -d --wait --wait-timeout 180 && scripts/smoke.sh; then
  scripts/database-roles.sh close-admin
  [[ -n "$previous" && "$previous" != "$tag" ]] && echo "$previous" > "$state/previous"
  echo "$tag" > "$state/current"
  echo "Deployed $tag"
else
  echo "Deployment of $tag failed." >&2
  if [[ -n "$previous" ]]; then
    echo "Rolling back to $previous…" >&2
    RASTERVEIL_TAG="$previous" docker compose up -d --no-build --wait --wait-timeout 180
  fi
  exit 1
fi
