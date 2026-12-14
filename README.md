# BinX

A simple, safe, fast programming language that compiles to native code.

- **Simple**: reads almost like English, blocks close with `end`, types are inferred, no `$` and no semicolons.
- **Safe**: no null, no implicit type conversions, immutable by default, overflow and division by zero are caught, and no manual memory management.
- **Fast and lean**: native machine code, no garbage collector and no VM, with a tiny runtime.
- **Massively concurrent** (planned): millions of lightweight processes, in the spirit of Go and Erlang/Elixir.

```
fn fib(n: Int) -> Int
  if n < 2
    n
  else
    fib(n - 1) + fib(n - 2)
  end
end

fn main()
  print("fib(35) = ", fib(35))
end
```

**Documentation:** [docs/](docs/README.md): [getting started](docs/getting-started.md), [language reference](docs/language.md), [standard library](docs/stdlib.md), [concurrency](docs/concurrency.md), [safety and security](docs/security.md), [command line](docs/cli.md), [developing BinX](docs/development.md), [what BinX is good for](docs/use-cases.md).

## Usage

```sh
cargo build --release
./target/release/binx run   examples/tour.bx                       # compile and run
./target/release/binx build examples/fib.bx -o fib [--emit-asm]    # native executable
./target/release/binx check examples/tour.bx                       # type-check only
./target/release/binx check --fix examples/tour.bx                 # remove unused imports/variables (shows a diff, asks first)
./target/release/binx fmt examples                                 # format .bx files
./target/release/binx build --unchecked bench/compute/sieve.bx     # no overflow/bounds checks
./target/release/binx build --no-preempt bench/compute/sieve.bx    # no time slicing (batch jobs)
```

`--no-preempt` turns off time slicing between processes, as in Rust's tokio: slightly faster long computations, but a busy process can delay others on its thread. See [docs/cli.md](docs/cli.md).

`--unchecked` (for `build` and `run`) leaves the integer-overflow and list-bounds checks out of **your** code, for C speed. Overflow then wraps around (`Int.MAX + 1` becomes `Int.MIN`), and a bad index reads or writes outside the list: memory corruption, exactly as in C. Use it only for code you trust and have tested with checks on. The standard library (`http`, `json`, `net`, `time`) keeps every check, so a server built this way still parses untrusted requests safely. Division by zero, string slicing and stack overflow stay checked too, since they cost almost nothing.

Requirements: macOS on Apple Silicon (arm64), Rust, and the system `cc` from the Xcode Command Line Tools.

## How it works

```
source.bx → lexer → parser → type checker → ARM64 assembly → cc (assemble + link with runtime.c) → executable
```

| File | Role |
|---|---|
| `src/lexer.rs` | Turns text into tokens. A newline ends a statement unless the line ends with an operator or is inside parentheses. |
| `src/parser.rs` | Recursive descent parser that builds the AST (`src/ast.rs`). |
| `src/check.rs` | Type checker: inference, mutability, "every path returns" and no implicit conversions. |
| `src/codegen.rs` | Emits AArch64 assembly: overflow, division and bounds checks, plus reference counting. |
| `runtime/runtime.c` | Small runtime: memory (reference counts, copy-on-write), strings, lists, networking, printing and panics. |
| `std/*.bx` | The standard library, written in BinX and built into the compiler. |
| `tests/examples.rs` | `cargo test`: runs every `examples/*.bx` and compares the output with `examples/*.out`. |

## Language

```
type User
  name: String
  age: Int
  tags: List[String]
end

fn find(users: List[User], name: String) -> User?
  for u in users
    if u.name == name
      return u
    end
  end
  none
end

fn main()
  var users = [User(name: "Ana", age: 31, tags: ["admin"])]
  users.push(User("Rui", 17, []))

  match find(users, "Rui")
    some(u) -> print("{u.name} is {u.age}")
    none -> print("not found")
  end
end
```

