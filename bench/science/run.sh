#!/bin/sh
# Builds the k-mer benchmark in every language and times each, natively.
# Usage: bench/science/run.sh [rounds]   (from the compiler directory or anywhere)
set -e
cd "$(dirname "$0")"
ROUNDS=${1:-5}
OUT=$(mktemp -d)
BINX=${BINX:-../../target/release/binx}
$BINX build kmers.bx -o "$OUT/binx"
$BINX build --unchecked kmers.bx -o "$OUT/binx-unchecked"
cc -O2 kmers.c -o "$OUT/c"
rustc -O kmers.rs -o "$OUT/rust"
go build -o "$OUT/go" kmers.go
for p in binx binx-unchecked c rust go; do
  echo "$p: $("$OUT/$p")"
done
for r in $(seq 1 "$ROUNDS"); do
  for p in binx binx-unchecked c rust go; do
    /usr/bin/time -l "$OUT/$p" 2>&1 >/dev/null | awk -v p="$p" '/real/{t=$1} /maximum resident/{m=$1} END{printf "%-15s %5ss %6.1f MB\n", p, t, m/1e6}'
  done
  echo
done
echo "Python (plain, slow: one round):"
/usr/bin/time python3 kmers.py
rm -rf "$OUT"
