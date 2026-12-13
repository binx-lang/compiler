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
| Variables | `let x = 1` (immutable), `var y = 2` (mutable), `y += 1` |
| Types | `Int` (64-bit, overflow-checked), `Bool`, `String`, `List[T]`, optionals `T?`, and your own `type`s |
| Your own types | `type User` + `name: String` lines + `end`; create with `User(name: "Ana")` or `User("Ana")` |
| Lists | `[1, 2, 3]`, `xs[0]` (bounds-checked), `xs.len()`, `xs.push(4)` |
| Strings | `"Hello, {name}!"` interpolation, `a + b`, `==`, and the methods `len` (bytes), `starts_with`, `ends_with`, `contains`, `find` (→ `Int?`), `slice(a, b)`, `split(sep)`, `trim`, `lower`, `upper`, `replace(a, b)`, `to_int` (→ `Int?`) |
| Optionals | `none`; a `T` converts to `T?` automatically; unwrap with `match` or `x ?? default` |
| Control flow | `if` / `else if` / `else` / `end` (also an expression), `while`, `for x in list`, `for i in 0..10`, `break`, `continue`, `return` |
| match | `match value`, then arms, then one `end`. An arm is `pattern -> statement`, or `pattern ->` followed by lines up to the next arm. Patterns: `some(x)`, `none`, numbers, strings, `true`/`false`, `_`. Must handle every case. |
| Modules | `import net` (standard library) or `import shapes` (loads `shapes.bx` next to your file). Use them as `shapes.square(5)` or `shapes.Rect(...)`. |
| Method calls | `x.f(a)` calls `f(x, a)`, looking first in the module that defines `x`'s type: `conn.write("hi")`, `rect.area()` |
| Operators | `+ - * / %`, `== != < <= > >=`, `and or not`, `??` |
| Output | `print(a, b, ...)` prints the values joined together, then a newline |
| Processes | `spawn f(a, b)` runs `f` as a lightweight process. Arguments are copied, so processes never share data. |
| Channels | `let ch: Channel[Int] = channel()`, `ch.send(x)` (never blocks), `ch.receive() -> Int?` (waits; `none` once closed and empty), `ch.close()`, `for x in ch` |
| Comments | `# like this` |

### Standard library

| Module | What |
|---|---|
| `net` | TCP: `net.listen(port) -> Listener?`, `listener.accept() -> Conn?`, `conn.read() -> String?`, `conn.write(s) -> Bool`, `conn.close()`. Calls that would block park only the calling process. |
| `time` | `time.now_ms() -> Int`, `time.sleep(ms)`, which parks only the calling process |

The standard library is written in BinX (`std/`). Only standard-library modules may declare `extern fn`, which calls into the small C runtime. Your own code can't reach raw system calls or pointers, only the safe wrappers.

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

Memory use and binary size already match C.

A stress test that creates and frees 6 million objects peaks at 1.8 MB of RAM. The speed gap on fib comes from the deliberately simple code generator: every value goes through the stack and there is no register allocation. Optimization is a planned milestone.

**Concurrency** (`bench/compare`: the same programs in each language, all run natively on the same M1 Mac, medians of interleaved rounds):

| 1,000,000 processes alive at once | Total time | Peak memory |
|---|---|---|
| **BinX** | 2.5 s | 2.2 GB |
| Go 1.25 (goroutines) | 3.0 s | 2.1 GB |
| Erlang/OTP 29 | 2.9 s | 2.0 GB |
| Elixir 1.20 | 3.6 s | 2.1 GB |
| Rust + tokio (stackless tasks) | 1.2 s | 0.5 GB |

| JSON server, one process per connection | req/s (100 conns) | req/s (2,000 conns) | Memory at 2,000 conns |
|---|---|---|---|
| **BinX** (`examples/servers/hello_json.bx`) | 86,700 | 83,700 | **7 MB** |
| Go, `net/http` | 78,300 | 80,300 | 78 MB |
| Go, same minimal HTTP as BinX | 87,200 | 84,000 | 194 MB |
| Rust + tokio, same minimal HTTP | 97,500 | 90,600 | 34 MB |
| Erlang/OTP 29 | 84,500 | 74,800 | 155 MB |
| Elixir 1.20 | 83,800 | 75,600 | 178 MB |

Rust's tokio tasks are compiled into state machines with no stack of their own, which is why they need the least memory per task. BinX, Go and the BEAM give every process a real stack, and that's what makes plain blocking-style code possible. See `bench/compare/README.md` for the method and caveats.

## Roadmap

1. ~~Core: functions, Int/Bool/String, let/var, if/while, type checking, native ARM64 binaries~~ ✅
2. ~~Data: string interpolation, `type` structs, lists, `for`, optionals (`T?`) with `match` and `??`, automatic memory~~ ✅
3. ~~System access: modules and `import`, a standard library in BinX over a small C layer, `net` (TCP), string methods~~ ✅
4. ~~Processes: `spawn`, channels, an M:N scheduler with work stealing, growable 2 KB stacks, kqueue I/O and timers, deadlock detection~~ ✅
5. **Standard library**: `http` and `json` (JSON code generated at compile time per type)
6. JSON web server example built on `http`/`json`, benchmarked against Go, Rust, Erlang and Elixir (harness ready in `bench/compare`)
7. Optimizing backend: register allocation, then optionally LLVM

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
- **Small growable stacks**, as in Go: each process starts with about 2 KB, and the stack grows when needed. Function prologues include a 2-instruction stack check. BinX has no pointers into the stack, so stacks can always be moved safely.
- **M:N scheduler**: one OS thread per CPU core with work stealing. Preemption happens at function calls and loop back-edges (as in Erlang's reductions), so one busy process can't freeze the others.
- **No async/await**: I/O looks blocking, but under the hood it parks the process on kqueue or epoll.
- **Deadlock detection**: if every process is waiting on a channel and no I/O or timer can wake one, the program stops with a clear `panic: deadlock` instead of hanging forever.
- **Measured**: 1M live processes in about 2.2 GB, on par with Go and Erlang (see Status).
