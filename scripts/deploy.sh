#!/usr/bin/env bash
# Builds and deploys the current commit. The new release is tested beside the
# running one first; if it fails after the switch, the previous one returns.
#
#   scripts/deploy.sh
#
# Exit code 75: another deployment, rollback or restore is running, and nothing was changed.
# Images are tagged with the commit id; the previous tag is kept for
# scripts/rollback.sh. A database backup is taken first when the stack is up.
set -euo pipefail

root="$(cd "$(dirname "$0")/.." && pwd)"
cd "$root"
source scripts/lib/release.sh

if [[ -n "$(git status --porcelain --untracked-files=no)" ]]; then
  echo "Refusing to deploy with uncommitted changes." >&2
  exit 1
fi
for f in db_password totp_key resend_api_key; do
  [[ -e "${RASTERVEIL_SECRETS_DIR:-infra/secrets}/$f" ]] || { echo "missing secret file: $f (see docs/deployment/README.md)" >&2; exit 1; }
done

tag="$(git rev-parse --short=12 HEAD)"
state="$root/.deploy"
lock_releases "deployment of $tag"
previous="$(cat "$state/current" 2>/dev/null || true)"

# Every service signs in to PostgreSQL with its own role.
scripts/database-roles.sh secrets
docker compose up -d --wait db
scripts/database-roles.sh apply

if docker inspect "$project-db" >/dev/null 2>&1 && docker inspect "$project-api" >/dev/null 2>&1; then
  scripts/backup.sh
fi

echo "Building $tag…"
RASTERVEIL_TAG="$tag" nice -n 10 docker compose build
# The images carry the commit id, so they must hold exactly that commit. A build takes minutes in a shared checkout.
if [[ "$(git rev-parse --short=12 HEAD)" != "$tag" || -n "$(git status --porcelain --untracked-files=no)" ]]; then
  echo "The checkout changed during the build. Deployment of $tag refused.${previous:+ $previous is still running.}" >&2
  exit 1
fi

# Migrations only add to the schema, so the running release keeps working on it.
trap remove_candidates EXIT
echo "Checking $tag…"
if ! run_migrations "$tag" || { [[ -n "$previous" ]] && ! candidate_ready "$tag"; }; then
  echo "Deployment of $tag refused.${previous:+ $previous is still running.}" >&2
  exit 1
fi
remove_candidates

echo "Starting $tag…"
if switch_to "$tag"; then
  scripts/database-roles.sh close-admin
  [[ -n "$previous" && "$previous" != "$tag" ]] && echo "$previous" > "$state/previous"
  echo "$tag" > "$state/current"
  echo "Deployed $tag"
else
  echo "Deployment of $tag failed." >&2
  if [[ -n "$previous" ]]; then
    echo "Going back to $previous…" >&2
    switch_to "$previous"
  fi
  exit 1
fi
