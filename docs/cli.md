# Command line

```
binx build <file.bx> [-o <output>] [--emit-asm] [--unchecked] [--no-preempt]
binx run   [--unchecked] [--no-preempt] <file.bx> [program arguments...]
binx check [--fix [--yes]] <file.bx>
binx fmt [--check] [files or folders...]
binx new [none|web|cli|lib] <name>
binx init [name]
binx add [--exact] <repository or folder>[@version] [--as name]
binx install
binx remove <name>
binx update [name]
binx allow [name]
binx --version
```

`--help` after any command shows this list. **How a command ends:** with 0 when it worked, 1 when it didn't (errors in the code, a test that failed, a file that isn't there), and 2 when it was typed in a way it doesn't know, like an option it doesn't have. So a script can tell a failed check from a mistyped one. `binx run` and `binx guard` end as the program did.

## `binx build`

Compiles a program, and every module it imports, into a native executable.

```sh
binx build app.bx                 # writes ./app
binx build app.bx -o bin/server   # chooses the output path
```

| Flag | Meaning |
|---|---|
| `-o <path>` | Where to write the executable, creating its folder if needed. The default is the source file's name without `.bx`, in the current folder. |
| `--emit-asm` | Also writes the generated ARM64 assembly next to the output, as `<output>.s`, and the LLVM IR of compute functions as `<output>.ll`. Useful for seeing what the compiler produces, and for compiler work. With it LLVM gets the whole program at once, as one file (see [How long a build takes](#how-long-a-build-takes)). |
| `--profile <name>` | Turns off the checks another language's usual fast build skips, in your code: `safe`, `go`, `rust` or `c`. Also `--profile=rust`, or `"build": {"profile": "rust"}` in `binx.json` (the flag wins). See [Profiles](#profiles-another-languages-trade-offs). |
| `--unchecked` | Leaves the integer-overflow and list-bounds checks out of your code and the packages you use (not the standard library). Faster for number-heavy loops, but an overflow wraps around to a wrong number and a bad index corrupts memory. Read [security.md](security.md#--unchecked-speed-in-exchange-for-safety) before using it. |
| `--like-c` | **Experimental.** Everything `--unchecked` and `--no-preempt` do, plus: signed overflow follows C's rule (the optimizer may assume it never happens, so an overflow can do anything, not just give a wrong number), and each process gets one fixed 8 MB stack with no stack checks (running out crashes the program, and a million processes no longer fit in memory). A crash prints what probably happened. See [Which mode to use](#which-mode-to-use). |
| `--offline` | Never reaches the network: packages come from `vendor/` or the shared store, versions from `binx.lock`, and anything missing is an error naming it, instead of a download. Works with every command (`build`, `run`, `test`, `check`, `toolchain`...); after `binx run`'s program file, `--offline` is the program's own argument. Same as `BINX_OFFLINE=1`, or `"offline": true` in `binx.json`. See [Building offline](packages.md#building-offline---offline). |
| `--sanitize <list>` | Builds the C runtime so that it's checked while it runs, for testing: `address` (memory errors), `owner` (a value touched by the wrong process), `thread` (data races) and `undefined` (undefined behavior), as `--sanitize address,undefined`. Works with `run`, `test` and `build`, for this computer only (not with `--target`). `address` and `thread` can't be combined. See [Sanitizers](testing.md#sanitizers-checking-the-c-runtime). |
| `--system-libc` | Linux only. Uses the system's C library instead of building it into the program: a smaller file (about 580 KB instead of 1.3 MB for a web server), but one that won't start on Alpine or in an empty `scratch` container. See [One file, nothing to install](#one-file-nothing-to-install). |
| `--strict` | Every check on, ignoring the [`@unchecked` settings](language.md#settings-on-a-function-inline-unchecked-) in the code (for tests and security audits). Can't be combined with `--unchecked`. |
| `--no-top` | Leaves out what lets [`binx top`](#binx-top) look into the program while it runs (also `"build": {"top": false}` in `binx.json`). Every other build has it: it costs nothing while nobody looks. `--with-top` puts it in a [critical program](critical-mode.md), which doesn't have it by itself |
| `--no-preempt` | Turns off time slicing: a process runs until it waits (on a channel, the network or a timer) or finishes. Long computations run a little faster, but one busy process can hold its worker thread and delay others on it. Safety checks are unaffected. Good for batch jobs; keep the default for servers. |

### How long a build takes

Nearly all of it is LLVM, which optimizes the functions that calculate. Two things keep it short:

- **What didn't change isn't optimized again.** The result is kept in `~/.binx/cache`, by everything it depends on: the code, the settings and the version of clang. So a large package takes its time in the first build, and none in the next ones, also in other programs that use it the same way.
- **A large program is optimized in pieces, side by side**: every large package or folder apart, and your program and the small ones together. Small functions are still inlined from one piece into another, so the program runs as fast.

A program that uses the `brotli` package takes 6 seconds to build the first time on an Apple M1, and 1.3 seconds after a change of your own. `BINX_LLVM=0` leaves LLVM out altogether: the build takes about a second, and programs that calculate a lot are slower.

`--unchecked` and `--no-preempt` combine:

| Build | Safety checks | Time slicing | Best for |
|---|---|---|---|
| `binx build app.bx` | ✅ | ✅ | Servers and most programs (the default) |
| `binx build --no-preempt app.bx` | ✅ | ❌ | Batch jobs that should be safe and as fast as possible |
| `binx build --unchecked app.bx` | ❌ (your code) | ✅ | Trusted number crunching inside a server |
| `binx build --unchecked --no-preempt app.bx` | ❌ (your code) | ❌ | Maximum speed, like C |
| `binx build --like-c app.bx` | ❌ (your code, and overflow is undefined) | ❌ | Experiments: as close to the hardware as possible |

### Profiles: another language's trade-offs

Every language decides which checks its fast build keeps. A profile copies one language's decision, so you get its trade-off without learning which flags make it up:

```sh
binx build --profile rust app.bx
```

or, for the whole project, in `binx.json`:

```json
{"name": "shop", "build": {"profile": "rust"}}
```

| Profile | Copies | Integer overflow | List indexes | Time slices | The same as |
|---|---|---|---|---|---|
| `safe` (the default) | Zig's `ReleaseSafe`, Erlang | stops with an error | checked | on | no flags |
| `go` | Go | wraps around silently | checked | on | `@unchecked(overflow)` on each of your functions |
| `rust` | Rust's `--release` | wraps around silently | checked | off | `@unchecked(overflow)` on each function, and `--no-preempt` |
| `c` | C's `-O2` | wraps around silently | **not checked** | off | `--unchecked --no-preempt` |

- **Only your code changes.** The standard library (`http`, `json`, `net`, ...) and your packages keep every check.
- **`@checked` keeps one function fully checked**, whatever the profile, and with `--unchecked` and `--like-c` too: put it on code that handles money or input from outside.
  ```
  @checked
  fn charge(cents: Int, quantity: Int) -> Int {
    cents * quantity            // an overflow here still stops the program
  }
  ```
- **The build says which profile it used** and what it turned off, under `settings:`, so a fast build never goes unnoticed:
  ```
  settings:
    profile rust (as Rust's --release): no overflow checks in your code (overflow wraps around), no time slices
  ```
- **`--profile` wins over `binx.json`**: `binx build --profile safe` builds a fully checked version of a project whose `binx.json` says `rust`. `--strict` turns every check on, whatever the profile.
- **`binx test` runs each test twice**, with every check on and with the profile, and fails a test whose result differs, as it does for `@unchecked`.
- **A profile copies how the code is built, not a speed.** See [what a profile promises](#what-a-profile-promises) below. `c` builds your own code as `--unchecked --no-preempt` does (packages keep every check), and `go` and `rust` gain what `@unchecked(overflow)` gains. On most code that's nothing, because the compiler already proves most checks unnecessary and leaves them out: [the table below](#which-mode-to-use) shows where it isn't. Measure your own program.

#### What a profile promises

A profile **doesn't promise that language's speed**. It promises that BinX builds the machine code the same way that language's compiler does, as far as checks go: the instructions sent to the processor test the same things, and skip the same things.

Take `a * b` with the `rust` profile. Rust's `--release` sends the processor one multiplication, with no test for overflow; BinX with `rust` does the same, where by default it sends a multiplication followed by a test that stops the program if the result overflowed. An index `xs[i]` gets a bounds test in both, as Rust's does. And neither stops a long loop to give other work a turn.

What the profile can't copy is everything else that decides the speed:

- **The optimizer.** BinX uses LLVM for number crunching, as other compilers do, but each language gives LLVM different information, so the same loop can still come out a little different.
- **The libraries.** A program in Go spends part of its time in Go's garbage collector and libraries; a BinX program in BinX's. A profile doesn't change those.
- **How the program is written.** Two programs doing the same job in two languages rarely do it the same way.

So with the same profile, BinX often lands where that language does, sometimes faster, sometimes slower. The benchmarks on this site show both: BinX's default build and its tuned build, next to each language.

Which to pick: `safe` for anything facing the outside world; `go` for a service whose numbers can't realistically overflow and that wants a little more speed; `rust` for batch jobs and number crunching on your own data; `c` only for trusted, measured hot code. On a web server, none of them measured faster than `safe`: its time goes to the network.

### Which mode to use

Start with the default and change it only when a measurement says so. Each mode trades something away; none is faster at everything.

- **The default** (`binx build app.bx`): for anything that faces the outside world or runs for a long time: web servers, APIs, workers, command-line tools. Every overflow and bad index stops the program with a clear message instead of corrupting data, and no process can freeze the others. Most checks the compiler can prove unnecessary are already left out, so the cost is small: within a few percent of C on most of our benchmarks.
- **`--no-preempt`**: for batch jobs that run, compute and exit: a report, a data conversion, a simulation. Still fully checked. Long loops save the time-slice test on each pass. Don't use it for servers: one slow request could hold up every other connection on its thread.
- **`--unchecked`**: for trusted number crunching where you have tested the code well and the input can't be chosen by an attacker: matrix math, physics, image or DNA processing on your own data. It makes tight loops faster (up to about 2× on matrix multiplication), but an overflow gives a wrong number silently and a bad index can corrupt memory. Never use it on code that parses input from the network.
- **`--unchecked --no-preempt`**: the closest to C: offline calculations on trusted data, benchmarks. You accept both risks above.
- **`--like-c`** (experimental): the same, minus two more safety nets: an overflow may do anything (as in C, not just give a wrong number), and each process has one fixed 8 MB stack. On our benchmarks it measures the same as `--unchecked --no-preempt`, which already ties C (`bench/compute.sh` compares both with C, Rust, Go and hand-written assembly). It's there to build on: if a future workload shows a real gap, this is where the fix goes. Use `--unchecked --no-preempt` instead unless you're measuring.

### What the flags gain, measured

Seconds, best of 7 runs, on an Apple Silicon Mac with nothing else running (`bench/compute.sh` runs them all, so you can check on your machine). Lower is better.

| Benchmark | What it does | Default | `--unchecked --no-preempt` | `--like-c` | C (`-O2`) |
|---|---|---|---|---|---|
| matmul 600×600 | multiplications on list items in a triple loop | 1.20 | **0.70** | 0.71 | 0.70 |
| fib(40) | millions of small recursive calls | 0.36 | **0.32** | 0.31 | 0.31 |
| sieve | marks in a 20-million-item list | 0.66 | 0.65 | 0.66 | 0.66 |
| primes | division in nested loops | 0.23 | 0.23 | 0.23 | 0.26 |
| maps | a million inserts, 10 million lookups | 0.20 | 0.20 | 0.21 | 0.50 |
| n-body | Float math on a few list items | **0.65** | 0.68 | 0.69 | 0.97 |

What this shows:

- **Big win: arithmetic on list items in tight loops.** Matrix multiplication goes from 1.20 s to 0.70 s, because each multiplication in the checked build also tests for overflow, and the indexes are checked too. Image processing, matrix math and simulations on integer grids are in this group.
- **Small win: many tiny function calls.** fib saves about 10%: each call does less work, so a check is a bigger share of it.
- **No difference: most other code.** When the checks can be proven unnecessary (the compiler already leaves those out), or the time goes to memory, division or the operating system, the default build is as fast as the flags. That's the sieve, primes, maps, and web servers.
- **Sometimes slower: Float math with list indexes.** n-body is a few percent *faster* in the default build. With checks on, the compiler proves before the loop that every index stays in range and that nothing overflows, and the optimizer uses that. With `--unchecked`, Int math wraps around, which it can't reason about as well.
- **`--no-preempt` isn't always faster.** A loop with time slices is cut into chunks, and BinX asks LLVM to unroll small loops either way, so the pauses cost almost nothing. On the tuned sieve (`sieve_tuned.bx`), `--unchecked` alone (0.57 s, tying hand-written assembly) beats `--unchecked --no-preempt` (0.62 s). Measure before turning time slices off.
- **`--like-c` adds nothing measurable yet** over `--unchecked --no-preempt`; it's experimental.

So: start with the default, measure, and add `--unchecked --no-preempt` only to a program that does heavy integer arithmetic on lists, and only if the measurement shows a gain.

For servers, these flags matter much less than you might expect. A web server spends most of its time in the operating system's networking, so a fully unchecked BinX server measured only a few percent faster than the default one on Linux, within the noise. Keep servers on the default.

### Fine-tuning: what other languages offer, and BinX's equivalents

Every language that compiles to machine code lets you trade something for speed. BinX's rule: **change one thing, in one place, visibly.** A setting on one function beats a flag on the whole program, and every setting is printed with the build.

| What you want | BinX | C / C++ | Rust | Zig | Go |
|---|---|---|---|---|---|
| Optimize | always (LLVM `-O2` for number-crunching code) | `-O2`, `-O3` | `--release` | `ReleaseFast` | always |
| One language's trade-offs, in one word | `--profile go`, `rust` or `c` ([profiles](#profiles-another-languages-trade-offs)) | — | — | — | — |
| No overflow checks | `@unchecked(overflow)` on a function, or `--unchecked` | never checked | release builds (`overflow-checks = false`) | `ReleaseFast` | never checked |
| Wrap around on purpose, one operation | `+%` `-%` `*%` | `unsigned` math | `wrapping_add` | `+%` | default |
| No bounds checks | `@unchecked(bounds)` on a function, or `--unchecked` | never checked | `unsafe { get_unchecked(i) }` | `ReleaseFast` | `-gcflags=-B` |
| Everything off, one block | `@unchecked` on a function | — | `unsafe` | `@setRuntimeSafety(false)` | — |
| Inline / don't / rarely runs | `@inline`, `@noinline`, `@cold` | `inline`, `__attribute__((noinline, cold))` | `#[inline]`, `#[inline(never)]`, `#[cold]` | `inline fn`, `@branchHint(.cold)` | `//go:noinline` |
| Read a fixed-width number from bytes | `b.int32_be(at)` | `memcpy` + `ntohl` | `i32::from_be_bytes` | `std.mem.readInt` | `binary.BigEndian.Uint32` |
| Turn every check back on for an audit | `--strict` (and `binx test` compares automatically) | sanitizers | debug build | `Debug` | — |
| Use this exact processor's newest instructions | planned | `-march=native` | `-C target-cpu=native` | `-mcpu=native` | `GOAMD64=v3` |
| Optimize from a real run | [planned](roadmap.md#later) | PGO (`-fprofile-use`) | PGO | — | PGO (`default.pgo`) |
| Whole-program optimization | always: the whole program, packages included, is one unit | LTO | LTO | always | always |

**When each pays off**, from what we measured:

- **`@unchecked(overflow)`**: loops that do a lot of integer arithmetic: decoding records, hashing, matrix math. On the COBOL benchmark, the tuned version (this setting, plus the field positions written in the code) takes 0.24 s, tying Rust, against 0.28 s for the default. Nothing for code that waits on the network or the disk.
- **`@unchecked(bounds)`**: only when the compiler can't prove an index safe and the loop is hot. Usually worth less than you'd think: most checks in simple loops are already proven away. On the COBOL job it added nothing measurable on top of `@unchecked(overflow)`.
- **`+%`**: whenever wrapping is what you mean (hashes, checksums). It's correct there, not only faster.
- **`@inline`**: small functions called in a hot loop, when the compiler didn't inline them itself (it already does for helpers up to 24 statements).
- **`@cold`**: error-reporting functions called from hot code.

Before shipping a setting that turns off a check: run `binx test` (it runs your tests with and without it and compares), and keep the setting on the one function that needs it.

When a flag weakens safety, the compiler prints it with the build, so a production build made with `--unchecked` or `--like-c` never goes unnoticed. (`binx run` doesn't repeat a flag you just typed.)

A build refuses any leftover `dd` or `dump` call (they're for debugging with `binx run` and `binx test`; see [language.md](language.md#debugging-with-dump-and-dd)).

Flags can come in any order around the file name.

### One file, nothing to install

`binx build` makes **one executable file** containing your code, the packages you use, the parts of the standard library you call and the runtime (scheduler, memory, networking). Copy it to the server and run it: no BinX, no packages and no `.bx` files are needed there, and nothing is downloaded. Functions nothing calls are left out.

| | What it needs on the computer that runs it | Size (the web server example) |
|---|---|---|
| **Linux** (default) | Nothing: the C library is built in, so it runs on any Linux, including Alpine and empty `scratch` containers | about 1.3 MB |
| **Linux** with `--system-libc` | The system's C library (`libc`), which standard Linux systems (Ubuntu, Debian, Fedora, Amazon Linux) have, but Alpine and `scratch` don't | about 580 KB |
| **macOS** | `libSystem`, which every Mac has (Apple requires every program to use it) | about 470 KB |

This is what Go does by default. C and Rust need the system's C library unless you ask for a static build (`-static` in C, the musl target in Rust).

**Want a smaller file, and the C library's security patches from the system's updates?** Use `--system-libc`, on servers you know have glibc. [Deploying](deploying.md) explains when it fits, and what each error means if a program won't start. BinX doesn't use the parts of the C library that matter most there (it doesn't look up host names through it), so the built-in copy is a safe default.

**The processor still has to match.** BinX builds for the processor it runs on: ARM64 (Apple Silicon, AWS Graviton, Raspberry Pi 4 and 5) or, on Linux, Intel/AMD (x86-64). For another one, name it: `binx build --target linux-x86_64 server.bx` builds an Intel/AMD Linux program from an Apple Silicon Mac (see [building for another system](#building-for-another-system---target)).

A build takes about a tenth of a second. BinX's runtime (processes, networking, memory) is compiled once and kept in `~/.binx/cache`, so a build only compiles your code and links. The first build after installing or updating BinX, or after a C compiler update, compiles the runtime again: BinX says so, and it takes from a few seconds to half a minute, depending on the computer. Deleting `~/.binx/cache` is always safe.

### Building for another system: `--target`

```sh
binx build --target linux-x86_64 server.bx -o server
binx build --target linux-arm64 server.bx -o server
```

Builds a program for another system or processor than this computer's: a Linux server's program from your Mac. The targets are `macos-arm64`, `linux-arm64` and `linux-x86_64` (other spellings work too: `linux-amd64`, `x86_64-linux`, `aarch64-linux-musl`).

The first build for a target asks before downloading what it needs (a linker and that system's C library, about 18 MB in all), once. A script or CI run isn't asked: the build stops and says to run `binx toolchain add <target>` first, or to set `BINX_KITS=yes`. Every detail, including offline computers: [Deploying: building on your Mac for a Linux server](deploying.md#building-on-your-mac-for-a-linux-server---target).

Not with `binx run` or `binx test`, since the program can't run here, nor with `--system-libc`, which needs the Linux computer's own C library.

## `binx audit`

Checks the project's packages for known security problems:

```sh
binx audit
```

```
money 1.1.0 (github.com/acme/money): BINX-2027-0001
  high: split() can lose a cent on negative amounts
  fixed in 1.2.3: run `binx update money`
  https://github.com/acme/money/security/advisories/1

1 known problem in 1 of 4 packages (advisories: https://raw.githubusercontent.com/binx-packages/packages/main/advisories.json)
```

- **Every package in `binx.lock` is checked**, the ones that come through other packages too: those say `(via a package)`, and `binx why <package>` shows which of yours brings it in.
- **The worst problems come first** (critical, high, medium, low), each with the fix: `binx update` when the fixed version has the same major version, `binx add ...@<version>` when it's a new one (read its changes first), or that there's no fix yet.
- **It exits with 1 when it finds a problem**, so a CI step or a `deploy` [task](#binx-task) can stop: `"deploy": ["binx audit", "binx test", ...]`.
- **A package used from a branch** is checked by commit when an advisory lists `commits`; otherwise it says `not checked` and suggests using a version.
- **The advisories** are one public list, `advisories.json` in [binx-packages/packages](https://github.com/binx-packages/packages), where anyone can report a problem with a pull request (its README says how). `binx audit` keeps a copy in `~/.binx/cache`, and uses it, saying how old it is, when there's no network. `BINX_ADVISORIES_URL` reads the list from elsewhere: a company mirror, or a file.
- Packages from local folders (`"../greet"`) have no versions, and aren't checked.

## `binx sbom`

The software bill of materials: everything that can end up inside a program built from the project, in the [CycloneDX](https://cyclonedx.org) 1.5 format that supply-chain tools read (Dependency-Track, Grype, GitHub's dependency graph).

```sh
binx sbom                 # prints it
binx sbom -o sbom.json    # writes it to a file
```

It lists:

- **every package**, including the ones packages use: its version, the git commit, the SHA-256 of its files (the same one [`binx.lock`](packages.md#binxlock) checks on every build), its license and where it comes from;
- **BinX's standard library and runtime**, at the compiler's version;
- **the C code of others that BinX can build in**, each with its version and license: Mbed TLS, Monocypher, mlkem-native, mldsa-native, the parts of fiat-crypto, secp256k1 and BoringSSL behind P-256 signatures, BoringSSL's encryption, s2n-bignum's X25519, and SQLite. They're listed even when your program doesn't use them: only what it uses is built in.

It has no date and no random serial number, so the same project gives exactly the same file: an auditor can compare two of them, or keep one with each release. It reads only `binx.lock`, so it needs no network. A package's license comes from its binx.json's `"license"` (`"MIT"`), or else from its LICENSE file. One that isn't an identifier from the [SPDX list](https://spdx.org/licenses/) is written as a name.

## `binx sign` and `binx verify`

```sh
binx sign 1.2.0                      # in a package: tag v1.2.0, signed with your SSH key
binx sign 1.2.0 --key ~/.ssh/work.pub
binx verify                          # in a project: who signed each package
```

`binx sign` makes a release tag signed with your SSH key (`--key`, else git's `user.signingkey`, else `~/.ssh/id_ed25519.pub`), checks it, and prints the fingerprint users can require. It refuses uncommitted changes and existing tags, and leaves no tag behind if signing fails. `binx verify` lists each package's version and signer, and says whether binx.json lists that key or binx.lock recorded it the first time. Downloads check signatures by themselves; see [Signed packages](packages.md#signed-packages) for the rules, and `"signatures"` and `"signers"` in binx.json.

## `binx task`

The project's own commands, kept in `binx.json` so everyone on the team runs them the same way, like Composer's and npm's `scripts` or `deno task`:

```json
"tasks": {
  "dev": "binx run --watch server.bx",
  "test": "binx test",
  "check": ["binx fmt --check", "binx test"],
  "deploy": ["@check", "binx build --target linux-x86_64 server.bx -o build/server", "scp build/server prod:/srv/shop"]
}
```

```sh
binx task deploy              # runs it
binx task                     # lists the project's tasks
binx task test --coverage     # words after the name go at the end of its command
```

- **A task is one command, or a list** that runs in order and stops at the first command that fails, with its exit code, or 128 and the signal's number when a signal stopped it (`binx task deploy` never copies a build whose checks failed).
- **`@name` in a list runs another task** there. Tasks that call each other in a circle are an error that names the circle.
- **Commands run with the system shell** (`sh`) in the project's folder (where `binx.json` is), from any folder inside it, so `&&`, pipes, `$VARS` and `$(...)` work as in a terminal.
- **`binx` in a task is the same binx** that runs it, even when it isn't on `PATH`. The variable `BINX_TASK` holds the running task's name.
- **Each command is printed before it runs** (`> deploy: scp build/server prod:/srv/shop`, on stderr).
- **A mistyped name** says which tasks there are, and the likely one: `this project has no task `deplyo`; did you mean `deploy`?`

`binx new` starts projects with a few: `dev` (web, none), `test`, and `build` (web, cli).

## `binx toolchain`

```sh
binx toolchain list                          # the targets, and which are ready
binx toolchain add linux-x86_64 linux-arm64  # download their kits now (CI, offline computers)
binx toolchain remove linux-x86_64           # delete one (or --all)
```

The kits `--target` uses, kept in `~/.binx/toolchains`. `list` prints:

```
macos-arm64    this computer
linux-arm64    downloads 1 MB on first use
linux-x86_64   ready
```

## `binx new`

Starts a new project in its own folder, ready to run and test, like `laravel new`, `cargo new` or `npm create`.

```
$ binx new web shop
created shop/: a web server with routes, JSON and tests
next:
  cd shop
  binx run --watch main.bx
  binx test
```

Or leave the kind out, and it asks:

```
$ binx new shop
Which kind of project?
  1) none  just a program that prints a line: start from nothing
  2) web   a web server with routes, JSON and tests
  3) cli   a command-line tool that reads its arguments, with tests
  4) lib   a package for other projects to `binx add`, with tests
Choose 1-4 [1]: 2
```

Type a number or a name; Enter picks `none`. `binx new` alone asks for the name first. Without a terminal (a script, CI) nobody can answer, so there `binx new shop` stops and shows the command with the kind in it.

| Template | What you get |
|---|---|
| `none` | Just `main.bx`, a program that prints a line, to start from nothing |
| `web` | A web server: `routes.bx` (what each address answers, as JSON or text), `main.bx` (starts it on `PORT`, 8080 by default) and `routes_test.bx` (tests that call the routes directly, without starting a server) |
| `cli` | A command-line tool: `greet.bx` (its work), `main.bx` (reads the arguments) and `greet_test.bx` |
| `lib` | A package for other projects to `binx add`: `shop.bx` (named after the package, as packages need) and `shop_test.bx` |

Every project also gets a `binx.json` (what `binx init` writes, plus tasks and, for programs, the [sandbox](sandbox.md)), a `README.md` with the commands, and for programs a `.gitignore` for the built executable. The tests pass and the code is formatted from the start, so `binx test` and `binx fmt --check` are green before you change anything.

- **The name** becomes the folder and the package: lowercase letters, digits, `_` or `-`, starting with a letter. In code, `-` becomes `_` (`tax-report` is `import tax_report`), and capital letters become small ones.
- **An existing folder** is never touched: `binx new` stops. To add BinX to a folder you have, use `binx init` inside it.
- **Safe from the start:** a new program runs in the [sandbox](sandbox.md), allowed only what its template needs: `web` may use the network, `none` and `cli` nothing. The day it reads a file, the build says what to add to `binx.json`: `"sandbox": {"read": ["config"]}`. A `lib` has none: the project that uses it decides.
- `binx new --list` shows the templates.

## `binx run`

Compiles to a temporary executable, runs it, then deletes it. The exit status is the program's own.

```sh
binx run app.bx
binx run --unchecked --no-preempt app.bx
binx run app.bx first second      # arguments after the file go to the program
```

Flags must come **before** the file name here, because everything after the file belongs to the program.

**Stopping.** The program stops with `binx run`. A TERM sent to `binx run` (by `kill`, `docker stop`, systemd or a CI time limit) goes on to the program, so a server finishes the requests it's handling, as it would on its own ([graceful shutdown](stdlib.md#stopping-graceful-shutdown)); binx then ends with the program's exit code. Ctrl-C, Ctrl-\\ and a closed terminal reach the program directly, and binx waits for it. A program ended by a signal gives 128 plus the signal's number, as a shell reports it (143 for TERM). The program also gets TERM if `binx run` itself is killed outright (`kill -9`): at once on Linux, within a second on macOS.

A program started by `binx run` can be watched with [`binx top`](#binx-top); add `--no-top` to leave that out.

## `binx run --watch`

Rebuilds and restarts your program every time you save. Made for web servers and anything you're changing and trying again and again.

```
$ binx run --watch app.bx
binx: watching 4 files in . (Ctrl-C to stop)
listening on 8080

binx: app.bx changed: rebuilding
listening on 8080
```

- **What it watches:** every `.bx` file and `binx.json` in the project's folder (where `binx.json` is, or the file's own folder), including subfolders. Hidden folders, `target`, `vendor` and `node_modules` are skipped.
- **A save with a mistake:** binx shows the error and keeps watching. A server keeps running the last version that built, so it still answers while you fix it.
- **Restarting:** the old program is asked to stop with SIGTERM, so a BinX server finishes the requests it's handling (see [graceful shutdown](stdlib.md#stopping-graceful-shutdown)). After 3 seconds it's stopped for good.
- **A program that ends on its own** (a script, not a server): binx says so and waits for the next save to run it again.
- **Stopping:** Ctrl-C, closing the terminal, or `kill` stop the watch and the program together, so no server is left behind on its port.
- **Options and arguments:** everything `binx run` takes works the same: `binx run --watch --unchecked app.bx --port 9000`.

## `binx repl`

Type BinX and see the result at once, without a file: to try a method, check what an expression gives, or explore a standard module. It's like `php artisan tinker`, or typing `python` or `node`.

```
$ binx repl
BinX 0.1.0 repl: type BinX and press Enter (:help for help, Ctrl-D to leave)
binx> let cities = ["Montreal", "Laval", "Quebec"]
binx> cities.len()
3
binx> for c in cities {
  ...   print(c.upper())
  ... }
MONTREAL
LAVAL
QUEBEC
binx> fn double(x: Int) -> Int {
  ...   x * 2
  ... }
ok: fn double
binx> double(cities.len())
6
binx> let n: Int = "no"
error: the value of `n` must be Int, but this is String
...
```

- **An expression shows its value.** A statement (`let`, `var`, a loop, a call like `print(...)`) joins the session. `fn`, `type`, `enum` and `import` add a declaration.
- **An unfinished line continues:** while a `{`, `(` or `[` is open, the prompt becomes `...`.
- **A line with an error is left out,** so the session stays as it was. The errors are the compiler's own, with the same `help:` lines.
- **Commands:** `:show` prints what you've typed so far (the lines that worked, ready to paste into a file), `:reset` starts over, `:help`, and `:quit` or Ctrl-D to leave. On a line of their own, they work in an unfinished line too, and drop it.

How it works: the session is a program, checked as a whole on every line and run again from the start on the interpreter the [playground](https://binx-lang.org/playground) uses; only the new output is shown. So something random, or the clock, can give a different value the second time, and a line that runs for more than 10 seconds is stopped.

What it can't do yet, like the playground: no files (`fs`), no named time zones (only `"UTC"`), no network servers and no HTTPS. Those need the operating system: put the code in a file and use `binx run`.

## `binx check`

Type-checks a program and everything it imports without producing any code. It prints `ok: <file>`, or the errors. It's quick, so it works well in an editor's save hook.

**Mistakes in several functions are shown at once**: the first one of each function, for up to ten functions, then how many are left. A mistake that comes before the functions, such as a missing `}` or an unknown type, is shown alone, since what follows it can't be read yet.

A file without `fn main` is checked too: a module (a package's `money.bx`) is checked as a library, so the functions it offers don't count as unused, and a test file (`money_test.bx`) with the `main` that [`binx test`](#binx-test) gives it. `binx build` and `binx run` still need a `main`.

### Unused code is an error

A program with an unused `import` or an unused variable doesn't compile (`build`, `run` and `check` all refuse it). Every unused declaration is listed, not just the first:

```
error: module `json` is imported but never used
 --> app.bx:1:8
  |
1 | import json
  |        ^^^^
  = help: remove `import json` (`binx check --fix` can do this)
error: `total` is declared but never used
 --> app.bx:6:7
  |
6 |   let total = price * 2
  |       ^^^^^
  = help: remove it, or name it `_total` to keep it on purpose (`binx check --fix` can do this)
```

`binx check --fix` shows its changes, then makes them. It removes a variable only when working out its value can't do anything: call a function, or stop the program (`10 / n` does when `n` is 0). Those it renames to `_total`, so the line still runs, and what it can't decide it leaves to you.

A variable counts as used when its value is read. Assigning to it (`total = 5`) doesn't count. Starting a name with `_` marks a value you ignore on purpose.

Code that can never run is refused the same way: lines after a `return`, `break`, `continue` or `panic`, or after an `if`/`else` or `match` that returns in every branch. Such code is usually a mistake, like a line meant to run before the `return`:

```
error: this code never runs
 --> app.bx:5:7
  |
5 |       print("found {id}")
  |       ^^^^^^^^^^^^^^^^^^^
  = help: it comes after the `return` above it: remove it, or move it before (`binx check --fix` removes it)
```

A line that also holds a comment stays: you say what becomes of the comment.

### `--critical`: ready for a program that can't fail?

```sh
binx check --critical main.bx
```

Lists what [critical mode](critical-mode.md) would refuse, with what to write instead, without turning it on in `binx.json`. It exits with 1 when there's something to change. A file without a `main`, like a package's, is judged as a part of a program: the memory limits and the sandbox are left to the program.

### `--permissions`: what each package can reach

```sh
binx check --permissions app.bx
```

Lists what your code and each package reach (the network, files, environment variables) and through which `import`, then what binx.json's `"permissions"` allows. Anything a package uses that isn't allowed is then an error; [`binx allow`](#packages-binx-init-add-remove-update-allow) accepts it. See [Permissions](packages.md#permissions-what-a-package-can-reach).

### `--failures`: where every failure goes

```sh
binx check --failures app.bx                 # the report
binx check --failures --strict app.bx        # for CI: exit 1 if a failure can stop the program
binx check --failures --since v1.2 app.bx    # and what changed since a git tag or commit
```

For each function of your program (not the standard library or packages): the kinds of failure it can give its caller and where each comes from, and every place a failure is handled.

```
orders.bx
  find_order     can fail           Invalid  (line 11)
                 can fail           NotFound  (line 17)
  checkout       can fail           NotFound, Invalid  (from find_order, line 31)
                 can fail           Conflict  (from charge, line 32)
  total_or_zero  can fail           Invalid  (from find_order, line 38)
                 handled            NotFound  (catch from find_order, line 38)
  route          handled            NotFound, Invalid, Conflict  (given to answer from checkout, line 44)
  main           stops the program  Unavailable  (from load_config, line 50)

3 function(s) can fail; 2 place(s) handle a failure; Unavailable can stop the program (they reach `fn main() -> !`).
```

- **can fail:** the function passes this kind up to its caller.
- **handled:** a `catch`, `??` or `match` deals with it here, or it is given to a function that takes a result (like `http.answer`, which turns it into an HTTP status).
- **stops the program:** it reaches `fn main() -> !`, which prints it and exits.
- **some other failure:** the kind can't be known where it's written (a result kept in a variable, or a function passed as a value).

`--strict` exits with status 1 when something can stop the program, so CI can refuse a server whose `main` can be ended by one bad request. `--since <rev>` adds what changed since that git revision, for code review:

```
Since v1.2:
  find_order  can now fail with Unavailable (line 13)
  checkout  can now fail with Unavailable (from find_order, line 31)
```

The same information shows when you hover a function in your editor: "Can fail with `NotFound` (line 17), `Invalid` (from `load`, line 4)."

### `--fix`: remove unused code and write missing parentheses automatically

```sh
binx check --fix app.bx         # show what would change, then ask
binx check --fix --yes app.bx   # apply without asking (scripts, CI)
```

`--fix` shows the change as a diff, removed lines in red with `-` and added lines in green with `+`, like GitHub, and only writes the files if you answer `y`:

```
--- app.bx
+++ app.bx (after)
@@ line 1 @@
- import json
  import helper

@@ line 8 @@
  fn main()
-   let a = 5
-   let b = a + 1
-   let r = double(4)
+   let _r = double(4)
    print("result: ", helper.twice(3))

Apply these changes to 1 file? [y/N]
```

What it does with each kind of unused code:

| Unused | Fix |
|---|---|
| `import name` | The line is removed. |
| A variable whose value is simple (numbers, text, other variables, operators, lists of those) | The declaration is removed, along with plain assignments to it. |
| A variable whose value calls a function, like `let r = double(4)` | It's renamed `_r`, so the call still runs. Removing it could skip something the function does. |
| A variable that calls a function and is also reassigned | Left for you to decide. The error explains this. |

It also puts parentheses around a [calculation over several lines](language.md#long-calculations) when a line ends with its sign:

```
-   let total = price +
-     shipping
+   let total = (
+     price
+     + shipping
+   )
```

Removing one variable can leave another unused (`b` was the only reader of `a` above), so `--fix` repeats until nothing more changes, and it fixes imported modules of your own too. When there's nothing to fix it says `nothing to fix`. Without a terminal to ask in, it applies nothing unless `--yes` is given.

## `binx upgrade`

Shows what moving your project to the newest [edition](language.md#editions) changes in your code, and why, without changing anything. BinX has one edition today, 2027, so for now it finds names that use a [reserved word](language.md#reserved-words) (in code pasted in from elsewhere, say) and renames them. Run it in your project's folder (or give a file of it); it reads every `.bx` file of the project:

```
$ binx upgrade
`shop` is on edition 2027, the newest.

Renaming reserved words changes 7 places in 2 files:

error: `where` is a reserved word in edition 2027
 --> helper.bx:2:4
  |
2 | fn where(text: String, word: String) -> Int {
  |    ^^^^^
  = help: edition 2027 keeps `where` for a feature to come (conditions on shared behavior); rename it, for example to `where_` (`binx upgrade --fix` renames it everywhere)
...
and 1 call to what's renamed (like `helper.where(...)` or `query.where(...)`), renamed with it

Run `binx upgrade --fix` to see these changes as a diff and apply them.
```

When a newer edition exists and your project is on an older one, the same report starts with `` `shop` is on edition 2027; the newest is 2030. ``, lists what moving up changes, and `--fix` also sets the new edition in `binx.json`.

### `--fix`: make the changes

```sh
binx upgrade --fix         # show the changes as a diff, then ask
binx upgrade --fix --yes   # apply without asking (scripts, CI)
```

`--fix` makes every change the report lists, everywhere it's needed (a renamed function is renamed where other files call it, a renamed method wherever it's called on a value of its type, and both inside strings' `{...}`). Before showing you anything, it checks that everything in the project that compiled still does under the new rules: each program (a file with a `fn main()`), library and test. It then shows the changes as a diff, like `binx check --fix`, and writes them only if you answer `y`:

```
--- main.bx
+++ main.bx (after)
@@ line 13 @@
- let where = helper.where("Montreal, Quebec", "Quebec")
+ let where_ = helper.where_("Montreal, Quebec", "Quebec")
...
renamed 7 names
```

A new name never takes one already used in the project: if `where_` exists, it becomes `where_2`. Fields and names after a dot keep their names (see [reserved words](language.md#reserved-words)). When nothing needs to change it says `ok: nothing in it needs to change`. A file outside any project is read in the newest edition, so `binx upgrade --fix app.bx` works on it too (`binx run` points there). Once a later edition exists, `--fix` also sets `"edition"` in `binx.json`, and packages your project uses aren't changed: each moves up on its own, and works with your project in either edition.

## `binx self-update`

Installs the newest BinX in place of the one you have:

```
$ binx self-update
binx 0.2.0 is out (you have 0.1.0)
downloading https://github.com/binx-lang/compiler/releases/download/v0.2.0/binx-macos-arm64
updated binx 0.1.0 → 0.2.0 (/usr/local/bin/binx)
what's new: https://github.com/binx-lang/compiler/releases/tag/v0.2.0
```

`binx self-update --check` only says whether there's a newer one. BinX is one file (the runtime and the standard library are inside), so updating replaces one file. Before replacing it, the download must match the release's SHA-256 checksum and must run and say the version it's released as; if anything fails, the binx you have stays as it was. Until 1.0, some features may change when the middle number goes up (0.1 to 0.2): [what to expect](stability.md). From 1.0 on, a new version never breaks your code: changes that would are kept for a new [edition](language.md#editions), which you move to when you choose, with [`binx upgrade`](#binx-upgrade).

Releases come for macOS on Apple Silicon and Linux on ARM64 and x86-64 (glibc 2.35 or newer: Ubuntu 22.04, Debian 12, Fedora 36 and later). A binx you built from source updates with `git pull` and `cargo build --release` instead: `self-update` says so rather than overwriting your build. If binx is in a folder you can't write to, run `sudo binx self-update`.

### The "newer version" note

When a newer BinX is out, `build`, `run`, `check`, `test`, `fmt` and `upgrade` start with one line:

```
note: binx 0.2.0 is out (you have 0.1.0): run `binx self-update`
```

It never slows a command down: a command reads what the last check found, and at most once a day it starts a new check in the background, for next time. There's no note (and no check) in CI, when the output isn't a terminal (scripts, pipes), for a binx built from source, or with `BINX_NO_UPDATE_CHECK=1`. Where the terminal has colors, the line is red.

### Small versions install themselves

When only the last number changes (0.1.0 to 0.1.1), the new version repairs mistakes and changes nothing that your programs use. The daily check installs it in the background, and the next command says so:

```
note: binx updated itself, 0.1.0 → 0.1.1. What's new: https://github.com/binx-lang/compiler/releases/tag/v0.1.1 (BINX_NO_AUTO_UPDATE=1 turns this off)
```

- **It waits a day after the version came out.** If a release turns out to be wrong, or somebody else's work, there's time to take it back before it reaches you. The day counts from the newest of its files, so a file that somebody exchanges in an old release waits too. The note is there from the moment the version is found, and `binx self-update` installs it at once, without the day.
- **It's checked as `self-update` checks it**: it comes over an encrypted connection only, its checksum is right, and it runs here and says the version it should. Until then it's in a folder that only you can open. If anything fails, your binx stays as it was.
- **It never happens where there's no note**: in CI, in scripts, offline, with a binx built from source. A binx in a folder that you can't write to isn't updated either, nor one that an administrator (root) runs, since it may be everybody's: you see the note instead.
- **To decide yourself**, set `BINX_NO_AUTO_UPDATE=1`: you still see the note. To be sure of the version a project builds with, say so in its `binx.json` (`"binx": ">= 0.1.1"`).

When the middle or the first number changes, you decide, with `binx self-update`.

## `binx explain`

Every error comes with a short `help:` line. For more, ask binx to explain it: you get a small program that causes the same error, exactly what binx prints for it, and the fix. It's the entry from the [errors page](errors.md), built into binx, so it works offline.

```
$ binx explain "a closure can't change"
a closure can't change total: it works on its own copy, made when the closure was created (Closures)

This program:

    fn main() {
      var total = 0
      let add = fn(x: Int) {
        total = total + x
      }
    ...
```

- **Paste the whole message or a few words of it.** Names in backquotes are yours (a variable, a type), so `` a closure can't change `count` `` finds the entry written with `total`. A leading `error:` is fine.
- **In your terminal, every error ends with the exact command** to run, on a `= more:` line. Scripts and editors don't get that line.
- When several entries are close, it shows the best one and lists the others to choose from.
- `binx explain --list` lists the errors it knows, grouped as on the [errors page](errors.md). When none has your message, it says so before it shows the closest one.

## `binx report`

Found a bug? Run `binx report` in your project's folder. It opens a new issue on GitHub, in your browser, with everything a bug report needs already filled in:

```
$ binx report
ok: opened a new issue in your browser, with this filled in:

- binx: binx 0.1.0 (commit 3f2a1c9e0, 2026-12-18) for macos-arm64, edition 2027
- system: macOS 15.2 (arm64)
- C compiler (cc): Apple clang version 17.0.0 (clang-1700.3.19.1)
- LLVM (compute functions): the same clang as cc
- project: shop, edition 2027, build {"profile":"rust"}
- packages: github.com/binx-packages/postgres@main (f7864d1cf)

Add what happened and the smallest program that shows it, then submit it.
```

You add what happened and the program, and press **Submit**. Nothing is sent until you do: binx only opens the page. What's filled in is exactly what's printed above. It never includes your code, and your home folder is written as `~`. It also leaves out the values of environment variables (it names the `BINX_*` ones that are set, which change how binx builds).

| Command | What it does |
|---|---|
| `binx report` | opens the issue in your browser (the quickest way, and the one to use) |
| `binx report --info` | prints the same lines, to paste into a chat, an email or an existing issue |
| `binx report ./app` | also says how a built program was built (see below) |

On a server over SSH, or on Linux with no screen, there's no browser to open: `binx report` prints the lines and the link to open on your own computer.

### How a program was built

Every program BinX builds carries a one-line note: the compiler's version and commit, the system it was built for, and the settings that weren't the defaults. It's a few dozen bytes of text that is never run, and doesn't change what the program does or how fast it runs. So when a program misbehaves on a server, you can find out exactly what built it, even if that server has no binx, or a different one:

```
$ binx report --info ./app
...
- program ./app: built by binx 0.1.0 (commit 3f2a1c9e0, 2026-12-18); linux-arm64; --unchecked, profile rust
```

The settings it lists are `--like-c`, `--unchecked`, `--no-preempt`, `--system-libc`, `--strict`, `--coverage`, the [profile](#profiles-another-languages-trade-offs), and `@unchecked in the code` when your own functions turn checks off. A program built with none of them lists none. A file binx didn't build says so: `no binx note`.

The commit ends in `+changes` for a binx built from source with uncommitted changes: that build isn't exactly any published version.

## `binx protoc`

Writes BinX code from Protocol Buffers (`.proto`) files, with no `protoc` to install: a type for each message, an enum for each enum, and `encode()` and `decode_...()` that write and read the same bytes as Google's libraries.

```sh
binx protoc proto/shop/order.proto -I proto -o src
```

| Argument | What it does |
|---|---|
| `file.proto` | The files to write code for; the files they import get theirs too |
| `-I folder`, `--include folder` | Where imports are found (more than one is fine); the current folder without it |
| `-o folder`, `--out folder` | Where the code goes; the current folder without it |
| `--full-names` | Modules named after the file's whole path: `shop/v1/order.proto` writes `shop_v1_order_pb.bx` |

Each file becomes a module named after it with `_pb`: `order.proto` writes `order_pb.bx`. Files with the same name in different folders get their folders' names too. A mistake in a `.proto` file stops with the file, line, column and what's wrong. Everything else, what each part of a `.proto` file becomes, and what isn't supported yet: [Protocol Buffers](protobuf.md).

## `binx mcp` and `binx skills`

```
binx mcp
binx skills install [--project | --dir <folder>]
binx skills list
```

For AI assistants: `binx mcp` is an MCP server (JSON-RPC over stdin and stdout) whose tools check, run, format and test BinX code and search these docs; `binx skills install` writes the BinX skills, with the docs, to `~/.claude/skills` (or the project's `.claude/skills` with `--project`, or any folder with `--dir`). See [Writing BinX with an AI assistant](ai-assistants.md).

## `binx tags`

Lists the code marked with `#[Tag(...)]`: every tag and how many places use it, or with names (`binx tags sql`, `binx tags sql payments`), each place having all of them, with its file and line, the line of code, the function it's in, its title and description. `--json` gives the same for tools, `--all` also reads downloaded packages, `--in <folder>` reads another folder. See [Tags](attributes.md#tags-tag).

## `binx guard`

```
binx guard ./shop                                      # say when it freezes or crashes
binx guard --restart --tell ./alert.sh ./shop --port 80 # start it again, and tell someone
```

Starts a built program and watches it from outside: a frozen program can't say that it's frozen. The program gives a sign of life every second by itself.

- `--within <seconds>`: how long without a sign of life is too long (30 by default, at least 2).
- `--tell <program>`: runs this program for each message, with the message as its only argument.
- `--restart`: stops a frozen program and starts it again, and starts it again after a crash.

It ends when the program ends, with the program's exit status, or 128 and the signal's number when a signal ended it (139 is a crash in C code). [When work gets stuck](stuck-work.md#binx-guard-the-watcher-outside) explains it all.

## `binx top`

```
binx top              # watch the running program (or list them, if several)
binx top <pid>        # watch this one
binx top --once       # print one snapshot and stop (for scripts)
binx top --all        # every process, not only those that fit the screen
binx top --json       # the same snapshot for another program to read
binx top <pid> --process <id>   # one process: what it's waiting in
```

Like `htop`, for the processes inside one BinX program. It refreshes every second until you press Ctrl-C, or until the program ends:

```
shop (pid 48213)   up 2h 14m   8 threads
41,203 processes: 2 running, 3 ready, 41,189 receiving, 9 sleeping
memory: 5.00 GB held by processes, 6.00 GB used by the program in all

LAST 30 MINUTES                   THEN           NOW        CHANGE
memory in all                 210.0 MB       6.00 GB      +5.79 GB
held by processes             104.0 MB       5.00 GB      +4.90 GB
processes                          900        41,203       +40,303
started                      1,200,000     1,260,410       +60,410
crashed                              1            38           +37
stopped                              0             0          same

CRASHED                               TIMES  LAST            WHERE
list index out of bounds                 37  12s ago         cart.bx:41
division by zero                          1  2h 1m ago       tax.bx:9

PLACES                        IN USE        MOST     HIGHEST  TURNED AWAY
web server, port 8080         41,190      49,152      41,190            0  NEARLY FULL
uploads in memory             1.2 MB     4.00 GB
answers on their way         84.0 KB     4.00 GB

ANSWERS                     HOW MANY      50% IN      95% IN      99% IN     SLOWEST
last minute                   12,400      1.2 ms      8.4 ms       21 s        21 s
last 30 minutes              371,200      1.1 ms      3.1 ms       12 ms       21 s

WAITING FOR A SERVER                 PROCESSES     LONGEST  BY PROCESS
pay.example:443                             38      21.4 s  40961 (checkout)
db.internal:5432                             2        3 ms  7170 (visitor)

STARTED IN                           PROCESSES      MEMORY        CHANGE
visitor                                 41,190     4.99 GB      +4.90 GB
cache                                        1     12.1 MB          same
main                                         1      2.2 KB          same

NAMED CHANNEL             WAITING MESSAGES     LIMIT  RECEIVERS WAITING
mailer                                  14      1000  0

      ID  STATE           MEMORY  FUNCTION                  NAME
      19  receiving      12.1 MB  cache                     cache
     347  network       126.0 KB  visitor
     ...
```

Read it from the top. **What changed** in the last half hour says whether this is new or was always so. **What crashed** says where to look first, with the file and the line. **Started in** says who holds the memory. In this one, something in `visitor` keeps 126 KB for each of 41,190 visitors who never leave, and `cart.bx:41` began to fail at about the same time.

- **States**: `running` (on a thread right now), `ready` (waiting for a free thread), `receiving` (waiting for a message), `sleeping` (in `time.sleep`), `network` (waiting for a socket), `waiting` (anything else, such as `p.wait()` or room in a full channel). Many that are `ready`, second after second, mean there's more work than threads.
- **Memory**: what the processes hold, as [memory limits](concurrency.md#memory-limits-a-runaway-process-is-stopped) count it, and the program's own total as the operating system sees it.
- **Last 30 minutes**: the program takes a look at itself every minute and keeps the last 30. This part appears once there's a minute to compare with.
- **Crashed**: processes that stopped on a panic, on a failure nothing handled, or over their memory limit. The same one on the same line counts up. The last 16 different ones are kept.
- **Places**: the connections inside each server (`http.serve`, `net.serve`, `tls.serve`), the most it lets in, the most there ever were, and how many it turned away because one visitor had enough. For web servers also what the bodies of requests take in memory, and the answers that visitors haven't taken yet. `NEARLY FULL` is from 80%, and at `FULL` whoever comes next waits outside. [Limits of servers](server-limits.md) says how to change them.
- **Answers**: how long the functions of your web servers take, from when the whole request is here until the answer is ready; not the time that the network needs. `50% IN` is what a usual visitor gets (p50, the median): half of them wait no longer, `95% IN` (p95) what 5 of 100 have to wait longer than, and `99% IN` (p99) 1 of 100. An average hides those: with 98 answers in 1 ms and 2 in 5 seconds, it says 101 ms, which nobody ever saw. Here, half of the visitors notice nothing, and 1 of 100 waits for 21 seconds. The numbers are right to an eighth, and for all routes together.
- **Waiting for a server**: which servers outside the processes wait for now, how many wait for each, how long the one that waits longest has heard nothing, and which process that is. Is this program slow, or the database, or the payment service? Here, 38 processes wait for `pay.example`, one for 21 seconds, so that's where to call. It counts every connection that the program made, whatever speaks over it: HTTP, a database, a queue. A process that listens for news all day waits long too, and that's fine.
- **Started in**: the processes together, by the function they started in, the most memory first.
- **Named channels** (`channel_named`): how many messages wait in each. A number that keeps growing means nothing is keeping up with it.
- **The processes**: the biggest first. **ID** is a number of its own for each (`main` is 1). It's never given to another one while the program runs. Later processes mostly have higher numbers, but each core hands out its own. **NAME** is the one it [registered](concurrency.md) with `process.register`, if any.

`--json` gives all of it to a script or a dashboard: sizes in bytes, times in milliseconds, all looks of the last half hour in `past`, and the 200 biggest processes in `biggest` (every one with `--all`):

```
binx top --json 48213 | jq '.crashes[0]'
{ "what": "list index out of bounds", "where": "cart.bx:41", "times": 37, "ago_ms": 12041 }
```

### One process

A process that has been waiting for too long: what is it waiting in? Take its ID from the list, and look inside:

```
$ binx top 48213 --process 347
shop (pid 48213)   up 2h 14m   8 threads

process 347, registered as courier-ana
state:  receiving
memory: 1.0 KB

IT'S IN
   1  next_order   (waits here)
   2  deliver
   3  courier   (started here)
```

Read it upwards: it started in `courier`, which called `deliver`, which called `next_order`, and there it waits for a message. When it waits for a server outside, the first line says which one, and for how long: `https_call   (waits for pay.example:443, 21.4 s so far)`. The nearest 64 functions are shown. A process that is working at that very moment has no place to show: look again. To find what keeps a process working, there's [`binx profile`](speed.md#where-does-the-time-go-binx-profile).

### Which programs can be watched

Every program that `binx run` or `binx build` makes: when something is slow at night, it's too late to build it again. It starts to listen after 0.15 seconds, so a short tool ends without ever opening anything.

| To leave it out | |
|---|---|
| One build | `binx build --no-top app.bx`, or `binx run --no-top app.bx` |
| Every build of a project | `"build": {"top": false}` in `binx.json` |
| [Critical programs](critical-mode.md) | It's left out by itself. `--with-top`, or `"top": true`, puts it in |

To look into a server in production, copy `binx` there too (it's one file), and run `binx top` as the user that runs the program.

### What it costs, and how it's kept safe

- **Measured**: a million processes take the same time and memory with it as without (344 and 346 ms, 354 MB both, the middle of 14 runs taking turns). The program keeps no list for it: the processes' records lie together in memory, and `binx top` looks through them when you ask. A program takes as long to start as without it.
- **A web server that counts how long its answers take**: 422,415 requests a second instead of 423,132 with 16 connections, and 848,655 instead of 849,260 with 256 (Linux on ARM64, the middle of 24 and 32 runs taking turns). Two runs of the same program differ more than that.
- **While nobody watches**: one socket file, and a thread that sleeps and takes one look a minute, for the last half hour. With a million processes that look takes 9 ms, so 0.015% of one core.
- **While `binx top` watches**: once a second the program writes a snapshot, on a thread of its own. The processes go on meanwhile: one that ends or starts during the snapshot may be missing in it.
- **Who can connect**: the socket is in `/tmp/binx-<your user id>/`, a folder only your user can open. If that folder belongs to someone else or others can open it, the program runs without `binx top` rather than expose anything. The socket only answers with the snapshot, whole, with the biggest processes, or with one process and the functions it's in: nothing else can be asked, and nothing in the program can be changed through it.
- **What it tells**: states, numbers, lines, and names of functions, processes, channels, and the servers that the program connects to (the first 254 different ones; all others together are `other servers`). Never the data the program works with, and never the address of a visitor. A crash shows its kind (`list index out of bounds`, not the index), or the text of a `panic("the shop is closed")` as it's written in the program. A text with a value in it, `panic("card {number} refused")`, is only `panic` here, with its line.
- **In a [sandbox](sandbox.md)**, the program opens its socket before the sandbox starts, and can't touch that folder afterwards: one that somebody broke into can't take the place of another program there.
- **`binx top` doesn't trust the program either**: it shows what the program says as plain text, so nothing in a name can command your terminal.
- **A viewer that disconnects** early can never stop the program, and one that stops reading is left after 10 seconds. A program that's killed leaves its socket file behind: the next `binx top` removes it, or the next program that opens one.

## `binx lsp`

```
binx lsp
```

The language server: what an editor talks to for BinX. It speaks the Language Server Protocol over stdin and stdout, so it works in VS Code, Cursor, JetBrains IDEs, Sublime Text, Neovim and Helix ([setup for each](editors.md#setting-it-up)). You don't run it yourself: the editor starts it.

What it gives the editor:

| | |
|---|---|
| **Errors as you type** | The same errors `binx check` gives, on the unsaved text, before you save. Unused variables and imports show faded. An error in another file of the program shows on that file. |
| **Hover** | The type of any expression or variable (`ana: User`), and a function's signature with the comment above it. |
| **Go to definition** | Functions, types, enum cases, fields, variables and parameters, in your files, your packages and the standard library (copied to `~/.binx/std/<version>/` so the editor can open it). |
| **Completion** | The names in scope, a value's fields and methods after a `.` (with their signatures, `upper() -> String`), and a module's functions and types after `http.`. Inside `time.zone("...")`, the time zones of your computer: type `amer` or `montreal` and pick `America/Montreal`. |
| **Warnings** | A zone name written in the code that your computer doesn't have (`time.zone("America/Montreall")`), with the closest names: "did you mean \"America/Montreal\"?". Only a warning: the server the program runs on may have other zone files. |
| **Format document** | `binx fmt`. |

It uses the compiler itself, so the editor and `binx check` always agree. A module (a file without `fn main`) is checked as part of the program that imports it: an open file with a `main` in the same project, or the project's `main.bx`. While a file has an error, hover, definitions and completion answer from the last version that compiled, so they keep working as you type.

[Editors and autocomplete](editors.md) has the setup for each editor and everything completion offers. The [playground](https://binx-lang.org/playground) gives the same completion, made by the same code, compiled to WebAssembly. It has no time zone files, so inside `time.zone("...")` it offers only `"UTC"`.

## `binx fmt`

Formats BinX source files in place, so all code looks the same:

```sh
binx fmt app.bx               # one file
binx fmt                      # every .bx file in this folder and below
binx fmt --check src          # change nothing: show the diff, exit 1 if any file needs formatting
```

What it changes:

- **Indentation:** 2 spaces per open `{` (blocks, and Maps written over several lines). A closing `}`, and `} else {`, line up with the line that opened the block. The lines inside a `(` or `[` go one level deeper than the line that opened it, and its closing bracket lines up with that line.
- **Braces:** a block's `{` goes at the end of the line that opens it, and `else` right after the `}`. A `{` or `else` on a line of its own is moved up. A block on one line gets spaces inside its braces (`if ok { 1 } else { 2 }`); a Map doesn't (`{"a": 1}`). Continuation lines of a long statement get one extra level.
- **Spacing:** one space around operators (`a + b`, `x -> y`) and after commas and colons (`f(a, b)`, `name: String`). No space inside brackets, before the `(` of a call, around `.` and `..` (`0..10`), after a unary minus (`-x`), or before `?`, `++` and `--`.
- **Lines:** at most one blank line in a row, none at the start or end of the file, no trailing spaces, and one newline at the end.

What it keeps: your line breaks, your comments (including the gap before a trailing comment, so comments lined up in a column stay lined up), and everything inside strings. The formatter checks its own work: if the result doesn't read as exactly the same program, it changes nothing and reports an error. Folders named `target`, `vendor` and `node_modules`, hidden folders, and links to folders are skipped.

## `binx test`

Runs the tests: every function named `test_...` in every file ending in `_test.bx`. See [Testing](testing.md) for how to write them.

```sh
binx test                      # every *_test.bx in this folder and below
binx test money_test.bx src    # these files and folders
binx test --filter taxes       # only tests or files whose name contains "taxes"
binx test --timeout 30s        # stop a test after 30 s instead of 10
binx test --memory "8 GB"      # stop a test above 8 GB instead of a quarter of the machine's memory
binx test --unchecked          # also --no-preempt, --like-c: test that build too
binx test --unchecked --no-compare   # only that build, skipping the default one
binx test --coverage           # report which lines of your code ran, file by file
binx test --min 80             # fail when coverage is below 80%
binx test --record             # write what the program does outside itself in binx.behaviour
binx test --seeds 1000         # run each test under seeds 1 to 1000, to find a race
binx test --seed 42            # run under one seed: the same order every time
binx test --seeds 1000 --faults all   # and on a simulated network that delays, splits and drops
```

Each test runs as its own program, in parallel with the others. A failed test shows what it printed and the error with its line. The exit status is 0 if every test passed and 1 otherwise.

**With a speed flag, or code with an [`@unchecked` setting](language.md#settings-on-a-function-inline-unchecked-), every test runs twice:** once with every check on (`--strict`) and once as asked, and the two must agree. This catches the risk those flags bring: a test that passes with `--unchecked` only because an overflow wrapped around instead of stopping the program.

```
  ✗ huge balance
      panic: integer overflow (at money.bx:2)
      ...
      It passes with --unchecked only because --unchecked turns off the check that caught this, so the result there is wrong.
```

**`--seeds N` hunts for races** between processes: each test runs under seeds 1 to N, which decide the order processes run in, and the first failure names its seed: `failed with --seed 3: replay it exactly with binx test --seed 3`. Under a seed the clock is virtual, so sleeps and time limits take no real time. See [Races](testing.md#races---seeds-and---seed) for what a seed controls.

**`--faults` makes the network fail on purpose.** Under a seed, a program's connections to itself go through a simulated network in memory; `--faults all` (or a list: `split,reset:10`) makes it delay messages, split reads, drop connections, refuse them and stall, each chosen by the seed, so a failure replays exactly: `failed with --seed 3 --faults split: replay it exactly with binx test --seed 3 --faults split`. `--net real` uses the real network instead. See [Network failures you can replay](network-faults.md).

A test also fails if it prints something different in the two builds. Running twice takes about twice as long. If you ship with a speed flag, run your tests with the same flag.

**`--no-compare` skips the default build**, for a test suite too slow to run twice. That's a deliberate risk: a test that only passes because a check is off goes unnoticed, so a boxed warning is printed before the tests start and again at the end. A good middle ground is `--no-compare` while you work and the full comparison before a release, for example in CI.


## `binx bench`

Times every `fn bench_...()` in `*_test.bx` and `*_bench.bx` files, one at a time, and says how each changed since the last run. See [Benchmarks](testing.md#benchmarks-binx-bench).

```sh
binx bench                      # every benchmark in this folder and below
binx bench money_test.bx        # these files and folders
binx bench --filter taxes       # only benchmarks or files whose name contains "taxes"
binx bench --unchecked          # time that build (compared with the last --unchecked run)
binx bench --no-save            # don't keep this run's results
```

The exit status is 1 if a benchmark failed (it panicked or ran over 2 minutes).

## `binx outdated`, `binx deps` and `binx why`

What the project's packages are, why each is there, and which have newer versions. See [Packages](packages.md#whats-in-my-project-and-whats-new).

```sh
binx outdated        # packages with newer versions (asks each repository)
binx deps            # every package, as a tree
binx why fmtx        # every chain of packages that brings fmtx in
```

## `binx profile`

Runs a program and shows where it spends its time and allocates memory: a summary in the terminal and a flame graph in your browser. See [Measuring speed](speed.md#where-does-the-time-go-binx-profile).

```sh
binx profile app.bx                  # run it, then the summary and the flame graph
binx profile app.bx sales.csv        # arguments go to the program, as with binx run
binx profile --no-open server.bx     # write the flame graph without opening it
binx profile --pprof cpu.pb app.bx   # also write the profile in pprof's format (go tool pprof, Pyroscope, Grafana)
```

For a server, send it traffic, then press Ctrl-C. The flame graph is kept in `~/.binx/profiles`.

When much of the time is in a loop that BinX's fastest code can't take, the summary names the loop and what keeps it out: [Loops that only calculate](speed.md#loops-that-only-calculate).

## Packages: `binx init`, `add`, `remove`, `update`, `allow`

These work on the `binx.json` and `binx.lock` of the project you're in (the nearest folder at or above the current one with a `binx.json`). See [Packages](packages.md) for the whole story.

| Command | What it does |
|---|---|
| `binx init [name]` | Creates `binx.json` in the current folder. The name defaults to the folder's. |
| `binx add github.com/acme/money` | Adds the newest version of a package (one that's [out for a week](packages.md#new-versions-wait), if the index knows it) and writes it into `binx.json` and `binx.lock`. If it (or a package it needs) uses the network, files, environment variables or other programs, it says so and asks first; without a terminal, it writes the permissions and prints them. |
| `binx add github.com/acme/money@1.2.0` | Adds version 1.2.0 or a newer 1.x. `@main` or `@<commit>` pins exactly. |
| `binx add ../money` | Adds a package from a folder on your computer. |
| `binx add ... --as cash` | Imports it as `cash` instead of its own name. Without it, a name that's taken becomes [another one](packages.md#packages-with-the-same-name). |
| `binx install` | Gets what `binx.json` lists, at `binx.lock`'s versions: after [changing it by hand](packages.md#changing-binxjson-by-hand-binx-install), or on a new computer. |
| `binx remove money` | Removes a dependency, its permissions, and, from the lock, what only it needed. |
| `binx update` | Moves every dependency to its newest version with the same major version. A version that wants more than `binx.json` allows is announced, not allowed: the build stops until `binx allow`. |
| `binx update money` | The same, for one dependency. |
| `binx allow money` | Lets a package use what it uses now (the network, files...), written in `binx.json`'s [`"permissions"`](packages.md#permissions-what-a-package-can-reach). |
| `binx allow` | The same, for every package of the project. |
| `binx vendor` | Copies the project's packages into `vendor/`, so it builds without the shared store or the network. |
| `binx packages` | Lists the packages downloaded on this computer (shared by all projects): name, version, commit, size, date. |
| `binx packages remove tax[@1.0.0]` | Removes every version of a package, or one version. Projects download it again when needed. |
| `binx packages clean` | Removes every downloaded package. |

If `binx add` fails (a repository it can't reach, a version that doesn't exist), `binx.json` is left as it was. `build`, `run` and `check` download any package that's missing from the cache, and otherwise never touch the network.

## Exit statuses

**From the compiler:**

| Status | Meaning |
|---|---|
| 0 | Success |
| 1 | A compile error in your program (printed with file, line and a hint), or a file that couldn't be read or written |
| 2 | Wrong command-line usage: an option or a command that doesn't exist, or a value it can't take (the message says which) |

**From a compiled program:**

| Status | Meaning |
|---|---|
| 0 | `main` returned normally |
| 1, 65, 66, 69, 75, 77 | A failure that reached `fn main() -> !`: [one code for each kind](language.md#fn-main----let-the-program-fail-cleanly) |
| 101 | A panic in `main`, or a deadlock |
| any other | What `os.exit(n)` was given, or 128 plus the number of the signal that stopped it |

## Environment variables for the compiler

| Variable | Meaning |
|---|---|
| `BINX_LLVM=0` | Compiles everything with BinX's own back end, skipping LLVM for compute functions. For comparing the two back ends, and for compiler work. |
| `BINX_IR_FILE=<path>` | For compiler work: `binx build` links this LLVM IR file instead of the one it generated (start from the `.ll` that `--emit-asm` writes, edit it by hand). A quick way to try an optimization before teaching it to the compiler. |
| `BINX_RUNTIME_COVERAGE=1` | For compiler work: programs are built with a runtime compiled with clang's coverage counters, so `ci/coverage.sh` can measure which lines of the C runtime the tests run (macOS; the runtime gets its own cache). A sandboxed program may still write the counters' folder. |
| `BINX_STD_COVERAGE=folder` | For compiler work (`ci/std-coverage.sh`): programs count which lines of the standard library they run, in files of that folder |
| `BINX_RUNTIME_PROFILE=<path>` | With `BINX_RUNTIME_COVERAGE`: where the counters go, apart from the Rust compiler's own (`%8m` merges every run into a few files). |
| `BINX_HOME=path` | Where downloaded packages (`packages/`), the compiled runtime and the optimized code of earlier builds (`cache/`, at most 256 MB of the second) and the last update check (`update-check`) are kept. The default is `~/.binx`. |
| `BINX_STILL_AFTER=seconds` | A download, a build step or a test that takes long says so: `binx: still waiting for https://example.com/shop (10 s)`, again at 30 and 60 seconds, then every minute. This changes when the first note comes (10 by default); `0` turns them off. |
| `BINX_OFFLINE=1` | Same as `--offline` on every command: nothing is downloaded (packages, kits, the update check). See [Building offline](packages.md#building-offline---offline). |
| `BINX_NO_UPDATE_CHECK=1` | No "binx X is out" note, and no check for one. It's also off when `CI` is set and when the output isn't a terminal. |
| `BINX_NO_AUTO_UPDATE=1` | Small new versions don't [install themselves](#small-versions-install-themselves): you only see the note. |
| `BINX_UPDATE_CHECK=1` | Checks and shows the note even when the output isn't a terminal (not in CI). |
| `BINX_RELEASES_URL=url` | Where `binx self-update` and the note look for releases, instead of GitHub: a mirror inside a company network, for example. It answers like GitHub's "latest release" API. A release from there is trusted as GitHub's would be, so point it only at a server you control. |
| `CC=path` | The C compiler that compiles BinX's runtime and links programs, instead of `cc` (on a Mac it also compiles the compute functions, unless `BINX_CLANG` says otherwise). For example Homebrew's LLVM, `CC=/opt/homebrew/opt/llvm/bin/clang`, whose sanitizers work where Xcode's don't. `binx report --info` shows which one is used. |
| `BINX_CLANG=path` | Compiles the compute functions' LLVM code with this compiler instead of the system's `cc`, for example a newer LLVM from Homebrew (`brew install llvm`, then `BINX_CLANG=/opt/homebrew/opt/llvm/bin/clang`). The runtime and linking still use `cc`. On macOS, LLVM 23 measured no faster than Apple's clang 17 on BinX's benchmarks, because BinX's own range analysis already supplies what the newer optimizer works out, so there it's for experiments. On Linux, BinX looks for `clang` (or a `cc` that is clang), version 15 or newer; set this for one with a version in its name, like `BINX_CLANG=clang-16`. Without any, BinX compiles everything with its own back end. |

## Environment variables for compiled programs

| Variable | Meaning |
|---|---|
| `BINX_SYSTEM_MALLOC=1` | Set when running a compiled program: every allocation goes to the system's `malloc` instead of BinX's small-block pools. Slower; for memory tools such as macOS's `leaks`. |
| `BINX_WORKERS=N` | Number of worker threads running processes (1 to 256). Anything else stops the program and says so. The default is `"processes": {"cores": N}` in `binx.json`, else the number of CPU cores. `BINX_WORKERS=1` runs everything on one thread, which is handy for checking that a program doesn't depend on parallel timing. |
| `BINX_SEED=N` | Runs the program the way `binx test --seed N` does: one thread, processes in an order chosen by the seed (the same every time), a virtual clock starting at 2027-01-01 00:00 UTC where sleeps take no real time, and the program's connections to itself on a simulated network. For replaying a race, not for production. See [Races](testing.md#races---seeds-and---seed). |
| `BINX_FAULTS=list` | With `BINX_SEED`: the faults the simulated network injects, `all`, `none` or a list like `split,reset:10` (delay, split, reset, refuse, stall, each with an optional percentage). See [Network failures](network-faults.md#the-faults). |
| `BINX_NET=sim` or `real` | With `BINX_SEED`: the simulated network (the default) or the real one. |
| `BINX_SANDBOX_CHECK=1` | A built program tries what its [sandbox](sandbox.md) should stop and reports each (`blocked` or `allowed`), then exits without running `main`. |

## Error output

Compile errors show the file, the line, the exact spot and usually a fix:

```
error: cannot change `x`: it was declared with `let`
 --> app.bx:3:3
  |
3 |   x = 2
  |   ^
  = help: declare it with `var x = ...` if it needs to change
```

When printing to a terminal, the output is coloured.
