# What BinX is good for

BinX combines three things that rarely come together: code as simple to read as PHP or Visual Basic, native speed close to C and Rust, and Erlang-style concurrency with millions of cheap, isolated processes. It's strongest where those three meet.

## Where it shines

**Web services and APIs.** This is what BinX was built around. Each connection gets its own process, so handlers are written as plain top-to-bottom code with no `async`/`await` and no callbacks. A crash in one request stops only that request. JSON encoding and decoding are generated at compile time for your own types. Measured on an M1 Mac, a BinX JSON server answers about 130,000 requests per second in 5 MB of memory, faster than the same server in Go, Erlang and Elixir, and in about a seventh of Rust's memory.

**Real-time and connection-heavy servers.** Chat, notifications, multiplayer game servers, live dashboards, WebSocket-style push. Each user can have their own process holding their state, and a million idle connections fit in about 320 MB. Erlang made this model famous (WhatsApp, Discord); BinX offers it with native speed and a single small executable.

**Microservices, proxies and gateways.** A service is one self-contained executable of a few hundred kilobytes, using a few megabytes of RAM and starting instantly, with nothing to install next to it. That means small containers, cheap cloud bills, and many services per machine.

**Background workers and job processing.** Queues, schedulers and pipelines where many tasks wait on the network at once: fetching, transforming and forwarding data. Channels connect the stages, and a failing job doesn't take the worker down.

**Command-line tools.** Fast startup, one binary to copy, and no runtime to install. Good for internal tools that PHP or Python would make slow or awkward to distribute.

**Number crunching with safety.** Loops over numbers and lists run at C speed with `--unchecked`, and within a few percent of Rust with every safety check on. Simulations, data processing, scoring and analytics fit well, especially inside a server, where time slicing keeps one heavy calculation from freezing everyone else.

**Embedded logic in a larger system, safely.** Because overflow, bounds and null mistakes stop with a clear error instead of corrupting memory, and processes isolate crashes, BinX suits components that must stay up: payment handling, rate limiters, routing, anything facing the internet.

**Teaching and readable codebases.** Little syntax, no null, no hidden type juggling, unused code refused, and one formatter for everyone. Code reads the same regardless of who wrote it.

## A good fit for a PHP team

A PHP developer can read BinX on day one: `fn`, `if` ... `end`, `"Hello {name}"`, `'single-quoted'` strings. What changes is what happens underneath. Instead of one PHP-FPM worker per request with a framework booting each time, one small BinX process serves everything from memory, keeps state between requests when you want it to, and uses a fraction of the RAM. A common first step is to move one hot endpoint or a background job to BinX and leave the rest in PHP.

## Not a good fit yet

Being honest about the current limits:

- **Platforms.** BinX only produces macOS executables for Apple Silicon so far. Linux (needed for most servers in production) is the most important missing target.
- **Missing pieces of the language:** no floating-point numbers yet (money and science code needs them), no `Map`/dictionary type, no enums with data, no generics, and no closures (functions can be passed by name).
- **Missing standard library:** no files, databases, HTTPS/TLS, or calling other programs yet. Today a BinX server would sit behind a proxy for TLS.
- **No package ecosystem yet:** the package manager is on the roadmap.
- **Not for:** graphical desktop or mobile apps, browser front-ends, hard real-time or kernel work, or quick throwaway scripts where an interpreter is more convenient.

As these fill in, the sweet spot stays the same: services that must be fast, cheap to run, safe with untrusted input, and simple for a team to maintain.
