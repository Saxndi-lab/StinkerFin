#!/usr/bin/env bash
# Stops if a 64-bit program can't start on Windows because of a fault in GNU ld before 2.44.
# From Rust 1.101 on, code reaches thread-local data through 32-bit offsets, and that linker lists
# them as addresses. Windows then "corrects" them when it loads the program at another place,
# which it always does and Wine doesn't: https://github.com/rust-lang/rust/issues/168322
set -euo pipefail
if x86_64-w64-mingw32-objdump -p "$1" | grep HIGHLOW >/dev/null; then
  echo "$1 would crash on start: it has 32-bit relocations (see packaging/check.sh)" >&2
  exit 1
fi
