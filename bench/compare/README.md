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
Docker services on the machine were paused during the run.

**1,000,000 processes** (3 rounds; every run returned the correct sum)

| | Total | Spawn 1M | Peak memory |
|---|---|---|---|
| BinX | 2.5 s | 0.78 s | 2.2 GB |
| Go | 3.0 s | 0.65 s | 2.1 GB |
| Erlang | 2.9 s | 0.96 s | 2.0 GB |
| Elixir | 3.6 s | 1.42 s | 2.1 GB |
| Rust + tokio | 1.2 s | 0.24 s | 0.5 GB |

**JSON server** (5 rounds; every server answered correctly and none crashed)

| | req/s, 100 conns | req/s, 2,000 conns | Memory (2,000 conns) |
|---|---|---|---|
| BinX | 86,700 | 83,700 | 7 MB |
| Go `net/http` | 78,300 | 80,300 | 78 MB |
| Go, raw | 87,200 | 84,000 | 194 MB |
| Rust + tokio | 97,500 | 90,600 | 34 MB |
| Erlang | 84,500 | 74,800 | 155 MB |
| Elixir | 83,800 | 75,600 | 178 MB |

Average latency was about 1–2 ms at 100 connections and about 20–25 ms at 2,000 for all of them.

### Caveats

- **Shared laptop.** A browser and other apps were still running. That load hits all languages alike, because they take turns within each round, but single runs vary by about ±10%. Compare the medians, not single runs.
- **Socket errors.** At 2,000 connections, `wrk` on macOS reports a few hundred to about 1,800 socket read errors per 8 s run, below 0.3% of requests. Every language shows them.
- **`wrk` shares the CPU** with the server it measures (4 threads), so these are not peak server numbers. They do compare fairly.
- **Rust's low memory** for a million tasks comes from tokio tasks being stackless state machines (`async`). BinX, Go and the BEAM give each process a real stack, which is what lets code look blocking without `async`/`await`.
- **BinX's peak** for a million processes varies between runs (1.4–2.3 GB). It depends on how many processes are alive at once while they're released.
