---
name: binx-tuning
description: Choose BinX build profiles, modes, per-function settings and binx.json settings for speed, memory and safety (profiles safe/go/rust/c, @checked, @unchecked, --no-preempt, --unchecked, --like-c, --system-libc, @inline, +%, process memory limits). Use when a BinX program needs to be faster or smaller, when comparing BinX with C, Rust or Go, or when deciding how to build and deploy a .bx program.
---

# Tuning BinX

The rule: **start with the default, measure, and change one thing, in one place.** The default build is checked (overflow, indexes, time slices) and is already within a few percent of C on most code. Every setting that removes a check is printed with each build, so nothing is turned off unnoticed.

## Profiles: one language's trade-offs in one word

`"build": {"profile": "rust"}` in `binx.json` (or `binx build --profile rust`) turns off, in the project's own code, what that language's fast build turns off. The standard library and packages keep every check.

| Profile | Copies | Overflow | Indexes | Time slices | Use for |
|---|---|---|---|---|---|
| `safe` (default) | Zig ReleaseSafe | stops | checked | on | anything facing outside input: servers, APIs, tools |
| `go` | Go | wraps | checked | on | services whose numbers can't realistically overflow |
| `rust` | Rust `--release` | wraps | checked | off | batch jobs, number crunching on own data |
| `c` | C `-O2` | wraps | **unchecked** | off | trusted, measured hot code only |

- Put `@checked` on functions that handle money or outside input: they stay fully checked under any profile.
- `--profile` on the command line wins over binx.json; `--strict` turns every check back on.
- `c` equals `--unchecked --no-preempt` for your own code; packages keep every check. Most profiles gain little on typical code, because the compiler already proves most checks unnecessary. Measure before choosing one; on a web server none is faster than `safe`.
- A profile copies **how the code is built**, not a speed: the processor gets the same checks (or the same missing ones) as that language's compiler emits. Never promise "Rust speed": say "the checks Rust's release build makes", and measure.
- When a user asks for "Rust speed" or "Go-like behavior", suggest the matching profile and say what it gives up, rather than a list of flags.
- `binx init` writes `"build": {"profile": "safe"}` into new projects: change that value instead of adding flags.

## Pick the build mode by what the program does

| The program | Build | Why |
|---|---|---|
| A web server, API, worker, command-line tool, anything facing input from outside | `binx build app.bx` (the default) | Every overflow and bad index stops with a clear message; no process can freeze the others. Servers spend their time in the OS: unchecked builds measured no faster. |
| A batch job: a report, a data conversion, a simulation | `binx build --no-preempt app.bx` | Still fully checked; long loops skip the time-slice test. Never for servers: one slow request could hold its thread. |
| Trusted number crunching on your own data (matrices, physics, images, DNA) | `@unchecked(overflow)` on the hot function first; `--unchecked` for the whole program only to experiment | Up to about 2x on integer math over lists. An overflow then gives a wrong number silently. |
| Benchmarks, offline math on trusted data | `--unchecked --no-preempt` | The closest to C; it ties C on the compute benchmarks. |
| Experiments only | `--like-c` | Experimental: overflow is undefined as in C, one fixed 8 MB stack per process. Measures the same as `--unchecked --no-preempt` today. |

**Never** use `--unchecked`, `--like-c` or `@unchecked` on code that parses input from the network or from users.

## Measured: what the flags gain

Seconds on Apple Silicon (`bench/compute/run.sh` in the compiler repository runs them):

| Benchmark | Default | `--unchecked --no-preempt` | C `-O2` |
|---|---|---|---|
| matmul 600x600 (integer math on list items) | 1.20 | 0.70 | 0.70 |
| fib(40) (many small calls) | 0.36 | 0.32 | 0.31 |
| sieve, primes, maps (memory, division) | same | same | slower on maps |
| n-body (Float math) | **0.65** | 0.68 | 0.97 |

So: big gains only for arithmetic on list items in tight loops; nothing for memory-bound, division-bound or I/O-bound code; and sometimes the checked build is *faster*, because the compiler proves facts the optimizer then uses.

