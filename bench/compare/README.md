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

## Results (M1 Mac, 8 cores, December 16, 2026)

Go 1.25, Rust 1.99 + tokio 1, Erlang/OTP 29 and Elixir 1.20.5 (Homebrew). Languages
take turns within each round, and each figure is the best of the rounds.

**1,000,000 processes** (December 26, the middle of 7 rounds; every run returned the
correct sum). The program pauses for half a second so that all of them are alive at once;
"work" is the time without that pause.

| | Work | Total | Peak memory |
|---|---|---|---|
| **BinX** | **0.34 s** | **0.85 s** | **353 MB** |
| Rust + tokio | 0.53 s | 1.04 s | 501 MB |
| Go | 1.71 s | 2.27 s | 2.5 GB |
| Erlang | 1.74 s | 2.39 s | 2.8 GB |
| Elixir | 2.10 s | 2.99 s | 2.4 GB |

All of them answer on one channel, so cores mostly stand in line for it: two served it
faster than eight did. A BinX core that spends a third of its time in that line now rests
for half a millisecond instead (it took 0.48 s of work before).

**20,000 groups of 100 processes, a channel per group** (`groups.*`; the same day, the
middle of 7 rounds). Closer to real programs: two million processes, which don't all
share one channel.

| | Time | Peak memory |
|---|---|---|
| **BinX** | **0.20 s** | **94 MB** |
| Go | 0.45 s | 415 MB |
| Rust + tokio | 0.55 s | 226 MB |
| Elixir | 0.80 s | 401 MB |
| Erlang | 0.87 s | 491 MB |

BinX took 261 MB when a process got its stack at `spawn`. It gets it when it first runs
now, often the one a finished process just left.

**JSON server** (3 rounds). `binx` uses the standard `http` module, which checks every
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

### A small API (`routes/`)

The same small API with each language's usual tools: BinX's `http.routes()`, Go's
`net/http`, and Rust's axum 0.8 with serde. **read** answers
`/orders/42?page=2&city=Laval` with a value from the path, two from the query string and
one from a cookie. **form** fills a type from a posted form with five fields and answers
with it as JSON.

| December 26, 2026, 100 connections | read, req/s | form, req/s | Memory |
|---|---|---|---|
| **BinX, M1 Mac** | **123,900** | **121,900** | **4 MB** |
| Rust, axum | 117,700 | 115,300 | 8 MB |
| Go, net/http | 85,300 | 81,700 | 21 MB |
| **BinX, Linux on the same Mac** | **663,000** | **649,000** | |
| Rust, axum | 393,000 | 438,000 | |
| Go, net/http | 120,000 | 80,000 | |

On the Mac, each figure is the median of 5 rounds of 3 s, and BinX was ahead of axum in
each round. On Linux (64-bit ARM, in Docker, with `wrk` in the same container), it's the
average of 5 rounds of 2 s. `wrk` shares the 8 cores with the server in both.

```sh
cd routes && ./run.sh            # SECS=3 ROUNDS=5 for the figures above
```

### Plain computation (`bench/compute`)

Single-threaded, best of 5 runs (`bench/compute/run.sh`). **Default** BinX checks every
addition and multiplication for overflow and every list index it can't prove safe; **tuned**
is the best of `--unchecked`, `--no-preempt` and both, which check what C and release Rust
check. Assembly is written by hand.

| | fib(40) | primes below 3M | sieve to 20M, 10× | matmul 300×300, 5× | maps | n-body |
|---|---|---|---|---|---|---|
| **BinX, default** | 0.36 s | **0.22 s** | 0.59 s¹ | 0.07 s | **0.20 s** | **0.64 s** |
| **BinX, tuned** | **0.31 s** | **0.22 s** | **0.51 s**¹ | **0.04 s** | **0.20 s** | **0.64 s** |
| Assembly | 0.39 s | 0.37 s | 0.54 s | 0.05 s | | |
| C (`cc -O2`) | **0.31 s** | 0.26 s | 0.68 s | **0.04 s** | 0.49 s | 0.96 s |
| Rust (release) | **0.31 s** | 0.27 s | 0.68 s | **0.04 s** | 0.33 s | 0.75 s |
| Rust (release + overflow checks) | 0.39 s | 0.28 s | 0.69 s | 0.07 s | 0.34 s | 0.75 s |
| Go | 0.34 s | **0.22 s** | 0.66 s | 0.09 s | 0.41 s | 0.97 s |

¹ `sieve_tuned.bx`, which fills its list with `List.filled`; the plain `sieve.bx` takes 0.66 s
(default) and 0.64 s (`--unchecked`). The tuned sieve with `--no-preempt` alone (checks kept)
is the fastest, ahead of hand-written assembly.

Exact decimals are measured against Rust's `rust_decimal` and Go's `shopspring/decimal` in
[`bench/compute/money_lib`](../compute/money_lib/README.md): BinX 0.08 s, Rust 0.21 s, Go 1.46 s.

### Caveats

- **Shared laptop.** A browser and other apps were still running. That load hits all languages alike, because they take turns within each round, but single runs vary by about ±10%.
- **`wrk` shares the CPU** with the server it measures (4 threads), so these are not peak server numbers. They do compare fairly.
- **Rust's low memory** for a million tasks comes from tokio tasks being stackless state machines (`async`). BinX, Go and the BEAM give each process a real stack, which is what lets code look blocking without `async`/`await`. BinX's stacks start at 256 bytes and grow on demand, which is how it gets under Rust here.
- **Socket errors.** At 2,000 connections every server had a few hundred read errors per 8-second run (connection resets, about 0.03% of requests).
