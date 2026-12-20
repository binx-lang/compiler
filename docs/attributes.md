# Settings and attributes

Some things about a function or a type can't be said in its code: "build this function without overflow checks", "never show this field in a log". BinX writes them on the line above, in one of two forms, and the rule of thumb is simple:

> **`@` changes how the compiler builds the code** (speed hints, which checks the processor runs). **`#[...]` changes what the code does** (how a value behaves, wherever it goes).

Every new setting or attribute follows this rule, so the sign alone tells you which kind you're reading.

| | `@setting` | `#[Attribute]` |
|---|---|---|
| Goes above | a function or a method | a type or one of its fields |
| What it changes | **how the function is built**: speed hints, which checks run | **what BinX does with the value**: hide it from logs and dumps |
| Changes what the program computes? | No (except `@unchecked`, which can turn a stop into a wrong number) | No |
| Written like | `@inline`, `@unchecked(overflow)` | `#[Sensitive]` |
| Like in other languages | Rust's `#[inline]`, Zig's `@setRuntimeSafety`, C's `__attribute__((cold))` | PHP's `#[SensitiveParameter]`, Java's annotations, C#'s attributes |

```
@unchecked(overflow)
fn checksum(data: Bytes) -> Int {
  var sum = 0
  for i in 0..data.len() {
    sum = sum * 31 + data.byte(i)
  }
  sum
}

type Login {
  user: String

  #[Sensitive]
  password: String
}
```

Both are checked like the rest of the code: a name BinX doesn't know, one in the wrong place, one written twice or two that contradict each other are errors, with a message that says what to write. Nothing is silently ignored, so a typo like `@inlin` can't leave you believing a function is tuned.

Why two forms: a setting talks to the **compiler** about one function, and some settings give up safety, so they stand out with their own sign, are listed on every build, and can be turned back on all at once (`--strict`). An attribute describes **data**, travels with the value wherever it goes, and is the form other languages use for that.

## Contents

