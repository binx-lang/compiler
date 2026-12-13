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
- **Runtime checks.** Overflow, division by zero, out-of-bounds indexes, bad string slices and runaway recursion cause a `panic: ... (at file.bx:N)` instead of continuing with wrong data.
- **Crash isolation, as in Erlang.** A panic stops only the process it happens in. The runtime releases everything that process held (the compiler emits a table of where each function keeps its references) and closes the sockets it was using; the rest of the program goes on. A web server whose handler crashes on one request keeps serving every other request, with no memory leaked (`examples/crash.bx`). A panic in `main` still ends the program with exit status 101.

## Status

| Benchmark: fib(40), M1 Mac | Time | Peak memory | Binary |
|---|---|---|---|
| C (`cc -O2`) | 0.31 s | 1.4 MB | 33 KB |
| BinX milestone 1 | 0.90 s | 1.4 MB | 34 KB |
| BinX now (Int variables in registers) | 0.67 s | 1.4 MB | 34 KB |

Memory use and binary size already match C.

A stress test that creates and frees 6 million objects peaks at 1.8 MB of RAM. C is still about 2× faster on fib: BinX checks every call for stack growth and for its turn to yield to other processes, checks every addition for overflow, and still keeps temporaries on the stack. Closing that gap is milestone 7.

**Concurrency** (`bench/compare`: the same programs in each language, all run natively on the same M1 Mac, medians of interleaved rounds):

| 1,000,000 processes alive at once | Total time | Peak memory |
|---|---|---|
| **BinX** | **1.03 s** | **337 MB** |
| Rust + tokio (stackless tasks) | 1.03 s | 501 MB |
| Go 1.25 (goroutines) | 1.92 s | 2.6 GB |
| Erlang/OTP 29 | 2.30 s | 3.0 GB |
| Elixir 1.20 | 2.78 s | 3.0 GB |

| JSON server, one process per connection | req/s (100 conns) | req/s (2,000 conns) | Memory at 2,000 conns |
|---|---|---|---|
| **BinX** (`std/http`: full request parsing) | 114,000 | 111,200 | **4 MB** |
| Go, `net/http` | 97,500 | 95,000 | 78 MB |
| Go, minimal hand-written HTTP | 109,200 | 104,800 | 189 MB |
| Rust + tokio, minimal hand-written HTTP | 126,300 | 128,600 | 34 MB |
| Erlang/OTP 29 | 94,400 | 86,500 | 151 MB |
| Elixir 1.20 | 94,300 | 86,500 | 165 MB |

BinX now ties Rust on a million processes while using a third less memory, and it beats Go, Erlang and Elixir on both. A BinX process starts with a 256-byte stack that grows when needed, and the process record itself is 72 bytes. On the web server BinX beats Go, Erlang and Elixir and uses the least memory of all, but Rust is still about 12–15% faster. See `bench/compare/README.md` for the method and caveats.

## Roadmap

1. ~~Core: functions, Int/Bool/String, let/var, if/while, type checking, native ARM64 binaries~~ ✅
2. ~~Data: string interpolation, `type` structs, lists, `for`, optionals (`T?`) with `match` and `??`, automatic memory~~ ✅
3. ~~System access: modules and `import`, a standard library in BinX over a small C layer, `net` (TCP), string methods~~ ✅
4. ~~Processes: `spawn`, channels, an M:N scheduler with work stealing, growable stacks (256 bytes to start), per-thread kqueue I/O and timers, deadlock detection~~ ✅
5. ~~Standard library: `http` server and `json` encoding (generated at compile time per type), functions as values~~ ✅
6. ~~JSON web server example built on `http`/`json`, benchmarked against Go, Rust, Erlang and Elixir~~ ✅ (`examples/servers/hello_json.bx`, `bench/compare`)
7. **Optimizing backend**: keep values in registers, avoid needless reference counting and copies, then optionally LLVM. Goal: match or beat Rust's speed.
8. **Stackless processes**: when the compiler can prove how much memory a process needs, it compiles it into a compact state object instead of giving it a stack, with no `async`/`await` in your code. Goal: match or beat Rust's memory per process.
9. ~~**Crash isolation**: a panic stops only its own process (as in Erlang), so one bad request can't take a server down~~ ✅
10. ~~`json.decode`: reading JSON into your own types, for request bodies~~ ✅ (`examples/servers/users_api.bx`: about 120k POST requests/s, 3 MB)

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
