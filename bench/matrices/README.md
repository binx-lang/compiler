# Matrices

Multiplies two 300×300 matrices of whole numbers, five times: list reads in nested loops. The assembly is written by hand.

Each folder of [`bench/`](../README.md) is one benchmark: the same program in each language, a `run.sh`, and the results. The results are refused unless every language prints the same answer.

```sh
./run.sh              # the best of 5 rounds
ROUNDS=7 ./run.sh     # more rounds
```

## Results

Seconds, the best of 5 runs on one core of an M1 Mac; lower is better. "Default" checks every addition and multiplication for overflow and every list index that the compiler can't prove safe. "Tuned" is the best of `--unchecked`, `--no-preempt` and both, which check what C and release Rust check.

| | Time |
|---|---|
| **BinX, default** | 0.07 s |
| **BinX, tuned** | **0.04 s** |
| Assembly | 0.05 s |
| C (`cc -O2`) | **0.04 s** |
| Rust (release) | **0.04 s** |
| Rust (release + overflow checks) | 0.07 s |
| Go | 0.09 s |
