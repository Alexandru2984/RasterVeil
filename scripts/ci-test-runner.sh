#!/usr/bin/env bash
# Cargo test runner for CI (CARGO_TARGET_<triple>_RUNNER): runs a test
# binary unchanged and keeps its exit status. If the binary dies from a
# signal, which libtest cannot report (the GPU tests run on Mesa's software
# Vulkan driver, whose crashes happen in native code), it is run again
# under gdb to print native backtraces of every thread.
"$@"
status=$?
if (( status > 128 )) && command -v gdb >/dev/null; then
  echo "::group::$1 was killed by signal $((status - 128)); re-running under gdb" >&2
  gdb -q -batch -ex 'set pagination off' -ex run -ex 'thread apply all bt 25' --args "$@" >&2 || true
  echo "::endgroup::" >&2
fi
exit "$status"
