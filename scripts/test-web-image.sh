#!/usr/bin/env bash
# Checks that the web image serves the WebAssembly engine identically with every encoding.
# Usage: scripts/test-web-image.sh <web-image>
set -euo pipefail

image=${1:?usage: test-web-image.sh <web-image>}
container=$(docker run -d --user nginx -p 127.0.0.1::8080 --add-host api:127.0.0.1 "$image")
work=$(mktemp -d)
trap 'docker rm -f "$container" >/dev/null; rm -r "$work"' EXIT
base="http://$(docker port "$container" 8080)"
for _ in $(seq 1 50); do
  curl -fs "$base/healthz" >/dev/null && break
  sleep 0.2
done

engines=$(docker exec "$container" sh -c 'cd /usr/share/nginx/html && ls assets/*.wasm')
for engine in $engines; do
  original=$(docker exec "$container" sha256sum "/usr/share/nginx/html/$engine" | cut -d' ' -f1)
  for accept in identity gzip 'gzip, deflate, br, zstd' 'br;q=0, gzip'; do
    case $accept in
      identity) encoding='' ;;
      *zstd) encoding=br ;;
      *) encoding=gzip ;;
    esac
    curl -fsS -D "$work/headers" -o "$work/body" -H "Accept-Encoding: $accept" "$base/$engine"
    tr -d '\r' <"$work/headers" >"$work/clean"
    for header in "Content-Type: application/wasm" "Vary: Accept-Encoding" \
      "Cache-Control: public, max-age=31536000, immutable" "Cross-Origin-Embedder-Policy: require-corp" \
      ${encoding:+"Content-Encoding: $encoding"}; do
      grep -qixF "$header" "$work/clean" || { echo "$engine [$accept]: missing '$header'" >&2; exit 1; }
    done
    case $encoding in
      br) docker run --rm -i --entrypoint node node:24-alpine -e \
        'process.stdin.pipe(require("node:zlib").createBrotliDecompress()).pipe(process.stdout)' ;;
      gzip) gunzip -c ;;
      *) cat ;;
    esac <"$work/body" >"$work/plain"
    [[ $(sha256sum <"$work/plain" | cut -d' ' -f1) == "$original" ]] ||
      { echo "$engine [$accept]: the content differs from the original" >&2; exit 1; }
    echo "ok   $engine [$accept] $(stat -c %s "$work/body") bytes"
  done
done
