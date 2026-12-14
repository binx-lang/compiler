# Science benchmark: k-mer counting

The core loop of sequencing quality control and genome indexing: count every 8-letter substring (k-mer) of a 200-million-base sequence, each k-mer packed 2 bits per base into a number. The same program in BinX, C, Rust, Go and plain Python; every version prints the same result (`distinct 57844, most frequent 15810 x 11445`).

The sequence comes from the same pseudo-random generator in each language, because BinX can't read files yet.

```sh
bench/science/run.sh        # 5 rounds, natively; needs cc, rustc, go and python3
```

## Results

MacBook (Apple Silicon), native builds, median of 3 rounds, other services paused:

| | Time | Memory |
|---|---|---|
| Rust (`rustc -O`) | 0.26 s | 2 MB |
| C (`cc -O2`) | 0.36 s | 2 MB |
| **BinX `--unchecked`** | **0.36 s** | 2 MB |
| **BinX** (all checks on) | **0.41 s** | 2 MB |
| Go | 0.93 s | 5 MB |
| Python (plain) | 48.7 s | 1 MB |

BinX ties C, is about 2.3× faster than Go and about 120× faster than plain Python. Rust is still ahead on this loop.

What made the difference: `count(200_000_000, 8)` is always called with `k = 8`, so BinX's LLVM back end now uses the constant inside the function (constant-parameter propagation). `% size` becomes a bit mask instead of a division, as it does in C and Rust once they inline the function. Before this, BinX took 0.84 s here.
