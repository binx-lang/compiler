# Roadmap

What's done, what's being worked on, and what's planned. Struck-through items with ✅ are finished; the rest are planned, roughly in order within each group. Ideas that aren't on the roadmap yet live in [IDEAS.md](../IDEAS.md).

## Next up: five phases

BinX's plan for the next stretch, in this order. Each phase is pushed when it's done, and everything in it has tests.

**Phase 1: the foundations everything else needs**

53. ~~**Error results**~~ ✅ (see [the language guide](language.md#errors-t-catch-and-failure-kinds)): `User!` is a user or an error, `!` is nothing or an error, `?` passes an error on, `??` gives a default, and `match` handles `ok(v)` and `err(e)`. A result can't be ignored.
54. ~~**Files and streams**~~ ✅ (see [the standard library](stdlib.md#fs-files-and-folders)): `fs` reads and writes files of any size, whole or a line or chunk at a time, reads gzip transparently (including bgzip), and lists, creates and removes folders. `env` reads environment variables and `.env` files, and `os` gives the program's arguments and exit status.
55. ~~**x86-64 on Linux**~~ ✅ Intel and AMD servers and PCs. The whole test suite passes on x86-64 Linux (`ci/linux/test.sh --amd64`).
56. ~~**Signals and graceful shutdown**~~ ✅ (see [the standard library](stdlib.md#stopping-graceful-shutdown)): `os.signals()` delivers `SIGTERM`, `SIGINT` and `SIGHUP` as messages on a channel, so a program can finish its work before exiting (like Laravel's queue workers). Today a signal ends the program at once, as in C.
    - **Servers shut down gracefully by default, like Go:** on `SIGTERM` or Ctrl+C, `http.serve` stops accepting new connections, lets the requests in progress finish (up to a time limit, 30 seconds by default), then exits.
    - **Your choice:** an option on `http.serve` picks the behavior: graceful with a different time limit, or `immediate` to stop everything at once. A second Ctrl+C always stops at once, so a stuck shutdown never traps you.
    - Programs that don't use servers or `os.signals()` keep today's behavior: a signal stops them at once.

~~**Phase 2: DNA and sequencing**~~ ✅: the [`bio` package](https://github.com/binx-lang/bio) (FASTA/FASTQ readers, k-mers, reverse complement) and a benchmark on a million real-sized reads against C and Rust's noodles library ([bench/bio](../bench/bio/README.md)): BinX's default build, with every check on, is faster than both Rust programs and 2% behind C.

~~**Phase 3: COBOL replacement**~~ ✅: the [`cobol` package](https://github.com/binx-lang/cobol) (copybooks, COMP-3 packed decimals, binary and zoned numbers, EBCDIC) and the 2 GB benchmark: BinX 0.28 s with every check on (0.24 s tuned, Rust's time), GnuCOBOL 10.90 s, with the same totals ([bench/cobol](../bench/cobol/README.md)). It needed a new `Bytes` type in the language.

**Phase 4: what makes people stay**: the language server (item 46 ✅), HTTPS (✅ [`tls`](stdlib.md#tls-encrypted-connections) and `http.serve_tls`), a PostgreSQL driver (✅ the [`postgres` package](https://github.com/binx-lang/postgres)) and a package registry.

**Phase 5: let it crash, and heal**: Erlang's reliability with BinX's speed and types. Two kinds of failure, and nobody writes `if err != nil` again:

- **Expected failures are values:** a missing order, a wrong password, an invalid form. You handle them where they happen with `??`, or hand them up with `return NotFound("order {id}")`.
- **Everything else stops only the process that hit it**, with the exact line, and whoever is responsible (a supervisor, the web server, `main`) reports it and carries on. You write nothing for these.

In order:

65. ✅ **Monitors and links**: a process can watch another and learn when it stopped, and why: `let p = spawn f()`, then `p.wait()` or `p.watch(channel)`; `p.stop()` stops one from outside, and `process.link(p)` ties two together ([process](stdlib.md#process-know-when-processes-end-and-restart-them)).
66. ✅ **Supervisors** (`process.supervise`): restart crashed processes, with a limit (5 crashes in 10 seconds by default) after which the supervisor gives up and tells the level above, instead of looping forever.
67. ✅ **Guaranteed cleanup**: when a process crashes or is stopped, every value, socket, database connection, TLS connection and file it held is released (files flushed first), with a test for each ([table](concurrency.md#crashes-stay-inside-their-process)). Memory freed by one worker thread is reused by the others. (BinX has no locks to release: processes share nothing.)
68. ✅ **Timeouts on every wait**: `ch.receive_within(ms)`, `p.wait_within(ms)` and `conn.read_within(ms)` (`net`, `tls`) give `none` when the time is up, so a stuck process is noticed, not forgotten ([time limits](concurrency.md#time-limits-dont-wait-forever)). All of them, and `time.sleep`, share one timer in the runtime.
69. ✅ **Process names**: find a service by name (`"mailer"`), so after a restart everyone reaches the new process. `channel_named("mailer")` gives the same channel to everyone, so a restarted service keeps its inbox and the messages sent while it was down; `process.register` / `process.named` find the process itself ([names](concurrency.md#names-find-a-service-after-it-restarts)).
70. ✅ **Failure kinds** (done: the built-in `Failure` enum, `e.kind` and `e.fields`, and `http.answer`; your own enums mapped to statuses come with item 71's `catch`): a built-in `Failure` enum (`NotFound`, `Invalid`, `Unauthorized`, `Forbidden`, `Conflict`, `Unavailable`, `Failed`) that every function can return, and your own enums for your own kinds. The web server turns them into the right status (404, 422, 401, 403, 409, 503, 500) with no code from you; a command-line program prints them and exits with a matching status. Today's `error("...")` becomes `Failed("...")`, so nothing breaks.
71. ✅ **`catch`, and failures passed on for you** (done, with `fn main() -> !` exiting with a code per kind; still to come: your own enums as failure kinds, and `fs` reporting `NotFound`/`Forbidden` for missing or protected files): the compiler works out what each function can fail with and passes it up, so `?` is no longer needed on every line; `catch NotFound { ... }` handles a kind where you choose. `fn main() -> !` becomes possible.
72. ✅ **`binx check --failures`** (done): lists, per function, what can fail, what is handled and what can stop the program; `--since v1.2` shows what a release added, and CI can refuse a program where something stops it without anyone handling it. The same information appears when you hover a function in the editor.
73. ✅ **Memory limits per process and bounded channels** (done): a runaway process is stopped before it takes the server's memory, and a slow reader can't pile up millions of messages (Erlang's best-known weak spot). The limit can be set for the whole project in `binx.json`: `"processes": {"memory": "256 MB"}` (every process but `main`), and processes can share one: `process.share_memory("2 GB")`, or `{"memory": {"each": "256 MB", "together": "2 GB"}}`; the biggest is stopped when a group goes over.
74. ✅ **`binx top`** (done): every live process of a running program, its state, its memory, its function and name, and the messages waiting in named channels, refreshed every second. `binx run` includes it; `binx build` only with `--with-top` (or `"build": {"top": true}`), because keeping the process list measured 2.4% slower on the million-process benchmark. Still to come: the channel each waiting process receives on, and stopping a process from `binx top`.
75. **Then the last two from Erlang**: distribution (item 17: processes on different machines talk as if they were local) and hot code reloading (item 18: new code on a running server without dropping connections). With these, BinX has all nine of the Erlang features that make its systems famous for staying up.
76. **Attributes: `#[Validate]`**, as PHP 8 and Rust write them, for declarations a library reads: validation rules on a type's fields (`#[Email]`, `#[Min(18)]`), routes on web handlers, column names for a database package. `#[` is already reserved (it can't start a comment), so code written today won't change meaning. To decide then: how they relate to `@unchecked`-style settings, and how a package reads them at compile time (no runtime reflection cost).

**Phase 6: what a real backend needs.** Found by checking a real 40,000-line Go game backend (an airline manager) for what BinX lacks: once these exist, it gets a second backend in BinX, to compare CPU, memory and speed with Go on the same database. In order:

77. ✅ **Dates and times** ([`time`](stdlib.md#time-dates-durations-and-waiting)): `time.now()`, calendar fields and arithmetic, durations, ISO 8601 and layouts, `time.Time` in JSON as text, all checked against Go's results, and Laravel-style helpers (`is_weekend()`, `start_of_week()`, `next(time.Monday)`, `ago()`...) checked against Carbon's. Named time zones (`time.zone("America/Montreal")`, from the system's time zone files) follow daylight saving time, checked against Go. Next: an option to build the zone data into a program, for containers without zone files (like Go's `time/tzdata`).
78. ~~**Closures**~~ ✅ (item 48): the backend passes functions with their context 312 times (middleware, transactions, handlers).
79. **A PostgreSQL connection pool, and rows read into types** (the second database layer below).
80. **A flexible JSON value**, for answers that aren't one fixed type (`map[string]any` in Go, 442 uses).
81. **Routes with parameters**: `GET /airline/{id}`, and query strings read into values.
82. **An HTTP client** (item 15): calling other services.
83. **Live updates** (Server-Sent Events, item 36) and **`select`** (item 38).
84. **Cryptography** (item 44): bcrypt, ECDSA, RSA and certificates, AES-GCM, HKDF and ECDH, for passwords, app-store receipts and web push.
85. **The rest**: sorting with a comparison, random numbers, regular expressions (item 35), constants at the top level, and files built into the program.
86. **List methods**: today a List has `len`, `push` and `join`. Add `contains`, `find`, `slice`, `pop`, `insert`, `remove`, `reverse`, `sort`, `first`, `last` and `is_empty`, the ones people reach for from PHP, JavaScript and Python.
87. **Reading from the keyboard**: `io.read_line()` and friends, for command-line programs that ask questions (PHP's `fgets(STDIN)`, Python's `input()`).

**Next: tools from other languages** (decided 2026-12-17, to build right after closures):

88. ✅ **`binx report`** (done, see [the command line](cli.md#binx-report)): opens a GitHub issue in the browser with everything a bug report needs already filled in (the binx version and the commit it was built from, the edition, the system, the C library, the project's settings and packages), as Go's `go bug` does; you describe the problem and press Submit, after seeing exactly what's included (never your code or the values of environment variables). `binx report --info` only prints it. `binx report ./app` reads, from a program, the compiler version and options it was built with (a small note every build carries).
89. ✅ **The binx version a project needs** (done, see [Packages](packages.md#binxjson)): `"binx": ">= 0.2"` in `binx.json` (like Rust's `rust-version` and Composer's `"php"`), so an older compiler says "this project needs binx 0.2 or newer; run `binx self-update`" instead of a confusing error. `binx init` writes it, and `binx add` warns about a package that needs a newer one.
90. **`binx explain <error>`** (Rust's `rustc --explain`): the long explanation of an error, with examples, from [the errors page](errors.md); each error says how to see it.
91. **`binx repl`** (Python, `php artisan tinker`, Node): type BinX lines and see the results at once, on the interpreter the playground uses.
92. **`binx run --watch`** (`cargo watch`, Go's `air`, `deno run --watch`): rebuilds and restarts the program when a file changes.
93. **`binx new <template>`** (`laravel new`, `npm create`): a ready project, such as `binx new web-api`, `binx new cli` or `binx new worker`, with tests and a README.
94. **`binx bench`** (`go test -bench`, `cargo bench`): `fn bench_...()` next to the tests, run with statistics and compared with the last run.
95. **`binx profile`** (Go's `pprof`, `cargo flamegraph`): where a program spends its time and memory, as a flame graph in the browser.
96. **Building for another system** (`GOOS=linux go build`, Zig): `binx build --target linux-x86_64` on a Mac gives the server's program directly.
97. **`binx outdated`** (Composer, npm, Cargo): the packages with newer versions.
98. **`binx deps --tree` and `binx why <package>`** (`npm ls`, `go mod why`): what a project's packages are, and why each is there.
99. **`binx audit`** (`npm audit`, `cargo audit`, `govulncheck`): warns about packages with known security problems, from a public list of advisories.
100. **Project scripts** (Composer and npm `scripts`, `deno task`): `"scripts": {"deploy": "..."}` in `binx.json`, run with `binx task deploy`.
101. **Docs: sections and better search**: the docs split into sections with subpages, and a search that finds words inside pages (typos and partial words included), running in the browser with no search server.

### Also next

45. ~~**Enums with data**~~ ✅ (see [the language guide](language.md#enums)): `enum Shape { ... }` with one case per line, like `Circle(radius: Float)`, and `match` over the cases, with the compiler checking that every case is handled. The safe, fast kind of polymorphism Rust uses. It's the base for [error results](language.md#errors-t-catch-and-failure-kinds), for parsers and state machines, and for a self-hosted compiler.
46. ~~**A language server**~~ ✅ ([`binx lsp`](cli.md#binx-lsp)): errors as you type, go to definition, hover for types, completion and formatting, in VS Code ([the extension](https://github.com/binx-lang/editors/tree/main/vscode)) and any editor that speaks the Language Server Protocol. It reuses the compiler's own parser and type checker, so the editor and `binx check` always agree. Next: rename, find all uses, and signature help while typing a call's arguments.
47. **x86-64**: Intel and AMD processors. ✅ Linux (item 55); next macOS on Intel, then Windows. How it works: the code generator's ARM64 assembly is translated instruction by instruction (`src/x86.rs`), so one code generator serves both processors, and the LLVM-compiled compute functions are compiled for x86-64 directly.
48. ~~**Closures, captured by value**~~ ✅ (see [the language guide](language.md#closures)): `fn(x: Int) => x * 2` and `fn(x: Int) -> Int { ... }`, with types taken from where they're used. Next: calling a function stored in a field or a list directly (`rule.test(5)`, `checks[0](5)`); today it goes through a variable. Was planned as:: functions without a name, like PHP's `fn($u) => $u->name`. A closure takes a copy of the variables it uses when it's created, exactly like passing them to a function, and can't change the variables outside it (`count += 1` inside one is an error that suggests returning the new value). This is what keeps BinX free of reference cycles: a closure can't hold itself, since it doesn't exist yet when its copies are taken. PHP's `fn() =>` captures by value too.
49. **A warning for copies inside loops**: `binx check` warns when a loop changes a list or Map while an older copy of it is still alive, so every pass copies the whole thing. It warns only when it's sure, never on a guess: a warning that's often wrong is worse than none.

**A design rule for what comes later:** everything stays a value. Future classes (methods inside a `type`, with `self`) change your copy, never a shared object, unlike PHP's objects. That keeps memory free of cycles, with no garbage collector needed.

## Language and compiler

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
12. ~~**Package manager** (like PHP's Composer): share and reuse BinX libraries~~ ✅ See [Packages](packages.md).
    - `binx.json` in a project lists its dependencies; `binx.lock` pins exact commits and checksums, so every build gets the same code.
    - `binx add github.com/someone/money@1.2` adds one, `binx update` moves to newer compatible versions, `binx remove` drops one. Packages come straight from git repositories (as in Go), so there's no central server to run.
    - `import money` works the same as for the standard library or your own files. As always, only the code a program actually calls ends up in its executable.
    - Safety: packages can't declare `extern` functions (only the standard library can), so a package can't reach the operating system except through the standard library's safe APIs. Checksums in `binx.lock` catch a package whose code changed under the same version.
    - Still to come: a package index to search by name (the `packages/` repository), and permission by name for packages that need C code.
    - **Principle: the language stays small; specialized tools are packages.** The language and standard library provide general building blocks that packages can't build themselves (numbers, `Bytes`, `Map`, files, parallelism, system access). Anything domain-specific (DNA and bioinformatics, database drivers, payment providers, image formats) lives in packages you import only when you need them. Packages compile together with your program, so they run at full native speed, and their unused parts are left out of the binary. Packages maintained by the BinX project (like `binx/dna`) can offer trusted versions of the most-wanted ones, as Go does with `golang.org/x`.
62. ~~**Editions**: the language can change without breaking anyone's code. A project names its edition in `binx.json`, each package keeps its own, and `binx upgrade --fix` moves a project up. Edition 2027 reserves 13 words for features to come.~~ ✅ See [Editions](language.md#editions).
63. **Updates**: `binx self-update` downloads the newest compiler from the project's GitHub releases (checksum verified, the old one kept until the new one runs), and commands mention a newer version at most once a day (never in CI, and off with `BINX_NO_UPDATE_CHECK=1`).
64. **Fortran-style numbers**: what makes Fortran the reference for scientific computing, without making the language bigger than it needs:
    - **No aliasing everywhere.** BinX values are never shared, so two lists can never be the same memory: the guarantee Fortran (and Rust's `&mut`) give their compilers. BinX already tells LLVM in loops; next, in every compute function, so more loops process several numbers per instruction (SIMD).
    - **Real multi-dimensional arrays**, in a `matrix` package: one block of memory with a known shape (`Matrix.filled(300, 300, 0.0)`), read and written as `a[i, j]`. The language's part is the `a[i, j]` indexing, so the compiler proves bounds once per loop, as it does for lists, instead of the hand-written `a[i * n + k]` used today.
    - **Fast built-in math** in the same package, like Fortran's intrinsics and BLAS: `a.matmul(b)`, `a.dot(b)`, `a.sum()`, `a.transpose()`, element-wise `a.plus(b)` and `a.times(2.0)`, and complex numbers. Operators on your own types (`c = a + b`) are a bigger language decision, left for later.
    - **On the GPU** (item 42): the same matrix operations run on the graphics card when one is there, for another large step past the CPU.
    - **`parallel for`**, Fortran's `do concurrent`: iterations that don't depend on each other spread over all cores, on BinX processes (item 23).
    - The goal: beat C on matrix work, not just tie it. C has neither multi-dimensional arrays nor a no-aliasing guarantee, and relies on hand-tuned libraries.
13. **More of the language through LLVM**: structs and strings in compute functions; more checks proven unnecessary.
    - ✅ Strings read with `len()` and `byte(i)`; hot loops lifted out of functions that print or read files (loop outlining); bounds and overflow checks tested once before a loop where possible.
    - Next: structs, `Float` lists in outlined loops, loops that push.
14. **Self-hosting** (long term): BinX's compiler written in BinX. Needs enums with data (item 45), and file and process access in the standard library first (`Map` is done).
32. **Build settings in the code, always visible**: so a program doesn't depend on someone remembering the right flags.
    - ✅ Safety trade-offs on one function, never a whole file, one kind of check at a time: `@unchecked(overflow)`, `@unchecked(bounds)`, or `@unchecked` for both, as Zig's `@setRuntimeSafety` does. Speed hints: `@inline`, `@noinline`, `@cold`. Wrap-around on one operation: `+%`, `-%`, `*%`.
    - ✅ Every `build`, `run`, `test` and `check` prints the settings in effect and where each is written; this summary can't be turned off. `--strict` turns every check back on; `binx test` compares code with `@unchecked` against a `--strict` build.
    - ✅ An `@unchecked` inside an installed package is ignored unless `binx.json` allows it: `"build": {"allow_unchecked": ["cobol"]}`.
    - ✅ `"processes": {"memory": "256 MB"}`: a memory limit for every process but `main` (item 73). The rule for every setting: a command-line flag or code can override it, the build lists it under `settings:`, and an unknown key or a bad value stops the build with what to write.
    - Next, program-wide settings in `binx.json`, each with no safety cost: `"build": {"workers": "all", "preempt": true, "cpu": "native", "optimize": "speed" | "size"}`. `cpu: native` uses every instruction of the build machine's processor (`-march=native` in C, `-C target-cpu=native` in Rust); the summary then says the program needs that processor. A command-line flag wins over `binx.json`, and the summary says so.
    - Next, **profile-guided optimization**: `binx build --profile` runs the program once on sample input and recompiles using what was actually hot, as C, Rust and Go can.
    - ✅ **Reads inside fixed-size records proven safe**, the way Rust's `chunks_exact(100)` does: `while at + size <= b.len() { ... b.int32_be(at + 18) ... at += size }` is tested once before the loop, including the reads in functions inlined there.
    - ✅ **Record views**: `for rec in b.records(100) { ... rec.int32_be(18) ... }` reads each record in place, with no copy, and positions counted from the record's start ([Bytes](language.md#fixed-size-records-for-rec-in-brecordssize)). With it, the tuned COBOL benchmark ties Rust (0.77 G processor cycles each), and the default build is 15% faster than with the `while` loop.
    - Next, **compile-time copybooks** (and compile-time constants in general, like Zig's `comptime`): the `cobol` package reads a copybook while compiling, so field positions are fixed numbers in the code, and a broken copybook is a build error instead of a runtime one.
33. **Say when `main` ends with processes still running**: today they stop silently, so a program that spawns 100 processes and returns can print nothing (in the playground, always nothing). `binx run` and the playground will print a notice ("main returned while 100 processes were still running; see Waiting for processes"); compiled programs stay quiet.
34. ~~**Curly braces instead of `end`**~~ ✅: `fn main() {` ... `}`, `if x > 3 {` ... `} else {` ... `}`, as in PHP, C, Rust and Go, so their developers feel at home. No semicolons; parentheses around conditions optional (`if (x > 3) {` also works).
35. **Regular expressions**: a `regex` standard-library module: `regex.matches`, `find`, `find_all`, `replace`, `split` and named captures. Linear-time matching (the RE2 approach, as in Go and Rust), so a hostile pattern or input can't freeze a server, which PHP's PCRE can't promise. A pattern written as a literal is checked when the program compiles, so a typo in it is a compile error, not a crash in production.
36. **Streaming responses**: send an HTTP reply in pieces (chunked transfer and Server-Sent Events), for AI token streaming, live logs and progress.
37. **WebSockets**: a `websocket` module (handshake, frames, ping/pong, close) with `ws.receive()` / `ws.send(text)`, one process per connection; a chat-room example and a benchmark of memory per connection against Go, Rust and Elixir.
38. **`select`**: wait on several channels, or a socket and a channel, at once.
39. **A showcase repository (`binx-lang/showcase`)**: real use cases written in BinX, and well-known small applications rewritten in BinX next to the original (PHP, Go, Python, Node), with the same behavior, so people can compare the code side by side, plus speed and memory measured the same way. Originals are open-source projects whose license allows it, credited and linked.
40. ~~**`dd` and `dump`, from Laravel**~~ (done; see [the language guide](language.md#debugging-with-dump-and-dd)): `dd(user, cities)` prints any values readably (structs with field names, lists, Maps, optionals), with the file and line, then stops the program; `dump(...)` prints and keeps going. The compiler writes the dump code for each type, as for `json.encode`. `binx run`, `binx test` and the playground allow them; `binx build` always refuses a leftover `dd` or `dump`, like an unused variable, so debug dumps never reach production; there is no flag to allow them.
41. **`--bare-metal`** (experimental, see [the CLI docs](cli.md#which-mode-to-use)): done so far: everything `--unchecked` and `--no-preempt` remove, plus C's rule that signed overflow never happens, and one fixed 8 MB stack per process (with a guard page) and no stack checks. Measured against C, Rust and hand-written assembly (`bench/compute/run.sh`): no faster than `--unchecked --no-preempt`, which already ties C, so it stays experimental. Not done: memory freed only when the program ends (no reference counting), to try if a workload shows reference counting as the bottleneck.
42. **GPUs: BinX on the graphics card.** A CPU runs a few complex tasks at once; a GPU runs thousands of simple ones, which makes it many times faster for simulations, science (DNA, physics), machine learning, and game math such as transforming triangles. BinX's compute functions (math on lists of numbers, no I/O, values never shared) already fit how GPUs work, and LLVM, which BinX already uses, can generate code for NVIDIA (PTX) and AMD GPUs, and Apple's chips through Metal. In three steps, each useful alone:
    1. **The `matrix` package on the GPU** (item 64): `a.matmul(b)`, `a.sum()` and element-wise math run on the graphics card when there is one and the data is big enough to be worth copying there, and on the CPU otherwise, with the same results. Nothing in your code changes.
    2. **`gpu fn`**: your own functions, written in plain BinX, marked to run on the graphics card over millions of values at once (`gpu fn brighten(pixel: Float) -> Float`). The compiler checks they fit (no I/O, no processes, numbers and lists only) and says why when one doesn't; the runtime copies data to and from the card.
    3. **Graphics and AI**: vertex and pixel functions for games and visualization, and running trained AI models (inference) in a package, built on the first two.

    Like everything in BinX, a GPU build is a choice you can see in the code, and the program still runs, more slowly, on a computer without a GPU.
43. **A Redis-style server in the showcase**: an in-memory key-value server speaking Redis's protocol (RESP), with GET, SET, DEL, INCR and key expiry. One process owns the map and connection processes send it commands over channels, as Redis runs every command on one thread; a sharded version spreads keys over one store process per CPU core. Benchmarked with `redis-benchmark` against Redis and Dragonfly on Linux. Saving to disk waits for file support (item 21).
44. **Cryptography** (started: ✅ [`crypto`](stdlib.md#crypto-hashing-macs-and-secure-random-bytes) has SHA-256, HMAC, PBKDF2, secure random bytes and constant-time comparison, and [`base64`](stdlib.md#base64), on mbedTLS): a `crypto` module for hashing (SHA-256, BLAKE3), authenticated encryption (AES-GCM, ChaCha20-Poly1305), signatures and key exchange (Ed25519, X25519), password hashing (Argon2), and secure random numbers from the operating system. Production algorithms come from an audited library (such as libsodium or BoringSSL) behind a safe BinX API, never written from scratch: crypto code must also run in constant time and resist side channels, which takes years of expert review. BinX's part is what surrounds it: memory freed the moment it's unused, so secrets can be wiped at once (no garbage collector keeping copies); processes that share nothing, so one connection can't read another's keys; and crash isolation. Needs item 27 (bit operators, fixed-size and wrapping integers) and the ARM and x86 crypto instructions, which make AES and SHA several times faster.
50. **`--glibc=2.28`**: build a `--system-libc` program for an older glibc from any build machine, so it runs on older servers without building on an old Linux (Zig's `cc` does this with glibc stubs).
51. **Compression formats**, as importable packages: gzip first (with Files), then zstd, bzip2, xz and zip, for reading and writing.
52. **Data-format packages**: `protobuf` (messages from `.proto` files) and `xml` (reading and writing), imported only by programs that use them, like `json` today.
57. **Native code in packages (C and assembly)**: a package can ship `.c` and `.s` files next to its `.bx` files and declare their functions with `extern fn`, exactly as the standard library does today (BinX's HTTP parser, JSON, gzip and scheduler are C and assembly underneath, which is a large part of why they're fast). `binx build` compiles them with the system's C compiler and links them into the same single executable.
    - **Safety stays visible:** native code is outside BinX's checks, so `binx add` says when a package contains it, `binx.toml` must allow it per package (`native = ["fastparse"]`), and `binx check --native` lists every native function a program can reach.
    - **A narrow, safe boundary:** only plain values cross it (`Int`, `Float`, `Bool`, read-only `String`, and `Bytes` once it exists), through the same calling convention the runtime uses, with no BinX objects to corrupt.
    - **Rust, Zig and C++ too:** anything that can export plain C functions works through the same boundary. A Rust package ships a small crate built as a static library (`crate-type = ["staticlib"]`, `#[no_mangle] pub extern "C" fn`, `panic = "abort"` so a Rust panic can't unwind into BinX); `binx build` runs `cargo build --release` for it and links the result. It needs Rust installed where the program is built (not where it runs), and should use `#![no_std]` where it can, since Rust's standard library adds a few hundred KB to the program.
    - **Checked for the target:** a package says which processors and systems its native code supports (`targets = ["linux-arm64", "linux-x86_64", "macos-arm64"]` in its `binx.toml`; plain BinX packages need nothing, since they compile for every target BinX does). `binx build` refuses, before compiling anything, when a package used by the program doesn't support the target being built, and names the package, the target and the targets it does support. A `.s` file is written for one processor, so assembly in a package must come per processor (`fast_x86_64.s`, `fast_arm64.s`) or with a C fallback, which builds anywhere.
    - **When it pays off:** hand-written assembly rarely beats C compiled by LLVM (in our benchmarks LLVM beat it on fib and primes). It wins for SIMD kernels, special instructions (CRC, AES, popcount), or reusing a proven C library such as zstd or SQLite.
58. **`?? return`, `?? break` and `?? continue`**: leave early when a value is missing, without a `match`. `let user = find(email) ?? return`, `let v = x ?? continue` in a loop, and the same after `?:`. They have no value of their own (like `panic(...)`, which already works there: `find(id) ?? panic("no user {id}")`), so the variable gets the unwrapped type. As in Swift's `guard let` and Rust's `let ... else`. The compiler releases the values the expression was holding before leaving, as `?` already does.

## Production readiness

The path to running systems at Erlang's scale (as at WhatsApp or Discord).

15. ~~**Linux** on 64-bit ARM (epoll instead of kqueue)~~ ✅ Raspberry Pi, AWS Graviton and other ARM servers. The whole test suite passes on Linux, with and without clang (`ci/linux/test.sh`).
    - **Intel and AMD (x86-64):** ✅ on Linux (item 55).
    - **Cross-compiling**: `binx build --target linux-arm64` on a Mac, to build Linux programs without a Linux machine.
    - ~~**TLS/HTTPS**~~ ✅: [`tls`](stdlib.md#tls-encrypted-connections) (clients and servers, TLS 1.2 and 1.3, on mbedTLS 3.6 LTS) and `http.serve_tls`, with `net.connect` and BinX's own DNS resolver on Linux. Next: an HTTP client (`http.get`), HTTP/2, reloading a renewed certificate without a restart, and **choosing the TLS library**: BinX code reaches TLS only through about 10 runtime functions (`bx_ssl_*`), so a `"tls"` setting in binx.json can swap mbedTLS (the default: one self-contained file) for `"system"` (the computer's OpenSSL or LibreSSL: its security updates, but it must be installed where the program runs) or a package's own backend in C or assembly (once C and assembly packages exist). Every backend must pass the same TLS test suite.
16. **Supervisors, links and monitors**, as in Erlang/OTP: a process can watch another and learn when it dies, and supervisors restart crashed processes automatically, in trees with restart strategies ("let it crash, and heal"). Builds on the crash isolation that already exists. Scheduled as Phase 5 (items 65 to 74).
17. **Distribution**: processes on different machines send each other messages as if they were local, with node discovery and failure detection.
18. **Hot code reloading**: deploy new code to a running server without dropping its connections.
19. **Observability**: inspect a live system: process counts, mailboxes, memory per process, tracing of messages and calls, metrics export.

## Science and data work

For example DNA sequencing and analysis. These are the general building blocks; the DNA-specific parts (FASTQ/FASTA reading, 2-bit base packing, k-mers, alignment) belong in a `dna` package built on them.

20. **Numbers**: ~~`Float` (64-bit floating point, with math functions) for science~~ (done: `Float` and the `math` module), and ~~an exact `Decimal`~~ (done) for money and business: base-10 math with up to 38 digits as in COBOL (`0.1 + 0.2` is exactly `0.3`), `+ - * /` working directly, rounding always explicit (`x.round(2, half_even)`), and overflow stopping with an error rather than silently losing digits. Precision comes from the type, never from a mode that would change what `+` means elsewhere in the program.
    - Built on it, the **`cobol` package** (not part of the language) makes BinX a modern replacement for COBOL: ~~copybook record layouts, packed decimal (COMP-3), binary, zoned and EBCDIC conversion to read mainframe data files as they are~~ (done: [binx-lang/cobol](https://github.com/binx-lang/cobol)). Still to come: `OCCURS` and `REDEFINES` in copybooks, `PIC`-style number formatting, interest and day-count calculations, and report generation.
    - ~~**The benchmark that proves it**~~ (done: BinX 0.28 s with every check on and 0.24 s tuned, tying Rust; GnuCOBOL 10.79 s on 2 GB, see [bench/cobol](../bench/cobol/README.md)): the same job in GnuCOBOL and in BinX with the `cobol` package, side by side on the same machine. Read a multi-gigabyte file of 100-byte mainframe records (EBCDIC text, COMP-3 packed balances, big-endian counts; generated by `bench/cobol/make_data.py`, which also writes the correct totals), then total the balances exactly, count negative balances and record types, and sum the transaction counts. Both programs must print the same totals as `<file>.expected.json`. BinX's goal is to be faster than COBOL here, then to split the file across all CPU cores (item 23), which a COBOL batch job doesn't do. Needs files (item 21) and the `cobol` package first.
21. ~~**Files and streams**~~ ✅: read and write files, including multi-gigabyte ones, line by line or in chunks, plus gzip (sequencing data ships as `.fastq.gz`). Still to come: writing gzip. ~~Reading and writing raw bytes~~ (done: `fs.read_bytes`, `file.read_block`).
    - **Environment and `.env` files**: an `env` module, `env.get("DATABASE_URL")` giving a `String?` and `env.load()` reading a `.env` file in the usual format (`KEY=value`, quotes and `#` comments), as Laravel and most frameworks do. Values already set in the real environment win over the file, so production settings can't be overridden by a stray `.env`.
22. **Compact data**: ~~a `Bytes` type~~ (done: [Bytes](language.md#bytes), with binary file reads and writes) and `List[Byte]`, so data like DNA bases (A, C, G, T) is stored one byte or less per item; ~~`Map` (dictionaries) for counting and lookups~~ (done: `Map[K, V]`, faster than Rust's and Go's built-in maps in the benchmark).
23. **Data parallelism**: split one big computation across all CPU cores in one line (a parallel `map`/`for` built on processes), and SIMD vector instructions for loops over numbers.

## Memory

BinX frees memory by reference counting: no garbage collector, no pauses, nothing to free by hand.

24. **Fewer reference-count updates**: the compiler skips counting wherever it can prove it isn't needed (a function that only reads a value doesn't touch its count), as Swift and Lean do. Same code, same safety, less work.
25. **Per-process "free everything at the end" memory** (an experiment): a short-lived process, like one web request, allocates without counting and drops all its memory at once when it ends, like PHP after each request. Chosen per process (marked by you, or picked by the compiler when it can prove the process ends soon), never for a whole program, because a long-lived process would never give memory back.
26. **Shared read-only data between processes** (see below): today a value sent to another process is copied, which keeps processes isolated. Large data that never changes (a 3 GB genome index, a big lookup table) should instead be shared by every process without copying, with its count updated safely across threads, as Erlang does for large binaries.
    - **Working together on one big task, without copying.** Isolation stays the default: processes share nothing unless the code says so, in one of these ways, from safest to most powerful:
      1. **Shared read-only data** (above): many processes read the same big input; each produces its own result. Covers most cases: searching a genome, scoring a batch, rendering frames.
      2. **Split writing**: one big list or image split into parts, each part given to one process to change in place (`parallel for part in pixels.split(8) { ... }`). The compiler guarantees no two processes get the same items, so no locks are needed and no data race is possible, as with Rust's rayon. Builds on item 23.
      3. **Atomic counters and totals**: an `Atomic[Int]` several processes add to at once (progress counts, sums, statistics).
      4. **Fully shared, changeable memory with a lock**, for the rare case the others can't express: only inside `unsafe` (item 28), listed by `binx check` like every `unsafe` block. The programmer is responsible for locking correctly.

## Hardware and IoT

### Where BinX runs, and where it will

| Platform | Processor | Status |
|---|---|---|
| macOS (Apple silicon) | ARM64 | ✅ works today |
| Linux: servers, Raspberry Pi 4/5, IoT gateways | ARM64 | ✅ works today (static by default) |
| Linux: most cloud servers and PCs | x86-64 | ✅ works today |
| macOS on Intel | x86-64 | after Linux x86-64: same processor, macOS's file format |
| Windows | x86-64 and ARM64 | planned: a different executable format (PE), calling convention, and event system (I/O completion ports instead of epoll/kqueue), and console events instead of signals |
| Android phones and tablets | ARM64 | planned: same processor as today; needs Android's C library (bionic) and packaging as a library inside an app |
| iPhone and iPad | ARM64 | planned: same processor and nearly the same system as macOS; needs packaging inside an app (iOS doesn't run standalone programs) |
| 32-bit ARM boards (older Raspberry Pi, many industrial devices) | ARMv7 | planned: a 32-bit back end |
| RISC-V boards and servers | RISC-V 64 | planned: the same approach as x86-64 (BinX's ARM assembly is translated) |
| Microcontrollers (STM32, nRF, ESP32, RP2040) | Cortex-M, RISC-V, Xtensa | planned (item 30): no operating system, so a small runtime of its own |
| Linux on IBM mainframes (IBM Z, LinuxONE) | s390x | later, after the platforms above (item 59) |
| z/OS (IBM mainframes) | s390x | last, if there is demand (item 59) |

Phones run BinX as the fast core of an app (networking, data, crypto), with the screens in Swift or Kotlin, the same way apps use C and Rust libraries today.

Devices, sensors and microcontrollers.

27. **Bits and fixed-size numbers**: bit operators (`&`, `|`, `^`, `~`, `<<`, `>>`), `UInt8`/`UInt16`/`UInt32`/`UInt64` and `Int8`/`Int16`/`Int32`, and hex and binary literals (`0x4002_0014`, `0b1010`). Hardware registers are made of bits; these are needed before anything else.
    - ✅ Bit operators and hex and binary literals ([Operators](language.md#operators)). Next: the fixed-size number types.
    - **`Int128` and `UInt128`** as well, as in Rust (`i128`/`u128`) and C (`__int128`); Go has no 128-bit integers. They hold up to about 1.7 × 10³⁸ (signed) or 3.4 × 10³⁸, for UUIDs and IPv6 addresses, hashes, money in very small units, and exact intermediate results: multiplying two `Int`s can't overflow an `Int128`. No mainstream processor (x86-64, ARM64, RISC-V) has native 128-bit integer arithmetic, so "only where the CPU supports it" would mean nowhere. Every 64-bit CPU has instructions made for it, though (add-with-carry, and a multiply that gives the high 64 bits), so each operation takes 2 to 4 instructions, which is how Rust and C do it. So they work on every target, with their cost documented. On small 32-bit microcontrollers they're slower (4 words per number), and `binx check` could point that out there. Still far faster than arbitrary-size numbers, which would be a `BigInt` package. Overflow is checked like every other integer. With them come the matching reads from Bytes: `b.uint64_be(at)`, `b.int128_be(at)`, `b.uint128_le(at)` and the others (today's go up to `int64`), for UUIDs, IPv6 addresses and 128-bit hashes.
28. **`unsafe` blocks for direct memory access**, as in Rust, but kept rare and visible:
    - Reading and writing memory addresses (`mem.read32(addr)`, `mem.write32(addr, value)`, always "volatile" so the compiler never skips or reorders them, plus memory barriers) is only allowed inside `unsafe { ... }`.
    - Your own code may use `unsafe`; a package may only if your `binx.json` allows that package by name. `binx check` lists every `unsafe` block in the program, so you always know where the risky code is.
    - There's no "address of this variable" operator, even in `unsafe`: process stacks move as they grow, so an address of a BinX value would go stale. `mem` works on hardware addresses, and on buffers from `mem.pinned(size)`, which never move (for hardware that reads memory directly, like DMA).
    - The intended use is small driver packages that wrap the raw access in safe functions, so application code never needs `unsafe` at all.
29. **Linux devices first**: BinX on Linux for ARM (Raspberry Pi, IoT gateways, industrial PCs), with standard-library access to GPIO pins, I2C, SPI and serial ports. This needs no `unsafe` (Linux exposes the hardware safely) and builds on Linux support (item 15, done for ARM).
30. **Microcontrollers without an operating system** (ARM Cortex-M, RISC-V, ESP32), compiled through LLVM: a small runtime with a single-core scheduler driven by hardware timers; hardware interrupts delivered as messages to processes (a button press arrives like any other message); process stack sizes worked out at compile time instead of growing (see item 8); and an optional no-heap mode for the smallest chips. Each sensor or task is its own process, with crash isolation.
31. **Hardware packages**: safe APIs over the raw registers (`board.led.on()`, `sensor.temperature()`), generated from the chip makers' description files (SVD), so most hardware code is ordinary, safe BinX.
59. **IBM mainframes**, after IoT, microcontrollers, Windows and the other platforms above, so BinX can run on the same machines as the COBOL it replaces:
    - **Linux on IBM Z (s390x) first.** LLVM already compiles for s390x and the runtime is C; what's new is the process switch in s390x assembly, a third translation of BinX's own back end (or LLVM for everything there), and fixing whatever assumes little-endian byte order (s390x is big-endian: COBOL's binary numbers are its native order). Tested under emulation (Docker `linux/s390x`), as x86-64 is today.
    - **z/OS last, if there is demand.** It isn't Unix underneath: another executable format, other system calls, EBCDIC as its native text. IBM's own z/OS C compiler is now LLVM-based, so there is a path, but it needs a real z/OS system to test on.

## Learning BinX, for people and for AI agents

60. ✅ **An agent skill and an MCP server for BinX** (done: [`binx skills install` and `binx mcp`](ai-assistants.md): three skills, `binx`, `binx-tuning` and `binx-from-php`, whose every example the tests run, and a server with `check`, `run`, `format`, `test`, `failures` and `docs`), so people can learn the language and also ask an AI assistant to write BinX well:
    - **A skill** (instructions an agent loads when it works on `.bx` files): how BinX code is written (braces, `T!` and `?`, optionals, processes and channels), its standard library and packages, and the checks the compiler does, with short examples. Generated from these docs and the tests, so it can't drift from what the compiler accepts.
    - **Tuning guidance in it**: which mode or setting fits which kind of program, from the measurements on this site: the default for servers; `--no-preempt` for batch jobs; `@unchecked(overflow)` on a hot decoding or hashing function, after a measurement; `+%` for hashes; `file.seek` + `os.cores()` to split a big file across cores; never `@unchecked` on code that parses input from the network.
    - **An MCP server** wrapping the `binx` command, so an agent can check, format, test and benchmark the code it writes, and read the exact error messages, instead of guessing.
61. **A tuning advisor** (a first step is done: [profiles](cli.md#profiles-another-languages-trade-offs) turn another language's trade-offs on in one word, and [every setting](settings.md) is on one page): you describe what the program does and where it runs (a web API on 2 cores, a nightly batch job over 50 GB of mainframe files, a sensor on a Raspberry Pi), and BinX suggests the settings for that case, showing every option with what it gains and what it costs in safety, from measured numbers. First as a section of the agent skill above, then as `binx advise`, which also reads the code (where the hot loops are, what touches the network) and runs a short profile.

## Databases, in three layers

Each layer is useful alone, and the next is built on it:

1. **Drivers**: PostgreSQL first (✅ the [`postgres` package](https://github.com/binx-lang/postgres): SCRAM, MD5 and password logins, TLS always verified, values sent apart from the SQL, errors with their SQLSTATE), then MySQL and SQLite. Plain SQL with parameters (never string-built queries, so no SQL injection), connection pools shared by processes, transactions.
2. **Typed rows, checked by the compiler**: `db.query[User]("select id, name from users where city = $1", "Montreal")` gives a `List[User]!`, with the columns checked against `User`'s fields, as Rust's sqlx and Go's sqlc do. A typo in a column name is a compile error, not a crash in production.
3. **A query builder, migrations and models**: in the Laravel-like framework package below, on the first two.

## A Laravel-like framework

BinX's biggest inspiration is Laravel: its simplicity, and how good it feels to write. The goal is to bring that joy to BinX with a full web framework, as a package (the language stays small) built on the standard library:

- Routing with expressive route definitions, middleware, controllers and request validation.
- An ORM in the spirit of Eloquent, with models, relationships, query building and migrations, on the database drivers. It's value-based, like the rest of BinX: `db.save(user)` returns the saved user (with its new id), instead of changing an object in place.
- Templates for HTML (in the spirit of Blade), sessions, authentication, mail, queues and jobs (each job a BinX process), scheduling, events, and a command-line tool in the spirit of Artisan.
- Every request runs as its own process, so the framework gets crash isolation and BinX's speed and memory use for free.

It needs, first: files, HTTPS, database drivers, and one-line functions and closures (see [IDEAS.md](../IDEAS.md)).
