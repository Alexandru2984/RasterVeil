#!/usr/bin/env bash
# Cargo test runner for CI (CARGO_TARGET_<triple>_RUNNER): runs a test
# binary unchanged and keeps its exit status. If the binary dies from a
# signal, which libtest cannot report (the GPU tests run on Mesa's software
# Vulkan driver, whose crashes happen in native code), gdb prints native
# backtraces of every thread: from the crash's core dump when CI collects
# them in $RV_CORE_DIR (kernel.core_pattern = $RV_CORE_DIR/core.%p),
# otherwise from a second run under gdb.
ulimit -c unlimited 2>/dev/null || true
"$@" &
pid=$!
wait "$pid"
status=$?
if (( status > 128 )) && command -v gdb >/dev/null; then
  core="${RV_CORE_DIR:-/nonexistent}/core.$pid"
  if [[ -f "$core" ]]; then
    echo "::group::$1 was killed by signal $((status - 128)); backtraces from its core dump" >&2
    gdb -q -batch -ex 'set pagination off' -ex 'thread apply all bt 25' "$1" "$core" >&2 || true
    rm -f "$core"
  else
    echo "::group::$1 was killed by signal $((status - 128)); no core dump, re-running under gdb" >&2
    gdb -q -batch -ex 'set pagination off' -ex run -ex 'thread apply all bt 25' --args "$@" >&2 || true
  fi
  echo "::endgroup::" >&2
fi
exit "$status"
