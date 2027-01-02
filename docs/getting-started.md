# Getting started

## Requirements

BinX runs on, and produces programs for, 64-bit ARM and 64-bit Intel/AMD (x86-64) computers:

| System | Examples | You need |
|---|---|---|
| **macOS** | Any Mac with Apple Silicon (M1 or newer) | The Xcode Command Line Tools, for the system `cc`: `xcode-select --install` |
| **Linux, ARM** | Raspberry Pi 4 and 5 (64-bit OS), AWS Graviton, Ampere and other ARM servers, Linux on an Apple Silicon Mac (in Docker or a VM) | A C compiler (`sudo apt install build-essential`), and ideally clang 15 or newer (`sudo apt install clang`) |
| **Linux, Intel/AMD (x86-64)** | Most cloud servers (AWS, Google Cloud, Azure, DigitalOcean, Hetzner), PCs and laptops running Linux | A C compiler (`sudo apt install build-essential`), and ideally clang 15 or newer (`sudo apt install clang`) |

- On Linux, clang makes number-heavy code much faster: BinX compiles its compute functions through LLVM. Without clang 15 or newer, BinX still works, using its own back end for everything. If your clang has a version in its name (`clang-16`), point BinX at it: `export BINX_CLANG=clang-16`.
- **Not yet:** Macs with Intel processors, Windows, phones and microcontrollers. See [where BinX runs, and where it will](roadmap.md#where-binx-runs-and-where-it-will).

A program is built for the system the compiler runs on: build on Linux for Linux, on a Mac for macOS.

## Installing

```sh
curl -fsSL https://binx-lang.org/install.sh | sh
```

It downloads one file, the newest binx for your computer, from [GitHub](https://github.com/binx-lang/compiler/releases/latest). The file must match the checksum of the release, and must run on your computer, before it's put in `~/.binx/bin`. Then the script adds that folder to your `PATH` and says in which file. It never asks for a password. Open a new terminal, and:

```sh
binx --version
```

The runtime and the standard library are inside that file, so nothing else needs installing. Later, [`binx self-update`](cli.md#binx-self-update) brings the newest version, and small ones (0.1.0 to 0.1.1) [install themselves](cli.md#small-versions-install-themselves).

You can [read the script](https://binx-lang.org/install.sh) before you run it. It takes a few settings, before `sh`, as in `curl ... | BINX_VERSION=0.1.0 sh`:

| Setting | What it does |
|---|---|
| `BINX_VERSION=0.1.0` | That version instead of the newest |
| `BINX_INSTALL=/opt/tools` | Another folder: binx goes to `/opt/tools/bin` |
| `BINX_NO_PATH=1` | Leaves your shell's file alone, and says what to add |
| `BINX_DOWNLOADS=url` | A mirror with the files of a release, inside a company for example |

**`b` is a short name for `binx`:** `b run app.bx` is `binx run app.bx`. The installer leaves it out when your computer has a command called `b` already.

**By hand:** download the file for your computer from [the releases](https://github.com/binx-lang/compiler/releases/latest), then `chmod +x binx-linux-x86_64` and move it to a folder of your `PATH`, named `binx`. On a Mac, a file that the browser downloaded also needs `xattr -d com.apple.quarantine binx-macos-arm64`.

**To remove it:** delete the folder `~/.binx` and the line with `.binx/bin` in your shell's file.

> BinX is still in development, and some features may change before 1.0. [What to expect](stability.md).

## Building the compiler yourself

For this you need Rust too (<https://rustup.rs>):

```sh
git clone https://github.com/binx-lang/compiler binx
cd binx
cargo build --release
```

The compiler is now at `./target/release/binx`. To type `binx` from anywhere, add it to your `PATH`:

```sh
export PATH="$PWD/target/release:$PATH"
```

To stay up to date, run `git pull` and `cargo build --release` again.

Three commands you'll use all the time:

```sh
binx run app.bx            # compile and run
binx fmt app.bx            # format the code
binx check --fix app.bx    # find unused imports and variables, and remove them
```

## Your first program

Save this as `hello.bx`:

```
fn main() {
  let name = "world"
  print("Hello, {name}!")
}
```

Run it:

```sh
binx run hello.bx              # compile and run in one step
binx build hello.bx -o hello   # or make a native executable...
./hello                        # ...and run that (under 1 MB, starts instantly)
```

Every program starts at `fn main()`. Code only runs inside functions: the top level of a file holds only `import`, `type`, `enum`, `fn` and constants (`let MAX = 50`).

## A slightly bigger example

```
type User {
  name: String
  age: Int
  email: String?          // ? means "might be missing"
}

fn adults(users: List[User]) -> List[User] {
  var out: List[User] = []
  for u in users {
    if u.age >= 18 {
      out.push(u)
    }
  }
  out                      // the last expression is the result
}

fn main() {
  let users = [
    User(name: "Ana", age: 31, email: "ana@mail.com"),
    User("Rui", 17, none),
  ]
  for u in adults(users) {
    print("{u.name} ({u.age}): {u.email ?? "no email"}")
  }
}
```

Anything can go inside `{...}`, even another string: `{u.email ?? "no email"}`. When it gets long, give the value a name first:

```
    let email = u.email ?? "no email"
    print("{u.name} ({u.age}): {email}")
```

## Starting a real project

`binx new` makes a project with its files, tests and a README, ready to run:

```sh
binx new web shop        # a web server; also `cli` (a command-line tool) and `lib` (a package)
cd shop
binx run --watch main.bx # open http://localhost:8080; every save restarts it
binx test
```

See [`binx new`](cli.md#binx-new) for what each template contains.

A program made with `binx new` starts in a [sandbox](sandbox.md): the operating system lets it do only what its `binx.json` lists. The web server may use the network; reading a file means adding its folder to `"read"`, and the build tells you so.

If you already write PHP, [the guide for PHP developers](from-php.md) shows both side by side.

## Your editor

Your editor shows errors as you type, the type of anything you hover, go to definition, completion and formatting. [Setting up your editor](editors.md#setting-it-up) has the steps for VS Code, Cursor, PhpStorm and the other JetBrains IDEs, Sublime Text, Neovim and Helix. The rest of [that page](editors.md) explains what the editor suggests and warns about.

## Where next

- [Language reference](language.md): everything the language has.
- [Standard library](stdlib.md): writing a web server and working with JSON.
- `examples/` in the repository: small programs for each feature, all run by the test suite.
