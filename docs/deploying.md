# Deploying a BinX program

`binx build` makes **one file**. Copy it to the server and run it: no BinX, no packages and no `.bx` files are needed there, and nothing is downloaded.

```sh
binx build server.bx -o server
scp server me@my-server:/opt/app/
ssh me@my-server /opt/app/server
```

## What the server needs

| Built on | Default build | With `--system-libc` |
|---|---|---|
| **Linux** | **Nothing.** The C library is built in, so it runs on any Linux: Ubuntu, Debian, Fedora, Amazon Linux, Alpine, old versions and empty `scratch` containers. | The system's C library (glibc), at least as new as the one it was built with. Ubuntu, Debian, Fedora and Amazon Linux have it; Alpine and `scratch` don't. |
| **macOS** | `libSystem`, which every Mac has. | No difference (see below). |

**The processor has to match.** BinX builds for the processor it runs on: ARM64 (Apple Silicon Macs, AWS Graviton, Raspberry Pi 4 and 5, other ARM servers) or, on Linux, Intel/AMD (x86-64, most cloud servers). A program built on one kind doesn't run on the other. To build for an x86-64 server from an Apple Silicon Mac, build in an x86-64 Linux container (Docker Desktop and OrbStack run them): `docker run --platform linux/amd64 -v "$PWD":/app -w /app <an image with BinX> binx build server.bx -o server`.

## What the C library (libc) does

Almost every program on Linux talks to the operating system through the C library, `libc`. It's the go-between for the basics: opening files, reading the network, getting memory, reading the clock, starting threads. Linux's usual C library is called glibc; Alpine uses another one, musl.

A program either carries its own copy of it inside the file (BinX's default on Linux), or borrows the one the server has (`--system-libc`).

## `--system-libc`: a smaller file and the system's security updates

The default Linux build carries its own copy of the C library, which makes it run anywhere. `--system-libc` uses the server's copy instead:

```sh
binx build --system-libc server.bx -o server
```

**Use it when you want:**

- **A smaller file.** About 80 KB instead of 730 KB for a "hello" program, and 170 KB instead of 820 KB for the web server example.
- **The C library's security patches from the system.** When Ubuntu or Debian fixes a flaw in the C library, `apt upgrade` fixes your program too, without rebuilding it. With the default build, you rebuild with a newer BinX instead. BinX doesn't use the parts of the C library where most such flaws are (it doesn't look up host names through it), so this matters less than for C programs, but it's a real benefit on servers you keep for years.

**Don't use it when** the program runs on Alpine, in a `scratch` or "distroless" container, or on a Linux older than the one you build on: it won't start there, with one of the errors below.

**The build tells you what the server needs.** `binx build --system-libc` reads the finished program and prints the oldest glibc it will run with, with examples:

```
note: built with --system-libc: this program needs glibc 2.34 or newer
         (for example RHEL 9, Ubuntu 22.04, Debian 12 or later).
         It will not run on Alpine or in scratch/distroless containers.
         Leave out --system-libc for a program that runs on any Linux.
```

Check that against your server before deploying. The errors below come from Linux itself, before any of your program runs, so BinX can't replace them with friendlier ones: this note is the warning you get instead.

**Choosing the glibc version.** The program needs the glibc of the Linux it was built on (or less). To run on an older server, build on that older Linux, for example in a Docker container of the server's distribution:

```sh
docker run --rm -v "$PWD":/app -w /app debian:11 ./binx build --system-libc server.bx -o server
```

A `--glibc=2.28`-style option, to pick the version from any build machine, is on the [roadmap](roadmap.md).

**On macOS it changes nothing.** Apple doesn't allow building the C library into a program: every Mac program uses the system's `libSystem`, and every Mac has it. `--system-libc` on a Mac prints a note saying so.

## Errors when starting a program

These messages come from the operating system, not from BinX, so they don't say what's wrong. Each one below is what you see, why, and the fix.

### `exec /app: no such file or directory`

From Docker, when the file plainly exists. The program was built with `--system-libc`, and the container has no glibc: Alpine, `scratch` or "distroless". The "file" it can't find is the C library's loader, not your program. **Fix:** build without `--system-libc`; the default build runs in any container.

### `sh: ./app: not found`

The same problem, on Alpine or BusyBox: the program was built with `--system-libc` and the system has no glibc (Alpine uses musl). **Fix:** build without `--system-libc`.

### `version GLIBC_2.34 not found (required by ./app)`

In full: `/lib/aarch64-linux-gnu/libc.so.6: version GLIBC_2.34 not found (required by ./app)`, with whatever version your build needs. The program was built with `--system-libc` on a newer Linux than the server's, and the server's C library is too old (for example, built on Debian 12, run on Debian 11). **Fix:** build without `--system-libc`, or build on the same (or an older) Linux version as the server.

### `error while loading shared libraries: libc.so.6: cannot open shared object file`

The program was built with `--system-libc` and the system has no glibc at all. **Fix:** build without `--system-libc`.

### `cannot execute binary file: Exec format error`

Also `exec format error` from Docker. The processor doesn't match: the program was built for ARM64 and the server is Intel or AMD (x86-64), or the other way around. Run `uname -m` on both machines: `aarch64` (or `arm64`) means ARM, `x86_64` means Intel/AMD. **Fix:** build on the same kind of processor as the server; from an Apple Silicon Mac, build in an x86-64 Linux container (`docker run --platform linux/amd64 ...`) for an Intel/AMD server.

### `permission denied`

The file lost its "executable" permission on the way (some upload tools and zip files drop it). **Fix:** `chmod +x ./app`.

### macOS: the program is blocked as coming from an unidentified developer

macOS blocks programs downloaded through a browser that aren't signed by a registered Apple developer ("cannot be opened", "developer cannot be verified", or "Apple could not verify", depending on the version). Copying with `scp` or `rsync` doesn't trigger it; downloading through a browser does. **Fix:** `xattr -d com.apple.quarantine ./app`, or build it on that Mac.

## In a container

The default build needs nothing, so the smallest possible image works:

```dockerfile
FROM scratch
COPY server /server
EXPOSE 8090
CMD ["/server"]
```

The image is the size of your program, under 1 MB for the web server example. Build the program for Linux first (on a Linux machine, or in a Linux container), since a macOS build doesn't run on Linux.
