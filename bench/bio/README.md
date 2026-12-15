# FASTQ statistics: BinX, Rust and C

One pass over a FASTQ file (the text format DNA sequencers write), computing what quality-control tools compute first:

- the number of reads and bases;
- GC content (the share of `G` and `C` bases) and the mean quality score;
- a count of every 11-base k-mer (4^11 = 4,194,304 of them, in a plain list), the core of genome assemblers and read classifiers.

The same algorithm in each language, written the way each is normally written: read a line at a time, look each base up in a 256-entry table, count.

| Program | File |
|---|---|
| BinX | `fastq_stats.bx` |
| C | `fastq_stats.c` (`getline`) |
| Rust, standard library | `rust/src/bin/fastq_std.rs` (`BufReader::split`) |
| Rust, noodles | `rust/src/bin/fastq_noodles.rs` (the FASTQ reader of the [noodles](https://github.com/zaeleus/noodles) bioinformatics crates) |

## Running it

```
python3 make_fastq.py reads.fastq 1000000     # 318 MB, 1 million 150-base reads (seed 2026)
binx build fastq_stats.bx -o fastq_stats_bx
cc -O2 fastq_stats.c -o fastq_stats_c
(cd rust && cargo build --release)
for p in ./fastq_stats_bx ./fastq_stats_c rust/target/release/fastq_std rust/target/release/fastq_noodles; do
  /usr/bin/time -l $p reads.fastq
done
```

All four print the same numbers.

## Results

Apple M-series Mac, 1 million reads (318 MB), the file in the disk cache, 3 runs each:

| Program | Time | Memory |
|---|---|---|
| C (`getline`, `-O2`) | 0.97 s | 35 MB |
| Rust (noodles) | 1.00 s | 35 MB |
| Rust (standard library) | 1.08 s | 35 MB |
| BinX `--unchecked` | 1.06 s | 35 MB |
| BinX (default: overflow and bounds checked) | 1.15–1.18 s | 35 MB |

BinX's default build is within about 7% of Rust's standard library and 15% of noodles and C, while checking every addition for overflow and every index for bounds, which Rust's release builds and C don't. With `--unchecked` it ties Rust. Three things get it there, all automatic:

1. **Loop outlining.** `stats` reads a file, so BinX's own back end compiles it, but its two inner loops only compute, so LLVM compiles them on their own.
2. **Checks tested once before the loop.** `text.byte(i)` with `i` below `text.len()`, `codes[byte]` with `codes` holding 256 items, `counts[kmer]` where `kmer` is always `... & mask`, and the counters `gc` and `have`: all tested before the loop starts, not for every base. If a test failed, the loop would run with its checks and stop at the same base it always would.
3. **No branch for `gc++`.** `if c == 1 or c == 2 { gc++ }` adds 0 or 1 instead of jumping: on random DNA the processor guesses that jump wrong half the time.

What's left of the difference is the overflow check on `counts[kmer] += 1`, which stays on every base, and reading the lines.

Before these changes, the same BinX program took 3.6 s.
