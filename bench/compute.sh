#!/bin/zsh
# The benchmarks that only calculate: the same programs in BinX, C, Rust and Go,
# built natively and timed in turns. Prints the best of ROUNDS runs. Each has a
# run.sh in its folder, which calls this one.
#
#   ./compute.sh                                all of them
#   ROUNDS=7 ./compute.sh fibonacci/fib         one program, more rounds
set -u
cd "${0:A:h}"
BINX=${BINX:-$PWD/../target/release/binx}
OUT=${TMPDIR:-/tmp}/binx-compute
ROUNDS=${ROUNDS:-5}
progs=($@); (( $#progs )) || progs=(fibonacci/fib primes/primes sieve/sieve sieve/sieve_tuned matrices/matmul maps/maps planets/nbody invoices/money)
mkdir -p $OUT
langs=(binx-own binx binx-nopreempt binx-unchecked binx-fast binx-like-c asm c rust rust+checks go)
for at in $progs; do
  p=${at:t}
  # binx-own: BinX's own back end only; binx: with LLVM for compute-only
  # functions (the default); binx-fast: --unchecked --no-preempt;
  # binx-like-c: --like-c. asm: written by hand (fib, primes, sieve, matmul).
  BINX_LLVM=0 $BINX build $at.bx -o $OUT/${p}_binx-own || exit 1
  $BINX build $at.bx -o $OUT/${p}_binx || exit 1
  $BINX build --no-preempt $at.bx -o $OUT/${p}_binx-nopreempt || exit 1
  $BINX build --unchecked $at.bx -o $OUT/${p}_binx-unchecked || exit 1
  $BINX build --unchecked --no-preempt $at.bx -o $OUT/${p}_binx-fast || exit 1
  $BINX build --like-c $at.bx -o $OUT/${p}_binx-like-c || exit 1
  # A program may have no version in some language (invoices/money_cents.bx is BinX-only).
  rm -f $OUT/${p}_asm $OUT/${p}_c $OUT/${p}_rust $OUT/${p}_rust+checks $OUT/${p}_go
  [[ -f $at.s ]] && { cc $at.s -o $OUT/${p}_asm || exit 1; }
  [[ -f $at.c ]] && { cc -O2 $at.c -o $OUT/${p}_c || exit 1; }
  [[ -f $at.rs ]] && { rustc -O $at.rs -o $OUT/${p}_rust 2>/dev/null || exit 1; }
  [[ -f $at.rs ]] && { rustc -O -C overflow-checks=on $at.rs -o $OUT/${p}_rust+checks 2>/dev/null || exit 1; }
  [[ -f $at.go ]] && { go build -o $OUT/${p}_go $at.go || exit 1; }
done
secs() { /usr/bin/time -p "$@" 2>&1 >/dev/null | awk '/^real/ {print $2}'; }
for at in $progs; do
  p=${at:t}
  have=(); for l in $langs; do [[ -x $OUT/${p}_$l ]] && have+=($l); done
  # Every build must print the same answer.
  answers=$(for l in $have; do $OUT/${p}_$l | tr '\n' ' '; echo; done | sort -u | wc -l)
  [[ $answers -eq 1 ]] || { echo "$p: builds disagree"; exit 1; }
  typeset -A best
  for l in $have; do best[$l]=999; done
  for i in $(seq 1 $ROUNDS); do
    for l in $have; do
      t=$(secs $OUT/${p}_$l)
      (( t < best[$l] )) && best[$l]=$t
    done
  done
  printf "%-8s" $p
  for l in $have; do printf "  %s %.2fs" $l $best[$l]; done
  echo
done
