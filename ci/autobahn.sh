#!/bin/sh
# The Autobahn suite, the test other WebSocket implementations use, against
# BinX's server and then its client. Needs Docker; takes some minutes.
#   ci/autobahn.sh [binx]     default: target/release/binx
set -eu
cd "$(dirname "$0")/.."
binx=$(realpath "${1:-target/release/binx}")
dir=$(mktemp -d "${TMPDIR:-/tmp}/binx-autobahn.XXXXXX")
image=crossbario/autobahn-testsuite
trap 'kill $server 2>/dev/null || true; docker stop -t 2 binx-autobahn >/dev/null 2>&1 || true; rm -rf "$dir"' EXIT
server=

cat > "$dir/server.bx" <<'BX'
import http
import websocket

fn echo(ws: websocket.Socket) -> ! {
  while true {
    match ws.receive()? {
      some(m) -> ws.send_message(m)
      none -> return
    }
  }
}

fn main() -> ! {
  let o = websocket.Options(max_message: 67_108_864, compress: true)
  http.serve(22520, fn(req) => websocket.accept_with(req, o, echo))
}
BX

cat > "$dir/client.bx" <<'BX'
import http
import websocket

let SERVER = "ws://localhost:22521"

fn one(n: Int) -> ! {
  let o = websocket.Options(max_message: 67_108_864, compress: true)
  let ws = websocket.connect_with("{SERVER}/runCase?case={n}&agent=binx", o, http.request())
  while true {
    match ws.receive()? {
      some(m) -> ws.send_message(m)
      none -> return
    }
  }
}

fn main() -> ! {
  let first = websocket.connect("{SERVER}/getCaseCount")
  let count = first.receive_text()
  first.close()
  for i in 1..((count ?? "0").to_int() ?? 0) + 1 {
    one(i) catch _e {}
  }
  let done = websocket.connect("{SERVER}/updateReports?agent=binx")
  done.close()
}
BX

"$binx" build "$dir/server.bx" -o "$dir/echo-server"
"$binx" build "$dir/client.bx" -o "$dir/echo-client"

# Waits until something listens on a port of this computer.
listening() {
  for _ in $(seq 60); do
    if curl -s -o /dev/null -m 1 "http://127.0.0.1:$1/"; then return; fi
    sleep 0.5
  done
  echo "nothing listens on port $1" >&2
  exit 1
}

"$dir/echo-server" & server=$!
listening 22520
echo '{"outdir": "/auto/server", "servers": [{"agent": "binx", "url": "ws://host.docker.internal:22520"}], "cases": ["*"], "exclude-cases": [], "exclude-agent-cases": {}}' > "$dir/client.json"
docker run --rm --name binx-autobahn --platform linux/amd64 --add-host host.docker.internal:host-gateway \
  -v "$dir:/auto" $image wstest -m fuzzingclient -s /auto/client.json > "$dir/log" 2>&1

echo '{"url": "ws://0.0.0.0:22521", "outdir": "/auto/client", "cases": ["*"], "exclude-cases": [], "exclude-agent-cases": {}}' > "$dir/server.json"
docker run -d --rm --name binx-autobahn --platform linux/amd64 -p 22521:22521 \
  -v "$dir:/auto" $image wstest -m fuzzingserver -s /auto/server.json > /dev/null
listening 22521
"$dir/echo-client"
sleep 5

python3 - "$dir/server/index.json" "$dir/client/index.json" <<'PY'
import collections, json, sys
bad = 0
for name, path in zip(("server", "client"), sys.argv[1:]):
    cases = json.load(open(path))["binx"]
    kinds = collections.Counter(c["behavior"] for c in cases.values())
    print(f"{name}: {len(cases)} cases, " + ", ".join(f"{n} {k.lower()}" for k, n in kinds.most_common()))
    for k, c in cases.items():
        if "FAILED" in (c["behavior"], c["behaviorClose"]):
            bad += 1
            print(f"  {k} failed")
    bad += len(cases) < 500
sys.exit(bad > 0)
PY
