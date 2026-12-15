# Roadmap

What's done, what's being worked on, and what's planned. Struck-through items with ✅ are finished; the rest are planned, roughly in order within each group. Ideas that aren't on the roadmap yet live in [IDEAS.md](../IDEAS.md).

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
13. **More of the language through LLVM**: structs and strings in compute functions; more checks proven unnecessary.
14. **Self-hosting** (long term): BinX's compiler written in BinX. Needs enums with data, and file and process access in the standard library first (`Map` is done).
32. **Build settings in the code, always visible**: so a program doesn't depend on someone remembering the right flags.
    - Program-wide settings (worker threads, preemption) go in `binx.json`: `"build": {"workers": "all", "preempt": true}`.
    - Safety trade-offs go on one function, never a whole file: `@unchecked` before `fn matmul(...)` runs only that function without checks, as Zig's `@setRuntimeSafety` does. More precise than the global `--unchecked`.
    - Every `build` and `run` prints the settings in effect and where each comes from (`@unchecked matmul (src/math.bx:12)`), and `binx check` lists them. This summary can't be turned off.
    - A command-line flag wins over `binx.json`, and the summary says so. `--strict` turns every check back on, ignoring every `@unchecked` (for tests and security audits).
    - An `@unchecked` inside an installed package is ignored unless your `binx.json` allows that package by name.
33. **Say when `main` ends with processes still running**: today they stop silently, so a program that spawns 100 processes and returns can print nothing (in the playground, always nothing). `binx run` and the playground will print a notice ("main returned while 100 processes were still running; see Waiting for processes"); compiled programs stay quiet.
34. ~~**Curly braces instead of `end`**~~ ✅: `fn main() {` ... `}`, `if x > 3 {` ... `} else {` ... `}`, as in PHP, C, Rust and Go, so their developers feel at home. No semicolons; parentheses around conditions optional (`if (x > 3) {` also works).
35. **Regular expressions**: a `regex` standard-library module: `regex.matches`, `find`, `find_all`, `replace`, `split` and named captures. Linear-time matching (the RE2 approach, as in Go and Rust), so a hostile pattern or input can't freeze a server, which PHP's PCRE can't promise. A pattern written as a literal is checked when the program compiles, so a typo in it is a compile error, not a crash in production.
36. **Streaming responses**: send an HTTP reply in pieces (chunked transfer and Server-Sent Events), for AI token streaming, live logs and progress.
37. **WebSockets**: a `websocket` module (handshake, frames, ping/pong, close) with `ws.receive()` / `ws.send(text)`, one process per connection; a chat-room example and a benchmark of memory per connection against Go, Rust and Elixir.
38. **`select`**: wait on several channels, or a socket and a channel, at once.
39. **A showcase repository (`binx-lang/showcase`)**: real use cases written in BinX, and well-known small applications rewritten in BinX next to the original (PHP, Go, Python, Node), with the same behavior, so people can compare the code side by side, plus speed and memory measured the same way. Originals are open-source projects whose license allows it, credited and linked.
40. **`dd` and `dump`, from Laravel**: `dd(user, cities)` prints any values readably (structs with field names, lists, Maps, optionals), with the file and line, then stops the program; `dump(...)` prints and keeps going. The compiler writes the dump code for each type, as for `json.encode`. `binx run`, `binx test` and the playground allow them; `binx build` always refuses a leftover `dd` or `dump`, like an unused variable, so debug dumps never reach production; there is no flag to allow them.
41. **`--bare-metal`: as close to the hardware as possible, at the user's own risk.** One flag for programs that need raw speed and accept the risks: everything `--unchecked` and `--no-preempt` remove, plus one fixed stack per process as in C (no growth checks; a million processes are no longer cheap), memory taken from a big region and freed only when the program ends (no reference counting; for run-and-exit calculations, never for servers), and a crash ends the whole program. The compiler prints the flag in its output, like any setting that weakens safety. It speeds up compute code; it does little for servers, whose time goes to the kernel's networking (a fully unchecked server measured within noise of the normal build).
42. **GPU functions**: functions marked to run on the graphics card (for example `gpu fn`), compiled by LLVM to NVIDIA or AMD GPU code, or to Metal for Apple chips, and run over millions of values at once, with the runtime copying data to and from the card. BinX's compute functions (math on lists of numbers, no I/O) already fit this model. For simulations, science (DNA, physics), machine learning and game math such as transforming triangles.
43. **A Redis-style server in the showcase**: an in-memory key-value server speaking Redis's protocol (RESP), with GET, SET, DEL, INCR and key expiry. One process owns the map and connection processes send it commands over channels, as Redis runs every command on one thread; a sharded version spreads keys over one store process per CPU core. Benchmarked with `redis-benchmark` against Redis and Dragonfly on Linux. Saving to disk waits for file support (item 21).


