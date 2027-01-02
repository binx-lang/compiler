# Developing BinX

This guide is for working on BinX itself: the compiler, the runtime and the standard library.

The `binx` repository holds the language: the compiler, runtime, standard library, examples, tests, benchmarks and these docs. The website (`site`), the syntax grammar (`editors`) and the package index (`packages`) are separate repositories. Check them out side by side in one folder (`binx/`, `site/`, `editors/`, `packages/`): the website reads the docs and examples from `../binx`.

## Overview

```
app.bx ──► lexer ──► parser ──► type checker ─┬─► code generator ──► app.s  ──┐
           tokens     AST        types, calls  │   ARM64 assembly               ├─► cc ──► app
                                               └─► LLVM generator ──► app.ll ──┘   + runtime (C, asm)
                                                   compute-only functions
```

The compiler is written in Rust and has no dependencies beyond the standard library. It produces ARM64 assembly for macOS and Linux, translated to x86-64 for Linux on Intel and AMD. Functions that only compute also go out as LLVM IR. The system's C compiler (clang) optimizes the IR, assembles everything and links it with the runtime, which is embedded in the `binx` binary, compiled once and kept in `~/.binx/cache`. The linker removes what's unused, so anything nothing calls is left out of the executable.

## Repository layout

| Path | What it is |
|---|---|
| `src/main.rs` | Command line, module loading (`import`), linking. `RUNTIME` lists the runtime files. |
| `src/lexer.rs` | Text to tokens. Handles newlines-as-statement-ends, string interpolation and single-quoted strings. Keywords are in `lex_range`. |
| `src/parser.rs` | Recursive-descent parser producing the AST. Precedence runs from `expr` (`??`) down through `or`, `and`, `not`, comparison, `\|`, `^`, `&`, `<< >>`, `+ -`, `* / %` and unary to postfix. |
| `src/ast.rs` | The syntax tree. Every expression has an `id` that indexes the checker's tables. |
| `src/check.rs` | The type checker. It infers types, checks mutability, returns and `match` exhaustiveness, resolves what every call means (`Callee`), and produces `Checked`. `STR_METHODS` lists the built-in string methods. |
| `src/codegen.rs` | The code generator: AST plus `Checked` to assembly. Also generates JSON encoders and decoders per type, and the frame tables used for crash cleanup. |
| `src/llvm.rs` | The LLVM generator for compute-only functions. `compute_functions` decides which functions qualify (the comment at its top lists the rules); `generate` writes their IR, keeping every safety check. |
| `src/records.rs` | `for rec in b.records(size)`: after the first check, rewrites the loop to read the buffer in place (see "Record views" below), then the program is checked again. |
| `src/outline.rs` | Loop outlining: finds the loops, in functions LLVM doesn't compile whole, that only compute, and turns each into a function of its own for `src/llvm.rs`. Unit tests at the bottom. |
| `src/regprio.rs` | Which variables get registers first: each gets a heat score from how deep in loops it's used, and a variable only takes a register if enough are left for the hotter ones declared after it. |
| `src/x86.rs` | Translates the code generator's ARM64 assembly to x86-64, instruction by instruction, for Intel and AMD Linux. |
| `src/peephole.rs` | Small rewrites of the machine code clang produces from that IR, for what LLVM can't be told: comparisons are written in the order Apple's CPUs run fastest. And of BinX's own: a value is loaded straight into the register it's for, not loaded and then copied. Each rewrite only happens when it provably can't change what the program does; its tests cover both cases. |
| `src/frontend.rs` | Loads a single-file program from memory (no file system), for the playground and `binx interp`. |
| `src/interp.rs` | The interpreter the playground runs programs with: the checked AST compiled to a stack bytecode, run by a VM with explicit frames, so processes can stop at any instruction. Same results as native code; `binx interp file.bx` runs a program with it. |
| `src/stdlib.rs` | The standard library's source, built into the compiler: `STD` lists its modules. |
| `src/pkg.rs`, `src/trust.rs`, `src/signing.rs` | Packages: `binx.json`, `binx.lock` and downloads; lookalike names, waiting versions and what an update changed; signed releases. |
| `src/permissions.rs`, `src/behaviour.rs`, `src/owntext.rs` | Safety: what each package may use; what the program was seen to do (`binx.behaviour`); SQL and HTML made only from text the program wrote. |
| `wasm/` | The playground's WebAssembly module: the files above compiled for `wasm32-unknown-unknown` through `#[path]` modules. `wasm/build.sh` builds it and copies it to `site/public/playground/binx.wasm`. |
| `src/diag.rs` | Error messages with source snippets (`Diag`, `SourceMap`). |
| `src/fmt.rs` | `binx fmt`: a token-based formatter (indentation and spacing rules are listed at its top). It re-lexes its output and refuses to change anything if the tokens differ. Unit tests at the bottom. |
| `src/testrun.rs` | `binx test`: finds the `*_test.bx` files, compiles each once with a `main` that runs one chosen test, and runs every test as its own program, in parallel, with a time limit. |
| `src/textdiff.rs` | GitHub-style line diffs for `binx check --fix` and `binx fmt --check`. |
| `runtime/bx.h` | Shared runtime definitions: heap layouts, `BxWorker`, `BxProc`. |
| `runtime/runtime.c` | Reference counting, copy-on-write, strings, lists, printing, networking primitives and panics. |
| `runtime/sched.c` | The process scheduler, channels, stack growth, kqueue/epoll I/O, timers, preemption, deadlock detection and crash isolation. Also `main()`. |
| `runtime/sandbox.c`, `runtime/hosts.c` | The sandbox (Seatbelt on macOS, Landlock and seccomp on Linux), and strict network mode. |
| `runtime/acts.c`, `runtime/traps.c` | Who does what while the program runs (permissions, `binx.behaviour`), and traps. |
| `runtime/simnet.c` | The simulated network of `binx test --seeds`. |
| `runtime/switch.s` | Assembly for switching between processes. |
| `runtime/deflate.c` | The compressor behind `gzip.compress` (the comment at its top says how it works). Decompressing is in `runtime/fs.c`. |
| `runtime/http.c`, `runtime/json.c` | Fast C helpers for the `http` and `json` modules. |
| `std/*.bx` | The standard library, in BinX. |
| `examples/` | Example programs, each with its expected output (`.out`). They're the test suite. |
| `tests/examples.rs` | Runs every example and compares the output. |
| `tests/packages.rs`, `tests/testrun.rs` | End-to-end tests of the package manager and of `binx test`. |
| `.github/workflows/test.yml` | Runs the whole suite on macOS and Linux for every push and pull request. |
| `bench/` | The benchmarks against C, Rust, Go, Erlang and Elixir, one folder for each: the programs, a `run.sh`, and the results. Its `README.md` lists them. |
| `docs/` | This documentation. The website renders it. |
| `CHANGELOG.md`, `IDEAS.md`, `SECURITY.md` | What changed, ideas not on the roadmap yet, and how to report a vulnerability. |
| `docs/roadmap.md` | Being built now, next and later: one line each, no numbers. What's finished leaves the lists. |

