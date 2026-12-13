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
Docker services on the machine were paused for the run (some of them were
resumed partway through by something else on the machine, so there was a
little background load in the later rounds; it hits every language alike).

**1,000,000 processes** (3 rounds; every run returned the correct sum)

| | Total | Spawn 1M | Peak memory |
|---|---|---|---|
| BinX | 1.08 s | 0.25 s | **321 MB** |
| Rust + tokio | **1.01 s** | 0.17 s | 501 MB |
| Go | 2.39 s | 0.61 s | 2.5 GB |
| Erlang | 2.38 s | 0.82 s | 2.5 GB |
| Elixir | 2.95 s | 1.18 s | 2.4 GB |

**JSON server** (5 rounds; every server answered correctly and none crashed). BinX uses
its standard `http` module, which parses every header; the Rust, Go-raw, Erlang and
Elixir servers only read the request path.

| | req/s, 100 conns | req/s, 2,000 conns | Memory (2,000 conns) |
|---|---|---|---|
| **BinX** | **124,400** | **129,000** | **5 MB** |
| Rust + tokio | 121,900 | 123,400 | 34 MB |
| Go, raw | 106,200 | 101,300 | 191 MB |
| Go `net/http` | 96,400 | 94,200 | 76 MB |
| Erlang | 93,800 | 86,400 | 157 MB |
| Elixir | 94,600 | 85,400 | 169 MB |

Both tables come from one run (round-by-round figures for the server: BinX 114k–135k at
100 connections, Rust 117k–124k).

Average latency was about 0.7–0.8 ms at 100 connections for BinX and Rust and about 1 ms for the others. At 2,000 connections it was about 16 ms for BinX and Rust, 19–21 ms for Go, and 22–23 ms for Erlang and Elixir.

### Plain computation (`bench/compute`)

Single-threaded, best of 3 runs. BinX checks every addition and multiplication for
overflow and every list index for bounds; C, Go and release Rust don't check overflow.

| | fib(40) | primes below 3M | sieve to 20M, 10× |
|---|---|---|---|
| C (`cc -O2`) | 0.31 s | 0.27 s | 0.71 s |
| Rust (release) | 0.31 s | 0.27 s | 0.73 s |
| Rust (release + overflow checks) | 0.39 s | 0.28 s | – |
| Go | 0.36 s | 0.22 s | 0.73 s |
| **BinX** | 0.36 s | 0.35 s | 0.90 s |

### Caveats

- **Shared laptop.** A browser and other apps were still running. That load hits all languages alike, because they take turns within each round, but single runs vary by about ±10%. Compare the medians, not single runs.
- **`wrk` shares the CPU** with the server it measures (4 threads), so these are not peak server numbers. They do compare fairly.
- **Rust's low memory** for a million tasks comes from tokio tasks being stackless state machines (`async`). BinX, Go and the BEAM give each process a real stack, which is what lets code look blocking without `async`/`await`. BinX's stacks start at 256 bytes and grow on demand, which is how it gets under Rust here.
- **Socket errors.** Erlang and Elixir reported a few socket read errors in every 2,000-connection run (70–533 per run); Go reported some in a few runs. BinX and Rust had none.
