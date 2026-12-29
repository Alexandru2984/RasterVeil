#!/usr/bin/env bash
# Tests scripts/rollback.sh and scripts/deploy.sh against a real, separate stack: its own project, port, volumes and generated secrets.
#
#   scripts/test-rollback.sh <api-image> <web-image>    # images built from the current commit
#
# Broken releases are small images made here. Each one must be refused while the running release keeps serving.
set -euo pipefail

api_image="${1:?usage: $0 <api-image> <web-image>}"
web_image="${2:?usage: $0 <api-image> <web-image>}"
source_root="$(cd "$(dirname "$0")/.." && pwd)"

export RASTERVEIL_PROJECT=rasterveil-rollback-test RASTERVEIL_HTTP_PORT="${RASTERVEIL_TEST_PORT:-18959}" RASTERVEIL_READY_ATTEMPTS=6
unset RASTERVEIL_SECRETS_DIR RASTERVEIL_TAG
if [[ -n "$(docker ps -aq --filter "name=^$RASTERVEIL_PROJECT")" ]]; then
  echo "The test stack already exists. Remove it: docker compose -p $RASTERVEIL_PROJECT down -v" >&2
  exit 2
fi

work="$(mktemp -d)"
tags=()
cleanup() {
  cd "$work/repo" 2>/dev/null && docker compose --progress quiet down -v --timeout 2 >/dev/null 2>&1
  docker ps -aq --filter "name=^$RASTERVEIL_PROJECT" | xargs -r docker rm -fv >/dev/null
  for t in "${tags[@]}"; do docker image rm "rasterveil-api:$t" "rasterveil-web:$t" >/dev/null 2>&1 || true; done
  rm -rf "$work"
}
trap cleanup EXIT

