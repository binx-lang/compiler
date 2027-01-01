# Safety and security

BinX is designed so that whole classes of bugs can't happen, or can't go unnoticed. Some guarantees come from the compiler, before the program runs. Others come from checks while it runs, which stop the faulty process instead of letting it continue with wrong data.

For a practical guide, from a form to a locked-down server, read [Security made easy](security-guide.md). For an overview aimed at critical systems (memory model, real-time, supply chain, compatibility, and what BinX doesn't offer yet), see [BinX for systems that can't fail](critical-systems.md).

## What the compiler guarantees

| Guarantee | How |
|---|---|
| **No null errors** | Only optional types (`T?`) can be `none`, and the compiler won't let you use one before you've checked it with `match` or `??`. "Call to a member function on null" can't happen. |
| **No type juggling** | Types never convert silently. `"1" == 1`, `"5" + 3` and `if 0` are compile errors. |
| **No forgotten cases** | A `match` must handle every possible value, and a function must return its value on every path. |
| **No accidental changes** | Variables are immutable unless declared with `var`. Values are copied, not shared, so changing a copy never changes data someone else holds. |
| **No ignored failures** | Operations that can fail return a result (`T!`, like `fs.read` and `net.listen`) or an optional (`"x".to_int()`, `json.decode`). You have to deal with the failure: handle it, pass it on with `?`, or give a default with `??`. A failure that a spawned process returns and nothing handled crashes that process, so it's never lost. |
| **No raw system access** | BinX code can't use pointers or make system calls: it reaches the operating system only through the standard library's safe functions. The one door is [C code](c-libraries.md), yours or a package's: a package's needs your permission in `binx.json`, and `"c": "forbidden"` closes it. |

## What is checked while the program runs

| Check | Stops with | Off under `--unchecked`? |
|---|---|---|
| Integer overflow (`+`, `-`, `*`, negation, and the smallest `Int` divided by -1) | `integer overflow` | **Yes**, in your code and packages (it wraps around) |
| A shift by a count outside 0 to 63 | `shift out of range` | **Yes**, in your code and packages (the count is taken modulo 64) |
| List index out of bounds | `list index out of bounds` | **Yes**, in your code and packages |
| Reading bytes outside a `Bytes` (`b.byte(i)`, `b.int32_be(i)`, ...) | `byte index out of bounds` | **Yes**, in your code and packages |
| Division or remainder by zero | `division by zero` | No |
| A `Decimal` result over 38 digits | `Decimal overflow` | No |
| Bytes slice out of range | `bytes slice out of range` | No |
| A channel with a size below 1 (`channel(0)`) | `a channel's size must be at least 1` | No |
| String slice out of range, or cutting a character in half | `string slice out of range` / `string slice would cut a character in half` | No |
| Runaway recursion | `stack overflow (...)` | No |
| Sending on a closed channel | `send on a closed channel` | No |
| Every process stuck forever | `deadlock: ...` | No |

A panic prints what went wrong (with the values involved, for a bad list index), the line of code with the failing part underlined, and, for the built-in checks, how to fix it:

```
panic: list index out of bounds: the index is 2, but the list has 2 items (indexes 0 to 1) (at app.bx:9)
 --> app.bx:9:16
  |
9 |   print(cities[i])
  |                ^
  = help: a list's indexes go from 0 to `len() - 1`: check `i < xs.len()` first, or loop with `for x in xs`
```

The code shown is stored in the program when it's built, so this costs nothing while it runs, and it looks the same in a native build, with `--unchecked` and in the playground. A panic stops **only the process it happened in**. The runtime frees that process's memory and closes its sockets, and the rest of the program carries on (see [concurrency](concurrency.md)). A panic in `main` ends the program with exit status 101.

The compiler leaves out checks it can prove are unnecessary, so safety costs less than you might expect. In `for i in 0..xs.len()`, for example, `xs[i]` needs no bounds check. A division by a value known to be positive needs no zero check. In a loop such as `for j in 0..n` that reads `xs[base + j]`, the compiler checks once, before the loop, that every pass stays inside the list, then runs the loop without per-item checks. If that check fails, the ordinary checked loop runs instead, so a bad index still stops the program at the same pass and line as before.

## Memory safety

