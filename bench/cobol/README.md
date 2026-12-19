# COBOL vs BinX: mainframe records

The job COBOL is still used for every night: read a large file of fixed-size mainframe records and total them. The same job is written in GnuCOBOL; in BinX with the [`cobol` package](https://github.com/binx-packages/cobol); in Rust and Java, today's usual replacements for COBOL; and in C as a floor. All run on the same machine and the same file.

## The data

`make_data.py` writes the file as an IBM mainframe would: 100-byte records with no line breaks, text in EBCDIC (code page 037), balances as packed decimals, counts as big-endian binary numbers. The copybook:

```
       01  CUSTOMER-RECORD.
           05  CUST-ID        PIC X(10).                  EBCDIC, "CUST123456"
           05  BALANCE        PIC S9(13)V99 COMP-3.       8 bytes, packed, in cents
           05  TX-COUNT       PIC S9(9)   COMP.           4 bytes, big-endian
           05  REC-TYPE       PIC X.                      "A" or "B" (EBCDIC C1, C2)
           05  PAYLOAD        PIC X(77).                  space-padded text
```

The records come from a 10 MB pool of random records written again and again, rotated each time, so the right totals are known without reading the file back. They're written next to it, in `<file>.expected.json`, for checking every program.

```sh
python3 make_data.py                   # 2 GiB, 21,495,685 records: cobol_benchmark.dat
```

## The programs

Each one prints the number of records, the sum of the balances in cents, how many are negative, the sum of the transaction counts, and how many records are of type A and of type B.

| Program | File | Build |
|---|---|---|
| GnuCOBOL 3.2 | `totals.cbl` | `cobc -x -O2 totals.cbl -o totals_cobol` |
| BinX with the `cobol` package | `bench/totals.bx` in [binx-packages/cobol](https://github.com/binx-packages/cobol) | `binx build totals.bx -o totals_binx` (add `--unchecked` for that row) |
| BinX, tuned | `bench/totals_tuned.bx` in the `cobol` package | `binx build totals_tuned.bx -o totals_tuned` |
| Rust 1.100 | `totals.rs`, `totals_threads.rs` | `rustc -C opt-level=3 totals.rs -o totals_rs` |
| Java 21 (OpenJDK) | `Totals.java` | `javac Totals.java`, run with `java Totals` |
| C | `totals.c` | `cc -O2 totals.c -o totals_c` |

The BinX program reads the record layout from the copybook (`cobol.copybook`), finds its fields by name, reads the file 10,000 records at a time (`file.read_block`) and decodes each record with `cobol.packed` and `cobol.binary`. Bad packed data would stop it with a message, as it stops a mainframe, and integer overflow and bounds are checked as usual.

## Results

Apple M1, macOS, the file in the disk cache, best of 3 runs (the single-core table measured again on December 16, 2026). All six print the same totals, equal to the expected ones.

| Program | Time | CPU: user + system | Peak memory |
|---|---|---|---|
| GnuCOBOL 3.2 (`-O2`) | 10.90 s | 3.12 + 7.66 s | 2.7 MB |
| **BinX + `cobol` package** (every check on) | **0.28 s** | 0.15 + 0.13 s | 2.9 MB |
| **BinX, tuned** (`@unchecked(overflow)` on one function; bounds checked) | **0.24 s** | 0.11 + 0.12 s | 2.9 MB |
| BinX `--unchecked` | 0.27 s | 0.14 + 0.13 s | 2.9 MB |
| Rust | 0.24 s | 0.11 + 0.13 s | 2.5 MB |
| Java 21 | 0.47 s | 0.32 + 0.15 s | 39.2 MB |
| C, by hand | 0.26 s | 0.13 + 0.12 s | 2.3 MB |

In processor cycles, the steadiest measure: Rust 0.761 G, BinX tuned 0.775 G (2% behind; an earlier run measured both at 0.776 G), C 0.82 G, BinX with every check on 0.89 G. Both BinX programs read the file with `for rec in b.records(100)` ([records](../../docs/language.md#fixed-size-records-for-rec-in-brecordssize)): each record is read in place, and the reads are proven inside it before the loop, as Rust's `chunks_exact(100)` does.

**On all 8 cores** (`totals_cores.bx` in the `cobol` package, `totals_threads.rs`): the file is split into one part per core, each part totalled by a process (BinX) or a thread (Rust) of its own, and the parts' totals added.

| Program | Time | CPU: user + system | Peak memory |
|---|---|---|---|
| **BinX + `cobol`, all cores** | **0.09 s** | 0.31 + 0.25 s | 4.3 MB |
| BinX `--unchecked`, all cores | 0.08 s | 0.19 + 0.25 s | 4.2 MB |
| Rust, all cores (threads) | 0.07 s | 0.18 + 0.27 s | 2.6 MB |

**BinX is 38 times faster than GnuCOBOL** on this job, with every safety check on, and a program that reads like the COBOL one: fields by name, from the copybook. GnuCOBOL spends most of its time in the operating system (8 of its 11 seconds), reading one record at a time; BinX and C read 1 MB at a time.

**Against C**, BinX takes 8% longer with every check on (each read is checked against its record's size, and the totals for overflow), and the tuned version is faster than C (0.775 G cycles against 0.82 G). BinX uses 0.6 MB more memory (its runtime: the scheduler and worker threads).

**The tuned version** (`totals_tuned.bx`) does what the Rust program does, one visible setting at a time: the field positions are written in the code, as in Rust and C, and the loop's function has `@unchecked(overflow)`, as Rust's release builds have no overflow checks. Bounds stay checked, as in Rust, and as in Rust they're proven before the loop instead of tested on every read: `for rec in b.records(100)` reads each record in place, and `rec.int32_be(18)` inside a 100-byte record is proven safe once, as `chunks_exact(100)` lets Rust's compiler prove. It ties Rust's time (0.24 s each); in processor cycles it measured 0.776 G for both in one run, and 0.775 G against Rust's 0.761 G (2% behind) in another. Before records, the same loop written with `while at + size <= b.len()` got the same proof but cost 0.81 G: LLVM arranged the decoding less well when the record's start was a running offset instead of a record number times its size.

How it got there (it took 0.52 s and 4.8 MB at first). Each change came from comparing with what C and Rust do:

- **C reuses one buffer.** `file.read_block` now refills the block it handed out last time when the program no longer holds it, and reads straight into it: no 1 MB allocation and copy per block.
- **C knows the field is 8 bytes, so its compiler sees the number can't overflow.** `cobol.packed` now loops a fixed 9 times at most (skipping the pairs past the field's size), which lets LLVM prove the same thing for any size read from the copybook: the overflow checks on the digits are gone, and every other check stays.
- **Rust reads a 4-byte big-endian number with one load and one byte swap.** BinX read it one byte at a time; `b.int32_be(at)` and its siblings now compile to the same two instructions, and `cobol.binary` uses them: 0.37 s to 0.33 s.
- **Rust proves every read inside a record safe** (`chunks_exact`). BinX now does the same for `while at + size <= b.len() { ... at += size }`: one test before the loop, then no check per read, including the reads inside `cobol.packed` once it's inlined. The tuned version went from 0.14 s to 0.12 s of CPU.
- **A counter set just before a loop now belongs to the loop** when nothing after it uses it, so LLVM sees `at` start at 0 instead of a number passed in.
- **Rust reads a record as a slice of the buffer, without copying it** (`chunks_exact`). BinX's `for rec in b.records(100)` does the same: the default went from 0.32 s to 0.28 s, and the tuned version tied Rust.
- **A loop's values were kept until the next pass overwrote them**, so two 1 MB blocks were alive at once. BinX now lets go of a block's variables when the block ends.

**Against Rust**, the fastest here: Rust's release build doesn't check for overflow (a total that overflowed would silently wrap around), and `chunks_exact(100)` with fixed field positions lets its compiler drop the bounds checks. BinX's default checks both, which costs it 0.04 s of CPU on 2 GB; the tuned version, which makes Rust's choice for overflow and keeps bounds checked, ties it. **Java** is in between in speed, but needs 13 times the memory, most of it for its virtual machine.

**Memory-mapping the file** instead of reading it was tried, in C: 0.30 s against 0.26 s, and 2 GB of memory in use, since every mapped page counts. Copying 1 MB at a time is cheaper on macOS than the 131,000 page faults a mapping causes, so BinX keeps reading.

What this doesn't measure: IBM's own Enterprise COBOL on a mainframe is much faster than GnuCOBOL. This benchmark compares what runs on the same machine. BinX's point is to read the mainframe's files as they are, on any Linux or macOS server, with modern code.

## Running it

```sh
python3 make_data.py --out /tmp/cobol_benchmark.dat
cobc -x -O2 totals.cbl -o /tmp/totals_cobol
cc -O2 totals.c -o /tmp/totals_c
(cd path/to/binx-packages/cobol/bench && binx build totals.bx -o /tmp/totals_binx)
for p in totals_cobol totals_binx totals_c; do /usr/bin/time -l /tmp/$p /tmp/cobol_benchmark.dat; done
cat /tmp/cobol_benchmark.dat.expected.json
```
