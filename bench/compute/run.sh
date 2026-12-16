#!/bin/zsh
# Plain-computation benchmarks: the same programs in BinX, C, Rust and Go,
# built natively and timed in turns. Prints the best of ROUNDS runs.
#
#   ./run.sh                 all programs
#   ROUNDS=7 ./run.sh fib    one program, more rounds
set -u
cd "${0:A:h}"
BINX=$PWD/../../target/release/binx
OUT=${TMPDIR:-/tmp}/binx-compute
ROUNDS=${ROUNDS:-5}
progs=($@); (( $#progs )) || progs=(fib primes sieve sieve_tuned matmul maps nbody money)
mkdir -p $OUT
langs=(binx-own binx binx-nopreempt binx-unchecked binx-fast binx-bare asm c rust rust+checks go)
for p in $progs; do
  # binx-own: BinX's own back end only; binx: with LLVM for compute-only
  # functions (the default); binx-fast: --unchecked --no-preempt;
  # binx-bare: --bare-metal. asm: written by hand (fib, primes, sieve, matmul).
  BINX_LLVM=0 $BINX build $p.bx -o $OUT/${p}_binx-own || exit 1
  $BINX build $p.bx -o $OUT/${p}_binx || exit 1
  $BINX build --no-preempt $p.bx -o $OUT/${p}_binx-nopreempt || exit 1
  $BINX build --unchecked $p.bx -o $OUT/${p}_binx-unchecked || exit 1
  $BINX build --unchecked --no-preempt $p.bx -o $OUT/${p}_binx-fast || exit 1
  $BINX build --bare-metal $p.bx -o $OUT/${p}_binx-bare || exit 1
  # A program may have no version in some language (money_cents.bx is BinX-only).
  rm -f $OUT/${p}_asm $OUT/${p}_c $OUT/${p}_rust $OUT/${p}_rust+checks $OUT/${p}_go
  [[ -f $p.s ]] && { cc $p.s -o $OUT/${p}_asm || exit 1; }
  [[ -f $p.c ]] && { cc -O2 $p.c -o $OUT/${p}_c || exit 1; }
  [[ -f $p.rs ]] && { rustc -O $p.rs -o $OUT/${p}_rust 2>/dev/null || exit 1; }
  [[ -f $p.rs ]] && { rustc -O -C overflow-checks=on $p.rs -o $OUT/${p}_rust+checks 2>/dev/null || exit 1; }
  [[ -f $p.go ]] && { go build -o $OUT/${p}_go $p.go || exit 1; }
done
secs() { /usr/bin/time -p "$@" 2>&1 >/dev/null | awk '/^real/ {print $2}'; }
for p in $progs; do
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
