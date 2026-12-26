#!/bin/zsh
# Runs the same three benchmarks for each language, natively on this machine:
#   1. one million lightweight processes (alive at once), time + peak memory
#   2. 20,000 groups of 100 processes, a channel per group: time + peak memory
#   3. a JSON HTTP server under wrk (100 and 2000 connections): req/s,
#      latency, memory, and CPU time per request (all threads)
#
# C runs in part 3 only: it has no lightweight processes for the others.
#
#   ./run.sh                      all languages
#   ./run.sh binx go rust         only these
#   ROUNDS=5 ONLY=server ./run.sh one part only (million|groups|server), more rounds
#
# Languages take turns within each round, so background load on the machine
# affects all of them alike; compare the medians.
#
# Needs wrk, go, cargo, erl/erlc and elixir on PATH (see README.md).
set -u
cd "${0:A:h}"
HERE=$PWD
BINX=$HERE/../../target/release/binx
langs=($@); (( $#langs )) || langs=(binx c go rust erlang elixir)
ROUNDS=${ROUNDS:-3}
ONLY=${ONLY:-}
mkdir -p bin

build() {
  case $1 in
    binx)   $BINX build million.bx -o bin/million_bx && $BINX build groups.bx -o bin/groups_bx && $BINX build server.bx -o bin/server_bx && $BINX build server_text.bx -o bin/server_text_bx && $BINX build server_raw.bx -o bin/server_raw_bx ;;
    c)      cc -O2 server.c -o bin/server_c ;;
    go)     go build -o bin/million_go million.go && go build -o bin/groups_go groups.go && go build -o bin/server_nethttp_go server_nethttp.go && go build -o bin/server_raw_go server_raw.go ;;
    rust)   (cd rust && cargo build --release -q) && cp rust/target/release/million bin/million_rust && cp rust/target/release/groups bin/groups_rust && cp rust/target/release/server bin/server_rust ;;
    erlang) erlc -o bin million.erl groups.erl server.erl ;;
    elixir) : ;;
  esac
}

million_cmd() {
  case $1 in
    binx)   echo "bin/million_bx" ;;
    go)     echo "bin/million_go" ;;
    rust)   echo "bin/million_rust" ;;
    erlang) echo "erl +P 2000000 -noshell -pa bin -s million main" ;;
    elixir) echo "elixir --erl +P\ 2000000 million.exs" ;;
  esac
}

groups_cmd() {
  case $1 in
    binx)   echo "bin/groups_bx" ;;
    go)     echo "bin/groups_go" ;;
    rust)   echo "bin/groups_rust" ;;
    erlang) echo "erl +P 4000000 -noshell -pa bin -s groups main" ;;
    elixir) echo "elixir --erl +P\ 4000000 groups.exs" ;;
  esac
}

# name port command...
servers() {
  case $1 in
    binx)   echo "binx 8090 bin/server_bx"; echo "binx-text 8092 bin/server_text_bx"; echo "binx-raw 8093 bin/server_raw_bx" ;;
    c)      echo "c 8086 bin/server_c" ;;
    go)     echo "go-nethttp 8081 bin/server_nethttp_go"; echo "go-raw 8085 bin/server_raw_go" ;;
    rust)   echo "rust 8082 bin/server_rust" ;;
    erlang) echo "erlang 8083 erl +P 2000000 -noshell -pa bin -s server start" ;;
    elixir) echo "elixir 8084 elixir --erl +P\ 2000000 server.exs" ;;
  esac
}

rss_mb() { ps -o rss= -p $1 | awk '{printf "%d", $1/1024}'; }
# CPU seconds a process has used so far, all threads ("M:SS.ss" from ps).
cpu_s() { ps -o time= -p $1 | awk -F: '{ if (NF == 3) print $1*3600 + $2*60 + $3; else print $1*60 + $2 }'; }

for l in $langs; do build $l || { echo "build failed: $l"; exit 1; }; done

if [[ -z $ONLY || $ONLY == million ]]; then
echo "== 1,000,000 processes"
for i in $(seq 1 $ROUNDS); do
  for l in $langs; do
    [[ $l == c ]] && continue
    out=$( { /usr/bin/time -l zsh -c "$(million_cmd $l)" ; } 2>&1 )
    res=$(echo $out | grep -o 'spawned.*sum = [0-9]*')
    real=$(echo $out | awk '/ real /{print $1}')
    peak=$(echo $out | awk '/maximum resident set size/{printf "%d", $1/1048576}')
    printf "%-8s round %d: total %5ss  peak %5s MB  | %s\n" $l $i $real $peak "$res"
  done
done
echo
fi

if [[ -z $ONLY || $ONLY == groups ]]; then
echo "== 20,000 groups of 100 processes"
for i in $(seq 1 $ROUNDS); do
  for l in $langs; do
    [[ $l == c ]] && continue
    out=$( { /usr/bin/time -l zsh -c "$(groups_cmd $l)" ; } 2>&1 )
    res=$(echo $out | grep -o '^[0-9]* in [0-9]* ms')
    peak=$(echo $out | awk '/maximum resident set size/{printf "%d", $1/1048576}')
    printf "%-8s round %d: sum %s  peak %5s MB\n" $l $i "$res" $peak
  done
done
echo
fi

[[ -n $ONLY && $ONLY != server ]] && exit 0
echo "== JSON server under wrk (8 s each)"
for i in $(seq 1 $ROUNDS); do
  for l in $langs; do
    servers $l | while read -r name port cmd; do
      zsh -c "exec $cmd" > /dev/null 2>&1 &
      pid=$!
      # Wait (up to 15 s) until the server answers with the right JSON.
      ok=0
      for t in $(seq 1 150); do
        curl -s -m 1 http://127.0.0.1:$port/ 2>/dev/null | grep -q '"Hello from BinX!"' && { ok=1; break; }
        sleep 0.1
      done
      if (( ! ok )); then
        printf "round %d %-11s FAILED: server did not answer correctly\n" $i $name
        kill $pid 2>/dev/null; wait $pid 2>/dev/null; continue
      fi
      for c in 100 2000; do
        cpu0=$(cpu_s $pid)
        r=$(wrk -t4 -c$c -d8s http://127.0.0.1:$port/ 2>&1)
        cpu1=$(cpu_s $pid)
        reqs=$(echo $r | awk '/requests in/{print $1}')
        rps=$(echo $r | awk '/Requests\/sec/{printf "%d", $2}')
        lat=$(echo $r | awk '/^ +Latency/{print $2}')
        err=$(echo $r | grep -o 'Socket errors.*' || echo "no errors")
        alive=$(kill -0 $pid 2>/dev/null && echo "" || echo "  SERVER DIED")
        cpu=$(awk -v a=$cpu0 -v b=$cpu1 -v n=$reqs 'BEGIN{ if (n > 0) printf "%.1f", (b - a) / n * 1e6; else print "-" }')
        printf "round %d %-11s c=%-5s %7s req/s  avg latency %-9s RSS %4s MB  CPU %5s us/req  %s%s\n" $i $name $c "$rps" "$lat" "$(rss_mb $pid)" "$cpu" "$err" "$alive"
      done
      kill $pid 2>/dev/null; wait $pid 2>/dev/null
      sleep 1
    done
  done
done
