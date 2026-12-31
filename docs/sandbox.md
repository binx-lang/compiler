# The sandbox: what a program may do

BinX code can't corrupt memory. But every program also carries C code: BinX's runtime and [Mbed TLS](https://www.trustedfirmware.org/projects/mbed-tls/), which handles TLS and cryptography. A memory bug in that C code could be exploited, for example by a malicious server sending a crafted certificate.

The sandbox limits the damage. With `"sandbox"` in `binx.json`, the program asks the operating system, before its first line runs, to stop it from doing more than it declared. From then on the system refuses anything else, whatever the code asks for: BinX code, a package and [the C code it brings](c-libraries.md), or C code that was taken over.

```json
{
  "name": "invoices",
  "edition": "2027",
  "sandbox": {
    "network": true,
    "read": ["config", "templates"],
    "write": ["data", "/var/log/invoices"]
  }
}
```

This program may use the network, read two folders, and read and write two others. It can't read anything else (not `~/.ssh`, not `/etc/passwd`), can't write anywhere else, and can never start another program or touch one that's running.

**New projects have it from the start.** [`binx new`](cli.md#binx-new) writes a `"sandbox"` that allows only what the template needs: the network for `web`, nothing for `none` and `cli`. Add to it as the program grows; the build tells you when something is missing, and what to write. New projects say `"unsupported": "warn"`, so a first program also runs on a system that can't enforce the sandbox: in production, change it to `"refuse"`. (`binx init` adds no sandbox.)

For a project you already have, `binx check --permissions` lists what your code and each package use: write that down as the sandbox.

## The settings

| Key | What it allows | Default |
|---|---|---|
| `"network"` | Connecting and listening on the network | `false` |
| `"read"` | Reading files in these folders (or these files) | none |
| `"write"` | Reading **and** writing in these folders | none |
| `"temp"` | [A folder of its own for temporary files](#a-folder-for-temporary-files) | `false` |
| `"unsupported"` | What happens on a system that can't enforce the sandbox: `"refuse"` doesn't run the program, `"warn"` runs it unprotected with a warning | `"refuse"` |

- **Other programs' memory, arguments and environment** can't be seen, nor can they be slowed down: passwords are often in there. Memory and semaphores that programs share by a name are closed as well.
- **Permissions, owners and dates of files** can't be changed: on Linux anywhere, not even in the `"write"` folders (it has no way to allow it only there), on macOS anywhere outside them.
- **`"sandbox": true`** is the strictest: no network, no files.
- **`"sandbox": false`**, or leaving it out, means no sandbox.
- **Relative folders** are taken from where the program runs (its working directory), so `"data"` is `./data`. A folder that doesn't exist yet can't be allowed: create it before the program starts.
- **Up to 48 folders.** For more, list their parent folder instead.
- **Never allowed:** starting other programs or a copy of this one (`fork`, `exec`), and attaching to other processes (`ptrace`). It also can't signal other programs, read their memory, or connect to their local (Unix) sockets, such as Docker's, which would let it start anything. A program started from a sandboxed one wouldn't be sandboxed, so the build refuses [`import command`](stdlib.md#command-run-other-programs) in a sandboxed program, and anything else that tried would be an exploited bug.

## A folder for temporary files

`/tmp` holds the files of every program on the machine, so opening it would open those too. With `"temp": true`, the program gets a folder of its own instead:

```json
"sandbox": {"network": true, "temp": true}
```

```
let dir = fs.temp_dir()
fs.write("{dir}/upload.csv", req.body)
```

- **Private:** other users of the computer can't open it. Your own other programs could, unless they're sandboxed too. The rest of `/tmp` stays closed.
- **Empty at the start, gone at the end,** with everything in it, even if the program crashes or is killed. A small helper process (about 1.5 MB) waits for that; `ps` shows it as `binx: removes a program's temporary folder when it ends`.
- **It's made in `TMPDIR`,** or `/tmp`. For files too large for the system's `/tmp`, point `TMPDIR` at another disk.

`fs.temp_dir()` works without a sandbox too, and is handy in tests.

## What the program can still reach

The runtime needs a few system files to do its job, and these stay readable:

- **TLS:** the system's root certificates (`/etc/ssl`, `/etc/pki` and similar).
- **Time zones:** `/usr/share/zoneinfo`, `/etc/localtime`.
- **Names on the network:** `/etc/hosts`, `/etc/resolv.conf`.
- **The system's libraries** (`/usr/lib`), and random numbers (`/dev/urandom`).
- **On a Mac,** also `/System`, `/usr/share` and `/Library/Preferences` (the settings all users share).

They're only readable, never writable.

The sandbox protects what's *in* a file. A program can still find out whether another file exists, and its size.

It also reaches, when they apply:

- **A `.env` file** in the folder where the program runs, for [`env`](stdlib.md#env-environment-variables-and-env-files).
- **`binx top`'s socket**, which the program opens before the sandbox starts ([`binx top`](cli.md#binx-top)). The folder it's in, `/tmp/binx-<user>`, is closed to the program: other programs' sockets are there too.
- **The coverage and profile files** of `binx test --coverage` and `binx profile`: the folder named in `BINX_COVERAGE` or `BINX_PROFILE` when the program starts, whole.

## Strict network mode

Most stolen data leaves over the network, to a server the program had no reason to talk to. With `"strict_network"`, the program connects only to the servers you list:

```json
"strict_network": [
  "https://api.stripe.com",
  "https://api.example.com/v1/*",
  "*.amazonaws.com:443",
  "db.example.com:5432"
]
```

Everything else fails with `Forbidden`, before the server's name is even looked up:

```
https://evil.example/upload isn't allowed: binx.json's "strict_network" doesn't list it
```

It works with or without `"sandbox"`, and covers your code and every package: `http`, `tls`, `net`, database drivers, redirects to another server.

| Entry | Allows |
|---|---|
| `https://api.stripe.com` | Every page of that server, on port 443 |
| `https://api.example.com/v1/*` | Only addresses that start with `/v1/` |
| `*.example.com` | Every subdomain (`a.example.com`, `a.b.example.com`), on any port, but not `example.com` itself: list it too |
| `api-*.example.com` | `api-1.example.com`, `api-montreal.example.com`: a `*` inside a name stays in that part of it |
| `db.example.com:5432` | That server on that port, whatever the protocol |
| `https://example.com:*` | Any port |
| `unix:/run/shop.sock` | That [Unix socket](stdlib.md#unix-sockets-programs-of-one-computer), by its whole path. A `*` stays within one folder: `unix:/run/shop/*.sock` |
| `*` | Any server, but no Unix socket |

- **An empty list, or `true`, means no server at all.** Without the key, the mode is off.
- **Your tests too:** a test that starts a server and calls it needs `"localhost"` in the list. Requests answered by [`http.fake`](http-client.md#tests-faking-requests) never leave, so they need nothing.
- **In a web server,** `http.answer` turns this failure into a 403, as for any `Forbidden`, with the message in the body. Handle it with `catch` if visitors shouldn't see which address was refused.
- **An address is compared as it's written.** `127.0.0.1` isn't `localhost`, and a server's IP address isn't its name.
- **Paths:** what follows `?` isn't compared. An address with `..` in its path never matches an entry with a path. Paths are checked by `http`; code that opens the connection itself (`net`, `tls`) is checked by server and port only.
- **A proxy** (`HTTP_PROXY`) is a server as well: list it, along with those reached through it.
- **Programs started with [`command`](stdlib.md#command-run-other-programs) aren't limited** (`curl` could reach anything): with `"sandbox"`, no program can be started.

`binx build` prints the list with the other settings.

## The build checks it first

Code that needs what the sandbox denies would only fail when it runs, so the build refuses it, at the `import`:

```
error: this program uses the network (`import net`), which binx.json's sandbox doesn't allow
 --> main.bx:1:8
  |
1 | import net
  |        ^^^
  = help: if it should, allow it in binx.json: "sandbox": {"network": true}
```

The same goes for packages: a package that imports `net` in a project whose sandbox has no network is a build error, naming the package. That's on top of [package permissions](packages.md#permissions-what-a-package-can-reach). Permissions limit what each package's code may *ask for*. The sandbox limits what the whole program *can do*, enforced by the system.

`binx build` lists the sandbox with the other settings (`run`, `test` and `check` don't: it only makes the program safer):

```
settings:
  sandboxed by the system: the network, reading config, templates, writing data, /var/log/invoices, never starting other programs (binx.json "sandbox")
```

## When something is refused

A file outside the listed folders fails like any other file error, and the message says why:

```
could not write "elsewhere.txt": not allowed (by binx.json's "sandbox": list its folder in "read" or "write")
```

## Proving it holds: `BINX_SANDBOX_CHECK`

An auditor, or a CI job, can ask a built program to show what its sandbox stops:

```
$ BINX_SANDBOX_CHECK=1 ./invoices
sandbox: on
  network:                allowed
  reading /etc/passwd:    blocked
  writing a file in /tmp: blocked
  changing permissions:   blocked
  starting a process:     blocked
  other programs:         blocked
```

The program really tries each one, inside its sandbox, reports what the system answered, and exits without running `main`. For the last line it starts a small program of its own first, which ends with it. Without a sandbox, every line says `allowed`.

**BinX attacks its own sandbox on every change.** About 50 attacks, written in C as code that was taken over would try them, run on macOS and Linux before any change to BinX is accepted: reading a file through a link, emptying one by opening it, reaching the network through `io_uring`, connecting to another program's local socket, writing in its memory, stopping it, starting a program, typing into the terminal, undoing the sandbox. Each runs twice: without the sandbox, where it must work, and inside it, where it must fail. They are in [`tests/sandbox/attacks.c`](https://github.com/binx-lang/compiler/blob/main/tests/sandbox/attacks.c); adding one takes a function and a line.

## How it works, and where

| System | Files | Network, other programs |
|---|---|---|
| **Linux** (5.13 or newer) | [Landlock](https://docs.kernel.org/userspace-api/landlock.html) | [seccomp](https://docs.kernel.org/userspace-api/seccomp_filter.html) filters |
| **macOS** | The system sandbox (the one App Store apps run in) | The same |
| Others | Not supported: the program refuses to start, or warns, as `"unsupported"` says | |

It applies before any thread starts, so it covers all of them, and a program can't turn it off once it's on. It costs nothing while the program runs: the checks happen in the system, only on system calls such as opening a file.

**Where Linux can't enforce it** (a kernel before 5.13, Landlock turned off, or an emulator such as QEMU), the program stops at once:

```
panic: the sandbox binx.json asks for can't be enforced on this system: it has no Landlock (Linux 5.13 or newer, with Landlock turned on). Run it on a system that supports it, or set "sandbox": {"unsupported": "warn"} to start without it
```

A sandbox that silently does nothing would be worse than none, so this is the default.

## What it doesn't do

- **It doesn't limit which servers the program connects to.** To the system, the network is on or off. [Strict network mode](#strict-network-mode) limits the servers, in BinX's own library. Against exploited C code, add a firewall (or a Kubernetes network policy) as well.
- **It isn't a separate process.** A bug in C code can still crash the program, or read memory inside it (its own secrets, such as a database password it was given). The sandbox makes sure it can't reach anything *outside* the program. For an outside view of the program's own data, keep secrets only in the services that need them.
- **It doesn't apply to `binx interp`, the playground or `binx repl`**, which run code inside the `binx` tool itself. `binx run`, `binx test` and built programs use it.

## Compared with other languages

| | Sandbox the program asks for itself | Declared where |
|---|---|---|
| **BinX** | Yes, Linux and macOS | `binx.json` |
| **Deno** | Yes, in its runtime (`--allow-net`, `--allow-read`) | Command-line flags |
| **OpenBSD's `pledge`/`unveil`** | Yes, OpenBSD only | In the C code |
| **Go, Rust, Node** | No: up to the container or systemd | Outside the program |

See also: [Built for critical systems](critical-systems.md), [Security](security.md).