| Feature | Syntax |
|---|---|
| Functions | `fn name(a: Int, b: Int) -> Int` ... `end`. The last expression is the result. |
| Variables | `let x = 1` (immutable), `var y = 2` (mutable), `y += 1`, `y /= 2`, `y++`, `y--`. Unused variables and imports are compile errors, as in Go; `binx check --fix` removes them. |
| Types | `Int` (64-bit, overflow-checked), `Bool`, `String`, `List[T]`, optionals `T?`, and your own `type`s |
| Your own types | `type User` + `name: String` lines + `end`; create with `User(name: "Ana")` or `User("Ana")` |
| Lists | `[1, 2, 3]`, `xs[0]` (bounds-checked), `xs.len()`, `xs.push(4)` |
| Strings | `"Hello, {name}!"` interpolation; `'...'` literal strings as in PHP (no interpolation, only `\'` and `\\` escapes; handy for JSON: `'{"age": 31}'`); `a + b`, `==`, and the methods `len` (bytes), `starts_with`, `ends_with`, `contains`, `find` (→ `Int?`), `slice(a, b)`, `split(sep)`, `trim`, `lower`, `upper`, `replace(a, b)`, `to_int` (→ `Int?`) |
| Optionals | `none`; a `T` converts to `T?` automatically; unwrap with `match` or `x ?? default` |
| Control flow | `if` / `else if` / `else` / `end` (also an expression), `while`, `for x in list`, `for i in 0..10`, `break`, `continue`, `return` |
| match | `match value`, then arms, then one `end`. An arm is `pattern -> statement`, or `pattern ->` followed by lines up to the next arm. Patterns: `some(x)`, `none`, numbers, strings, `true`/`false`, `_`. Must handle every case. |
| Modules | `import net` (standard library) or `import shapes` (loads `shapes.bx` next to your file). Use them as `shapes.square(5)` or `shapes.Rect(...)`. |
| Method calls | `x.f(a)` calls `f(x, a)`, looking first in the module that defines `x`'s type: `conn.write("hi")`, `rect.area()` |
| Operators | `+ - * / %`, `== != < <= > >=`, `and or not`, `??` |
| Output | `print(a, b, ...)` prints the values joined together, then a newline |
| Processes | `spawn f(a, b)` runs `f` as a lightweight process. Arguments are copied, so processes never share data. |
| Functions as values | Pass a function by name: `http.serve(8080, route)`. Its type is written `fn(Int, String) -> Bool`. Call it like any function: `handler(req)`. |
| JSON | A parameter of type `Json` accepts any value (Int, Bool, String, lists, optionals, your own types) and receives its JSON text. The compiler generates each type's encoding at compile time. |
| Channels | `let ch: Channel[Int] = channel()`, `ch.send(x)` (never blocks), `ch.receive() -> Int?` (waits; `none` once closed and empty), `ch.close()`, `for x in ch` |
| Comments | `# like this` |

### Standard library

| Module | What |
|---|---|
| `net` | TCP: `net.listen(port) -> Listener?`, `listener.accept() -> Conn?`, `conn.read() -> String?`, `conn.write(s) -> Bool`, `conn.close()`. Calls that would block park only the calling process. |
| `http` | HTTP/1.1 server: `http.serve(port, handler)` with `fn handler(req: http.Request) -> http.Response`; responses `http.json(value)`, `http.text(s)`, `http.html(s)`, then `.status(404)` or `.with_header(name, value)`; `req.method`, `req.path`, `req.query`, `req.body`, `req.header("name") -> String?`. One process per connection, keep-alive, pipelining, size limits (431/413), malformed requests answered with 400. |
| `json` | `json.encode(value) -> String` for any encodable value; `none` becomes `null`. `json.decode(text)` reads JSON into the type it is assigned to: `let user: User? = json.decode(req.body)`. It gives `none` for anything that isn't valid JSON of that shape (missing fields, wrong types, fractions for an Int, numbers too big, trailing text, nesting deeper than 200). Unknown keys are ignored and missing optional fields become `none`. Example: `examples/servers/users_api.bx`. |
| `time` | `time.now_ms() -> Int`, `time.sleep(ms)`, which parks only the calling process |

The standard library is written in BinX (`std/`). Only standard-library modules may declare `extern fn`, which calls into the small C runtime, and an `extern fn` can only be called inside the module that declares it. Your own code can't reach raw system calls or pointers, only the safe wrappers.

### Values, memory and safety

- **Everything is a value.** `var b = a` followed by `b.age = 5` never changes `a`. Copies are cheap: they share memory until one side changes (copy-on-write).
- **Automatic memory without a garbage collector.** Heap values are reference counted and freed the moment they're no longer used. Value semantics make reference cycles, and therefore leaks, impossible. Every example passes macOS's `leaks` checker.
- **No null.** Only `T?` can be `none`, and the compiler refuses to read a field of a `T?` before you check it.
- **Runtime checks.** Overflow, division by zero, out-of-bounds indexes, bad string slices and runaway recursion cause a `panic: ... (at file.bx:N)` instead of continuing with wrong data. `--unchecked` turns the overflow and bounds checks off in your own code (see Usage).
- **Crash isolation, as in Erlang.** A panic stops only the process it happens in. The runtime releases everything that process held (the compiler emits a table of where each function keeps its references) and closes the sockets it was using; the rest of the program goes on. A web server whose handler crashes on one request keeps serving every other request, with no memory leaked (`examples/crash.bx`). A panic in `main` still ends the program with exit status 101.

