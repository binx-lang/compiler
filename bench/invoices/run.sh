#!/bin/zsh
# Exact invoice totals: BinX's Decimal, and the decimal library most used in Rust
# and in Go. ROUNDS=7 ./run.sh for more rounds (5 by default).
# The same job in whole cents, in C, Rust and Go too: ../compute.sh invoices/money
set -u
cd "${0:A:h}"
BINX=${BINX:-$PWD/../../target/release/binx}
OUT=${TMPDIR:-/tmp}/binx-invoices; mkdir -p $OUT
$BINX build money.bx -o $OUT/binx || exit 1
$BINX build --unchecked money.bx -o $OUT/binx-unchecked || exit 1
(cd rust && CARGO_TARGET_DIR=$OUT/rust-target cargo build --release -q) || exit 1
cp $(find $OUT/rust-target/release -maxdepth 1 -type f -perm +111 | head -1) $OUT/rust || exit 1
(cd go && go build -o $OUT/go .) || exit 1
langs=(binx binx-unchecked rust go)
[[ $(for l in $langs; do $OUT/$l; done | sort -u | wc -l) -eq 1 ]] || { echo "the totals differ"; exit 1; }
typeset -A best
for l in $langs; do best[$l]=999; done
for i in $(seq 1 ${ROUNDS:-5}); do
  for l in $langs; do
    t=$( { /usr/bin/time -p $OUT/$l >/dev/null } 2>&1 | awk '/^real/ {print $2}')
    (( t < best[$l] )) && best[$l]=$t
  done
done
for l in $langs; do printf "%-15s %.2fs\n" $l $best[$l]; done
