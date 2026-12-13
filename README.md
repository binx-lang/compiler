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
| `src/codegen.rs` | Emits AArch64 assembly: overflow, division and bounds checks, plus reference counting. |
| `runtime/runtime.c` | Small runtime: memory (reference counts, copy-on-write), strings, lists, printing and panics. |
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
| Variables | `let x = 1` (immutable), `var y = 2` (mutable), `y += 1` |
| Types | `Int` (64-bit, overflow-checked), `Bool`, `String`, `List[T]`, optionals `T?`, and your own `type`s |
| Your own types | `type User` + `name: String` lines + `end`; create with `User(name: "Ana")` or `User("Ana")` |
| Lists | `[1, 2, 3]`, `xs[0]` (bounds-checked), `xs.len()`, `xs.push(4)` |
| Strings | `"Hello, {name}!"` interpolation, `a + b`, `s.len()` (bytes), `==` |
| Optionals | `none`; a `T` converts to `T?` automatically; unwrap with `match` or `x ?? default` |
| Control flow | `if` / `else if` / `else` / `end` (also an expression), `while`, `for x in list`, `for i in 0..10`, `break`, `continue`, `return` |
| match | `match value` + `pattern -> result` lines + `end`. Patterns: `some(x)`, `none`, numbers, strings, `true`/`false`, `_`. Must handle every case. |
| Operators | `+ - * / %`, `== != < <= > >=`, `and or not`, `??` |
| Output | `print(a, b, ...)` prints the values joined together, then a newline |
| Comments | `# like this` |

### Values, memory and safety

- **Everything is a value.** `var b = a` followed by `b.age = 5` never changes `a`. Copies are cheap: they share memory until one side changes (copy-on-write).
- **Automatic memory without a garbage collector.** Heap values are reference counted and freed the moment they're no longer used. Value semantics make reference cycles, and therefore leaks, impossible. Every example passes macOS's `leaks` checker.
- **No null.** Only `T?` can be `none`, and the compiler refuses to read a field of a `T?` before you check it.
- **Runtime checks.** Overflow, division by zero and out-of-bounds indexes stop the program with `panic: ... (line N)` and exit status 101, instead of continuing with wrong data.

## Status

| Benchmark: fib(40), M1 Mac | Time | Peak memory | Binary |
|---|---|---|---|
| C (`cc -O2`) | 0.31 s | 1.4 MB | 33 KB |
| BinX milestone 1 | 0.90 s | 1.4 MB | 34 KB |

Memory use and binary size already match C. A stress test that creates and frees 6 million objects peaks at 1.8 MB of RAM. The speed gap comes from the deliberately simple code generator: every value goes through the stack and there is no register allocation. Optimization is a planned milestone.

## Roadmap

1. ~~Core: functions, Int/Bool/String, let/var, if/while, type checking, native ARM64 binaries~~ ✅
2. ~~Data: string interpolation, `type` structs, lists, `for`, optionals (`T?`) with `match` and `??`, automatic memory~~ ✅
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