## Status

| Plain computation, M1 Mac (`bench/compute`, best of 5) | fib(40) | primes below 3M | sieve to 20M, 10× | matmul 300×300, 5× |
|---|---|---|---|---|
| C (`cc -O2`) | 0.31 s | 0.26 s | 0.70 s | 0.04 s |
| Rust (release) | 0.31 s | 0.27 s | 0.70 s | 0.04 s |
| Rust (release + overflow checks) | 0.40 s | 0.28 s | 0.71 s | 0.07 s |
| Go | 0.35 s | 0.22 s | 0.71 s | 0.09 s |
| BinX milestone 1 | 0.90 s | – | – | – |
| **BinX now** | **0.36 s** | 0.29 s | 0.74 s | 0.18 s |
| **BinX `--unchecked`** | **0.31 s** | 0.29 s | **0.68 s** | 0.05 s |
| **BinX `--unchecked --no-preempt`** | **0.31 s** | 0.28 s | **0.61 s** | **0.04 s** |

Functions that only compute go through LLVM, the optimizer behind C's clang and Rust, with every safety check kept. With checks on, BinX beats Rust-with-checks on fib, is within 5% on primes and sieve, and is still 2.5× behind on matmul, where Rust removes more bounds checks. With `--unchecked` it ties C on fib, sieve and matmul, and with `--no-preempt` as well it beats C on sieve. Primes stays 5–10% behind C. Binaries are about 35 KB, and memory use matches C. A stress test that creates and frees 6 million objects peaks at 1.8 MB of RAM.

**Concurrency** (`bench/compare`: the same programs in each language, all run natively on the same M1 Mac, medians of interleaved rounds):

| 1,000,000 processes alive at once | Total time | Peak memory |
|---|---|---|
| **BinX** | **0.95 s** | **323 MB** |
| Rust + tokio (stackless tasks) | 1.05 s | 501 MB |
| Go 1.25 (goroutines) | 2.15 s | 2.6 GB |
| Erlang/OTP 29 | 2.50 s | 2.4 GB |
| Elixir 1.20 | 2.92 s | 2.5 GB |

| JSON server, one process per connection | req/s (100 conns) | req/s (2,000 conns) | Memory at 2,000 conns |
|---|---|---|---|
| **BinX** (`std/http`: full request parsing) | **133,200** | **128,600** | **5 MB** |
| Rust + tokio, minimal hand-written HTTP | 117,800 | 114,900 | 34 MB |
| Go, minimal hand-written HTTP | 104,800 | 102,300 | 189 MB |
| Go, `net/http` | 96,300 | 93,800 | 76 MB |
| Erlang/OTP 29 | 93,900 | 86,200 | 154 MB |
| Elixir 1.20 | 93,600 | 86,500 | 170 MB |

BinX is now ahead of all five on every concurrency measure: the fastest web server of the six, using about 7× less memory than Rust, and a million processes in less time and memory than Rust, without `async`/`await`. A BinX process starts with a 256-byte stack that grows when needed, and the process record itself is 72 bytes. See `bench/compare/README.md` for the method and caveats.

## Roadmap

