# Testing

BinX has a test runner built in: `binx test`. There's nothing to install, no test classes and nothing to register. Write functions whose names start with `test_` in files ending in `_test.bx`, and run them.

```
// money.bx
fn with_taxes(amount: Decimal) -> Decimal {
  (amount * 1.14975).round(2)     // Quebec: GST 5% + QST 9.975%
}

fn split(total: Decimal, people: Int) -> Decimal {
  (total / people.to_decimal()).round(2)
}
```

```
// money_test.bx
import money

fn test_taxes_are_rounded_to_the_cent() {
  assert_eq(money.with_taxes(10.00), 11.50)
}

fn test_poutine_for_three() {
  assert_eq(money.split(36.00, 3), 12.00)
}

fn test_taxes_never_make_a_bill_cheaper() {
  let bill = money.with_taxes(100.00)
  assert(bill >= 100.00, "a bill of 100.00 came to {bill} with taxes")
}
```

```
$ binx test
money_test.bx
  ✓ taxes are rounded to the cent  4.2 ms
  ✓ poutine for three  4.4 ms
  ✓ taxes never make a bill cheaper  4.1 ms
3 passed (612 ms)
```

## Writing tests

- **Test files** end in `_test.bx`, usually next to the file they test (`money_test.bx` beside `money.bx`). They import what they test like any other file.
- **Tests** are functions named `test_...` that take nothing and return nothing, or `!` (see below). The name is the label: `test_poutine_for_three` shows as "poutine for three".
- **Other functions** in a test file are ordinary helpers you can call from tests.
- **A test passes** if it finishes. It fails if what it calls ends the program (`os.exit`, also with 0: the lines after it never ran), if an `assert` or `assert_eq` fails, if it panics for any other reason (a bad list index, an overflow, a division by zero), or if it runs longer than the time limit.
- **Test files are never part of your program.** `binx build` only reads the files your program imports, so test code never ends up in the executable.
- **A test file has no `fn main()`.** `binx test` adds one that runs the tests.

## Checking results

| | Fails with |
|---|---|
| `assert(condition)` | `assertion failed (at money_test.bx:12)` |
| `assert(condition, "message")` | Your message. It can use `{...}` like any string: `"a bill of 100.00 came to {bill}"` |
| `assert_eq(actual, expected)` | `assert_eq failed: got 114.98, expected 100.00 (at money_test.bx:4)` |
| `panic("message")` | Your message. Use it in your own code too, for situations that should never happen. |

**A test that can fail.** Write a test `-> !` and the code inside it can call functions that can fail without handling each failure: the first one that happens fails the test, with its message. It's the shortest way to test code that talks to a database, a file or the network:

```
fn test_an_order_is_saved() -> ! {
  let db = postgres.connect(TEST_DB)
  db.exec("insert into orders (city) values ($1)", ["Montreal"])

  let row = db.one("select count(*) as n from orders", [])
  assert_eq(row.int("n") ?? 0, 1)
}
```

```
  ✗ an order is saved
      the test returned a failure: postgres: relation "orders" does not exist (at character 13 of the SQL) [42P01]
```

The message is the failure's own, without a source line: the failure was made where it happened, not in the test.

`assert_eq` compares with `==`, so it works with numbers, text, lists, Maps, enums and your own types, and it evaluates each side once. Write the value you got first and the value you expected second, so the message reads the right way round.

**Compare whole values.** One `assert_eq` on a list or a type checks every item and every field, and its message shows both sides whole:

```
import order.{Line, parse}

fn test_the_lines_of_an_order() {
  let order = parse("latte 5.25, croissant 7.25")
  assert_eq(order.lines, [Line("latte", 5.25), Line("croissant", 7.50)])
}
```

```
  ✗ the lines of an order
      panic: assert_eq failed: got [
        order.Line { item: "latte", price: 5.25 },
        order.Line { item: "croissant", price: 7.25 },
      ], expected [
        order.Line { item: "latte", price: 5.25 },
        order.Line { item: "croissant", price: 7.50 },
      ] (at order_test.bx:5)
```

A value longer than 80 columns gets one line per item, and a [`#[Sensitive]`](attributes.md) field shows as `[hidden]`. `assert_eq(names, [])` checks for an empty list. An optional is compared as it is, with a value, `none` or another optional: `assert_eq(names.first(), "Ana")`, `assert_eq(find(7), none)`.

`assert`, `assert_eq` and `panic` aren't only for tests. They work in any BinX program, and a failure stops only the process it happens in, like any other panic. An `assert` with a plain message inside a fast number-crunching function costs one comparison: the function keeps its full speed.

### Testing that code stops: `// test-panic:`

