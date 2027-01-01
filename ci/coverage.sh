#!/bin/sh
# Measures which lines of the compiler (src/) the whole test suite runs.
#   ci/coverage.sh [out.lcov]     default: target/coverage/<os>.lcov
# On macOS it also measures the C runtime, in every program the tests build
# and run: runtime-<os>.lcov next to it, for `ci/coverage-check.py --runtime`.
# Builds an instrumented copy in target/coverage (your normal build is left
# alone), runs `cargo test --release`, and writes an lcov file that
# ci/coverage-check.py reads. Needs llvm-profdata and llvm-cov: from
# `rustup component add llvm-tools-preview`, or Homebrew's llvm on macOS.
set -eu
cd "$(dirname "$0")/.."
dir=target/coverage
out=${1:-$dir/$(uname -s | tr A-Z a-z).lcov}
tools=$(rustc --print sysroot)/lib/rustlib/$(rustc -vV | sed -n 's/^host: //p')/bin
if [ ! -x "$tools/llvm-cov" ]; then
  tools=$(brew --prefix llvm 2>/dev/null)/bin
fi
[ -x "$tools/llvm-cov" ] || { echo "llvm-cov not found: run 'rustup component add llvm-tools-preview'" >&2; exit 1; }
rm -rf "$dir/prof" "$dir/rtprof" && mkdir -p "$dir/prof" "$dir/rtprof"
export CARGO_TARGET_DIR=$dir/build
export RUSTFLAGS="-C instrument-coverage"
# %8m: every run merges into one of 8 files per program (with file locks),
# instead of a file per process id, which a later process with the same
# (reused) id would overwrite, losing a test's coverage at random.
export LLVM_PROFILE_FILE="$PWD/$dir/prof/%8m.profraw"
# The runtime: compiled by the system's clang, so its counters go to their
# own files, read with that clang's tools (they may not read Rust's LLVM's).
runtime=no
if [ "$(uname -s)" = Darwin ] && xcrun --find llvm-cov >/dev/null 2>&1; then
  runtime=yes
  export BINX_RUNTIME_COVERAGE=1
  # %u: a file per run (runtime/sched.c). Programs differ, so their
  # counters can't be merged into shared files as the compiler's are.
  export BINX_RUNTIME_PROFILE="$PWD/$dir/rtprof/%u.profraw"
fi
cargo test --release --quiet --no-fail-fast
"$tools/llvm-profdata" merge -sparse "$dir"/prof/*.profraw -o "$dir/all.profdata"
# Every binary the tests ran: the compiler itself, and the one holding its
# unit tests (`#[cfg(test)]` modules), which cargo builds separately.
objects=$(cargo test --release --no-run --message-format=json 2>/dev/null |
  sed -n 's/.*"executable":"\([^"]*\)".*/\1/p' | sed 's/^/-object=/')
"$tools/llvm-cov" export "$CARGO_TARGET_DIR/release/binx" $objects \
  -instr-profile="$dir/all.profdata" -format=lcov \
  -ignore-filename-regex='/\.cargo/|/rustc/|/tests/|/wasm/' > "$out"
echo "coverage written to $out"

if [ "$runtime" = yes ]; then
  # One program built with the counted runtime gives the runtime's objects,
  # whose coverage maps say which line each counter is.
  home=$PWD/$dir/home
  rm -rf "$home" && mkdir -p "$home"
  printf 'fn main() {\n}\n' > "$dir/empty.bx"
  BINX_HOME=$home "$CARGO_TARGET_DIR/release/binx" build "$dir/empty.bx" -o "$dir/empty" >/dev/null
  # The C files' objects (the assembly one has no coverage map).
  first=
  rtobjects=
  for o in "$home"/cache/runtime-*/*.o; do
    case $(basename "$o") in switch*) continue ;; esac
    if [ -z "$first" ]; then first=$o; else rtobjects="$rtobjects -object=$o"; fi
  done
  # A program that a test stops while it writes its counters leaves half a
  # file: that one is left out (with a warning), the others still count.
  xcrun llvm-profdata merge -sparse -failure-mode=all "$dir"/rtprof/*.profraw -o "$dir/runtime.profdata"
  rtout=$(dirname "$out")/runtime-$(basename "$out")
  # shellcheck disable=SC2086
  xcrun llvm-cov export "$first" $rtobjects -instr-profile="$dir/runtime.profdata" -format=lcov > "$rtout"
  echo "runtime coverage written to $rtout"
fi
