# BinX vs Go, Rust, Erlang and Elixir

Two benchmarks, the same program in each language, all run natively on the
same machine by `run.sh`:

1. **One million processes.** Spawn 1,000,000 lightweight processes (goroutines in
   Go, tokio tasks in Rust, BEAM processes in Erlang/Elixir). Every one waits
   until all exist, then they're released and each sends a reply. The run
   reports time and peak memory, and checks the sum of all replies.
2. **JSON web server.** One process per connection, HTTP/1.1 keep-alive,
   returning `{"message": "Hello from BinX!", "version": 1}`. Load comes from
   `wrk -t4 -c100` and `-c2000` for 8 s each. The run reports requests per second,
   latency, errors and memory.

The servers for BinX, Rust, Erlang, Elixir and `go-raw` all use the same minimal
hand-written HTTP. `go-nethttp` is idiomatic Go with the standard library's full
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
| **BinX** | **0.95 s** | **0.16 s** | **323 MB** |
| Rust + tokio | 1.05 s | 0.18 s | 501 MB |
| Go | 2.15 s | 0.59 s | 2.6 GB |
| Erlang | 2.50 s | 0.83 s | 2.4 GB |
| Elixir | 2.92 s | 1.11 s | 2.5 GB |

**JSON server** (3 rounds; every server answered correctly and none crashed). BinX uses
its standard `http` module, which parses every header; the Rust, Go-raw, Erlang and
Elixir servers only read the request path.

| | req/s, 100 conns | req/s, 2,000 conns | Memory (2,000 conns) |
|---|---|---|---|
| **BinX** | **133,200** | **128,600** | **5 MB** |
| Rust + tokio | 117,800 | 114,900 | 34 MB |
| Go, raw | 104,800 | 102,300 | 189 MB |
| Go `net/http` | 96,300 | 93,800 | 76 MB |
| Erlang | 93,900 | 86,200 | 154 MB |
| Elixir | 93,600 | 86,500 | 170 MB |

Both tables come from one run (round-by-round figures for the server: BinX 128k–134k at
100 connections, Rust 113k–126k).

Average latency was about 0.7–0.8 ms at 100 connections for BinX, 0.8 ms for Rust and about 1 ms for the others. At 2,000 connections it was about 15 ms for BinX, 17 ms for Rust, 19–21 ms for Go, and 23 ms for Erlang and Elixir.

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
