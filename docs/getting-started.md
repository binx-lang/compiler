# Getting started

## Requirements

BinX runs on, and produces programs for, 64-bit ARM and 64-bit Intel/AMD (x86-64) computers:

| System | Examples | You need |
|---|---|---|
| **macOS** | Any Mac with Apple Silicon (M1 or newer) | Rust, and the Xcode Command Line Tools for the system `cc`: `xcode-select --install` |
| **Linux, ARM** | Raspberry Pi 4 and 5 (64-bit OS), AWS Graviton, Ampere and other ARM servers, Linux on an Apple Silicon Mac (in Docker or a VM) | Rust, a C compiler (`sudo apt install build-essential`), and ideally clang 15 or newer (`sudo apt install clang`) |
| **Linux, Intel/AMD (x86-64)** | Most cloud servers (AWS, Google Cloud, Azure, DigitalOcean, Hetzner), PCs and laptops running Linux | Rust, a C compiler (`sudo apt install build-essential`), and ideally clang 15 or newer (`sudo apt install clang`) |

- Rust (to build the compiler): <https://rustup.rs>
- On Linux, clang makes number-heavy code much faster: BinX compiles its compute functions through LLVM. Without clang 15 or newer, BinX still works, using its own back end for everything. If your clang has a version in its name (`clang-16`), point BinX at it: `export BINX_CLANG=clang-16`.
- **Not yet:** Macs with Intel processors, Windows, phones and microcontrollers. See [where BinX runs, and where it will](roadmap.md#where-binx-runs-and-where-it-will).

A program is built for the system the compiler runs on: build on Linux for Linux, on a Mac for macOS.

## Building the compiler

```sh
cd binx
cargo build --release
```

The compiler is now at `./target/release/binx`. To type `binx` from anywhere, add it to your `PATH`:

```sh
export PATH="$PWD/target/release:$PATH"
```

The runtime and the standard library are built into the `binx` binary, so nothing else needs installing.

To stay up to date, run `git pull` and `cargo build --release` again. Once BinX publishes releases, a downloaded binx updates itself with [`binx self-update`](cli.md#binx-self-update), and commands mention when a newer version is out.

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
./hello                        # ...and run that (about 130 KB, starts instantly)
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

## Coming from PHP

For the full side-by-side guide, see [BinX for PHP developers](from-php.md). The short version:

| PHP | BinX |
|---|---|
| `$name = "Ana";` | `let name = "Ana"` (can't change) or `var name = "Ana"` (can change) |
| `function add(int $a, int $b): int { return $a + $b; }` | `fn add(a: Int, b: Int) -> Int { a + b }` |
| `"Hello, {$user->name}"` | `"Hello, {user.name}"` |
| `'single quotes, no interpolation'` | `'single quotes, no interpolation'` (the same) |
| `null` | `none`, and only for optional types such as `String?` |
| `$user?->name ?? "anon"` | `match` on the optional, or `user_name ?? "anon"` |
| `!`, `&&`, `\|\|` | `not`, `and`, `or` |
| `foreach ($items as $item)` | `for item in items` |
| `for ($i = 0; $i < 10; $i++)` | `for i in 0..10` |
| `switch` / `match` | `match` (the compiler checks that every case is handled) |
| `class User { public string $name; }` | `type User { name: String }` |
| `$a->method()` | `a.method()`: a method, written inside `type A { ... }`. A plain function is called `describe(a)` |
| `"1" == 1` is `true` | a compile error: BinX never converts types silently |
| `json_encode($user)` | `json.encode(user)`: the encoder is generated at compile time |
| One process per request (PHP-FPM) | One lightweight process per connection, inside one small binary |

The compiler recognises common PHP habits and explains the BinX way. For example, writing `$x = 1;` gives:

```
error: unexpected character `$`
  = help: BinX variables have no `$`: write `name`, not `$name`
```

## Your editor

Install the [BinX extension for VS Code](https://github.com/binx-lang/editors/tree/main/vscode): highlighting, errors as you type, the type of anything you hover, go to definition, completion and formatting. Other editors (Neovim, Helix, Zed, Sublime Text, JetBrains) use the same language server, `binx lsp`: [setup for each](editors.md#setting-it-up). [Editors and autocomplete](editors.md) explains what the editor suggests and warns about.

## Where next

- [Language reference](language.md): everything the language has.
- [Standard library](stdlib.md): writing a web server and working with JSON.
- `examples/` in the repository: small programs for each feature, all run by the test suite.
