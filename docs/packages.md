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
```

Then import it like any module:

```
import money

fn main() {
  print(money.with_tax(1250))
}
```

`binx build` and `binx run` download whatever is missing. Downloads are kept in `~/.binx/packages` (or `$BINX_HOME/packages`) and shared by all your projects.

## `binx.json`

```json
{
  "name": "shop",
  "dependencies": {
    "money": "github.com/acme/money@1.2.0",
    "greet": "../greet"
  }
}
```

- **`name`**: the project's name, in lowercase letters, digits and `_`. For a package, it's also the name people import it by.
- **`dependencies`**: the name you `import` → where the package comes from. The name can't be a standard module's (`json`, `http`, ...).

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
