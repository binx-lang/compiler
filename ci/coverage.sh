#!/bin/sh
# Measures which lines of the compiler (src/) the whole test suite runs.
#   ci/coverage.sh [out.lcov]     default: target/coverage/<os>.lcov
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
rm -rf "$dir/prof" && mkdir -p "$dir/prof"
export CARGO_TARGET_DIR=$dir/build
export RUSTFLAGS="-C instrument-coverage"
# %8m: every run merges into one of 8 files per program (with file locks),
# instead of a file per process id, which a later process with the same
# (reused) id would overwrite, losing a test's coverage at random.
export LLVM_PROFILE_FILE="$PWD/$dir/prof/%8m.profraw"
cargo test --release --quiet
"$tools/llvm-profdata" merge -sparse "$dir"/prof/*.profraw -o "$dir/all.profdata"
# Every binary the tests ran: the compiler itself, and the one holding its
# unit tests (`#[cfg(test)]` modules), which cargo builds separately.
objects=$(cargo test --release --no-run --message-format=json 2>/dev/null |
  sed -n 's/.*"executable":"\([^"]*\)".*/\1/p' | sed 's/^/-object=/')
"$tools/llvm-cov" export "$CARGO_TARGET_DIR/release/binx" $objects \
  -instr-profile="$dir/all.profdata" -format=lcov \
  -ignore-filename-regex='/\.cargo/|/rustc/|/tests/|/wasm/' > "$out"
echo "coverage written to $out"