## Settings on one function (preferred over flags)

```binx
@unchecked(overflow)                 // overflow wraps here; indexes still checked
fn checksum(data: Bytes) -> Int {
  var sum = 0
  for i in 0..data.len() {
    sum = sum * 31 + data.byte(i)
  }
  sum
}

@inline
fn digit(x: Int) -> Int {
  (x >> 4) * 10 + (x & 15)
}

fn fnv1a(text: String) -> Int {
  var h = 1469598103934665603
  for i in 0..text.len() {
    h = (h ^ text.byte(i)) *% 1099511628211    // wraps on purpose: correct for a hash
  }
  h
}

fn main() {
  print(checksum("Montreal".to_bytes()))
  print(digit(0x42))
  print(fnv1a("Quebec"))
}
```

| Setting | Use it for | Costs |
|---|---|---|
| `@unchecked(overflow)` | Hot integer loops: decoding records, hashing, matrix math | A wrong number instead of a stop |
| `@unchecked(bounds)` | A hot loop whose indexes the compiler can't prove safe (rarely worth it: most are proven already) | A bad index reads or writes outside the list |
| `@unchecked` | Both, after measuring | Both |
| `+%` `-%` `*%` | Hashes, checksums, random generators: wrapping is the meaning | Nothing: they're correct there |
| `@inline` / `@noinline` / `@cold` | A small helper in a hot loop / a big one that shouldn't be / error paths | Nothing |

- `binx test` runs code with `@unchecked` twice, with checks on and off, and fails a test whose result differs. `--strict` turns every `@unchecked` back on for an audit.
- A package's `@unchecked` is ignored unless `binx.json` allows it: `"build": {"allow_unchecked": ["cobol"]}`.

## Memory: limits per process and shared

```json
{
  "name": "shop",
  "processes": {"memory": {"each": "256 MB", "together": "2 GB"}}
}
```

- `each`: every process but `main` is stopped if it holds more (reason `it used more than 256 MB, its memory limit`); a supervisor restarts it.
- `together`: one limit the processes share; when the group goes over, the one holding the most is stopped (usually the leak).
- Both are checked; whichever is reached first applies. In code: `process.limit_memory("256 MB")`, `process.share_memory("2 GB")`.
- A job that would take every core: `process.share_cores(4)` limits the running process and the ones it starts from now on; `"processes": {"cores": 4}` limits the whole program. `os.cores()` gives the limit.
- Cost: `each` nothing measurable; `together` about 2% on a million-process benchmark, nothing on a web server.
- `channel(1000)` bounds a queue so a slow reader can't pile up messages: prefer it to a plain `channel()` between a fast producer and a slow consumer.

## Big files and many cores

- Read files in blocks or lines (`fs.open(path)?`, then `f.read_line()?`, or `read_block`) instead of `fs.read` of a whole multi-GB file.
- Fixed-width records: `for rec in b.records(100)` with `rec.int32_be(18)` reads fields without copies.
- Split a big file across cores: `os.cores()` processes, each reading its own range with `file.seek`, results sent back over a channel.

## Deploying

- `binx build` gives one self-contained file. On Linux it includes the C library (static, about 820 KB for a web server; runs on Alpine and `scratch`). `--system-libc` makes it smaller (about 170 KB) and gets the system's security updates, but it won't start where glibc is missing.
- `BINX_WORKERS=n` sets the number of worker threads (default: one per core).

## How to tune, step by step

1. Build with the default and measure the real workload (`time`, or `/usr/bin/time -l` for memory).
2. Find the hot function (a profiler, or timing parts of the program).
3. Try one setting on that one function; measure again. Keep it only if it helps.
4. Run `binx test`: it compares results with and without the unchecked setting.
5. Report both rows when comparing with other languages: the default build and the tuned one.

The full details, with every flag and the comparison with C, Rust, Zig and Go: `references/cli.md` of the `binx` skill (sections "Profiles", "Which mode to use" and "Fine-tuning"), `references/settings.md` for every setting in one place, and `references/concurrency.md` for memory limits.
