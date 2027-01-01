# A JSON server

One process per connection, HTTP/1.1 keep-alive, returning `{"message": "Hello from BinX!", "version": 1}`. The load comes from [`wrk`](https://github.com/wg/wrk): `wrk -t4 -c100 -d8s` and `wrk -t4 -c2000 -d8s`. The run reports requests per second, latency, errors, memory, and CPU time per request (the server's, all threads, divided by the requests it answered).

Each folder of [`bench/`](../README.md) is one benchmark: the same program in each language, a `run.sh`, and the results.

The servers for BinX, C, Rust, Erlang, Elixir and `go-raw` all use the same minimal
hand-written HTTP. The C server (`server.c`) is how fast C servers are written: one
kqueue event loop per CPU core, non-blocking sockets, no lightweight processes, so
C appears in the server benchmark only. `go-nethttp` is idiomatic Go with the standard library's full
HTTP server, which does more work per request.

BinX runs three versions. `binx` (`server.bx`) is the normal way: the `http` module, with the JSON encoded from a value on each request. `binx-text` (`server_text.bx`) is the same with the JSON written by hand as text. `binx-raw` (`server_raw.bx`) copies the C server's shortcuts: whole responses written in advance and only the path read from the request, so it isn't a real HTTP server. On an Apple M1 they land within about 5% of each other (about 150k requests per second at 100 connections, against 189k for C), so the normal version is the one to use.

```sh
./run.sh                    # all languages
./run.sh binx go rust       # some
ROUNDS=5 ./run.sh           # more rounds (3 by default)
./run-linux.sh              # on Linux, with Docker
```

Needs, all native on the Mac: `wrk`, Go, Rust/cargo, Erlang and Elixir (`brew install wrk go erlang elixir`), and a built BinX compiler (`cargo build --release` at the repository's root).

## Results

Go 1.25, Rust 1.99 + tokio 1, Erlang/OTP 29 and Elixir 1.20.5, on an M1 Mac with 8 cores. Languages take turns within each round.

December 16, 2026, the best of 3 rounds. `binx` uses the standard `http` module, which checks every
header, and encodes the JSON from a value; `binx-text` writes the JSON by hand; `binx-raw`
copies the C server's shortcuts (responses written in advance, only the path read). The C,
Rust, Go-raw, Erlang and Elixir servers only read the request path. wrk runs on the same 8
cores, so a server that needs less CPU per request leaves more for the load generator.

| | req/s, 100 conns | req/s, 2,000 conns | Memory (100 / 2,000 conns) | CPU per request |
|---|---|---|---|---|
| C (kqueue, hand-written) | **193,800** | **159,700** | **1 / 1 MB** | **4.5–4.9 µs** |
| BinX, raw (C's shortcuts) | 160,700 | 151,900 | 2 / 5 MB | 7–10 µs |
| BinX, JSON by hand | 153,800 | 148,200 | 2 / 7 MB | 8–12 µs |
| **BinX** (`http` + `json`) | 150,900 | 149,000 | 2 / 7 MB | 8–12 µs |
| Rust + tokio | 129,100 | 133,100 | 3 / 34 MB | 11–16 µs |
| Go, raw | 117,600 | 107,500 | 19 / 196 MB | 21–26 µs |
| Go `net/http` | 109,900 | 103,000 | 19 / 76 MB | 28–38 µs |
| Erlang | 99,800 | 88,600 | 89 / 173 MB | 40–52 µs |
| Elixir | 95,300 | 86,100 | 104 / 170 MB | 44–51 µs |

Average latency at 100 connections: C 0.51 ms, BinX 0.60–0.63 ms, Rust 0.74 ms, Go
0.9 ms, Erlang 0.95 ms, Elixir 1.0 ms. At 2,000 connections: C 12.2 ms, BinX 12.9–13.1 ms,
Rust 14.7 ms, Go 17.8–18.2 ms, Erlang 21.8 ms, Elixir 22.4 ms. At 2,000 connections every
server had some read/write socket errors (connection resets from wrk at that load), and the
hand-written C server crashed in one of the three rounds; its best round is shown.

BinX's normal server, with every header checked, comes within 7% of C at 2,000 connections
and is ahead of Rust by 12% (17% at 100 connections), in a fifth of the memory. C needs about
half the CPU per request: no processes, no scheduler, no memory management, one fixed
response per path.

## What to know about them

- **Shared laptop.** A browser and other apps were still running. That load hits all languages alike, because they take turns within each round, but single runs vary by about ±10%.
- **`wrk` shares the CPU** with the server it measures (4 threads), so these are not peak server numbers. They do compare fairly.
- **Socket errors.** At 2,000 connections every server had a few hundred read errors per 8-second run (connection resets, about 0.03% of requests).
