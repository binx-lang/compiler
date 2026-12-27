# Frequently asked questions

Short answers to the questions people ask most about BinX, and why it was designed this way. BinX is young (version 0.1.0-dev), so some answers say what's planned rather than what exists.

## The language

### Why doesn't BinX have classes?

Because most of what classes give you, BinX already gives you more simply, and the parts it leaves out are the ones that cause trouble.

- **Data and behaviour still go together.** A `type` holds its fields and its methods, written inside it with `self`, so `user.is_adult()` works just like PHP's `$user->isAdult()`. `private fn` hides a type's inner steps, and `var fn` changes the value it's called on. See [Methods](language.md#methods).
- **No inheritance, on purpose.** Deep class hierarchies are hard to change: a change to a base class can break every class below it (the "fragile base class" problem). Go and Rust left inheritance out for the same reason. BinX reuses code by composition (a type that contains another type), and [enums](language.md#enums) cover the "one of several kinds" cases that hierarchies are often used for, with the compiler checking that every kind is handled.
- **No shared, changeable objects.** In PHP, an object is a reference: pass `$user` to a function and it can change your `$user`. In BinX every value is a copy (a cheap one, see below), so a function can never change your data behind your back. This also keeps memory free of reference cycles, which is why BinX doesn't need a garbage collector.

- **No type-level variables** (PHP's `static $count`). Millions of processes changing one value at once is a data race; a value that changes has one owner instead, a process. Fixed values are constants: `let MAX = 50` at the top of the file.

So `type` is BinX's class: fields, public and private methods, no inheritance, no shared state. Behaviour shared by several types is an [interface](generics-and-interfaces.md), which a type says it `implements`, as in PHP.

### Why is there no `null`?

In PHP, almost anything can be `null`, and you find out at run time with "Call to a member function on null". In BinX, only a type marked with `?` (like `User?`) can be missing, and the compiler won't let you use it until you've said what happens when it's missing, with `match` or a default (`??`). A whole class of crashes can't happen. See [Optionals](language.md#optionals-and-none).

### Why is there no `try`/`catch` like PHP's?

Exceptions are invisible: nothing in a function's signature tells you it can throw, so errors are easy to forget. In BinX:

- **Failures are values, in the function's type.** A function that can fail returns `User!` (a user, or an error saying why) or `!` (nothing, or an error). Inside another function that can fail, it passes up by itself, as an exception would, so there's nothing to write; `catch` handles it where you choose (`find(id) catch NotFound { ... }`). In a function that can't fail, the compiler won't let you ignore it. Failure kinds (`NotFound`, `Invalid`...) let a web server answer with the right status by itself. See [Errors](language.md#errors-t-catch-and-failure-kinds).
- **Bugs stop only their own process.** A `panic` (a bad index, an overflow, your own `panic(...)`) stops the process it happens in; the rest of the program keeps running, as in Erlang. One bad web request can't take the server down.
- **Simple "not there" answers are optionals** (`T?`), like a missing Map key, when no reason is needed.

### Why are unused variables and imports errors, not warnings?

Warnings get ignored, and leftover code hides bugs (a variable you meant to use but didn't). Go made the same choice. `binx check --fix` removes them for you, and shows what it removes first.

### Why can't `dd` and `dump` be in a build?

They're for debugging, and a forgotten `dd` would stop a production program. `binx run`, `binx test` and the playground accept them; `binx build` refuses any that are left, with no flag to override it.

### Why `and` and `or` instead of `&&` and `||`?

They read like English, as in Python and Ruby, and PHP has them too. Today `&&` and `||` give an error that tells you what to write instead. Accepting both spellings, with the formatter picking one, is being considered: see [IDEAS.md](../IDEAS.md).

### Why curly braces?

BinX first used `end`, like Visual Basic and Ruby. It switched to braces because PHP, C, Go, Rust and JavaScript all use them, so most developers can read BinX at first sight. There are still no semicolons.

### Why `snake_case`?

Like PHP's own functions (`str_contains`), Rust and Python: `starts_with`, `now_ms`. Types use `PascalCase` (`User`). See [IDEAS.md](../IDEAS.md) for the discussion.

## Speed and memory

### Is BinX really faster than C, Rust and Go?

Sometimes, and we say exactly when. On our compute benchmarks, BinX's default build ties or beats C and Rust on several (primes, n-body, maps) and is behind on matrix multiplication. With `--unchecked --no-preempt` it ties C on all of them. On our JSON web-server benchmark on macOS, BinX served more requests per second than Rust, Go and Erlang in about 5 MB of memory; on Linux, Rust is still ahead. Every number comes with the machine and the conditions it was measured under, and the benchmark programs are in the repository so anyone can run them (`bench/`).

### How is memory freed without a garbage collector?

By reference counting: every value counts how many places use it and is freed the moment the count reaches zero. There are no pauses and nothing to free by hand. It costs little because each value belongs to one process, so counts never need the slower atomic instructions, and because BinX has no shared changeable objects, reference cycles (the classic weakness of counting) can't form.

### If values are copied, isn't that slow?

A copy shares memory with the original until one of them changes (copy-on-write), so passing a big list to a function costs nothing. The real cost appears only if you change a list in a loop while also keeping an old copy of it alive; a compiler warning for exactly that case is planned.

### Why processes instead of threads or `async`/`await`?

A BinX process starts with a 256-byte stack and grows only if it needs to, so a program can run millions of them (a million in about a third of a gigabyte). Code that waits for the network is written plainly, top to bottom, with no `async` or `await`: the scheduler pauses a waiting process and runs another, as Go and Erlang do. Processes share nothing, so there are no data races.

### Why compile to native code instead of a virtual machine like PHP or Erlang?

Speed and simplicity of deployment: a BinX program is one small executable with no runtime to install. Number-heavy functions also go through LLVM, the optimizer behind Clang and Rust.

### Does BinX use LLVM? Do I need to install it?

Yes, for code that calculates a lot, and only while building: a finished program doesn't need it. BinX uses the clang already on your computer instead of bringing its own copy of LLVM, which keeps its download several times smaller.

- **On a Mac** there's nothing to do: clang comes with the Xcode Command Line Tools.
- **On Linux**, install clang 15 or newer: `sudo apt install clang`. Without it everything still works, compiled by BinX's own back end, but number-heavy code runs slower: two loop-heavy programs took 1.3 and 1.6 times as long. `binx build` says so, once.

`binx report` shows which one BinX found. If your clang has a version in its name, tell BinX: `export BINX_CLANG=clang-16`.

### Does a BinX program need anything installed where it runs?

No. `binx build` makes one file with everything in it. On Linux the C library is built in too, so it runs on any Linux, even an empty `scratch` container. `--system-libc` makes a smaller file that uses the system's C library and gets its security updates, but then needs a Linux that has it (not Alpine). On macOS every program uses the system's `libSystem`, which every Mac has. The system and processor must match the server's; `binx build --target linux-x86_64` (or `linux-arm64`) builds for a Linux server from a Mac. See [Deploying](deploying.md), which also explains the errors you can see when a program won't start.

## The project

### Is BinX ready for production?

Not yet. It's version 0.1.0-dev: the language can still change until the first release. It runs on macOS (Apple Silicon) and on Linux, on 64-bit ARM (Raspberry Pi, AWS Graviton) and on Intel/AMD (x86-64). Intel Macs and Windows come later: see the [roadmap](roadmap.md).

### Why not just use Go, Rust or Elixir?

Each is excellent, and each made a trade-off BinX avoids: Go has a garbage collector, Rust has the borrow checker and `async`, Elixir runs on a virtual machine. BinX tries to keep the simplicity of PHP, the processes of Erlang and the speed of C in one language. Whether that holds up in large programs is still being proven.

### If this combination is so good, why hasn't it been done before?

Mostly it has, in pieces: Erlang had cheap processes, Go small growable stacks, Swift reference counting. The research that makes counting fast (Perceus, 2021) is recent, and LLVM matured only in the 2010s. Older languages can't change their basic choices without breaking millions of lines of code; BinX can only because it's new. The hard part of any language is the years of packages, tools and community that follow.

### Will updating BinX break my code?

From the first release (0.1.0, planned for January 2027), no: a new BinX version never breaks code that compiled before ([what exactly is promised](stability.md)). Some day a change will need to break something (a new keyword, say): it goes into a new [edition](language.md#editions), and your project stays on its edition until you choose to move. Then `binx upgrade` lists what changes and why, and `binx upgrade --fix` makes the changes for you, showing them first. Packages keep their own edition, so you never wait for a library to catch up. This is how BinX stays open to new ideas without becoming a trap, as Rust has done since 2015.

That's also why edition 2027 already reserves words like `select`, `defer` and `trait`, taken from Go, Rust, PHP and others: features BinX may add later can use them without breaking anyone.

### What is BinX good for?

Web services and APIs, real-time servers (chat, games, live dashboards), data and science work (DNA, simulations), and exact money calculations with `Decimal`. See [Use cases](use-cases.md), including what it isn't a good fit for yet.

### Why is it called BinX, and why a cat?

From a black cat called Binx in a 90s film, who became its creator's imaginary cat. The full story is on the [About](/about) page.

### How can I suggest an idea or report a security problem?

Ideas: see the Ideas page. Security problems: please don't open a public issue; see [Security](security.md) for how to report one privately.