1. ~~Core: functions, Int/Bool/String, let/var, if/while, type checking, native ARM64 binaries~~ ✅
2. ~~Data: string interpolation, `type` structs, lists, `for`, optionals (`T?`) with `match` and `??`, automatic memory~~ ✅
3. ~~System access: modules and `import`, a standard library in BinX over a small C layer, `net` (TCP), string methods~~ ✅
4. ~~Processes: `spawn`, channels, an M:N scheduler with work stealing, growable stacks (256 bytes to start), per-thread kqueue I/O and timers, deadlock detection~~ ✅
5. ~~Standard library: `http` server and `json` encoding (generated at compile time per type), functions as values~~ ✅
6. ~~JSON web server example built on `http`/`json`, benchmarked against Go, Rust, Erlang and Elixir~~ ✅ (`examples/servers/hello_json.bx`, `bench/compare`)
7. **Optimizing backend** (in progress): done so far: Int/Bool variables and temporaries in registers (up to 17 in loops that call nothing), Go-style preemption with no counters, inline fast paths for lists and copy-on-write, copy-on-write checks hoisted out of loops, list lengths and items in registers inside loops, loop-invariant products computed once (overflow still reported where it happens), `xs[i] = xs[i] + v` in one step, no bounds check on `xs[i]` in `for i in 0..xs.len()`, no zero check for divisors known to be positive. An LLVM back end for functions that only compute (numbers, true/false and lists of them), keeping BinX's own back end for processes ✅. Next: structs and strings in LLVM functions, and more checks proven unnecessary from conditions.
8. **Stackless processes**: when the compiler can prove how much memory a process needs, it compiles it into a compact state object instead of giving it a stack, with no `async`/`await` in your code. Goal: match or beat Rust's memory per process.
9. ~~**Crash isolation**: a panic stops only its own process (as in Erlang), so one bad request can't take a server down~~ ✅
10. ~~`json.decode`: reading JSON into your own types, for request bodies~~ ✅ (`examples/servers/users_api.bx`: about 120k POST requests/s, 3 MB)
11. ~~**Tooling**: `binx fmt` (formatter), unused imports and variables as compile errors (as in Go), and `binx check --fix` to remove them with a GitHub-style diff, after asking~~ ✅
12. **Package manager** (planned, like PHP's Composer): share and reuse BinX libraries. Planned design:
    - `binx.json` in a project lists its dependencies; `binx.lock` pins exact versions and checksums, so every build gets the same code.
    - `binx add github.com/someone/money@1.2` adds one, `binx update` moves to newer compatible versions, `binx remove` drops one. Packages come straight from git repositories (as in Go), so there's no central server to run at first.
    - `import money` works the same as for the standard library or your own files. As now, only the code a program actually calls ends up in its executable.
    - Safety: packages can't declare `extern` functions (only the standard library can), so a package can't reach the operating system except through the standard library's safe APIs. Checksums in `binx.lock` catch a package whose code changed under the same version.
    - **Principle: the language stays small; specialized tools are packages.** The language and standard library provide general building blocks that packages can't build themselves (numbers, `Bytes`, `Map`, files, parallelism, system access). Anything domain-specific (DNA and bioinformatics, database drivers, payment providers, image formats) lives in packages you import only when you need them. Packages compile together with your program, so they run at full native speed, and their unused parts are left out of the binary. Packages maintained by the BinX project (like `binx/dna`) can offer trusted versions of the most-wanted ones, as Go does with `golang.org/x`.
13. **More of the language through LLVM**: structs and strings in compute functions; more checks proven unnecessary.
14. **Self-hosting** (long term): BinX's compiler written in BinX. Needs enums with data, `Map`, and file and process access in the standard library first.

**Production readiness: the path to running systems at Erlang's scale** (as at WhatsApp or Discord):

15. **Linux** (epoll instead of kqueue, x86-64 and arm64) and **TLS/HTTPS**. Most servers run Linux, so this comes first.
16. **Supervisors, links and monitors**, as in Erlang/OTP: a process can watch another and learn when it dies, and supervisors restart crashed processes automatically, in trees with restart strategies ("let it crash, and heal"). Builds on the crash isolation that already exists.
17. **Distribution**: processes on different machines send each other messages as if they were local, with node discovery and failure detection.
18. **Hot code reloading**: deploy new code to a running server without dropping its connections.
19. **Observability**: inspect a live system: process counts, mailboxes, memory per process, tracing of messages and calls, metrics export.

**Science and data work** (for example DNA sequencing and analysis). These are the general building blocks; the DNA-specific parts (FASTQ/FASTA reading, 2-bit base packing, k-mers, alignment) belong in a `dna` package built on them:

20. **Numbers**: `Float` (64-bit floating point, with math functions) for science, and an exact `Decimal` for money and business: base-10 math with up to 38 digits as in COBOL (`0.1 + 0.2` is exactly `0.3`), `+ - * /` working directly, rounding always explicit (`x.round(2, half_even)`), and overflow stopping with an error rather than silently losing digits. Precision comes from the type, never from a mode that would change what `+` means elsewhere in the program.
    - Built on it, a **`cobol` package** (not part of the language) would make BinX a modern replacement for COBOL: fixed-width record layouts like COBOL copybooks, packed decimal (COMP-3) and EBCDIC conversion to read mainframe data files as they are, `PIC`-style number formatting, interest and day-count calculations, and report generation.
21. **Files and streams**: read and write files, including multi-gigabyte ones, line by line or in chunks, plus gzip (sequencing data ships as `.fastq.gz`).
22. **Compact data**: a `Bytes` type and `List[Byte]`, so data like DNA bases (A, C, G, T) is stored one byte or less per item; `Map` (dictionaries) for counting and lookups.
23. **Data parallelism**: split one big computation across all CPU cores in one line (a parallel `map`/`for` built on processes), and SIMD vector instructions for loops over numbers.

**Memory** (BinX frees memory by reference counting: no garbage collector, no pauses, nothing to free by hand):

24. **Fewer reference-count updates**: the compiler skips counting wherever it can prove it isn't needed (a function that only reads a value doesn't touch its count), as Swift and Lean do. Same code, same safety, less work.
25. **Per-process "free everything at the end" memory** (an experiment): a short-lived process, like one web request, allocates without counting and drops all its memory at once when it ends, like PHP after each request. Chosen per process (marked by you, or picked by the compiler when it can prove the process ends soon), never for a whole program, because a long-lived process would never give memory back.
26. **Shared read-only data between processes** (see below): today a value sent to another process is copied, which keeps processes isolated. Large data that never changes (a 3 GB genome index, a big lookup table) should instead be shared by every process without copying, with its count updated safely across threads, as Erlang does for large binaries.

