#!/usr/bin/env bash
# Builds the engine for WebAssembly and generates JavaScript bindings.
#
#   scripts/build-wasm.sh [release|dev]
#
# Two builds of the same engine:
#   packages/wasm-bridge/pkg/     single-threaded (stable toolchain); runs
#                                 everywhere and is the fallback.
#   packages/wasm-bridge/pkg-mt/  multithreaded: shared memory and a pool of
#                                 Web Workers (wasm-bindgen-rayon). It needs
#                                 std rebuilt with atomics, which only a
#                                 nightly toolchain can do; the toolchain is
#                                 pinned in scripts/wasm-threads-toolchain.
# Both are git-ignored. See docs/architecture/wasm-threads.md.
set -euo pipefail

mode="${1:-release}"
root="$(cd "$(dirname "$0")/.." && pwd)"
profile="wasm-release"
[[ "$mode" == "dev" ]] && profile="dev"
dir="$profile"
[[ "$profile" == "dev" ]] && dir="debug"

expected="$(grep -E '^wasm-bindgen = "=' "$root/crates/engine-wasm/Cargo.toml" | sed -E 's/.*"=([0-9.]+)".*/\1/')"
actual="$(wasm-bindgen --version | awk '{print $2}')"
if [[ "$expected" != "$actual" ]]; then
  echo "wasm-bindgen CLI $actual does not match crate version $expected" >&2
  echo "install with: cargo install wasm-bindgen-cli --version $expected --locked" >&2
  exit 1
fi

toolchain="$(tr -d '[:space:]' < "$root/scripts/wasm-threads-toolchain")"
if ! rustup run "$toolchain" rustc --print sysroot >/dev/null 2>&1 \
  || [[ ! -d "$(rustup run "$toolchain" rustc --print sysroot)/lib/rustlib/src/rust/library" ]]; then
  echo "the multithreaded build needs the pinned toolchain $toolchain with rust-src:" >&2
  echo "  rustup toolchain install $toolchain --profile minimal --component rust-src --target wasm32-unknown-unknown" >&2
  exit 1
fi

# bindgen <wasm> <out dir> [wasm-opt flags…]
bindgen() {
  local wasm="$1" out="$2"
  shift 2
  rm -rf "$out"
  mkdir -p "$out"
  wasm-bindgen "$wasm" --out-dir "$out" --target web --typescript --omit-default-module-path
  if [[ "$mode" == "release" ]] && command -v wasm-opt >/dev/null; then
    wasm-opt -O3 \
      --enable-simd --enable-bulk-memory --enable-nontrapping-float-to-int --enable-sign-ext \
      --enable-mutable-globals --enable-reference-types --enable-multivalue "$@" \
      "$out/engine_wasm_bg.wasm" -o "$out/engine_wasm_bg.opt.wasm"
    mv "$out/engine_wasm_bg.opt.wasm" "$out/engine_wasm_bg.wasm"
  fi
}

cd "$root"

# Single-threaded (target features from .cargo/config.toml).
cargo build -p engine-wasm --target wasm32-unknown-unknown --profile "$profile"
bindgen "$root/target/wasm32-unknown-unknown/$dir/engine_wasm.wasm" "$root/packages/wasm-bridge/pkg"

# Multithreaded. RUSTFLAGS replaces the config's target flags, so the SIMD
# set is repeated. The linker flags make the memory shared and imported (one
# memory for every thread, up to the 4 GiB a wasm32 memory can address) and
# export the TLS symbols wasm-bindgen's thread support initializes.
mt_target="$root/target/wasm-mt"
RUSTFLAGS="-C target-feature=+atomics,+bulk-memory,+mutable-globals,+simd128,+nontrapping-fptoint,+sign-ext \
-C link-arg=--shared-memory -C link-arg=--import-memory -C link-arg=--max-memory=4294967296 \
-C link-arg=--export=__wasm_init_tls -C link-arg=--export=__tls_size \
-C link-arg=--export=__tls_align -C link-arg=--export=__tls_base" \
  cargo "+$toolchain" build -p engine-wasm --target wasm32-unknown-unknown --profile "$profile" \
  --features threads -Z build-std=panic_abort,std --target-dir "$mt_target"
mt_out="$root/packages/wasm-bridge/pkg-mt"
bindgen "$mt_target/wasm32-unknown-unknown/$dir/engine_wasm.wasm" "$mt_out" --enable-threads
# wasm-bindgen-rayon's worker script imports the bindings by directory.
cat > "$mt_out/package.json" <<'EOF'
{ "name": "engine-wasm-mt", "private": true, "type": "module", "main": "engine_wasm.js" }
EOF
if ! grep -q 'shared:true' "$mt_out/engine_wasm.js"; then
  echo "the multithreaded build has no shared memory" >&2
  exit 1
fi

ls -l "$root/packages/wasm-bridge/pkg" "$mt_out"
