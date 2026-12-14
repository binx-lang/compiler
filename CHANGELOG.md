# Changelog

What changed in BinX, newest first. BinX hasn't had a numbered release yet: everything so far is part of the first development version, **0.1.0-dev**. Every item links to what it is, in the docs.

## 0.1.0-dev (in development, macOS and Linux on 64-bit ARM)

### Website and tooling

- **Curly braces instead of `end`**, as in PHP, C, Rust and Go: `fn main() {` ... `}`, `if x > 3 {` ... `} else {` ... `}`, `match v {` ... `}`, `type User {` ... `}`. Parentheses around conditions are optional, and there are still no semicolons. Every example, the standard library, the docs, the formatter and the playground use the new syntax; `end` is no longer a keyword. `binx fmt` keeps a block's `{` on the line that opens it and writes `} else {`, moving a `{` or `else` written on its own line up.
- **Fixed:** a function whose last statement was an `if`/`else` with a `return` in every branch crashed the compiler when it went through LLVM.
- **`binx test --coverage`**, as in PestPHP: which lines of your code the tests ran, file by file, with the lines that never ran; `--min 80` fails the run below 80%. See [Testing](docs/testing.md#coverage).
- **`binx test`**: a built-in test runner. Tests are functions named `test_...` in files ending in `_test.bx`. Each runs as its own program, in parallel, with a time limit, so a crash or an endless loop fails only its own test. `--filter` picks tests by name. See [Testing](docs/testing.md).
- **Contributing rules and CI**: every change comes with a test and must keep the whole suite passing; GitHub runs it on macOS and Linux for every pull request ([CONTRIBUTING.md](CONTRIBUTING.md)).
- **One main repository**: the compiler, standard library and documentation now live together in `binx`, with a new README.

- **Math examples in the playground**: 500 digits of pi, the Mandelbrot set, a year on each planet from Newton's law of gravity, primes below 3 million, the longest Collatz chain, and perfect and amicable numbers. After a run, the playground shows how long the browser's interpreter took next to the time the native build takes (20 to 130 times faster).
- `BINX_CLANG` chooses the compiler for the LLVM code, for trying newer LLVM versions.
- **Science examples and page**: DNA basics, k-mer quality control, sequence alignment, an epidemic model, Monte Carlo and the Game of Life, each checked by the test suite, shown with its real output on the website's Science page and runnable in the playground.
- **`binx fmt` refuses code that doesn't parse**, instead of re-indenting a half-written program.
- The test suite now also runs every example through the playground's interpreter and checks that it gives the same output as native code.
- **The website**, with the documentation, roadmap, changelog, ideas, packages and security pages, a ⌘K command palette, light and dark themes, and a cat logo that plays.
- **The playground**: write, check and run BinX in the browser. The checker, formatter and an interpreter (with processes and channels) are the compiler's own code compiled to WebAssembly.
- **One repository per part**: the language (compiler, standard library and docs together, in `binx`), the website, editor support and the package index each have their own.
- `binx interp file.bx` runs a program with the playground's interpreter.

- **`binx fmt`**: a code formatter. It normalizes indentation and spacing, keeps your line breaks and comments, and verifies that the formatted file is still the same program. `--check` shows the changes as a diff. See [cli.md](docs/cli.md#binx-fmt).
- **Unused imports and variables are compile errors**, as in Go. `binx check --fix` shows a red/green diff of what it would remove and asks before changing anything. See [cli.md](docs/cli.md#binx-check).
- **New operators**: `/=`, `%=`, and `i++` / `i--` as statements.
- Full documentation in `docs/`.

### Performance

- **A small-block memory allocator.** Strings, Decimals, structs, list headers and new process stacks (up to 256 bytes) now come from per-thread pools instead of `malloc`: a few instructions to allocate or free, no lock. Run a program with `BINX_SYSTEM_MALLOC=1` to use `malloc` again, for memory tools like macOS's `leaks` (see [development.md](docs/development.md#memory-leak-checks)).
- **Everyday Decimals allocate nothing.** A Decimal with up to about 16 digits (any amount of money below 720 trillion with cents) now lives inside the value itself; bigger ones still go to memory, with the same results. The money benchmark (5 million invoice lines with Quebec tax) went from 0.95 s to 0.23 s: Rust's rust_decimal takes 0.22 s, Go's shopspring/decimal 1.54 s. Decimal's internal 128-bit divisions were also replaced by table lookups and 64-bit arithmetic.
- **Index checks in loops cover strides and fixed indexes**: `let c = 6 * j` then `s[c + 3]`, or `s[b + 5]` with `b` fixed during the loop, are now checked once before the loop too, at the smallest and largest offset of each index.
- **List lengths known at compile time**: when every call passes a list literal (or a `let` bound to one) to a parameter, the function uses its length as a constant, like Rust's fixed-size arrays.
- **Benchmarks for Float, Decimal and Map** against C, Rust and Go: `bench/compute/nbody`, `money` and `maps` (with a hand-written C hash map), plus `money_lib/` with rust_decimal and shopspring/decimal.
- **Faster HTTP.** The `http` library now checks the request headers and finds `Content-Length` and `Connection` in one pass instead of four, and finds line ends with a faster search. Handling one request (parsing, your handler, JSON, building the response) went from 0.94 µs to 0.38 µs; under load the server uses about 25% less of its own CPU per request. Responses are byte-for-byte the same as before, checked on 15 normal and malformed requests.
- **`http.respond_to(raw, handler)`**: the response your handler gives to one raw request, without a network. Useful for testing handlers, and it works in the browser playground too.
- **Less kernel work per request.** Sockets are registered for "writable" events only when a write actually has to wait, instead of up front. Before, every reply triggered an extra kernel event.
- **Index checks in loops are done once, before the loop.** For `for j in 0..n` reading or writing `xs[j]` or `xs[base + j]`, BinX checks that the whole range fits the list before the loop starts, then runs it without per-item index checks. This is safe because a BinX list can't change length behind the loop. If the check fails, the normal loop runs, so errors stop at the same place as before. Default (checked) matrix multiplication: 1.80 s → 1.25 s, tying Rust built with its overflow checks on (1.22 s).
- **Matrix multiplication ties Rust and C** (600×600, `--unchecked`: 0.71 s, Rust 0.71 s, C 0.70 s). ARM's vector unit can't multiply 64-bit integers, but Apple's LLVM vectorizes such loops anyway, which is slower than plain code. BinX now marks those loops to be unrolled four ways instead, the choice Rust's newer LLVM makes.
- **Lists filled by a loop get their room in one go**: a `for` loop that pushes one item per pass reserves space for all of them first, instead of doubling the list as it grows. Less copying and less memory: the 600×600 matrix benchmark went from 21 MB to 13 MB.
- **Constants through `let`**: `let n = 600` followed by `matmul(a, b, n)` now passes the constant into `matmul`, as a literal argument already did. Matrix multiplication (600×600) went from 0.87 s to 0.74 s with `--unchecked` (Rust: 0.70 s) and from 2.82 s to 1.8 s with checks on.
- **Range analysis for `/` and `%`**: the compiler works out when both sides can never be negative and divides unsigned, so `% 65536` becomes a bit mask. K-mer counting now ties Rust (0.26 s) with every safety check on. Overflow checks make the proof possible, so here the checked build is faster than `--unchecked`.
- **Constant parameters**: when every call passes the same number (`count(reads, 8)`), the LLVM back end builds the function with that number in it, so a `% size` becomes a bit mask, as in C and Rust after inlining. K-mer counting went from 0.84 s to 0.41 s (0.36 s `--unchecked`, tying C). See `bench/science/`.
- **LLVM back end** for functions that only compute (numbers, true/false and lists of them): the same optimizer as C and Rust, with every safety check kept. With `--unchecked`, BinX ties C on fib, sieve and matrix multiplication.
- **`--no-preempt`**: turns off time slicing between processes for batch jobs.
- **`--unchecked`**: builds your code without integer-overflow and list-bounds checks (the standard library keeps them). See [security.md](docs/security.md).
- Faster scheduler: no false sharing between CPU cores, short work steals, constant-time channel wake-ups. A million processes now take 0.95 s and 323 MB.
- Smaller, faster code: variables and temporaries in CPU registers, list lengths kept in registers inside loops, copy-on-write checks moved out of loops, bounds checks skipped where they can't fail.

### Language and runtime

- **`panic`, `assert` and `assert_eq`**: stop with a message saying what went wrong and where. `assert_eq` shows both values (`got 114.98, expected 100.00`). They work anywhere, not just in tests, and a plain-message `assert` in a fast compute function keeps its full speed. See [built-in functions](docs/language.md#built-in-functions).
- **Linux** on 64-bit ARM (Raspberry Pi, AWS Graviton and other ARM servers): the runtime uses epoll where macOS uses kqueue, and the compiler writes ELF assembly. The whole test suite passes on Linux, with clang (compute functions through LLVM) and without it (BinX's own back end). In Docker on a MacBook, the JSON server handled about 390,000 requests per second with 2,000 connections, and a million processes peaked at 353 MB. [Getting started](docs/getting-started.md)
- **Fixed**: `json.decode` left a missing optional field uninitialized instead of `none`. macOS happened to hand out zeroed memory; on Linux the previous decode's values showed through.
- **Packages**: `binx init`, `binx add github.com/acme/money@1.2.0`, `binx remove`, `binx update`, with `binx.json` and `binx.lock`, like Composer. Packages come from any git repository (or a local folder), versions are git tags, shared dependencies get the highest minimum version asked for, and the lock pins each package's commit with a SHA-256 checksum, so builds are reproducible and a moved tag or changed cache is caught. Packages can't declare `extern` functions, their own modules can't clash with yours, and their unused code never fails your build. [Packages](docs/packages.md)
- **`Map[K, V]`**: keys (`Int` or `String`) to values, in insertion order, like PHP arrays with keys. `{"Montreal": 1_762_949}`, `m[k]` gives an optional (`none` when missing), `m[k] = v`, `len`, `has`, `remove`, `keys`, `values`; JSON objects both ways. Keys are hashed with a random seed per run, so a client can't send keys chosen to slow lookups down. Checked against Python's `dict` on 24,000 random operations, with no memory leaks. On the new map benchmark (1 million `Int` keys and 10 million lookups, then 200,000 `String` keys): BinX 0.25 s, Rust 0.39 s, Go 0.49 s, Python 3.40 s; BinX uses the least memory. Rust's default hash (SipHash) is stronger than BinX's but slower; with a faster third-party hasher, Rust would close much of that gap. [Maps](docs/language.md#maps)
- **Strings inside interpolation**: `"{ages["Ana"] ?? 0}"` now works; before, an interpolated expression couldn't contain a string.
- **Empty literals inside literals** take the declared type: `var groups: Map[String, List[Int]] = {"even": []}`.
- **Fix: very large functions failed to build.** In a function of tens of thousands of lines, the jumps to error checks at its end were out of range for the assembler. They now use long jumps when needed.

- **`Decimal`**: exact base-10 numbers for money. `0.1 + 0.2` is exactly `0.3`; `+ - *` are exact and `/` keeps 38 significant digits; a result that doesn't fit stops the program instead of being shortened. Rounding to n places (`round`, `round_even`, `trunc`, `floor`, `ceil`), JSON that keeps every decimal place (`19.90`), and literals read exactly where a Decimal is expected (`price * 1.05`). Checked against exact arithmetic on 9,000 random operations; 10 million multiply-adds take 0.58 s, three times faster than Python's `decimal`. [Decimal](docs/language.md#decimal)
- **Number literals in lists** take the item type wanted: `let prices: List[Decimal] = [9.99, 100]`, `let xs: List[Float] = [1, 2.5]`.
- **`Float`**: 64-bit floating-point numbers (`3.14`, `2e9`, `1.5e-7`) with `+ - * /`, comparisons, `print`, interpolation, lists, optionals, fields, channels and JSON. Methods `round`, `floor`, `ceil`, `trunc`, `abs`, `sqrt`, `min`, `max`, `is_nan`, `fixed(n)` and `to_int`; `Int.to_float()` and `String.to_float()`. `Int` and `Float` never mix silently, but a whole number written in the code is accepted where a `Float` is expected (`half(3)`). A Float prints as the shortest text that reads back as the same number, identically in compiled programs and in the playground (checked on a million random numbers). [Numbers](docs/language.md#numbers)
- **The `math` module**: `sin`, `cos`, `tan`, `asin`, `acos`, `atan`, `atan2`, `exp`, `ln`, `log10`, `log2`, `pow`, and `pi()`, `tau()`, `e()`. [math](docs/stdlib.md#math)
- **Float runs at C speed**: compute-only functions using `Float` and `List[Float]` (and `math` functions) go through LLVM. A sum of 200 million terms takes 0.19 s, the same as C, and the n-body simulation is within 10% of C. Results are the same bit for bit in every build mode and in the playground, because BinX never lets the compiler reorder or fuse Float operations (C does by default, so its last digits can differ).
- **Crash isolation**: a panic stops only the process it happens in, frees everything it held and closes its sockets; the rest of the program goes on, as in Erlang.
- **`json.decode`**: read JSON into your own types. PHP-style single-quoted strings (`'...'`) with no interpolation.
- **`http` and `json` modules**: an HTTP server where each connection is its own process, and JSON encoding generated at compile time for each type. Functions can be passed as values.
- **Lightweight processes**: `spawn`, channels, an M:N scheduler with work stealing across all cores, stacks that start at 256 bytes and grow, timers, and deadlock detection.
- **Modules and a standard library**: `import`, the `net` module (TCP), string methods, and method-style calls (`conn.write("hi")`).
- **Data**: your own types, lists, `for` loops, optionals (`T?`) with `match` and `??`, string interpolation, and automatic memory management by reference counting.
- **Core**: functions, `Int` / `Bool` / `String`, `let` / `var`, `if` / `while`, type checking, overflow checks, and native ARM64 executables.
