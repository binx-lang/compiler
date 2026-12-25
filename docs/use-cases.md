# What BinX is good for

BinX combines three things that rarely come together: code as simple to read as PHP or Visual Basic, native speed close to C and Rust, and Erlang-style concurrency with millions of cheap, isolated processes. It's strongest where those three meet.

## Where it shines

**Web services and APIs.** This is what BinX was built around. Each connection gets its own process, so handlers are written as plain top-to-bottom code with no `async`/`await` and no callbacks. A crash in one request stops only that request. JSON encoding and decoding are generated at compile time for your own types. Measured on an M1 Mac, a BinX JSON server answers about 150,000 requests per second in 2 to 7 MB of memory, faster than the same server in Rust, Go, Erlang and Elixir, and with 2,000 connections in about a fifth of Rust's memory.

**Real-time and connection-heavy servers.** Chat, notifications, multiplayer game servers, live dashboards, over [WebSockets](stdlib.md#websocket-two-way-connections) or Server-Sent Events. Each user can have their own process holding their state, and a million idle connections fit in about 320 MB. Erlang made this model famous (WhatsApp, Discord); BinX offers it with native speed and a single small executable.

**Microservices, proxies and gateways.** A service is one self-contained executable of a few hundred kilobytes, using a few megabytes of RAM and starting instantly, with nothing to install next to it. That means small containers, cheap cloud bills, and many services per machine.

**Background workers and job processing.** Queues, schedulers and pipelines where many tasks wait on the network at once: fetching, transforming and forwarding data. Channels connect the stages, and a failing job doesn't take the worker down.

**Command-line tools.** Fast startup, one binary to copy, and no runtime to install. Good for internal tools that PHP or Python would make slow or awkward to distribute.

**Number crunching with safety.** Loops over numbers and lists run at C speed with `--unchecked`, and most code stays within a few percent of Rust with every safety check on (matrix multiplication is the exception: [measured](cli.md#fine-tuning-what-other-languages-offer-and-binxs-equivalents)). Simulations, data processing, scoring and analytics fit well, especially inside a server, where time slicing keeps one heavy calculation from freezing everyone else.

**Embedded logic in a larger system, safely.** Because overflow, bounds and null mistakes stop with a clear error instead of corrupting memory, and processes isolate crashes, BinX suits components that must stay up: payment handling, rate limiters, routing, anything facing the internet.

**Teaching and readable codebases.** Little syntax, no null, no hidden type juggling, unused code refused, and one formatter for everyone. Code reads the same regardless of who wrote it.

## Science, for example DNA sequencing

Much of bioinformatics is a good match for BinX's design:

- **DNA is integers.** A base (A, C, G, T) fits in 2 bits, and the core work (counting k-mers, hashing, building indexes, and aligning reads with dynamic programming such as Smith-Waterman) is integer arithmetic in tight loops over large arrays. That is exactly what BinX's LLVM-compiled compute functions run at C speed, with overflow and bounds checks on unless you turn them off.
- **Lots of independent work.** A sequencing run produces millions of reads that can be processed separately. With processes, spreading them across every core is natural, and one malformed record crashes only its own process instead of a run that's been going for hours.
- **Safety matters in science.** A silent overflow or out-of-bounds read in C code gives wrong results that look right. BinX stops with an error and the line number instead.
- **Readable by scientists.** Researchers usually write Python and call fast libraries written in C, C++ or Rust by specialists. BinX aims to be simple enough to write the fast part yourself.

**Working examples today**, all in `examples/science/` and on the website's [Science page](https://binx-lang.org/science), each checked by the test suite and runnable in the playground:

| Example | What it does |
|---|---|
| `dna_basics.bx` | Base counts, GC content, reverse complement, transcription, translation with the genetic code, motif search |
| `dna_kmers.bx` | Sequencing quality control: k-mer counting across reads on 8 processes, finding adapter contamination |
| `dna_align.bx` | Needleman-Wunsch global alignment with traceback, and edit distance |
| `epidemic.bx` | An SIR epidemic model for four Quebec cities, one process per city |
| `monte_carlo_pi.bx` | Monte Carlo estimation over 8 processes, reproducible on every machine |
| `game_of_life.bx` | A cellular automaton on a wrapping grid |

They generate their data so they run anywhere without downloads, but BinX reads files too, including gzip (`.fastq.gz`), with the `fs` module. `Float`, exact `Decimal` and `Map` are built in as well.

**The `bio` package** ([github.com/binx-packages/bio](https://github.com/binx-packages/bio)) has the DNA-specific tools, outside the language, as a package you `import`: FASTQ and FASTA readers (plain or gzip, one read at a time so memory stays flat), reverse complement, GC content, Phred qualities and 2-bit k-mer codes. It's plain BinX, tested to 100% coverage, and only the functions you call end up in your program.

How fast: statistics over one million FASTQ reads (318 MB: GC content, mean quality and every 11-base k-mer) take about 1.01 s in a normal, checked BinX build. Measured in CPU cycles, that's 2% faster than Rust's noodles library, 7% faster than Rust's standard library and 2% above C, all in about the same 34 MB of memory, and BinX still checks overflow and bounds where they don't. With `--unchecked` BinX is 1% above C. See [bench/bio](../bench/bio/README.md).

Still missing (on the roadmap): one-line parallel loops, vector (SIMD) instructions, and alignment and BAM/VCF formats in `bio`. The closest existing language for this niche is Julia ("as easy as Python, as fast as C"); BinX differs by having no garbage collector, smaller memory use, single-file executables and built-in crash isolation. What it can't match soon is the ecosystem: Python's Biopython and NumPy, Rust's rust-bio and noodles, and decades of established tools.

## A modern replacement for COBOL

Banks, insurers and governments still run billions of lines of COBOL, mostly batch jobs doing exact decimal arithmetic on fixed-width records. BinX suits this work:

- **Exact money math** with the built-in [`Decimal`](language.md#decimal) type, which works today: base-10, up to 38 digits, with explicit rounding. On 5 million invoice lines it runs in 0.08 s, against 0.21 s for Rust and 1.46 s for Go (see the [README](../README.md#how-it-compares)).
- **No silent truncation.** COBOL's classic bug is a result too big for its field losing its leading digits unless every statement has an `ON SIZE ERROR` clause. In BinX, overflow always stops with an error and the line number.
- **Fast batch runs** at native speed across all cores, with `--no-preempt` for long jobs.
- **Gradual migration.** The [`cobol` package](https://github.com/binx-packages/cobol) (record layouts like copybooks, packed decimal and EBCDIC conversion, `PIC`-style formatting) lets BinX read the mainframe's own data files, so batch jobs can move one at a time.

As with DNA, the COBOL-specific parts belong in an importable package. Only `Decimal` itself needs to be in the language, so that `price * quantity` simply works, and it already is.

## Other areas

- **Finance and trading:** low, predictable latency (no garbage-collector pauses), safety, and exact `Decimal` math.
- **Ad tech and real-time bidding:** huge request rates with tight deadlines and small servers.
- **Game servers:** one process per player or per match, with crash isolation.
- **IoT gateways and telecom:** many slow connections, low memory, long uptime (Erlang was created for telephone switches). Linux on ARM is supported.
- **Hardware and microcontrollers** (planned, roadmap items 27–31): BinX's design suits small devices better than most high-level languages: no garbage collector, so memory use is predictable; tiny processes, so each sensor or task can be its own isolated process; and hardware interrupts could arrive as ordinary messages. Direct memory access to hardware registers would be allowed only inside `unsafe` blocks, mostly in small driver packages that offer safe functions like `led.on()`, so application code stays safe.
- **Log and event processing, search indexing:** fast text handling across all cores.
- **Scientific computing, simulations and AI on the GPU** (planned, roadmap items 42 and 64): matrices with real 2-D indexing and Fortran-style built-in math, `parallel for` across all cores, and then the graphics card: the same `matrix` operations running there when one is present, and `gpu fn` for your own functions over millions of values. BinX's values are never shared, which is what both vectorizing compilers and GPUs need.

## A good fit for a PHP team

A PHP developer can read BinX on day one: `fn`, `if (...) { ... }`, `"Hello {name}"`, `'single-quoted'` strings. What changes is what happens underneath. Instead of one PHP-FPM worker per request with a framework booting each time, one small BinX process serves everything from memory, keeps state between requests when you want it to, and uses a fraction of the RAM. A common first step is to move one hot endpoint or a background job to BinX and leave the rest in PHP.

## Not a good fit yet

Being honest about the current limits:

- **Platforms.** BinX runs on macOS (Apple Silicon) and Linux, on ARM (Raspberry Pi, AWS Graviton and other ARM servers) and on Intel/AMD (x86-64, most cloud servers). Windows, Intel Macs, phones and microcontrollers aren't supported yet.
- **Missing pieces of the language:** no generics of your own yet. The built-in `List`, `Map` and `Channel` work with any type, but you can't write a generic function or type like `fn first[T]`.
- **Packages:** around 40 official packages are ready, among them [PostgreSQL, MySQL and Redis](packages.md), gRPC and Protocol Buffers, Kafka, RabbitMQ, NATS, SQS and Beanstalkd, queues, migrations, mail, templates, AWS, regular expressions, JSON Schema, XML, ZIP, compression, images, X.509 certificates and passkeys (WebAuthn). SQLite, files, `.env`, HTTPS, [the HTTP client](http-client.md) and running other programs are built in.
- **No community packages yet:** the package manager works (`binx add`), and anyone can publish a package from a Git repository, but so far every package comes from the BinX project.
- **Not for (today):** graphical desktop or mobile apps, browser front-ends, hardware and microcontrollers (planned: see above), or quick throwaway scripts where an interpreter is more convenient.

As these fill in, the sweet spot stays the same: services that must be fast, cheap to run, safe with untrusted input, and simple for a team to maintain.
