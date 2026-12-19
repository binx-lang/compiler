# Packages

A package is BinX code someone else wrote that you add to your project, like a Composer package in PHP. Packages come straight from git repositories (GitHub, GitLab, your company's server), as in Go, so there's no package server to depend on.

## Using packages

```sh
binx init                                   # once: creates binx.json
binx add github.com/acme/money              # the newest version
binx add github.com/acme/money@1.2.0        # 1.2.0 or a newer 1.x
binx add ../money                           # a folder next to your project
binx add github.com/acme/money --as cash    # import it as `cash`
binx update                                 # newest versions, same major version
binx update money                           # only that one
binx remove money
binx outdated                               # which packages have newer versions
binx deps                                   # every package, as a tree
binx why fmtx                               # why a package is in the project
```

Then import it like any module:

```
import money

fn main() {
  print(money.with_tax(1250))
}
```

`binx build` and `binx run` download whatever is missing. Downloads are kept in `~/.binx/packages` (or `$BINX_HOME/packages`) and shared by all your projects.

## The shared store

Like Go, and unlike Composer's `vendor/` folder in every project, BinX downloads each package version **once per computer**, into `~/.binx/packages`, and every project uses it from there.

- **Several versions live side by side.** Each version has its own folder, named after its git commit. One project can use `tax` 1.0 while another uses `tax` 2.0, with no conflict.
- **Each project still chooses its own versions.** `binx.json` and `binx.lock` decide what a project gets; sharing the download never changes that. If a file in the store is changed, the build stops (see [`binx.lock`](#binxlock)).
- **Only the build needs it.** The program `binx build` makes contains the packages' code, so the computer that runs it needs neither the store nor the packages.

```sh
binx packages                       # list what's downloaded: name, version, commit, size, date
binx packages remove tax            # remove every version of tax
binx packages remove tax@1.0.0      # remove one version
binx packages clean                 # remove everything
```

```
PACKAGE               VERSION  COMMIT        SIZE  DOWNLOADED
github.com/acme/tax   v1.0.0   3f9a1c2d4e5b  2 KB  2026-12-15
github.com/acme/tax   v2.0.0   8b7e6d5c4a3f  2 KB  2026-12-15

2 package versions, 4 KB in /Users/you/.binx/packages
```

Removing is always safe: a project that needs a removed package downloads it again on its next build, at the exact version and checksum in its `binx.lock`.

## Vendoring: a project with its own copy

```sh
binx vendor
```

copies the project's packages into a `vendor/` folder inside it. When `vendor/` has the version in `binx.lock`, builds use it, and never the store or the network. Use it when a project must build on its own: offline, on a build server that can't reach GitHub, or to review the exact code you ship. Commit `vendor/` to keep it with the project, and run `binx vendor` again after `binx add`, `remove` or `update`. The lock's checksums still apply: a changed file in `vendor/` stops the build. Delete the folder to go back to the shared store.

## Security: `binx audit`

`binx audit` checks every package in `binx.lock` against a public list of known security problems, and says how to fix each one; it exits with 1 when it finds one, so CI can stop. See [`binx audit`](cli.md#binx-audit). To report a problem in a package, see [binx-packages/packages](https://github.com/binx-packages/packages#reporting-a-problem).

## `binx.json`

```json
{
  "name": "shop",
  "dependencies": {
    "money": "github.com/acme/money@1.2.0",
    "greet": "../greet"
  },
  "build": {
    "profile": "safe"
  }
}
```

- **`name`**: the project's name, in lowercase letters, digits and `_`. For a package, it's also the name people import it by.
- **`edition`**: the rules its code is written in, like `"2027"` (see [Editions](language.md#editions)). Without it, `"2027"`, the first. Each package is read in its own edition, so packages of different editions work together; `binx upgrade` moves a project to the newest.
- **`binx`**: the oldest binx the project builds with, like `">= 0.2"` or `">= 0.2.1"` (as Rust's `rust-version` and Composer's `"php"` do). With an older binx, the build stops at once with one clear message, instead of a confusing error about a word or a function it doesn't know yet:

  ```
  binx: binx.json: this needs binx 0.2 or newer, and this is binx 0.1.3: run `binx self-update` to get the newest
  ```

  `binx init` writes the version you have. A package can have one too: then `binx add` and every build name the package that needs a newer binx. Raise it when you start using something a newer binx added.
- **`license`**: for a package, its license as an [SPDX id](https://spdx.org/licenses/), like `"MIT"` or `"Apache-2.0"`. [`binx sbom`](cli.md#binx-sbom) lists it; without it, the package's LICENSE file is read.
- **`permissions`**: what each package may reach (the network, files, environment variables). See [Permissions](#permissions-what-a-package-can-reach).
- **`tasks`**: the project's own commands, like Composer's `scripts`: `"tasks": {"deploy": ["binx test", "binx build --target linux-x86_64 server.bx -o build/server"]}`, run with `binx task deploy`. See [`binx task`](cli.md#binx-task).
- **`dependencies`**: the name you `import` → where the package comes from. The name can't be a standard module's (`json`, `http`, ...).
- **`processes`**: settings for the program's processes, except `main`. `"processes": {"memory": "256 MB"}` gives each a memory limit, with no code; `{"memory": {"each": "256 MB", "together": "2 GB"}}` also gives them one limit they share (see [Memory limits](concurrency.md#memory-limits-a-runaway-process-is-stopped)).
- **`build`**: `"profile": "rust"` (or `"safe"`, `"go"`, `"c"`) turns off what that language's fast build turns off, in your code (see [Profiles](cli.md#profiles-another-languages-trade-offs)); `"allow_unchecked": ["cobol"]` lets those packages' `@unchecked` apply (see [Safety](#safety)).

A setting binx.json doesn't know, or a value it can't read, stops the build with a message saying what it expects. Every build lists the settings it applied, under `settings:`, so nothing changes how a program runs without it showing.

Sources:

| Source | Meaning |
|---|---|
| `github.com/acme/money@1.2.0` | A git repository (any host), at version 1.2.0 or a newer 1.x. |
| `https://git.example.com/team/money.git@1.2.0` | The same, with a full URL. |
| `github.com/acme/money@main` | Exactly the branch, tag or commit named, never another version. |
| `../money` | A folder on your computer, read as it is on every build. Handy for developing a package next to the app that uses it. Not locked. |

## Versions

Versions are git tags: `v1.2.0` or `1.2.0`, with three numbers (major, minor, patch).

- **`@1.2.0` means "1.2.0 or newer, with the same major version"**. A new major version (2.0.0) may break your code, so it's never chosen for you: change the version in `binx.json` yourself.
- **When several packages need the same package, the highest of their minimums is used**. If your app asks for `fmtx@1.0.0` and a package you use asks for `fmtx@1.2.0`, both get 1.2.0. BinX never picks a newer version than someone asked for, so you get the versions that were tested (this is Go's *minimal version selection*). Two different major versions of one package can't be mixed in one program; the build says so.
- `binx add` without a version uses the newest one and writes it into `binx.json`.
- `binx update` moves each dependency to its newest version with the same major version.

## What's in my project, and what's new

**`binx deps`** shows every package the project uses, as a tree: your packages first, and below each, the packages it uses.

```
$ binx deps
shop
├── money v1.0.0 (github.com/acme/money)
│   └── fmtx v1.0.0 (github.com/acme/fmtx)
└── tools main (6ea86d5) (github.com/acme/tools)
```

A version like `main (6ea86d5)` is a branch, with the commit the lock holds. A package that appears twice is expanded once; the second time says its packages are shown above.

**`binx why <package>`** answers "where does this come from?": every chain of packages from your project to it, and the version each one asks for. Give the import name (`fmtx`) or the address (`github.com/acme/fmtx`).

```
$ binx why fmtx
github.com/acme/fmtx v1.0.0 is used because:
  shop → money → fmtx (wants 1.0.0 or newer)
```

**`binx outdated`** lists the packages that have newer versions, after asking each repository for its tags:

```
$ binx outdated
package                               using           newer, same major  newer major version
github.com/acme/fmtx (via a package)  v1.0.0          v1.1.0             v2.0.0
money (github.com/acme/money)         v1.0.0          v1.1.0             -
tools (github.com/acme/tools)         main (6ea86d5)  main (91c03be)     -

`binx update` moves your packages to the "same major" versions: nothing should break.
A package marked "via a package" stays at the version the package that needs it asks for (`binx why` shows which); to use a newer one, add it yourself: `binx add <address>@<version>`.
```

- **newer, same major** is what `binx update` gives you. For a branch, it means the branch has new commits.
- **newer major version** may change how the package works, so it's never chosen for you. Read the package's changes, then raise the version yourself with `binx add <address>@2.0.0`; the line under the table shows the exact command for your own packages.
- Packages from a folder (`binx add ../money`) are never outdated: they always use the folder's current files.

## `binx.lock`

`binx.lock` records the exact version of every package your program uses, directly or through other packages: the git commit, and a SHA-256 checksum of its files. **Commit it**, as you would `composer.lock`.

- **Builds are reproducible.** Every build, on every computer, uses the commits in the lock, until you run `binx add`, `binx remove` or `binx update`, or raise a version in `binx.json` yourself.
- **A tag moved upstream changes nothing.** If someone points `v1.2.0` at different code, your builds still get the commit you locked.
- **Changed files stop the build.** Before using a package, BinX checks its files against the checksum in the lock. If the download cache was changed, the build stops and tells you which folder to delete to download it again.

## Safety

- **Packages can't call the operating system themselves.** Only the standard library can declare `extern` functions (C functions), so a package reaches files, the network or other programs only through the standard library's checked functions. A package that tries is rejected when it's compiled.
- **Packages get the same safety checks as your code**: overflow, list bounds, no `null`, no data races between processes. `--unchecked` applies to them too.
- **A package can't break your build with unused code.** Unused imports and variables are errors only in your own files.
- **No name clashes.** A package's own modules (its other `.bx` files) are private to it: your `util.bx` and a package's `util.bx` never meet. If a package and one of your files have the same name, the build says so instead of picking one.

## Permissions: what a package can reach

BinX code reaches the world only through the standard library, so the compiler knows exactly what each package can do from its imports: a package that never imports `net`, `tls` or `http` can't open a connection, whatever its code says.

| Permission | Needed to import | Lets it |
|---|---|---|
| `network` | `net`, `tls`, `http` | open connections, listen, make HTTP requests |
| `files` | `fs` | read and write files and folders |
| `environment` | `env` | read environment variables and `.env` files |
| `c` | (reserved for when packages may include C code: [roadmap](roadmap.md)) | call C functions |

**See it:**

```
$ binx check --permissions main.bx
your code: network, files
  network      import http  main.bx:1
  files        import fs    main.bx:2
package money:
package postgres: network, environment
  network      import net   ~/.binx/packages/github.com/binx-packages/postgres@.../postgres.bx:42
  network      import tls   ~/.binx/packages/github.com/binx-packages/postgres@.../postgres.bx:45
binx.json has no "permissions": packages may use anything (add one to make the build check it)
```

**Limit it**, in `binx.json`:

```json
"permissions": {
  "money": [],
  "postgres": ["network", "environment"]
}
```

From then on, `binx build`, `binx run`, `binx test` and `binx check` stop if a package reaches beyond its list, for example after an update that adds `import fs`:

```
error: the package money uses files (`import fs`), which binx.json doesn't allow it
 --> ~/.binx/packages/github.com/acme/money@.../money.bx:3:8
  |
3 | import fs
  |        ^^
  = help: if money should reach files, add it in binx.json: "permissions": {"money": ["files"]}
```

- A package the list doesn't name may reach nothing.
- Your own code isn't limited: the list is about code you didn't write.
- It's decided when compiling, so it costs nothing when the program runs, and it can't be bypassed at run time: there is no other way to reach the network or files.
- Combined with [`binx audit`](#security-binx-audit) and the checksums in [`binx.lock`](#binxlock), you know what each package does, that it has no known problems, and that its code is the code you reviewed.

## Making a package

A package is a git repository (or folder) with:

```
money/
  binx.json     {"name": "money", "dependencies": {...}}
  money.bx      the entry module: what `import money` gives
  util.bx       other modules: `import util` from money.bx
```

- The entry file is named after the package.
- Its other `.bx` files are modules only it can import.
- Its own dependencies go in its `binx.json`, the same way as for an app.
- Publish a version by pushing a tag: `git tag v1.0.0 && git push --tags`.

Everything the package declares can be used by whoever imports it, and only the functions a program actually calls end up in its executable.

## What's not there yet

- **A package index** to search for packages by name. Until then, packages are shared by their repository address.
- **Private repositories** work if `git` on your computer can already reach them (SSH keys or a credential helper), using an `https://` address.
- **Packages that need C code** (a database driver, say) will need permission by name in your `binx.json`; that comes with `unsafe` (roadmap item 28).
