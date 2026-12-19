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
- **A test passes** if it finishes. It fails if an `assert` or `assert_eq` fails, if it panics for any other reason (a bad list index, an overflow, a division by zero), or if it runs longer than the time limit.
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

The message is the failure's own, without a source line: the failure was made where it happened, not in the test. Rust tests do the same with `-> Result`.

`assert_eq` compares with `==`, so it works with `Int`, `Float`, `Decimal`, `Bool` and `String` values, and it evaluates each side once. Write the value you got first and the value you expected second, so the message reads the right way round.

`assert`, `assert_eq` and `panic` aren't only for tests. They work in any BinX program, and a failure stops only the process it happens in, like any other panic. An `assert` with a plain message inside a fast number-crunching function costs one comparison: the function keeps its full speed.

### Testing that code stops: `// test-panic:`

Code that must refuse bad input with a panic (a packed decimal with a digit that isn't 0-9, a negative size) needs tests too. Put `// test-panic:` (or `# test-panic:`) and part of the expected message on the line just above the test:

```
// test-panic: bad packed decimal: a digit isn't 0-9
fn test_packed_stops_on_a_bad_digit() {
  print(cobol.packed(bytes([0x1A, 0x3C]), 0, 2))
}
```

The test passes only if it stops with a panic whose message contains that text. If it finishes normally, or stops with another message, it fails and says so. The lines it ran count for `--coverage`, including the `panic` itself, so a package can reach 100%.

## Running tests

```sh
binx test                      # every *_test.bx in this folder and below
binx test money_test.bx        # one file
binx test src/billing          # one folder
binx test --filter taxes       # tests (or files) whose name contains "taxes"
binx test --timeout 30         # allow 30 s per test instead of 10
binx test --unchecked          # run the tests the way --unchecked builds run
binx test --coverage           # also show which lines of your code the tests ran
binx test --min 80             # fail if the tests run less than 80% of your code
```

The output lists each file, then each test with a ✓ or ✗ and how long it took. A failed test shows what it printed and the error, with the line it happened on. The exit status is 0 when every test passes and 1 otherwise, so `binx test` works as a CI step as it is.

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
- **`--min 80`** fails the run (exit status 1) when the total is below 80%, even if every test passed. Put it in CI to keep coverage from slipping. It turns `--coverage` on by itself.
- **Speed:** a coverage build marks each statement as it runs and takes every function through BinX's own back end, so tests run a little slower than usual. Normal builds don't change at all.

## Benchmarks: `binx bench`

A benchmark answers "how fast is this?". Write a function named `bench_...` next to your tests (in a `*_test.bx` file), or in its own `*_bench.bx` file, and run `binx bench`. It's BinX's `go test -bench` or `cargo bench`.

```
// money_test.bx
import money

fn bench_split_bill() -> Int {
  let parts = money.split(1000.00, 3)
  parts.len()
}

fn bench_sum_to_1000() -> Int {
  money.sum_to(1000)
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
- **Time limit:** a test still running after 10 seconds is stopped and reported as failed. Change it with `--timeout`.

Folders named `target` and `node_modules`, and hidden folders, are skipped when looking for test files.