## Production readiness

The path to running systems at Erlang's scale (as at WhatsApp or Discord).

15. ~~**Linux** on 64-bit ARM (epoll instead of kqueue)~~ ✅ Raspberry Pi, AWS Graviton and other ARM servers. The whole test suite passes on Linux, with and without clang (`ci/linux/test.sh`).
    - **Next: Intel and AMD (x86-64).** BinX's code generator writes ARM assembly, so this needs a second back end: the largest remaining piece of platform work, since most cloud servers are x86-64.
    - **Cross-compiling**: `binx build --target linux-arm64` on a Mac, to build Linux programs without a Linux machine.
    - **TLS/HTTPS** (separate item, still to come). Until then, a BinX server sits behind a proxy (Caddy, nginx) for HTTPS.
16. **Supervisors, links and monitors**, as in Erlang/OTP: a process can watch another and learn when it dies, and supervisors restart crashed processes automatically, in trees with restart strategies ("let it crash, and heal"). Builds on the crash isolation that already exists.
17. **Distribution**: processes on different machines send each other messages as if they were local, with node discovery and failure detection.
18. **Hot code reloading**: deploy new code to a running server without dropping its connections.
19. **Observability**: inspect a live system: process counts, mailboxes, memory per process, tracing of messages and calls, metrics export.

## Science and data work

For example DNA sequencing and analysis. These are the general building blocks; the DNA-specific parts (FASTQ/FASTA reading, 2-bit base packing, k-mers, alignment) belong in a `dna` package built on them.

20. **Numbers**: ~~`Float` (64-bit floating point, with math functions) for science~~ (done: `Float` and the `math` module), and ~~an exact `Decimal`~~ (done) for money and business: base-10 math with up to 38 digits as in COBOL (`0.1 + 0.2` is exactly `0.3`), `+ - * /` working directly, rounding always explicit (`x.round(2, half_even)`), and overflow stopping with an error rather than silently losing digits. Precision comes from the type, never from a mode that would change what `+` means elsewhere in the program.
    - Built on it, a **`cobol` package** (not part of the language) would make BinX a modern replacement for COBOL: fixed-width record layouts like COBOL copybooks, packed decimal (COMP-3) and EBCDIC conversion to read mainframe data files as they are, `PIC`-style number formatting, interest and day-count calculations, and report generation.
    - **The benchmark that proves it**: the same job in GnuCOBOL and in BinX with the `cobol` package, side by side on the same machine. Read a multi-gigabyte file of 100-byte mainframe records (EBCDIC text, COMP-3 packed balances, big-endian counts; generated by `bench/cobol/make_data.py`, which also writes the correct totals), then total the balances exactly, count negative balances and record types, and sum the transaction counts. Both programs must print the same totals as `<file>.expected.json`. BinX's goal is to be faster than COBOL here, then to split the file across all CPU cores (item 23), which a COBOL batch job doesn't do. Needs files (item 21) and the `cobol` package first.
