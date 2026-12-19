# BinX kits

What `binx build --target` needs to build a program for another system:
a Linux server's program from a Mac, for example. Your computer can compile
for any processor, but it has neither a linker that writes another system's
programs nor that system's C library. A kit brings them.

BinX downloads a kit the first time you build for its target, after asking,
and keeps it in `~/.binx/toolchains`. See the deploying guide
(docs/deploying.md, "Building on your Mac for a Linux server").

| Kit | What's in it | From |
|---|---|---|
| `binx-linker-<computer>` | `ld.lld`, LLVM's linker, for the computer it runs on (`macos-arm64`, `linux-arm64`, `linux-x86_64`) | [LLVM](https://github.com/llvm/llvm-project) |
| `binx-sysroot-<target>` | musl (headers, `libc.a` and its start files) and compiler-rt's builtins (`libclang_rt.builtins.a`) for `linux-arm64` or `linux-x86_64` | [musl](https://musl.libc.org), [LLVM](https://github.com/llvm/llvm-project) |

## How they're made

`kits/build.sh`, in BinX's repository, builds them from the projects' own
source code:

1. It downloads the sources of a fixed version of each (LLVM 23.1.8, musl
   1.2.6).
2. It checks each against its author's signature (LLVM's release managers'
   keys, musl's key) and against the checksum written in the script.
3. It builds them: the linker on the computer it's for, the C libraries on
   Linux with clang.
4. It packs each kit with the projects' licenses (in `licenses/`).

Anyone can run it and compare the result with what BinX publishes:

```sh
kits/build.sh fetch   work                # download and verify the sources
kits/build.sh linker  work macos-arm64    # on a Mac (needs cmake and ninja)
kits/build.sh sysroot work linux-x86_64   # on Linux (needs clang, llvm-ar, cmake, ninja)
```

The checksum of every kit BinX publishes is written inside the compiler
(`src/kits.rs`): a download that doesn't match is refused. To use kits you
built yourself, put them in a folder with a `SHA256SUMS` file and set
`BINX_KITS_URL=<folder>` and `BINX_KITS_SUMS=<folder>/SHA256SUMS`.

## Licenses

- LLVM (lld and compiler-rt): Apache License 2.0 with LLVM Exceptions.
- musl: MIT.

Both allow this redistribution and are compatible with BinX's Apache-2.0.
Each kit carries the full license texts in `licenses/`.
