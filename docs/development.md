# Developing BinX

This guide is for working on BinX itself: the compiler, the runtime and the standard library.

## Overview

```
app.bx ──► lexer ──► parser ──► type checker ──► code generator ──► app.s ──► cc ──► app
           tokens     AST        types, calls      ARM64 assembly        + runtime (C, asm)
```

The compiler is written in Rust and has no dependencies beyond the standard library. It produces AArch64 assembly for macOS (Mach-O). The system `cc` assembles it and links it with the runtime, which is embedded in the `binx` binary and written to a temporary folder at link time.

## Repository layout

| Path | What it is |
|---|---|
| `src/main.rs` | Command line, module loading (`import`), linking. `STD` lists the standard modules and `RUNTIME` the runtime files. |
| `src/lexer.rs` | Text to tokens. Handles newlines-as-statement-ends, string interpolation and single-quoted strings. Keywords are in `lex_range`. |
| `src/parser.rs` | Recursive-descent parser producing the AST. Precedence runs from `expr` (`??`) down through `or`, `and`, `not`, comparison, `+ -`, `* / %` and unary to postfix. |
| `src/ast.rs` | The syntax tree. Every expression has an `id` that indexes the checker's tables. |
| `src/check.rs` | The type checker. It infers types, checks mutability, returns and `match` exhaustiveness, resolves what every call means (`Callee`), and produces `Checked`. `STR_METHODS` lists the built-in string methods. |
| `src/codegen.rs` | The code generator: AST plus `Checked` to assembly. Also generates JSON encoders and decoders per type, and the frame tables used for crash cleanup. |
| `src/diag.rs` | Error messages with source snippets (`Diag`, `SourceMap`). |
| `runtime/bx.h` | Shared runtime definitions: heap layouts, `BxWorker`, `BxProc`. |
| `runtime/runtime.c` | Reference counting, copy-on-write, strings, lists, printing, networking primitives and panics. |
| `runtime/sched.c` | The process scheduler, channels, stack growth, kqueue I/O, timers, preemption, deadlock detection and crash isolation. Also `main()`. |
| `runtime/switch.s` | Assembly for switching between processes. |
| `runtime/http.c`, `runtime/json.c` | Fast C helpers for the `http` and `json` modules. |
| `std/*.bx` | The standard library, in BinX. |
| `examples/` | Example programs, each with its expected output (`.out`). They're the test suite. |
| `tests/examples.rs` | Runs every example and compares the output. |
| `bench/compute/` | Number-crunching benchmarks in BinX, C, Rust and Go. |
| `bench/compare/` | Concurrency benchmarks (a million processes, and the JSON server) against Go, Rust, Erlang and Elixir. |
| `docs/` | This documentation. |

## Building and testing

```sh
cargo build --release          # the compiler: target/release/binx
cargo test --release           # every example, checked and --unchecked
```

`cargo test` compiles and runs every `examples/*.bx` that has a `fn main()` and compares its standard output with `examples/<name>.out`. Every program that isn't expected to panic runs **twice**, once normally and once with `--unchecked`, and both runs must print the same output. A program that runs longer than 60 seconds fails.

Directives in an example's comments control the test:

| Directive | Effect |
|---|---|
| `# test-panic: <message>` | The program must exit with status 101, and stderr must contain `<message>`. It runs in checked mode only. |
| `# test-env: NAME=value` | Sets an environment variable for the run, e.g. `BINX_WORKERS=1`. |
| `# test-checked-only` | Doesn't run under `--unchecked`, for programs that rely on the checks (like `crash.bx`). |

To add a test, write `examples/thing.bx`, check its output by hand once, and save it:

```sh
./target/release/binx run examples/thing.bx > examples/thing.out
```

### Memory leak checks

Every example should report zero leaks with macOS's `leaks` tool:

```sh
./target/release/binx build examples/users.bx -o /tmp/users
leaks --atExit -- /tmp/users | tail -3
```

Do this after any change to reference counting, copy-on-write or crash cleanup.

### Benchmarks

```sh
zsh bench/compute/run.sh                 # fib, primes, sieve, matmul: binx, binx --unchecked, C, Rust, Go
ROUNDS=7 zsh bench/compute/run.sh sieve  # one program, more rounds
zsh bench/compare/run.sh                 # concurrency vs Go, Rust, Erlang, Elixir (needs wrk, go, erlang, elixir)
```

`bench/compute/run.sh` refuses to report results unless every language prints the same answer. Run benchmarks on a quiet machine, close heavy apps and containers, and compare medians or best-of-N rather than single runs.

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
- **Frame tables.** For every function the compiler emits which frame slots hold references, and which temporaries are live at each call site. When a process panics, the runtime walks its stack with these tables and releases everything, so crashes leak nothing.

## Adding things

### A new string method

1. Write the C function in `runtime/runtime.c`, e.g. `BxStr *bx_str_reverse(BxStr *s)`. Follow the ownership rules of the existing `bx_str_*` functions.
2. Add an entry to `STR_METHODS` in `src/check.rs` with its name, C symbol, parameter types and result type.
3. Add an example using it, with the expected output, and document it in `docs/language.md`.

The checker and code generator handle calls through `STR_METHODS` generically.

### A new standard-library module

1. Write `std/<name>.bx`. Use `extern fn` for anything that needs C, and wrap it in safe BinX functions: return optionals for anything that can fail. `extern fn`s are private to the module automatically.
2. Implement the C side in the runtime (a new `runtime/<name>.c` must also be added to `RUNTIME` in `src/main.rs`).
3. Add `("<name>", include_str!("../std/<name>.bx"))` to `STD` in `src/main.rs`.
4. Add an example and document it in `docs/stdlib.md`.

Functions that can block must park the calling process (see `std/net.bx`, `std/time.bx` and `bx_park`), never block the worker thread.

### A new keyword or statement

1. **Lexer:** add a `Tok` variant, its `describe()` text, and the word in `lex_range`. If a line can't end after it, add it to `continues_line`.
2. **AST:** add the node to `src/ast.rs`.
3. **Parser:** parse it in `stmt` or `primary`, with a helpful `Diag` and `.help(...)` for the likely mistakes.
4. **Checker:** type it in `src/check.rs`, rejecting misuse with clear messages.
5. **Code generator:** emit it in `src/codegen.rs`. If it introduces references, follow the ownership rule and make sure crash cleanup can see them (frame tables).
6. **Tests:** an example covering the normal case and the edge cases, plus `# test-panic` examples for runtime errors.
7. **Docs:** `docs/language.md`, including the keyword table.

### Changing the syntax

Only the lexer and parser know how code looks. Everything after the AST is independent of syntax. To change a keyword or a block style, edit `src/lexer.rs` and `src/parser.rs`, then update the examples, the standard library (`std/*.bx`) and these docs. The test suite will show anything missed.

## Conventions

- **Error messages are part of the language.** Say what's wrong in plain words, point at the exact span, and add a `.help(...)` with the fix. Anticipate habits from PHP and other languages.
- **Every feature gets an example** in `examples/`, run by `cargo test`.
- **Safety first.** A new optimization must keep every check that it can't *prove* unnecessary, and must never change a program's output. Run the tests in both modes, and the leak checks.
- **Measure, don't guess.** Performance changes come with before and after numbers from `bench/`.
- **Runtime C code** compiles cleanly with `cc -Wall -Wextra`.
