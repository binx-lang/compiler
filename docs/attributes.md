# Settings and attributes

Some things about a function or a type can't be said in its code: "build this function without overflow checks", "never show this field in a log". BinX writes them on the line above, in one of two forms, and the rule of thumb is simple:

> **`@` tells the compiler about a function** (speed hints, which checks run, which text it accepts). **`#[...]` describes something in your code** (a secret field, a label to find it by).

Every new setting or attribute follows this rule, so the sign alone tells you which kind you're reading.

| | `@setting` | `#[Attribute]` |
|---|---|---|
| Goes above | a function or a method | a type or one of its fields (`#[Tag]`: almost anything) |
| What it changes | **how the function is built and checked** | **what BinX does with the value**: hide it from logs and dumps (`#[Tag]` changes nothing: it's for finding code) |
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
  - [Text that is code](#text-that-is-code)
  - [The same in other languages](#the-same-in-other-languages)
- [Attributes on types and fields: `#[...]`](#attributes-on-types-and-fields-)
  - [`#[Sensitive]`](#sensitive)
  - [Rules](#rules-for-attributes)
- [Marks of your own: `#[Mark]`](#marks-of-your-own-mark)
  - [What `Self` is](#what-self-is)
  - [Rules for marks](#rules-for-marks)
- [Tags: `#[Tag(...)]`](#tags-tag)
  - [Listing them: `binx tags`](#listing-them-binx-tags)
  - [Rules for tags](#rules-for-tags)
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
| `@ignorable` | A call may leave the function's answer unused, without `let _ =` ([why that's an error](language.md#an-answer-nobody-uses)) | none |
| `@endless` | The function's one `while true` is the work the program does until it's turned off. A [critical program](critical-mode.md#the-one-loop-that-never-ends-endless) allows it; elsewhere it changes nothing | none |
| `@cold` | Says the function rarely runs (an error path), so the code around its calls is laid out for the usual case | none |
| `@unchecked(overflow)` | Integer `+ - *`, negation and `/` aren't checked: an overflow wraps around instead of stopping the program, and a shift count is taken modulo 64. Division by zero still stops. As in Rust's release builds and C | a wrong number instead of a stop |
| `@unchecked(bounds)` | List indexes and byte positions aren't checked. As in C | a bad index reads or writes outside the list |
| `@sql(name)`, `@html(name)`, `@code(name)` | The parameter `name` is SQL, HTML or other code: it takes only text the program wrote itself ([Text that is code](#text-that-is-code)) | none: it adds safety |
| `@values(params, postgres)` | For a database driver: a call may leave out `params`, and the `{...}` in its SQL are the values ([Writing a driver](databases.md#writing-a-driver)) | none: it adds safety |
| `@fills(blocks)` | For a database driver: the rows can fill a type of the caller's ([Writing a driver](databases.md#writing-a-driver)) | none |
| `@trusted`, `@trusted(sql)`... | The function's answer counts as text the program wrote, whatever it's made of ([when to use it](#trusted-when-you-know-better)) | that check, for this answer |
| `@unchecked` | Both `@unchecked(overflow)` and `@unchecked(bounds)` (also written `@unchecked(overflow, bounds)`) | both |
| `@checked` | Every check on in this function, whatever the [profile](cli.md#profiles-another-languages-trade-offs) turns off elsewhere: for code that handles money or input from outside | none: it adds safety |

When to use which, measured on BinX's own benchmarks: [Fine-tuning](cli.md#fine-tuning-what-other-languages-offer-and-binxs-equivalents). In short: none of them until a measurement (`binx bench`, `binx profile`) points at one function, and then only on that function.

**The smallest functions are written out where they're called without asking**, like `fn area(self) -> Int { self.side * self.side }`, unless you say `@noinline` or `@cold`.

**`@inline` does the same for a bigger calculation**: a function that is one expression, after a few `let`s if need be, made of its parameters, fields, list items, arithmetic, `if`, the methods of `String`, `Bytes`, `Int` and `Float`, and other such functions. It's written out where it's called, and its parameters aren't copied or counted:

```binx
type Table {
  cells: List[Int]
  width: Int

  @inline
  fn at(self, row: Int, column: Int) -> Int {
    self.cells[row * self.width + column]
  }
}
```

A crash inside one still names its own line. With `binx test --coverage` it stays a call, so its lines are counted. In `binx profile`, its time is its caller's.

For anything bigger, `@inline` is a hint where LLVM compiles the function (number-crunching code and hot loops), and changes nothing elsewhere. There, BinX already inlines small helpers by itself.

### Rules for settings

- A setting goes on its own line, right above the function. On anything else (a `type`, a `let`) it's an error: "a setting like `@inline` goes right before a function".
- Unknown names and arguments are errors: `@fast` ("there is no setting `@fast`", with the list), `@inline(always)` ("`@inline` takes nothing in parentheses"), `@unchecked(speed)`.
- Each setting once: `@unchecked(overflow)` and `@unchecked(bounds)` on the same function is an error; write `@unchecked(overflow, bounds)`.
- Contradictions are errors: `@inline` with `@noinline`, `@checked` with `@unchecked`.
- `binx fmt` keeps them as written. Every error is in [Error messages](errors.md).

### Settings and safety

`@unchecked` is the only setting that can change what a program computes, so it can never hide:

- **Every setting that changes how code is built is printed** by `binx build`, `run`, `test` and `check`, with where it's written, and that can't be turned off:
  ```
  settings:
    @unchecked(overflow) on `checksum` (src/hash.bx:12)
  ```
- **`--strict` turns every `@unchecked` back on**, for tests and security audits.
- **`binx test` runs code with `@unchecked` twice**, once with every check on, and fails a test whose result differs: a test that passes only because a check is off is caught. See [`binx test`](cli.md#binx-test).
- **A package's `@unchecked` is ignored** unless your `binx.json` allows that package by name, so a dependency can't quietly turn off your program's checks: `"build": {"allow_unchecked": ["cobol"]}`.
- For the whole program, a [profile](cli.md#profiles-another-languages-trade-offs) (`"build": {"profile": "rust"}`) turns off what another language's fast build turns off, and `@checked` keeps one function fully checked. [Every setting](settings.md) lists everything else you can change, function by function or for the whole program.

### Text that is code

SQL injection, and its cousin in HTML (XSS), are the same mistake: somebody's text gets read as code. A setting on the function that reads the code makes it impossible to write by accident:

```
@sql(sql)
fn query(self, sql: String, values: List[String?]) -> List[Row]! {
```

Now `sql` takes only text **the program wrote itself**. Everything else is refused when you build:

```
error: this has text that the program didn't write, and `Conn.query` reads it as SQL
 --> orders.bx:8:49
  |
8 |   db.query("select * from orders where city = '{city}'", [])
  |                                                 ^^^^
  = help: give the value apart from the SQL, where the database never reads it as SQL: `where name = ?` (`$1` in PostgreSQL) and the value in the list. ...
```

If you use PHPStan or Psalm, this is their `literal-string`, built into the language.

**What the program wrote itself:**

- texts in quotes, and constants;
- numbers, dates as numbers, `true` and `false`, wherever they come from: `"limit {req_limit}"` is fine when `req_limit` is an `Int` (but text put together from the numbers of its bytes, with `Bytes.from_list` or a `List[Byte]`, isn't, unless they're written there);
- anything made only of those: joined texts, lists, Maps, a type's fields, `upper()`, `replace(...)`, `join(...)`;
- the answer of a function, when everything that goes into it is.

So a query can still be put together piece by piece:

```binx
import sqlite

// The words come from this function, whatever the visitor asked for.
fn order(by: String) -> String {
  match by {
    "price" -> "price"
    "name" -> "name"
    _ -> "id desc"
  }
}

fn search(db: sqlite.Conn, city: String, by: String, limit: Int) -> Int! {
  var sql = "select id from orders where city = ?"
  sql = sql + " order by {order(by)} limit {limit}"
  db.query(sql, [city]).len()
}

fn main() -> ! {
  let db = sqlite.open(":memory:")
  db.run("create table orders (id integer primary key, city text, name text, price int)")
  db.exec("insert into orders (city, name, price) values (?, ?, ?)", ["Laval", "latte", "525"])
  print(search(db, "Laval", "price; drop table orders", 10))
}
// prints: 1
```

**What isn't:** a request, a file, an environment variable, a database's answer, decoded JSON, a message from another process, and a parameter, since anybody can call the function. When a parameter *is* a piece of SQL, say so above your function too, and the check moves to its callers:

```
@sql(table)
fn count(db: sqlite.Conn, table: String) -> Int! {
  db.one("select count(*) as n from {table}", []).int("n") ?? 0
}
```

`count(db, "orders")` is fine; `count(db, req.path)` is an error.

**Where it is already:** the SQL of [`sqlite`](sqlite.md), and [`http.html`](stdlib.md#making-a-response). For HTML, `http.escape(text)` turns a visitor's text into text a page can hold: `http.html("<h1>{http.escape(name)}</h1>")`.

Use `@code(name)` for any other language inside a text: a search engine's queries, a script for another program.

#### `@trusted`: when you know better

Some text comes from outside and is still fine: a migration file from your own repository, or a name you checked letter by letter. Put that in a function of its own, and mark it:

```
// Our own files, shipped with the program.
@trusted(sql)
fn migration(name: String) -> String! {
  fs.read("migrations/{name}.sql")
}
```

`@trusted(sql)` counts for SQL only, `@trusted(html)` for HTML only, and `@trusted` alone for every kind. BinX believes it without looking, so keep such functions few and short. `grep -rn "@trusted"` finds them all for a review.

#### What it doesn't do

- It follows text through your program, not through other systems: SQL that a stored procedure builds is out of its sight.
- It says where text comes from, not whether the SQL is right. That's [another check](databases.md#sql-checked-when-it-compiles).
- A page sent with `http.bytes(..., "text/html")`, or a `Response` built by hand, isn't checked: use `http.html`.
- File paths aren't covered. For those, the [sandbox](sandbox.md) limits which folders the program reaches.
- It costs nothing when the program runs: it's all done while building.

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

- `#[Sensitive]` goes on its own line, above a `type` or a field; on a function, a method or an `enum` it's an error that says where it goes. `#[Tag(...)]` goes above almost anything ([its rules](#rules-for-tags)).
- BinX's own attributes are `#[Sensitive]`, `#[Tag(...)]` and `#[Mark]`; the others are [marks](#marks-of-your-own-mark) that a file or a package declares. Any other name is an error (`#[SensitiveParameter]` and `#[sensitive]` get "write it `#[Sensitive]`", `#[tag]` gets "write it `#[Tag(...)]`"), so a typo can't pass unseen.
- Each attribute once per field or type.
- `binx fmt` keeps them as written. `#[` can never start a comment, so it was reserved for attributes from the start.

## Marks of your own: `#[Mark]`

A package can add attributes too: `#[Model]` for a framework's models, `#[BelongsTo]` for a field that points to another type. In BinX they're called marks. It's what PHP does with classes that have `#[Attribute]`, except that BinX reads them when it compiles, so they cost nothing when the program runs.

**Whoever uses a mark** imports it and writes it above a type or a field:

```
import framework.{Model}

#[Model(table: "old_orders")]
type Order {
  id: Int
  city: String
}

let order = Order.find(1)      // a function that #[Model] added
```

**Whoever writes one** declares it as a type with `#[Mark]` above it, and says in `extend #[Model]` what every type with the mark gets. A whole program, in one file:

```binx
#[Mark]
type Model {
  table: String = ""
}

#[Mark]
type Label {
  text: String
}

extend #[Model] {
  // The SQL that a framework would send to the database.
  fn find_sql() -> String {
    "select {Self.columns} from {Self.table ?: Self.plural} where id = ?"
  }

  fn describe(self) -> String {
    var out: List[String] = []
    for f in Self.fields {
      if f.has(Label) {
        out.push("{f.get(Label).text}: {f.value}")
      } else {
        out.push("{f.name}: {f.value}")
      }
    }
    "{Self.type_name}, {out.join(", ")}"
  }
}

#[Model(table: "old_orders")]
type Order {
  id: Int

  #[Label(text: "ville")]
  city: String
}

#[Model]
type OrderLine {
  id: Int
  item: String
}

fn main() {
  print(Order.find_sql())
  print(OrderLine.find_sql())
  print(Order(1, "Montreal").describe())
}
// prints:
// select id, city from old_orders where id = ?
// select id, item from order_lines where id = ?
// Order, id: 1, ville: Montreal
```

### What `Self` is

Inside `extend #[Model]`, `Self` is the type that has the mark: `Order` in one copy of the functions, `OrderLine` in another. `-> Self!`, `List[Self]`, `Self(...)` and `Self.find(1)` all work.

| Written | Is |
|---|---|
| `Self.table` | The value of the mark: what the type wrote, or its default |
| `Self.type_name` | `"OrderLine"` |
| `Self.plural` | `"order_lines"`: the table its name suggests. English rules, and not all of them: for `Person`, write the table in the mark |
| `Self.columns` | `"id, item"`: the fields that a database column can hold. A list, a Map or another type with fields isn't one |
| `for f in Self.fields { ... }` | Once for each field |

In that loop:

| Written | Is |
|---|---|
| `f.name`, `f.type` | `"city"`, `"String"` |
| `f.optional`, `f.column` | Is it a `T?`? Can a database column hold it? |
| `f.value` | This field of `self`, with its own type |
| `f.has(Label)` | Does the field have this mark? |
| `f.get(Label).text` | A value of that mark. Ask `f.has(Label)` first: without the mark, it's an error |

### It's all done when the program compiles

- **Each type gets a copy of the functions**, with the text of `Self.table` and the like already in it. There's nothing to look up when the program runs, unlike PHP's reflection.
- **An `if` on what's known keeps only the branch that applies.** `if Self.soft { ... }` or `if f.has(Label) { ... }` leaves the other one out, so it can use a column that only some types have.
- **The copies are checked like code you wrote.** With a [`migrations/` folder](databases.md#sql-checked-when-it-compiles), their SQL is checked for each type, and a misspelled column is shown at your field:

```
error: the table `order_lines` has no column `itm`
 --> models/order_line.bx:9:3
  |
9 |   itm: String
  |   ^^^
  = help: did you mean `item`? (migrations/001.sql). `#[Model]` on `OrderLine` asks: select id, order_id, itm from order_lines where id = ?
```

- **A package's code never runs while your program compiles.** A mark only adds functions, which you can read in the package. (In Rust, a macro is a program that runs during the build, and may do anything you can.)

### Rules for marks

- The values of a mark are fixed: String, Int, Float, Decimal, Bool, an enum whose cases have no fields, a List of them, or optional. They're given like a type's: by name, or in order. One without a default must be given.
- **For a value that is one of a few, take an enum**: `kind: Kind = "plain"` in the mark, and `#[Option(kind: "size")]` where it's used, with [the case's text](language.md#an-enum-as-text). Another text doesn't compile, and the editor offers the right ones. `if f.get(Option).kind == "size"` is worked out when the program compiles.
- A value can't be called `type_name`, `plural`, `columns` or `fields`: `Self` has those already.
- **A function the type writes itself wins** over the one its mark adds, so a model can have its own `find`. A field with the name of an added function is an error.
- The functions are there wherever the type is: a file that uses `Order.find(1)` doesn't import the framework.
- `private fn` in `extend #[Model]` is only for the mark's other functions.
- The functions are checked for the types that have the mark. While you write a package, have a type with it in your tests.
- `break` and `continue` can't leave a loop over `Self.fields`: it's written out once per field.

## Tags: `#[Tag(...)]`

A tag labels a part of your code, so you can list every place with that label later: every SQL query, every payment step, every place that writes a file. It changes nothing in the program and costs nothing when it runs: it's for people (and tools) reading the code.

```binx
import postgres

#[Tag(sql, payments, title: "Refund an order", description: "Runs in the refund job; must stay safe to run twice")]
fn refund(db: postgres.Conn, id: Int) -> ! {
  #[Tag(sql)]
  db.exec("update orders set state = 'refunded' where id = $1", ["{id}"])?
}

fn report(db: postgres.Conn) -> ! {
  #[Tag(sql, reports, title: "Orders by city")]
  let rows = db.query("select city, count(*) from orders group by city", [])?
  print(rows.len())
}
```

Inside the parentheses:

- **One or more names** first: `sql`, `payments`, `db.read`. Lowercase letters, digits, `_`, `-` and `.`, starting with a letter.
- Then, if you like, **`title:`** and **`description:`**, each in quotes, each once.

A tag goes on its own line, right above what it marks: a function, a method, a type, a field, a constant, an `enum`, or **any single statement** inside a function (a query, a call, an `if`). Blank lines and comments may come between. It's the one attribute that can mark a statement, because it changes nothing there.

### Listing them: `binx tags`

```text
$ binx tags
Tags in this project:
  payments  1 place
  reports   1 place
  sql       3 places

Where one is used: binx tags payments

$ binx tags sql
Tagged sql: 3 places

  billing.bx:4  fn refund(db: postgres.Conn, id: Int) -> ! {
      Refund an order
      Runs in the refund job; must stay safe to run twice
      also tagged payments
  billing.bx:6  db.exec("update orders set state = 'refunded' where id = $1", ["{id}"])?   (in refund)
  billing.bx:11  let rows = db.query("select city, count(*) from orders group by city", [])?   (in report)
      Orders by city
      also tagged reports
```

| | |
|---|---|
| `binx tags` | Every tag in the project, with how many places use it. |
| `binx tags sql` | Each place tagged `sql`: the file and line of the code it marks, that line, the function it's in, its title and description, and its other tags. |
| `binx tags sql payments` | Places with **all** of those tags. |
| `--json` | The same as JSON (`tags`, `title`, `description`, `file`, `line`, `tag_line`, `marks`, `in`), for editors, scripts and AI tools. |
| `--all` | Also look in downloaded packages (`.binx/`). By default only your project's own files are read. |
| `--in <folder>` | Look in another folder than the current one. |

It reads every `.bx` file under the folder (skipping hidden folders, `target` and `node_modules`), so it finds tags in files the program doesn't import yet too.

### Rules for tags

- Checked like code: a name that isn't one, a name or an option written twice, an option other than `title:` and `description:`, text not in quotes or empty, a missing `)]` are errors, with the message saying what to write.
- On its own line (a `//` comment may follow it), and above something: a tag with nothing after it before the block's `}` is an error ("this tag marks nothing"). It can't go inside `(...)` or `[...]`.
- `binx fmt` keeps it exactly as written.
- It never changes what the program does: removing every tag gives the same program, byte for byte.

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
