# Security policy

BinX is built around safety guarantees: no memory corruption, no null, no data races, and a crash that stops only its own process. If you find a way to break one of them, we want to know.

## Reporting a vulnerability

Email **security@binx-lang.org**. Please don't open a public issue for a vulnerability.

Include, if you can:

- What you found, and what an attacker could do with it.
- The smallest BinX program that shows it, and the command you ran (`binx build`, `binx run`, flags).
- The BinX version (`binx --version`) and your system (macOS version and Mac model).

You'll get a reply confirming we received it. We'll keep you informed while it's fixed, and credit you when the fix is published, unless you'd rather stay anonymous.

## What counts

A security problem is any way to break BinX's guarantees **without** `--unchecked` or `unsafe`:

- Reading or writing memory out of bounds, or using memory after it's freed.
- A type confusion: a value used as a different type than the compiler checked.
- One process reading or changing another process's data.
- A request to a server built with the standard library (`http`, `json`, `net`) that crashes or hangs the whole server, or leaks memory, instead of being refused.
- A package (once the package manager exists) reaching the system other than through the standard library.
- A miscompilation: the compiler producing code that does something different from the program.

Not security problems: integer overflow wrapping or a bad index under `--unchecked` (that's what the flag does), and code inside `unsafe` blocks (planned).

## Supported versions

BinX is in development and has no numbered release yet. Fixes go into the current development version.
