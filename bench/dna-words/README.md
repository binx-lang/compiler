# DNA words: counting k-mers

The core loop of sequencing quality control and genome indexing: count every 8-letter substring (k-mer) of a 200-million-base sequence, each k-mer packed 2 bits per base into a number. The same program in BinX, C, Rust, Go and plain Python; every version prints the same result (`distinct 57844, most frequent 15810 x 11445`).

The sequence comes from the same pseudo-random generator in each language, so that only the counting is measured.

Each folder of [`bench/`](../README.md) is one benchmark: the same program in each language, a `run.sh`, and the results.

```sh
./run.sh              # 5 rounds, natively; needs cc, rustc, go and python3
```

## Results

MacBook (Apple Silicon), native builds, median of 5 rounds, other services paused:

| | Time | Memory |
|---|---|---|
| **BinX** (all checks on) | **0.25 s** | 2 MB |
| Rust (`rustc -O`) | 0.25 s | 2 MB |
| C (`cc -O2`) | 0.35 s | 2 MB |
| BinX `--unchecked` | 0.35 s | 3 MB |
| Go | 0.88 s | 4 MB |
| Python (plain) | 48.7 s | 1 MB |

BinX with its safety checks on ties Rust, beats C by about 25%, Go by 3.5× and plain Python by about 190×.

How BinX got here (it took 0.84 s at first):

1. **Constant parameters.** `count(200_000_000, 8)` is always called with `k = 8`, so the LLVM back end builds `count` with 8 in it, as C and Rust do once they inline it.
2. **Range analysis.** The compiler works out the most bits each whole-number variable can need. Here `x` stays under 2³¹ and `code` is never negative, so `% size` can be an unsigned remainder, which LLVM turns into a bit mask. Rust's newer LLVM (23) works this out alone; the Apple clang 17 that BinX and C use doesn't, which is why C stays at 0.35 s.

Why the checked build beats `--unchecked`: with checks on, an overflow stops the program, so a value that starts non-negative and is only added to or multiplied stays non-negative: the compiler can rely on that. With `--unchecked`, overflow wraps around and could make `size` negative, so the compiler can't prove it here. The safety checks give the optimizer facts it can use.
