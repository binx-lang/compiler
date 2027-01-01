#!/bin/zsh
# The JSON server benchmark on Linux, from a Mac (or Linux) with Docker:
# each server in its own container (64-bit ARM), loaded by wrk from another
# container on the same Docker network. Same servers and load as run.sh;
# memory is the server's resident memory, CPU comes from its container.
#
#   bench/json-server/run-linux.sh            3 rounds
#   ROUNDS=5 bench/json-server/run-linux.sh
#
# Official images give the same language versions as the Mac's (Go 1.25,
# Erlang/OTP 29, Elixir 1.20). Linux's networking is much faster than
# macOS's here, so numbers are 3 to 4 times higher than run.sh's.
set -u
cd "${0:A:h}/../.."
SRC=$PWD
P=(--platform linux/arm64)
OUT=binx-bench-out
NET=binx-bench-net

docker build $P -q -t binx-linux-dev ci/linux >/dev/null
docker volume create $OUT >/dev/null
echo "building the servers..."
docker run --rm $P -v $SRC:/src:ro -v $OUT:/out -v binx-linux-target:/target -e CARGO_TARGET_DIR=/target -w /src binx-linux-dev \
  sh -c "cargo build --release -q && /target/release/binx build bench/json-server/server.bx -o /out/server_bx && gcc -O2 bench/json-server/server.c -o /out/server_c -lpthread" || exit 1
docker run --rm $P -v $SRC:/src:ro -v $OUT:/out -v binx-rs-target:/rt -e CARGO_TARGET_DIR=/rt -w /src/bench/json-server/rust binx-linux-dev \
  sh -c "cargo build --release -q && cp /rt/release/server /out/server_rust" || exit 1
docker run --rm $P -v $SRC:/src:ro -v $OUT:/out -w /src/bench/json-server -e CGO_ENABLED=0 -e GOCACHE=/tmp/gc golang:1.25 \
  sh -c "go build -o /out/server_raw_go server_raw.go && go build -o /out/server_nethttp_go server_nethttp.go" || exit 1
docker run --rm $P -v $SRC:/src:ro -v $OUT:/out -w /src/bench/json-server erlang:29 erlc -o /out server.erl || exit 1

docker network create $NET >/dev/null 2>&1
servers=(
  "binx binx-linux-dev 8090 /out/server_bx"
  "c binx-linux-dev 8086 /out/server_c"
  "rust binx-linux-dev 8082 /out/server_rust"
  "go-raw binx-linux-dev 8085 /out/server_raw_go"
  "go-nethttp binx-linux-dev 8081 /out/server_nethttp_go"
  "erlang erlang:29 8083 erl +P 2000000 -noshell -pa /out -s server start"
  "elixir elixir:1.20 8084 elixir --erl +P\ 2000000 /src/bench/json-server/server.exs"
)
rss_mb() { docker exec binx-bench-srv sh -c 'for f in /proc/[0-9]*/status; do grep VmRSS $f; done 2>/dev/null' | awk '{s+=$2} END{printf "%d", s/1024}'; }
cpu_us() { docker exec binx-bench-srv sh -c 'grep usage_usec /sys/fs/cgroup/cpu.stat' | awk '{print $2}'; }
for round in $(seq 1 ${ROUNDS:-3}); do
  for line in $servers; do
    parts=(${(z)line}); name=$parts[1]; image=$parts[2]; port=$parts[3]; cmd=(${(Q)parts[4,-1]})
    docker rm -f binx-bench-srv >/dev/null 2>&1
    docker run -d --name binx-bench-srv --network $NET $P --ulimit nofile=65536:65536 \
      -v $OUT:/out:ro -v $SRC:/src:ro $image $cmd >/dev/null
    ok=0
    for i in $(seq 1 60); do
      docker run --rm --network $NET binx-linux-dev curl -s -m 1 http://binx-bench-srv:$port/ 2>/dev/null | grep -q 'Hello from BinX' && { ok=1; break; }
      sleep 0.5
    done
    (( ok )) || { echo "$name did not start"; docker logs binx-bench-srv 2>&1 | tail -3; continue; }
    for c in 100 2000; do
      before=$(cpu_us)
      out=$(docker run --rm --network $NET --ulimit nofile=65536:65536 binx-linux-dev wrk -t4 -c$c -d8s http://binx-bench-srv:$port/ 2>&1)
      after=$(cpu_us)
      rps=$(echo $out | awk '/Requests\/sec/{printf "%d", $2}')
      reqs=$(echo $out | awk '/requests in/{print $1}')
      errs=$(echo $out | grep -o 'Socket errors.*' || echo "no errors")
      printf "round %d %-11s c=%-5s %8d req/s  RSS %4d MB  CPU %5.1f us/req  %s\n" $round $name $c $rps $(rss_mb) $(( (after - before) * 1.0 / reqs )) "$errs"
    done
    docker rm -f binx-bench-srv >/dev/null 2>&1
  done
done
docker network rm $NET >/dev/null 2>&1
