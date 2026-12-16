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

Apple M-series Mac, 1 million reads (318 MB), the file in the disk cache. CPU cycles are the steadiest measure on a laptop (best of 5 runs; time is the best of 7):

| Program | CPU cycles | vs C | Time | Memory |
|---|---|---|---|---|
| C (`getline`, `-O2`) | 3.40 billion | | 1.08 s | 35 MB |
| BinX `--unchecked` | 3.50 billion | +3% | 1.15 s | 35 MB |
| **BinX** (default: overflow and bounds checked) | **3.57 billion** | **+5%** | 1.15 s | 35 MB |
| Rust (noodles) | 3.57 billion | +5% | 1.18 s | 35 MB |
| Rust (standard library) | 3.78 billion | +11% | 1.24 s | 35 MB |

BinX's default build is level with Rust's noodles library and 6% faster than Rust's standard library, while checking every addition for overflow and every index for bounds, which Rust's release builds and C don't. All five print the same results.

What gets it there, all automatic:

1. **Loop outlining.** `stats` reads a file, so BinX's own back end compiles it, but its inner loops only compute, so LLVM compiles them on their own.
2. **Checks tested once before the loop.** `text.byte(i)` with `i` below `text.len()`, `codes[byte]` with `codes` holding 256 items, `counts[kmer]` where `kmer` is always `... & mask`, and the counters `gc` and `have`: all tested before the loop starts, not for every base. If a test failed, the loop would run with its checks and stop at the same base it always would.
3. **A tally list.** `counts` starts at 0 and only ever gets `+= 1`, so it can't overflow (2^63 additions would take centuries): its check is dropped, the only one left in the loop.
4. **No branch for `gc++`.** `if c == 1 or c == 2 { gc++ }` adds 0 or 1 instead of jumping: on random DNA the processor guesses that jump wrong half the time.
5. **Cheaper lines.** Reference counts change inline, and `?` moves the line out of `read_line`'s result instead of copying it.

The rest of the difference with C is per line, mostly reference counting in BinX's own back end (roadmap item 24). Before these changes, the same BinX program took 3.6 s.
