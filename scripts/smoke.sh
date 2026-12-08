#!/usr/bin/env bash
# Post-deploy smoke test.  Usage: scripts/smoke.sh [base-url]
# Checks static delivery, security headers, the API proxy and CSRF/auth guards.
set -euo pipefail

base="${1:-http://127.0.0.1:${RASTERVEIL_HTTP_PORT:-18850}}"
fail=0
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT

check() {
  local name="$1" ok="$2"
  if [[ "$ok" == "1" ]]; then printf '  ok    %s\n' "$name"; else printf '  FAIL  %s\n' "$name"; fail=1; fi
}

status() { curl -s -o "$tmp/body" -D "$tmp/headers" -w '%{http_code}' "$@" || echo 000; }
header() { grep -i "^$1:" "$tmp/headers" | head -1 | cut -d' ' -f2- | tr -d '\r'; }

echo "Smoke test: $base"

check "web health" "$([[ "$(status "$base/healthz")" == 200 ]] && echo 1 || echo 0)"

code="$(status "$base/")"
check "index served" "$([[ $code == 200 ]] && grep -q 'id="root"' "$tmp/body" && echo 1 || echo 0)"
check "CSP header" "$([[ "$(header content-security-policy)" == *"frame-ancestors 'none'"* ]] && echo 1 || echo 0)"
check "cross-origin isolation headers" "$([[ "$(header cross-origin-embedder-policy)" == require-corp && "$(header cross-origin-opener-policy)" == same-origin ]] && echo 1 || echo 0)"
check "index not cached" "$([[ "$(header cache-control)" == no-cache* ]] && echo 1 || echo 0)"

entry="$(grep -oE '/assets/[^"]+\.js' "$tmp/body" | head -1 || true)"
if [[ -n "$entry" ]]; then
  code="$(status "$base$entry")"
  check "hashed asset immutable" "$([[ $code == 200 && "$(header cache-control)" == *immutable* ]] && echo 1 || echo 0)"
else
  check "entry script referenced" 0
fi

code="$(status "$base/api/v1/auth/me")"
check "API reachable (anonymous /auth/me)" "$([[ $code == 200 ]] && grep -q '"user":null' "$tmp/body" && echo 1 || echo 0)"
check "API responses not cached" "$([[ "$(header cache-control)" == *no-store* ]] && echo 1 || echo 0)"

code="$(status -X POST -H 'Content-Type: application/json' --data '{}' "$base/api/v1/auth/login")"
check "CSRF guard rejects requests without the marker header" "$([[ $code == 403 ]] && echo 1 || echo 0)"

code="$(status "$base/api/v1/projects")"
check "projects require authentication" "$([[ $code == 401 ]] && echo 1 || echo 0)"

code="$(status "$base/api/v1/openapi.json")"
check "OpenAPI document" "$([[ $code == 200 ]] && grep -q '"openapi"' "$tmp/body" && echo 1 || echo 0)"

code="$(status "$base/.env")"
check "dotfiles not served" "$([[ $code == 403 || $code == 404 ]] && echo 1 || echo 0)"

if [[ $fail -ne 0 ]]; then echo "Smoke test FAILED"; exit 1; fi
echo "Smoke test passed"
