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

BinX runs three versions. `binx` (`server.bx`) is the normal way: the `http` module, with the JSON encoded from a value on each request. `binx-text` (`server_text.bx`) is the same with the JSON written by hand as text. `binx-raw` (`server_raw.bx`) copies the C server's shortcuts: whole responses written in advance and only the path read from the request, so it isn't a real HTTP server. On an Apple M1 they land within about 5% of each other (about 150k requests per second at 100 connections, against 189k for C), so the normal version is the one to use.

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
| **BinX** | **0.96 s** | 0.18 s | **338 MB** |
| Rust + tokio | 1.03 s | **0.17 s** | 501 MB |
| Go | 2.32 s | 0.63 s | 2.4 GB |
| Erlang | 2.33 s | 0.77 s | 2.4 GB |
| Elixir | 2.97 s | 1.15 s | 2.2 GB |

**JSON server** (3 rounds; every server answered correctly and none crashed). BinX uses
its standard `http` module, which checks every header; the C, Rust, Go-raw, Erlang and
Elixir servers only read the request path. wrk runs on the same 8 cores, so a server
that needs less CPU per request leaves more for the load generator.

| | req/s, 100 conns | req/s, 2,000 conns | Memory (100 / 2,000 conns) | CPU per request |
|---|---|---|---|---|
| C (kqueue, hand-written) | **183,800** | 139,000 | **1 / 1 MB** | **5.2 µs** |
| **BinX** | 142,400 | **141,100** | 3 / 5 MB | 9–13 µs |
| Rust + tokio | 119,000 | 115,900 | 3 / 34 MB | 14–17 µs |
| Go, raw | 104,700 | 100,900 | 19 / 190 MB | 26 µs |
| Go `net/http` | 98,100 | 88,700 | 19 / 76 MB | 34–36 µs |
| Erlang | 97,500 | 88,500 | 93 / 152 MB | 38–42 µs |
| Elixir | 94,300 | 87,100 | 107 / 162 MB | 36–42 µs |

Average latency at 100 connections: C 0.53 ms, BinX 0.67 ms, Rust 0.74 ms, the others
about 1–1.3 ms. At 2,000 connections: BinX 14.1 ms, C 14.7 ms, Rust 17.0 ms, Go 19–21 ms,
Erlang and Elixir 22 ms. At 2,000 connections Rust, Go-raw, Erlang and Elixir had some
read/write socket errors (connection resets); BinX, C and Go `net/http` had none.

At 2,000 connections BinX matched C (141k vs 139k req/s; the rounds overlap). At 100
connections C stays ahead: it does the least work (no processes, no scheduler, no memory
management, one fixed response per path) and needs about half the CPU per request.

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
