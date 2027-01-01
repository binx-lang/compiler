# A million processes

One million lightweight processes alive at once: BinX's processes, goroutines in Go, tokio tasks in Rust, BEAM processes in Erlang and Elixir. Every one waits until all exist, then they're released and each sends a reply. The program checks the sum of all replies.

Each folder of [`bench/`](../README.md) is one benchmark: the same program in each language, a `run.sh`, and the results.

```sh
./run.sh                    # all languages that are installed
ROUNDS=7 ./run.sh binx go   # some, more rounds
```

## Results

Go 1.25, Rust 1.99 + tokio 1, Erlang/OTP 29 and Elixir 1.20.5, on an M1 Mac with 8 cores. Languages take turns within each round.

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

## What to know about them

- **Shared laptop.** A browser and other apps were still running. That load hits all languages alike, because they take turns within each round, but single runs vary by about ±10%.
- **Rust's low memory** for a million tasks comes from tokio tasks being stackless state machines (`async`). BinX, Go and the BEAM give each process a real stack, which is what lets code look blocking without `async`/`await`. BinX's stacks start at 256 bytes and grow on demand, which is how it gets under Rust here.
