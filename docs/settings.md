# Every setting

Everything in BinX you can change, in one place: what it does, how to set it, and where it's explained in full. Settings live in five places:

1. [`binx.json`](#binxjson-the-project): the project, set once, shared with your team.
2. [Command-line flags](#command-line-flags-one-build): one build or one run.
3. [Settings on a function](#settings-on-a-function-one-function): `@inline`, `@unchecked`, `@checked`, written in the code.
4. [In the code, at run time](#in-the-code-at-run-time): memory limits, channel sizes, time limits.
5. [Environment variables](#environment-variables): the machine a program runs on, and the compiler.

Three rules hold for all of them:

- **A setting that weakens a check is always shown.** `binx build`, `run`, `test` and `check` list the ones in `binx.json` and in the code under `settings:`, with where each is written, and that list can't be turned off. The sandbox, which adds a check, is listed by `binx build` only. For a flag such as `--unchecked`, `binx build` prints a note.
- **A setting BinX doesn't know stops the build** and says what it expects, instead of being ignored. A typo never silently does nothing.
- **The narrowest one wins.** A function's `@checked` wins over the project's profile; a command-line `--profile` wins over `binx.json`; `--strict` turns every check back on over everything.

## `binx.json`: the project

```json
{
  "name": "shop",
  "edition": "2027",
  "binx": ">= 0.1",
  "offline": false,
  "dependencies": {
    "money": "github.com/acme/money@1.2.0"
  },
  "build": {
    "profile": "rust",
    "top": false,
    "allow_unchecked": ["cobol"]
  },
  "permissions": {
    "money": [],
    "postgres": ["network", "environment"]
  },
  "processes": {
    "memory": {"each": "256 MB", "together": "2 GB"},
    "cores": 4,
    "free_at_once": 4096,
    "channels": "sized"
  },
  "sandbox": {
    "network": true,
    "read": ["config"],
    "write": ["data"]
  },
  "strict_network": ["https://api.stripe.com", "*.example.com"],
  "c": "forbidden",
  "database": {
    "schema": "migrations/",
    "check": "error"
  },
  "tasks": {
    "dev": "binx run --watch server.bx",
    "check": ["binx fmt --check", "binx test"]
  }
}
```

| Key | What it sets | Values | Default | Details |
|---|---|---|---|---|
| `name` | The project's name; for a package, the name it's imported by | lowercase letters, digits, `_` | required | [Packages](packages.md#binxjson) |
| `edition` | The language rules the code is written in | `"2027"` | `"2027"` | [Editions](language.md#editions) |
| `binx` | The oldest binx the project builds with: an older one stops with "this needs binx 0.2 or newer" before anything else | `">= 0.2"`, `">= 0.2.1"` | none (`binx init` writes the version it is) | [Packages](packages.md#binxjson) |
| `offline` | `true`: every command builds from what's here (`vendor/`, the shared store, `binx.lock`) and never reaches the network | `true`, `false` | `false` | [Building offline](packages.md#building-offline---offline) |
| `dependencies` | Packages: the name you `import` → where it comes from | `"github.com/acme/money@1.2.0"`, a URL, a branch, `"../folder"` | none | [Packages](packages.md#binxjson) |
| `replace` | Takes a package from somewhere else, for your project and every package that asks for it. A package's own `replace` is ignored | `{"github.com/acme/money": "../money"}`, or a repository with its version | none | [Your own copy of a package](packages.md#your-own-copy-of-a-package-replace) |
| `packages.wait_days` | How many days a new version waits before `binx add` and `binx update` take it. One you ask for by number, or that fixes a known security problem, doesn't wait | a whole number from `0` (no wait) to `365` | `7` | [New versions wait](packages.md#new-versions-wait) |
| `build.profile` | Which checks to turn off in your code, as another language's fast build does | `"safe"`, `"go"`, `"rust"`, `"c"` | `"safe"` | [Profiles](cli.md#profiles-another-languages-trade-offs) |
| `build.top` | Whether [`binx top`](cli.md#binx-top) can watch the built program | `true`, `false` | `true` (`false` in a [critical program](critical-mode.md)) | [`binx top`](cli.md#binx-top) |
| `build.allow_unchecked` | Packages whose own `@unchecked` settings apply (others' are ignored) | package names | none | [Safety](packages.md#safety) |
| `processes.memory` | The memory limit each process starts with (all but `main`) | `"256 MB"`, or `{"each": ...}` | none | [Memory limits](concurrency.md#memory-limits-a-runaway-process-is-stopped) |
| `tasks` | The project's commands, run with `binx task <name>`: one command, or a list run in order (`@name` runs another task) | `"binx test"`, `["binx fmt --check", "binx test"]` | none (`binx new` adds a few) | [`binx task`](cli.md#binx-task) |
| `processes.memory.together` | One limit the processes share (all but `main`) | a size, `"2 GB"` | none | [A limit they share](concurrency.md#a-limit-they-share-together) |
| `processes.cores` | How many CPU cores the whole program uses, `main` included (`BINX_WORKERS` decides for one run) | 1 to 256 | all | [How many cores](concurrency.md#how-many-cores-a-job-may-use) |
| `processes.free_at_once` | How many values are freed in one go when a big one is dropped; the rest waits until the other processes had their turn | 1 to 1,000,000,000 | `4096` | [Big values](memory.md#big-values-are-freed-little-by-little) |
| `processes.channels` | `"sized"`: every `channel()` in your code must have a size, so no queue can grow without end; one without is a build error at its line, and so is `channel_named`, which can't have one | `"sized"`, `"any"` | `"any"` | [Channels with a size](concurrency.md#channels-with-a-size-a-slow-reader-slows-the-writer) |
| `signatures` | How strict package signatures are | `"checked"`: a signer, once seen, can't change; `"required"`: every package signed; `"pinned"`: signed by a key listed in `signers` | `"checked"` | [Signed packages](packages.md#signed-packages) |
| `signers` | The keys allowed to sign each package, by fingerprint | `{"github.com/acme/money": ["SHA256:..."]}` | none: the first signer seen is recorded in binx.lock | [Signed packages](packages.md#signed-packages) |
| `sandbox` | What the operating system lets the program do, from its first line: the network or not, which folders it reads and writes, never starting other programs. Code that needs more is a build error at its `import` | `true` (nothing), `{"network": true, "read": [...], "write": [...], "temp": true, "unsupported": "warn"}` | none | [The sandbox](sandbox.md) |
| `critical` | Rules for [programs that can't fail](critical-mode.md): a loop, a wait or a queue without a limit, a check turned off, or C code is a build error that says what to write instead. Needs both memory limits, which then hold for `main` too, and a sandbox | `true`, `false` | `false` | [Critical mode](critical-mode.md) |
| `strict_network` | Strict network mode: the only servers the program may connect to. Anything else fails with `Forbidden`, whichever package asks | a list like `["https://api.stripe.com", "*.example.com", "https://api.example.com/v1/*", "db.example.com:5432"]`; `[]` or `true`: none | off: any server | [Strict network mode](sandbox.md#strict-network-mode) |
| `database` | What the SQL is compared with when it compiles, and what a mistake does. `false` turns it off | `{"schema": "db/schema.sql", "check": "error", "ignore": ["legacy_*"]}`; `check` is `"error"`, `"warn"` or `"off"` | `migrations/` when it's there, and `"error"` | [SQL checked when it compiles](databases.md#sql-checked-when-it-compiles) |
| `c` | [C code](c-libraries.md). In your project: whether packages may bring some, and whether it runs in [a program of its own](c-libraries.md#in-a-program-of-its-own-isolated). In the package (or project) that has the C: how it's built and called | `"forbidden"`, `"isolated"`, or `{"packages": "isolated", "libraries": ["z"], "defines": ["WIDTH=8"], "parallel": true}` | packages that `permissions` gives `"c"` may; one call at a time | [Using C libraries](c-libraries.md#settings) |
| `traps` | Fake variables and files that no honest code touches: one that is touched warns. `then`: `"warn"` or `"stop"` (the program); `every`: the seconds between two warnings about the same trap | `{"env": ["OLD_ADMIN_KEY"], "files": ["config/passwords.txt"], "then": "warn", "every": 60}`; up to 64 | none (`then`: `"warn"`, `every`: `60`) | [Traps](security-guide.md#8-set-traps) |
| `behaviour` | What happens when the program does something `binx.behaviour` doesn't list (a file next to `binx.json`, written by `binx test --record`) | `"warn"`, `"refuse"` (it fails), `"off"` | `"warn"`; without the file, nothing | [The behaviour list](security-guide.md#9-hold-it-to-what-it-does) |
| `permissions` | What each package may reach: the network, files, environment variables, other programs, C code. A package reaching more, or one the list doesn't name, is a build error at its `import` line | `{"postgres": ["network"], "money": []}`; kinds `"network"`, `"files"`, `"environment"`, `"programs"`, `"c"` | none: packages may reach nothing (`binx add` and `binx allow` write the list, `binx check --permissions` shows what each uses) | [Permissions](packages.md#permissions-what-a-package-can-reach) |

Sizes are written as text with their unit: `"512 KB"`, `"256 MB"`, `"2 GB"` (also `B`, `K`, `M`, `G`, with or without a space, in any case).

A name that BinX doesn't know stops the build, so that `"sanbox"` never leaves a program without its sandbox. These say something to a reader only, and BinX skips them: `"//"` (a note of your own), `$schema`, `authors`, `description`, `documentation`, `homepage`, `keywords`, `license`, `private`, `repository` and `version`.

### Profiles

| Profile | Copies | Integer overflow | List indexes | Time slices |
|---|---|---|---|---|
| `safe` (default) | Zig's `ReleaseSafe`, Erlang | stops with an error | checked | on |
| `go` | Go | wraps around | checked | on |
| `rust` | Rust's `--release` | wraps around | checked | off |
| `c` | C's `-O2` | wraps around | **not checked** | off |

Only your code changes: the standard library and packages keep every check. `@checked` on a function keeps it fully checked.

A profile copies **how the code is built**, not a speed: the instructions sent to the processor test the same things that language's compiler tests, and skip the same things. The speed still depends on the optimizer, the libraries and how the program is written, so BinX with `rust` is often level with Rust, but not by promise. See [what a profile promises](cli.md#what-a-profile-promises) and [when to use each](cli.md#profiles-another-languages-trade-offs).

`binx init` writes `"build": {"profile": "safe"}` into every new project's `binx.json`, so the setting is there to change.

## Command-line flags: one build

For `binx build`, `binx run` and `binx test`:

| Flag | What it does | Details |
|---|---|---|
| `--profile <name>` | A profile for this build: `safe`, `go`, `rust`, `c` (wins over `binx.json`) | [Profiles](cli.md#profiles-another-languages-trade-offs) |
| `--no-preempt` | No time slices: a process runs until it waits or finishes. For batch jobs, never servers | [Build](cli.md#binx-build) |
| `--unchecked` | No overflow or index checks in your code and packages (both). For experiments; prefer a profile or `@unchecked` | [Security](security.md#--unchecked-speed-in-exchange-for-safety) |
| `--like-c` | Experimental: `--unchecked --no-preempt`, plus C's overflow rules and fixed 8 MB stacks (called `--bare-metal` until December 2026; the old name now stops with an error that names this one) | [Which mode to use](cli.md#which-mode-to-use) |
| `--strict` | Every check on, ignoring `@unchecked` and the profile (audits; `binx test` uses it to compare) | [Build](cli.md#binx-build) |
| `--with-top` / `--no-top` | Whether `binx top` can watch the program (wins over `binx.json`) | [`binx top`](cli.md#binx-top) |
| `--offline` | Nothing from the network: packages from `vendor/` or the shared store, versions from `binx.lock`; missing ones are an error (every command) | [Building offline](packages.md#building-offline---offline) |
| `--sanitize <list>` | Build the C runtime so that it's checked while it runs, for testing: `address`, `owner`, `thread`, `undefined` (`run`, `test`, `build`; this computer only) | [Sanitizers](testing.md#sanitizers-checking-the-c-runtime) |
| `--system-libc` | Linux: use the system's C library instead of building one in (smaller, but not for Alpine or `scratch`) | [Deploying](deploying.md) |

For `binx build` only:

| Flag | What it does |
|---|---|
| `-o <path>` | Where to write the program (its folder is created) |
| `--emit-asm` | Also write the generated assembly (`.s`) and LLVM code (`.ll`) |

For `binx test` only:

| Flag | What it does | Details |
|---|---|---|
| `--filter <text>` | Only tests or files whose name contains the text | [`binx test`](cli.md#binx-test) |
| `--timeout <time>` | Stop a test after this long, like `30s` or `2m` (default 10 seconds; a plain number is seconds) | |
| `--memory <size>` | Stop a test that takes more memory than this, like `"4 GB"`, or `none`. From the start: a quarter of the machine's, and half for all the tests that run at once | [How it works](testing.md#how-it-works) |
| `--coverage` | Report which lines of your code the tests ran | [Testing](testing.md) |
| `--min <percent>` | Fail when coverage is below this | |
| `--no-compare` | With a speed setting, skip the run with every check on (a deliberate risk: a warning box says so) | [`binx test`](cli.md#binx-test) |
| `--seeds <n>` | Run each test under seeds 1 to n, which decide the order processes run in, and name the seed of the first failure | [Races](testing.md#races---seeds-and---seed) |
| `--seed <n>` | Run under one seed: the same order every time, on a virtual clock | [Races](testing.md#races---seeds-and---seed) |
| `--faults <list>` | With a seed: make the simulated network fail on purpose: `all`, or a list of delay, split, reset, refuse, stall, each with an optional `:percent` | [Network failures](network-faults.md#the-faults) |
| `--net sim` or `real` | With a seed: the simulated network (the default) or the real one | [Network failures](network-faults.md#whats-simulated-and-what-stays-real) |

Other commands:

| Command and flag | What it does |
|---|---|
| `binx check --fix [--yes]` | Show how to remove unused code, and apply it (`--yes`: without asking) |
| `binx check --critical` | What [critical mode](critical-mode.md) would refuse, and what to write instead; exits 1 when there's something |
| `binx check --failures [--strict] [--since <rev>]` | Where every failure goes; `--strict` exits 1 if something can stop the program; `--since` shows what's new since a git revision |
| `binx fmt --check` | Show what formatting would change, and exit 1 if anything would |
| `binx upgrade [--fix] [--yes]` | What moving to the newest edition changes (today: names that use a reserved word), and make the changes |
| `binx self-update [--check]` | Install the newest binx (`--check`: only say whether there is one) |
| `binx new [none\|web\|cli\|lib] <name>` | A new project in its own folder (without a kind, it asks which); `--list` shows the templates |
| `binx run --watch <file.bx>` | Rebuild and restart on every save; a mistake keeps the last good version running |
| `binx bench [files] [--filter text] [--no-save]` | Time every `bench_...` function and compare with the last run; speed flags time that build |
| `binx outdated` | Packages with newer versions: the same major version (`binx update` gives it) and a newer major version |
| `binx deps` / `binx why <package>` | The project's packages as a tree / every chain that brings one in |
| `binx build --target linux-x86_64 <file.bx>` | Build for another system: a Linux server's program from your Mac ([deploying](deploying.md#building-on-your-mac-for-a-linux-server---target)) |
| `binx audit` | The project's packages with known security problems; exits with 1 when it finds one ([`binx audit`](cli.md#binx-audit)) |
| `binx task [name] [args]` | Runs one of the project's tasks from `binx.json` (`binx task deploy`); without a name, lists them ([`binx task`](cli.md#binx-task)) |
| `binx toolchain list` / `add <target>` / `remove <target>` | The kits `--target` downloads: which are ready, download now (CI, offline), delete |
| `binx profile [--no-open] [--pprof <file>] <file.bx> [args]` | Where the time and memory go: a summary and a flame graph in the browser; `--pprof` also writes it for `go tool pprof`, Pyroscope and Grafana |
| `binx repl` | Type BinX and see the results at once (`:show`, `:reset`, `:help`, `:quit`) |
| `binx explain <error message>` | An error explained: a program that causes it, what binx prints, the fix (`--list`: every error) |
| `binx report [--info] [program]` | Open a bug report with your setup filled in (`--info`: print it; a program: how it was built) |
| `binx protoc <file.proto>... [-I <folder>] [-o <folder>] [--full-names]` | BinX code from Protocol Buffers files, for every file they import too; `-I` (or `--include`) where imports are found, `-o` (or `--out`) where the code goes, `--full-names` to name modules after their file's whole path ([Protocol Buffers](protobuf.md#binx-protoc)) |
| `binx tags [<name>...] [--json] [--all] [--in <folder>]` | List the code marked `#[Tag(...)]`: every tag, or each place with all the names given; `--json` for tools, `--all` also reads downloaded packages, `--in` another folder ([`binx tags`](cli.md#binx-tags)) |
| `binx top [<pid>] [--process ID] [--once] [--all] [--json]` | Watch a running program: what changed, what crashed, its processes; `--once` prints one snapshot, `--all` lists every process, `--process ID` shows the functions one process is in, `--json` is for scripts ([`binx top`](cli.md#binx-top)) |
| `binx skills install [--project \| --dir <folder>]` | Where to install the skills for AI assistants ([AI assistants](ai-assistants.md)) |
| `binx add [--exact] <repo>[@version] [--as <name>]` | Add a package, under another name with `--as`; `--exact` adds one whose name [looks like a known package's](packages.md#names-that-look-alike) |

## Settings on a function: one function

The full reference for settings (`@inline`, `@unchecked`...) and attributes (`#[Sensitive]`), with their rules: [Settings and attributes](attributes.md).

Written on the line before `fn`:

```
@unchecked(overflow)
fn checksum(data: Bytes) -> Int {
  var sum = 0
  for i in 0..data.len() {
    sum = sum * 31 + data.byte(i)
  }
  sum
}
```

| Setting | What it does |
|---|---|
| `@unchecked(overflow)` | Integer `+ - *` wrap around here instead of stopping |
| `@unchecked(bounds)` | List indexes and byte positions aren't checked here |
| `@unchecked` | Both |
| `@checked` | Every check on here, whatever the profile turns off elsewhere |
| `@inline` | Copy the function into each place that calls it |
| `@noinline` | Never do that |
| `@ignorable` | A call may leave its answer unused |
| `@endless` | Its one `while true` is the work a [critical program](critical-mode.md#the-one-loop-that-never-ends-endless) does until it's turned off |
| `@sql(name)`, `@html(name)`, `@code(name)` | The parameter `name` takes only text the program wrote itself ([Text that is code](attributes.md#text-that-is-code)) |
| `@values(params, postgres)`, `@fills(blocks)` | For a [database driver](databases.md#writing-a-driver): values inside the SQL, and rows that fill a type |
| `@trusted`, `@trusted(sql)`, `@trusted(html)`, `@trusted(code)` | The function's answer counts as such text |
| `@cold` | The function rarely runs (an error path) |

And one operation at a time: `a +% b`, `a -% b`, `a *% b` wrap around on purpose, for hashes and checksums.

Details: [Settings on a function](language.md#settings-on-a-function-inline-unchecked-) and [wrapping operators](language.md).

## In the code, at run time

| What | How | Details |
|---|---|---|
| A process's memory limit | `process.limit_memory("256 MB")`: this process and the ones it starts afterwards | [Memory limits](concurrency.md#memory-limits-a-runaway-process-is-stopped) |
| A limit processes share | `process.share_memory("2 GB")` | [A limit they share](concurrency.md#a-limit-they-share-together) |
| How many cores a job may use | `process.share_cores(4)` | [How many cores](concurrency.md#how-many-cores-a-job-may-use) |
| How many messages a channel holds | `channel(1000)`: a sender waits while it's full (default: no limit) | [Channels with a size](concurrency.md#channels-with-a-size-a-slow-reader-slows-the-writer) |
| How long to wait | `ch.receive_within(ms)`, `p.wait_within(ms)`, `conn.read_within(ms)` | [Time limits](concurrency.md#time-limits-dont-wait-forever) |
| Restarting what crashes | `process.supervise([...])`: up to 5 restarts within 10 seconds; `process.supervise_with([...], 20, 60)`: your own limit | [Supervisors](concurrency.md#supervisors-restart-what-crashes) |
| What a failure ends the program with | `fn main() -> !`: an exit code for each failure kind | [Failing main](language.md#fn-main----let-the-program-fail-cleanly) |

## Environment variables

For a compiled program, where it runs:

| Variable | What it sets |
|---|---|
| `NO_COLOR=1` | No colors in what `binx` says (with any value but an empty one). `TERM=dumb`, a terminal that has none, does the same |
| `BINX_WORKERS=N` | Worker threads that run processes (1 to 256; default: `"cores"` in `binx.json`, else one per CPU core) |
| `BINX_SEED=N` | Run with processes in an order chosen by the seed, on a virtual clock and a simulated network, to replay a race ([details](testing.md#races---seeds-and---seed)) |
| `BINX_FAULTS=list` | With `BINX_SEED`: the faults the simulated network injects (`all`, `none`, or `split,reset:10`) ([details](network-faults.md#the-faults)) |
| `BINX_NET=sim` or `real` | With `BINX_SEED`: the simulated network (the default) or the real one ([details](network-faults.md#outside-binx-test)) |
| `BINX_SANDBOX_CHECK=1` | A built program tries what its sandbox should stop (the network, files outside its folders, starting a process), says what happened to each, and exits without running `main` ([details](sandbox.md#proving-it-holds-binx_sandbox_check)) |
| `BINX_SYSTEM_MALLOC=1` | Use the system's `malloc` (slower; for memory tools like `leaks`) |
| `BINX_PROFILE=path` | Sample where the program spends its time and memory, written to `path` at exit (what `binx profile` sets; use `binx profile` rather than this) |
| `BINX_DUMP_DEPTH=N` | How many values inside one another `dump` and `dd` show before `...` (1 to 1000; default 100) ([details](language.md#debugging-with-dump-and-dd)) |
| `BINX_TLS_GROUPS=list` | The key exchanges TLS offers and accepts, in your order: `X25519MLKEM768`, `X25519`, `P-256` and `P-384`, with commas between them (default: all of them, in this order) ([details](stdlib.md#quantum-computers)) |
| `SSL_CERT_FILE`, `SSL_CERT_DIR` | Which certificate authorities HTTPS trusts, instead of the system's. One that can't be read is an error ([TLS](stdlib.md)) |
| `TMPDIR` | The folder for temporary files, `$TMP` in [`binx.behaviour`](security-guide.md#9-hold-it-to-what-it-does) (default `/tmp`). `binx` builds there too, and removes its folder at the end; one that a stopped build left (Ctrl-C, a computer that went down) goes a day later, with your next build |
| `TZ=America/Montreal` | The zone `time.zone("Local")` gives (default: the computer's, from `/etc/localtime`) |
| `ZONEINFO=path` | A folder of time zone files, looked in first (for a container without `/usr/share/zoneinfo`) |

For the compiler:

| Variable | What it sets |
|---|---|
| `BINX_HOME=path` | Where packages, the compiled runtime, the update check, the last `binx bench` results and `binx profile`'s flame graphs are kept (default `~/.binx`) |
| `CC=path` | The C compiler for the runtime and linking, instead of `cc` (as for make and cargo) |
| `BINX_CLANG=path` | Which clang compiles the number-crunching code (and, with `--target`, everything) |
| `BINX_OFFLINE=1` | `--offline` for every command: nothing is downloaded |
| `BINX_GUARD=number` | Set by [`binx guard`](stuck-work.md#binx-guard-the-watcher-outside) for the program it starts: where the signs of life go. Not for you to set |
| `BINX_STILL_AFTER=seconds` | When a long download, build or test first says what it waits for (10 by default, `0`: never) |
| `BINX_KITS=yes` / `BINX_KITS=no` | `--target` downloads a missing kit without asking (CI) / never downloads |
| `BINX_KITS_URL=url-or-folder` | Where kits are downloaded from: a mirror, or a folder of kit files (offline computers) |
| `BINX_KITS_SUMS=path` | A `SHA256SUMS` file to check kits against instead of the checksums inside BinX, for kits you build yourself with `kits/build.sh` |
| `BINX_ADVISORIES_URL=url-or-file` | Where `binx audit` reads the advisories list: a mirror's address, or a file. Default: `advisories.json` in binx-packages/packages |
| `BINX_SEEN_URL=url-or-file` | Where `binx add`, `binx update` and `binx outdated` read when each package version was first seen (see [New versions wait](packages.md#new-versions-wait)): a mirror's address, or a file. Default: `seen.json` in binx-packages/packages |
| `PATH` | `binx task` runs commands with binx's own folder first on it, so `binx` in a task is the binx running it. Tasks also get `BINX_TASK`, the running task's name |
| `BINX_LLD=path` | A linker of your own (`ld.lld`) for `--target`, instead of the kit's |
| `BINX_LLVM=0` | Compile everything with BinX's own back end, without LLVM |
| `BINX_NO_UPDATE_CHECK=1` / `BINX_UPDATE_CHECK=1` | Never / always show the "newer version" note |
| `BINX_NO_AUTO_UPDATE=1` | Small new versions don't [install themselves](cli.md#small-versions-install-themselves) |
| `BINX_RELEASES_URL=url` | Where `self-update` looks for releases (a company mirror) |
| `BINX_IR_FILE=path` | For compiler work: link this LLVM file instead of the generated one |
| `BINX_RUNTIME_COVERAGE=1` | For compiler work (`ci/coverage.sh`): build programs with a runtime that counts which of its C lines run, to measure the runtime's test coverage. Needs clang (macOS) |
| `BINX_STD_COVERAGE=folder` | For compiler work (`ci/std-coverage.sh`): programs count which lines of the standard library they run, in files of that folder |
| `BINX_STD_COVERAGE_ALL=1` | For the same work: a program may import modules that it doesn't use, so one that imports them all can say which lines there are |
| `BINX_RUNTIME_PROFILE=path` | With `BINX_RUNTIME_COVERAGE`: where those programs write the counters (clang's `%m`, `%p` patterns work) |
| `ZONEINFO=path` | Where editors (`binx lsp`) find the time zone names they complete and check, as programs do |
| `SSH_CONNECTION`, `SSH_TTY`, `DISPLAY`, `WAYLAND_DISPLAY` | Read by `binx report` to tell whether a browser can open here: over SSH, or on Linux with no screen, it prints the issue's link instead ([`binx report`](cli.md#binx-report)) |

Details: [Environment variables](cli.md#environment-variables-for-the-compiler).

## Not configurable yet

Things you might expect to set, and where they stand on the [roadmap](roadmap.md):

- **Targeting this exact processor** (`-march=native`) and **optimizing from a real run** (PGO): planned.
- **Cross-compiling to Windows**, and to boards without an operating system: planned (Linux on ARM and Intel already works: `--target`).
- **Stack size per process**: grows by itself (fixed at 8 MB with `--like-c`).
