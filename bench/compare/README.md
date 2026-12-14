# BinX vs C, Go, Rust, Erlang and Elixir

Two benchmarks, the same program in each language, all run natively on the
same machine by `run.sh`:

1. **One million processes.** Spawn 1,000,000 lightweight processes (goroutines in
   Go, tokio tasks in Rust, BEAM processes in Erlang/Elixir). Every one waits
   until all exist, then they're released and each sends a reply. The run
   reports time and peak memory, and checks the sum of all replies.
2. **JSON web server.** One process per connection, HTTP/1.1 keep-alive,
   returning `{"message": "Hello from BinX!", "version": 1}`. Load comes from
   `wrk -t4 -c100` and `-c2000` for 8 s each. The run reports requests per second,
   latency, errors, memory, and CPU time per request (the server's CPU time over
   the run, all threads, divided by the requests it answered).

The servers for BinX, C, Rust, Erlang, Elixir and `go-raw` all use the same minimal
hand-written HTTP. The C server (`server.c`) is how fast C servers are written: one
kqueue event loop per CPU core, non-blocking sockets, no lightweight processes, so
C appears in the server benchmark only. `go-nethttp` is idiomatic Go with the standard library's full
HTTP server, which does more work per request.

```sh
./run.sh                    # all languages
./run.sh binx go rust       # some
```

Needs, all native on the Mac (nothing runs in Docker or a VM): `wrk`, Go, Rust/cargo,
Erlang and Elixir (`brew install wrk go erlang elixir`), and a built BinX compiler
(`cargo build --release` at the repo root). Erlang and Elixir run with `+P 2000000`,
because the BEAM allows 262,144 processes by default. `ROUNDS=5 ONLY=server ./run.sh`
runs only one part, with more rounds.

## Results (M1 Mac, 8 cores, December 2026)

Go 1.25, Rust 1.99 + tokio 1, Erlang/OTP 29 and Elixir 1.20.5 (Homebrew). Languages
take turns within each round, each figure is the median of the rounds, and the
Docker services on the machine were paused for the run.

**1,000,000 processes** (3 rounds; every run returned the correct sum)

| | Total | Spawn 1M | Peak memory |
|---|---|---|---|
| **BinX** | **0.94 s** | **0.16 s** | **339 MB** |
| Rust + tokio | 1.07 s | 0.18 s | 501 MB |
| Erlang | 2.58 s | 0.88 s | 2.0 GB |
| Go | 2.92 s | 0.90 s | 2.0 GB |
| Elixir | 2.96 s | 1.17 s | 2.0 GB |

**JSON server** (3 rounds; every server answered correctly and none crashed). BinX uses
its standard `http` module, which parses every header; the C, Rust, Go-raw, Erlang and
Elixir servers only read the request path. wrk runs on the same 8 cores, so a server
that needs less CPU per request leaves more for the load generator.

| | req/s, 100 conns | req/s, 2,000 conns | Memory (100 / 2,000 conns) | CPU per request |
|---|---|---|---|---|
| C (kqueue, hand-written) | **172,800** | **145,300** | **1 / 1 MB** | **5.5 µs** |
| **BinX** | 131,800 | 125,900 | 3 / 5 MB | 11–15 µs |
| Rust + tokio | 121,300 | 119,600 | 3 / 34 MB | 14–18 µs |
| Go, raw | 106,300 | 101,700 | 18 / 194 MB | 26–28 µs |
| Go `net/http` | 95,900 | 90,400 | 19 / 75 MB | 35–38 µs |
| Erlang | 93,900 | 85,800 | 92 / 152 MB | 41–47 µs |
| Elixir | 89,900 | 86,300 | 109 / 171 MB | 41–48 µs |

Average latency at 100 connections: C 0.57 ms, BinX 0.72 ms, Rust 0.79 ms, the others
about 1–1.3 ms. At 2,000 connections: C 13.7 ms, BinX 15.7 ms, Rust 16.5 ms, Go 19–21 ms,
Erlang and Elixir 23 ms. Go, Erlang and Elixir had some read/write socket errors
(connection resets) at 2,000 connections; BinX, C and Rust had none.

C is fastest because it does the least: no processes, no scheduler, no memory
management, one fixed response per path. BinX's gap to it is the price of one
process per connection (with crash isolation) and a real HTTP parser; it is the
fastest of the languages that give each connection its own process.

### Plain computation (`bench/compute`)

Single-threaded, best of 5 runs (`bench/compute/run.sh`). BinX checks every addition and
multiplication for overflow and every list index it can't prove safe for bounds; C, Go and
release Rust don't check overflow.

| | fib(40) | primes below 3M | sieve to 20M, 10× | matmul 300×300, 5× |
|---|---|---|---|---|
| C (`cc -O2`) | 0.31 s | 0.26 s | 0.70 s | 0.04 s |
| Rust (release) | 0.31 s | 0.27 s | 0.70 s | 0.04 s |
| Rust (release + overflow checks) | 0.40 s | 0.28 s | 0.71 s | 0.07 s |
| Go | 0.35 s | 0.22 s | 0.71 s | 0.09 s |
| **BinX** | 0.36 s | 0.29 s | 0.84 s | 0.22 s |

C, Rust and Go turn the matmul inner loop into vector instructions; BinX's code generator
doesn't yet.

### Caveats

- **Shared laptop.** A browser and other apps were still running. That load hits all languages alike, because they take turns within each round, but single runs vary by about ±10%. Compare the medians, not single runs.
- **`wrk` shares the CPU** with the server it measures (4 threads), so these are not peak server numbers. They do compare fairly.
- **Rust's low memory** for a million tasks comes from tokio tasks being stackless state machines (`async`). BinX, Go and the BEAM give each process a real stack, which is what lets code look blocking without `async`/`await`. BinX's stacks start at 256 bytes and grow on demand, which is how it gets under Rust here.
- **Socket errors.** Erlang and Elixir reported a few socket read errors in every 2,000-connection run (70–533 per run); Go reported some in a few runs. BinX and Rust had none.
