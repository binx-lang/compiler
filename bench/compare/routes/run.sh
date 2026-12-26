#!/bin/zsh
# The same API in BinX, Go (net/http) and Rust (axum), under wrk: reading a
# route, an address and a cookie, then filling a type from a form.
# They take turns, so background load touches all alike. ROUNDS=5 for more.
set -u
cd "${0:A:h}"
BINX=${BINX:-$PWD/../../../target/release/binx}
OUT=$PWD/../bin; mkdir -p $OUT
$BINX build --release routes.bx -o $OUT/routes_bx 2>/dev/null || $BINX build routes.bx -o $OUT/routes_bx || exit 1
go build -o $OUT/routes_go routes.go || exit 1
(cd rust && CARGO_TARGET_DIR=${RUST_OUT:-$PWD/target} cargo build --release -q && cp ${RUST_OUT:-$PWD/target}/release/routes $OUT/routes_rust) || exit 1

names=(bx go rust)
for n in $names; do $OUT/routes_$n >/dev/null 2>&1 & pids+=($!); done
trap 'kill $pids 2>/dev/null' EXIT
sleep 1
at=(21991 21992 21993)
for i in 1 2 3; do
  echo "$names[$i]: $(curl -s -b theme=dark "localhost:$at[$i]/orders/42?page=2&city=Laval") | $(curl -s -d 'city=Laval&pallets=2&fragile=on&email=a%40b.ca' localhost:$at[$i]/orders)"
done
for r in $(seq 1 ${ROUNDS:-3}); do
  for i in 1 2 3; do
    u="http://localhost:$at[$i]"
    a=$(wrk -t4 -c100 -d${SECS:-3}s -H 'Cookie: seen=1; theme=dark' "$u/orders/42?page=2&city=Laval" | awk '/Requests\/sec/{print $2} /Non-2xx/{print "ERRORS", $0}')
    b=$(wrk -t4 -c100 -d${SECS:-3}s -s form.lua "$u/orders" | awk '/Requests\/sec/{print $2} /Non-2xx/{print "ERRORS", $0}')
    printf "%-5s round %d: read %10s/s   form %10s/s   %4d MB\n" $names[$i] $r "$a" "$b" $(( $(ps -o rss= -p $pids[$i]) / 1024 ))
  done
done
