# Measuring speed

BinX is fast by default. When a part of your program isn't fast enough, don't guess: measure, find the slow part, change it, and measure again. BinX has the tools for each step built in.

| Question | Tool |
|---|---|
| How fast is this function? Did my change make it faster? | [`binx bench`](#how-fast-is-it-binx-bench) |
| Where does my program spend its time and memory? | [`binx profile`](#where-does-the-time-go-binx-profile) |
| Can I trade some safety checks for speed? | [Speed settings](#speed-settings) |

## How fast is it: `binx bench`

Write a `bench_...` function next to your tests and run `binx bench`:

```
// report_test.bx
import report

fn bench_parse_a_line() -> Int {
  let row = report.parse("Montreal,2026-12-18,149.99")
  row.city.len()
}
```

```
$ binx bench
report_test.bx
  parse a line    212.4 ns/call  ±1%    1,176,000 calls
```

Run it again after a change, and each line says how it moved: `(last time 240.1 ns: 12% faster)`. Return a result of the work (here, a length) so the compiler can't skip it. Everything else, from how it measures to how to read `±`, is in [Benchmarks](testing.md#benchmarks-binx-bench).

## Where does the time go: `binx profile`

`binx profile` runs your program as `binx run` does, watches where it spends its time and where it allocates memory, then prints a summary and opens a flame graph in your browser:

```
$ binx profile report.bx sales.csv
binx: profiling report.bx (Ctrl-C ends a server and shows the profile)

Time: 1,204 samples, about 1.20 s of CPU
     own   with calls   function
   38.1%       38.1%   report.parse
   21.4%       21.4%   [runtime] str_join
   12.9%       71.2%   report.load
    ...
Your functions, with what they call:
   92.6%   report.load
   71.2%   report.parse_all
Memory allocated: about 1.2 GB (where: the first of your functions in the call)
     1.1 GB   91.3%   report.parse
Flame graph: /Users/you/.binx/profiles/report-1797607487.html (opened in your browser)
```

How to read it:

- **own** is time spent in the function itself. **with calls** adds everything it called. A function with a large *own* time is where to look first; a large *with calls* and small *own* means the time is in what it calls.
- **`[runtime]`** is BinX's own work done for your code: joining strings (`str_join`), making lists, allocating memory (`alloc`, `free`). A lot of it usually points at the function above it, which you'll see in the flame graph. **`[system]`** is the operating system's code (writing to the screen, reading files).
- **Memory allocated** adds up what each of your functions asked for, even if it was freed right after. Allocating less (reusing a list, building a string once) is often the easiest speed-up.

**The flame graph** is a single file you can keep or send. Each bar is a function, and below it what it called; a bar's width is its share of the time. Click a bar to zoom in, the top bar to zoom out, and switch to **Memory allocated** for the same view of memory. Your functions are orange, the runtime's and the system's grey.

**Profiling a server:** start it with `binx profile server.bx`, send it real traffic (with `wrk`, `hey`, or your app), then press Ctrl-C: the server stops and the profile appears.

**In other tools: `--pprof`.** `binx profile --pprof cpu.pb app.bx` also writes the profile in pprof's format, the one Go uses, which most profiling tools read: `go tool pprof`, Pyroscope, Grafana, Datadog, Polar Signals, and speedscope. It holds both views, CPU time (the default) and memory allocated:

```
$ binx profile --pprof cpu.pb report.bx sales.csv
...
pprof: cpu.pb (go tool pprof -http=: cpu.pb)

$ go tool pprof -top cpu.pb                         # CPU time, function by function
$ go tool pprof -sample_index=alloc_space -top cpu.pb   # memory allocated
$ go tool pprof -http=: cpu.pb                      # the same in a browser, with a flame graph
```

Functions are named as in the summary (`fib`, `[runtime] alloc`); pprof shows no file and line yet.

- Options: `--no-open` writes the flame graph without opening a browser (it's done anyway on a server over SSH). Speed flags work as with `binx run`: `binx profile --unchecked app.bx`.
- Flame graphs are kept in `~/.binx/profiles` (or `BINX_HOME/profiles`), never in your project. Delete them whenever you like.
- A program that runs for less than a few milliseconds gives too few samples to say much: give it more work, or profile a benchmark's code in a loop.

How it works: 1000 times per second of CPU the program is paused for an instant, and binx notes which function it was in and which functions called it (every BinX function keeps a *frame pointer*, a link to its caller, so this is quick). Allocations are sampled every 64 KB. On Linux a timer signal does the pausing; on macOS, whose timer signals are too coarse, a thread of its own does, as macOS's own profilers do. Afterwards the addresses become names using the program's symbol table. Profiling costs a few percent of speed; the program's results are the same.

## Loops that only calculate

The fastest loops use only numbers (`Int`, `Float`, `Bool`, `Decimal`), lists of `Int`, `Float`, `Bool` or `Byte`, and the bytes of a text (`text.byte(i)`). BinX gives those to LLVM, the optimizer that C and Rust use too. Any other loop goes through BinX's own code generator, which is good but simpler.

When much of the time goes into a loop of the second kind, `binx profile` names it, with the first thing in it that keeps it out:

```
Loops that could be faster, and what keeps them from the fastest code:
  total, shop.bx:8: `lines`
```

Here `lines` is a list of a type of yours:

```binx
type Line {
  cents: Int
  count: Int
}

fn total(lines: List[Line]) -> Int {
  var sum = 0
  for i in 0..lines.len() {
    sum += lines[i].cents * lines[i].count
  }
  sum
}
```

With one list per number, `fn total(cents: List[Int], counts: List[Int])`, the same loop takes a quarter of the processor's time (about 2.5 cycles an item instead of 10, on an Apple M1). That makes the code harder to read, so do it only for the few loops where the profile says that the time goes. Often there's something simpler to move out of the loop: a `print`, or a `return` from the middle of it.

A loop that builds texts or fills Maps isn't made faster this way: its time is in `[runtime]`, and it's only named when at least 5% of the program's time is in the function's own code.

## On Linux, install clang

BinX compiles number-heavy code with clang (version 15 or newer). Every Mac with the developer tools has one; on Linux, `sudo apt install clang`. Without it the program works the same but those parts run slower. [More about it](faq.md#does-binx-use-llvm-do-i-need-to-install-it).

## Speed settings

When the profile shows the time goes into arithmetic or list indexing in a hot loop, the checks BinX does there (overflow, index bounds) may be what's left to remove. Turn them off **only where it matters**, and measure: `binx bench` and `binx bench --unchecked` side by side show what you'd gain.

- On one function: `@unchecked` ([Settings on a function](language.md#settings-on-a-function-inline-unchecked-)).
- For a whole build: `--unchecked`, or a profile in `binx.json` (`"go"`, `"rust"`, `"c"`).

What each one gives up, and when it's worth it, is on [Every setting](settings.md) and [Safety and security](security.md). `binx test` runs your tests both ways when one is on, so a test that only passes because a check is off shows up.