- [Settings on a function: `@`](#settings-on-a-function-)
  - [Every setting](#every-setting)
  - [Rules](#rules-for-settings)
  - [Settings and safety](#settings-and-safety)
  - [The same in other languages](#the-same-in-other-languages)
- [Attributes on types and fields: `#[...]`](#attributes-on-types-and-fields-)
  - [`#[Sensitive]`](#sensitive)
  - [Rules](#rules-for-attributes)
- [Test markers: `// test-panic:`](#test-markers--test-panic)
- [Coming later](#coming-later)

## Settings on a function: `@`

A line starting with `@`, right above `fn` (or `private fn`, or a method inside a type), changes how that one function is compiled, and nothing else:

```
@inline
fn packed_digit(x: Int) -> Int {
  (x >> 4) * 10 + (x & 15)
}

@cold
fn report_bad_record(n: Int) {
  print("record {n} is damaged: skipped")
}
```

Several settings go one per line:

```
@inline
@unchecked(overflow)
private fn mix(h: Int, b: Int) -> Int {
  (h ^ b) * 1099511628211
}
```

### Every setting

| Setting | What it does | Safety given up |
|---|---|---|
| `@inline` | Asks to copy the function into every place that calls it: no call cost, and checks often fold away there | none |
| `@noinline` | Asks never to do that: keeps a rarely used function from bloating a hot loop | none |
| `@cold` | Says the function rarely runs (an error path), so the code around its calls is laid out for the usual case | none |
| `@unchecked(overflow)` | Integer `+ - *`, negation and `/` aren't checked: an overflow wraps around instead of stopping the program, and a shift count is taken modulo 64. Division by zero still stops. As in Rust's release builds and C | a wrong number instead of a stop |
| `@unchecked(bounds)` | List indexes and byte positions aren't checked. As in C | a bad index reads or writes outside the list |
| `@unchecked` | Both of the above (also written `@unchecked(overflow, bounds)`) | both |
| `@checked` | Every check on in this function, whatever the [profile](cli.md#profiles-another-languages-trade-offs) turns off elsewhere: for code that handles money or input from outside | none: it adds safety |

When to use which, measured on BinX's own benchmarks: [Fine-tuning](cli.md#fine-tuning-what-other-languages-offer-and-binx-equivalents). In short: none of them until a measurement (`binx bench`, `binx profile`) points at one function, and then only on that function.

`@inline`, `@noinline` and `@cold` are hints for where the function is compiled by LLVM (number-crunching code and hot loops); elsewhere they change nothing. BinX already inlines small helpers by itself.

### Rules for settings

- A setting goes on its own line, right above the function. On anything else (a `type`, a `let`) it's an error: "a setting like `@inline` goes right before a function".
- Unknown names and arguments are errors: `@fast` ("there is no setting `@fast`", with the list), `@inline(always)` ("`@inline` takes nothing in parentheses"), `@unchecked(speed)`.
- Each setting once: `@unchecked(overflow)` and `@unchecked(bounds)` on the same function is an error; write `@unchecked(overflow, bounds)`.
- Contradictions are errors: `@inline` with `@noinline`, `@checked` with `@unchecked`.
- `binx fmt` keeps them as written. Every error is in [Error messages](errors.md).

### Settings and safety

`@unchecked` is the only setting that can change what a program computes, so it can never hide:

- **Every setting is printed** by `binx build`, `run`, `test` and `check`, with where it's written, and that can't be turned off:
  ```
  settings:
    @unchecked(overflow) on `checksum` (src/hash.bx:12)
  ```
- **`--strict` turns every `@unchecked` back on**, for tests and security audits.
- **`binx test` runs code with `@unchecked` twice**, once with every check on, and fails a test whose result differs: a test that passes only because a check is off is caught. See [`binx test`](cli.md#binx-test).
- **A package's `@unchecked` is ignored** unless your `binx.json` allows that package by name, so a dependency can't quietly turn off your program's checks: `"build": {"allow_unchecked": ["cobol"]}`.
- For the whole program, a [profile](cli.md#profiles-another-languages-trade-offs) (`"build": {"profile": "rust"}`) turns off what another language's fast build turns off, and `@checked` keeps one function fully checked. [Every setting](settings.md) lists everything else you can change, function by function or for the whole program.

### The same in other languages

| BinX | Rust | C / C++ | Zig | Go |
|---|---|---|---|---|
| `@inline` | `#[inline]` | `inline`, `__attribute__((always_inline))` | `inline fn` | (automatic) |
| `@noinline` | `#[inline(never)]` | `__attribute__((noinline))` | `@call(.never_inline, ...)` | `//go:noinline` |
| `@cold` | `#[cold]` | `__attribute__((cold))` | `@branchHint(.cold)` | — |
| `@unchecked(overflow)` | wrapping arithmetic, release builds | the default | `+%`, `ReleaseFast` | the default |
| `@unchecked(bounds)` | `get_unchecked` in `unsafe` | the default | `@setRuntimeSafety(false)` | `-gcflags=-B` (whole program) |
| `@checked` | `overflow-checks = true` | `-ftrapv` (whole program) | `@setRuntimeSafety(true)` | — |

## Attributes on types and fields: `#[...]`

An attribute is a name between `#[` and `]` on its own line, above the type or field it describes. It travels with the value: wherever the value goes, BinX applies it.

### `#[Sensitive]`

Marks a secret (a password, an API key, a card number), like PHP's `#[SensitiveParameter]`. It's written `[hidden]` everywhere BinX writes a value for you:

```binx
import json

type Login {
  user: String

  #[Sensitive]
  password: String
}

fn main() {
  let login = Login("ana", "s3cret")
  print(json.encode(login))
  print(login.password.len())
}
// prints:
// {"user":"ana","password":"[hidden]"}
// 6
```

- **Hidden in** `json.encode` and every value passed as `Json` (log lines, span attributes in the [`observe` package](https://github.com/binx-packages/observe), `http.json` responses, request bodies), and in `dump` and `dd`.
- **Not hidden from your code:** `login.password` is the password, and `json.decode` fills the field as usual.
- **On a whole type**, it hides every field and every field that holds it: `#[Sensitive]` above `type ApiKey`.
- **Sending a secret on purpose:** `json.encode_with_secrets(value)`, a long name that stands out in a code review.

The full story: [Hiding secrets](language.md#hiding-secrets-sensitive).

### Rules for attributes

- On its own line, above a `type` or a field. On a function, a method or an `enum` it's an error that says where it goes.
- `#[Sensitive]` is the only attribute today. Any other name is an error (`#[SensitiveParameter]` and `#[sensitive]` get "write it `#[Sensitive]`"), so code written today can't mean something else when more arrive.
- Each attribute once per field or type.
- `binx fmt` keeps them as written. `#[` can never start a comment, so it was reserved for attributes from the start.

## Test markers: `// test-panic:`

One marker lives in a comment, because it's an instruction to `binx test` rather than to the compiler: a test that **must stop** with a given message.

```
// test-panic: the index is 5, but the list has 2 items
fn test_reading_past_the_end() {
  let cities = ["Montreal", "Quebec"]
  print(cities[5])
}
```

The test passes only if it stops with a panic whose message contains that text; it fails if it finishes normally or stops with another message. The comment goes on the line right above `fn`. See [Testing that code stops](testing.md#testing-that-code-stops--test-panic).

## Coming later

Planned, on the [roadmap](roadmap.md):

- **Attributes a package reads** (roadmap item 76): validation rules on fields (`#[Email]`, `#[Min(18)]`), routes on web handlers, column names for a database package, read when the program is compiled, so they cost nothing at run time. Until then, these names are errors.

Nothing here will change the meaning of code that compiles today: new settings and attributes are new names, and an unknown name is already an error.