**Hardware and IoT** (devices, sensors, microcontrollers):

27. **Bits and fixed-size numbers**: bit operators (`&`, `|`, `^`, `~`, `<<`, `>>`), `UInt8`/`UInt16`/`UInt32`/`UInt64` and `Int8`/`Int16`/`Int32`, and hex and binary literals (`0x4002_0014`, `0b1010`). Hardware registers are made of bits; these are needed before anything else.
28. **`unsafe` blocks for direct memory access**, as in Rust, but kept rare and visible:
    - Reading and writing memory addresses (`mem.read32(addr)`, `mem.write32(addr, value)`, always "volatile" so the compiler never skips or reorders them, plus memory barriers) is only allowed inside `unsafe` ... `end`.
    - Your own code may use `unsafe`; a package may only if your `binx.json` allows that package by name. `binx check` lists every `unsafe` block in the program, so you always know where the risky code is.
    - There's no "address of this variable" operator, even in `unsafe`: process stacks move as they grow, so an address of a BinX value would go stale. `mem` works on hardware addresses, and on buffers from `mem.pinned(size)`, which never move (for hardware that reads memory directly, like DMA).
    - The intended use is small driver packages that wrap the raw access in safe functions, so application code never needs `unsafe` at all.
29. **Linux devices first**: BinX on Linux for ARM (Raspberry Pi, IoT gateways, industrial PCs), with standard-library access to GPIO pins, I2C, SPI and serial ports. This needs no `unsafe` (Linux exposes the hardware safely) and arrives with Linux support (item 15).
30. **Microcontrollers without an operating system** (ARM Cortex-M, RISC-V, ESP32), compiled through LLVM: a small runtime with a single-core scheduler driven by hardware timers; hardware interrupts delivered as messages to processes (a button press arrives like any other message); process stack sizes worked out at compile time instead of growing (see item 8); and an optional no-heap mode for the smallest chips. Each sensor or task is its own process, with crash isolation.
31. **Hardware packages**: safe APIs over the raw registers (`board.led.on()`, `sensor.temperature()`), generated from the chip makers' description files (SVD), so most hardware code is ordinary, safe BinX.

### Concurrency design

```
fn handle(conn: Connection)
  conn.json(Hello(message: "Hello, world!", version: 1))
end

fn main()
  for conn in http.listen(8080)
    spawn handle(conn)        # one lightweight process per connection
  end
end
```

- **Isolated processes**, as in Erlang: each process owns its data, and processes talk through channels. `spawn` arguments and channel messages are copied, so there's no shared mutable memory, and data races and locks don't exist in BinX code. A process's own memory is only ever touched by one thread at a time, so reference counting needs no atomic operations. Channels themselves are the only shared objects, and they use atomic counts.
- **Small growable stacks**, as in Go: each process starts with a 256-byte stack, which grows when needed. Function prologues include a 2-instruction stack check. BinX has no pointers into the stack, so stacks can always be moved safely.
- **M:N scheduler**: one OS thread per CPU core with work stealing. All sockets and timers share one kqueue, polled by one thread at a time. Preemption is Go-style: a monitor thread flags a process that has run for 10 ms, and the next function call or loop turn yields, so one busy process can't freeze the others and no counters are needed.
- **No async/await**: I/O looks blocking, but under the hood it parks the process on kqueue or epoll.
- **Deadlock detection**: if every process is waiting on a channel and no I/O or timer can wake one, the program stops with a clear `panic: deadlock` instead of hanging forever.
- **Measured**: 1M live processes in 323 MB, against 501 MB for Rust + tokio and about 2.5 GB for Go and Erlang (see Status).