# Tags are commit ids, so every test release is a commit in a private clone.
git clone -q --shared "$source_root" "$work/repo"
cp "$source_root/compose.yaml" "$work/repo/"
cp -r "$source_root/scripts" "$source_root/infra" "$work/repo/"
cd "$work/repo"
rm -rf infra/secrets
git config user.name test && git config user.email test@example.invalid
umask 077; mkdir infra/secrets
for f in db_password db_owner_password db_app_password; do openssl rand -hex 24 | tr -d '\n' > "infra/secrets/$f"; done
openssl rand -base64 32 | tr -d '\n' > infra/secrets/totp_key
: > infra/secrets/resend_api_key
chmod 644 infra/secrets/*
printf 'PUBLIC_APP_URL=https://rasterveil.example.com\nEMAIL_TRANSPORT=disabled\n' > .env

# release <name> <api-image> <web-image>: commits, tags both images with the commit and prints the tag.
release() {
  git commit -q --allow-empty -m "$1"
  local tag; tag="$(git rev-parse --short=12 HEAD)"
  docker tag "$2" "rasterveil-api:$tag"; docker tag "$3" "rasterveil-web:$tag"
  echo "$tag"
}
# fake <command for serving> [command for migrate]: an API image with a shell script instead of the binary.
fake() {
  docker build -q --build-arg SERVE="$1" --build-arg MIGRATE="${2:-exit 0}" - <<'DOCKER'
FROM busybox:1.37
ARG SERVE MIGRATE
RUN printf '#!/bin/sh\ncase "$1" in migrate) %s ;; healthcheck) exit 1 ;; *) %s ;; esac\n' "$MIGRATE" "$SERVE" > /entry && chmod 755 /entry
USER 65532:65532
ENTRYPOINT ["/entry"]
DOCKER
}

good="$(release good "$api_image" "$web_image")"; tags+=("$good")
next="$(release next "$api_image" "$web_image")"; tags+=("$next")

echo "Starting $good…"
docker compose --progress quiet up -d --wait db
scripts/database-roles.sh apply >/dev/null
source scripts/lib/release.sh
{ run_migrations "$good" && switch_to "$good"; } > "$work/log" 2>&1 || { cat "$work/log" >&2; exit 1; }
scripts/database-roles.sh close-admin >/dev/null
sql() { docker exec -i "$project-db" psql -X -q -At -v ON_ERROR_STOP=1 -U rasterveil -d rasterveil; }
mkdir -p .deploy; echo "$good" > .deploy/current; echo "$next" > .deploy/previous

# User data in both places that hold it.
sql <<'SQL'
INSERT INTO storage_deletions (storage_key, queued_at) VALUES ('rollback-test-marker', now() + interval '1 day');
SQL
echo "rollback test" > "$work/marker"
docker cp -q "$work/marker" "$project-api:/data/storage/projects/marker"

data() {
  docker exec "$project-db" pg_dump -U rasterveil_backup -d rasterveil --data-only --exclude-table-data='tower_sessions.*' \
    | grep -vE '^(\\(un)?restrict|--)' | sed 's/rollback-test-marker\t.*/marker/' | sha256sum
  docker cp -q "$project-api:/data/storage/projects/marker" - | tar -xO | sha256sum
}
running() { docker inspect -f '{{.Id}} {{.State.StartedAt}} {{.Config.Image}}' "$project-api" "$project-web"; }
serving() { [[ "$(curl -s -o /dev/null -w '%{http_code}' "http://127.0.0.1:$RASTERVEIL_HTTP_PORT/api/v1/auth/me")" == 200 ]]; }
before_data="$(data)"
passed=0
fail() { echo "FAIL  $1" >&2; cat "$work/log" >&2; exit 1; }
pass() { echo "ok    $1"; passed=$((passed + 1)); }

# refused <name> <tag> <expected message>: exit 3, same containers, still serving, same data, same recorded state.
refused() {
  local before state code=0
  before="$(running)"; state="$(cat .deploy/current .deploy/previous)"
  scripts/rollback.sh "$2" > "$work/log" 2>&1 || code=$?
  [[ $code == 3 ]] || fail "$1: exit code $code instead of 3"
  grep -qF "$3" "$work/log" || fail "$1: missing message: $3"
  [[ "$(running)" == "$before" ]] || fail "$1: the running containers changed"
  serving || fail "$1: the running release stopped serving"
  [[ "$(data)" == "$before_data" ]] || fail "$1: data changed"
  [[ "$(cat .deploy/current .deploy/previous)" == "$state" ]] || fail "$1: recorded state changed"
  [[ -z "$(docker ps -aq --filter "name=^$project-candidate")" ]] || fail "$1: a candidate container was left behind"
  pass "$1"
}

scripts/rollback.sh --check > "$work/log" 2>&1 || fail "check of a compatible release"
[[ "$(cat .deploy/current)" == "$good" ]] || fail "check changed the recorded state"
pass "check of a compatible release"

refused "missing image" 000000000000 "does not exist"

t="$(release no-migrate "$(fake 'exit 2' 'exit 2')" "$web_image")"; tags+=("$t")
refused "image without the migrate command" "$t" "migrate command of $t failed"
t="$(release crash "$(fake 'echo broken; exit 1')" "$web_image")"; tags+=("$t")
refused "API that exits at startup" "$t" "did not become ready"
t="$(release not-ready "$(fake 'sleep 600')" "$web_image")"; tags+=("$t")
refused "API that never becomes ready" "$t" "did not become ready"
t="$(release bad-web "$api_image" "$(docker build -q - <<< $'FROM busybox:1.37\nENTRYPOINT ["sleep", "600"]')")"; tags+=("$t")
refused "web server that does not answer" "$t" "failed the smoke test"

echo "ALTER TABLE users ADD COLUMN later int;" > apps/api/migrations/0099_later.sql; git add apps/api/migrations
t="$(release other-schema "$api_image" "$web_image")"; tags+=("$t")
refused "release with another schema" "$t" "schema is not the one"
git rm -q -f apps/api/migrations/0099_later.sql

cp infra/secrets/db_app_password "$work/password"; printf 'wrong' > infra/secrets/db_app_password
refused "rejected database password" "$next" "did not become ready"
cp "$work/password" infra/secrets/db_app_password
sed -i.bak '/PUBLIC_APP_URL/d' .env
refused "missing required setting" "$next" "did not become ready"
mv .env.bak .env

# This web server works as a candidate and fails once it answers to the name "web", that is, after the switch.
late="$(docker build -q --build-arg BASE="$web_image" - <<'DOCKER'
ARG BASE
FROM $BASE
CMD ["sh", "-c", "case \" $(getent hosts web) \" in *\"$(hostname -i | tr -d ' ')\"*) exit 1 ;; esac; exec nginx -g 'daemon off;'"]
DOCKER
)"
t="$(release late-failure "$api_image" "$late")"; tags+=("$t")
code=0; scripts/rollback.sh "$t" > "$work/log" 2>&1 || code=$?
[[ $code == 1 ]] || fail "failure after the switch: exit code $code instead of 1"
grep -qF "$good is running again" "$work/log" || fail "failure after the switch: no recovery"
[[ "$(docker inspect -f '{{.Config.Image}}' "$project-api")" == "rasterveil-api:$good" ]] || fail "failure after the switch: wrong image"
serving && [[ "$(data)" == "$before_data" && "$(cat .deploy/current)" == "$good" ]] || fail "failure after the switch: state or data changed"
pass "recovery after a failed switch"

scripts/rollback.sh > "$work/log" 2>&1 || fail "compatible rollback"
[[ "$(cat .deploy/current) $(cat .deploy/previous)" == "$next $good" ]] || fail "compatible rollback: recorded state"
[[ "$(docker inspect -f '{{.Config.Image}}' "$project-api")" == "rasterveil-api:$next" ]] || fail "compatible rollback: wrong image"
serving && [[ "$(data)" == "$before_data" ]] || fail "compatible rollback: data changed"
pass "compatible rollback keeps the data"

# Deployments, one at a time. The images exist already, so "docker compose build" only gives them the tag of the commit.
real_docker="$(command -v docker)"
mkdir "$work/bin"
cat > "$work/bin/docker" <<SHIM
#!/usr/bin/env bash
if [[ "\$1 \$2" == "compose build" ]]; then
  "$real_docker" tag "\$(cat "$work/api")" "rasterveil-api:\$RASTERVEIL_TAG"
  "$real_docker" tag "\$(cat "$work/web")" "rasterveil-web:\$RASTERVEIL_TAG"
  if [[ -e "$work/edit-during-build" ]]; then echo >> compose.yaml; fi
  exit 0
fi
exec "$real_docker" "\$@"
SHIM
chmod 755 "$work/bin/docker"
export PATH="$work/bin:$PATH"
# commit <name> <api-image> <web-image>: the commit that the next scripts/deploy.sh builds. Sets $t.
commit() {
  git add -A; git commit -q --allow-empty -m "$1"
  t="$(git rev-parse --short=12 HEAD)"; tags+=("$t")
  echo "$2" > "$work/api"; echo "$3" > "$work/web"
}
candidate_running() { [[ "$(docker inspect -f '{{.State.Running}}' "$project-candidate-api" 2>/dev/null)" == true ]]; }
wait_for_candidate() {
  for ((i = 0; i < 150; i++)); do candidate_running && return 0; sleep 0.2; done
  fail "the deployment did not start a candidate"
}
# blocked <name> <command…>: exit 75 with the name of the running operation, and nothing changed.
blocked() {
  local name="$1" code=0 before state; shift
  before="$(running)"; state="$(cat .deploy/current .deploy/previous)"
  "$@" > "$work/log" 2>&1 || code=$?
  [[ $code == 75 ]] || fail "$name: exit code $code instead of 75"
  grep -qF "Blocked: deployment of $t" "$work/log" || fail "$name: the running deployment is not named"
  [[ "$(running) $(cat .deploy/current .deploy/previous)" == "$before $state" ]] || fail "$name: something changed"
  pass "$name"
}
unchanged() {
  [[ "$(running)" == "$live" ]] || fail "$1: the running containers changed"
  serving || fail "$1: the running release stopped serving"
  [[ "$(cat .deploy/current)" == "$next" && "$(data)" == "$before_data" ]] || fail "$1: state or data changed"
}
# A command that the script had started, such as docker, keeps the lock until it ends.
released() { flock -w 30 .deploy/lock true || fail "the lock was not released"; }
live="$(running)"
slow="$(fake 'sleep 600')"

commit slow "$slow" "$web_image"
RASTERVEIL_READY_ATTEMPTS=60 scripts/deploy.sh > "$work/deploy.log" 2>&1 &
deploying=$!
wait_for_candidate
blocked "a second deployment waits its turn" scripts/deploy.sh
blocked "a rollback during a deployment" scripts/rollback.sh
mkdir "$work/backup"; touch "$work/backup/db.dump" "$work/backup/storage.tar.gz"
(cd "$work/backup" && sha256sum ./* > SHA256SUMS)
blocked "a restore during a deployment" scripts/restore.sh "$work/backup" --yes

# Interrupted from outside, as by a closed terminal: it cleans up after itself.
kill -TERM "$deploying"; wait "$deploying" 2>/dev/null || true
unchanged "interrupted deployment"
[[ -z "$(docker ps -aq --filter "name=^$project-candidate")" ]] || fail "interrupted deployment: a candidate was left behind"
released
scripts/rollback.sh --check "$good" > "$work/log" 2>&1 || fail "interrupted deployment: the lock was not released"
pass "an interrupted deployment changes nothing and releases the lock"

# Killed: nothing can clean up, but the kernel drops the lock and the next operation removes the candidate.
RASTERVEIL_READY_ATTEMPTS=60 scripts/deploy.sh > "$work/deploy.log" 2>&1 &
deploying=$!
wait_for_candidate
kill -KILL "$deploying"; wait "$deploying" 2>/dev/null || true
released
unchanged "killed deployment"
scripts/rollback.sh --check "$good" > "$work/log" 2>&1 || fail "killed deployment: the next operation is blocked"
pass "a killed deployment leaves no lock behind"

code=0; scripts/deploy.sh > "$work/log" 2>&1 || code=$?
[[ $code == 1 ]] || fail "failed deployment: exit code $code"
grep -qF "Deployment of $t refused. $next is still running." "$work/log" || fail "failed deployment: missing message"
unchanged "failed deployment"
pass "a failed deployment keeps the running release"

commit edited "$api_image" "$web_image"
touch "$work/edit-during-build"
code=0; scripts/deploy.sh > "$work/log" 2>&1 || code=$?
rm "$work/edit-during-build"; git checkout -q compose.yaml
[[ $code == 1 ]] || fail "checkout edited during the build: exit code $code"
grep -qF "changed during the build" "$work/log" || fail "checkout edited during the build: missing message"
unchanged "checkout edited during the build"
pass "a checkout that changes during the build is not deployed"

commit deployable "$api_image" "$web_image"
scripts/deploy.sh > "$work/log" 2>&1 || fail "deployment after the failures"
[[ "$(cat .deploy/current) $(cat .deploy/previous)" == "$t $next" ]] || fail "deployment after the failures: recorded state"
[[ "$(docker inspect -f '{{.Config.Image}}' "$project-api")" == "rasterveil-api:$t" ]] || fail "deployment after the failures: wrong image"
serving || fail "deployment after the failures: not serving"
pass "the next deployment works and records the release to go back to"

role="$(echo "SELECT string_agg(DISTINCT usename || ':' || (SELECT rolsuper FROM pg_roles r WHERE r.rolname = usename), ',')
              FROM pg_stat_activity WHERE client_addr IS NOT NULL" | sql)"
[[ "$role" == "rasterveil_app:false" ]] || fail "the API signs in as $role"
[[ "$(echo "SELECT rolpassword IS NULL FROM pg_authid WHERE rolname = 'rasterveil'" | sql)" == t ]] || fail "the superuser has a password again"
pass "the API keeps its restricted database role"
echo "$passed deployment and rollback tests passed"
