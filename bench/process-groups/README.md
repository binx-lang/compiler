# Two million processes, in groups

20,000 groups of 100 processes. Each process sends one answer on its group's own channel, and the group adds them up. Closer to real programs than [a million processes](../million-processes/README.md): they don't all share one channel.

Each folder of [`bench/`](../README.md) is one benchmark: the same program in each language, a `run.sh`, and the results.

```sh
./run.sh                    # all languages that are installed
ROUNDS=7 ./run.sh binx go   # some, more rounds
```

## Results

Go 1.25, Rust 1.99 + tokio 1, Erlang/OTP 29 and Elixir 1.20.5, on an M1 Mac with 8 cores. Languages take turns within each round.

December 26, 2026, the middle of 7 rounds.

| | Time | Peak memory |
|---|---|---|
| **BinX** | **0.20 s** | **94 MB** |
| Go | 0.45 s | 415 MB |
| Rust + tokio | 0.55 s | 226 MB |
| Elixir | 0.80 s | 401 MB |
| Erlang | 0.87 s | 491 MB |

BinX took 261 MB when a process got its stack at `spawn`. It gets it when it first runs
now, often the one a finished process just left.

## What to know about them

- **Shared laptop.** A browser and other apps were still running. That load hits all languages alike, because they take turns within each round, but single runs vary by about ±10%.
- **Rust's low memory** for a million tasks comes from tokio tasks being stackless state machines (`async`). BinX, Go and the BEAM give each process a real stack, which is what lets code look blocking without `async`/`await`. BinX's stacks start at 256 bytes and grow on demand, which is how it gets under Rust here.
