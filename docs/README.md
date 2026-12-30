# BinX documentation

BinX is a language that's a pleasure to write, with the power to run millions of processes in very little memory. It compiles to native machine code, and has no garbage collector.

| Guide | What it covers |
|---|---|
| [Getting started](getting-started.md) | Installing, your first program, and your editor |
| [BinX for PHP developers](from-php.md) | PHP on the left, BinX on the right: variables, strings, arrays, classes, `null`, errors, debugging and a web endpoint |
| [FAQ](faq.md) | Why BinX has no classes, no `null`, no `try`/`catch` and no garbage collector, how fast it really is, and other questions |
| [Language reference](language.md) | Every keyword, type, operator and statement, with examples |
| [Generics and interfaces](generics-and-interfaces.md) | Code written once for many types, explained from the start: `interface Cache`, `type FileCache implements Cache`, `Page[Order]`, `fn first_or[T]` |
| [Settings and attributes](attributes.md) | `@inline`, `@unchecked`, `@checked`, `@ignorable`, `@sql` and `@trusted` on functions, `#[Sensitive]` on types and fields, `#[Tag]` anywhere, and the `// test-panic:` marker: what each does, where it goes, and its equivalent in other languages |
| [Specification](spec.md) | The exact definition of BinX, precise enough to write a second compiler from: the [grammar](spec-grammar.md) and the [semantics](spec-semantics.md), every example tested |
| [Requests, forms and routes](web.md) | Answering web requests: routes, forms, uploads, cookies |
| [Standard library](stdlib.md) | `net`, `http`, `json`, `time`, `crypto` and every other module |
| [Databases](databases.md) | Rows that fill your types, values inside the SQL, queries checked against your migrations when they compile, and writing a driver |
| [SQLite](sqlite.md) | A database in a file, built in: queries, transactions, prepared statements, backups, time limits and pools |
| [Calling other servers: the HTTP client](http-client.md) | `http.get(url)`: tokens, JSON, forms, time limits, retries, redirects, kept connections, several requests at once, mutual TLS, proxies, tracing, and fakes for tests |
| [Concurrency](concurrency.md) | Processes, channels and how the scheduler works |
| [When work gets stuck](stuck-work.md) | Landmarks and `binx guard`: be told when work stops moving or the program freezes |
| [Keeping a server open for everybody](server-limits.md) | The limits that every server has by itself: why, and how to raise them |
| [Security made easy](security-guide.md) | The practical guide: forms, SQL, secrets, packages, and locking a program down |
| [Safety and security](security.md) | What BinX guarantees, which checks run, and what `--unchecked` gives up |
| [The promise: your code keeps working](stability.md) | What never breaks when you update BinX, how editions work, and what the promise doesn't cover |
| [For systems that can't fail](critical-systems.md) | What BinX guarantees for payment, control, telecom or medical software: memory, real-time, the boundary with C, supply chain, compatibility, and the gaps |
| [Critical mode](critical-mode.md) | `"critical": true` in `binx.json`: loops, waits, queues and memory all need a limit, and code that breaks a rule isn't built |
| [How memory works](memory.md) | No garbage collector: reference counting, copy-on-write, what it costs, and when each value is freed |
| [Testing](testing.md) | `binx test`, `assert`, `assert_eq` and `panic` |
| [The sandbox](sandbox.md) | `"sandbox"` in `binx.json`: the operating system stops the program from doing more than it declared (other files, the network, starting other programs). `"strict_network"`: the only servers it may connect to |
| [Network failures you can replay](network-faults.md) | `binx test --seeds --faults`: a simulated network that delays, splits, drops and refuses, by a seed, so network bugs are found and replayed exactly |
| [Measuring speed](speed.md) | `binx bench` (how fast is it), `binx profile` (where the time and memory go, as a flame graph) and the speed settings |
| [Error messages](errors.md) | Every error BinX reports, with a program that causes it and how to fix it |
| [Protocol Buffers](protobuf.md) | `binx protoc`: BinX code from `.proto` files, the bytes Google's libraries write, and talking with programs in other languages |
| [Packages](packages.md) | `binx.json`, `binx add`, versions, `binx.lock`, and making your own package |
| [Using C libraries](c-libraries.md) | `extern fn`: a package that brings C code, what crosses over, and what holds C in place |
| [Deploying](deploying.md) | Copying a program to a server or a container, what the server needs, `--system-libc`, and the errors you can see when a program won't start |
| [Every setting](settings.md) | Everything you can change, in one place: `binx.json`, command-line flags, profiles (`go`, `rust`, `c`), settings on a function, run-time limits and environment variables |
| [Editors and autocomplete](editors.md) | Setting up VS Code, Neovim, Helix and others; what autocomplete offers and when; warnings; the playground |
| [Command line](cli.md) | `binx build`, `run`, `check` (and `--fix`), `fmt` and `test`, every flag, and environment variables |
| [What BinX is good for](use-cases.md) | The kinds of programs BinX suits best, and the ones it doesn't (yet) |
| [Writing BinX with an AI assistant](ai-assistants.md) | The BinX skills and `binx mcp`, so an assistant writes BinX the way the compiler accepts it, and checks, runs and tests it |
| [Developing BinX](development.md) | How the compiler and runtime are built, tests, benchmarks, and how to add a feature |

A first taste:

```
import http

type Hello {
  message: String
  version: Int
}

fn route(req: http.Request) -> http.Response {
  match req.path {
    "/" -> http.json(Hello(message: "Hello from BinX!", version: 1))
    _ -> http.text("not found").status(404)
  }
}

fn main() -> ! {
  http.serve(8080, route)?
}
```

```sh
binx build server.bx -o server
./server            # a native web server: each connection gets its own process
```

> **Status:** BinX is young. It runs on macOS (Apple Silicon) and on Linux, both on ARM (Raspberry Pi, ARM servers) and on Intel/AMD (x86-64, most cloud servers), and its syntax may still change until the first release, 0.1.0 ([what's promised from then on](stability.md)).