## Building and testing

```sh
cargo build --release          # the compiler: target/release/binx
cargo test --release           # every example, in four modes
```

`cargo test` compiles and runs every `examples/*.bx` that has a `fn main()` and compares its standard output with `examples/<name>.out`. Every program runs in up to **four** modes, and each must print the same output: normally, with `BINX_LLVM=0` (BinX's own back end only), with `--unchecked`, and with `--no-preempt`. Programs expected to panic skip the last two. A program that runs longer than 60 seconds fails. Two more tests check that every `.bx` file in the repository is formatted (`binx fmt --check examples bench std`) and that unused code is refused and fixed by `check --fix`. Run `binx fmt examples bench std` before committing.

Directives in an example's comments control the test:

| Directive | Effect |
|---|---|
| `// test-panic: <message>` | The program must exit with status 101, and stderr must contain `<message>`. It runs in checked mode only. |
| `// test-env: NAME=value` | Sets an environment variable for the run, e.g. `BINX_WORKERS=1`. |
| `// test-checked-only` | Doesn't run under `--unchecked`, for programs that rely on the checks (like `crash.bx`). |
| `// test-needs-preempt` | Doesn't run under `--no-preempt`, for programs that rely on time slicing (like `fairness.bx`). |
| `// test-native-only` | Doesn't run in the interpreter (`binx interp`, the playground's path), for programs that need files or the environment (like `files.bx`). Every other example must give the interpreter the same output as native code. |

