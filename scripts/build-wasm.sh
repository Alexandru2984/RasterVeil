#!/usr/bin/env bash
# Builds the engine for WebAssembly and generates JavaScript bindings.
#
#   scripts/build-wasm.sh [release|dev]
#
# Output: packages/wasm-bridge/pkg/ (git-ignored).
set -euo pipefail

mode="${1:-release}"
root="$(cd "$(dirname "$0")/.." && pwd)"
out="$root/packages/wasm-bridge/pkg"
profile="wasm-release"
[[ "$mode" == "dev" ]] && profile="dev"

expected="$(grep -E '^wasm-bindgen = "=' "$root/crates/engine-wasm/Cargo.toml" | sed -E 's/.*"=([0-9.]+)".*/\1/')"
actual="$(wasm-bindgen --version | awk '{print $2}')"
if [[ "$expected" != "$actual" ]]; then
  echo "wasm-bindgen CLI $actual does not match crate version $expected" >&2
  echo "install with: cargo install wasm-bindgen-cli --version $expected --locked" >&2
  exit 1
fi

cd "$root"
cargo build -p engine-wasm --target wasm32-unknown-unknown --profile "$profile"
dir="$profile"
[[ "$profile" == "dev" ]] && dir="debug"
wasm="$root/target/wasm32-unknown-unknown/$dir/engine_wasm.wasm"

rm -rf "$out"
mkdir -p "$out"
wasm-bindgen "$wasm" --out-dir "$out" --target web --typescript --omit-default-module-path

if [[ "$mode" == "release" ]] && command -v wasm-opt >/dev/null; then
  wasm-opt -O3 \
    --enable-simd --enable-bulk-memory --enable-nontrapping-float-to-int --enable-sign-ext \
    --enable-mutable-globals --enable-reference-types --enable-multivalue \
    "$out/engine_wasm_bg.wasm" -o "$out/engine_wasm_bg.opt.wasm"
  mv "$out/engine_wasm_bg.opt.wasm" "$out/engine_wasm_bg.wasm"
fi
ls -l "$out"
