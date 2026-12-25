# The promise: your code keeps working

Updating BinX must never be a project of its own. So BinX makes one promise, and builds its rules around it:

> **Code that compiles today compiles with every future BinX, and does the same thing. When a change would break code, it waits for a new edition, and only enters if `binx upgrade --fix` can change your code for you.**

It starts with the first release, 0.1.0 (January 2027). Until then the language is still moving, and the [changelog](../CHANGELOG.md) says what changed.

## What it covers

| What | The promise |
|---|---|
| The language | Every program that compiles in an edition keeps compiling in that edition, whatever the version of the compiler |
| What it does | The same results. A function, a failure kind or a check keeps its meaning |
| The standard library | No public function, type, field or constant is removed or changes its types |
| `binx.json`, and the commands with their options | The ones you use keep working |
| Packages | A package written in an older edition works in a project on a newer one, and the other way around |

## How it's kept

**New things never break old ones.** A new function, a new type or a new option can come with any version. A type can get a new field, at its end and with a default: `http.Response(200, "saved")` still builds one.

**What would break code waits for a new [edition](language.md#editions).** A new keyword, a stricter rule, an operator that means something else: they're collected and released together, every few years. Your project stays on its edition until you move it.

**No breaking change without an automatic fix.** This is the rule that decides what may enter an edition:

1. `binx upgrade --fix` rewrites the code by itself.
2. A test holds an old program, and the same program after the rewrite: both compile, and both print the same thing.
3. If a change can't be made automatically, it doesn't enter. We look for another way to do it.

**The standard library is locked by a test.** Every public function, type, field and constant is written down, one per line, in [`tests/std_api.txt`](https://github.com/binx-lang/compiler/blob/main/tests/std_api.txt). If one disappears or changes, BinX's own tests fail, and the change can't be merged.

**Every example is a test.** Hundreds of programs run on every change to BinX, on macOS and Linux, and must print exactly what they printed before.

## Moving to a new edition

```sh
binx upgrade          # what would change in your code, and why; changes nothing
binx upgrade --fix    # shows the changes, asks, and makes them
```

It checks that everything that compiled still does before it writes anything ([how it works](cli.md#binx-upgrade)). There's no deadline: an edition is never switched off.

An example, from the words BinX [reserves](language.md#reserved-words) for later. Code pasted from elsewhere that names a function `where`:

```
- fn where(text: String, word: String) -> Int {
+ fn where_(text: String, word: String) -> Int {
```

## What it doesn't cover

We'd rather say it here than surprise you:

- **Security holes.** If keeping a behaviour keeps programs open to attack, it's fixed in every edition, and the changelog says so first.
- **Bugs.** Code that relied on a wrong result, or on code the specification says is an error, can change.
- **What was never promised:** the exact words of error messages, how fast something is, the order in which processes run, or how often `sort_by` calls your function.
- **`@unchecked` code** that breaks the rule it switched off.
- **Packages** by other people: each has its own versions, and [`binx update`](packages.md) never takes a new major version by itself.

## How others do it

Go promises that Go 1 programs keep compiling. Rust adds editions, with `cargo fix` for most changes. BinX takes both, and goes one step further: a change that can't be fixed automatically doesn't enter.
