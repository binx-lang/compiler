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
| **macOS, with `--target linux-...`** | **Nothing**, like a Linux build: musl is built in (see below). | Not available: build on the Linux computer for it. |

**The system and processor have to match.** A program runs on one system (Linux or macOS) and one kind of processor: ARM64 (Apple Silicon Macs, AWS Graviton, Raspberry Pi 4 and 5, other ARM servers) or Intel/AMD (x86-64, most cloud servers). `binx build` makes one for the computer it runs on. For another one, name it with `--target` (next section).

## Building on your Mac for a Linux server: `--target`

```sh
binx build --target linux-x86_64 server.bx -o server   # most cloud servers (Intel/AMD)
binx build --target linux-arm64 server.bx -o server    # AWS Graviton, Raspberry Pi, ARM servers
```

The file it writes is the Linux program, ready to copy to the server. It needs nothing installed there, like every default Linux build.

**The first time, BinX asks to download what that needs**, once:

```
Building for linux-x86_64 needs binx-linker-macos-arm64 and binx-sysroot-linux-x86_64 (18 MB), downloaded once from
  https://github.com/binx-lang/compiler/releases/download/kits-1
and kept in /Users/you/.binx/toolchains/kits-1.
Download now? [Y/n]
```

Your Mac can compile for any processor, but it has neither a linker that writes Linux programs nor Linux's C library. The download brings them, built by BinX from the projects' own sources ([kits/README.md](../kits/README.md)):

| Kit | What's in it | Download |
|---|---|---|
| `binx-linker-<your computer>` | LLVM's linker (`lld`), for every target | 17 MB (43 MB unpacked), once for all targets |
| `binx-sysroot-linux-x86_64`, `binx-sysroot-linux-arm64` | musl, a small C library, and compiler-rt's math helpers | under 1 MB each (4 MB unpacked) |

Each kit's checksum is written inside BinX itself, so a damaged or altered download is refused, and nothing is installed. After that, building for that target works offline, forever, until a new BinX version needs a newer kit (it then asks again).

**In CI and scripts**, nobody can answer the question, so BinX doesn't wait: the build stops and says what to do. Either download the kits in an earlier step, or allow downloads:

```sh
binx toolchain add linux-x86_64 linux-arm64   # downloads now
BINX_KITS=yes binx build --target linux-x86_64 server.bx
```

**On a computer with no internet**, download the kits elsewhere (they're `.tar.gz` files on BinX's releases page), copy them to a folder, and point BinX at it: `BINX_KITS_URL=/path/to/kits binx toolchain add linux-x86_64`. The checksums still apply.

**Good to know:**

- **A program built with `--target` uses musl**, the C library Alpine Linux uses, instead of glibc. It runs on every Linux the same way. The only difference you might notice is memory-heavy programs that use the C library's allocator a lot: BinX's own allocator does most of the work, so it's rarely measurable.
- **Building for Linux on Linux works too**, for the other processor (`--target linux-x86_64` on an ARM server). It needs clang installed (`apt install clang`), and uses `ld.lld` if the system has it.
- **macOS programs can only be built on a Mac**: Apple's tools and C library only come with macOS.
- **Windows** comes with Windows support itself ([roadmap](roadmap.md)).
- **`binx toolchain list`** shows the targets and which are ready; **`binx toolchain remove linux-x86_64`** (or `--all`) deletes downloaded kits.

## What the C library (libc) does

Almost every program on Linux talks to the operating system through the C library, `libc`. It's the go-between for the basics: opening files, reading the network, getting memory, reading the clock, starting threads. Linux's usual C library is called glibc; Alpine uses another one, musl.

A program either carries its own copy of it inside the file (BinX's default on Linux), or borrows the one the server has (`--system-libc`).

## `--system-libc`: a smaller file and the system's security updates

The default Linux build carries its own copy of the C library, which makes it run anywhere. `--system-libc` uses the server's copy instead:

```sh
binx build --system-libc server.bx -o server
```

**Use it when you want:**

- **A smaller file.** About 240 KB instead of 970 KB for a "hello" program, and 580 KB instead of 1.3 MB for the web server example.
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

Also `exec format error` from Docker. The processor doesn't match: the program was built for ARM64 and the server is Intel or AMD (x86-64), or the other way around. Run `uname -m` on both machines: `aarch64` (or `arm64`) means ARM, `x86_64` means Intel/AMD. **Fix:** build for the server's processor: `binx build --target linux-x86_64` for an Intel/AMD server, `--target linux-arm64` for an ARM one (see [`--target`](#building-on-your-mac-for-a-linux-server---target)).

### `permission denied`

The file lost its "executable" permission on the way (some upload tools and zip files drop it). **Fix:** `chmod +x ./app`.

### macOS: the program is blocked as coming from an unidentified developer

macOS blocks programs downloaded through a browser that aren't signed by a registered Apple developer ("cannot be opened", "developer cannot be verified", or "Apple could not verify", depending on the version). Copying with `scp` or `rsync` doesn't trigger it; downloading through a browser does. **Fix:** `xattr -d com.apple.quarantine ./app`, or build it on that Mac.

## Room for more connections

The system gives a program a number of open files, often 1,024, and each connection takes one. For a busy server, raise it: `LimitNOFILE=65536` under `[Service]` for systemd, `--ulimit nofile=65536:65536` for `docker run`. [More connections than the system allows](server-limits.md#more-connections-than-the-system-allows) says how BinX uses them.

## In a container

The default build needs nothing, so the smallest possible image works:

```dockerfile
FROM scratch
COPY server /server
EXPOSE 8090
CMD ["/server"]
```

The image is the size of your program, under 1 MB for the web server example. Build the program for Linux first (on a Linux machine, or in a Linux container), since a macOS build doesn't run on Linux.
