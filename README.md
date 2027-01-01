# BinX

**BinX is a language that's a pleasure to write, with the power to run millions of processes in very little memory.**

```
import http

type Hello {
  message: String
  version: Int
}

fn route(req: http.Request) -> http.Response {
  match req.path {
    "/" -> http.json(Hello(message: "Hello from Montreal!", version: 1))
    _ -> http.text("not found").status(404)
  }
}

fn main() -> ! {
  http.serve(8080, route)?    // one lightweight process per connection
}
```

`binx build server.bx` turns that into a single native program of a few hundred KB. It serves about 140,000 JSON requests per second on a laptop, using 2 to 7 MB of memory.

- **Simple**: reads almost like English. Blocks use curly braces, types are inferred, and there's no `$` and no semicolons.
- **Safe**: no null (only `T?` can be `none`, and the compiler makes you handle it), no SQL built from a visitor's text, no implicit conversions, values that never change behind your back, and overflow, division by zero and bad indexes caught. Your code can't touch raw memory, unless you turn the index checks off yourself.
- **Fast and lean**: native machine code, with no garbage collector and no virtual machine. Code that only computes goes through LLVM, one of the best optimizers there is.
- **Massively concurrent**: millions of lightweight processes. A crash stops only its own process, so one bad request can't take a server down.

## How it compares

Measured natively on one M1 Mac, with the same programs in every language. Best of 3–5 runs (December 16, 2026); method and caveats are in [`bench/`](bench/README.md), one folder for each.

| | BinX | C | Rust | Go | Erlang | Elixir |
|---|---|---|---|---|---|---|
| JSON server, requests/s (2,000 connections) | 149,000 | **159,700** | 133,100 | 107,500 | 88,600 | 86,100 |
| Memory of that server | 2–7 MB | **1 MB** | 3–34 MB | 19–196 MB | 88–173 MB | 104–170 MB |
| 1 million processes alive at once (December 26) | **0.85 s, 353 MB** | | 1.04 s, 501 MB | 2.27 s, 2.5 GB | 2.39 s, 2.8 GB | 2.99 s, 2.4 GB |
| 2 million processes, in groups of 100 (December 26) | **0.20 s, 94 MB** | | 0.55 s, 226 MB | 0.45 s, 415 MB | 0.87 s, 491 MB | 0.80 s, 401 MB |
| Hash map, 1M keys + 10M lookups | **0.20 s** | 0.49 s | 0.33 s | 0.41 s | | |
| Exact decimals, 5M invoice lines | **0.08 s** | | 0.21 s | 1.46 s | | |
| Matrix multiply 600×600, `--unchecked` | 0.73 s | 0.70 s | 0.72 s | | | |
| Planet simulation (Float) | **0.64 s** | 0.96 s | 0.75 s | 0.97 s | | |

Hand-written C (one event loop per core, no safety checks) serves more requests than BinX: 194k against 151k with 100 connections, and 160k against 149k with 2,000. Between runs on the same machine these numbers move by about 10%. On floating-point code BinX now leads too, by unrolling short loops the way Rust does for fixed-size arrays. The [roadmap](docs/roadmap.md) tracks what's left.

## Getting started

On macOS with Apple Silicon, and Linux on ARM64 or Intel/AMD x86-64:

```sh
curl -fsSL https://binx-lang.org/install.sh | sh
```

Then, in a new terminal:

```sh
binx new cli hello           # a folder with a first program and its tests
cd hello
binx run main.bx Montreal    # compile and run
binx test                    # run the *_test.bx files
binx build main.bx -o hello  # a native program, in one file
```

BinX uses the system's C compiler to put a program together (`xcode-select --install` on a Mac, `sudo apt install build-essential` on Ubuntu), and clang 15 or newer for the best speed on Linux. Only building the compiler itself needs Rust: [how](docs/getting-started.md#building-the-compiler-yourself).

Then read the [getting started guide](docs/getting-started.md), or try BinX in the browser in the playground on the website.

## Documentation

