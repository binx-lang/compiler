---
name: binx
description: Write, fix, review and explain BinX code (.bx files), the compiled language with curly braces, no semicolons, no null, and lightweight processes. Use whenever a task touches .bx files, binx.json, or the binx command (build, run, check, test, fmt), or when someone asks for a program "in BinX".
---

# Writing BinX

BinX compiles to a single native executable. It checks types before the program runs, has no null and no exceptions, and runs millions of lightweight processes that share nothing. The compiler's messages are precise and almost always say exactly what to write instead: **read them and follow them.**

## How to work

1. Write the code.
2. Check it: `binx check app.bx` (or the `check` tool of the BinX MCP server, `binx mcp`). It type-checks without building. Fix every error, using the `help:` line it prints; when that isn't enough, `binx explain "<the error message>"` shows a program with the same error and its fix.
3. Format it: `binx fmt app.bx`.
4. Run it: `binx run app.bx`. Test it: `binx test` (files ending in `_test.bx`, functions named `test_...`).
5. Before you claim something works, run it. To try one expression or method quickly, pipe lines into `binx repl` (it prints each expression's value). To find what's slow, `binx profile --no-open app.bx` prints the functions with the most time and memory (read the summary; the flame graph is for people); `--pprof cpu.pb` also writes it for `go tool pprof` and Pyroscope. To see what a running program does (what crashed and on which line, which functions hold the memory, what grew in the last 30 minutes), `binx top --json PID`. To measure speed, write `fn bench_...() -> Int` (return a result of the work) and run `binx bench`; compare `binx bench` with `binx bench --unchecked` before recommending a speed flag. Don't start `binx run --watch` yourself: it never ends on its own; it's for people editing by hand. Don't guess at a standard-library function: check `references/stdlib.md`, or ask the compiler (an unknown method lists the ones that exist).

**Write code that breathes.** GitHub shows `.bx` files without colors, so layout carries the reading:

- a blank line between blocks (setup, a loop, the result), and between functions;
- in a long file, a section heading (`// ======== the pool`) and a table of contents at the top;
- a comment above each function that isn't obvious from its name, saying what it gives and when it fails;
- **`//` for comments, never `#`**: `#` is kept for attributes (`#[...]`), and a comment shouldn't look like one;
- **`/* */` for a long explanation** (a file's header, a note of several paragraphs, an example inside a comment), **`//` for a short note** (a line or a few, above a function or inside code). Editor hovers show both.

`binx check --fix` removes unused variables and imports after showing the change. `binx check --failures` lists, per function, what can fail and where each failure is handled.

## Read this first: the mistakes AI assistants make most

1. **Type fields go one per line:** write `type User {`, then `id: Int` and `name: String` each on its own line, then `}`. Commas work too (`type User { id: Int, name: String }`), but one per line is the BinX style, and `binx fmt` writes it that way.
2. **Web servers use `http.routes()`** (see "A web server" below): don't match on `req.path` or split a query string by hand. A route's function may return `http.Response!`: a `NotFound` becomes a 404, `Invalid` a 422, and so on. `http.serve(port, f)` alone takes a function that can't fail: `http.answer(show(req))`.
3. **A program starts at `fn main()`, and nothing is shown unless you `print` it.** An answer nobody uses is an error: use it, or write `let _ = f()`.
4. **No `$`, no `;`, no `null`, no exceptions, no classes.** `let` can't change, `var` can; optionals are `T?` read with `??` or `match`; failures are `T!` values.
5. **Built-in methods are few: these are all of them.** Don't reach for others (no `reduce`, `any` or `each` on lists: write the loop). Standard modules: `references/stdlib.md`.

   | Type | All of its methods |
   |---|---|
   | `List[T]` | `len`, `push`, `join`, `contains`, `find` (gives `Int?`), `first`, `last` (give `T?`), `slice(a, b)`, `map(fn(x) => x.city)`, `filter(fn(x) => x.open)` (new lists; if the function can fail, so can the call); changing a `var`: `append(list)`, `sort`, `sort_by(fn(x) => x.name)`, `sort_with(fn(a, b) => a.price < b.price)`, `reverse`, `pop` (gives `T?`), `insert(i, v)`, `remove_at(i)`, `truncate(n)` |
   | `List[Byte]` | one byte per item (pixels, data to send): items read as `Int`, storing one outside 0 to 255 stops the program (`n & 255` keeps the lowest 8 bits). All of `List`'s, `append` takes `Bytes` too, and `to_bytes()`; `b.to_list()` makes one from `Bytes`. Whole numbers as bytes: `out.push_int32_be(n)` at the end, `out.set_int32_be(at, n)` over bytes that are there (also `int16`/`int64`, `_le`) |
   | `Map[K, V]` | `len`, `has`, `remove`, `keys`, `values`; `m[k]` gives `V?` |
   | `String` | `len` (bytes), `byte`, `contains`, `starts_with`, `ends_with`, `find` (gives `Int?`; `find(t, from)` begins at byte `from`), `find_last`, `find_any(["<", "&"])` (where the first of several begins), `find_any_ignoring_case`, `replace`, `repeat(n)`, `pad_left(n, "0")`, `pad_right(n, " ")` (to `n` characters), `slice`, `split`, `trim`, `trim_start`, `trim_end`, `upper`, `lower`, `to_int`, `to_float`, `to_decimal` (each gives `T?`), `to_bytes` |
   | `Int` | `to_float`, `to_decimal` (no `abs`, `min` or `max`: `n < 0 ? -n : n`) |
   | `Float` | `abs`, `ceil`, `floor`, `round`, `trunc`, `sqrt`, `min`, `max`, `multiply_add` (`x * y + z` rounded once, quicker in long loops), `fixed`, `is_nan`, `to_int`, `to_decimal` |
   | `Decimal` | `round(n)`, `round_even(n)`, `trunc(n)`, `floor(n)`, `ceil(n)`, `abs`, `places`, `to_float`, `to_int` |
   | `Bytes` | `len`, `byte`, `slice`, `records`, `find` (also `find(b, from)`), `find_last`, `find_any`, `to_string` (gives `String?`), `to_string_lossy` (always a `String`, with `�` for what isn't UTF-8), `to_list`, `hex`, `int16_be`/`int32_be`/`int64_be`, `uint16_be`/`uint32_be`, and the same ending in `_le` |
   | `Channel[T]` | `send`, `send_within(x, ms)` (gives `Bool`), `receive`, `receive_within(ms)`, `close` |
6. **Strings interpolate with `"{expr}"`;** `"a" + 5` and `5.to_string()` are errors: write `"{n}"`.
7. **Never guess a package's functions.** Official packages (`cache`, `limit`, `postgres`, `mail`...) have names of their own, not those of another language's library. Read `https://binx-lang.org/llms-packages/NAME.txt` (all of them in short: `https://binx-lang.org/llms-packages.txt`), or the package's README; without either, say that the names are a guess.
8. **Settings of a request go before it's sent:** `http.with_headers({"Accept": "text/csv"}).get(url)`. What comes back is the answer: `answer.body`, `answer.code`, `answer.header_of("etag")`, and `let order: Order = json.decode(answer.body)`.
9. **After `=>` comes one value:** `fn(x: Int) => x * 2`. For several lines, take the `=>` away and keep the rest: `fn(x) { ... }`, whose last line is the answer (no types needed where a function is expected).
10. **Check before you answer:** `binx check file.bx`. Every error has a `help:` line saying exactly what to write.

## Syntax at a glance

- **Keywords** (never names): and, break, continue, else, enum, extern, false, fn, for, if, import, in, let, match, none, not, or, return, spawn, true, type, var, while.
- **Words with a meaning in context:** self, private, extend, export, interface, implements, some, ok, err, catch. **Built-in functions:** print, channel, channel_named, assert, assert_eq, panic, error, dump, dd.
- **Refused:** null and nil (BinX has no null). **Reserved for later** (can't be names): as, const, defer, impl, is, macro, pub, select, trait, unsafe, where, yield. **Not in BinX, on purpose:** class, try, throw, async, await, goto, `;`, `$`, `===`.
- **Operators:** `+ - * / %` (integers divide whole), `== != < > <= >=` (numbers and text; text goes byte by byte, capitals first; `==` also compares lists, Maps, types and enums, but not a `T?`), `and or not`, `+= -= *= /= %=`, `++` and `--` as statements (`n++`), `??` (default for a missing value), `cond ? a : b` (spaces around `?`), `0..n` (n left out), `"{expr}"` inside strings.
- **Comments:** `//` and `/* */`. `#` starts an attribute like `#[Sensitive]`; `@inline` above a function is a compiler setting.
- **Tests:** in a file named `*_test.bx`, functions named `test_...`, with `assert_eq(a, b)` (whole lists, types and optionals too: `assert_eq(xs.first(), 5)`, `assert_eq(find(7), none)`) and `assert(cond)`; one that calls failing functions is `fn test_x() -> ! { ... }`. Run them with `binx test`.

Every construct in one program (it compiles and runs; each comment shows what it prints):

```binx
/*
  tour.bx: every piece of BinX syntax in one program that compiles and runs.
*/

import json

// ================================================================ values

let TAX_RATE = 14975                       // top level: only constants, `let NAME = value`

// A type: fields one per line, defaults with `=`, then methods.
type Order {
  id: Int
  city: String = "Montreal"
  cents: List[Int] = []

  // A method reads `self`.
  fn total(self) -> Int {
    var sum = 0
    for c in self.cents {
      sum += c
    }
    sum + (sum * TAX_RATE + 50000) / 100000
  }

  // A `var fn` changes the value it's called on.
  var fn add(self, c: Int) {
    self.cents.push(c)
  }
}

// An enum: cases may carry values. Case names are shared by the whole file.
enum Payment {
  Cash
  Card(last4: String)
}

type Receipt {
  id: Int
  total: Int
}

// ================================================================ functions

// `match` on an enum must cover every case; it gives a value.
fn describe(p: Payment) -> String {
  match p {
    Cash -> "cash"
    Card(last4) -> "card ending {last4}"
  }
}

// Several patterns with one answer: commas, and no names in them. `some(...)`
// and `err(...)` can say what they hold: `some("a") ->`, `some(Paid) ->`,
// `err(NotFound) ->`, then `some(x) ->`, `err(e) ->` for the rest. A `T?!` has
// three outcomes: `ok(some(d)) ->`, `ok(none) ->`, `err(e) ->`.
fn hours(day: String) -> String {
  match day {
    "sat", "sun" -> "10 to 4"
    _ -> "9 to 6"
  }
}

// `T?` is a value or `none`; read it with `??` or `match`.
fn city_of(cities: Map[Int, String], id: Int) -> String {
  cities[id] ?? "unknown"
}

// `T!` is a value or a failure. Return a kind: NotFound, Invalid, Unauthorized, Forbidden, Conflict, Unavailable, Failed.
fn find(id: Int) -> Order! {
  if id <= 0 {
    return Invalid("bad id", {"id": "must be positive"})
  }
  if id > 100 {
    return NotFound("no order {id}")
  }
  Order(id: id, cents: [525, 725])
}

// Inside a function that can fail, a failing call passes its failure up by itself.
fn receipt(id: Int) -> Receipt! {
  let o = find(id)
  Receipt(id: o.id, total: o.total())
}

// A private helper, to show a loop: `xs.contains(x)` does the same.
private fn has(xs: List[String], x: String) -> Bool {
  for v in xs {
    if v == x {
      return true
    }
  }
  false
}

// A closure: `fn(x) => expr`, or a block. It copies what it uses.
fn above(xs: List[Int], min: Int) -> List[Int] {
  let keep = fn(x: Int) => x > min
  var out: List[Int] = []
  for x in xs {
    if keep(x) {
      out.push(x)
    }
  }
  out
}

// A process: runs alone, shares nothing, talks through a channel.
fn square(n: Int, out: Channel[Int]) {
  out.send(n * n)
}

// ================================================================ main

fn main() {
  // let can't change; var can.
  var o = Order(id: 1)
  o.add(1000)
  o.add(250)
  print("order {o.id} in {o.city}: {o.total()} cents")    // order 1 in Montreal: 1437 cents

  // if is an expression (it needs an else), and there is a short form.
  let size = if o.total() > 1000 { "big" } else { "small" }
  let tag = o.total() > 1000 ? "yes" : "no"
  print("{size} {tag}")                                     // big yes

  print(describe(Card(last4: "4242")))                      // card ending 4242
  print(city_of({1: "Laval"}, 2))                           // unknown

  // Handle a failure with catch; `catch NotFound` handles only that kind.
  let r = receipt(500) catch e {
    print("failed: {e.message}")                            // failed: no order 500
    Receipt(id: 0, total: 0)
  }
  print("receipt {r.id}")                                   // receipt 0

  // Or look at the result with match ok/err.
  match receipt(-1) {
    ok(v) -> print("total {v.total}")
    err(e) -> print("error: {e.message}")                   // error: bad id
  }

  // Loops: ranges leave out the end; for over lists and Maps; while; break and continue.
  var evens: List[Int] = []
  for i in 0..10 {
    if i % 2 == 1 {
      continue
    }
    if i > 6 {
      break
    }
    evens.push(i)
  }
  let names = ["latte", "croissant"]
  let prices: Map[String, Int] = {"latte": 525, "croissant": 725}
  for item, cents in prices {                               // a Map: each key with its value
    if has(names, item) and not (item == "") {
      print("{item}: {cents}")
    }
  }
  for i, name in names {                                    // a list: each item with its number
    print("{i} {name}")
  }
  var n = 3
  while n > 0 {
    n -= 1
  }
  print("{evens.len()} evens, n = {n}")                     // 4 evens, n = 0
  print(above([5, 20, 40], 10).len())                       // 2

  // spawn a process; receive gives Int? (none once the channel is closed and empty).
  let out: Channel[Int] = channel()
  spawn square(7, out)
  print(out.receive() ?? 0)                                 // 49

  // Several channels at once: the first line that has something wins.
  let stop: Channel[Bool] = channel()
  spawn square(8, out)
  select {
    stop.receive() -> print("stopped")
    x = out.receive() -> print("got {x ?? 0}")              // got 64
    after 5_000 -> print("nothing for 5 seconds")
  }

  // A new list from another: filter keeps some, map changes each.
  print([1, 2, 3].filter(fn(x) => x > 1).map(fn(x) => x * 10).len())    // 2

  // JSON from any type.
  print(json.encode(Receipt(id: 1, total: o.total())))      // {"id":1,"total":1437}
}
```

## The rules that trip up newcomers

These are the mistakes code written from habit (PHP, JavaScript, Go, Rust, Python) makes most. The compiler catches all of them, but writing them right the first time saves a round trip.

| Don't write | Write |
|---|---|
| `$name = "Ana";` | `let name = "Ana"` (no `$`, no `;`) |
| `let x = 1` and later `x = 2` | `var x = 1`: `let` can't change |
| `const MAX = 50;`, `static $count` | `let MAX = 50` at the top of the file; no `var` outside functions (one owner per changing value: a process) |
| `class User { ... }` | `type User { fields, then fn methods(self) }`; `private fn`, `var fn`; no inheritance |
| `if (a && b \|\| !c)` | `if a and b or not c` (no parentheses needed) |
| `null`, `nil`, `None` | an optional type `T?`, and `none`; handle it with `??` or `match` |
| `x != none` | `x ?? default`, or `match x { some(v) -> ..., none -> ... }` |
| `"total: " + n` | `"total: {n}"`: types never convert by themselves |
| `throw` / `try` / `catch (Exception $e)` | a result type `T!`: `return NotFound("...")`, and `catch` where you handle it |
| `let j = i++` | `i++` only as a statement on its own line |
| "gives String, and nothing uses it" | a call's answer was dropped: use it (`x = f(x)`, as values are copied), or `let _ = f()`; mark your own function `@ignorable` if its answer is a detail |
| "text that the program didn't write" | SQL or HTML built from a visitor's text: give SQL values apart (`where city = ?` and `[city]`), escape for HTML (`http.escape(name)`); a parameter that is SQL is marked `@sql(name)` above its function; `@trusted` only for text you checked |
| an unused variable or import | remove it (it's an error), or name it `_x` / `let _ = f()` |
| `if count { ... }` (truthy) | `if count > 0 { ... }`: conditions must be `Bool` |
| `print(list)`, `"{list}"` | `dump(list)` while you look for a mistake, or `{names.join(", ")}` for text (`==` does compare lists, Maps, types and enums) |
| `x.first() == 1`, comparing a `T?` | `(x.first() ?? 0) == 1`, or a `match`: `==` needs a value on both sides |
| `elseif` | `else if` |
| `(x) => x * 2`, `lambda x:` | `fn(x: Int) => x * 2`. It copies the variables it uses, so it can't change them: return the new value instead |
| `# a comment` | `// a comment`, or `/* */` for a long one; `#` is accepted, but is kept for attributes (`#[Sensitive]`) |

More:

- **The last expression of a function is its result.** `return` is for leaving early. A function with `-> T` must give a value on every path (an `if` at the end needs an `else`).
- **Everything is a value.** Assigning or passing a list, Map or `type` value copies it (cheaply, copy-on-write). Change a field only through a `var`: `var u = user`, `u.age += 1`.
- **Maps** read as optionals: `ages["Ana"] ?? 0`. An empty Map or list needs its type: `var counts: Map[String, Int] = {}`, `var ids: List[Int] = []`. Loop over `m.keys()` or `m.values()`.
- **A `{` right after `if`, `while`, `for` or `match` starts the block**, so a Map literal there needs parentheses.
- **Strings:** `"..."` interpolates `{expr}` (Int, Float, Decimal, Bool, String); `'...'` is literal, for JSON and route paths; `'Hello {name}'` with a variable `name` is an error (paths like `'/orders/{id}'` aren't). Both can go on over several lines, kept as written. `"""` lines remove the indentation. `"\u{a0}"` is a character by its number. Strings are immutable UTF-8; `s.len()` is bytes. Put text together with interpolation (`"{n} items"`), `+` between two strings (`a + b`, `s += t` on a `var`), or `xs.join(sep)`; `"x" + 5` is an error (no implicit conversion), and in loops collect pieces in a list and `join` once. **Text over several lines** (SQL, emails, templates) goes between `"""` lines: the text starts on the line after the opening `"""`, the closing `"""` stands on its own line, and its indentation is removed from every line; `{values}` work, `"` needs no escape. Never join SQL with `+` line by line.
- **Long calculations need parentheses.** A calculation or condition ends at the end of its line; over several lines write `let t = (`, one value per line (`price`, `+ tax`, `- discount`), then `)`. The same for `if (`, `a`, `and b`, `) {`.
- **A calculation only calculates.** Its result must be used (`price * 2` alone on a line is an error). Inside a larger one (an operand, an argument, a list item) don't assign variables, `push`, `break`, `continue` or `return`: first `let v = match x { some(n) -> n, none -> continue }`, then use `v`.
- **Chains:** a line starting with `.` continues the one before, so write one call per line: `queue.job("remind", id)` then `.delay(5000)` and `.tries(3)` below it.
- **Numbers:** `Int` (64-bit, overflow stops the program), `Float`, `Decimal` (exact, for money: `19.99`). Both sides of an operator have the same type. `+%` `-%` `*%` wrap on purpose (hashes).
- **`match` must cover every case**; finish Int or String matches with `_ -> ...`.
- **The short if** needs a space before `?`: `n > 0 ? "yes" : "no"`. A `?` stuck to a value passes an error up: `read(f)?`.
- **`??` never hides a failure of a `T?!`** (a value, nothing, or a failure): `find(id) ?? 0` is 0 when there is nothing, and the failure passes up, so the function must be able to fail. To ignore it: `(find(id) catch _ { none }) ?? 0`. After a plain `T!`, `??` is for the failure: `fs.read(path) ?? ""`.
- **`?:`** gives a default for an empty String, List or Map: `name ?: "Anonymous"`. `??` is for `none`.
- **`@` vs `#[...]`:** `@name` above a function changes how the compiler builds it (`@inline`, `@unchecked(overflow)`, `@checked`); `#[Name]` above a type or field changes what the code does with the value (`#[Sensitive]`).
- **Tags:** `#[Tag(sql, payments, title: "...", description: "...")]` on its own line above a function, type, field, constant or any single statement labels it; it changes nothing in the program. `binx tags` lists every tag, `binx tags sql` every place tagged sql (`--json` for tools). Tag SQL queries, payment steps and other code people will want to find; names are lowercase.
- **Reading JSON:** `let c: Config = json.decode(text)` in a function that can fail: the error's message and `e.fields` name every wrong field (`hosts.1 must be text`). `let c: Config? = json.decode(text)` gives `none` with no reason. For files written by hand, `json.decode_strict(text)` also refuses names the type doesn't have (`prot isn't expected (did you mean port?)`).
- **Secrets:** put `#[Sensitive]` on the line above a field holding a password, key or token (or above `type` for a whole secret type). `json.encode`, logs and `dump` then write `[hidden]`; the code still reads the real value. Use `json.encode_with_secrets(x)` only where the secret must be sent.
- **Settings:** describe them as a type and fill it at start: `let config = env.settings(Config)?` (`database_url` reads `DATABASE_URL`; `env.settings(Config, "APP_")` for a prefix). Fields: String, Int, Float, Decimal, Bool, or optional. It fails listing every missing or unreadable variable at once. Prefer this to scattered `env.get(...)` calls.
- **Modules:** `import shapes` loads `shapes.bx` beside the file; use `shapes.Rect`, `shapes.area(r)`. **In folders:** `import models.{Order, OrderLine}` takes types from the files named after them (`models/order.bx`, `models/order_line.bx`), `import controllers.{orders}` the file `controllers/orders.bx` (used as `orders.show`), `import controllers.admin.reports` one file; looked for beside the file, then in the project's folder. Same name twice: `import old.order as old_order`. `import shapes.{area, Rect}` lets the file write `area(r)` and `Rect` (functions, types, constants; never methods); `import math as m` calls the module `m` (one name per module per file, never a standard module's name). A listed name can't also name a variable, function, type or constant of the file, and an unused listed name is an error. Prefer `module.f` by default; list names only for ones a file uses often. **A file's inner steps are `private fn`**: callable only by that file and your project's `*_test.bx` files, from any folder; in a package, mark every function its users shouldn't call `private`. Standard modules: `fs`, `http`, `json`, `net`, `tls`, `time`, `os`, `env`, `math`, `crypto`, `base64`, `gzip`, `process`, `sqlite`, `command`, `websocket`, `sim`, `traps`. After `import providers.mailgun.{mailgun}`, `mailgun(key)` is the function and `mailgun.LIMIT` the file's.
- **Offering names of inner files:** `export parts.message.{Message, send}` in `mail.bx` lets people write `mail.Message` and `mail.send(...)`, whatever file declares them (`export parts.{Message}`: from `parts/message.bx`). Names of the project's own files or of a package it depends on (`export glob.{Matching}`), none that is `private`, none of BinX's own modules; an enum brings its cases. So a package's main file can be short: exports, and the few functions everybody starts with.
- **Attributes of a package (marks):** `#[Mark] type Model { table: String = "" }` declares `#[Model(table: "orders")]`; `extend #[Model] { fn find(id: Int) -> Self! { ... } }` adds `Order.find(1)` to every type with it. Inside, `Self` is the type: `Self.table`, `Self.columns`, `Self.plural`, `for f in Self.fields { f.name, f.value, f.has(Label), f.get(Label).text }`. All fixed when it compiles (`docs/attributes.md`).
- **Methods for a type that isn't yours:** `extend http.Request { fn expects_json(self) -> Bool { ... } }` at the top level; files that import that module can call them. It only adds, never replaces. **A type over several files:** when `order.bx` has `import order_text`, what `order_text.bx` adds to `Order` with `extend` is a part of the type, there wherever `Order` is. `private type` and `private enum` keep a type to its file.
- **Interfaces:** `interface Cache { fn get(self, key: String) -> String?! }`, `type FileCache implements Cache { ... }`, `extend redis.Client implements Cache { ... }`; then `Cache` is a type (`fn f(c: Cache)`, `List[Cache]`). A function with a body in the interface is there for every type, which may write its own. `match` can't ask which type it is; it has no fields.
- **Generics:** `type Page[T] { items: List[T] }`, `enum Found[T] { ... }`, `fn first_or[T](items: List[T], fallback: T) -> T`. The types are never written in a call: they come from the values, or from where the result goes (`let p: Page[Int] = Page([])`). To do more than store or compare a `T`: `[T: Number]` (calculate), `[T: Ordered]` (sort, `<`, put in text), `[K: Key]` (Map key), `[T: Priced]` (your interface), `[T: Named[T]]` (a function that gives back the same type). `docs/generics-and-interfaces.md`.
- **No classes, no inheritance:** use types with methods, interfaces, enums, functions and closures.

## Errors: results, not exceptions

- `T!` is a `T` or an error; `!` alone is "nothing, or an error".
- Inside a function that returns `T!` or `!`, **a failing call passes its error up by itself**: no `?` or `try` on every line.
- Handle a failure where you choose: `x catch fallback`, `x catch e { ... }`, `x catch NotFound { ... }` (other kinds pass up), several in a row (`x catch NotFound { ... } catch e { ... }`), `x ?? fallback`, or `match x { ok(v) -> ..., err(e) -> ... }`.
- Clean up and pass the same failure up: `x catch e {`, then `undo()` and `return e` each on its own line, then `}`. The kind and fields stay, so a web server still answers with the right status. Use it for rollbacks and releases; never rebuild the error with `error(e.message)`, which turns every kind into `Failed`.
- In a function that can't fail (a plain `fn main()`), the compiler makes you handle each failure. `fn main() -> !` prints `error: message` and exits with a code for the kind instead.
- Failure kinds say what went wrong: `NotFound(msg)`, `Invalid(msg, fields)`, `Unauthorized`, `Forbidden`, `Conflict`, `Unavailable`, `Failed` (`error(msg)` is a `Failed`). A web server turns them into 404, 422, 401, 403, 409, 503, 500 through `http.answer`. In a `match`, `err(NotFound) -> ...` is one kind and `err(e) -> ...` the rest.
- A failure is a value until it's returned: `let full = Conflict("no seats")` is an `Error` to keep, list or send. To say the same words in several places: `fn lost(host: String) -> Error { Unavailable("{host} doesn't answer") }`, then `return lost(host)`.
- `panic("...")` is for bugs and impossible states: it stops only the current process.

```binx
type Order {
  id: Int
  city: String
  cents: Int
}

fn find_order(id: Int) -> Order! {
  if id <= 0 {
    return Invalid("check the order", {"id": "must be positive"})
  }
  if id > 100 {
    return NotFound("order {id} not found")
  }
  Order(id: id, city: "Montreal", cents: 2599)
}

fn total(ids: List[Int]) -> Int! {
  var sum = 0
  for id in ids {
    sum += find_order(id).cents      // a failure passes up by itself
  }
  sum
}

fn main() -> ! {                                  // a failure not handled here ends the program
  print(total([1, 2]) ?? 0)                       // 5198
  let missing = find_order(404) catch NotFound {
    Order(id: 0, city: "none", cents: 0)
  }
  print(missing.cents)                            // 0
  match total([1, -5]) {
    ok(sum) -> print("total {sum}")
    err(e) -> print("could not total: {e.message}")
  }
}
```

To clean up before a failure goes on, keep it in a variable with the result's type: `let done: ! = write(path)`, then `done catch e {`, `fs.remove(path) catch _ {}`, `return e` and `}`, one per line. An `if` or a `match` on the right keeps it too.

## Closures

```binx
fn keep(xs: List[Int], wanted: fn(Int) -> Bool) -> List[Int] {
  var out: List[Int] = []
  for x in xs {
    if wanted(x) {
      out.push(x)
    }
  }
  out
}

fn discount(percent: Int) -> fn(Int) -> Int {
  fn(price) => price - price * percent / 100
}

fn main() {
  let min = 10
  let big = keep([5, 20, 40], fn(x) => x > min)
  let summer = discount(15)
  let label = fn(n: Int) -> String {
    if n == 0 {
      return "none"
    }
    "{n} items"
  }
  print("{label(big.len())}, {summer(400)}")
}
```

- `fn(x: Int) => expr`, or a block `fn(x: Int) -> Int { ... }`. Parameter types can be left out when the closure goes to a parameter, a typed `let`, a typed list or a function's result: `keep(xs, fn(x) => x > min)`. Elsewhere write them.
- It **copies** the variables it uses when it's made. Changing them inside (`total += x`, `xs.push(x)`) is an error: return the new value instead. Later changes outside don't reach it.
- A `return` inside needs the result type written: `fn(n: Int) -> String { ... }`.
- A function in a field or a list is called where it is: `rule.test(5)`, `checks[0](5)`, `maker()(5)`. One that may be missing is `test: (fn(Int) -> Bool)? = none`, with the parentheses: `match rule.test { some(f) -> f(5)  none -> true }`.
- Closures can go to other processes (`spawn worker(fn(s) => s + suffix, out)`): the copies go with them.

## Types, enums, optionals and methods

```binx
type User {
  name: String
  age: Int
  email: String?

  fn is_adult(self) -> Bool {
    self.age >= 18
  }
}

enum Payment {
  Cash
  Card(last4: String, cents: Int)

  fn describe(self) -> String {
    match self {
      Cash -> "cash"
      Card(last4, cents) -> "card ending {last4}: {cents} cents"
    }
  }
}

fn find(users: List[User], name: String) -> User? {
  for u in users {
    if u.name == name {
      return u
    }
  }
  none
}

fn main() {
  let users = [User(name: "Ana", age: 31, email: "ana@example.com"), User("Rui", 17, none)]
  match find(users, "Rui") {
    some(u) -> print("{u.name} is an adult: {u.is_adult()}")
    none -> print("nobody")
  }
  print(users[0].email ?? "no email")
  print(Card("4242", 1250).describe())
  var ages: Map[String, Int] = {}
  for u in users {
    ages[u.name] = u.age
  }
  print(ages["Ana"] ?? 0)
}
```

Methods and constants, the rules the compiler enforces:
- **An enum whose cases have no fields has a text**: `enum Status { Paid = "paid"  InTransit = "in_transit" }` (one per line; without `=`, the name). `"{status}"`, JSON, SQL values, rows, forms and `env.settings` use it by themselves: don't write a `match` for it. **Where the enum is expected, write its text**: `inflect.language("pt-BR")`, `order.status == "paid"`, `"paid" -> ...` in a `match`; a wrong one doesn't compile. Only a text written in the code: one that arrives needs `from`. Also `status.text()`, `Status.from(text)` (a `Status!`, `Invalid` for another text), `Status.all()`. A number is `High = "2"`. As a Map's key: `m[status.text()]`. With a case that has fields there's none of this: `match`.
- A type's fields come first, then its methods. A method takes `self` first, with no type written; a function without `self` belongs to the type and is called on its name: `fn find(id: Int) -> Order!` is `Order.find(1)` (PHP's `Order::find(1)`). Enums take methods after their cases.
- `x.f()` reaches only a method of `x`'s type (or a built-in one). A plain `fn f(x: T)` is called `f(x)`; a method is never called `f(x)`. Don't write helper functions to call with a dot on `Int`, `String` or `Float`: call them plainly.
- A plain method can't change `self`: return a changed copy (`var o = self`, change `o`, return `o`). `var fn add(self, x: Int) { self.items.push(x) }` changes the value it's called on, a `var`: `order.add(3)`, never on `xs[i]`. It can give an answer or fail too (`var fn next(self) -> Int?`); that call must be the first thing its line does: `let n = r.next() ?? 0`, `match r.next() { ... }`, `return r.next()`, never `print(r.next())`, `r.next() + r.next()` or `while r.next()`.
- `private fn` inside a type: only that type's methods call it. Use it for inner steps.
- `private cents: Int = 0` in a type: only the file that declares the type (and the project's tests) reads it, changes it or gives it a value. Another file makes the type only when each private field has a default. JSON, forms and rows refuse a type with one: give them a type with what others may see.
- Fields and methods can be named with the language's own words (`type: String`, `event.type`, `Event(type: "left")`): use them for JSON names. Variables, parameters and functions can't.
- A method can't share a field's name: a field `timeout` and a setter go as `timeout` and `with_timeout`.
- Field defaults: `city: String = "Montreal"`, `lines: List[Line] = []`, `note: String? = none`. Built by name, any defaulted field can be left out: `Order(cents: 1200)`; built in order, the last ones can: `http.Response(200, "saved")`. Add a new field at the end, with a default, so code that builds the type keeps working. A default is a fixed value (literals, constants, `none`, `[]`, `{}`, enum cases, types built from them, methods on literals); never a function call like `time.now()`. Each value gets its own copy of a default list. Types can have any number of fields.
- No `var` and no `const` outside functions. A fixed value is `let MAX = 50` at the top of the file (numbers, text, lists, maps, values of your own types like `Address("Laval")`, arithmetic on them; no function calls), used as `MAX`, or `module.MAX` from another file. No variable may reuse a constant's name.

## Processes and channels

`spawn f(args)` starts a lightweight process (a few hundred bytes; a million is normal). Arguments are copied: processes share nothing and talk through channels. A crash stops only its own process. A process that must answer in time calls `process.High.set_priority()` first (keep it short: it runs before everything else); background work can use `process.Low`.

```binx
import process

fn worker(id: Int, jobs: Channel[Int], results: Channel[Int]) {
  for n in jobs {
    results.send(n * n)
  }
}

fn main() {
  let jobs: Channel[Int] = channel(100)     // at most 100 waiting: a fast sender waits
  let results: Channel[Int] = channel()
  for w in 0..4 {
    spawn worker(w, jobs, results)
  }
  for n in 1..11 {
    jobs.send(n)
  }
  jobs.close()
  var sum = 0
  for i in 0..10 {
    sum += results.receive() ?? 0
  }
  print(sum)                                // 385

  let p = spawn worker(9, jobs, results)
  match p.wait() {
    Finished -> print("finished")
    Crashed(message) -> print("crashed: {message}")
    Stopped(reason) -> print("stopped: {reason}")
  }
}
```

- `ch.send_within(x, ms)` waits at most that long for room in a full `channel(n)`: `if not ch.send_within(x, 0) { ... }`. `false`: nothing was sent.
- `ch.receive()` gives `T?`: `none` once the channel is closed and empty. `for x in ch` reads until then. `ch.receive_within(ms)` waits at most that long and answers three cases: `match ch.receive_within(200) { Message(x) -> ..., TimedOut -> ..., Closed -> ... }`; when the reason doesn't matter, `ch.receive_within(200).value() ?? fallback`. No time limit: `receive()` or `for`.
- Several channels at once: `select { stop.receive() -> return, job = jobs.receive() -> run(job), after 5_000 -> print("quiet") }` (commas, or a line for each). `job` is a `T?` (`none`: closed). The first line that has something wins, so the one that ends the loop goes first; a closed channel always has something. It gives a value, like `match`.
- `Channel[T?]` is an error (`none` means closed): send an enum with a case like `Failed`, a type with an optional field, or `Channel[T!]` with a failure.
- With `import process`: `p.wait()`, `p.stop()`, `process.link(p)`, `process.supervise([spawn a(), spawn b()])` restarts what crashes or goes over its memory limit, `process.limit_memory("256 MB")`, `process.share_memory("2 GB")`, `process.share_cores(4)` (it and the processes it starts use at most 4 cores).
- `channel_named("mailer")` is one channel for the whole program, so a restarted service keeps its inbox.
- `process.High.set_priority()`, as the first line of a process that must answer in time (an alarm, a control loop): it goes before the others and wakes in time from a sleep or a socket, even when every core computes. Keep its work short.
- `let mark = process.landmark("job {id}", 60_000)`, `mark.reached()` at each step, `mark.done()` at the end: warns when the work goes that long without progress (it never stops it). One per job, inside the worker's loop, so an idle worker isn't watched. `process.landmark_with(name, ms, fn(a: process.Alarm) { ... a.text() ... })` tells your own function. `binx guard --restart --tell ./alert.sh ./app` watches a built program from outside.
- `process.put("request_id", id)` gives the running process a value every process it starts afterwards gets a copy of; read it with `process.get("request_id")` (gives `String?`). Use it for request ids and traces instead of adding a parameter to every function. `process.stats()` gives the whole program's counts (processes, started, crashed, stopped, ready, waiting, workers, memory, uptime_ms): for health checks and metrics. For Prometheus and OpenTelemetry, use the `observe` package (github.com/binx-packages/observe), not your own exporter.
- Random numbers: `math.random()` (0.0 to 1.0) and `math.random_int(lo, hi)` (both ends included). They replay under `--seed`. Never for secrets: use `crypto.random_bytes(n)` for tokens and keys.
- Bits of an Int, in `math`: `multiply_high(a, b)` (the 64 bits above `a *% b`; `_unsigned` too), `leading_zeros`, `trailing_zeros`, `count_ones`, `rotate_left(n, by)`, `rotate_left32(n, by)`.
- Cryptography: `crypto.sha256/sha384/sha512` (big files piece by piece: `var h = crypto.hasher(crypto.Sha256)`, `h.add(part)`, `h.done()`), `crypto.hmac_sha256/hmac_sha384/hmac_sha512` (`hmac_md5` only for CRAM-MD5), RSA signatures (`crypto.rsa_sign(pem, data)?`, `crypto.rsa_verify(pub_pem, data, sig)`, `crypto.rsa_public_key(pem)?` in DER, `crypto.rsa_public_pem(pem)?`, a new key: `crypto.rsa_generate(2048)`), `crypto.pbkdf2_sha256`, `crypto.equal(a, b)` (compare secrets with it, never `==`), and Ed25519 signatures: `crypto.ed25519_public_key(seed)`, `crypto.ed25519_sign(seed, msg)`, `crypto.ed25519_verify(public_key, msg, sig) -> Bool` (seed = 32 bytes from `crypto.random_bytes(32)`), and encryption: `crypto.aes256_gcm_seal(key, nonce, plain, aad) -> Bytes` and `crypto.aes256_gcm_open(key, nonce, sealed, aad) -> Bytes?` (`none` when anything changed; key 32 bytes, nonce 12, a new random nonce for every message, stored with it); the same shape with `aes128_gcm_` (key 16), `chacha20_poly1305_` (key 32, nonce 12) and `xchacha20_poly1305_` (key 32, nonce 24: the easy choice for a format of your own). For a protocol like SSH or QUIC only: `crypto.aes_ctr(key, counter16, data)`, `crypto.chacha20(key, nonce12, block, data)`, `crypto.poly1305(key, data)` (they don't notice changes; everything else uses a `_seal`). A secret shared by two sides: `crypto.x25519_public_key(private)` (private = 32 random bytes), `crypto.x25519_shared(private, their_public)?`, then a key with `crypto.hkdf(crypto.Sha256, secret, salt, info, 32)`. `crypto.hmac_sha1` only where a protocol asks (TOTP), `crypto.pbkdf2_sha512`. Passwords: `crypto.password_hash(pw)?` (Argon2id, PHC text `$argon2id$v=19$...`, PHP-compatible), `crypto.password_verify(pw, stored, crypto.Argon2()) -> Bool`, `crypto.password_needs_rehash(stored, crypto.Argon2())`; other costs with `crypto.password_hash_with(pw, crypto.Argon2(memory_kib: 65536, passes: 3))`; raw `crypto.argon2id(pw_bytes, salt, costs)?`. ECDSA P-256 (ES256, WebAuthn): keys are PEM strings, `crypto.p256_generate()`, `crypto.p256_public_key(pem)?`, `crypto.p256_sign(pem, data)?` (64 bytes r||s; `p256_sign_der` for DER), `crypto.p256_verify(pub_pem, data, sig)` / `p256_verify_der`, `p256_point(pub)?` / `p256_from_point(bytes)?` (65 or 33 bytes), `p256_to_jwk(pem)?` / `p256_from_jwk(json)?`. base64url (JWT/JWK): `base64.url_encode(b)`, `base64.url_decode(s) -> Bytes?`. Against quantum computers: HTTPS already uses X25519MLKEM768 by itself (`c.key_exchange()` on a `tls.Conn` tells); signatures like Ed25519's with `crypto.mldsa65_public_key(seed)?`, `crypto.mldsa65_sign(seed, msg)?`, `crypto.mldsa65_verify(public_key, msg, sig)` (seed = 32 random bytes); a shared secret with `crypto.mlkem768_public_key(seed)?` (seed = 64 random bytes), `crypto.mlkem768_encapsulate(public_key)?` (gives `.secret` and `.ciphertext`), `crypto.mlkem768_decapsulate(seed, ciphertext)?`. Never write cryptography by hand. ECDSA: `crypto.p256_generate()`, `p256_public_key(key)?`, `p256_sign(key, data)?`, `p256_verify(pub_pem, data, sig)` and the same with `p384_` and `p521_`. JWT's other RSA forms: `crypto.rsa_sign_with(pem, data, crypto.Sha384)?`, `crypto.rsa_pss_sign(pem, data, crypto.Sha256)?`, each with its `_verify`.
- **Database rows fill a type, and values go inside the SQL** (the same in `sqlite`, `postgres`, `mysql`): `let users: List[User] = db.query("select id, name from users where city = {city}")`, `let user: User = db.one("... where id = {id}")` (`NotFound` when there's none), `let u: User? = db.one(...)`, `let n: Int = db.one("select count(*) from users")`, `db.exec("update users set name = {name} where id = {id}")`. A `{value}` in the SQL is never part of the text: no placeholders, no list, no injection; a list works in `in ({ids})`; a table's or column's name can't be one. A column that can be NULL needs a `T?` field. With a `migrations/` folder (or `"database": {"schema": "db/schema.sql"}` in `binx.json`) tables, columns and types are checked when it compiles; `"ignore": ["legacy_*"]` for tables made elsewhere. Prefer this to reading `Row`s column by column. Guide: `references/databases.md`.
- A table every process reads without a message: `import shared`, `let prices: shared.Table[String, Int] = shared.table()` (Int or String keys), given to `spawn` like any value and still the same table. `t.get(key)` (`V?`, a copy), `t.put(key, value)`, `t.put_for(key, value, ms)`, `t.has`, `t.add` (only if missing), `t.pull`, `t.forget`, `t.len()`, `t.keys()`, `t.clear()`. To change a value from the old one always `t.update(key, fn(n) => (n ?? 0) + 1)`: `get` then `put` loses other processes' changes, and the function may run more than once. Guide: `docs/concurrency.md`. One number for every process: `let sold = shared.number(0)`, `sold.add(1)` (gives the new value), `sold.get()`, `sold.swap(was, now)` (`Bool`).
- SQLite is built in (`import sqlite`, nothing to install): `let db = sqlite.open("shop.db")?` (or `sqlite.pool("shop.db", 8)?` when many processes share it; `:memory:` for tests). Settings after `?`: `mode=ro|rw|rwc`, `busy_timeout`, `timeout`, `statement_cache`, `foreign_keys`, `journal_mode`, `synchronous`. Values as `{value}` in the SQL, or as `?` with a `List[String?]` (`none` is NULL): `db.query(sql, values)` rows, `db.one` the only row (NotFound / Conflict), `db.exec` rows changed, `db.insert` the new rowid, `db.run(sql)` several statements without values (schemas). Typed values: `query_with`/`exec_with`/`insert_with` with `sqlite.text(s)`, `sqlite.integer(n)`, `sqlite.real(x)`, `sqlite.blob(b)`, `sqlite.null_value()`. Read columns by name: `row.string("city")`, `row.int`, `row.float`, `row.decimal` (money: store text or cents), `row.bool`, `row.bytes`, `row.timestamp` (all optional: none is NULL). `db.transaction(fn(tx) -> ! { ... })` commits or rolls back, and gives what its function gives: `let id = db.transaction(fn(tx) -> Int! { ... })` (`transaction_with("immediate", ...)` for writes); `savepoint`/`rollback_to`; `db.prepare(sql)?` then `st.apply(values)?` / `st.fetch(values)?`; `db.backup_to(path)?`; `db.with_timeout(ms)`; `db.cancel()` from another process. On a pool, `acquire()` one connection for `prepare` or `begin`; `close()` gives it back. Failures come as kinds: Conflict (unique, foreign key), Invalid (not null, check, bad SQL), NotFound, Forbidden (read-only), Unavailable (locked by another connection for longer than `busy_timeout`; timeout: `e.fields["timeout"] == "yes"`). Guide: `references/sqlite.md`.
- Other programs (`import command`), never through a shell: `command.new("git").args(["log", "-1"]).run()?` gives an Output: `out.code`, `out.output()`, `out.errors()`, `out.successful()`, `out.check()?` (Failed unless 0). Any exit code is an Output; run fails only when it can't start (NotFound, Forbidden) or passes `.within(ms)` (Unavailable, and stopped). Also `.input(text)`, `.env(name, value)`, `.clean_env()`, `.dir(path)`; `.start()?` gives a Running: `write`, `close_input`, `running`, `wait()?` (once), `stop`. To run a shell line on purpose: `command.new("sh").args(["-c", line])`. Not in a sandboxed program; packages need the `"programs"` permission.
- `tls.connect_alpn(host, port, ["h2"], ca_file_or_empty)`, `tls.listen_alpn(port, cert, key, ["h2"])`, `c.alpn()`: ALPN for HTTP/2 and gRPC. Server preference wins.
- mTLS / client settings: `tls.connect_using(host, port, tls.Client(ca_file, cert, key, protocols), ms)` (`""`/`[]` = defaults; `ms` covers connect + handshake); `tls.listen_clients(port, cert, key, client_ca)` requires client certificates; `tls.listen_using(port, cert, key, client_ca, protocols)` does certificates and ALPN at once (`""`/`[]` to skip either); `c.peer_subject()` is who the other side's certificate names (after the first read or write). macOS trusts the Keychain's roots; `SSL_CERT_FILE`/`SSL_CERT_DIR` override.
- `http.bytes(data: Bytes, content_type)` for binary responses; `req.body_bytes()` for binary uploads.
- Streaming / Server-Sent Events: the handler returns `http.events(fn(s: http.Stream) => follow(s))` (or `http.stream("text/csv", run)`, which takes `.status()` and `.with_header()`); in `run`, `s.send(http.Event(data: "...", name: "left", id: "{n}"))`, `s.data(text)`, `s.event(name, text)`, `s.comment(text)` (keep-alive ping), `s.write(text)`, `s.write_bytes(b)`, each `-> Bool` (false: client gone); loop `while s.alive() { ... time.sleep(1_000) }` (false when the client leaves or the server shuts down). Browser: `new EventSource("/path")`. Build `http.Response` with named fields (it has a `stream` field), or use `http.text/json/html/bytes`. `req.head` is the request line and headers only.
- WebSockets (`import websocket`): in the handler, `websocket.accept(req, fn(ws) => talk(ws))` with `fn talk(ws: websocket.Socket) -> !`; loop on `match ws.receive_text()? { some(text) -> ..., none -> return }` (`none`: they left; `receive()` gives `Text(t)` or `Binary(b)`), `ws.send(text)`, `send_bytes`, `send_json(value)`, `ws.close()`. To put `??` on a received text, take it into a `let` first. A room: one process holds the `List[websocket.Socket]` and calls `here = websocket.send_to_all(here, text)` (examples/servers/chat.bx). Client: `websocket.connect("wss://...")`, or `connect_with(url, websocket.Options(...), http.request().with_token(t))`. Pages of other sites get a 403 unless `Options(origins: ["https://app.example.com"])`. Pings are automatic.
- HTTP client (`references/http-client.md`): `http.get(url)`, or settings then a verb: `http.with_token(t).timeout(5_000).get(url)`; nothing is sent before the verb; a URL that came from a visitor gets `.public_only()` (private addresses are `Forbidden`); `http.request()` is an empty one, for building in steps. `let api = http.base_url(u).with_token(t).timeout(5_000)`; `api.get("/x")?`, `api.post("/x", value)?` (JSON), `api.with_form(map).send("POST", "/x")?`, `with_body(text, type)`, `with_bytes`, `with_query(map)`, `with_headers(map)`, `accept_json()`, `retry(times, ms)`, `connect_timeout`, `max_size`, `without_redirecting()`, `with_cert(cert, key)` (mTLS), `with_ca`. A 4xx/5xx is a Response, not a failure: check `r.code`, or `r.or_fail()?` (404 NotFound, 401, 403, 409, 400/422 Invalid, 5xx Unavailable). `r.header_of(name)`, `r.successful()`. Several at once: `http.pool([api.call("GET", "/a"), ...]) -> List[Response!]`. Tests: `http.fake({"host/path/*": http.json(v)})`, `http.assert_sent(fn(s: http.Sent) => ...)`, `http.stop_faking()`; unmatched requests fail.
- Safe from a power cut: `f.sync()?` waits until what was written is really on the disk (milliseconds: once for many lines). A new or renamed file also needs its folder: `fs.sync(folder)?`.
- About a file: `fs.info(path)?` has `kind` (`fs.Regular`, `fs.Folder`, `fs.Link`, `fs.Other`), `size`, `changed` (a `time.Time`) and `permissions()` (`"644"`); `fs.entries(folder)?` gives names with kinds. Also `fs.copy(from, to)?`, `fs.set_permissions(path, "755")?`, `fs.link(target, path)?`, `fs.real_path(path)?`.
- A big download: `http.sink("orders.csv").get(url)?` writes the answer to a file as it comes (whole, or not there), and `http.each_part(give).get(url)?` calls `give(piece: Bytes) -> !` with each piece; `r.body` is then empty. Without them an answer is in memory, up to 64 MB (`max_size`). To replace a file in one step: write another name, then `fs.rename(from, to)`.
- `import gzip`: `gzip.compress(bytes) -> Bytes`, `gzip.compress_level(bytes, 0..9)`, `gzip.decompress(bytes) -> Bytes!` (Invalid if not gzip or damaged); raw deflate: `gzip.deflate(b, level)`, `gzip.inflate(b, max)?`; `gzip.crc32(b, 0)`, `gzip.crc32c(b, 0)` (Kafka, S3, Snappy). `.gz` files need no module: `fs.read` decompresses them; `fs.read_raw(path) -> Bytes!` and `fs.open_raw(path)` give one still packed.
- Keyboard and pipes (`import io`): `io.ask("City? ")` and `io.ask_secret("Password? ")` (`String!`), `match io.read_line()? { some(l) -> ... none -> break }`, `io.read_all()?`, `io.read_key()? ?? "q"` (`"up"`, `"enter"`, `"ctrl+a"`; between `io.keys_on()` and `io.keys_off()` nothing shows), `io.write(text)` (no new line), `io.print_error(text)` (the error output), `io.output_is_terminal()`, `io.terminal_size()` (`columns`, `rows`, or `none`). In a test: `io.pretend("Laval\n")`.
- `os.hostname()`, `os.pid()`, `os.system()`, `os.arch()`, `os.executable()`, `os.binx_version()`, `os.usage()` (CPU ns, memory, open files, start time; -1 when a sandbox hides one). Compiled programs only, not the playground.

## A web server

```binx
import http

type Order {
  id: Int
  city: String
}

type NewOrder {
  city: String
  pallets: Int = 1
}

type Orders {
  list: List[Order]

  fn index(self, req: http.Request) -> http.Response {
    let city = req.query("city").text() ?? "Montreal"      // ?city=Laval
    var found: List[Order] = []
    for o in self.list {
      if o.city == city {
        found.push(o)
      }
    }
    http.json(found)
  }

  fn show(self, req: http.Request) -> http.Response! {
    let id = req.param("id").int() ?? 0
    for o in self.list {
      if o.id == id {
        return http.json(o)
      }
    }
    NotFound("no order {id}")                              // a 404
  }

  fn store(self, req: http.Request) -> http.Response! {
    let order: NewOrder = req.validated()                  // a form or JSON; a 422 naming each wrong field
    http.json(order).status(201)
  }
}

fn routes(orders: Orders) -> http.Routes {
  http.routes()
    .get("/orders", orders.index)
    .get('/orders/{id}', orders.show)                      // single quotes: {id} isn't a variable
    .post("/orders", orders.store)
}

fn main() -> ! {
  routes(Orders([Order(1, "Laval")])).serve(8080)
}
```

- **Routes:** `.get/.post/.put/.patch/.delete/.any(path, f)`, `.group("/admin", routes)`, `.before(check)` (`fn(req) -> !`), `.around(wrap)` (`fn(req, next) -> http.Response!`), `.in_order()`. A fixed path wins over `{id}`. `f` may be a function or a value's method, `orders.show`. 404 and 405 are answered by themselves.
- **Values:** `req.param(n)`, `req.query(n)`, `req.form(n)`, `req.cookie(n)`, then `.text()`, `.int()`, `.decimal()`, `.float()`, `.bool()`, `.date()` (each `T?`: the default goes after `??`), `.list()`, `.sent()`, or `.required()?`. `req.query_string` is the raw text. There is no `req.input()`.
- **Whole types:** `let order: NewOrder = req.validated()` (form or JSON), `let f: Filters = req.query_values()`. The type must be written on the `let`; defaults and `T?` make a field optional.
- **Uploads:** `req.file("photo")` is an `http.Upload?`: `f.data`, `f.extension()` (by its contents), `f.store("photos")?` (a new safe name). Never build a path from `f.name`.
- **Cookies and redirects:** `res.with_cookie("theme", "dark")`, `res.set_cookie(http.Cookie(name: ..., value: ..., days: 30))`, `res.without_cookie(n)`, `http.redirect("/orders")` (only this site; another one is `http.redirect_away`).
- **Who asks:** `req.ip()`, `req.url().host`, `req.headers()`, `req.secure`, `req.tls()` (version, JA4 `fingerprint`, client `certificate`). The `#` part of an address never reaches a server.
- **Tests:** `routes(o).answer(http.incoming("GET", "/orders/1"))`, with `.with_header`, `.with_form(map)`, `.with_body(text, type)`.
- All of it, with examples: `references/web.md`.

Each request runs in its own process, so one slow or crashing request never blocks the others.

**Metrics, traces and logs** come from the `observe` package (`binx add github.com/binx-packages/observe`), not the standard library. When a service must be visible in Grafana, Jaeger or Datadog:

```
import http
import observe

fn main() -> ! {
  observe.serve_metrics(9464)           // Prometheus scrapes :9464/metrics
  observe.from_env()                    // traces, metrics, logs to OTEL_EXPORTER_OTLP_ENDPOINT
  http.serve(8080, observe.wrap(route))?  // a span and request metrics for every request
}
```

- Your own metrics: `observe.count_with("orders_total", ["city", "montreal"], 1)`, `observe.set("queue_depth", 4.0)`, `observe.record("payment_seconds", 0.042)` (seconds, as Prometheus expects).
- A span: `let s = observe.span("charge card").attr("city", "montreal")`, then `s.end()` (or `s.fail_with(e)` for a failure). It's the current span until it ends, in every process started meanwhile.
- Logs: `observe.info("order shipped")`, `observe.warn(...)`, `observe.log_with("error", "card declined", [observe.text("city", "montreal")])`, `observe.log_failure(e)`. Inside a span, a record carries its trace. There's no `observe.error`: `error` is built in.
- Before the program ends, `observe.flush()`, or the last seconds are lost.
- The package's README lists every function and environment variable.

## Dates and times

`import time`. A `time.Time` is a moment seen from UTC (the default), a fixed offset, or a zone: `time.zone("America/Montreal")?` loads one (keep it), `t.in_zone(z)` converts, and the date, time of day and helpers follow the zone. JSON writes it as ISO text with its offset.

```binx
import time

fn main() {
  let starts = time.date_time(2026, 12, 17, 9, 30, 0)
  let ends = starts.add_hours(2).add_minutes(15)
  print(ends.format("D MMMM [at] HH:mm"))           // 17 December at 11:45
  print(starts.between(ends).text())          // 2h15m0s
  let t = time.parse("2026-12-17T09:30:00-05:00") catch e {
    print(e.message)
    return
  }
  print(t.iso())                                    // 2026-12-17T09:30:00-05:00
  print(t.utc().iso())                              // 2026-12-17T14:30:00Z
}
```

Layout tokens are `YYYY MM DD HH mm ss` (Moment/Day.js style, not Go's `2006-01-02` or PHP's `Y-m-d`); words go in `[brackets]`. Use `time.now_ms()` only to measure how long something takes.

## Tests

```binx
fn with_taxes(cents: Int) -> Int {
  cents + cents * 14975 / 100000      // Quebec: GST 5% + QST 9.975%
}

fn test_taxes_are_added() {
  assert_eq(with_taxes(1000), 1149)
}

fn test_taxes_never_lower_a_bill() {
  let bill = with_taxes(10000)
  assert(bill >= 10000, "a bill of 10000 came to {bill}")
}
```

Put tests in `name_test.bx`, usually importing the module they test. `binx test` finds and runs them.

A test that calls functions that can fail is written `-> !`: the first failure fails the test with its message, so there's no `match` around each call (`fn test_saves_an_order() -> ! { db.exec(...) }`). Don't use it to test that something fails: catch that failure and check its kind (`find(42) catch NotFound { ... }`).

## Projects and settings

- To start a project from nothing, `binx new web|cli|lib|none <name>` (always give the kind: without one it asks, and you have no terminal to answer) (files, passing tests, a README); in an existing folder, `binx init` creates `binx.json`; `binx add github.com/owner/pkg` adds a package. `binx deps` shows the packages as a tree, `binx why <name>` why one is there, and `binx outdated` which have newer versions. `binx audit` checks the packages for known security problems (run it after adding one, and before a deploy). A project's own commands live in `binx.json` under `"tasks"` (`binx task` lists them, `binx task deploy` runs one): use them rather than guessing how the project is built or deployed, and add one when you set up a repeatable command (`binx update` takes the same-major ones; a new major version is the user's decision). To build a Linux server's program on a Mac, `binx build --target linux-x86_64 app.bx -o app` (or `linux-arm64`); its first use downloads a kit after asking, and you have no terminal to answer, so run `binx toolchain add linux-x86_64` first (that's a download the user should agree to). `"binx": ">= 0.2"` in it is the oldest binx the project builds with: when a project starts using something new in binx, raise it, and if a build says "this needs binx X or newer", the fix is `binx self-update`, not a code change. `binx new` turns the sandbox on in `binx.json` (`binx init` doesn't): before using `fs`, `sqlite` or the network, add the folders to `"sandbox": {"read": [...], "write": [...]}` or set `"network": true`; `import command` needs `"sandbox": false`.
- When the compiler itself seems wrong (a crash, a wrong result from a correct program), suggest `binx report`: it opens a GitHub issue with the binx version, system and project filled in. `binx report --info ./app` says how a built program was built (compiler commit, flags, profile), from a note every build carries.
- `binx.json` holds project settings too, for example `"processes": {"memory": {"each": "256 MB", "together": "2 GB"}, "channels": "sized"}`. Every build lists the settings it applied under `settings:`.
- **The name a package is imported by is its key in `binx.json`**, and `binx add` prints it: a second `payments` becomes `rui_payments`. After changing `"dependencies"` by hand, run `binx install`.
- **Before adding a package, and after updating one, run `binx check --permissions main.bx`**: it lists what each package reaches (network, files, environment) through which import. A package may use only what binx.json's `"permissions"` lists; more is a build error at its import line. Without a terminal, `binx add` writes what the package uses into that list and prints it: always tell the user. When an update wants more, tell them what and why before running `binx allow <package>`, never do it silently. If binx.json has `"strict_network"`, the program reaches only the servers in that list (`Forbidden` otherwise): a new API needs its address there, as narrow as possible (`https://api.stripe.com`, not `*`), and tell the user. `binx sbom -o sbom.json` writes the bill of materials (CycloneDX) when someone asks what's inside a program.
- **Protocol Buffers:** to talk protobuf (gRPC, Google APIs, another team's `.proto` files), run `binx protoc path/file.proto -I proto -o src` and `binx add github.com/binx-packages/protobuf`; never write the wire format by hand, and never edit the generated `*_pb.bx` files (change the `.proto` and run it again). Give all the `.proto` files in one command: files with the same name in different folders become `shop_v1_events_pb`, `billing_v1_events_pb` (`--full-names`: always the whole path). A message `Order` becomes `type Order` with `order.encode()` and `file_pb.decode_order(bytes)?`; build it by name with only the fields needed (`file_pb.Order(city: "Laval")`). Enum cases start with the enum's name (`OrderStatusPaid`) and a `...Unlisted(number)` case keeps numbers from newer programs; a oneof is an enum field (`OrderPaymentCard(value)`); proto2 defaults are read with `get_field()`. A `service Orders` gives a typed client, `orders_pb.orders_client(grpc.connect("host:port")?)` with one `snake_case` method per rpc (unary returns the answer; streams have `send`, `receive` until `none`, `close_send`, `close_and_receive`), and a typed server: `orders_pb.add_orders(grpc.server(), orders_pb.OrdersServer(get: get, ...)).serve(50051)`, where unary handlers are `fn(grpc.Context, Req) -> Ans!` and fail with `NotFound(...)` etc. for gRPC statuses (`binx add github.com/binx-packages/grpc`). Pass `[file_pb.file_descriptor()]` to the server's `reflection(...)` for grpcurl. [Protocol Buffers](https://binx-lang.org/docs/protobuf).
- **Offline builds:** on a computer or CI job without the network, or to prove a build uses only what's committed, add `--offline` (or `BINX_OFFLINE=1`; `"offline": true` in binx.json makes the project always offline). A build then fails with "is neither in vendor/ nor in the shared store" or "binx.lock has no version that fits" instead of downloading: the fix is `binx vendor` (then commit `vendor/`) or `binx update`, run where there's a network, never editing binx.lock by hand. Builds are reproducible byte for byte.
- **Signed packages:** `binx verify` shows who signed each package. If a build says a package "is signed by ..., but binx.lock says its earlier versions were signed by ...", or "isn't signed, but ...", stop and tell the user: someone else may have published that version. Never edit binx.lock or add a key to `"signers"` to make it pass; only the user decides that, after checking with the package's author. When releasing a package, `binx sign 1.2.0` then `git push origin v1.2.0` (the user's key and their decision to publish).
- **Code with several processes talking to each other gets a race test:** run `binx test --seeds 200` (more in CI). A failure names its seed; replay it with `binx test --seed N` while fixing, and keep running `--seeds` after. A read-then-write through messages (read a value, then send back value + 1) is the usual race: make it one message that does the change.
- **What the program does:** `binx test --record` writes `binx.behaviour` (servers, ports, files, variables and programs, for the app and each package). A built program prints `security: ... which binx.behaviour doesn't list` for anything else (`"behaviour": "refuse"` makes it fail). After adding a server or a file, run it again and tell the user what's new; never add a line you can't explain. A package can't use what its `"permissions"` leaves out even through a function it's handed (`money.convert(http.get)`): pass a function of the app's own.
- **Traps:** `"traps": {"env": ["OLD_ADMIN_KEY"], "files": ["config/passwords.txt"], "then": "warn"}` in `binx.json` names fake keys and files; touching one warns (or stops the program). `import traps`: `traps.caught(text)` (a fake key tried from outside), `traps.sprung(what)`, `traps.count()`. Never read a variable or file listed there.
- **Critical programs** (`"critical": true` in binx.json, for devices and anything that must not hang): every loop is a `for` with a maximum, except one `while true` in a function marked `@endless`; `channel(16)`, `receive_within(ms)`, no recursion, no `panic`, no `@unchecked`, no C. `binx check --critical main.bx` lists what to change. Read `references/critical-mode.md` first.
- **C libraries** (only when no package and no BinX code does it): in a package, `extern fn shrink(photo: Bytes, width: Int) -> Bytes?` with the C in the folder `c/`, a file with `#include "binx.h"` (written by BinX: `binx_bytes`, `binx_text`, `binx_give(data, len)`, `binx_none()`). Only `Int`, `Float`, `Bool`, `String`, `Bytes` and their `?` cross. The project allows it: `"permissions": {"thumbnail": ["c"]}`. `"c": "isolated"` runs packages' C in a program of its own (a crash stops one process), `"forbidden"` refuses it. Read `references/c-libraries.md` first.
- **A service gets a sandbox:** add `"sandbox"` to `binx.json` with only what it needs, like `{"network": true, "read": ["config"], "write": ["data"]}`. Temporary files: `"temp": true` and `fs.temp_dir()` (a private folder, removed when the program ends; also works without a sandbox), never `/tmp` itself. The system then refuses everything else, even to an exploited bug. The build says when code needs more; prefer a narrower folder over a wider one. Details: `references/sandbox.md`.
- **Code that talks over the network gets a fault test:** `binx test --seeds 200 --faults all` runs it on a simulated network that delays, splits reads, drops and refuses connections, by the seed. The usual bugs it finds: assuming one `net.read` is one whole message (keep reading until the message is complete), no time limit on a wait (use `read_within`/`connect_within`), and taking a successful write for a delivery. Never loosen a test to make it pass under faults: fix the code. Details: `references/network-faults.md`.
- **The C runtime can be checked too:** `binx test --sanitize address` (then `thread`, then `undefined`) builds BinX's C runtime with the C compiler's sanitizers, and `--sanitize owner` stops at the first value touched by a process it doesn't belong to. Worth running in CI on Linux for code with many processes and channels, or packages with native code. A sanitizer report is a bug in BinX or in native code, not in BinX code: report it with `binx report`.
- **Unix sockets** (programs of one computer: Docker, nginx, PostgreSQL) are in `net` and `http`: `net.listen_unix(path, net.OnlyMe)?` (or `MyGroup`, `Everybody`), `net.connect_unix(path, ms)?`, `http.serve_unix(path, net.MyGroup, route, http.Graceful(30))?`, `http.over_unix("/var/run/docker.sock").get("http://docker/version")?`. Strict network mode lists each one (`"unix:/run/shop.sock"`; `*` covers none), and the sandbox allows none.
- **A TCP server of its own:** `net.serve(9000, answer)?` or `tls.serve(9443, cert, key, answer)?`, where `answer` takes one connection and may simply end. Never a loop around `accept()` for strangers: `serve` limits silence, slowness, connections and connections per visitor by itself. Other limits: `net.serve_with(9000, answer, net.Limits(silence: 300))`; more time for a client that signed in: `conn.allow_silence(3600)`. For a web server: `http.set_limits(http.Limits(per_visitor: 200))`. Why and how to raise them: `references/server-limits.md`.
- **Uploads:** `http.serve` keeps a request's body in memory, 16 MB at most (`max_body`), and all of them together a quarter of the machine's (`kept`, then a `503`). Raise both together with `http.set_limits(http.Limits(max_body: 100_000_000, kept: 4_000_000_000))`, never to 0 for strangers. Big answers have the same (`unread`); stream a large file instead of putting it in memory.
- **UDP** is in `net`: `net.udp(port)?` for a server (`receive() -> Packet?`, `send(packet.from, data)?`), `net.udp_connect(host, port)?` for a client (`send(data)?`, `receive_within(ms)?`). Messages get lost: ask again after a time limit. One process receives, and spawns slow work.
- **HTTP/3** is the package `quic`: `quic.serve(443, "cert.pem", "key.pem", app.answer)` instead of `http.serve_tls(...)` serves HTTPS and HTTP/3 on one port with the same routes. UDP 443 must be open in the firewall; WebSocket routes stay on HTTPS.
- **Several services together get a node test:** in a seeded test, `sim.node("api", fn() { serve(8080) })` starts a node reached by its name (`net.connect("api", 8080)`); `node.wait_for(port)` before connecting (nodes boot asynchronously); `node.crash()`, `node.restart()`, `sim.partition(a, b)`, `sim.partition_one_way(from, to)`, `sim.heal_all()`, `node.skew(ms)`, `node.slow_disk(ms)` (each `sync()` takes that much longer); `sim.test()` is the test itself, reached from a node as `"test"`. Run `binx test --seeds 300 --faults crash,partition,skew` to have the seed do it. The usual bug: a retry that repeats work whose answer was lost: fix with an idempotency key, never by retrying less. Nodes talk only over the network: don't hand them shared channels except to observe.
- For a service that must stay up (payments, control, telecom), read `references/critical-systems.md`: limit each process's memory, give every channel a size (`"channels": "sized"`), put a time limit on every wait, give the urgent process `process.High`, supervise the rest, and run `binx check --failures --strict` in CI.
- Every setting BinX has (binx.json keys, flags, `@` settings, run-time limits, environment variables) is listed in `references/settings.md`. Never invent one: an unknown key stops the build.
- For speed settings (profiles, `@unchecked`, `@checked`, `--no-preempt`, `+%`, memory limits), use the `binx-tuning` skill. Coming from PHP or Laravel: the `binx-from-php` skill.

## Reference

The complete documentation is in `references/`, one file per topic:

| File | What's in it |
|---|---|
| `references/language.md` | The whole language, with every rule |
| `references/spec.md`, `references/spec-grammar.md`, `references/spec-semantics.md` | The exact definition: the grammar in EBNF, evaluation order, overflow, what's guaranteed and what's unspecified. Read it when the guide doesn't settle a question |
| `references/stdlib.md` | Every standard module and function |
| `references/concurrency.md` | Processes, channels, supervisors, limits |
| `references/errors.md` | Every compiler error, with the code that causes it |
| `references/cli.md` | Every `binx` command and flag |
| `references/testing.md` | `binx test` |
| `references/deploying.md` | Shipping a program: what the server needs, and building on a Mac for Linux (`--target`) |
| `references/speed.md` | `binx bench`, `binx profile`, and when the speed settings are worth it |
| `references/packages.md` | `binx.json` and packages |
| `references/settings.md` | Every setting: binx.json, flags, `@` settings, environment variables |
| `references/from-php.md` | PHP side by side with BinX |
| `references/security.md` | What BinX checks, and what the unchecked modes give up |
| `references/critical-systems.md` | Services that must stay up: real-time, priorities, permissions, SBOM, reproducible builds, compatibility |
| `references/critical-mode.md` | `"critical": true`: the rules for programs that can't fail, and what to write instead |
| `references/memory.md` | How memory works without a garbage collector, and what it costs |
| `references/web.md` | Routes, reading requests, forms, uploads, cookies, redirects |
| `references/http-client.md` | Calling other servers, retries, downloads, faking answers in tests |
| `references/databases.md` | Rows that fill types, values in the SQL, the check when it compiles, writing a driver |
| `references/sqlite.md` | The built-in database |
| `references/protobuf.md` | `binx protoc` and the code it writes |
| `references/attributes.md` | `@sql`, `@trusted`, `@ignorable`, `@unchecked`, `#[Sensitive]`, `#[Tag]` |
| `references/security-guide.md` | Making a program safe, step by step |
| `references/c-libraries.md` | A package that brings C code (`extern fn`, the folder `c/`) |
| `references/sandbox.md` | Limiting what a program may do through the operating system (`"sandbox"` in binx.json) |
| `references/network-faults.md` | Testing network code under delays, split reads, dropped and refused connections (`--faults`) |

Read the relevant file before using a feature you're not sure of.