- **Automatic memory, no garbage collector.** Values are reference-counted and freed the moment they're no longer used. You never allocate or free memory yourself, so use-after-free and double-free can't happen.
- **No leaks from cycles.** Values are copied, never shared by reference, so they can't form reference cycles, and channels that hold each other in their messages are [found and freed](memory.md#channels-that-hold-each-other). (A shared table put into itself [is the one exception](memory.md#the-guarantees).) Every example in the repository passes macOS's `leaks` checker, including programs where processes crash.
- **No data races.** Processes share no memory. They communicate through channels and [shared tables](concurrency.md#a-table-that-every-process-reads), which copy what goes in and what comes out.
- **Bounds-checked lists and strings.** Reading past the end stops the process. It doesn't read neighbouring memory. The exception is lists, and reading bytes, under `--unchecked`.
- **Sockets and files can't be reached through an old copy.** A connection or file a program holds is a handle, not the system's bare number. The system reuses a closed number for the next connection it opens; a handle carries a generation as well, so an old copy (kept by another process, or used after a crash closed it) fails with "the connection is closed" instead of reading or writing someone else's connection. Closing twice is safe: the second close does nothing (a file's says it's already closed). A number made up by the program is refused the same way.

## Network-facing code

TLS (`tls`, and HTTPS with `http.serve_tls`) uses [mbedTLS](https://www.trustedfirmware.org/projects/mbed-tls/) 3.6 LTS, a widely audited library ([`runtime/mbedtls`](https://github.com/binx-lang/compiler/tree/main/runtime/mbedtls), with its version, its checksum and the few lines BinX adds). BinX has four parts of its own: P-256 signatures ([`runtime/p256`](https://github.com/binx-lang/compiler/tree/main/runtime/p256), which follows BoringSSL, takes arithmetic from fiat-crypto and secp256k1, and is compared with fiat-crypto's proven code in the tests), the calculation inside RSA signatures ([`runtime/rsa`](https://github.com/binx-lang/compiler/tree/main/runtime/rsa), compared in the tests with mbedTLS and OpenSSL; every signature is checked before it is given), SHA-256's inner step on Intel and AMD processors, and the check of old bcrypt password hashes. Everything else comes from mbedTLS, [BoringSSL](https://boringssl.googlesource.com/boringssl) (AES-GCM and ChaCha20-Poly1305), [s2n-bignum](https://github.com/awslabs/s2n-bignum) (X25519), [Monocypher](https://monocypher.org), [mlkem-native](https://github.com/pq-code-package/mlkem-native) and [mldsa-native](https://github.com/pq-code-package/mldsa-native). Connections use the key exchange X25519MLKEM768 when the other side has it, so traffic somebody records today [can't be read with a quantum computer later](stdlib.md#quantum-computers). A TLS client always checks the server's certificate (name, dates, trusted authority) and can't be told not to; only TLS 1.2 and 1.3 with forward-secret key exchange are allowed. See [`tls`](stdlib.md#tls-encrypted-connections).

The `http` server protects your handler from malformed or oversized input:

- Malformed request lines, headers and `Content-Length` get `400 Bad Request`, and so does a request that says twice, or not at all, which site it is for.
- A request whose end is ambiguous (two different lengths, a length and chunks, a line feed inside a header) gets `400` and its connection closes. Behind a proxy that reads it another way, such a request could otherwise hide a second one inside it (request smuggling).
- A request head over 64 KB gets `431`, and a body over 16 MB gets `413`.
- Each connection runs in its own process, so a crash while handling one request never affects the others.
- A URL that came from a visitor can be kept out of your own network: [`http.request().public_only()`](http-client.md#an-address-from-a-stranger).
- `json.decode` refuses anything that doesn't fit the expected type: wrong types, missing fields, numbers too big or with fractions, trailing text, and nesting over 200 levels. Your code then gets `none`, not half-filled data.

## Packages, and what a program may reach

Attacks through packages work because installed code can do anything the program can. In BinX it can't:

| Protection | What it stops |
|---|---|
| **Installing runs nothing** | There are no install scripts: `binx add` only downloads source code |
| **[Permissions](packages.md#permissions-what-a-package-can-reach), always on** | A package uses the network, files, environment variables or other programs only if `binx.json` says so. An update that suddenly wants more stops the build |
| **[`binx.lock`](packages.md)** | The exact commit and contents of every package: changed files are refused |
| **[Strict network mode](sandbox.md#strict-network-mode)**, if you turn it on | The program connects only to the servers you list, so stolen data has nowhere to go |
| **[The sandbox](sandbox.md)**, if you turn it on | The operating system itself refuses other files, the network and other programs, even to exploited code |

Permissions are checked by package, when the program is built and again [when it runs](packages.md#they-hold-while-the-program-runs-too). Strict network mode is checked when it runs, for the whole program. The two work well together: a package allowed to use the network still reaches only the listed servers.

They limit what bad code can do; they don't recognize it. A package you allow to use files and the network can still misuse the files and servers you gave it.

## `--unchecked`: speed in exchange for safety

```sh
binx build --unchecked app.bx -o app
binx run --unchecked app.bx
```

`--unchecked` removes two kinds of checks, the ones that cost the most in tight loops, from your code **and from the packages you use**. Only the standard library keeps them. (A [profile](cli.md#profiles-another-languages-trade-offs) such as `--profile c` leaves packages checked.)

1. **Integer overflow**, and shifts. Nothing stops it: the result wraps around, so `9223372036854775807 + 1` becomes `-9223372036854775808`, a wrong number but a predictable one. The experimental `--like-c` goes one step further, as C does: the compiler may assume overflow never happens, so code after an overflow may behave in ways that look impossible.
2. **List bounds**, and reading bytes. `xs[i]` with a bad `i` reads or writes whatever memory is there. That is **memory corruption**, exactly as in C. It can crash the program, give wrong results or, in the worst case, be exploited.

Everything else stays: division by zero, string slicing, stack overflow, the type system, and the null and match checks.

**The standard library is never unchecked.** `http`, `json`, `net` and `time` keep every check even when your program is built with `--unchecked`. A web server built this way still parses requests from the internet with full protection. Only your handler code runs without the overflow and bounds checks.

**Test with the same flag.** `binx test --unchecked` runs every test both ways, in the default build and with `--unchecked`, and fails any test where the two disagree, for example one that only passes because an overflow wrapped around (see [`binx test`](cli.md#binx-test)).

**When to use it:**

- ✅ Number-heavy code you've tested thoroughly *with* checks: simulations, image processing, algorithms with fixed sizes.
- ✅ Benchmarks, to measure what the checks cost.
- ❌ Code that handles untrusted input with indexes or arithmetic computed from that input.
- ❌ While developing: build normally, so bugs show up as clear panics with line numbers.

**Checked builds skip the checks that can't fail.** The compiler leaves out an overflow check when it can prove the result fits, so safe code often costs nothing:

- **From loop conditions:** in `while d * d <= n { ... d++ }`, `d` stays small enough that `d++` can't overflow; in `while i < limit { ... i++ }`, the same holds for `i`.
- **From what every caller passes:** a function only ever called with numbers below 3,000,000 knows its parameter is below 3,000,000.
- **From `if` conditions:** in the `else` of `if n < 2`, `n` is at least 2, so `n - 1` and `n - 2` can't overflow.

A check stays whenever any value could make it fail, for example when one caller passes a number near the top of `Int`.

**What `--unchecked` buys** (M1 Mac, best of 7). Go never checks for overflow: its numbers wrap around silently.

| | Checked | `--unchecked` | `--unchecked --no-preempt` | C | Rust | Go |
|---|---|---|---|---|---|---|
| fib (function calls) | 0.36 s | 0.31 s | 0.31 s | 0.32 s | 0.32 s | 0.35 s |
| primes | 0.24 s | 0.24 s | 0.23 s | 0.27 s | 0.28 s | 0.23 s |
| sieve | 0.74 s | **0.70 s** | 0.74 s | 0.75 s | 0.77 s | 0.77 s |
| matmul (300×300) | 0.08 s | 0.04 s | 0.04 s | 0.04 s | 0.04 s | 0.09 s |

`--no-preempt` (see [cli.md](cli.md)) doesn't change safety at all: it only turns off time slicing between processes.

A good pattern is to develop and test with checks, then build with `--unchecked` only if profiling shows the checks matter.

## `@unchecked`: one check, one function

Instead of `--unchecked` on the whole program, a [setting](language.md#settings-on-a-function-inline-unchecked-) turns off one kind of check in one function: `@unchecked(overflow)` (a wrong number instead of a stop) or `@unchecked(bounds)` (memory corruption on a bad index, as in C). Everything else in the program keeps every check. The guard rails:

- **It's always visible.** `binx build`, `run`, `test` and `check` print every setting and where it's written, and there's no way to hide that list.
- **Tests run with and without it.** `binx test` runs code that has an `@unchecked` twice, once with every check on, and fails a test whose result differs.
- **`--strict` turns every check back on**, for a security audit or a suspicious bug.
- **A package can't turn off your checks.** An `@unchecked` inside an installed package is ignored, and the build says so, unless your project's `binx.json` names that package: `"build": {"allow_unchecked": ["cobol"]}`. Read the package's code before allowing it.
- **There's no file-wide or program-wide setting in the code.** Only functions, so the risky part stays small and easy to review.

`+%`, `-%` and `*%` aren't unsafe: wrapping around is their defined result, written where it's wanted (hashes, checksums).

## Reporting a security problem

If you find a way to break these guarantees without `--unchecked`, such as reading memory out of bounds, crashing the whole server from a request, or a type confusion, please report it privately with GitHub's [Report a vulnerability](https://github.com/binx-lang/compiler/security/advisories/new) form. [SECURITY.md](../SECURITY.md) explains what to include and what counts as a security problem. Please don't open a public issue for it.