Code that must refuse bad input with a panic (a packed decimal with a digit that isn't 0-9, a negative size) needs tests too. Put `// test-panic:` (or `# test-panic:`) and part of the expected message on the line just above the test:

```
// test-panic: bad packed decimal: a digit isn't 0-9
fn test_packed_stops_on_a_bad_digit() {
  print(cobol.packed([0x1A, 0x3C].to_bytes(), 0, 2))
}
```

The test passes only if it stops with a panic whose message contains that text. If it finishes normally, or stops with another message, it fails and says so. The lines it ran count for `--coverage`, including the `panic` itself, so a package can reach 100%.

## Running tests

```sh
binx test                      # every *_test.bx in this folder and below
binx test money_test.bx        # one file
binx test src/billing          # one folder
binx test --filter taxes       # tests (or files) whose name contains "taxes"
binx test --timeout 30s        # allow 30 s per test instead of 10
binx test --memory "8 GB"      # allow 8 GB per test (from the start: a quarter of the machine's memory)
binx test --unchecked          # run the tests with and without the checks, and compare
binx test --coverage           # also show which lines of your code the tests ran
binx test --min 80             # fail if the tests run less than 80% of your code
binx test --seeds 1000         # try 1,000 orders of your processes, to find a race
binx test --seed 42            # replay one of them exactly
```

The output lists each file, then each test with a ✓ or ✗ and how long it took. A failed test shows what it printed and the error, with the line it happened on. The exit status is 0 when every test passes and 1 otherwise, so `binx test` works as a CI step as it is.

## Races: `--seeds` and `--seed`

Processes run in an order that changes from run to run. Most of the time that doesn't matter; when it does, you have a race: a test that passes 99 times and fails the 100th, on a CI machine, and never on yours. `binx test --seeds N` hunts for those, and `binx test --seed N` replays one exactly.

A seed is a number that decides every choice the scheduler makes: which waiting process runs next, and whether a process steps aside after it sends, receives or starts another. The same seed makes the same choices every time, so a failure found with seed 17 happens again with seed 17, as many times as you need to understand it.

Here's a classic one. A counter lives in one process; clients read it, then write it back plus one:

```binx
// new is -1 to read, or the value to write.
type Ask {
  new: Int
  reply: Channel[Int]
}

fn counter(inbox: Channel[Ask]) {
  var n = 0
  for ask in inbox {
    if ask.new >= 0 {
      n = ask.new
    }
    ask.reply.send(n)
  }
}

fn client(inbox: Channel[Ask], done: Channel[Int]) {
  let reply: Channel[Int] = channel()
  inbox.send(Ask(-1, reply))            // read the value
  let seen = reply.receive() ?? 0
  inbox.send(Ask(seen + 1, reply))      // write it back, plus one
  done.send(reply.receive() ?? 0)
}

fn test_two_clients_count_two() {
  let inbox: Channel[Ask] = channel()
  let done: Channel[Int] = channel()
  spawn counter(inbox)
  spawn client(inbox, done)
  spawn client(inbox, done)
  let a = done.receive() ?? 0
  let b = done.receive() ?? 0
  assert_eq(if a > b { a } else { b }, 2)
}
```

Two clients can both read 0 and both write 1. A plain `binx test` passes on some runs and fails on others, and tells you nothing you can repeat. With seeds:

```
$ binx test --seeds 200
counter_test.bx
  ✗ two clients count two
      panic: assert_eq failed: got 1, expected 2 (at counter_test.bx:33)
      failed with --seed 3: replay it exactly with `binx test --seed 3`
```

`--seeds 200` runs each test with seeds 1 to 200 and stops at the first that fails. `--seed 3` then fails every time, so you can add a `print`, fix the code (here: one message that adds one, instead of a read and a write), and check the fix against the very order that broke it. Then run `--seeds` again with a larger number.

**What a seed controls, and what it doesn't:**

| Under a seed | |
|---|---|
| Which process runs next | Chosen by the seed |
| A process stepping aside after a send, a receive or a `spawn` | Chosen by the seed |
| The clock (`time.now()`, `time.now_ms()`) | Virtual: starts at 2027-01-01 00:00 UTC and only moves when the program runs, so dates in a test are the same every time |
| `time.sleep`, `receive_within`, time limits | Take no real time: when every process is waiting, the clock jumps to the next one. A 10-minute timeout is tested in a millisecond |
| Random numbers: `math.random`, and in tests `crypto.random_bytes` | From the seed, so ids and random pauses are the same every time. `BINX_SEED` doesn't change the keys and tokens of a program that isn't a test |
| Worker threads | One |
| The program's connections to itself (`net.listen`, then `net.connect("localhost", ...)`) | **Simulated** in memory, by the seed, and with `--faults` it delays, splits, drops and refuses on purpose. See [Network failures you can replay](network-faults.md) |
| Connections to other hosts (a database, an API) | **Real**: only as repeatable as the server. While a process waits on one, real time passes, so a time limit can't run out before the network answers |
| A process computing without sending or receiving | Interrupted after a fixed amount of work (100,000 function calls and loop turns), not after 10 ms of real time: the same place every run, however busy the machine is. The virtual clock moves 10 ms per interruption, and the timers due by then go off |

Without `--seed` or `--seeds`, nothing changes: tests run on every core with the real clock. The same works for any program: `BINX_SEED=3 ./app` runs it the way seed 3 does (see [the environment variables](cli.md#environment-variables-for-compiled-programs)). It's for finding and replaying bugs, not for production: a seeded program runs on one thread.

**In CI**, `binx test --seeds 100` on every push and a larger number nightly is a good habit for code with several processes talking to each other. For code that talks over the network, add `--faults all`: see [Network failures you can replay](network-faults.md).

## Sanitizers: checking the C runtime

Your BinX code can't misuse memory: every index is checked, and memory is freed for you. The runtime under it (the scheduler, channels, the allocator, the network) is C, and C can. `--sanitize` builds that runtime with the C compiler's sanitizers, which check every memory access and every thread as your tests run:

```sh
binx test --sanitize address      # reading or writing memory it shouldn't, using memory after freeing it
binx test --sanitize thread       # two threads touching the same memory without synchronization
binx test --sanitize undefined    # C's undefined behavior (overflow in C code, misaligned reads...)
binx test --sanitize owner        # a value touched by a process it doesn't belong to
```

A problem stops the program with the C compiler's report: what went wrong, where, and the stacks of the threads involved. `run` and `build` take the same flag. The build says it's on, under `settings:`, and the program carries it (`binx report ./app`), because a sanitized program is slower and bigger: it's for testing, never for shipping.

**`owner` is BinX's own**, and works on every system. Each value belongs to one process, and one core at a time has a process's values in its hands: that's why BinX can count who uses a value without locks. When a mistake in the runtime breaks that, a count is one off, and the program crashes much later, somewhere else, now and then. With `--sanitize owner`, every value knows which process it belongs to, and the first touch by another one stops the program, every time:

```
owner: process 12 touched a list that belongs to process 7
  This is a mistake in BinX's runtime, not in your program. Please report it:
  https://github.com/binx-lang/compiler/issues
```

It also sees a value used or freed after it was freed. What it doesn't see: what compiled code writes into a list or a type that one process holds alone. Programs run about three times slower with it. `--sanitize address,owner` does both at once.

**When it's worth it:** in CI, for code that pushes the runtime hard: many processes, channels between them, and the bare-metal mode where BinX's own checks are off. BinX runs its own tests under all of them on Linux, which is how the scheduler's last data races were found and fixed.

**Where they run:**

| | Linux | macOS |
|---|---|---|
| `owner` | ✅ | ✅ |
| `undefined` | ✅ | ✅ |
| `address` | ✅ | ✅ with Homebrew's LLVM (`brew install llvm`), or Xcode 16. Xcode's clang 17 on macOS 27 can't: its sanitizers freeze or crash at start, for any C program. Xcode 16's ThreadSanitizer (GitHub's macOS runners) reports one write race, at a single instruction in the scheduler's loop, on a global it can't name; ThreadSanitizer on Linux (GCC and clang) and Homebrew's LLVM 23 on macOS find nothing there, so BinX's CI checks macOS with Homebrew's LLVM, and the report stays open until it's explained |
| `thread` | ✅; in Docker, start the container with `--security-opt seccomp=unconfined`; on Ubuntu 24.04, `sudo sysctl vm.mmap_rnd_bits=28` first | Same as `address` |

The other three come from the C compiler on the computer. BinX first tries it on an empty C program: where that fails or freezes, it takes another one that works (Homebrew's, or `/usr/bin/clang` on Linux) and says so, or tells what to install. `CC=/path/to/clang` names one yourself. That's also why the program is built for that computer only: `--sanitize` with `--target` is refused. On Linux, a sanitized program uses the system's C library instead of a built-in one, as with `--system-libc`, because the sanitizer replaces parts of it. `address` and `thread` can't be in one program: run them one after the other.

## Coverage

`--coverage` shows how much of your code the tests ran, file by file, with the lines that never ran:

```
$ binx test --coverage
shapes_test.bx
  ✓ area  4.6 ms
  ✓ square  4.5 ms

Coverage
  money.bx    100.0%
  shapes.bx    66.7%  not run: 3, 12
  Total        75.0%
```

- **What counts:** every statement of your own code, by line. Test files, the standard library and downloaded packages don't count.
- **A file that no test imports counts too:** none of its lines ran, so it shows 0%. Left out of the total: programs (files with a `main`, which no test can import; they're named below it), and the folders `tests`, `examples`, `bench`, `tools` and `interop`, and any folder with a `binx.json` of its own, which is another project. With `--filter`, or when you name a test file, only what those tests import is shown.
- **`--min 80`** fails the run (exit status 1) when the total is below 80%, even if every test passed. Put it in CI to keep coverage from slipping. It turns `--coverage` on by itself.
- **Speed:** a coverage build marks each statement as it runs and takes every function through BinX's own back end, so tests run a little slower than usual. Normal builds don't change at all.

## Recording what the program does: `--record`

`binx test --record` writes down which servers your tests connect to, which files they read and write, which variables they ask for and which programs they start, for your code and for each package, in `binx.behaviour`. A program you build then tells you when it does anything else: [how, step by step](security-guide.md#9-hold-it-to-what-it-does).

## Benchmarks: `binx bench`

A benchmark answers "how fast is this?". Write a function named `bench_...` next to your tests (in a `*_test.bx` file), or in its own `*_bench.bx` file, and run `binx bench`. It's BinX's `go test -bench` or `cargo bench`.

```
// money_test.bx
import money

fn bench_split_bill() -> Int {
  money.split(1000.00, 3).to_int() ?? 0
}

fn bench_sum_to_1000() -> Int {
  var sum = 0
  for i in 0..1000 {
    sum += i
  }
  sum
}
```

```
$ binx bench
money_test.bx
  split bill     86.4 ns/call  ±1%    2,893,200 calls
  sum to 1000   333.8 ns/call  ±0%    661,730 calls
```

Change your code and run it again, and each line says how it moved since the last run:

```
  sum to 1000   298.1 ns/call  ±1%    743,900 calls  (last time 333.8 ns: 11% faster)
```

- **A benchmark** takes nothing and returns nothing or an `Int`. **Return a result from the work** (a count, a sum, a length): a fast compiler drops work whose result nobody uses, and then you'd be timing nothing. The returned number is kept where the compiler can't see it's unused.
- **How it's measured:** binx finds how many calls take about 25 ms, then times 10 batches of that many and shows the middle one, per call. `±` is how far the batches were from each other: a large one (over 10%) means something else was using the computer, so run it again.
- **"No real change"** means the difference is within that spread (or under 3%), so it's noise, not your change.
- **Built like `binx build`**, so the numbers are what your program will get. Add a speed setting to time that build: `binx bench --unchecked`, or a profile in `binx.json`. Each build's results are kept apart, so `--unchecked` is compared with the last `--unchecked` run.
- **One at a time:** benchmarks never run in parallel, so they don't slow each other down. Close other heavy programs for steady numbers.
- **Options:** `--filter text` runs only benchmarks or files whose name contains it; `--no-save` doesn't keep this run's results.
- **The last results** are kept in `~/.binx/cache/bench` (or `BINX_HOME/cache/bench`), never in your project.
- `binx test` ignores `bench_` functions, and `binx bench` ignores `test_` ones.

## How it works

- **Each test runs as its own program, in its own process.** A test that crashes, panics or never ends fails on its own; it can't stop or slow down the others, or leave anything behind for the next test.
- **Tests run in parallel**, one per CPU core, so the whole suite takes about as long as the slowest few tests.
- **Each test file is compiled once,** with a `fn main()` added at its end that runs the test it's asked for. Line numbers in messages are the ones in your file.
- **Time limit:** a test still running after 10 seconds is stopped and reported as failed. Change it with `--timeout 30s` or `--timeout 2m`.
- **Memory limit:** `binx test` looks at how much memory the machine has (or the container it runs in). A test that takes more than a quarter of it is stopped and reported as failed, and all the tests that run at the same time may take half. Without this, a test that fills a list without end takes the whole computer with it: a Mac with 16 GB froze that way. `--memory "8 GB"` gives each test more, `--memory none` takes the limit away. What counts is the test's own program, C code included, and not other programs that it starts.
- **Nothing is left running:** the programs that a test started end with it, also when it forgot to stop them or ran out of time. And if `binx test` itself is stopped, even by `kill -9`, the test it was running ends too. The same goes for `binx run`, `bench`, `watch` and `profile`.

Folders named `target`, `node_modules` and `vendor` (the copies of packages), hidden folders, and links to folders are skipped when looking for test files.
