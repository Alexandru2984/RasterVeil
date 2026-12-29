#!/usr/bin/env bash
# Goes back to the previously deployed release, or to the given one.
#
#   scripts/rollback.sh [tag]
#   scripts/rollback.sh --check [tag]   # only checks; changes nothing
#
# The release is started and tested beside the running one first. If any check fails, the running release stays as it
# is (exit 3). If the switch itself fails, the running release is started again (exit 1). Exit 75: another deployment,
# rollback or restore is running, and nothing was changed.
set -euo pipefail

root="$(cd "$(dirname "$0")/.." && pwd)"
cd "$root"
source scripts/lib/release.sh

check_only=0
[[ "${1:-}" == --check ]] && { check_only=1; shift; }
# Locked before the recorded releases are read: a deployment that ends in between would change both.
lock_releases "rollback${1:+ to $1}"
target="${1:-$(cat .deploy/previous 2>/dev/null || true)}"
current="$(cat .deploy/current 2>/dev/null || true)"
if [[ -z "$target" || -z "$current" ]]; then
  echo "No previous deployment recorded; pass a tag." >&2
  exit 2
fi
if [[ "$target" == "$current" && $check_only == 0 ]]; then
  echo "$target is already running." >&2
  exit 2
fi

trap remove_candidates EXIT
if ! { images_exist "$target" && schema_matches "$target" && run_migrations "$target" && candidate_ready "$target"; }; then
  echo "Rollback to $target refused. $current is still running and nothing was changed." >&2
  exit 3
fi
remove_candidates
if [[ $check_only == 1 ]]; then
  echo "$target can replace $current."
  exit 0
fi

if switch_to "$target"; then
  echo "$current" > .deploy/previous
  echo "$target" > .deploy/current
  echo "Rolled back to $target"
elif echo "$target failed after the switch. Starting $current again…" >&2 && switch_to "$current"; then
  echo "$current is running again." >&2
  exit 1
else
  echo "Neither $target nor $current is healthy. Check: docker compose logs api web" >&2
  exit 4
fi
