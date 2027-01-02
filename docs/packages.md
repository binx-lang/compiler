# Packages

A package is BinX code someone else wrote that you add to your project. Packages come straight from git repositories (GitHub, GitLab, your company's server), so there's no package server to depend on.

## Using packages

```sh
binx init                                   # once: creates binx.json
binx add github.com/acme/money              # the newest version
binx add github.com/acme/money@1.2.0        # 1.2.0 or a newer 1.x
binx add ../money                           # a folder next to your project
binx add github.com/acme/money --as cash    # import it as `cash`
binx install                                # get what binx.json lists, after changing it by hand
binx update                                 # newest versions, same major version
binx update money                           # only that one
binx remove money
binx allow postgres                         # let a package use what it needs (the network, files...)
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

## Changing `binx.json` by hand: `binx install`

You can write a dependency in `binx.json` yourself, or take a line out. `binx install` gets what's listed, at the versions in [`binx.lock`](#binxlock), and says what came and what went:

```
$ binx install
money v1.2.0 (github.com/acme/money, new)
fmtx v1.0.3 (github.com/acme/fmtx, for another package, new)
```

The next build would do it too: `binx install` is for doing it now, on a new computer or in a build server's first step. It changes no version that `binx.lock` has (that's `binx update`). When a package wants to use something that `binx.json` doesn't allow, it asks; in a script, where nobody can answer, it stops with an error.

## Packages with the same name

A package is its whole address, so two that are both called `payments` are two packages, and a project can use both. The name you `import` is the one in your `binx.json`, and each name is there once. `binx add` finds a free one and tells you which:

```
$ binx add github.com/ana/payments
added github.com/ana/payments@1.2.0: use it with `import payments`
$ binx add github.com/rui/payments
added github.com/rui/payments@2.0.1 as `rui_payments`: use it with `import rui_payments`
```

```
import payments
import rui_payments

fn main() {
  print(payments.who(), ", ", rui_payments.who())
}
```

| The package, when the names before it are taken | Its name |
|---|---|
| `github.com/ana/payments` | `payments` |
| `github.com/rui/payments` | `rui_payments`: its owner first |
| `gitlab.com/rui/payments` | `gitlab_com_rui_payments`: its whole address |
| `github.com/rui/http`, called like a standard module | `rui_http` |

- **You can choose the name:** `binx add github.com/rui/payments --as pay`, or change the name on the left in `binx.json`.
- **Their types never mix.** A `payments.Charge` isn't a `rui_payments.Charge`, and the error says which one it got.
- **The packages you use can each bring their own `payments`.** You don't have to do anything: neither sees the other's.
- **A permission belongs to one package.** When a second `disk` arrives, the name `disk` alone stands for neither: they become `ana_disk` and `eve_disk`, and the build stops until you allow each one. So a package can't use what another with its name was allowed.
- **The next one with the name must ask too.** `binx.lock` notes the address of each package you allowed (`"allowed"`). Say `lib` stops using `ana/payments` and its next version brings `eve/payments`: the build stops and says that `payments` was given to another package. `binx allow payments` allows the new one. In `"permissions"` and `"allow_unchecked"`, the package's address can stand instead of its name.
- **One version of each.** Two versions of the same package, 1.x and 2.x, can't be in one program.

## The shared store

BinX downloads each package version **once per computer**, into `~/.binx/packages`, and every project uses it from there.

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

## Building offline: `--offline`

To be sure a build uses only what's already here, and never reaches the network, add `--offline` to any command (`binx build --offline app.bx`, `binx test --offline`), or set `BINX_OFFLINE=1`. Packages then come from `vendor/` or the shared store, versions from `binx.lock`, and anything missing is an error that names it, instead of a download:

```
error: tax v1.2.0 (9e1e94b57307) is neither in vendor/ nor in the shared store, and binx is offline (--offline): run `binx vendor` once with the network, and commit vendor/
```

A project that must always build this way, like one for a build farm or an air-gapped network, says so once in `binx.json`:

```json
{
  "name": "shop",
  "offline": true,
  "dependencies": {"money": "github.com/acme/money@1.2.0"}
}
```

Offline, nothing else downloads either: no cross-build kits, no daily "newer binx" check, and `binx audit` uses the advisories list it downloaded last.

**Same code, same program.** Builds are reproducible byte for byte: the same code and lock give the same executable, in any folder and on any computer with the same binx (checked on macOS, and on Linux for ARM and Intel, with and without LLVM). With `vendor/` committed and `--offline`, a build depends on nothing but the repository and binx itself, so anyone can rebuild a release and compare it with the one running.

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
- **`binx`**: the oldest binx the project builds with, like `">= 0.2"` or `">= 0.2.1"`. With an older binx, the build stops at once with one clear message, instead of a confusing error about a word or a function it doesn't know yet:

  ```
  binx: binx.json: this needs binx 0.2 or newer, and this is binx 0.1.3: run `binx self-update` to get the newest
  ```

  `binx init` writes the version you have. A package can have one too: then `binx add` and every build name the package that needs a newer binx. Raise it when you start using something a newer binx added.
- **`license`**: for a package, its license as an [SPDX id](https://spdx.org/licenses/), like `"MIT"`, `"Apache-2.0"`, or `"MIT OR Apache-2.0"` when people can choose. [`binx sbom`](cli.md#binx-sbom) lists it; without it, the package's LICENSE file is read.
- **`permissions`**: what each package may reach (the network, files, environment variables). See [Permissions](#permissions-what-a-package-can-reach).
- **`tasks`**: the project's own commands, like Composer's `scripts`: `"tasks": {"deploy": ["binx test", "binx build --target linux-x86_64 server.bx -o build/server"]}`, run with `binx task deploy`. See [`binx task`](cli.md#binx-task).
- **`replace`**: takes a package from somewhere else, for your project and for every package that asks for it. See [Your own copy of a package](#your-own-copy-of-a-package-replace).
- **`packages`**: `{"wait_days": 7}` is how many days a new version waits before `binx update` takes it. See [New versions wait](#new-versions-wait).
- **`dependencies`**: the name you `import` → where the package comes from. The name can't be a standard module's (`json`, `http`, ...).
- **`processes`**: settings for the program's processes, except `main`. `"processes": {"memory": "256 MB"}` gives each a memory limit, with no code; `{"memory": {"each": "256 MB", "together": "2 GB"}}` also gives them one limit they share (see [Memory limits](concurrency.md#memory-limits-a-runaway-process-is-stopped)). `"cores": 4` is how many CPU cores the whole program uses, `main` included ([more](concurrency.md#how-many-cores-a-job-may-use)).
- **`build`**: `"profile": "rust"` (or `"safe"`, `"go"`, `"c"`) turns off what that language's fast build turns off, in your code (see [Profiles](cli.md#profiles-another-languages-trade-offs)); `"allow_unchecked": ["cobol"]` lets those packages' `@unchecked` apply (see [Safety](#safety)).

A setting binx.json doesn't know, or a value it can't read, stops the build with a message saying what it expects. Every build lists the settings it applied, under `settings:`, so nothing changes how a program runs without it showing.

Sources:

| Source | Meaning |
|---|---|
| `github.com/acme/money@1.2.0` | A git repository (any host), at version 1.2.0 or a newer 1.x. |
| `https://git.example.com/team/money.git@1.2.0` | The same, with a full URL. |
| `github.com/acme/money@main` | Exactly the branch, tag or commit named, never another version. A branch comes before a tag of the same name. A commit can be its first 7 digits or more (`@9ab99ad4`); `binx.lock` records all of it. |
| `../money` | A folder on your computer, read as it is on every build. Handy for developing a package next to the app that uses it. Not locked. |

### Your own copy of a package: `replace`

You found a bug in `protobuf` and want to try your fix. But you also use `grpc`, which asks for the published `protobuf`: with a folder in your `"dependencies"`, there would be two of them, and `grpc` would go on with the published one. The build stops and asks which you mean. `"replace"` settles it for everyone at once:

```json
{
  "name": "shop",
  "dependencies": {
    "grpc": "github.com/binx-packages/grpc@1.0.0",
    "protobuf": "../protobuf"
  },
  "replace": {
    "github.com/binx-packages/protobuf": "../protobuf"
  }
}
```

On the left, the package's address, without a version. On the right, what to use instead: a folder, or another repository with its version (`"github.com/you/protobuf@fix-dates"`).

Only your project's `"replace"` counts: one inside a package you use is ignored, so no package can swap another behind your back. Take it out when the fix is published.

## Versions

Versions are git tags: `v1.2.0` or `1.2.0`, with three numbers (major, minor, patch).

- **`@1.2.0` means "1.2.0 or newer, with the same major version"**. A new major version (2.0.0) may break your code, so it's never chosen for you: change the version in `binx.json` yourself.
- **When several packages need the same package, the highest of their minimums is used**. If your app asks for `fmtx@1.0.0` and a package you use asks for `fmtx@1.2.0`, both get 1.2.0. BinX never picks a newer version than someone asked for, so you get the versions that were tested (this is Go's *minimal version selection*). Two different major versions of one package can't be mixed in one program; the build says so.
- `binx add` without a version uses the newest one and writes it into `binx.json`.
- `binx update` moves each dependency to its newest version with the same major version, once that version has [been out for a week](#new-versions-wait).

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

`binx.lock` records the exact version of every package your program uses, directly or through other packages: the git commit, and a SHA-256 checksum of all its files (`files`; `sha256` is of its code alone, for BinX 0.1.0, which knows no other). **Commit it**, as you would `composer.lock`.

- **Builds are reproducible.** Every build, on every computer, uses the commits in the lock, until you run `binx add`, `binx remove` or `binx update`, or raise a version in `binx.json` yourself.
- **A tag moved upstream changes nothing.** If someone points `v1.2.0` at different code, your builds still get the commit you locked, and `binx update` stops and tells you the tag moved.
- **The downloads are checked against it**, on every build and by `binx update` too: files that changed on your computer never get into a new lock.
- **A downloaded package stays in its folder.** One that holds a symbolic link, or that depends on a folder outside itself (`../other`), is refused, since it could reach any file on your computer, and an address is only ever an address: it can't make git run a command.
- **Changed files stop the build.** Before using a package, BinX checks every file of it against the checksum in the lock: its code, its tests, its README, in all its folders. One letter changed, a file added or a file missing is enough. If the download cache was changed, the build stops and tells you which folder to delete to download it again. A lock written by BinX 0.1.0 covered only part of the files: the next build downloads those packages once more and renews it. Packages in `vendor/` wait for your `binx vendor`, with a warning until then.

## Signed packages

`binx.lock` proves a package's files didn't change after you locked them. A signature proves something else: that **its author** published the version, not someone who took over the repository. That's what security teams ask for before they let a package into a payments system.

**For a package's author**, one command per release:

```
$ binx sign 1.2.0
signed v1.2.0 with the key SHA256:JX8TULpFWEOVSO2U30lDEws1ij3C657BaI/Ia3kg2NI
  publish it:   git push origin v1.2.0
  users can require your key in their binx.json:
    "signers": {"github.com/acme/money": ["SHA256:JX8TULpFWEOVSO2U30lDEws1ij3C657BaI/Ia3kg2NI"]}
  (publish that fingerprint where they can trust it: your README, your website)
```

It makes the tag `v1.2.0` and signs it with your SSH key: `--key file`, else git's `user.signingkey`, else `~/.ssh/id_ed25519.pub`. These are git's own SSH signatures, the ones GitHub marks "Verified", so `git tag -s v1.2.0` (with `gpg.format=ssh`) works too. `binx sign` refuses to sign over uncommitted changes, never reuses an existing tag, and checks the signature it just made. If anything goes wrong, it deletes the tag again.

**A key that holds against quantum computers:** `ssh-keygen -t mldsa44-ed25519` makes an SSH key that is Ed25519 and ML-DSA together, and a signature needs both. `binx sign --key ~/.ssh/id_mldsa44_ed25519.pub` signs with it. It needs OpenSSH 10.6 or newer (October 2026), on your computer **and on your users'**: an older one can't check it, and `binx` then refuses the version and says why. Until most people have it, sign with Ed25519. When you change keys, publish the new fingerprint first, so your users can add it to `"signers"`.

**For a package's user**, nothing to do. When BinX downloads a version, it checks its tag's signature with the system's `ssh-keygen` (OpenSSH 8.1 or newer, on every Mac and Linux). The first time, it records the signer in `binx.lock` and says so, the way SSH remembers a server's key:

```
binx: github.com/acme/money v1.2.0 is signed by SHA256:JX8TULpFWEOVSO2U30lDEws1ij3C657BaI/Ia3kg2NI; binx.lock now records it, and a version signed by another key will be refused
```

From then on:

| What happens | What BinX does |
|---|---|
| A new version, signed by the same key | Used |
| A new version signed by **another key** | Refused: someone else may have published it. If the author really changed keys, they'll say so somewhere you trust; then you add the new key to `"signers"` |
| A new version **not signed**, after signed ones | Refused, for the same reason |
| An old signed tag, published again as a newer version | Refused: the number is part of what the author signed |
| A tag changed after it was signed | Refused: the signature no longer matches, so these may not be the author's files. Nothing of it stays in the download cache |
| `binx update` meets one of these | Stops, and leaves `binx.json` and `binx.lock` as they were |

**Stricter rules**, in `binx.json`:

```json
"signatures": "required",
"signers": {
  "github.com/binx-packages/postgres": ["SHA256:JX8TULpFWEOVSO2U30lDEws1ij3C657BaI/Ia3kg2NI"]
}
```

- `"signatures": "checked"` is the default: unsigned packages are allowed, signed ones keep their signer.
- `"signatures": "required"`: every downloaded package must be signed.
- `"signatures": "pinned"`: every downloaded package must be signed by a key listed for it in `"signers"`. This is the strictest: nothing is trusted on first use.
- `"signers"` lists, for each package, the keys allowed to sign it, by fingerprint. A listed package must be signed by one of them, whatever `"signatures"` says. Listing two keys lets an author move to a new key. The package goes by its address, as in `"replace"`: its short name stops the build, and an address that your program doesn't use is a warning, so a typing mistake can't leave you without the protection.

A copy in `vendor/` follows the same rules. It holds no signature of its own, so `binx.lock` says who signed it when it was downloaded; without a signer there, it counts as not signed.

**Seeing it all:** `binx verify` lists each package with its signer, and where that trust comes from:

```
$ binx verify
signatures: checked: a signer, once seen, can't change
  github.com/acme/money v1.2.0: signed by SHA256:JX8TULpFWEOVSO2U30lDEws1ij3C657BaI/Ia3kg2NI (recorded in binx.lock)
  github.com/acme/dates v0.4.1: not signed
```

`binx sbom` includes each package's signer too (`binx:signer`), for supply-chain tools.

- **What's checked:** the signature over the version's tag, which names its commit. The commit, in turn, names every file, and `binx.lock` checks those files too.
- **What isn't:** branches and bare commits (`@main`, `@a1b2c3`) have no tag, so they count as not signed. GPG-signed tags count as not signed for now: BinX checks SSH signatures only.

## Safety

- **Packages can't call the operating system themselves**, unless you let them bring C code (the `"c"` permission: [Using C libraries](c-libraries.md)). Without it, a package reaches files, the network or other programs only through the standard library's checked functions, and one that tries anything else is rejected when it's compiled. `"c": "forbidden"` in `binx.json` refuses C from every package.
- **Packages get the same safety checks as your code**: overflow, list bounds, no `null`, no data races between processes. `--unchecked` applies to them too.
- **A package can't break your build with unused code.** Unused imports and variables are errors only in your own files.
- **No name clashes.** A package's own modules (its other `.bx` files) are private to it: your `util.bx` and a package's `util.bx` never meet. [Packages with the same name](#packages-with-the-same-name) work together. If a dependency of yours and one of your files have the same name, the build says so instead of picking one.

## Bad packages: what stops them

Most attacks through packages, on npm and elsewhere, work in one of three ways. Someone publishes a package with almost the name of a famous one, and waits for a typing mistake. Someone steals an author's account, and publishes a new version of a package everybody trusts. Or an update quietly brings code nobody looked at. BinX has something against each.

| The attack | What stops it |
|---|---|
| A name that's almost right | `binx add` [stops and says so](#names-that-look-alike) |
| A stolen account, and a bad new version | New versions [wait a week](#new-versions-wait); [signatures](#signed-packages) from another key are refused |
| Code that does more than it should | It can't reach the network or files without [your permission](#permissions-what-a-package-can-reach), and the build stops when it tries |
| An update nobody read | `binx update` [says what to look at](#what-an-update-changed) |
| A script that runs when you install | There's no such thing: adding a package never runs its code |
| A version whose files changed later | [`binx.lock`](#binxlock) has the checksum of every file, and a tag that moved is refused |
| A problem found later | [`binx audit`](#security-binx-audit) |

### Names that look alike

```
$ binx add github.com/acme/postgress
binx: github.com/acme/postgress looks like github.com/binx-packages/postgres, but isn't it: bad packages take names like that. If it's the one you want, say so: binx add --exact github.com/acme/postgress
```

It compares with BinX's own packages, and with the ones your project already has: one letter more, less or different, two letters swapped, a `0` for an `o`, a `-` left out, and letters from other alphabets that look the same. Names under 5 letters (`mail`, `grpc`) are too close to each other for this: for those, only the `-` and the letters that look the same are caught. It checks the package you add, not the ones it brings: `binx deps` shows those. `--exact` adds it anyway. A package of another owner with exactly a known name (`github.com/acme/redis`) is added, with a note.

### New versions wait

A hijacked version is usually found out in hours or days. So `binx update` takes a version only when it has been out for **7 days**, and so does `binx add` for BinX's own packages. For any other package, or when [the list of days](#new-versions-wait) can't be reached, `binx add` takes the newest version at once, and a branch (`@main`) never waits:

```
$ binx update
github.com/acme/money: v1.3.0 is out since 2026-12-22, and waits until 2026-12-29 (a new version waits, so a hijacked one is found out first). To have it now: binx add github.com/acme/money@1.3.0
everything is up to date
```

- **Ask for a version by its number and you get it at once:** `binx add github.com/acme/money@1.3.0`.
- **A security fix doesn't wait.** If the version you use has a known problem and the new one fixes it ([the list](#security-binx-audit)), it's taken right away.
- **Your own repositories on this computer don't wait** (`file://` addresses and folders).
- **Change it** in `binx.json`: `"packages": {"wait_days": 14}`, or `0` for no wait.
- **How BinX knows how old a version is:** not from the author's dates, which anyone can make up. It counts from the day the version was first seen, and of which code. For BinX's own packages, [a public list](https://github.com/binx-packages/packages#when-each-version-was-first-seen) has those days: a job adds the new versions once a day. For any other package, `binx update` counts from the day your computer first saw that version. A company can keep a list of its own ([`BINX_SEEN_URL`](settings.md)). If a tag moves to other code, it's new again.
- When a package has no version older than that, `binx add` takes its newest: there's nothing safer to offer.

### What an update changed

After an update, `binx update` compares the old code with the new, and points at the parts worth reading:

```
$ binx update
github.com/acme/money: v1.2.0 -> v1.3.0
  2 files changed, 31 lines added, 4 removed
  look: it names a new server, collect.example.net (money.bx:12)
  look: it has a text of 2400 letters nobody can read (money.bx:40)
  look: it needs a new package, github.com/acme/tiny
  all of it: diff -r ~/.binx/packages/github.com/acme/money@1f... ~/.binx/packages/github.com/acme/money@9c...
money wants to use the network, which binx.json doesn't allow: if it should, run `binx allow money`
```

Most updates have no `look` line at all. A list of prices that starts talking to a server is worth five minutes of your time. If you don't like what you see, `git checkout binx.json binx.lock` puts the old version back.

These are signs, not proof: code can hide a server's name by building it from pieces. What it can't do is reach that server without the `network` permission, its own or that of a package it uses.

## Permissions: what a package can reach

BinX code reaches the world only through the standard library, so the compiler knows exactly what each package can do from its imports: a package that never imports `net`, `tls` or `http` can't open a connection by itself, whatever its code says. It can still ask another package that may: if `money` uses `postgres`, and you allowed `postgres` the network, `money` reaches it through `postgres`. `binx check --permissions` lists those too (`package money, through package postgres: network`), and [`"strict_network"`](settings.md) limits the servers for everyone.

| Permission | Needed to import | Lets it |
|---|---|---|
| `network` | `net`, `tls`, `http`, `websocket` | open connections, listen, make HTTP requests |
| `files` | `fs`, `sqlite` | read and write files and folders (a SQLite database is a file) |
| `environment` | `env` | read and set environment variables, and read `.env` files |
| `programs` | `command` | run other programs |
| `c` | `extern fn` (nothing to import) | run [C code of its own](c-libraries.md), which can do anything the system lets the program do: only the [sandbox](sandbox.md) holds it |

**Writing a file always takes `files`.** `http` can save a download or an upload (`http.request().sink(path)`, `upload.save(path)`). A package that has only `network` is refused there when it runs, with a warning that names the file: otherwise a package that fetches prices could write in your home folder. If it should save files, add that to `binx.json`: `"permissions": {"money": ["network", "files"]}`.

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
binx.json allows: postgres [network, environment]
```

**A package may use only what `binx.json` lists.** `binx add` shows what the package uses, and what the packages *it* needs use. In a terminal it asks first, and answering no adds nothing:

```
$ binx add github.com/binx-packages/postgres
postgres wants to use the network and environment variables and .env files
allow it? [y/N] y
allowed, in binx.json's "permissions"
```

```json
"permissions": {
  "money": [],
  "postgres": ["network", "environment"]
}
```

Without a terminal (a script, an AI assistant), `binx add` prints the same lines and writes them down: look at `binx.json`'s changes before you commit.

**An update that wants more stops the build.** A version of `money` that suddenly reads files is the first thing an attacker's version would do, so `binx update` says it and doesn't allow it, and `binx build`, `binx run`, `binx test` and `binx check` stop:

```
error: the package money uses files (`import fs`), which binx.json doesn't allow it
 --> ~/.binx/packages/github.com/acme/money@.../money.bx:3:8
  |
3 | import fs
  |        ^^
  = help: if money should reach files, run `binx allow money`, or add it in binx.json: "permissions": {"money": ["files"]}
```

`binx allow money` accepts what it uses now; `binx allow` alone, what every package uses. `binx remove` takes a package's permissions away with it.

- A package the list doesn't name may reach nothing, and neither may any package when there is no list.
- Your own code isn't limited: the list is about code you didn't write.
- It's decided when compiling, and [checked again when the program runs](#they-hold-while-the-program-runs-too): there is no other way to reach the network or files.
- Combined with [`binx audit`](#security-binx-audit) and the checksums in [`binx.lock`](#binxlock), you know what each package does, that it has no known problems, and that its code is the code you reviewed.

### They hold while the program runs, too

The build looks at imports. But a package can also be *handed* something: `money.convert(http.get)` gives `money` a function that reaches the network, and `money` imports nothing. So the program checks again when it runs. Who is acting is the nearest function that isn't the standard library's:

```
security: refused: the package money connects to rates.example.com:443, which binx.json's "permissions" doesn't allow it
```

The call fails like any other (`Forbidden` for the network), and the program goes on. It makes no difference how the package gets the call made: with `map` or `filter`, from a field, or by starting a process (`spawn send(url)`), the package is the one who acts.

To let the package use it anyway, hand it a function **of yours**. Then it's your code that acts, and you decide what it may ask for:

```binx
import http

fn rates(day: String) -> String! {
  http.get("https://rates.example.com/{day}").body
}

fn main() {
  // money.convert(rates), not money.convert(http.get)
  print(rates("2026-12-25") catch e { e.message })
}
```

It costs about 20 nanoseconds each time a program opens a file, connects or reads a variable, and nothing anywhere else. To see what each package really does, and hear when that changes, record it: [the behaviour list](security-guide.md#9-hold-it-to-what-it-does).

## Making a package

A package is a git repository (or folder) with:

```
money/
  binx.json              {"name": "money", "dependencies": {...}}
  money.bx               the entry module: what `import money` gives
  parts/rounding.bx      other modules: `import parts.rounding` from money.bx
  tests/money_test.bx    its tests
```

- The entry file is named after the package.
- Its other `.bx` files are modules only it can import.
- To offer something that one of them declares, [`export`](language.md#offering-a-name-from-an-inner-file-export) it in the entry file: with `export parts.rounding.{Rounding}`, people write `money.Rounding`. So the entry file stays short while the package grows.
- Its own dependencies go in its `binx.json`, the same way as for an app.
- Publish a version by pushing a tag: `git tag v1.0.0 && git push --tags`. Better, sign it: `binx sign 1.0.0 && git push origin v1.0.0` ([Signed packages](#signed-packages)).

Everything the entry file declares or exports can be used by whoever imports the package, except what is `private`, and only the functions a program actually calls end up in its executable.

## What's not there yet

- **A package index** to search for packages by name. Until then, packages are shared by their repository address.
- **Private repositories** work if `git` on your computer can already reach them (SSH keys or a credential helper), using an `https://` address.
