#!/bin/sh
# Measures which lines of the standard library (std/*.bx) the whole test suite runs.
#   ci/std-coverage.sh [out.lcov]     default: target/std-coverage/<os>.lcov
# With BINX_STD_COVERAGE, each program that the tests build counts them, in a
# file that all of its runs share (src/main.rs, std_coverage). One more program
# imports every module, and says which lines there are.
# Tests about speed or about what LLVM makes of a program may fail here: such a
# program is a different one. ci/coverage.sh is where every test has to pass.
set -eu
cd "$(dirname "$0")/.."
dir=$PWD/target/std-coverage
out=${1:-$dir/$(uname -s | tr A-Z a-z).lcov}
rm -rf "$dir/counts" && mkdir -p "$dir/counts"
cargo build --release --quiet
binx=${CARGO_TARGET_DIR:-target}/release/binx
{
  for f in std/*.bx; do echo "import $(basename "$f" .bx)"; done
  printf '\nfn main() {\n}\n'
} > "$dir/everything.bx"
BINX_STD_COVERAGE=$dir/counts BINX_STD_COVERAGE_ALL=1 "$binx" build "$dir/everything.bx" -o "$dir/everything"
BINX_STD_COVERAGE=$dir/counts cargo test --release --quiet --no-fail-fast || echo "some tests failed (see above)"
python3 ci/std-coverage.py "$dir/counts" "$out"