Every change comes with a test, and every existing test must still pass: see [CONTRIBUTING.md](../CONTRIBUTING.md). To add a test, write `examples/thing.bx`, check its output by hand once, and save it:

```sh
./target/release/binx run examples/thing.bx > examples/thing.out
```

### Memory leak checks

Every example should report zero leaks with macOS's `leaks` tool. BinX keeps small blocks in its own pools, which `leaks` can't see, so send everything to `malloc` while checking:

```sh
./target/release/binx build examples/users.bx -o /tmp/users
BINX_SYSTEM_MALLOC=1 leaks --atExit -- /tmp/users | tail -3
```

Do this after any change to reference counting, copy-on-write or crash cleanup.

### Benchmarks

```sh
bench/compute.sh                       # those that only calculate: every BinX mode, C, Rust, Go
ROUNDS=7 bench/sieve/run.sh            # one of them, more rounds
bench/json-server/run.sh               # the JSON server (needs wrk, go, erlang, elixir)
```

`bench/compute.sh` refuses to report results unless every language prints the same answer. Run benchmarks on a quiet machine, close heavy apps and containers, and compare medians or best-of-N rather than single runs.

## How the generated code works

The comments at the top of `src/codegen.rs` and `runtime/bx.h` are the detailed reference. The essentials:

