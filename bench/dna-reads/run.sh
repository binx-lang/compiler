#!/bin/zsh
# Makes the file (318 MB, once), builds each program, checks that they print the
# same, and times them in turns. ROUNDS=7 ./run.sh for more rounds (5 by default).
set -u
cd "${0:A:h}"
BINX=${BINX:-$PWD/../../target/release/binx}
OUT=${TMPDIR:-/tmp}/binx-dna-reads; mkdir -p $OUT
[[ -f $OUT/reads.fastq ]] || python3 make_fastq.py $OUT/reads.fastq ${READS:-1000000} || exit 1
$BINX build fastq_stats.bx -o $OUT/binx || exit 1
$BINX build --unchecked fastq_stats.bx -o $OUT/binx-unchecked || exit 1
cc -O2 fastq_stats.c -o $OUT/c || exit 1
(cd rust && CARGO_TARGET_DIR=$OUT/rust-target cargo build --release -q) || exit 1
cp $OUT/rust-target/release/fastq_std $OUT/rust-std; cp $OUT/rust-target/release/fastq_noodles $OUT/rust-noodles
langs=(c binx-unchecked binx rust-noodles rust-std)
[[ $(for l in $langs; do $OUT/$l $OUT/reads.fastq | tr '\n' ' '; echo; done | sort -u | wc -l) -eq 1 ]] || { echo "the results differ"; exit 1; }
typeset -A best
for l in $langs; do best[$l]=999; done
for i in $(seq 1 ${ROUNDS:-5}); do
  for l in $langs; do
    t=$( { /usr/bin/time -p $OUT/$l $OUT/reads.fastq >/dev/null } 2>&1 | awk '/^real/ {print $2}')
    (( t < best[$l] )) && best[$l]=$t
  done
done
for l in $langs; do printf "%-15s %.2fs\n" $l $best[$l]; done
echo "(the file stays in $OUT for the next run)"
