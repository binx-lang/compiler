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

## Usage

```sh
cargo build --release
./target/release/binx run   examples/tour.bx                       # compile and run
./target/release/binx build examples/fib.bx -o fib [--emit-asm]    # native executable
./target/release/binx check examples/tour.bx                       # type-check only
```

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
| `src/codegen.rs` | Emits AArch64 assembly with overflow and division checks on every operation. |
| `runtime/runtime.c` | Tiny runtime: printing, string equality and panics. |

## Language (milestone 1)

| Feature | Syntax |
|---|---|
| Functions | `fn name(a: Int, b: Int) -> Int` ... `end`. The last expression is the result. |
| Variables | `let x = 1` (immutable), `var y = 2` (mutable), `y += 1` |
| Types | `Int` (64-bit, overflow-checked), `Bool`, `String` |
| Control flow | `if` / `else if` / `else` / `end` (also usable as an expression), `while` ... `end`, `return` |
| Operators | `+ - * / %`, `== != < <= > >=`, `and or not` |
| Output | `print(a, b, ...)` prints the values joined together, then a newline |
| Comments | `# like this` |

A panic (overflow, division by zero) prints `panic: ... (line N)` and exits with status 101.

## Status

| Benchmark: fib(40), M1 Mac | Time | Peak memory | Binary |
|---|---|---|---|
| C (`cc -O2`) | 0.31 s | 1.4 MB | 33 KB |
| BinX milestone 1 | 0.90 s | 1.4 MB | 34 KB |

Memory use and binary size already match C. The speed gap comes from the deliberately simple code generator: every value goes through the stack and there is no register allocation. Optimization is a planned milestone.

## Roadmap

1. ~~Core: functions, Int/Bool/String, let/var, if/while, type checking, native ARM64 binaries~~ ✅
2. Data: string interpolation and concatenation, `type` structs, lists, `for`, optionals (`T?`) with `match`, and automatic memory (reference counting optimized at compile time)
3. C interop: calling system functions (sockets, files)
4. **Processes**: `spawn`, channels, an M:N scheduler and a kqueue/epoll event loop. Code looks blocking; only the process waits.
5. Standard library: `http` and `json` (JSON code generated at compile time per type)
6. JSON web server example, benchmarked against Go, Rust and Elixir
7. Optimizing backend: register allocation, then optionally LLVM

### Concurrency design (milestone 4)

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

- **Isolated processes**, as in Erlang: each process owns its data, and processes talk by sending messages. There's no shared mutable memory, so data races and locks don't exist. Each process's own memory is only ever touched by one thread, so reference counting needs no atomic operations.
- **Small growable stacks**, as in Go: each process starts with about 2 KB, and the stack grows when needed. Function prologues include a 2-instruction stack check. BinX has no pointers into the stack, so stacks can always be moved safely.
- **M:N scheduler**: one OS thread per CPU core with work stealing. Preemption happens at function calls and loop back-edges (as in Erlang's reductions), so one busy process can't freeze the others.
- **No async/await**: I/O looks blocking, but under the hood it parks the process on kqueue or epoll.
- **Target**: about 1M idle processes in roughly 2–3 GB of RAM, similar to Go and Erlang. This is to be measured, not promised.
