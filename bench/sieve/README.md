# The sieve of Eratosthenes

Every prime up to 20,000,000, ten times: list indexing. The assembly is written by hand.

Each folder of [`bench/`](../README.md) is one benchmark: the same program in each language, a `run.sh`, and the results. The results are refused unless every language prints the same answer.

```sh
./run.sh              # the best of 5 rounds
ROUNDS=7 ./run.sh     # more rounds
```

## Results

Seconds, the best of 5 runs on one core of an M1 Mac; lower is better. "Default" checks every addition and multiplication for overflow and every list index that the compiler can't prove safe. "Tuned" is the best of `--unchecked`, `--no-preempt` and both, which check what C and release Rust check.

| | Time |
|---|---|
| **BinX, default** | 0.59 s¹ |
| **BinX, tuned** | **0.51 s**¹ |
| Assembly | 0.54 s |
| C (`cc -O2`) | 0.68 s |
| Rust (release) | 0.68 s |
| Rust (release + overflow checks) | 0.69 s |
| Go | 0.66 s |

¹ `sieve_tuned.bx`, which fills its list with `List.filled`; the plain `sieve.bx` takes 0.66 s
(default) and 0.64 s (`--unchecked`). The tuned sieve with `--no-preempt` alone (checks kept)
is the fastest, ahead of hand-written assembly.