| | |
|---|---|
| [Getting started](docs/getting-started.md) | Install, first program, first web server |
| [BinX for PHP developers](docs/from-php.md) | PHP and BinX side by side |
| [The language](docs/language.md) | Every feature, with examples |
| [Requests, forms and routes](docs/web.md) | Web pages and APIs: routes, forms, uploads, cookies |
| [Standard library](docs/stdlib.md) | `http`, `json`, `fs`, `sqlite`, `crypto`, `websocket` and more |
| [Concurrency](docs/concurrency.md) | Processes, channels, crash isolation |
| [When work gets stuck](docs/stuck-work.md) | Landmarks and `binx guard`: be told when work stops moving |
| [Safety and security](docs/security.md) | What BinX guarantees, and what `--unchecked` gives up |
| [Testing](docs/testing.md) | `binx test`, `assert`, `assert_eq` and `panic` |
| [Packages](docs/packages.md) | `binx add`, `binx.json`, `binx.lock` |
| [Command line](docs/cli.md) | Every command, flag and environment variable |
| [What BinX is good for](docs/use-cases.md) | Web services, real-time systems, science, tools, hardware |
| [Developing BinX](docs/development.md) | How the compiler works, tests, benchmarks |
| [Roadmap](docs/roadmap.md), [changelog](CHANGELOG.md), [ideas](IDEAS.md) | Where BinX is going, and where it's been |

## The BinX repositories

| Repository | What it is |
|---|---|
| **binx** (this one) | The compiler, runtime, standard library, examples, tests, benchmarks and documentation |
| [site](https://github.com/binx-lang/site) | The website and the in-browser playground |
| [editors](https://github.com/binx-lang/editors) | Syntax highlighting, the VS Code extension, and setup for other editors (all through `binx lsp`) |
| [packages](https://github.com/binx-packages/packages) | The package index |

## Status

BinX is young: version **0.1**, still in development, and some features may change before 1.0 ([what to expect](docs/stability.md)). It runs on Apple Silicon Macs and on Linux (64-bit ARM, and Intel and AMD x86-64). Files, HTTPS, SQLite and an editor language server are built in, and PostgreSQL, MySQL and Redis are [packages](docs/packages.md). What comes next is on the [roadmap](docs/roadmap.md).

## Contributing

Every change comes with a test, and the whole existing suite must still pass; GitHub checks both on every pull request. See [CONTRIBUTING.md](CONTRIBUTING.md).

## License

BinX is licensed under the [Apache License, Version 2.0](LICENSE): free to use, change and share, including in commercial and closed-source products, with a patent grant from every contributor. See [NOTICE](NOTICE).

## Third-party code

BinX's TLS (HTTPS) is [Mbed TLS](https://www.trustedfirmware.org/projects/mbed-tls/) 3.6, under the Apache-2.0 license: see [`runtime/mbedtls`](runtime/mbedtls) for its license, version and checksum, and the few lines BinX adds. It's compiled only into programs that use TLS. Ed25519 signatures come from [Monocypher](https://monocypher.org) 4.0.3, unchanged, under the BSD-2-Clause or CC0 license: see [`runtime/monocypher`](runtime/monocypher). AES-GCM and ChaCha20-Poly1305 use assembler from [BoringSSL](https://boringssl.googlesource.com/boringssl), and X25519 from [s2n-bignum](https://github.com/awslabs/s2n-bignum), both under the Apache-2.0 license: see [`runtime/aead`](runtime/aead) and [`runtime/x25519`](runtime/x25519). What holds against quantum computers comes from [mlkem-native](https://github.com/pq-code-package/mlkem-native) and [mldsa-native](https://github.com/pq-code-package/mldsa-native) 2.1.0, unchanged, under the Apache-2.0 license: see [`runtime/mlkem`](runtime/mlkem) and [`runtime/mldsa`](runtime/mldsa). The [`sqlite` module](docs/sqlite.md) is [SQLite](https://sqlite.org) 3.55.0, unchanged and public domain, compiled only into programs that import it: see [`runtime/sqlite`](runtime/sqlite).

## Security

Please report vulnerabilities privately with GitHub's [Report a vulnerability](https://github.com/binx-lang/compiler/security/advisories/new) form, not in a public issue. See [SECURITY.md](SECURITY.md).

## The name

BinX is named after Binx, the black cat in the 1993 film *Hocus Pocus* (released as *Abracadabra* in Brazil). The language's creator watched it as a kid in the 90s and had an imaginary cat named Binx for years afterwards, written BinX for fun. That's why the logo is a cat.