- **Values in `x0`.** Every expression leaves its result in `x0`. Temporaries go on the stack, 16 bytes each.
- **Frames.** `x29` is the frame base. `[x29]` holds the saved `x29`, `[x29+8]` the return address, and `[x29 + 16 + 8k]` local slot `k`.
- **Registers.** `Int`/`Bool` variables live in callee-saved registers `x19`–`x26` when possible. Loops that call nothing may also use `x4`–`x7` and `x11`–`x15`. `x28` always points at the current worker (`BxWorker`). `x27` is scratch around C calls.
- **Reference counting.** Every expression produces an owned (+1) reference. Whoever receives it stores it or releases it. Reading into a value (`user.name`, `xs[i]`) borrows it with no count traffic. Copy-on-write: a value with a count above 1 is copied before it's changed (`bx_make_unique`).
- **Heap layouts.** String `{rc, desc, len, bytes}`, List `{rc, desc, len, cap, items}`, Struct `{rc, desc, fields...}`. See `bx.h`.
- **Stack checks and preemption.** Each function prologue and each loop back-edge compares `sp` with the worker's limit (`ldr x9, [x28]; cmp sp, x9; b.lo ...`). On failure it calls `bx_morestack`, which either grows the stack (by moving it to a block twice the size) or yields if the monitor asked for preemption.
- **C calls.** Calls into C switch to the worker's own system stack first (`ccall`), so C code never runs on a tiny process stack.
- **Traps.** Overflow, bounds and division checks branch to a per-function trap label that calls `bx_panic` with the message and source location. `Gen::checks` is false for user code under `--unchecked`.
- **LLVM compute functions.** A function qualifies when it only uses `Int`, `Bool`, `List[Int]`, `List[Bool]` and `List[Byte]`, and only calls other such functions (see `src/llvm.rs`). Its BinX-side symbol stays an ordinary function that owns the arguments and calls the LLVM code through `_bx_compute_call` (`runtime/switch.s`), which switches to the process's compute stack. LLVM code reserves `x27`/`x28`, checks the time slice through `_bx_compute_slow`, and panics through `bx_compute_panic`. Lists it creates are registered with the process (`bx_cref_*` in `sched.c`) until the function returns, so crash cleanup releases them. In checked builds, recursive functions without loops stay on the own back end, which is faster for them. Strings can be parameters, read with `len()` and `byte(i)` only.
- **Loop outlining.** In a function that stays on the own back end (it prints, reads files, builds strings), a loop that only computes is compiled by LLVM anyway (`src/outline.rs`). The loop becomes a function `NAME$loopN` whose parameters are the variables it uses from around it. LLVM receives them through one pointer to an "environment": 16-byte cells on the process stack, which `outline_call` in `codegen.rs` fills. After the call, it loads back the scalars the loop changed. Lists the loop writes into are made unshared before the call (`make_unique_at`), so LLVM writes in place; the loop can't push, so they can't move. Loops with `return` or `spawn`, or that push, stay where they are.
- **Checks tested once before a loop.** In LLVM code, `range_loop` looks for checks it can do once, before a `for i in a..b`. If they all pass, a copy of the loop without those checks runs; if not, the normal loop runs and stops at the same pass and line it always would. It covers indexes that move with `i` (`xs[i + 1]`, `s.byte(2 * i)`: in bounds on the first and last pass means always), indexes with a known largest value (`xs[s.byte(i)]`, or `xs[k]` where the loop only sets `k = ... & mask`), and counters that change by a step of known range at most once per pass (`n++`, `t += s.byte(i) - 33`: the first value plus the passes times the step must fit). `examples/guard_*.bx` test that the checked copy takes over when the test fails.
- **Loops over fixed-size records.** `record_loop` in `llvm.rs` finds `while at + size <= b.len() { ... at += size }` over a Bytes or String `b`: `at += size` is the last statement and `at`'s only change, `b` isn't changed in the loop, and `size` is a number or an unchanged variable. While `0 <= at` and `at + size <= b.len()`, a read at `at + c` of `w` bytes (`b.byte`, `b.int32_be`, ...) with `c + w <= size` is inside the record, and no `at + c` with `c <= size` overflows. `while_stmt` tests that once before the loop (`size` covers every read and is at most 2^32, `0 <= at <= b.len()`); if it holds, a copy runs without those bounds checks and with plain adds, and tells LLVM the facts (`llvm.assume`: `0 <= at < 2^62`, `at + size <= len`) so the checks inside functions inlined there, like `cobol.packed(b, at + 10, 8)`, fold away too. If not, the normal loop runs. It's what Rust's `chunks_exact` gives. Tested by `examples/records.bx` (every mode prints the same) and two cases in `tests/errors.rs` (a read past its record stays checked; a negative start runs the checked loop).
- **Record views.** `src/records.rs` rewrites `for rec in E.records(n) { body }` after the first check, so warnings and unused names are those of the code as written. The loop becomes `for $riK in 0..($rbK.len() / $rsK)` with `let $raK = $riK * $rsK` (the record's start). When every use of `rec` is a read (`rec.byte(i)`, a fixed-width read, `rec.len()`, or passing `rec` to a function that only does that with it), each read `rec.READ(i)` becomes `if i >= 0 and i <= $rs - W { $rb.READ($ra + i) } else { $rb.$oob_read(i, W, $rs) }`: the internal `$oob_byte`/`$oob_read` stop with exactly the error a copy of the record gives, at the same place, in every back end. A function receiving `rec` gets a clone `name$rK` taking `(buffer, start, size)`; `shown_name` hides the suffix in messages. Any other use copies the record instead (`let rec = $rb.slice($ra, $ra + $rs)`). The rewrite records the ids it builds that can't overflow or go out of range by construction (`Checked::proven`: the start, the count, `$rs - W`), and each guard (`Checked::guards`), so `range_loop` in `llvm.rs` tests all of a loop's guards once before it (the copy without them runs when they hold) and a constant size is put back inside the loop for LLVM to fold. A size under 1 stops at the size, as `records` does. Tested by `tests/records.rs` (errors in three back ends, no copies in the generated code, warnings, coverage) and `examples/record_views.bx` (every mode prints the same).
- **Float to Int in LLVM code.** `x.to_int()` gives an `Int?`, which compute functions don't have. But `x.to_int() ?? d` and `match x.to_int() { some(n) -> ...  none -> ... }` take it apart at once, so `llvm.rs` compiles the pair as a range test, one conversion and a branch (`to_int_of`, `float_to_int`), and no optional is made. NaN, infinities and values outside `Int` go the `none` way, as in `bx_float_to_int`. Kept in a variable, the optional still leaves the loop on the own back end.
- **Decimals in LLVM code.** In an outlined loop (only there: a Decimal is never a compute function's parameter or result, since BinX's own form of one may need allocating), a Decimal is `{ i128, i64 }`, its coefficient and scale, in registers. `dec_binary` and `dec_method` in `llvm.rs` do the usual cases inline, following runtime/decimal.c exactly: `+`/`-`/comparisons align the scales with the `@bx_pow10` and `@bx_dec_fits` tables (past 38 digits, `+`, `-` and comparisons go to the runtime, which has 256 bits), `*` multiplies in 128 bits when both coefficients fit in 64, and rounding divides in 64 bits when it can. The rest calls the `bx_dec_*_v` functions at the end of decimal.c, which run the runtime's own code on the values. The loop's environment holds BinX's form: `bx_dec_coef_of`/`bx_dec_scale_of` read it on the way in, `bx_dec_pack` makes a new one on the way out, and `outline_call` in codegen.rs releases the one it replaces (`CapKind::Dec`). Tested by `examples/decimal_loops.bx` (checked against Python's `decimal`), four Decimal cases in `tests/errors.rs`, and `decimal_loops_compile_inline` in `tests/cli.rs`.
- **Releases** (`.github/workflows/release.yml`, `install.sh`, `src/update.rs`): bump `version` in Cargo.toml, give CHANGELOG.md a section for the version that says what changed since the one before, merge, then push the tag, which carries that section as its message: `ci/release-notes.sh --tag | git tag -a v<version> --cleanup=whitespace -F -`. GitHub builds one binx per platform and its `.sha256`, installs each with `install.sh`, runs a program and a new project's tests with it, and makes a **draft** release with the text of `ci/release-notes.sh`: a person reads it and publishes it. A pull request that touches the installer or the workflow does all of that except the draft. `ci/release.sh` builds the same files on an ARM Mac with Docker, without GitHub. `install.sh` and `binx self-update` read exactly those file names from the "latest release", so renaming them breaks installing and updates for everyone. Only binaries built with `BINX_RELEASE=1` replace themselves; any other build is "from source" and refuses, wherever it is (`BINX_SELF_UPDATE_ANY=1` overrides that, for testing). The site serves a copy of `install.sh` (`npm run sync`). Tested by `tests/install.rs` and `tests/update.rs`.
- **Editions** (`src/edition.rs`): the list of editions, what each changes, and the reserved-word scan (`reserved_uses`, on tokens, so it also reaches inside strings' `{...}`). `load` in `main.rs` reads each module in its edition: a package's from its own binx.json, your code's from the project's (`OWN_EDITION` overrides it while `binx upgrade --fix` checks the result), the standard library and single files in the newest. `src/upgrade.rs` is `binx upgrade`: it scans the project's files, plans renames (never onto a name in use) and checks the upgraded program compiles before writing. A new edition adds its rules to `edition.rs`, a case to its `upgrade` plan, cases to `tests/errors`, and a test to `tests/editions.rs`.
- **Time-sliced loops and unrolling.** A `for` loop that may run more than 64 turns is emitted twice: a plain copy for at most 64 turns (marked `llvm.loop.unroll.enable`: LLVM copies the body once per turn when it knows the count and the result stays under `UNROLL_SIZE` of its instructions, so loops nested through calls can't multiply without end), and a copy cut into chunks of 4096 turns with the time-slice check between chunks. The chunks hide the trip count from LLVM's own unrolling heuristics, so a small innermost body (`stmt_count` up to `UNROLL_STMTS`, 16) gets `llvm.loop.unroll.count 8` (metadata `!15`). Tested by `time_sliced_loops_unroll_small_bodies` in `tests/cli.rs`.
- **Pausing doesn't touch the program's data.** The time-slice check in LLVM code (an inline `asm` reading the worker's stack limit, and `bx_compute_slow`) is declared `memory(inaccessiblemem: readwrite)`: it only touches the scheduler's memory. That's true because processes share nothing, so no other process writes this one's values while it's paused. LLVM can then keep values (a Bytes' length, a list's items pointer) in registers across the check, and hoist loads out of loops.
- **Tally lists.** `tally_ids` in `llvm.rs` finds lists that are only counters: declared once as `var c = List.filled(n, k)` with `0 <= k <= 2^32`, whose items are only ever changed by adding 1 (`c[i] += 1`, `c[i]++`, `c[i] = c[j] + 1`) and otherwise only read (`len` is the one method allowed). An item then starts at most at 2^32 and grows by 1 per executed statement, so reaching 2^63 would take more than 2^62 additions: over a century at one per nanosecond, and a list belongs to one process. That `+ 1` is compiled without its overflow check. Any doubt keeps the check: a second declaration of the name (another `let`, a `for` variable, a parameter, a pattern), an assignment of the whole list or of an item to anything else, or another method. The ids come from the whole function, so they cover its outlined loops too. Tested by `llvm::tests` (cases on both sides), `tally_lists_skip_only_their_overflow_check` in `tests/cli.rs`, and `examples/tally*.bx` (the check still fires where the rule doesn't apply).
- **Reference counting inline.** `retain_x0` and `release_x0` in `codegen.rs` do the common case in place: a count of 1 or more goes up, or a count above 1 goes down. The runtime is called, out of line, only to free (count 1) and for literals and channels (counts below 0). The function epilogue still calls `bx_release`, because its code is copied to every `return` and can't hold labels.
- **Values lent, not counted.** A function that only looks at an argument (`lookers` in `codegen.rs`: it doesn't give it back as it is, send it away or change it) has a second entrance, `sym$look`, whose caller keeps the value. A variable, or a field inside one, is then passed with no counting: nothing can change it before the function returns. Another value waits on the caller's stack, where a crash finds it, and is let go of afterwards. The ordinary entrance owns its arguments, as `spawn`, a function used as a value and `x = f(x)` need: it calls the other one. The types behind an interface agree on one set of lent arguments, since its function jumps straight to theirs. In `for x in xs` the items aren't counted either: the loop holds the list. `tests/sanitize.rs` (`values_are_never_read_after_they_are_freed`) fills freed memory with garbage, because the C sanitizers don't see the code BinX makes.
- **Answers in two registers.** A function that gives an `Int?`, an `Int!`, or the same with a Float or a Bool, has one more entrance, `sym$bare` (`Way` in `codegen.rs`): the value in x0, and in x1 whether it's there (if not, x0 is 0, or the error). `??`, `match`, a failure that passes up and a call in last place use it, so no box is made. The entrance with the ordinary name calls it and makes the box, for whoever keeps the answer as it is: a variable, a list, a message, a function used as a value.
- **Functions that call nothing have no frame.** `entrance` in `codegen.rs` writes a function once as usual. If it turned out to call nothing, to have no loop that takes turns, no temporaries on the stack and no references to let go of, it's written a second time with its values in registers that a call could overwrite (`x4` to `x7`, `x11` to `x15`): no look at the stack's room, nothing saved. If there are more values than registers, it keeps its frame. Only an error (an overflow, an index outside a list) makes a frame, in the 128 bytes every stack keeps free below it (`RED_ZONE` in `sched.c`), so that the crash finds the caller and lets go of what it held.
- **One of two answers, without a jump.** For `if a > b { n += 100 }` (a comparison of two Ints, no `else`, and a fixed number up to 4095 added to or taken from a variable in a register), `chosen` in `codegen.rs` computes the sum either way and picks with `csel` (`cmov` on Intel). The overflow check comes after: a sum past the end is on the wrong side of the old value, and one that wasn't picked can't be. Tested by `tests/chosen.rs`.
- **Results unwrapped by moving.** `?`, `??` and `match` take an `ok` value with `bx_take_ok`: when the result has one reference (nearly always), the value is moved out and the struct freed, with no counting.
- **Frame tables.** For every function the compiler emits which frame slots hold references, and which temporaries are live at each call site. When a process panics, the runtime walks its stack with these tables and releases everything, so crashes leak nothing.

- **Unused code.** The checker marks a local as used when it's looked up for reading (`lookup`; assignment targets use `lookup_quiet`). When a scope ends (`end_scope`), every `let`/`var` never read becomes a `check::Unused` with a `Fix`, and so does every import that `imports_module` never saw. `main.rs` reports them as errors, and `check_fix` turns the fixes into text edits, repeating until stable.

## Adding things

### A new string method

1. Write the C function in `runtime/runtime.c`, e.g. `BxStr *bx_str_reverse(BxStr *s)`. Follow the ownership rules of the existing `bx_str_*` functions.
2. Add an entry to `STR_METHODS` in `src/check.rs` with its name, C symbol, parameter types and result type.
3. Add an example using it, with the expected output, and document it in `docs/language.md`.

The checker and code generator handle calls through `STR_METHODS` generically.

### A new standard-library module

1. Write `std/<name>.bx`. Use `extern fn` for anything that needs C, and wrap it in safe BinX functions: return optionals for anything that can fail. `extern fn`s are private to the module automatically.
2. Implement the C side in the runtime (a new `runtime/<name>.c` must also be added to `RUNTIME` in `src/main.rs`).
3. Add `("<name>", include_str!("../std/<name>.bx"))` to `STD` in `src/stdlib.rs`.
4. Add an example and document it in `docs/stdlib.md`.

Functions that can block must park the calling process (see `std/net.bx`, `std/time.bx` and `bx_park`), never block the worker thread.

### A new keyword or statement

1. **Lexer:** add a `Tok` variant, its `describe()` text, and the word in `lex_range`. If a line can't end after it, add it to `continues_line`.
2. **AST:** add the node to `src/ast.rs`.
3. **Parser:** parse it in `stmt` or `primary`, with a helpful `Diag` and `.help(...)` for the likely mistakes.
4. **Checker:** type it in `src/check.rs`, rejecting misuse with clear messages.
5. **Code generator:** emit it in `src/codegen.rs`. If it introduces references, follow the ownership rule and make sure crash cleanup can see them (frame tables).
6. **Tests:** an example covering the normal case and the edge cases, plus `// test-panic` examples for runtime errors.
7. **Docs:** `docs/language.md`, including the keyword table.

### Changing the syntax

Only the lexer and parser know how code looks. Everything after the AST is independent of syntax. To change a keyword or a block style, edit `src/lexer.rs` and `src/parser.rs`, then update the examples, the standard library (`std/*.bx`) and these docs. The test suite will show anything missed.

### Test coverage of the compiler

The goal is that every line of the compiler is run by a test. `ci/coverage.sh` builds an instrumented copy (in `target/coverage`, apart from your normal build), runs the whole suite, and writes an lcov file. `ci/coverage-check.py` reports each file's percentage with the lines no test runs, merging the lcov files of several systems: code only macOS or only Linux uses counts as covered when that system's run covers it. CI runs it on both systems for every pull request and fails if the total drops below `ci/coverage-floor`, which only goes up (`--update`) until it reaches 100%.

Most uncovered lines are error paths. The cheapest way to cover one is an example program that makes that mistake, with the expected message in a `// test-panic:` line, a `// case:` in `tests/errors/` for a compile error, or a small unit test next to the code.

## Conventions

- **Error messages are part of the language.** Say what's wrong in plain words, point at the exact span, and add a `.help(...)` with the fix. Anticipate habits from PHP and other languages.
- **BinX's texts stand on their own.** Say what a thing does, and show it; never begin with what it resembles. Another language may be named when it's a fact (a benchmark, a format, a program the tests compare with), or once, to credit an idea. What helps people who come from PHP goes in [their guide](from-php.md). `tests/voice.rs` refuses a page whose title or first paragraph names another language.
- **Every feature gets an example** in `examples/`, run by `cargo test`.
- **Safety first.** A new optimization must keep every check that it can't *prove* unnecessary, and must never change a program's output. Run the tests in both modes, and the leak checks.
- **Measure, don't guess.** Performance changes come with before and after numbers from `bench/`.
- **Runtime C code** compiles cleanly with `cc -Wall -Wextra`.

## The playground

The website's playground runs BinX in the browser with the compiler's own code: the checker and formatter for errors and formatting as you type, and the interpreter (`src/interp.rs`) to run programs, all compiled to WebAssembly in `wasm/`. Native code can't run in a browser, so the interpreter has to give exactly the same output, exit codes and error messages as the native compiler: check that with `binx interp` on the examples after changing either. After changing anything the playground uses, run `wasm/build.sh` (once: `rustup target add wasm32-unknown-unknown`) and commit the new `site/public/playground/binx.wasm` in the site repository.
