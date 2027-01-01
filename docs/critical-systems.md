# BinX for systems that can't fail

What BinX guarantees, how, and where its limits are, for engineers deciding whether to trust it with a payment system, a control system, telecom or medical software. Every claim links to the page with the details and to the test that keeps it true.

## At a glance

| Question | Answer |
|---|---|
| Does it pause to collect garbage? | No. Memory is freed by reference counting at points visible in the code, and a big value little by little, so nobody waits for it. [Memory](memory.md) |
| Can memory leak through cycles? | No: values can't point at each other, and channels that end up in each other's messages are found and freed. The one exception is a shared table that the program puts into itself. Every example program ends with zero leaks under a leak checker, on every change. [Memory](memory.md#the-guarantees) |
| Can one bug take down the server? | A panic stops only its process; a supervisor restarts it. [Crashes](concurrency.md#crashes-stay-inside-their-process) |
| Can one process eat all the memory? | Not if it has a limit: it's stopped at the limit, the rest goes on, and a supervisor restarts it. [Memory limits](concurrency.md#memory-limits-a-runaway-process-is-stopped) |
| Can a queue grow without end? | Channels with a size make writers wait; binx.json can require a size on every channel. [Sized channels](concurrency.md#channels-with-a-size-a-slow-reader-slows-the-writer) |
| Can urgent work go first? | Yes: `process.High.set_priority()`. [Priorities](concurrency.md#priorities-urgent-work-first) |
| Do I know every way a function can fail? | Yes: failures are values the compiler tracks, and `binx check --failures --strict` fails CI when one can stop the program. [Failures](cli.md#--failures-where-every-failure-goes) |
| Can I replay a race between processes? | Yes: `binx test --seeds 1000` finds one, `--seed 17` replays it exactly, on a virtual clock. [Races](#races-you-can-replay) |
| Can I test what happens when the network fails? | Yes: `binx test --seeds 1000 --faults all` runs every test on a simulated network that delays, splits, drops and refuses, by the seed, and replays a failure exactly. [Network failures](#network-failures-you-can-replay) |
| Can I test several services crashing, cut apart, with clocks off? | Yes: `sim.node` starts several programs in one test, and `--faults crash,partition,skew,disk` crashes, restarts, partitions and skews them, and makes their disks stand still, by the seed, replayed exactly. [Several machines](network-faults.md#several-machines-in-one-test) |
| Does it go on when a whole server dies? | With the [cluster](https://github.com/binx-packages/cluster) package: three servers keep the same data, share locks, and one takes over another's job. It's new, and tested by random histories of crashes, not yet by years of use. |
| Do I know what each package can do? | Yes: `binx check --permissions`, and binx.json can forbid the rest. [Permissions](packages.md#permissions-what-a-package-can-reach) |
| Can I prove which code is inside a build? | Yes: builds are reproducible byte for byte, and `binx sbom` lists every component with its checksum. [Supply chain](#supply-chain) |
| Can the compiler refuse code that could hang or grow without end? | Yes: `"critical": true` in binx.json. Every loop, wait and queue needs a limit, no check can be turned off, and no C comes in. [Critical mode](critical-mode.md) |
| Can I prove who published a package? | Yes: signed releases (`binx sign`), checked on every download, with the signer recorded and pinned. [Signed packages](packages.md#signed-packages) |
| Can SRE see it in Grafana and follow a request across services? | Yes: the [observe](https://github.com/binx-packages/observe) package gives Prometheus metrics (including processes started, crashed and waiting, from the scheduler), OpenTelemetry traces that follow a request into every process it starts, and OpenTelemetry metrics and logs, with every log line linked to its trace. [Production visibility](#production-visibility) |
| Will my code still compile in 10 years? | Yes: [the compatibility promise](#the-compatibility-promise). |
| Is it hard real-time? | No, and it doesn't claim to be. [Real-time](#real-time) |

**Building one?** Start with [critical mode](critical-mode.md): one line in `binx.json`, and code that could hang, grow without end or skip a check isn't built.

## Memory without a garbage collector

Reference counting with copy-on-write, and no value shared between processes: no pauses, no leaks from cycles, no data races, no use after free. The cost is the copy when a message is sent, visible in the code. A big value is [freed little by little](memory.md#big-values-are-freed-little-by-little), between the turns of the processes. The full explanation, with a comparison to Rust, Swift, Go, Erlang and C: [How BinX manages memory](memory.md).

## Real-time

BinX is a **soft real-time** system: it keeps latency low and predictable under load, but it runs on Linux and macOS, whose schedulers decide when its threads run, so it can't promise a deadline in microseconds.

What it does guarantee:

- **No collector pauses.** Nothing stops every process to scan memory.
- **Freeing a big value doesn't hold up the others.** While a million values are freed, another process on the same core waits about 0.2 ms at most. It was 12. [How](memory.md#big-values-are-freed-little-by-little)
- **No process can hog a thread.** Each runs at most 10 ms at a time; then it yields at its next function call or loop turn (number-crunching loops compiled by LLVM check every 4,096 turns). Those checks already exist for the stack, so preemption costs nothing extra. [How it works](concurrency.md#how-it-works)
- **Urgent work first.** A `High` priority process runs before every normal one, and interrupts one at its next function call or loop turn instead of waiting for its slice to end. It also wakes in time from a sleep or a socket when every core computes: 0.06 ms late in the middle case, where it was 11. [How](concurrency.md#urgent-work-wakes-in-time) `Low` processes are slowed, never stopped. [Priorities](concurrency.md#priorities-urgent-work-first)
- **Bounded queues.** Sized channels make a fast writer wait for a slow reader, so memory stays flat under overload. [Sized channels](concurrency.md#channels-with-a-size-a-slow-reader-slows-the-writer)
- **Deadlines on every wait.** `receive_within`, `connect_within` and `read_within` give up after a time you choose. [Time limits](concurrency.md#time-limits-dont-wait-forever)

**Calls into C code.** Files, DNS, TLS and other system calls run on the worker thread of the process that makes them. While one blocks, the other worker threads (one per CPU core by default) keep running every other process, and take over the waiting ones. Network sockets never block a thread: a process waiting on one is parked, and its thread runs others. With `BINX_WORKERS=1`, a blocking call does hold up everything, so keep several workers for a service.

**For hard real-time** (brakes, pacemakers, flight control), use a real-time operating system and a language certified for it (Ada/SPARK, MISRA C). BinX on microcontrollers without an operating system is [on the roadmap](roadmap.md#later), certification is not.

## The boundary with C code

BinX code can't corrupt memory: indexes, overflow, missing values and stack depth are checked, and there are no pointers. C code is a different world, so BinX keeps it small and fenced:

- **No C you didn't let in.** A package that brings [C code](c-libraries.md) needs your permission in `binx.json`, and `"c": "forbidden"` refuses it from every package. With [`"c": "isolated"`](c-libraries.md#in-a-program-of-its-own-isolated) it runs in a program of its own, where a crash stops one BinX process and not yours. Then the only C inside a BinX program is BinX's own runtime and the libraries it builds in (Mbed TLS, Monocypher, mlkem-native and mldsa-native for cryptography, and SQLite). Each is listed by [`binx sbom`](cli.md#binx-sbom).
- **Without C of its own, a package can only do what the standard library offers**, through functions that check their arguments. That's what makes [package permissions](packages.md#permissions-what-a-package-can-reach) possible: there's no other way to reach the network or files. C code can go around them, so for a system that can't fail, forbid it, and keep the sandbox on.
- **A crash in C says so.** If C code touches memory it doesn't own, the program stops with a message that BinX code can't cause it, and names the package and the function when it's a package's C, instead of a bare "segmentation fault". `binx test --sanitize address` finds the line.
- **A sandbox the system enforces.** With `"sandbox"` in `binx.json`, the program asks Linux (Landlock and seccomp) or macOS to stop it, from its first line, from doing more than it declared: the network or not, which folders, never starting other programs. A bug in C code that's exploited (a crafted certificate, say) then can't read your SSH keys, write outside the program's folders or start a shell. `BINX_SANDBOX_CHECK=1 ./app` proves it holds. [The sandbox](sandbox.md)
- **The limit:** processes isolate crashes in BinX code, not in C code. A memory error in C stops the whole program, because it may have damaged memory any process uses. For that case, run the service under a supervisor of the operating system (systemd, Kubernetes) that restarts it, as you would any service.

## Failures you can see

- **No `null`.** A missing value is an optional type (`String?`) the compiler makes you handle.
- **No exceptions that fly unseen.** A function that can fail returns a result (`Int!`); the compiler knows every failure's kind (`NotFound`, `Invalid`, `Unauthorized`...) and where it goes.
- **`binx check --failures`** lists, for every function, what it can fail with and where each failure is handled. `--strict` makes CI fail when a failure can stop the program; `--since v1.2` shows what changed since a release. [The report](cli.md#--failures-where-every-failure-goes)
- **Checked arithmetic by default.** An overflow, a division by zero or a bad index stops the process with the line, instead of continuing with a wrong number.

## Supply chain

| Risk | What BinX does |
|---|---|
| A package's code changes under the same version | `binx.lock` records the SHA-256 of each package's files and the build stops if they differ. [binx.lock](packages.md#binxlock) |
| Someone else publishing a version of a package (a hijacked repository or account) | Releases are signed with the author's SSH key (`binx sign`); BinX checks the signature on download, records the signer in `binx.lock`, and refuses a version signed by another key, or not signed after signed ones. `"signatures": "pinned"` trusts only the keys binx.json lists. [Signed packages](packages.md#signed-packages) |
| A package with a known vulnerability | `binx audit` checks every package against the security advisories. [binx audit](cli.md#binx-audit) |
| A package doing more than it should | `binx check --permissions` shows what each reaches; binx.json's `"permissions"` forbids the rest, when building and while the program runs. [Permissions](packages.md#permissions-what-a-package-can-reach) |
| A hijacked new version, or a package with almost the right name | New versions wait 7 days, and `binx add` stops at a lookalike name. [New versions wait](packages.md#new-versions-wait) |
| A package that changes its behaviour after you reviewed it | `binx test --record` writes down what each package does; anything else warns, or is refused. [Hold it to what it does](security-guide.md#9-hold-it-to-what-it-does) |
| Someone looking for keys | A fake key or file that warns when it's touched. [Set traps](security-guide.md#8-set-traps) |
| Not knowing what's inside a release | `binx sbom` writes a CycloneDX bill of materials: every package's version, commit, checksum and license, plus the runtime and the C libraries BinX builds in. [binx sbom](cli.md#binx-sbom) |
| A binary that doesn't match its source | Builds are reproducible: the same code gives the same program byte for byte, in any folder, on macOS and Linux. Rebuild a release and compare checksums. [tests/reproducible.rs](../tests/reproducible.rs) |
| Code you didn't review running unchecked | A package's `@unchecked` settings are ignored unless binx.json names the package. [Safety](packages.md#safety) |

## Races you can replay

A race between processes is the bug critical systems fear most: it passes every test, then fails once a month in production. `binx test --seeds 1000` runs each test under a thousand different orders of its processes, each chosen by a seed, and names the seed of the first failure; `binx test --seed 17` then replays that exact order, every time, until it's fixed. Under a seed the clock is virtual: a 10-minute timeout is tested in a millisecond, and dates are the same in every run. The idea comes from FoundationDB and TigerBeetle, which test this way; BinX can offer it to every program because it owns its scheduler. See [Races](testing.md#races---seeds-and---seed) for what a seed controls.

## Network failures you can replay

Payments and telecom are distributed systems: the costly bugs happen on the network. A gateway's answer arrives five seconds late, a message comes in two pieces, a connection drops in the middle of a transaction. `binx test --seeds 1000 --faults all` runs each test a thousand times on a simulated network, in memory, which delays messages, splits reads, breaks connections, refuses them and pauses long enough for time limits to run out, every decision taken from the seed. A failure names its seed and faults, and replays exactly: `binx test --seed 212 --faults all`. Ten thousand network failures take seconds, because the waits are on the virtual clock. Your code doesn't change: `net`, `tls` and `http` use the simulated network by themselves. See [Network failures you can replay](network-faults.md).

The same goes for **several programs at once**. The `sim` module starts nodes in one test, each standing for a program on its own machine: two copies of an API, a pretend bank, a worker. `--faults crash,partition,skew` crashes and restarts them, cuts the network between two of them (one way or both), and sets their clocks wrong, at moments chosen by the seed. "The order is charged once, whatever happens" then becomes a test that runs a thousand chaotic histories in seconds, and replays the one that breaks. See [Several machines in one test](network-faults.md#several-machines-in-one-test).

## How BinX itself is tested

- **The C runtime runs under sanitizers**: AddressSanitizer, ThreadSanitizer and UndefinedBehaviorSanitizer, on Linux in CI, with programs that run many processes at once. BinX's own check, `--sanitize owner`, stops a program at the first value that a wrong process touches: every example runs under it, and so do random programs written for each test run. Anyone can do the same with their own tests: `binx test --sanitize owner`. [Sanitizers](testing.md#sanitizers-checking-the-c-runtime)
- **Every feature has a test before it ships**, and every test runs on macOS (Apple Silicon), Linux ARM64 and Linux x86-64 on every change.
- **Every example runs four ways** (as built normally, on BinX's own code generator only, with `--unchecked`, and without preemption) and in the interpreter, and must print the same thing.
- **Every error message** has a program that triggers it, checked on every change. [Error messages](errors.md)
- **Leaks:** every example ends with zero leaks under macOS's `leaks` checker.
- **Coverage** of the compiler is measured on every change, and the floor only rises, toward 100%.
- **The packages BinX publishes** have 100% line coverage; the PostgreSQL driver is tested against PostgreSQL 14 to 18 every week.

## The compatibility promise

In full, with what it doesn't cover: [The promise: your code keeps working](stability.md).

- **From version 1.0, code that compiles keeps compiling.** Until then some features may change, and you choose when to move to a new version. A program written for edition 2027 compiles, unchanged, with every future BinX. A change that would break code goes into a new edition, which a project opts into; `binx upgrade` moves code to it and fixes what it can. [Editions](language.md#editions)
- **Editions mix.** One program can use packages written in different editions.
- **Behaviour doesn't change silently.** A check, a failure kind or a library function keeps its meaning within an edition.
- **What defines the language:** the [specification](spec.md) (its [grammar](spec-grammar.md) and [semantics](spec-semantics.md), precise enough to write a second compiler from), the [standard library reference](stdlib.md), and the conformance suite that enforces them: every example program with its expected output, and every error message with the program that triggers it. Every example in the specification is itself a test, run by the native build and by the interpreter, so the two can't drift apart. Another implementation of BinX would be correct when it passes them.

## Production visibility

A service doesn't reach production until the team that runs it can see it in their own tools. BinX keeps those tools out of the language: Prometheus and OpenTelemetry are outside formats with their own schedules, so they live in a package, [observe](https://github.com/binx-packages/observe), written in BinX:

```
observe.serve_metrics(9464)          // Prometheus scrapes :9464/metrics
observe.from_env()                   // traces, metrics, logs: OTEL_EXPORTER_OTLP_ENDPOINT=http://collector:4318
http.serve(8080, observe.wrap(app))?  // a span and request metrics for every request
```

The language gives the package two general pieces that any library can use:

- **[`process.stats()`](concurrency.md#how-the-whole-program-is-doing)**: processes alive, started, crashed and stopped, processes waiting for a turn, memory. It reads counters the scheduler keeps anyway, so it costs nothing until it's called (measured: a million processes start and finish in the same time with and without them). Alert on crashes, or on work piling up, without an agent.
- **[Process values](concurrency.md#values-that-follow-the-work)**: a few named strings a process carries, copied into every process it starts. A trace id, a request id or a tenant reaches all the work a request starts, with no parameter added to any function.

It covers what Go's and Rust's OpenTelemetry and Prometheus libraries do: all three OpenTelemetry signals (traces, metrics with cumulative or delta temporality, logs) over OTLP's protobuf, JSON and gRPC, gzipped, over TLS, with OpenTelemetry's environment variables, batching, retries and limits; Prometheus's counters, gauges, classic and native histograms, summaries and exemplars in its three formats, and the Pushgateway; spans for the [postgres](https://github.com/binx-packages/postgres) package's statements.

The package is tested the way this page describes: every line run, the same tests under 50 orders of their processes and on a network that fails, then against a real OpenTelemetry Collector, Prometheus, a Pushgateway and PostgreSQL.

## What BinX doesn't offer yet

Being honest about the gaps is part of being trustworthy:

- **A machine-checked proof** of the specification (as for CompCert or seL4). The [specification](spec.md) is written in precise prose and EBNF, and every example in it is tested, but nothing proves the compiler correct for every possible program.
- **Simulating machines that aren't BinX.** [Nodes](network-faults.md#several-machines-in-one-test) simulate several BinX programs in one test, but a real database or broker in Docker stays real: its timing can't be replayed, and no faults are added to it. Test against a pretend server written in BinX (a node) for the replayable part.
- **Certification** for safety standards (DO-178C, IEC 62304, ISO 26262).
- **Hard real-time** guarantees, and microcontrollers without an operating system ([planned](roadmap.md#later)).
