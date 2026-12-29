# shellcheck shell=bash
# Shared by deploy.sh and rollback.sh: checks a release beside the running one, then switches to it.
# Sourced from the repository root. RASTERVEIL_PROJECT names a second, isolated stack (scripts/test-rollback.sh).

project="${RASTERVEIL_PROJECT:-rasterveil}"
candidate_api="$project-candidate-api"
candidate_web="$project-candidate-web"

refuse() { echo "$*" >&2; return 1; }

# One deployment, rollback or restore at a time: lock_releases <what is running>.
#
# The kernel holds the lock for the process and for the commands it started, and drops it when the last of them ends,
# also after a crash or a kill. There is no stale lock to remove, so .deploy/lock must never be deleted by hand.
# Exit code 75 means "try again later": nothing was checked or changed.
lock_releases() {
  mkdir -p .deploy
  exec 9>> .deploy/lock
  if ! flock -n 9; then
    echo "Blocked: $(cat .deploy/lock) is still running. Nothing was changed; try again when it ends." >&2
    exit 75
  fi
  printf '%s (PID %s, since %s)\n' "$1" "$$" "$(date -u +%FT%TZ)" > .deploy/lock
}

images_exist() {
  local image
  for image in "rasterveil-api:$1" "rasterveil-web:$1"; do
    docker image inspect "$image" >/dev/null 2>&1 || refuse "Image $image does not exist." || return 1
  done
}

# The release must know exactly the migrations that the database has: sqlx stops at a migration it does not know,
# and a rollback must never apply new ones. Tags are commit ids, so the migrations of a release come from Git.
schema_matches() {
  local tag="$1" file expected actual
  git cat-file -e "$tag^{commit}" 2>/dev/null || refuse "$tag is not a commit of this repository, so its schema is unknown." || return 1
  expected="$(git ls-tree -r --name-only "$tag" -- apps/api/migrations | sort | while read -r file; do
    printf '%d %s\n' "$((10#$(basename "$file" | cut -d_ -f1)))" "$(git cat-file blob "$tag:$file" | sha384sum | cut -d' ' -f1)"
  done)"
  actual="$(docker exec "$project-db" psql -X -q -At -F ' ' -v ON_ERROR_STOP=1 -U rasterveil -d rasterveil \
    -c "SELECT version, encode(checksum, 'hex') FROM _sqlx_migrations WHERE success ORDER BY version")" \
    || refuse "The migration history cannot be read." || return 1
  [[ -n "$expected" && "$expected" == "$actual" ]] \
    || refuse "The database schema is not the one that $tag was built for. See docs/deployment/README.md, \"Rollback and migrations\"."
}

# Applies the migrations of a release with the schema owner's credentials. Nothing changes when the schema is current.
run_migrations() {
  RASTERVEIL_TAG="$1" timeout 300 docker compose run --rm -T --no-deps --name "$project-candidate-migrate" migrate \
    || refuse "The migrate command of $1 failed."
}

remove_candidates() { docker rm -fv "$candidate_api" "$candidate_web" "$project-candidate-migrate" >/dev/null 2>&1 || true; }

# Starts both images with the production configuration, credentials and hardening, next to the running containers and
# without a published port. The running release keeps serving.
candidate_ready() {
  local tag="$1" address i
  local -x RASTERVEIL_TAG="$tag"
  remove_candidates
  docker compose run -d -T --no-deps --name "$candidate_api" api >/dev/null || refuse "The API of $tag cannot be created." || return 1
  for ((i = 0; i < ${RASTERVEIL_READY_ATTEMPTS:-30}; i++)); do
    [[ "$(docker inspect -f '{{.State.Running}}' "$candidate_api")" == true ]] || break
    # /ready also needs the database and the storage. The API image has no HTTP client; the web image has one.
    if docker run --rm --network "container:$candidate_api" --cap-drop ALL --entrypoint wget "rasterveil-web:$tag" \
      -q -T 3 -O /dev/null http://127.0.0.1:8080/ready 2>/dev/null; then
      docker compose run -d -T --no-deps --name "$candidate_web" web >/dev/null || refuse "The web server of $tag cannot be created." || return 1
      sleep 1
      address="$(docker inspect -f '{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}' "$candidate_web")"
      if [[ -n "$address" ]] && scripts/smoke.sh "http://$address:8080"; then return 0; fi
      refuse "The web server of $tag failed the smoke test."
      return 1
    fi
    sleep 1
  done
  docker logs --tail 5 "$candidate_api" >&2 || true
  refuse "The API of $tag did not become ready."
}

# Replaces the running containers. The schema is already checked, so the migrate service stays out of it.
switch_to() {
  RASTERVEIL_TAG="$1" docker compose up -d --no-build --no-deps --wait --wait-timeout 180 api web && scripts/smoke.sh
}
