#!/bin/zsh
# A million processes alive at once, in each language, natively on this machine: time and peak memory.
#
#   ./run.sh                  all languages
#   ./run.sh binx go rust     only these
#   ROUNDS=7 ./run.sh         more rounds (3 by default)
#
# Languages take turns within each round, so background load on the machine
# affects all of them alike; compare the medians. A program that isn't
# installed (go, cargo, erlc, elixir) is left out.
set -u
cd "${0:A:h}"
BINX=${BINX:-$PWD/../../target/release/binx}
langs=($@); (( $#langs )) || langs=(binx go rust erlang elixir)
mkdir -p bin

build() {
  case $1 in
    binx)   $BINX build million.bx -o bin/binx ;;
    go)     go build -o bin/go million.go ;;
    rust)   (cd rust && cargo build --release -q) && cp rust/target/release/million bin/rust ;;
    erlang) erlc -o bin million.erl ;;
    elixir) : ;;
  esac
}
command_of() {
  case $1 in
    erlang) echo "erl +P 2000000 -noshell -pa bin -s million main" ;;
    elixir) echo "elixir --erl +P\\ 2000000 million.exs" ;;
    *)      echo "bin/$1" ;;
  esac
}
typeset -A needs=(go go rust cargo erlang erlc elixir elixir)
have=()
for l in $langs; do
  if [[ $l != binx ]] && ! command -v $needs[$l] >/dev/null; then echo "$l: not installed, left out"; continue; fi
  build $l || { echo "build failed: $l"; exit 1; }
  have+=($l)
done
for i in $(seq 1 ${ROUNDS:-3}); do
  for l in $have; do
    out=$( { /usr/bin/time -l zsh -c "$(command_of $l)" ; } 2>&1 )
    res=$(echo $out | grep -o 'spawned.*sum = [0-9]*')
    real=$(echo $out | awk '/ real /{print $1}')
    peak=$(echo $out | awk '/maximum resident set size/{printf "%d", $1/1048576}')
    printf "%-8s round %d: total %5ss  peak %5s MB  | %s\n" $l $i $real $peak "$res"
  done
done
