# Language reference

- [Source files](#source-files)
- [Keywords](#keywords)
- [Comments and lines](#comments-and-lines)
- [Values and types](#values-and-types)
- [Variables](#variables)
- [Functions](#functions)
- [Your own types](#your-own-types)
- [Lists](#lists)
- [Strings](#strings)
- [Optionals and `none`](#optionals-and-none)
- [Control flow](#control-flow)
- [`match`](#match)
- [Operators](#operators)
- [Modules and `import`](#modules-and-import)
- [Methods](#methods)
- [Functions as values](#functions-as-values)
- [Processes and channels](#processes-and-channels)
- [JSON](#json)
- [Built-in functions](#built-in-functions)
- [Errors the compiler catches](#errors-the-compiler-catches)

## Source files

A BinX file ends in `.bx` and is UTF-8 text. At the top level a file holds only:

- `import name` lines
- `type`, `enum` and [`interface`](generics-and-interfaces.md) declarations, and `extend`, which adds functions to a type
- `fn` declarations, each optionally preceded by settings like `@unchecked`
- [constants](#constants-let-outside-functions): `let MAX_LINES = 50`
- `export` lines, in the main file of a [package](packages.md)

A program starts at `fn main()`, which takes no parameters and returns nothing, or at `fn main() -> !` if it can fail. Functions and types can be used before they're declared.

## Keywords

| Keyword | Meaning |
|---|---|
| `fn` | Declares a function: `fn name(a: Int) -> Int`. Also used to write a function type: `fn(Int) -> Bool`. |
| `let` | Declares a variable that can't change. |
| `var` | Declares a variable that can change. |
| `type` | Declares your own type, a record with named fields. |
| `enum` | Declares a type whose value is one of several cases, each with its own fields: `enum Shape { ... }`. |
| `if` / `else` | Conditionals: `if x > 3 { ... } else if ... { ... } else { ... }`. `if` is also an expression. |
| `while` | Repeats while a condition is `true`. |
| `for` / `in` | Loops over a list, a Map, a range (`0..10`) or a channel. |
| `break` / `continue` | Leave the loop, or go to its next turn. |
| `return` | Leaves a function early, with a value if the function has one. |
| `match` | Picks a branch by value. Every case must be handled. |
| `none` | The missing value of an optional type (`T?`). |
| `true` / `false` | The two `Bool` values. |
| `and` / `or` / `not` | Boolean logic. `and` and `or` short-circuit. |
| `import` | Loads a module: `import http` or `import shapes`. |
| `spawn` | Runs a function call as a new lightweight process. |
| `interface` | Declares what a type must be able to do, for [code that takes any type that can](generics-and-interfaces.md). |
| `extern` | Declares a function implemented in C, in the folder `c` ([Using C libraries](c-libraries.md)). |

Not keywords, but special names: `self`, the value a method is called on; `private`, before a `fn`, `type`, `enum` or field only its file may use; `extend`, which [adds methods](#adding-methods-to-other-types-extend) to another type; `implements`, which says that a type has the functions of an [interface](generics-and-interfaces.md#interfaces); `catch`, which handles a failure; `select`, before a `{`, which [waits for the first of several channels](concurrency.md#waiting-for-the-first-of-several-select); `some` in `match` patterns, and `ok` and `err`, the two cases of every result; `_` (the wildcard pattern); the built-in functions `print`, `channel`, `channel_named`, `panic`, `error`, `assert`, `assert_eq`, `dump` and `dd`; and the built-in types `Int`, `Float`, `Decimal`, `Bool`, `String`, `Bytes`, `List`, `Map`, `Channel`, `Process`, `Json`, `Error` and `Failure` (and `Byte`, only as `List[Byte]`).

Words BinX deliberately doesn't have: `null` and `nil` (the compiler explains `none` instead), `class`, `this` (a method uses `self`), `async`/`await`, `try` and `throw` (a failure is a result, handled with `catch`: see [Errors](#errors-t-catch-and-failure-kinds)), and the symbols `$`, `;`, `&&` and `||`. `!` appears only in types (`User!`): negation is `not`.

### Reserved words

From edition 2027 (see [Editions](#editions)), these words can't name your variables, parameters, functions, types or enum cases. BinX keeps them for features to come, so adding those features later breaks nobody. Each stands for a feature BinX might add:

| Word | Kept for |
|---|---|
| `as` | type conversions |
| `const` | values fixed when the program compiles |
| `defer` | cleanup when a block ends |
| `impl` | (BinX's word is `implements`) |
| `interface` | (no longer kept: it declares an [interface](generics-and-interfaces.md)) |
| `is` | testing which case a value is |
| `macro` | code that writes code when compiling |
| `pub` | the public part of a package |
| `select` | (no longer kept: it [waits for the first of several channels](concurrency.md#waiting-for-the-first-of-several-select)) |
| `trait` | (BinX's word is `interface`) |
| `unsafe` | direct memory access for hardware |
| `where` | conditions on shared behavior |
| `yield` | generators |

They stay allowed where they can't be mistaken for a keyword: as field names (`select: Int` in a type, `Job(select: 2)`) and after a dot (`job.select`, `lib.select()`). Not reserved, on purpose: the words of features BinX doesn't want (`class`, `try`, `null`, `async`, `goto`), and common names that would break a lot of code for little gain (`test`, `default`, `case`, `loop`).

## Editions

An edition is the set of rules your code is written in. It's not the compiler's version:

- **New compiler versions** (0.2, 0.3, later 1.1, 1.2) bring new functions, new syntax, better messages and faster code. From 1.0 on, they never break your code ([until then](stability.md), some features may change).
- **[The promise](stability.md):** a change that would break code only enters an edition if `binx upgrade --fix` can make it for you.
- **A new edition** comes only with a change that would break existing code, such as a word becoming a keyword or an operator changing what it does. Such changes are collected and released together, every few years.

BinX starts with one edition, **2027**, the year of its first release. One compiler will know every edition and read each module in its own, so a project on a future edition can use a package still on 2027, in one program, and 2027 code keeps compiling unchanged with every newer compiler. Where a rule differs between editions, code in the older edition is translated to the newest form as the compiler reads it, so everything after that knows only the newest language: older editions never slow down the compiler's work or your program, and each difference is tested in both editions.

Your project names its edition in [`binx.json`](packages.md#binxjson):

```json
{ "name": "shop", "edition": "2027" }
```

- `binx init` starts new projects on the newest edition.
- A `binx.json` without `"edition"` is on 2027, the first.
- A file outside any project, the standard library and the playground use the newest edition.
- `binx --version` lists the editions the compiler knows: `binx 0.1.0 (edition 2027)`.

When a new edition comes, moving a project up is its own choice: [`binx upgrade`](cli.md#binx-upgrade) lists what would change and why, and `binx upgrade --fix` makes the changes and sets the new edition, showing them first. Today it renames names that use a [reserved word](#reserved-words), for code pasted in from elsewhere.

What each edition changed:

| Edition | Changes |
|---|---|
| 2027 | The first. The [reserved words](#reserved-words) can't name what you declare. |

## Comments and lines

```
// A comment runs to the end of the line.
# So does this one.
let total = price * quantity   // also after code

/*
   A block comment, over as many lines as you like.
*/
let tax = total * 15 / 100 /* or inside a line */
```

- `//`, `#` and `/* */` all work. `/* */` comments don't nest.
- **BinX's own code writes `//`**, and keeps `#` for attributes (`#[...]`), so a comment and an attribute never look alike. `#` comments keep working.
- A `/* */` comment over several lines ends a statement like a line break does.
- `#[` starts an attribute, like [`#[Sensitive]`](#hiding-secrets-sensitive), so it can't start a comment: write `# [note]` with a space. Settings on a function are written `@name`, like `@unchecked`.
- `binx fmt` keeps every comment, and the lines inside a `/* */` exactly as written.
- The comments right above a function or a type are its documentation: an editor shows them when you hover its name, whichever kind they are. A common style is `/* */` for a long explanation (a file's header, a note with an example in it) and `#` for a short note; the [postgres package](https://github.com/binx-packages/postgres/blob/main/postgres.bx) is written that way.

Each statement sits on its own line, and no semicolons are needed. A line that ends with a comma or `=` goes on to the next one, and so does everything inside `(...)` or `[...]`. A line that **starts** with `.` continues the one before, so a chain of calls can put one call per line. The [grammar](spec-grammar.md#31-when-the-lexer-emits-nl) lists every case.

```
let users = [
  User("Ana", 31),
  User("Rui", 17),
]
let reminder = queue.job("remind", "{cart.id}")
  .delay(3_600_000)        // comments and blank lines can go between
  .tries(5)
```

### Long calculations

**A calculation ends at the end of its line. To write it over several lines, put it in parentheses:**

```
let total = (
  price
  + shipping
  - discount
  + tax
)

if (
  user.active
  and user.paid
) {
  ship(order)
}
```

The sign can be at the start of each line or at the end: until the `)`, a new line means nothing. Without the parentheses, BinX stops and tells you, because the line after could be code of its own:

```
let total = price
  - discount        // error: the result of this line goes nowhere
```

In many languages that second line is calculated and thrown away, and the customer never gets the discount. When a line ends with the sign (`price +`), what you mean is clear, and `binx check --fix` writes the parentheses for you.

### A calculation only calculates

Three rules keep a calculation easy to read:

- **Its result goes somewhere.** `price * 2` or `price == 5` alone on a line is an error (did you mean `price = 5`?). A call can stand alone: `save(order)` may be there for what it does.
- **It doesn't change variables.** `stock + (if sold { stock = 3 ... })` would depend on which side is read first.
- **It isn't left halfway.** No `break`, `continue` or `return` in the middle of one.

An `if`, `match` or `catch` that is the **whole** value may do all of that, so the way out is one line more:

```
for code in codes {
  let price = match find(code) {
    some(p) -> p
    none -> continue
  }
  total += price * 2
}
```

`total += match ... { none -> continue }` works too, and `f()?` can be anywhere: passing a failure up is what it's for. A block inside a calculation can have variables and loops of its own.

Blocks are written in curly braces: `fn main() {` ... `}`. The `{` goes at the end of the line that opens the block, and `else` goes right after the `}`: `} else {`. A `{` or `else` on a line of its own still compiles, and `binx fmt` moves it up, so all BinX code looks the same. Parentheses around a condition are optional: `if x > 3 {` and `if (x > 3) {` are the same. Indentation is only for readers; the convention is two spaces, and `binx fmt` applies it.

## Values and types

| Type | Values | Notes |
|---|---|---|
| `Int` | 64-bit signed whole numbers: `-9223372036854775808` to `9223372036854775807` | Literals may use `_`: `1_000_000`. Overflow stops the program unless built with `--unchecked`. |
| `Float` | 64-bit floating-point numbers: `3.14`, `-0.5`, `2e9`, `1.5e-7` | IEEE 754, the usual format. See [Numbers](#numbers). |
| `Decimal` | Exact base-10 numbers: `19.99`, `0.05` | For money. Up to 38 digits. See [Decimal](#decimal). |
| `Bool` | `true`, `false` | |
| `String` | Immutable UTF-8 text: `"hello"`, `'hello'` | See [Strings](#strings). |
| `Bytes` | Raw bytes, 0 to 255 each, not necessarily text | For binary files and mainframe records. See [Bytes](#bytes). |
| `List[T]` | `[1, 2, 3]` | Items all have type `T`. |
| `Map[K, V]` | `{"Ana": 31, "Rui": 25}` | Keys (`Int` or `String`) to values, in insertion order. See [Maps](#maps). |
| `T?` | A `T`, or `none` | See [Optionals](#optionals-and-none). |
| `Channel[T]` | Made by `channel()` or `channel(1000)` | Passes values between processes. |
| `fn(A, B) -> R` | The name of a function | See [Functions as values](#functions-as-values). |
| your own `type` | `User(name: "Ana", age: 31)` | |
| `Json` | Any JSON-encodable value | Only as a function parameter type; see [JSON](#json). |

**Types never convert silently.** `"1" == 1` and `"total: " + 5` are compile errors. Use interpolation instead: `"total: {5}"`.

**Everything is a value.** Assigning or passing a list, a Map or your own type makes a logical copy, so changing the copy never changes the original:

```
var a = User("Ana", 31)
var b = a
b.age = 40
print(a.age)    // 31
```

Copies are cheap: they share memory until one side changes (copy-on-write).

## Variables

```
let name = "Ana"           // immutable; the type (String) is inferred
var count = 0              // mutable
count += 1
var ids: List[Int] = []    // a type annotation is needed when the value doesn't decide it
var found: User? = none
```

- Every variable needs a starting value.
- Assigning to a `let` variable is a compile error. Assigning to a field (`user.age = 3`) or list item (`xs[0] = 3`) needs the root variable to be a `var`.
- Compound assignment: `+=`, `-=`, `*=`, `/=`, `%=`. They work on variables, fields and list items: `xs[0] *= 2`, `user.age += 1`.
- `i++` and `i--` add or subtract 1. They're statements of their own, on their own line, never part of an expression: `let j = i++` is an error, which avoids the classic "was it incremented before or after?" confusion.
- **A call's answer nobody uses is an error** too: see [An answer nobody uses](#an-answer-nobody-uses).
- **Unused variables are errors**: a `let` or `var` whose value is never used stops the build. A plain assignment (`y = 3`) doesn't count as using it. Remove the variable, or start its name with `_` (`let _reply = conn.read()`) when ignoring a value is intended, or write `let _ = conn.read()` (a block can have any number of those). `binx check --fix` removes them for you after showing the change (see [cli.md](cli.md#binx-check)). Function parameters and `for` loop variables are exempt.
- A name can't be declared twice in the same block. An inner block (inside `if`, `for` and so on) may declare a new variable with the same name; it hides the outer one until that block ends.
- Function parameters are immutable.

### Constants: `let` outside functions

A `let` at the top of a file, outside every function, is a constant: a value fixed when the program compiles, used anywhere in that file, and from other files as `module.NAME`.

```
let MAX_LINES = 50
let GREETING = "Bonjour"
let TAX_RATE: Decimal = 14.975              // without the type, 14.975 is a Float
let PROVINCES: List[String] = ["QC", "ON"]  // write the type when it can't be read from the value
let SECONDS_PER_DAY = 24 * 60 * 60          // arithmetic on constants is fine
let SHOP = Address("Montreal", zip: "H2X")  // a value of your own type

type Address {
  city: String
  zip: String
}

fn main() {
  print("{GREETING} from {SHOP.city}: {SECONDS_PER_DAY}s a day")
}
```

- **One word for "a name that never changes"**: `let`, inside or outside functions. There's no `const` keyword, so two spellings can't drift apart.
- **The value must be known when the program compiles:** numbers, text, `true`/`false`, `none`, values of your own types and enums, lists and maps of them, other constants, and arithmetic on all of these. Calling a function (`time.now()`, `fs.read(...)`) is an error: a value that comes from running the program belongs in a function.
- **No `var` outside functions.** BinX runs many processes at once, and one value they all change would be a data race. For a value that changes, give it one owner: a process, or `process.put` for values that follow the work (see [concurrency.md](concurrency.md)).
- **A constant's name can't be reused** for a variable, parameter or loop variable in the same file: `MAX` always means the constant. The compiler says so if you try.
- **Constants cost nothing:** the compiler writes a number, a text or `true`/`false` in each place that uses it. A list, a map or a value of your own type is made once, at its first use, and every process reads the same one.
- **A table is as quick as its numbers:** a function that looks things up in a constant list of numbers (`DAYS[month]`), or in the bytes of a text (`"0123456789".byte(n)`), gets the fastest code, where the compiler knows each item and the length. So a check that the index is inside the list often disappears.
- By convention, constants are written in capitals: `MAX_LINES`, `DEFAULT_CITY`.

## Functions

```
fn add(a: Int, b: Int) -> Int {
  a + b                       // the last expression is the result
}

fn greet(name: String) {        // no `->`: returns nothing
  print("Hello, {name}")
}

fn sign(n: Int) -> Int {
  if n < 0 {
    return -1                 // `return` leaves early
  }
  if n == 0 {
    0
  } else {
    1
  }
}
```

- Parameters always have types; the return type follows `->`.
- A function with a return type must produce a value on every path. If the last expression is an `if`, it needs an `else`. The compiler rejects a function that can reach its end without a value.
- At most 8 parameters for now (the compiler says so where the function is written); for more, group them into a `type`.
- Function names must be unique in a module: there's no overloading.
- Calls can name their arguments only when creating a value of your own type: `User(name: "Ana", age: 31)`.

### Settings on a function: `@inline`, `@unchecked`, ...

A line starting with `@` right before `fn` changes how that one function is compiled, and nothing else. They're written in the code so a program doesn't depend on someone remembering a command-line flag.

```
@inline
fn packed_digit(x: Int) -> Int {
  (x >> 4) * 10 + (x & 15)
}

@unchecked(overflow)            // overflow wraps around here; indexes are still checked
fn checksum(data: Bytes) -> Int {
  var sum = 0
  for i in 0..data.len() {
    sum = sum * 31 + data.byte(i)
  }
  sum
}
```

| Setting | What it does | Safety |
|---|---|---|
| `@inline` | Asks to copy the function into every place that calls it (no call cost; checks often fold away there) | none lost |
| `@noinline` | Asks never to do that (keeps a rarely used function out of a hot loop) | none lost |
| `@ignorable` | A call may leave its answer unused (see [below](#an-answer-nobody-uses)) | none lost |
| `@endless` | Its one `while true` is the work the program does until it's turned off: allowed in a [critical program](critical-mode.md#the-one-loop-that-never-ends-endless), where every other loop needs a maximum | none lost |
| `@sql(name)`, `@html(name)`, `@code(name)` | That parameter takes only text the program wrote itself, never a visitor's (see [Text that is code](attributes.md#text-that-is-code)) | none lost |
| `@trusted` | The function's answer counts as such text | that check, for its answer |
| `@cold` | Says the function rarely runs (an error path), so the code around its calls is laid out for the usual case | none lost |
| `@unchecked(overflow)` | Integer `+ - *`, negation and `/` aren't checked in this function: an overflow wraps around instead of stopping the program, and a shift count is taken modulo 64. Division by zero still stops. | a wrong number instead of a stop |
| `@unchecked(bounds)` | List indexes and byte positions aren't checked in this function. As in C | a bad index reads or writes outside the list |
| `@unchecked` | Both | both |
| `@checked` | Every check on in this function, whatever the [profile](cli.md#profiles-another-languages-trade-offs) turns off elsewhere (for code handling money or outside input) | none lost: it adds safety |

- **Every setting that changes how code is built is printed** by `binx build`, `run`, `test` and `check`, with where it's written, and that can't be turned off:
  ```
  settings:
    @unchecked(overflow) on `checksum` (src/hash.bx:12)
  ```
- **`--strict`** turns every `@unchecked` back on (for tests and security audits), and **`binx test` runs code with `@unchecked` twice**, once with every check on, and fails a test whose result differs: a test that only passes because a check is off. See [`binx test`](cli.md#binx-test).
- **A package's `@unchecked` is ignored** unless your project's `binx.json` allows that package by name, so a dependency can't quietly turn off your program's checks: `"build": {"allow_unchecked": ["cobol"]}`.
- The speed hints (`@inline`, `@noinline`, `@cold`) decide whether a small calculation is written out where it's called ([which ones](attributes.md#every-setting)), and how LLVM compiles the function (number-crunching code and hot loops). They never change what a program does.
- For the whole program, a [profile](cli.md#profiles-another-languages-trade-offs) (`"build": {"profile": "rust"}` in `binx.json`) turns off what another language's fast build turns off, and `@checked` keeps one function fully checked. `--unchecked` on the command line is for experiments. Prefer `@unchecked(...)` on the one function that needs it, and only after a measurement says so.

Every setting and attribute on one page, with their equivalents in other languages: [Settings and attributes](attributes.md). How these compare with other languages' tuning, and when each pays off: [Fine-tuning](cli.md#fine-tuning-what-other-languages-offer-and-binxs-equivalents).

## Your own types

```
type User {
  name: String
  age: Int
  email: String?
  tags: List[String]
}

let a = User(name: "Ana", age: 31, email: none, tags: ["admin"])   // named
let b = User("Rui", 17, "rui@mail.com", [])                       // in order
let c = User("Bia", 25, email: none, tags: [])                    // some in order, then by name
print(a.name)
```

- **Fields go one per line**, as above. Commas between them work too, for a short type on one line: `type Point { x: Float, y: Float }`. `binx fmt` puts them back one per line.
- Give every field a value: in the order of the type, by name (in any order), or the first ones in order and the others by name. Fields with a default (below) can be left out: the last ones, or any of them when what follows has names: `Order(5, city: "Laval")`.
- A field or a method can have any word as its name, even one of the language's own: `type: String` for JSON's `"type"`, then `event.type` and `Event(type: "left")`. (Variables, parameters and functions can't: `let type = 1` is an error.)
- Read fields with `.`. Change them with `.` on a `var`: `user.age += 1`.
- A type can't contain itself directly (it could never be created), but `next: Node?` and `children: List[Node]` are fine.
- As many fields as you need.
- A type can also have **methods**, written inside it after its fields: see [Methods](#methods).

### Default values

A field can have a default, written after its type. A value can then leave that field out:

```
let FREE_SHIPPING = 0

type Order {
  city: String = "Montreal"
  cents: Int
  shipping: Int = FREE_SHIPPING
  lines: List[String] = []
  note: String? = none
}

let a = Order(cents: 1200)                 // city "Montreal", shipping 0, no lines, no note
let b = Order(cents: 500, city: "Laval")   // a default is replaced by giving the field
let c = Order("Quebec", 900)               // in order: the last ones left out
```

- **By name, any of them; in order, the last ones.** `Order("Quebec", 900)` leaves out `shipping`, `lines` and `note`. To leave out `city` and give `cents`, name them.
- **A type can grow without breaking anyone.** A new field **at the end, with a default,** changes nothing for the code that already builds the type. In the middle, it would move the values of code that builds it in order.
- **A field without a default must be given.** `Order(city: "Laval")` stops with "`Order` needs a value for `cents`".
- **A default is a fixed value**, the same every time: a literal, a constant, `none`, `[]`, `{}`, lists and maps of them, an enum case, a type built from them (`Line(sku: "none")`), arithmetic and text with `{CONSTANT}` in it, and methods on such values (`"".to_bytes()`). Never a call of your own function (`created: Time = time.now()` is an error): building a value runs no hidden code. For a value worked out each time, write a function that builds the type.
- **Each value gets its own copy.** Two orders built with the default `lines` don't share a list: adding a line to one leaves the other alone.
- **Defaults follow the type to other files**: `shop.Order(cents: 1200)` uses the defaults written in `shop`, with the names they have there.
- **No cost.** Leaving a field out is exactly the same as writing its default in the call.

## Enums

An enum is a value that is one of several cases. Each case can carry its own fields:

```
enum Payment {
  Cash
  Card(last4: String, cents: Int)
  Transfer(bank: String, reference: String, cents: Int)
}

let a = Card("4242", 1250)                                      // fields in order
let b = Transfer(bank: "Desjardins", reference: "QC-17", cents: 9900)   // or by name
let c = Cash                                                    // a case without fields

fn describe(p: Payment) -> String {
  match p {
    Cash -> "cash"
    Card(last4, cents) -> "card ending {last4}: {cents} cents"
    Transfer(bank, _, cents) -> "transfer from {bank}: {cents} cents"
  }
}
```

- **One case per line.** Commas between them work too (`enum Size { Small, Medium, Large }`), and `binx fmt` puts them back one per line. A case is a name, followed by its fields in parentheses if it has any.
- **Create a value by naming its case**, like a type: `Card("4242", 1250)`, or `Cash` for a case without fields. From another module, write the module first: `shapes.Circle(2.0)`.
- **`match` reads the fields**, in order: `Card(last4, cents)`. Use `_` for a field you don't need, or write just `Card` to match the case without reading its fields.
- **`match` must handle every case** (or end with `_ -> ...`). Add a case to an enum later, and the compiler lists every `match` that doesn't handle it yet, with the cases it's missing.
- **An enum can contain itself**, like an expression tree: `Add(left: Expr, right: Expr)`. One of its cases must not, or no value could ever be created.
- **An enum can have methods**, written after its cases, exactly as in a type: see [Methods](#methods).
- **Compare them with `==`:** `status == Waiting`, or `payment == Card("4242", 1250)` (see [Comparing](#comparing-with-)).
- **An enum whose cases have no fields has a text**, for strings, JSON and databases: see [the next section](#an-enum-as-text).

Enums cost little: a value is one pointer, the case is told apart by the value's own type descriptor (no extra tag field), and `match` checks the case with a single comparison. `==` does too, when no case has fields or the one you name has none (`order.status == Paid`); a value of an enum whose cases have no fields is never copied or counted. A full example is `examples/enums.bx`.

### An enum as text

When none of its cases has fields, an enum has a text for each case: the one you write after `=`, or the case's name.

```binx
import json

enum Status {
  Pending = "pending"
  InTransit = "in_transit"
  Lost                        // its text is "Lost"
}

type Order {
  id: Int
  status: Status = Pending
}

fn main() -> ! {
  let order = Order(17, InTransit)
  print("order {order.id} is {order.status}")   // order 17 is in_transit
  print(json.encode(order))                     // {"id":17,"status":"in_transit"}

  let back: Order = json.decode("\{\"id\": 18, \"status\": \"Lost\"}")
  print(back.status)                            // Lost

  let asked = Status.from("in_transit")         // InTransit, or an Invalid
  for s in Status.all() {
    print("{s.text()} {s == asked}")
  }
}
```

| Write | It gives |
|---|---|
| `"{status}"`, `print(status)` | its text |
| `status.text()` | its text, as a `String` |
| `Status.from(text)` | a `Status!`: the case with exactly that text, or an `Invalid` that says what it can be (`Status must be one of pending, in_transit, Lost`) |
| `Status.all()` | a `List[Status]` of every case, in the order written |

**Write the text where the enum is expected**, and it's that case. The compiler checks it, and the editor offers the texts as soon as you open the quotes:

```binx
enum Locale {
  English = "en"
  BrazilianPortuguese = "pt-BR"
  CanadianFrench = "fr-CA"
}

fn greeting(locale: Locale) -> String {
  match locale {
    "pt-BR" -> "Olá"
    "fr-CA" -> "Allô"
    "en" -> "Hello"
  }
}

fn main() {
  print(greeting("fr-CA"))                       // the same as greeting(CanadianFrench)
  let mine: Locale = "pt-BR"
  print("{mine == "pt-BR"} {mine == "en"}")      // true false
}
```

```binx-error
// error: "pt-BT" isn't a Locale
enum Locale {
  English = "en"
  BrazilianPortuguese = "pt-BR"
}

fn greeting(locale: Locale) -> String {
  "{locale}"
}

fn main() {
  print(greeting("pt-BT"))                       // help: did you mean "pt-BR"?
}
```

It works wherever the type is known: an argument, a field, a `let` with its type, a list or a Map of them, a result, a comparison and the arms of a `match`. It costs nothing: the compiler puts the case there. Only a text written in the code does it. One that arrives while the program runs (a visitor's, a file's) may be anything, so it's read with `Locale.from(text)`, which can fail.

The text is what the enum is everywhere outside the program: in [JSON](stdlib.md#json), in [forms and addresses](web.md#filling-a-type), in [SQL and database rows](databases.md#enums), and in [settings from variables](stdlib.md#env-environment-variables-and-env-files). A text that isn't one of its own never gets in.

- **Rename a case freely.** With `= "paid"` written, what's in your database and in other people's JSON stays the same. Without it, the name is the text, and renaming the case changes it.
- **Two cases can't have the same text**, and it must be a plain text in quotes: a number is written `High = "2"`.
- **Your own functions win.** An enum that has its own `text`, `from` or `all` (or gets one from an `extend`) keeps it, and nothing else changes: `"{status}"` and JSON still use the text after the `=`.
- **As a Map's key, use the text:** `counts[status.text()]`, in a `Map[String, Int]`.
- **An enum with a case that has fields has no text**, since the fields would be lost: write a `match` that says what each case is. `dump` shows any enum.

It costs nothing in a program that doesn't use it. Where it's used, reading the text of a case is one step, and JSON with an enum is a little faster than with a `String`: nothing is escaped or copied.

**A program holds only the cases it uses.** With a package that knows many languages, `inflect.language("fr")` brings the French words, and no others: the compiler follows each case written in your code through the functions it's given to, and leaves out the arms of a `match` that none of them reaches. When a case is only known while the program runs (`Locale.from(text)`), or the function is used as a value, every arm stays.

## Types and functions for any type: `[T]`

`List[Int]` and `List[City]` are one type with a blank filled in, and you can write your own: `T` is the blank, and each use says or shows what it is.

```binx
type Shelf[T] {
  items: List[T]
  label: String = ""
}

fn first_or[T](items: List[T], fallback: T) -> T {
  items.first() ?? fallback
}

fn main() {
  let shelf: Shelf[String] = Shelf(["Montreal", "Laval"])
  print(first_or(shelf.items, "nowhere"))
}
```

An `interface` lists what a type must be able to do, and a type says that it does with `implements`. Code can then take anything that does:

```binx
interface Priced {
  fn price(self) -> Int
}

type Coffee implements Priced {
  cents: Int

  fn price(self) -> Int {
    self.cents
  }
}

fn sum_of(items: List[Priced]) -> Int {
  var sum = 0
  for i in items {
    sum += i.price()
  }
  sum
}
```

[Generics and interfaces](generics-and-interfaces.md) explains both from the start: what they're for, everything they can do, and which one you need.

## Lists

```
var xs = [3, 1, 2]
xs.push(4)                 // only on a `var`
print(xs.len())            // 4
print(xs[0])               // 3; indexes start at 0
xs[1] = 10
for x in xs {
  print(x)
}
for i in 0..xs.len() {
  print("{i}: {xs[i]}")
}
```

- `xs[i]` outside `0 .. xs.len() - 1` stops the program with `list index out of bounds`. That doesn't apply under `--unchecked`; see [security](security.md).
- An empty list needs its type from somewhere: `var xs: List[Int] = []`.
- `==` compares two lists item by item: `[1, 2] == [1, 2]` is `true`.

### The list tools

Everything a List can do, besides `len`, `push` and `join`:

| Tool | What it does |
|---|---|
| `xs.contains(v)` | Is `v` in the list? |
| `xs.find(v)` | Where `v` is first (`Int?`): `none` if it isn't there |
| `xs.first()`, `xs.last()` | The first or the last item (`T?`): `none` if the list is empty |
| `xs.map(change)` | A new list with what `change` gives for each item |
| `xs.filter(keep)` | A new list with the items for which `keep` says `true` |
| `xs.slice(a, b)` | A new list with the items from `a` up to, but not including, `b` |
| `xs.sort()` | Sorts numbers and text, smallest first |
| `xs.sort_by(key)` | Sorts anything by a number or a text that `key` gives for each item |
| `xs.sort_with(before)` | Sorts by your own rule: does the first item go before the second? |
| `xs.reverse()` | The same items, back to front |
| `xs.pop()` | Takes the last item out and gives it (`T?`): `none` if the list is empty |
| `xs.append(more)` | Adds all the items of another list of the same type at the end |
| `xs.insert(i, v)` | Puts `v` at position `i`, and moves the rest along; `i` can be `xs.len()` |
| `xs.remove_at(i)` | Takes the item at `i` out and gives it |
| `xs.truncate(n)` | Keeps the first `n` items; a shorter list stays as it is |

`sort` to `truncate`, and `append`, change the list itself, so it must be in a `var`. Copies made before keep what they had, as always.

```binx
fn main() {
  var cities = ["Montreal", "Laval", "Quebec"]
  cities.sort()
  print(cities.join(", "))                  // Laval, Montreal, Quebec
  print(cities.contains("Laval"))           // true
  print(cities.find("Quebec") ?? -1)        // 2

  cities.insert(0, "Gatineau")
  cities.append(["Lévis", "Granby"])        // both at the end
  cities.truncate(4)
  print(cities.pop() ?? "nobody")           // Quebec
  print(cities.remove_at(1))                // Laval
  print(cities.join(", "))                  // Gatineau, Montreal
  print(cities.slice(0, 1).join(", "))      // Gatineau
  print(cities.first() ?? "empty")          // Gatineau
}
```

A position that isn't in the list stops the program for `slice`, `insert` and `remove_at`, as `xs[i]` does.

**A list made from another.** `map` gives each item's replacement, `filter` keeps some of them, and one can follow the other:

```binx
type Order {
  city: String
  cents: Int
}

fn main() {
  let orders = [Order("Montréal", 525), Order("Laval", 1_250), Order("Montréal", 890)]

  let cities = orders.map(fn(o) => o.city)
  print(cities.join(", "))                  // Montréal, Laval, Montréal

  let large = orders.filter(fn(o) => o.cents > 800)
  print(large.len())                        // 2

  let lines = orders
    .filter(fn(o) => o.city == "Montréal")
    .map(fn(o) => "{o.cents / 100} $")
  print(lines.join(", "))                   // 5 $, 8 $
}
```

- The list itself stays as it is, so it can be in a `let`.
- A function of your own goes by its name: `orders.map(receipt)`.
- Over several lines: `orders.map(fn(o) {`, the lines, and `})`. With a `return` in it, `map` needs to know what it gives: `fn(o) -> String {`.
- **When the function can fail, so can the call.** `let orders = ids.map(load)`, where `load` gives an `Order!`, stops at the first failure and passes it up, as any call does; `ids.map(load) catch e { ... }` handles it. To go on without the ones that fail, write the loop.
- They cost what the loop written by hand does: the function's code goes into the loop. A long chain makes a list at every step, so for millions of items one loop that does it all uses less memory.
- To add up, to look for one item or to do something with each, a `for` loop is the way: it says what happens, and can stop early.

**Sorting your own types.** Say what to sort by, or which of two goes first:

```binx
type Truck {
  name: String
  stops: Int
}

fn main() {
  var trucks = [Truck("Luc", 3), Truck("Ana", 7), Truck("Bob", 3)]

  trucks.sort_by(fn(t) => t.stops)
  print(trucks[0].name)                     // Luc

  // The most stops first; with as many stops, by name.
  trucks.sort_with(fn(a, b) {
    if a.stops != b.stops {
      return a.stops > b.stops
    }
    a.name < b.name
  })
  for t in trucks {
    print("{t.name} {t.stops}")             // Ana 7, Bob 3, Luc 3
  }
}
```

- Every sort is **stable**: equal items keep the order they had.
- Text is sorted byte by byte: capitals before small letters, and `é` after `z`. To mix capitals and small letters, sort by `t.name.lower()`.
- A `Float` that is `NaN` goes last.
- `key` and `before` can be called any number of times, in any order: they should only look at the items. When both sides of `before` read the same thing (`a.stops > b.stops`), BinX works it out once per item and sorts by that, so `sort_with` is then as fast as `sort_by`, also with a second thing for equal items (`a.city < b.city or (a.city == b.city and a.name < b.name)`).
- `pop`, `first` and `last` don't exist for a list of optionals (`List[Int?]`), where `none` could be an item: use `len()` and `xs[i]`.

**How fast?** On an Apple M1, sorting a million numbers takes 6.6 ms, against 13.4 ms for the faster of Rust's two sorts; a million texts take 24 to 27 ms, against 178 to 213 for Rust's `sort`. Short lists are ahead too, from 2 numbers up: 16 numbers take 36 ns against 130, and 100 take 0.5 µs against 0.57.

**A list of many copies of one value**, made in one step:

```
var marks = List.filled(20_000_000, true)    // 20 million `true`s
var grid = List.filled(9, ".")               // [".", ".", ".", ...]
```

`List.filled(count, value)` allocates the whole list at once and fills it, instead of growing it one `push` at a time. For a big list that's noticeably faster: the BinX sieve over 20 million marks takes 0.64 s built this way, against 0.67 s growing the list with `push`, and with `--unchecked` it takes 0.57 s, the same as the hand-written assembly version, which fills its marks with `malloc` and `memset` (`bench/sieve/sieve_tuned.bx`). A count below 0 stops the program with an error.

### Many bytes: `List[Byte]`

An `Int` takes 8 bytes. For pixels, sound, or data to send, `List[Byte]` keeps each item in one byte, and unlike [`Bytes`](#bytes) you can change it:

```binx
fn main() {
  var row: List[Byte] = List.filled(6, 0)      // 6 bytes, all 0
  row[0] = 255
  row[1] += 40
  row.push(7)
  row.append("Hi".to_bytes())                  // many at once
  print(row.len(), " ", row[1])                // 9 40
  print(row.to_bytes().hex())                  // ff2800000000074869
}
```

- **What you read is an `Int`**, 0 to 255: `row[0] + row[1]` is 295. There's no `Byte` outside a list.
- **What you store must fit in a byte.** `row[0] = 300` doesn't compile, and a number only known while the program runs stops it: `300 doesn't fit in a byte (0 to 255)`. To keep the lowest 8 bits of any number, write `n & 255`, which needs no check.
- It has every [list tool](#the-list-tools), and more: `xs.append(...)` takes `Bytes` as well as a list, `xs.to_bytes()` gives `Bytes`, to write to a file or send, and `b.to_list()` makes a `List[Byte]` from `Bytes`.
- **Whole numbers go in as 2, 4 or 8 bytes at once**, for a file format or a message to a server: `xs.push_int16_be(n)`, `push_int32_be`, `push_int64_be` at the end, most significant byte first, and `push_int16_le`, `push_int32_le`, `push_int64_le` the other way around. `xs.set_int32_be(at, n)`, and the same six names with `set`, write over the bytes from position `at`. `Bytes` read them back with [`int32_be(at)`](#bytes) and the others. A number may be signed or not, so -1 and 4294967295 give the same four bytes; one that fits in neither way stops the program: `5000000000 doesn't fit in 4 bytes`.
- Literals and `List.filled` make one where a `List[Byte]` is expected; without that, `[1, 2]` is a `List[Int]`.
- JSON has no bytes: `base64.encode(xs.to_bytes())` makes text of them.

A message that begins with its own length, which is only known at the end:

```binx
fn message(kind: Int, text: String) -> Bytes {
  var out: List[Byte] = []
  out.push_int32_be(0)                         // room for the length
  out.push_int16_be(kind)
  out.append(text.to_bytes())
  out.set_int32_be(0, out.len())
  out.to_bytes()
}

fn main() {
  let m = message(300, "Bonjour")
  print(m.hex())                               // 0000000d012c426f6e6a6f7572
  print(m.int32_be(0), " ", m.uint16_be(4))    // 13 300
}
```

**How fast?** On an Apple M1, building 48 million bytes with `push` takes 19 ms, and 20 for Rust's `Vec<u8>`; the same bytes in a `List[Int]` take 8 times the memory.

**Joining strings.** `xs.join(sep)` puts the strings of a `List[String]` together, with `sep` between them:

```
let cities = ["Montreal", "Quebec", "Laval"]
print(cities.join(", "))        // Montreal, Quebec, Laval
print(cities.join(""))          // MontrealQuebecLaval
```

It measures the result first and makes it in one step. Building a long text with `+` in a loop copies everything built so far on every pass, so collect the pieces in a list and join them once.

## Maps

A `Map[K, V]` maps keys to values: a name to a price, a word to how often it appears. Keys are `Int` or `String`; values can be any type except an optional.

```
var population = {"Montreal": 1_762_949, "Laval": 438_366}   // Map[String, Int]
population["Gatineau"] = 291_041          // add (only on a `var`)
population["Laval"] = 440_000             // replace
print(population.len())                   // 3
print(population["Montreal"] ?? 0)        // 1762949
print(population["Toronto"] ?? 0)         // 0: reading gives an optional
population.remove("Laval")                // true if it was there
for city, people in population {          // each key with its value
  print("{city}: {people}")
}
```

- **Reading** `m[key]` gives `V?`: `none` when the key isn't there, so a missing key can never be used by mistake. Unwrap it with `??` or `match`.
- **Order:** keys come out in the order they were first added. Replacing a value keeps its place; removing and adding again moves it to the end.
- **An empty Map** needs its type from somewhere: `var counts: Map[String, Int] = {}`.
- **Maps are values**, like lists: `var b = a` copies (cheaply, sharing memory until one side changes).
- **Nested Maps:** `m["a"]["b"] = 1` isn't allowed, because `m["a"]` might be missing. Take the inner Map out, change it and put it back: `var inner = m["a"] ?? {}`, `inner["b"] = 1`, `m["a"] = inner`.
- **A Map right after `if`, `while`, `for` or `match`** needs parentheses, because a `{` there starts the block: `for k in ({"a": 1}).keys() {`.
- **A `for` loop** takes each key with its value: `for city, people in population { ... }`. For one of them, loop over `m.keys()` or `m.values()`.
- **Security:** keys are hashed with a random seed chosen when the program starts, so input from a client (JSON keys, form fields) can't be chosen to make lookups slow.

| Method | Result |
|---|---|
| `m.len()` | `Int`: the number of keys |
| `m.has(key)` | `Bool` |
| `m.remove(key)` | `Bool`: `true` if the key was there (only on a `var`) |
| `m.keys()` | `List[K]`, in order |
| `m.values()` | `List[V]`, in the same order |

A classic use, counting words:

```
fn word_count(text: String) -> Map[String, Int] {
  var counts: Map[String, Int] = {}
  for word in text.split(" ") {
    counts[word] = (counts[word] ?? 0) + 1
  }
  counts
}
```

## Numbers

BinX has two number types: `Int` for whole numbers and `Float` for numbers with a fractional part.

```
let price = 19.99
let qty = 3
let total = price * qty.to_float()      // 59.97
print("total: {total.fixed(2)}")        // total: 59.97
```

**`Int` and `Float` never mix silently.** `qty * price` is a compile error: convert one side, with `qty.to_float()` or `price.round().to_int()`. The exception is a whole number written directly in the code where a `Float` is expected (`half(3)`, `radius * 2`, `[1, 2.5]`). That conversion is exact, so the compiler does it for you.

**Int literals** are written in decimal (`1_000_000`), hexadecimal (`0xFF`, `0x7FFF_FFFF`) or binary (`0b1010`, `0b1111_0000`). Underscores group digits anywhere. A literal larger than the biggest `Int` (`0x7FFF_FFFF_FFFF_FFFF`) is a compile error; for the top bit alone, write `1 << 63`.

**Float literals** have a point with digits on both sides, an exponent, or both: `1.0`, `0.5`, `2e9`, `6.02e23`, `1.5e-7`, `1_000.25`. `1.` and `.5` aren't numbers, and `x.5` is an error (a name must follow `.`).

**Arithmetic** is IEEE 754, and it gives the same result bit for bit whichever back end compiles it. Nothing stops the program: dividing by zero gives `inf` or `-inf`, `0.0 / 0.0` gives `NaN`, and a result too large gives `inf`. `NaN` is never equal to anything, including itself; test with `x.is_nan()`. (The one bit left open is the sign of a `NaN` that a calculation gave, which only `math.float_bits` shows.) `%` works only on `Int`.

**Printing** writes the shortest text that reads back as the same number: `0.1`, `2.5`, `1.0`, `0.30000000000000004`. Very large and very small numbers switch to scientific notation (`1e16`, `1.5e-7`). For a fixed number of decimals, use `x.fixed(2)`.

| Method | Result | Example |
|---|---|---|
| `n.to_float()` | `Float`, from an `Int` | `7.to_float()` is `7.0` |
| `x.to_int()` | `Int?`: toward zero; `none` for `NaN`, infinity or out of range. With `??` or `match` right there, it costs a loop nothing extra | `(-7.9).to_int()` is `-7` |
| `x.round()` | `Float`: nearest whole number, halves away from zero | `2.5.round()` is `3.0` |
| `x.floor()` / `x.ceil()` / `x.trunc()` | `Float`: down, up, toward zero | `(-7.5).floor()` is `-8.0` |
| `x.abs()` | `Float` | |
| `x.sqrt()` | `Float`; `NaN` for negative numbers | |
| `x.min(y)` / `x.max(y)` | `Float`; a `NaN` argument is ignored. Of `0.0` and `-0.0`, which are equal, either may come | |
| `x.multiply_add(y, z)` | `Float`: `x * y + z`, rounded once at the end instead of twice. See [below](#multiplying-and-adding-in-one-step) | `0.1.multiply_add(10, -1)` is `5.551115123125783e-17`: what 0.1 really is, times 10, less 1 |
| `x.is_nan()` | `Bool` | |
| `x.fixed(n)` | `String` with `n` decimals (0 to 30), rounded half to even | `0.125.fixed(2)` is `"0.12"` |
| `s.to_float()` | `Float?` from a `String`: `"3.25"`, `"-1e3"`; `none` otherwise | `"  2.5 ".to_float() ?? 0.0` |

### Multiplying and adding in one step

`x.multiply_add(y, z)` (a "fused multiply-add") is for loops that add up many products: matrices, sound, pictures, physics.

```
let weights = [0.2, 0.3, 0.5]
let grades = [82.0, 74.5, 91.0]
var sum = 0.0
for i in 0..weights.len() {
  sum = weights[i].multiply_add(grades[i], sum)
}
```

- **Quicker**: one instruction does both, up to twice as fast in a loop like the one of a matrix product.
- **More exact**: nothing is lost between the two. So the last digit can differ from `x * y + z`, and BinX never puts one in the other's place by itself.
- **The same on every computer**, also on Intel's and AMD's processors from before 2013, which don't have the instruction. There it takes many times longer than `x * y + z`; `math.has_multiply_add()` tells. (An Intel container on an Apple computer can look like such a processor.)

Trigonometry, logarithms and powers are in the [`math`](stdlib.md#math) module.

`Float` is right for science, measurements and statistics. For money, use [`Decimal`](#decimal).

### Decimal

`Decimal` stores numbers exactly as you write them in base 10, so `0.1 + 0.2` is exactly `0.3` and a column of cents always adds up. Use it for prices, invoices, taxes, interest and anything else where a fraction of a cent matters.

```
let price: Decimal = 19.90
let qty = 3
let subtotal = price * qty.to_decimal()        // 59.70
let gst = (subtotal * 0.05).round(2)           // 2.99
let qst = (subtotal * 0.09975).round(2)        // 5.96
print("total: {subtotal + gst + qst}")         // total: 68.65
```

**Literals.** A number written where a `Decimal` is expected becomes a `Decimal`, read exactly from what you typed. That covers a typed `let`, an argument, `price * 1.05`, `[9.99, 100]` as a `List[Decimal]`, the result of a function or a closure (`-> Decimal`, `-> Decimal!`, `-> Decimal?`), and the branches of an `if`, `match` or `catch` used there. `let x = 19.99` on its own is a `Float`. Whole numbers bigger than an `Int` are fine as Decimals (`let debt: Decimal = 31_000_000_000_000_000_000`).

**Precision.** A Decimal has at most 38 digits in total, and at most 38 after the point.

- `+`, `-` and `*` are always exact. `1.10 + 2.205` is `3.305`.
- `/` is exact when the answer ends: `10 / 4` is `2.5`. Otherwise it keeps as many digits as fit, rounded half to even: 38 digits in total and at most 38 after the point. `1 / 3` is `0.33333333333333333333333333333333333333`, and `1 / 30`, whose first digit after the point is a 0, has 37 digits.
- A result that doesn't fit is never shortened silently. The program stops with "Decimal overflow" at that line, in every build mode, as integer overflow does. Dividing by zero stops it too.

**The scale is kept.** `19.90` prints as `19.90`, `price * 3` as `59.70`, and JSON writes `19.90`. Comparisons ignore trailing zeros: `1.50 == 1.5` is `true`.

**Mixing types.** `Decimal` never mixes with `Int` or `Float` silently. `price * qty` is an error; write `price * qty.to_decimal()`. A literal is fine: `price * 3`, `ready ? 0.5 : price`. So is a calculation of literals with a decimal point in it: `let tax: Decimal = 0.05 + 0.09975` is exact, with no `Float` on the way. `1 / 4` stays a division of whole numbers, which is 0: write `1.0 / 4`.

| Method | Result |
|---|---|
| `d.round(n)` | `n` decimal places, halves away from zero (2.345 → 2.35, -2.345 → -2.35). Pads with zeros: 5 rounded to 2 places is `5.00` |
| `d.round_even(n)` | Halves to the even digit, "banker's rounding" (2.345 → 2.34) |
| `d.trunc(n)` / `d.floor(n)` / `d.ceil(n)` | Toward zero / down / up, to `n` places |
| `d.abs()` | Without the sign |
| `d.places()` | `Int`: how many decimal places it has (`19.90` has 2) |
| `d.to_float()` | `Float`, the nearest one |
| `d.to_int()` | `Int?`, toward zero; `none` if it's out of range |
| `n.to_decimal()` | From an `Int`, exactly |
| `x.to_decimal()` | `Decimal?` from a `Float`: the shortest text of the Float (`0.1` gives `0.1`); `none` for `NaN`, infinity and what a Decimal can't hold (`1e300`, `1e-40`) |
| `s.to_decimal()` | `Decimal?` from a `String`: `"1234.50"`, `"-3"`, `"1.5e3"`; `none` otherwise |

`%` doesn't work on Decimals: use `x - (x / y).trunc(0) * y`.

**Speed.** A loop that computes with Decimals is compiled by LLVM like any number-crunching loop: each Decimal stays in registers as a 128-bit whole number and its scale, and `+`, `-`, `*`, comparisons and rounding are a few instructions each, with every overflow check kept. Only rare cases call into the runtime (a division, a product too big for 64-bit operands). On 5 million invoice lines (`bench/invoices/money.bx`), that's 2.6 times faster than Rust with its most popular decimal library and 18 times faster than Go with its own: see [money_lib](../bench/invoices/README.md).

## Strings

```
let name = "Ana"
let greeting = "Hello, {name}! You are {age} years old."   // interpolation
let raw = '{"name": "Ana"}'                                // single quotes: no interpolation
let both = greeting + " Welcome."                          // join with +
```

**Which quotes?** Double quotes for text that says something about your values; single quotes for text that has braces or `"` of its own: JSON, a pattern like `'*.{jpg,png}'`, a route's path like `'/orders/{id}'`. Mixing them up is an error, not a surprise while the program runs:

- `'Hello {name}'`, with a variable `name` there, is refused: it would show `{name}` to people. Where the braces are what you mean, it's fine: a route's path, `'/orders/{id}'`, and a text to look for or fill in, `text.replace('{name}', name)`.
- `"{"a": 1}"` is refused, and the error offers `'{"a": 1}'`. To put values in JSON, `json.encode(value)` writes them safely.
- To keep braces beside a value, write a backslash: `"\{name} is {name}"` gives `{name} is Ana`.

### Text over several lines: `"""`

Text that runs over several lines (SQL, an email, a template) goes between two `"""`, each on a line of its own:

```
let sql = """
  select name, population
  from cities
  where province = $1
  """
```

- The text starts on the line after the opening `"""` and ends with the line before the closing one: `sql` above is three lines, with no line break at the start or the end. For a final line break, leave an empty line before the closing `"""`.
- **The closing `"""`'s indentation is removed from every line**, so the text can be indented with the code around it. A line indented more keeps the extra spaces; a line indented less is an error, which says to move one or the other. Blank lines can have any indentation.
- `{values}` and escapes work exactly as in `"..."`: `"""` text is the same string, written over lines. A `"` is just a character, so quotes need no escape: `"Montreal" is in "QC"`.
- Text can't follow the opening `"""` on its line, and the closing `"""` starts its line (after the indentation): a method or a `)` can come after it, like `""".trim()`.
- `binx fmt` leaves everything between the two `"""` exactly as you wrote it.

### Putting text together

There are three ways, each best at something:

```
let city = "Montreal"
let n = 3

// 1. Interpolation: values inside the text, in braces. The usual way.
print("{n} orders shipped to {city}")      // 3 orders shipped to Montreal

// 2. `+` between two strings (both must be strings).
let title = "Welcome to " + city
var line = "Total:"
line += " 42"                              // add to the end of a `var`

// 3. `join`: many pieces at once, with something between them.
print(["Montreal", "Quebec", "Laval"].join(", "))
```

- **Numbers aren't text by themselves.** `"Total: " + 5` is an error, so a number never turns into text (or text into a number) by surprise. Put it in braces instead: `"Total: {5}"`. The same goes for `Float`, `Decimal` and `Bool`.
- **Interpolation takes any expression**, not just names: `"{price * 2}"`, `"{user.name}"`, `"{names.len()} names"`.
- **Inside a loop, collect and join.** `text += piece` copies everything built so far on each pass, which gets slow for thousands of pieces. Push the pieces into a `List[String]` and `join("")` once at the end: it measures the result first and builds it in one step.
- **Bytes join with `+` too**: `header + body` gives new `Bytes` with both.
- **Lists don't join with `+` yet** (that's on the [roadmap](roadmap.md)): `all.append(more)` puts one list at the end of another, with `all` a `var`.

**Double-quoted strings** support `{expression}` interpolation of `Int`, `Float`, `Decimal`, `Bool` and `String` values. Escapes: `\n \t \r \0 \\ \" \{ \}`, and `\u{a0}` for a character by its number: for those nobody sees in the code, like a space that doesn't break the line. Write `\{` for a literal `{`; a `}` on its own needs no escape. Strings can be nested inside: `"Montreal has {population["Montreal"] ?? 0} people"`.

**Single-quoted strings** are taken literally. The only escapes are `\'` and `\\`. They're handy for JSON.

Both kinds can go on over several lines. Everything between the quotes is kept as written, line breaks and spaces at the start of a line included:

```binx
let sql = "
  select name
  from cities
"
```

To indent a text with the code around it without those spaces being part of it, write it between [`"""` lines](#text-over-several-lines-). When a quote was forgotten, the error points at the line where the text started.

**Methods:**

| Method | Result | Example |
|---|---|---|
| `s.len()` | `Int`: length in bytes (UTF-8) | `"héllo".len()` is 6 |
| `s.byte(i)` | `Int` from 0 to 255: the byte at index `i`; stops the program if `i` is outside the string | `"ACGT".byte(1)` is 67 (`C`) |
| `s.starts_with(t)` | `Bool` | |
| `s.ends_with(t)` | `Bool` | |
| `s.contains(t)` | `Bool` | |
| `s.find(t)` | `Int?`: byte position of the first match, or `none` | `"hello".find("l")` is 2 |
| `s.find(t, from)` | The same, from byte `from` on. It stops the program if `from` is outside the string; its end is still inside | `"hello".find("l", 3)` is 3 |
| `s.find_last(t)` | `Int?`: byte position of the last match | `"photo.old.jpg".find_last(".")` is 9 |
| `s.find_any(words)`, `s.find_any(words, from)` | `Int?`: where the first of several words begins, in one look over the text | `"café, thé".find_any(["thé", "é"])` is 3 |
| `s.find_any_ignoring_case(words)` | The same, also with a `from`, and `a` to `z` match `A` to `Z` | `"Un CAFÉ".find_any_ignoring_case(["caf"])` is 3 |
| `s.slice(a, b)` | `String`: bytes `a` up to (not including) `b` | `"abc".slice(1, 3)` is `"bc"` |
| `s.split(sep)` | `List[String]` | `"a,b,,c".split(",")` has 4 items |
| `s.trim()` | `String` without surrounding whitespace | |
| `s.trim_start()`, `s.trim_end()` | `String` without the whitespace before it, or after it | |
| `s.lower()` / `s.upper()` | `String` with `a` to `z` changed, and nothing else: right for codes, header names and keys. For people's words, `É` too, `text.upper(s)` of the [text](https://github.com/binx-packages/text) package | `"Québec".upper()` is `"QUéBEC"` |
| `s.replace(a, b)` | `String` with every `a` replaced by `b` | |
| `s.repeat(n)` | `String`: the text `n` times, empty for 0 or less | `"-".repeat(3)` is `"---"` |
| `s.pad_left(n, fill)` / `s.pad_right(n, fill)` | `String` made `n` characters long with `fill`, put before or after; already that long, it stays as it is. Counts characters, not bytes, so `"Québec"` is 6 | `"7".pad_left(2, "0")` is `"07"` |
| `s.to_bytes()` | `Bytes`: the same bytes, as [Bytes](#bytes) (no copy) | `"Hi".to_bytes().hex()` is `"4869"` |
| `s.to_int()` | `Int?`: `none` if it isn't a whole number that fits | `"42".to_int() ?? 0` |

`slice` stops the program if the range is outside the string, or if it would cut a multi-byte character in half.

**A search takes time for the text, never for the text times the word.** With a simple search, a text made on purpose (a million `a`, looked through for fifty thousand `a` and a `b`) keeps the program busy for seconds, and a visitor can send it as often as they like. In BinX, `find`, `find_last`, `find_any`, `contains`, `split` and `replace` of a String, and `find` of Bytes, look at each byte a few times at most, whatever the text.

**Several words at once.** `find_any` compares 16 bytes at a time with all the words, so five of them take hardly longer than one: 10 MB in less than a millisecond. It's made for a handful. For dozens or thousands of words, and to know which one it was, there's the [search](https://github.com/binx-packages/search) package.

**Every place it is**, one after the other:

```
var at = text.find("Laval") ?? -1
while at >= 0 {
  print(at)
  at = text.find("Laval", at + 5) ?? -1
}
```

**Making a string from bytes.** `String.from_bytes(list)` turns a `List[Int]` of bytes into a `String?`. The result is `none` if an item isn't from 0 to 255, or if the bytes aren't valid UTF-8 text (a cut-off `é`, say): every `String` is valid text. With `s.byte(i)`, it's how text is transformed byte by byte:

```
fn reverse_complement(dna: String) -> String {
  let n = dna.len()
  var out = List.filled(n, 0)
  for i in 0..n {
    out[i] = match dna.byte(n - 1 - i) {
      65 -> 84      // A -> T
      84 -> 65      // T -> A
      67 -> 71      // C -> G
      71 -> 67      // G -> C
      _ -> 78       // anything else -> N
    }
  }
  String.from_bytes(out) ?? ""
}
```

**Reading bytes.** `s.byte(i)` is the fast way through text whose characters are plain ASCII: DNA bases, CSV fields, protocol headers. It makes no new string, and in a loop it compiles to a single load:

```
var gc = 0
for i in 0..dna.len() {
  let b = dna.byte(i)
  if b == 71 or b == 67 {     // 'G' or 'C'
    gc++
  }
}
```

Strings compare with `==`, `!=`, `<`, `<=`, `>` and `>=`, byte by byte: `"Laval" < "Montreal"` is `true`. Capitals come before small letters, and accented letters after `z`: to ignore capitals, compare `a.lower() < b.lower()`. `Bytes` compare the same way.

## Bytes

`Bytes` holds raw data: any byte from 0 to 255, not necessarily text. Images, compressed data, network protocols and mainframe records (EBCDIC text, packed numbers) are Bytes. A `String` is always valid UTF-8 text, so BinX keeps the two apart: nothing turns one into the other without you asking.

```
let hi = "Hi".to_bytes()                                       // text to Bytes: no copy
let raw = Bytes.from_list([0xC3, 0xE4, 0x01, 0x2C]) ?? hi      // none if an item isn't 0 to 255
print(raw.hex())                                               // c3e4012c
print(raw.byte(2) << 8 | raw.byte(3))                          // 300
print(raw.to_string() ?? "not text")                           // not text
```

| Method | Gives | Example |
|---|---|---|
| `b.len()` | `Int`: the number of bytes | |
| `b.byte(i)` | `Int` from 0 to 255; stops the program if `i` is outside | `raw.byte(0)` is 195 |
| `b.int16_be(at)`, `b.int32_be(at)`, `b.int64_be(at)` | `Int`: a signed whole number stored in 2, 4 or 8 bytes from `at`, **big-endian** (most significant byte first, as on mainframes and in network protocols) | `raw.int16_be(2)` is 300 |
| `b.int16_le(at)`, `b.int32_le(at)`, `b.int64_le(at)` | The same, **little-endian** (least significant byte first, as Intel, AMD and ARM processors store numbers) | |
| `b.uint16_be(at)`, `b.uint32_be(at)`, `b.uint16_le(at)`, `b.uint32_le(at)` | The same, unsigned (never negative) | `raw.uint16_be(0)` is 50148 |
| `b.slice(a, b)` | `Bytes` from `a` up to (not including) `b`; any position, no character to cut | `raw.slice(2, 4)` |
| `b.records(size)` | `List[Bytes]`: the whole records of `size` bytes, in order; a partial record at the end (`b.len() % size` bytes) is left out. Stops the program if `size` is under 1 | `raw.records(2)` is 2 records |
| `b.find(x)`, `b.find(x, from)` | `Int?`: where the Bytes `x` first appear (from byte `from` on), or `none` | |
| `b.find_last(x)` | `Int?`: where they appear last | |
| `b.find_any(words)`, `b.find_any_ignoring_case(words)` | As on a String, also with a `from`; the words are a `List[String]` | |
| `b.to_string()` | `String?`: the bytes as text, or `none` if they aren't valid UTF-8 | |
| `b.to_string_lossy()` | `String`, always: what isn't valid UTF-8 becomes `�`, one for each broken letter, as in browsers. For showing and logging; what was lost can't be read back | `"Montr�al"` |
| `b.hex()` | `String`: two hex digits per byte, for logs and debugging | `"4869"` |
| `b.to_list()` | `List[Byte]`: a copy you can change ([docs](#many-bytes-listbyte)) | |
| `Bytes.from_list(list)` | `Bytes?` from a `List[Int]`; `none` if an item isn't 0 to 255 | |

`+` joins two Bytes, `==` and `!=` compare them, and `?:` gives a default for empty Bytes. Bytes can't be put into a string with `{...}` (they may not be text): use `{b.hex()}`, or `{b.to_string_lossy()}`. `dump(b)` shows them as `<4 bytes: c3 e4 01 2c>`.

**Big-endian and little-endian** are the two orders in which a number's bytes can be stored: 300 in two bytes is `01 2C` big-endian and `2C 01` little-endian. A file says which one it uses; reading with the wrong one gives a wrong number. The fixed-width reads stop the program if fewer bytes than they need are left after `at`, with how many they wanted. There's no `uint64` read yet, because an unsigned 64-bit number can be too big for an `Int`; it and 128-bit reads will come with `Int128`/`UInt128` ([roadmap](roadmap.md)).

### Fixed-size records: `for rec in b.records(size)`

Data made of records of the same size (mainframe files, binary logs, sensor readings, network packets) is read one record at a time with `records`:

```
for rec in b.records(100) {
  cents += cobol.packed(rec, 10, 8)     // a field 10 bytes into the record
  tx_count += rec.int32_be(18)
  if rec.byte(22) == a {
    type_a++
  }
}
```

Each `rec` is one record's bytes, so a field's position is counted from the start of its record, as a copybook or a file format describes it, and reading past the end of a record stops the program there, even when more data follows. Nothing else can go wrong: there's no position to keep up to date, so no forgotten `at += size` (an endless loop) and no offset that reads the wrong field. `break` and `continue` work as in any loop.

**It copies nothing.** The compiler reads each record where it is in the buffer: `rec.byte(i)`, the fixed-width reads and `rec.len()` become direct reads, with one check against the record's size instead of the buffer's (and none when the compiler can prove it, like `rec.int32_be(18)` in 100-byte records). A function you pass `rec` to, like `cobol.packed(rec, 10, 8)`, gets a version that also reads it in place. If you use `rec` another way (print it, keep it, slice it, pass it to a function that does), that loop copies each record instead, with the same result. Either way the program behaves exactly as if each `rec` were a copy: the same values, and a mistake stops with the same error, at the same line.

On the COBOL benchmark (2 GB of 100-byte records), `records` made the default build 15% faster than the same loop written with `while at + size <= b.len()` and tied Rust with the tuned settings ([bench/mainframe-records](../bench/mainframe-records/README.md)). The `while` form still works and is still checked once per loop; it's what you write when records aren't all the same size.

**Speed.** A fixed-width read is one load and, for big-endian, one byte swap: what C and Rust compile to. Bytes are the same object as a String inside, so `b.byte(i)` compiles to a single load in a loop, and `s.to_bytes()` and slicing all of it copy nothing. A file of fixed-size records is read with `file.read_block(size)` (see [`fs`](stdlib.md#fs-files-and-folders)).

## Optionals and `none`

Only an optional type (`T?`) can be `none`. The compiler won't let you use the value inside until you've checked it:

```
fn find(users: List[User], name: String) -> User? {
  for u in users {
    if u.name == name {
      return u              // a User becomes User? automatically
    }
  }
  none
}

match find(users, "Ana") {
  some(u) -> print("found {u.name}")
  none -> print("not found")
}

let age = "42".to_int() ?? 0      // ?? gives a default when the left side is none
```

`find(users, "Ana").name` is a compile error: "this value might be none". `??` can be chained: `a ?? b ?? 0`.

## Errors: `T!`, `catch` and failure kinds

An optional says *that* something is missing; an error result also says *why*. `User!` is a `User` or an error, and `!` alone is nothing or an error (for work that returns no value, like saving). BinX has no exceptions: a function that can fail says so in its type, and the compiler knows, at every call, what can fail and where it goes.

**In short:**

- A function that can fail says so: `fn find(id: Int) -> User!`.
- Inside a function that can fail, failures **pass up by themselves**: no `?` and no `try` on every line.
- `catch` handles a failure where you choose: `find(id) catch NotFound { ... }`.
- In a function that can't fail (like a plain `main`), the compiler makes you handle each one.
- Most failures need no code at all: they reach a web server's `http.answer` (which picks the HTTP status) or `fn main() -> !` (which prints the message and exits).
- `binx check --failures` lists, per function, what can fail, where it comes from and where it is handled (see [the CLI](cli.md#--failures-where-every-failure-goes)).

```
fn find(id: Int) -> User! {
  if id < 0 {
    return error("ids are never negative, got {id}")
  }
  match db_lookup(id) {
    some(u) -> u                     // a User becomes User! automatically
    none -> error("user {id} not found")
  }
}

fn save(u: User) -> ! {              // nothing, or an error
  if u.name == "" {
    return error("a name is required")
  }
  write(u)?                          // stops here if write fails
}                                    // reaching the end means success
```

### Failures pass up by themselves

In a function that returns a result, a failure nobody handles goes to the caller, and the compiler checks that somebody handles it:

```
fn checkout(cart: Cart) -> Receipt! {
  let customer = find_customer(cart.customer_id)    // NotFound passes up
  let charge = payments.charge(customer, cart.total) // so does a declined card
  save_receipt(charge)
}
```

Each call that can fail returns from `checkout` with its error when it fails, exactly as if it were written `find_customer(...)?`. The rule is simple: **a result is handled where it is written (`catch`, `??`, `?`, `match`, or passed on as a result), or it passes up.** In a function that can't fail, there is nowhere to pass it, so the compiler asks you to handle it (see the rules below).

`?` still works and means the same thing: write it if you like to see each place that can fail.

### `??` and failures

After a call that can only fail, `??` is for the failure: `fs.read("notes.txt") ?? ""`. A function can also give a `T?!`: a value, nothing, or a failure. Then `??` is only for *nothing*, and the failure passes up like any other. A database that is down is never taken for a customer without a discount:

```binx
fn find_discount(id: Int) -> Int?! {
  if id == 0 {
    return Unavailable("the database is down")
  }
  id == 1 ? 15 : none
}

fn to_pay(id: Int) -> Int! {
  100 - (find_discount(id) ?? 0)       // no discount: 0. The database is down: to_pay fails too
}

// To go on without it, say so:
fn to_pay_anyway(id: Int) -> Int {
  let discount = find_discount(id) catch e {
    print("no discounts today: {e.message}")
    none
  }
  100 - (discount ?? 0)
}
```

In a function that can't fail, `find_discount(id) ?? 0` is an error, because the failure has nowhere to go. When it really doesn't matter: `(find_discount(id) catch _ { none }) ?? 0`.

To answer all three in one place, `match` has an arm for each:

```binx
fn find_discount(id: Int) -> Int?! {
  if id == 0 {
    return Unavailable("the database is down")
  }
  id == 1 ? 15 : none
}

fn said(id: Int) -> String {
  match find_discount(id) {
    ok(some(d)) -> "{d}% off"
    ok(none) -> "no discount"
    err(e) -> "ask again later: {e.message}"
  }
}

fn main() {
  print(said(1))    // 15% off
  print(said(2))    // no discount
  print(said(0))    // ask again later: the database is down
}
```

### `catch`: handle a failure where you choose

| Write | Meaning |
|---|---|
| `fetch_rates() catch cached_rates` | The value, or `cached_rates` if it failed. |
| `find(id) catch e { ... }` | Any failure, named `e` (an `Error`). The block gives the value to use instead, or leaves with `return`. |
| `find(id) catch NotFound { ... }` | Only `NotFound`; every other kind passes up to the caller. `catch NotFound(e) { ... }` also names it. |
| `find(id) catch NotFound { ... } catch e { ... }` | One after the other: each kind its own block, and the last one takes the rest. Without a last `catch e`, what no block names passes up. A failure inside one block isn't caught by the next. |
| `save(order) catch e { log(e.message) }` | After something that gives nothing (`-> !`): just do something. |
| `charge(card) catch e { ... }`, whose block ends with `return e` | Clean up (`release(seats)`, on its own line), then pass **the same failure** up: kind, message and fields unchanged. |
| `find(23) ?? guest` | Like `catch guest`. |
| `match find(23) { ok(u) -> ..., err(e) -> ... }` | Handle both cases yourself. For `!`, the success case is `ok` with nothing to bind. |

```
fn show(id: Int) -> Page! {
  let order = find_order(id) catch NotFound {
    return redirect("/orders")         // only this kind is handled here
  }
  render(order)                        // any other failure passes up
}

let rates = fetch_rates() catch cached_rates
save(order) catch e {
  print("could not save: {e.message}")
}
```

**Clean up, then pass the failure on.** Inside `catch e { ... }`, `return e` passes the caught failure up exactly as it came, so the caller (and a web server's `http.answer`) still sees its kind. It's how a transaction rolls back and a reservation is released without hiding why it failed:

```
fn checkout(cart: Cart) -> Receipt! {
  reserve(cart.seats)

  let paid = charge(cart) catch e {
    release(cart.seats)            // undo the reservation...
    return e                       // ...and fail with the card's own reason
  }

  confirm(cart.seats, paid)
}
```

In a function that returns a result, any `Error` value returned this way becomes its failure: one kept from earlier, or received on a channel.

**A failure is a value too.** Until something returns it, `Unavailable("...")` is an `Error` like any other value: keep it in a variable, a field or a list, send it on a channel, or write a function that makes it, so the same words are in one place:

```binx
fn lost(host: String) -> Error {
  Unavailable("{host} doesn't answer")
}

fn stock(host: String) -> Int! {
  if host == "" {
    return lost("the shop in Laval")
  }
  12
}

fn main() {
  let full = Conflict("no seats left")
  print(full.message)
  match stock("") {
    ok(n) -> print("{n}")
    err(e) -> print(e.message)
  }
}
```

It's `return` that makes the function fail: a failure that is only made, and not returned, stops nothing.

`catch` is a word only after a value, so variables and functions named `catch` keep working.

### `fn main() -> !`: let the program fail cleanly

`main` can return `!`. A failure that reaches it prints `error: message` on standard error, and the program exits with a code for its kind (the standard `sysexits` codes that scripts and service managers know). Everything already written is kept, and open files are flushed:

```
fn main() -> ! {
  let config = load_config("app.toml")   // error: could not open "app.toml": ...
  serve(config)
}
```

| Kind | Exit code |
|---|---|
| `NotFound` | 66 |
| `Invalid` | 65 |
| `Unauthorized`, `Forbidden` | 77 |
| `Conflict` | 75 |
| `Unavailable` | 69 |
| `Failed`, `error(...)` | 1 |

A crash (a bug, like an index out of bounds) is still a panic: exit code 101, with the line.

```
match find(23) {
  ok(u) -> print("hello {u.name}")
  err(e) -> print("could not load the user: {e.message}")
}
```

**The rules the compiler enforces:**

- **An error can't be lost.** In a function that can fail, `save(u)` on its own line passes its failure up. In one that can't (a plain `main`, or `-> Int`), it is an error: "`save(u)` can fail, and nothing here handles that". Handle it with `catch`, or make the function return a result.
- **A result isn't its value.** In a function that can't fail, `let u: User = find(23)` is an error: use `catch`, `??` or `match` to get the user out. (In one that can, the failure passes up and `u` is the user.)
- **`?` only works where an error can go.** In `main` (which returns nothing), or in a function that doesn't return a result, `?` is an error, with a hint to use `match` or change the function's type.
- **`error("message")` only makes sense as a result.** Return it, or make it the last expression of a function (or of an `if` or `match` arm) that returns a result. On a line of its own anywhere else, such as inside an `if` in the middle of a function, it would make an error and drop it, so the compiler refuses it: write `return error("...")`.
- **A `-> !` function can end with any call.** `db.run("commit")` gives an `Int!`, but as the last line of a `-> !` function it works like every other line: its failure passes up, and its value is dropped.

**Types.** `Error` is a built-in type with the fields `message: String`, `kind: Failure` and `fields: Map[String, String]` (see [kinds of failure](#kinds-of-failure-notfound-invalid-)). `User?!` is a user, none, or an error (`User!?` isn't a type: the `!` comes last). Results are ordinary values: they can be stored, put in lists, sent between processes on a `Channel[Int!]`, and shown by `dump`.

**When to use what.** Use an optional (`T?`) when "not there" is a normal answer that needs no explanation (`"42".to_int()`, a key missing from a Map). Use a result (`T!`) when the caller needs to know why (a file that can't be read, a validation that fails, a lookup with several ways to fail). Use `panic` for bugs and impossible states: it stops only the current process.

**Cost.** On success, a `T!` that gives a type of yours, a text, a list, a Map, `Bytes` or an enum is that value itself, and a bare `!` is a constant: neither takes memory of its own. A number, a Decimal or an optional goes in one small value on the heap. `?` is a single comparison on success, and on failure it returns the same error object, without copying it. Every result type shares the same `err` case, which is what makes that possible.

### Keep a failure to clean up first

Give the variable the result's type, and the failure stays in it instead of passing up. That holds for the branches of an `if` or a `match` too:

```
fn save_report(path: String, big: Bool) -> ! {
  let done: ! = if big { write_in_parts(path) } else { write_at_once(path) }
  done catch e {
    fs.remove(path) catch _ {}     // half a file helps nobody
    return e
  }
}
```

Without the type (`let n = if big { count(a) } else { count(b) }`), a failure passes up from that line, and `n` is the plain value.

### An answer nobody uses

A call on a line of its own, when the function gives something back, is an error:

```
fn with_tax(cents: Int) -> Int {
  cents * 114975 / 100000
}

fn main() {
  var price = 1000
  with_tax(price)              // error: `with_tax(price)` gives Int, and nothing uses it
  price = with_tax(price)      // what was meant
}
```

It's nearly always a mistake: values are copied in BinX, so a function that "changes" one gives the changed copy back, and dropping it does nothing at all. When you do mean to ignore the answer, say so: `let _ = with_tax(price)`.

These need nothing:

- **A call that can fail** (`T!`): it's there for what it does (`db.run("commit")`), and its failure still passes up or is handled.
- **`map.remove(key)`**, **`list.pop()`**, **`list.remove_at(i)`** and **`channel.receive()`**: removing and waiting are the point. Unless what comes may be a failure, as from a `Channel[Int!]`: then look at it, or ignore it on purpose with `let _ = jobs.receive()`. (`map.remove` says only whether the key was there: look at a failure kept in a Map before you remove it.)
- **Functions marked `@ignorable`**, such as writing to a connection (`c.write`, and an event stream's `s.data`), whose answer only says whether the other side is still there, and `p.wait()`. Put the mark on your own functions when the answer is a detail:

```
@ignorable
fn log(text: String) -> Bool {
  ...
}
```

### Kinds of failure: `NotFound`, `Invalid`, ...

`error("...")` says *that* something failed. A **failure kind** also says *what kind* of failure it is, so the code above can react to it, and a web server can answer with the right status by itself:

```
fn find_order(id: Int) -> Order! {
  if id <= 0 {
    return Invalid("check the order", {"id": "must be positive"})
  }
  match load_order(id) {
    some(o) -> o
    none -> NotFound("order {id} not found")
  }
}
```

| Kind | Use it when | HTTP status |
|---|---|---|
| `NotFound(message)` | What was asked for doesn't exist | 404 |
| `Invalid(message, fields)` | The input is wrong; `fields` says which field and why (optional) | 422 |
| `Unauthorized(message)` | We don't know who is asking (not logged in) | 401 |
| `Forbidden(message)` | We know who, and they may not do this | 403 |
| `Conflict(message)` | It clashes with the current state (email already taken) | 409 |
| `Unavailable(message)` | Something we depend on is down: try again later | 503 |
| `Failed(message)` | Anything else; `error(message)` is a `Failed` | 500 |

Every kind takes a message, and optionally a `Map[String, String]` of the fields that are wrong (mostly for `Invalid`). The `Error` you get in `err(e)` has three fields:

- `e.message`: the text.
- `e.kind`: a `Failure`, the built-in enum of the kinds above, so `match e.kind { NotFound -> ... }` works like any enum.
- `e.fields`: the fields that are wrong; empty unless given.

```
match find_order(id) {
  ok(o) -> print("order {o.id} ships to {o.city}")
  err(e) -> match e.kind {
    NotFound -> print("no such order")
    Invalid -> print("please fix: {e.fields.keys().join(", ")}")
    _ -> print("try again later")
  }
}
```

**In a web server**, return `http.Response!` from a handler (anything in it that can fail passes up by itself) and wrap it with `http.answer`: a failure becomes its status and a JSON body (`{"error":"order 42 not found","fields":{}}`). See [http](stdlib.md#failures-the-right-status-by-itself).

**Your own names win.** The kinds are only used when your program has no function, type or enum case with the same name, so a program that already has its own `NotFound` keeps working.

**Why kinds and not HTTP codes:** the kind says what went wrong, not how one protocol reports it. The same `find_order` runs in a web request, a queue job and a command-line tool, and only the web server turns `NotFound` into 404.

## Control flow

```
if score >= 90 {
  print("excellent")
} else if score >= 50 {
  print("pass")
} else {
  print("try again")
}

let label = n > 0 ? "positive" : "not positive"     // the short `if`

while i < 10 {
  i += 1
}

for x in [1, 2, 3] { ... }     // each item of a list
for i, x in ["a", "b"] { ... } // each item with its number: 0 and "a", 1 and "b"
for city, people in ({"Laval": 438_366}) { ... }   // a Map: each key with its value
for i in 0..10 { ... }         // 0, 1, ..., 9: the end is excluded
for msg in ch { ... }          // each message until the channel is closed and empty
```

`break` leaves the innermost loop, and `continue` goes to its next turn. A condition must be a `Bool`: there's no "truthy" `0` or `""`.

**A loop with two names** saves counting by hand, and the mistakes that come with it:

```binx
fn main() {
  let stops = ["Berri-UQAM", "Champ-de-Mars", "Square-Victoria"]
  for i, stop in stops {
    print("{i + 1}. {stop}")              // 1. Berri-UQAM, 2. Champ-de-Mars, ...
  }

  let population = {"Montreal": 1_762_949, "Laval": 438_366}
  for city, people in population {
    print("{city}: {people}")
  }
}
```

- Numbers begin at 0, as `stops[0]` does.
- A name that you don't need is `_`: `for _, people in population`. A name that nobody reads is an error, as for a variable.
- **The loop goes over the list or Map as it was when it began.** Inside it you may change the variable: `stops.push("Peel")` adds a stop, and this loop doesn't visit it. To change every item in its place, a loop over the numbers is quicker with large lists, because nothing is kept aside: `for i in 0..prices.len() { prices[i] = prices[i] * 2 }`.
- A range and a channel have one name.

**A `while true` loop without a `break` never finishes**: only `return` (or a panic) leaves it. So a function can end with one, with nothing after it, and a line after it is reported as code that never runs:

```
fn first_free(seats: List[Bool]) -> Int {
  var i = 0
  while true {
    if not seats[i] {
      return i
    }
    i += 1
  }
}
```

### The short `if`

`condition ? value_if_true : value_if_false` picks one of two values. It is exactly `if condition { value_if_true } else { value_if_false }`, so the same rules apply: the condition is a `Bool`, both values have the same type, and only the chosen one is computed.

```
let label = n > 0 ? "positive" : "not positive"
let fee = total >= 5000 ? 0 : 990
let sign = n > 0 ? "positive" : n < 0 ? "negative" : "zero"   // read as if / else if / else
print("{n} items: {n >= 3 ? price * n * 9 / 10 : price * n} cents")

let shipping = total >= 5000     // the only calculation whose lines may start with ? and : without parentheses
  ? 0
  : 990
```

- **Spaces matter around `?`.** A `?` with a space before it starts a short `if`; a `?` stuck to a value is the error operator (`read_line(f)?`). Both can appear in one line: `let h = half(n)?` and then `h > 10 ? h : 0`. Writing `n > 0? "yes" : "no"` is a compile error that says to add the space. `binx fmt` puts one space on each side of the short `if`'s `?` and `:`.
- **It is done last.** Everything else in the condition is worked out first: `a + b > 10 ? x : y` compares `a + b` with 10. `??` takes everything after it, so write `(city ?? "Quebec") == "Quebec" ? ...` with parentheses.
- **Chains read right to left.** `a ? x : b ? y : z` is `a ? x : (b ? y : z)`, the same as `if a { x } else if b { y } else { z }`.
- **For more than a value, use `if`.** Both sides of a short `if` are single expressions. When a branch needs statements, write the long form.

### A default for empty values: `?:`

`a ?: b` is `a`, or `b` when `a` is empty: `""`, `[]` or `{}`.

```
let display = name ?: "Anonymous"
let shown = tags ?: ["general"]
let first = nickname ?: username ?: "guest"   // the first one that isn't empty
let city = (form_city ?? "") ?: "Montreal"    // none or empty: `??` first
```

- **Only text, Lists and Maps can be empty.** A 0 is a real quantity, not a missing one, so `qty ?: 1` is a compile error that says to write the rule out: `qty > 0 ? qty : 1`.
- **`??` is for missing values, `?:` for empty ones.** `?:` on an optional (`String?`) is an error that points to `??`. For "missing or empty", use both: `(city ?? "") ?: "Montreal"`.
- Both sides have the same type, `b` is only computed when `a` is empty, and like `??` it takes everything after it.

## `match`

```
match req.path {
  "/" -> http.text("home")
  "/health" -> http.text("ok")
  _ -> http.text("not found").status(404)
}

match user {
  some(u) -> {
    print("hello {u.name}")      // an arm can have several lines,
    count += 1                   // up to the next pattern
  }
  none -> print("nobody")
}
```

**Patterns:**

| Pattern | Matches |
|---|---|
| `some(name)` | The value inside an optional, bound to `name` |
| `none` | A missing optional |
| `42`, `-1` | An Int |
| `"text"` | A String |
| `true` / `false` | A Bool |
| `Card(last4, cents)` | A case of an enum, reading its fields in order (`_` skips one) |
| `Cash`, `Card` | A case of an enum, without reading its fields |
| `_` | Anything |

**Several patterns with one answer** go before the same arrow, separated by commas:

```binx
fn hours(day: String) -> String {
  match day {
    "sat", "sun" -> "10 to 4"
    "mon" -> "closed"
    _ -> "9 to 6"
  }
}

fn main() {
  print(hours("sun"))   // 10 to 4
}
```

They can't give names, since only one of them has the value: write `Card(_), Cash -> ...`.

A `match` must handle every possible value. For an optional, that means `some(...)` and `none`. For a Bool, `true` and `false`. For an enum, every case. For an Int or String, finish with `_`. Like `if`, `match` can produce a value. Its arms go between braces, one per line: `pattern -> statement`, or `pattern -> { ... }` for several lines. Short arms may also share a line, separated by commas: `match n { 0 -> "none", 1 -> "one", _ -> "many" }`.

**The first arm that fits is the one that runs**, so an arm after `_`, or the same case twice, is an error. And a name inside a pattern is a new variable: `err(e)` calls the error `e`.

**`some(...)`, `ok(...)` and `err(...)` can say what they must hold**: a text, a number, a Bool or a case in `some(...)` and `ok(...)`, and a [kind of failure](#errors-t-catch-and-failure-kinds) in `err(...)`. The arms below take the rest:

```binx
fn discount(code: String?) -> Int {
  match code {
    some("SUMMER"), some("ÉTÉ") -> 10
    some(other) -> other.len() > 20 ? 1 : 0
    none -> 0
  }
}

fn find(id: Int) -> String! {
  id == 1 ? "Laval" : NotFound("order {id} not found")
}

fn status(id: Int) -> Int {
  match find(id) {
    ok(_) -> 200
    err(NotFound) -> 404
    err(e) -> {
      print(e.message)
      500
    }
  }
}

fn main() {
  print("{discount("ÉTÉ")} {discount("winter")} {discount(none)}")   // 10 0 0
  print("{status(1)} {status(2)}")                                   // 200 404
}
```

A name in lowercase is a new variable, and one with a capital is a case: `some(Paid)`. For a function that gives a `T?!`, `ok(some(d))` and `ok(none)` tell a value from nothing ([below](#-and-failures)). Inside another case only names go: for `Order(Paid)`, write `Order(s) -> match s { Paid -> ... }`.

## Operators

From lowest to highest precedence:

| Operators | Meaning | Works on |
|---|---|---|
| `c ? a : b` | The short `if`: `a` when `c` is true, else `b` (right-associative; a space before `?`) | `Bool` condition; `a` and `b` of one type |
| `x catch { ... }`, `x catch Kind(e) { ... }` | Handle a failure of `x` here | `T!` |
| `??` `?:` | One level, right-associative: `??` gives a value or a default (`T?`, or `T!` with a value, on the left; after a `T?!` it's only for the missing value, and the failure passes up); `?:` a value, or a default when empty (`String`, `List`, `Map`, both sides one type). `a ?: b ?? c` is `a ?: (b ?? c)` | see left |
| `or` | Logical or (short-circuit) | `Bool` |
| `and` | Logical and (short-circuit) | `Bool` |
| `not` | Logical not | `Bool` |
| `==` `!=` `<` `<=` `>` `>=` | Comparison (can't be chained: write `a < b and b < c`) | `==`/`!=`: everything but functions, channels, processes and [optionals](#comparing-with-); ordering: the three number types, `String` and `Bytes` |
| `\|` | Bitwise or | `Int` |
| `^` | Bitwise exclusive or | `Int` |
| `&` | Bitwise and | `Int` |
| `<<` `>>` | Shift left; shift right (keeps the sign) | `Int`, by 0 to 63 |
| `+` `-` `+%` `-%` | Add, subtract; `+` also joins strings. `+%` and `-%` wrap around instead of stopping on overflow | `Int`, `Float`, `Decimal`, `String` (`+` only); `+%` `-%`: `Int` |
| `*` `/` `%` `*%` | Multiply, divide, remainder; `*%` wraps around | `Int`, `Float`, `Decimal` (`%` and `*%` are `Int` only) |
| | Statements, not expressions: `=` `+=` `-=` `*=` `/=` `%=` `&=` `\|=` `^=` `<<=` `>>=` `++` `--` | |
| `-x` `~x` | Negate; flip every bit (`~x` is `-x - 1`) | `-`: `Int`, `Float`, `Decimal`; `~`: `Int` |
| `.` `[]` `()` `?` | Field or method, index, call; `?` stuck to a value passes on an error | `?`: `T!` |
| `spawn f(x)` | Runs the call in a new process; as a value it gives the `Process` | a call to one of your functions |

Both sides of an operator have the same type: `Int` with `Int`, `Float` with `Float`, `Decimal` with `Decimal`.

### Comparing with `==`

Two values are equal when everything in them is: types field by field, enums by case and fields, lists item by item, Maps by keys and values (in any order).

```binx
type Point {
  x: Int
  y: Int
}

enum Status {
  Waiting
  Moving(city: String)
}

fn main() {
  print(Point(1, 2) == Point(1, 2))         // true
  let now: Status = Moving("Laval")
  print(now == Waiting)                     // false
  print(now != Moving("Quebec"))            // true
  print([1, 2] == [2, 1])                   // false
  print({"a": 1, "b": 2} == {"b": 2, "a": 1})     // true
}
```

- `[]` and `{}` take their type from the other side: `names == []`, `counts == {}`.
- An optional isn't compared by itself: `x == none` is an error, and `match` or `??` says what happens without a value. Inside a type or a list, two `none`s are equal. In a test, `assert_eq(find(7), none)` compares it as it is.
- A type that holds a function, a channel or a process has no `==`: compare the fields you need.
- A `NaN` in a field makes a value different from itself, as `NaN == NaN` is `false`.

**Bit operators** work on the 64 bits of an `Int` (two's complement), and bind before comparisons: `a & mask == 0` compares `a & mask` with 0. `&&` and `||` aren't BinX: the compiler says to write `and` and `or`, and `&` on two `Bool`s points there too.

```
let flags = 0b0101
let has_read = flags & 0b0001 != 0       // true
let packed = (r << 16) | (g << 8) | b    // three bytes in one Int
let low = value & 0xFF                   // the lowest byte
```

**Shifts** take a count from 0 to 63. A count outside that range stops the program ("shift out of range"), and a fixed one (`x << 64`) is a compile error. `--unchecked` takes the count modulo 64 instead, as the processor does. `<<` doesn't check whether bits are shifted out of the top: `1 << 63` is the smallest `Int`. `>>` copies the sign bit, so `-16 >> 2` is `-4`.

**Wrap-around arithmetic: `+%`, `-%`, `*%`.** `Int` holds whole numbers up to 9,223,372,036,854,775,807. A plain `+`, `-` or `*` whose result doesn't fit stops the program ("integer overflow"): a total that silently rolls over is a wrong total. `+%`, `-%` and `*%` roll over instead, on purpose, like a car's odometer: the largest `Int` `+% 1` is the smallest one. Use them where wrapping is the point, never for money or counts: hashes, checksums, random number generators.

```
let big = 9223372036854775807
print(big +% 1)                      // -9223372036854775808
var h = 1469598103934665603          // an FNV-1a hash of some text
for i in 0..text.len() {
  h = (h ^ text.byte(i)) *% 1099511628211
}
```

They're the processor's plain arithmetic, with no check, so they're as fast as C's. To make every `+ - *` of one function wrap, use [`@unchecked(overflow)`](#settings-on-a-function-inline-unchecked-) instead.

Integer division truncates toward zero: `-7 / 2` is `-3` and `-7 % 2` is `-1`. Dividing an `Int` by zero stops the program, in every build mode. `Float` division follows IEEE 754 instead (`1.0 / 0.0` is `inf`).

## Modules and `import`

```
// shapes.bx
type Rect {
  w: Int
  h: Int

  fn area(self) -> Int {
    self.w * self.h
  }
}

fn square(side: Int) -> Rect {
  Rect(side, side)
}
```

```
// main.bx
import shapes

fn main() {
  let r = shapes.square(3)   // a function of the module: module.name
  print(r.area())            // a method of the value: value.name
}
```

- `import name` first looks for a standard-library module (`http`, `json`, `fs`, `sqlite`, `time`... [all of them](stdlib.md)), then for `name.bx` in the same folder as the importing file, then in the project's folder (the one with `binx.json`). Files in folders are [below](#files-in-folders-import-modelsorder).
- Use a module's types and functions through its name: `shapes.Rect` and `shapes.square`.
- Each module is loaded once, however many files import it.
- **An `import` that's never used is an error** (`module json is imported but never used`), so unused imports can't pile up. `binx check --fix` removes the line.
- Only the code you actually use ends up in the executable. The linker removes every function nothing calls, from your modules, the standard library and the runtime. A small calculator that never imports `json` or `http` contains none of their code: about 170 KB in all on a Mac.

### Using names without the module: `import shapes.{square, Rect}`

When a file uses a few names from a module over and over, list them in braces. Those names then work without the module in front:

```
import shapes.{square, Rect}

fn biggest(shapes_list: List[Rect]) -> Int {
  var best = 0
  for r in shapes_list {
    if r.area() > best {
      best = r.area()
    }
  }
  best
}

fn main() {
  let r = square(3)                   // same as shapes.square(3)
  print(biggest([r, Rect(2, 5)]))     // Rect: same as shapes.Rect
}
```

- Functions, types and constants can be listed. Methods aren't: they're called on a value, `r.area()`.
- The module's name still works too: `shapes.square(3)` and `square(3)` are the same call.
- **One name, one meaning.** A listed name can't also be a function, type, constant or variable of the file, two `import` lines can't bring the same name, and built-in names like `print` can't be listed. Each of these is an error on the `import` line, saying what to write instead.
- **With braces, only the names in them count**: `import x.settings.{one}` and `import y.settings.{two}` can stand together, and so can `import app.util` and `import util.{BASE}`, and a file called like a standard module, `import net.websocket.{frame}`. To write `settings.one()`, give the file a name of its own: `import x.settings as x_settings`.
- **A function may have its file's name**: after `import providers.mailgun.{mailgun}`, `mailgun(key)` is the function, and `mailgun.LIMIT` is what the file `mailgun.bx` has. A constant can't, because `prices.len()` could mean either.
- **A listed name you don't use is an error**, like an unused import: `` `median` is imported but never used``.
- A long list can span lines:

  ```
  import money.{
    Money,
    TAX_PERCENT,
    round_cents,
  }
  ```

Why braces, and not every name of every import automatically? Because then a new function added to a package could silently take over a call in your file. With braces, only the names you listed are bare, and the compiler checks them all. Without braces, a function from another file is always `module.name`, so you can always tell where it comes from.

### Files in folders: `import models.{Order}`

When a project grows, put its files in folders. Say you have this shop:

```text
shop/
  binx.json
  main.bx
  controllers/
    orders.bx         fn show, fn store
    clients.bx
    admin/reports.bx
  models/
    order.bx          type Order
    order_line.bx     type OrderLine
```

A dot goes into a folder:

```
import models.{Order, OrderLine}         // types, each from the file named after it
import controllers.{orders, clients}     // files: orders.show, clients.index
import controllers.admin.reports         // one file: reports.index
import controllers.admin.reports as sums // the same file, called `sums` here
import models.order.{Order, empty}       // names from one file
```

- **A capital letter means a type**, in the file named after it: `Order` is in `order.bx`, `OrderLine` in `order_line.bx`. For a type kept elsewhere, name the file: `import models.people.{Client}`.
- **A small letter means a file**, used by its last name: `orders.show`, not `controllers.orders.show`.
- Importing a type brings its file along: after `import models.{Order}`, `order.empty()` works too.
- **Where BinX looks:** next to the file that has the `import`, then in the project's folder. So `controllers/orders.bx` writes `import models.{Order}`, the same as `main.bx` does.
- Two files can have the same name in different folders. A file that needs both gives one another name: `import old.order as old_order`.
- A standard module always wins when it's imported by its name alone: `import http` is BinX's own, also beside a file or a folder called `http`. With braces the name is a path to your files: `import net.websocket.{frame}` reads `net/websocket.bx`.
- Capitals must match the file's: `import Models.order` is an error on a Mac too, because it would be one on Linux.
- A misspelled name is an error that says what the folder has.

There's nothing to declare: no `namespace` line and no list of modules. The folder is the name. And a program made of folders is as fast as one in a single file.

BinX doesn't ask for any folder in particular. `models` and `controllers` are names many people know; `orders/` with everything about orders inside works just as well.

### Calling a module by another name: `import math as m`

```
import observability_helpers as obs
import math as m

fn main() {
  print(m.pi())
  obs.start()
}
```

- In that file, the module is called only by its new name: `m.pi()`, not `math.pi()`.
- The new name can't be a standard module's (`import math as json` is refused), so `json.` always means the standard `json`.
- A module is imported once per file, under one name: `import math` and `import math as m` together are an error.
- An import takes names in braces or a new name, not both.

### Offering a name from an inner file: `export`

A package or a module that grows is split into files, but the people who use it shouldn't have to know which file has what. Its main file says which names it offers from the others:

```
// mail.bx, the file that people import
export parts.message.{Message, Attachment}
export parts.sending.{send}
```

```
// your program
import mail

fn main() {
  let m = mail.Message(to: "ana@example.com")
  mail.send(m)
}
```

- `mail.Message` *is* the type in `parts/message.bx`: the same type under one name, with its methods. Error messages say `mail.Message` too.
- Functions, types, interfaces, marks and constants can be exported. An enum brings its cases: `mail.Sent`.
- It's written like an `import` with names in braces, folders included: `export parts.{Message}` takes `Message` from `parts/message.bx`. The names also work in the file itself, and not using one there is fine.
- **What isn't in an `export` stays inside.** People can't reach a package's inner files, so everything you don't list can change without breaking anyone. A `private` function or type can't be exported.
- **Names of a package you depend on, too**: when `files.find(...)` takes a rule of the package `glob`, `export glob.{Matching}` in `files.bx` lets people write `files.Matching` without adding `glob` to their project. It's the same type for who has both. What you pass on is part of what you promise: if `glob` changes it, your package changes.
- Not the names of BinX's own modules: a program that needs `http.Request` imports `http` itself.
- One name, one meaning: a name exported twice, or also declared in the file, is an error. One file may have several `export` lines, each with its own names, so they can stand in groups under a comment.

`export` is a word only at the start of a line outside functions.

### Private functions and types: `private`

A file's own steps, which other files shouldn't call, are `private fn`:

```
// shop.bx
fn total(price: Int) -> Int {
  price + taxes(price)
}

private fn taxes(price: Int) -> Int {
  price * 14975 / 100000      // GST + QST
}
```

- `shop.total(100)` works anywhere; `shop.taxes(100)` in another file is an error that says it's private to `shop`, and editors don't offer it after `shop.`. So a package can change or remove its private steps without breaking anyone's code.
- **Your tests can call it:** a test file (a name ending in `_test.bx`, like `shop_test.bx` or `tests/prices_test.bx`) calls `shop.taxes` like any function. That holds for all of your project's files, those in folders too. A package's private functions stay private even to your tests: you test a package through what it offers.
- **A field can be private too**: [`private cents: Int`](#private-fields) in a type.
- `private type` and `private enum` do the same for a type only this file needs: other files can't name it. A type's methods take `private` too: [`private fn`](#methods) inside a type is called only by that type's methods. Constants are always usable by the files that import them.

## Methods

BinX has no classes, but a type can have **methods**: functions written inside it, after its fields. A method takes `self` first, the value it's called on, and is called with a dot.

```
type Order {
  city: String
  lines: List[Line]

  // A method that reads the order.
  fn total(self) -> Int {
    var sum = 0
    for l in self.lines {
      sum += l.cents
    }
    sum
  }

  // A method that gives back a changed copy.
  fn with_city(self, city: String) -> Order {
    var o = self
    o.city = city
    o
  }

  // A method that changes the order it's called on.
  var fn add(self, line: Line) {
    if self.is_full() {
      return
    }
    self.lines.push(line)
  }

  // A method only Order's own methods can call.
  private fn is_full(self) -> Bool {
    self.lines.len() >= MAX_LINES
  }
}

fn main() {
  var order = Order("Montreal", [])
  order.add(Line("café", 275))                 // changes `order`
  let laval = order.with_city("Laval")        // `order` is still in Montreal
  print("{order.total()} cents, {laval.city}")
}
```

The rules, all checked when the program compiles:

- **Fields first, then methods.** A method takes `self` first; you don't write its type. Without `self`, it's [a function of the type](#functions-of-a-type-orderfind1).
- **`x.name()` means one thing: a method of `x`'s type** (or a built-in one, like `text.len()`). It never finds a function of the same name somewhere else, so a new function in another file or package can't change what your code calls. A plain function is called with the value inside the parentheses: `double(n)`, `geo.area(shape)`.
- **A method can't have the name of a field** of its type, so `order.city` is always the field and `order.total()` always the method.
- **A plain `fn` can't change `self`.** To change a copy, write `var copy = self`, change it, and return it, as `with_city` does above. That's how the standard library's settings read: `http.with_token(t).timeout(5_000)`.
- **`var fn` changes the value it's called on**, which must be a `var`: `order.add(line)`. It can also [give an answer](#a-method-that-changes-and-answers). The compiler refuses it on a `let`, on a list item (`orders[0].add(line)`: take the item out, change it, put it back), or as a value.
- **`private fn`** can be called only by the type's own methods. Use it for the steps a type needs inside, so they don't show up when you type a dot.
- **Enums have methods too**, written after the cases. `match self { ... }` reads the case.
- **Many types can use the same method name**: `Order.total()` and `Invoice.total()` are separate, and the compiler picks the one of the value's type.
- **No type-level variables, no inheritance.** A type holds data and its methods; to share behaviour, put one type inside another, or write a function that takes either.

### A method that changes and answers

A `var fn` may give something back too, or fail: a reader that moves on and gives what it read, a stack that takes its last item, a writer whose file can be full.

```binx
type Reader {
  data: String
  at: Int = 0

  // The next word, or `none` at the end.
  var fn next(self) -> String? {
    if self.at >= self.data.len() {
      return none
    }
    let rest = self.data.slice(self.at, self.data.len())
    let word = rest.split(" ")[0]
    self.at += word.len() + 1
    word
  }
}

fn main() {
  var r = Reader("deux cafés svp")
  let first = r.next() ?? "nothing"      // `r` has moved on
  match r.next() {
    some(w) -> print("{first}, then {w}")
    none -> print("only {first}")
  }
}
```

One rule comes with it: **the call is the first thing its line does**, so nobody has to guess whether the rest of the line saw the value before the change or after. These are fine:

```
let word = r.next()
let word = r.next() ?? "nothing"
return r.next()
total += r.next_number()
if r.skip() { ... }
match r.next() {
  some(w) -> print(w)
  none -> print("the end")
}
for line in r.lines() { ... }
out.write(data) catch e { ... }
```

`print(r.next())`, `r.next() + r.next()` and `while r.next() { ... }` are refused, and the message shows what to write: the answer in a variable, on a line of its own.

If the method fails halfway, what it had changed by then stays changed. An answer nobody uses is an error, as [everywhere](#an-answer-nobody-uses): `let _ = r.next()` says it's on purpose.

### Private fields

`private` before a field keeps it for the type's own file:

```
// bank.bx
type Account {
  owner: String
  private cents: Int = 0

  fn balance(self) -> Int {
    self.cents
  }

  var fn put(self, more: Int) {
    self.cents += more
  }
}

fn open(owner: String, first: Int) -> Account {
  Account(owner, first)
}
```

In another file, `account.owner` and `account.balance()` work, and `account.cents` is an error, to read it as much as to change it. So nobody makes a balance that your functions wouldn't, and you can change how it's kept without breaking anyone.

- **Making one**: another file can't give the field a value. If it has a default, `bank.Account("Ana")` works and takes it; if not, only the type's file makes such a value, so offer a function that does, like `open`.
- **Who may use it**: the whole file that declares the type (its functions too, not only its methods), the files that are [a part of the type](#adding-methods-to-other-types-extend), the marks you put on the type or on its fields, and your project's tests.
- **JSON, forms and rows don't fill it, and `json.encode` doesn't write it**: a type with a private field is refused there, when the program compiles. Write a type with what others may see (`type AccountView { owner: String  balance: Int }`), and make one from the other.
- `==`, `dump` and copies take the whole value, private fields included. To keep a password out of logs, use [`#[Sensitive]`](attributes.md).

A private field belongs to the file, and not only to the type.

Methods cost nothing extra: `order.total()` compiles to the same direct call as a plain function, with no table to look it up in.

There is no inheritance, and values are copies, never shared objects. See [faq.md](faq.md#why-doesnt-binx-have-classes) for why.

### Functions of a type: `Order.find(1)`

A function inside a type that doesn't take `self` belongs to the type, not to one of its values. It's called on the type's name:

```
type Order {
  id: Int
  city: String = "Montreal"

  // A function of the type: no `self`.
  fn find(id: Int) -> Order! {
    if id < 1 {
      return NotFound("order {id} not found")
    }
    Order(id: id)
  }

  // A method: it reads the order it's called on.
  fn label(self) -> String {
    "{self.id}, {self.city}"
  }
}

fn main() -> ! {
  let order = Order.find(7)
  print(order.label())
}
```

- Use one where the type's name makes the call clearer: finding one, making one from something else (`Status.from("paid")`), or listing all of them.
- From another file it's `orders.Order.find(1)`, or `Order.find(1)` after `import orders.{Order}`.
- `private fn` without `self` can be called only by the type's own functions and methods.
- It's a value too: `let find = Order.find`.
- Enums have them as well, and `extend` can add one to another file's type: `extend http.Request { fn fake() -> http.Request { ... } }`, then `http.Request.fake()`.
- A type still holds no shared variables: a function of the type works with what it's given.

It costs the same as any function call.

### Adding methods to other types: `extend`

A file can add methods to a type that isn't its own: one of another file or package, or a built-in one like `String` or `List[Int]`. The compiler checks them like any other method:

```
// web.bx
import http

extend http.Request {
  fn expects_json(self) -> Bool {
    (self.header("Accept") ?? "").contains("json")
  }
}

extend String {
  fn slug(self) -> String {
    self.trim().lower().replace(" ", "-")
  }
}
```

Every file that imports `web` can then write `req.expects_json()` and `"Old Port".slug()`. Files that don't, can't: what a type can do depends only on the imports at the top of the file you're reading.

- **`extend` only adds.** A name the type already has, for a method or a field, is an error: no package can change what `req.header(...)` does.
- **Two files or packages that add the same name** can both be imported. `req.wants_json()` is then an error, since it could mean either, until you say which one, with the name you imported it under and the value first:

  ```
  import acme_web as acme
  import web

  acme.wants_json(req)
  web.wants_json(req)
  ```
- The added methods work like any other: they take `self` first, `var fn` changes it, `private fn` is for this file's own steps. They can't reach the type's private methods, nor add fields.
- **A type of your own can be in several files.** When the type's own file imports the file with the `extend`, what it adds is a part of the type: it's there wherever the type is, with no other `import`, and the parts can call each other's private methods.

  ```
  // order.bx
  import order_text

  type Order {
    id: Int
  }
  ```

  ```
  // order_text.bx
  import order.{Order}

  extend Order {
    fn title(self) -> String {
      "Order {self.id}"
    }
  }
  ```

  A file that imports only `order` can write `o.title()`.
- With `implements`, it also says that the type has an [interface](generics-and-interfaces.md#types-from-other-files): `extend redis.Client implements Cache { ... }`.
- It takes one exact type: `extend List[Int]` adds to lists of `Int` and no others. For a type of your own file, write the method inside it.
- The method can have types of its own: `extend box.Box { fn pairs[T](self, x: T) -> List[T] { ... } }`.

`extend` is a word only at the start of a line outside functions: a variable can still be called `extend`.

## Functions as values

A function's name can be passed as a value. Its type is written `fn(ParamTypes) -> Result`:

```
fn twice(f: fn(Int) -> Int, x: Int) -> Int {
  f(f(x))
}

fn inc(n: Int) -> Int {
  n + 1
}

print(twice(inc, 5))          // 7
http.serve(8080, route)?       // the web server takes your handler this way
```

**A method of a value** can be passed too, by its name without parentheses. It takes the value with it, copied at that moment, as a closure does:

```
type Shop {
  rate: Int

  fn price(self, cents: Int) -> Int {
    cents * (100 + self.rate) / 100
  }
}

let shop = Shop(15)
print(twice(shop.price, 200))           // 264
let app = http.routes().get('/orders/{id}', orders.show)     // a route, answered by a method
```

A `var fn` can't be passed: it would change a copy.

**A function that can't fail goes where one that may is wanted**: `fn(Int) -> Int` fits `fn(Int) -> Int!`, and `fn(Int)` fits `fn(Int) -> !`. The other way round is an error, since a failure would have nowhere to go.

### Closures

A closure is a function written right where it's used, without a name. It's a value, like a named function passed by name:

```
let with_tax = fn(price: Int) => price * 115 / 100
print(with_tax(200))          // 230
```

After `=>` comes one expression, the result. For more than one line, use a block, and the last expression is the result, as in any function:

```
let label = fn(seats: Int) -> String {
  if seats == 0 {
    return "full"
  }
  "{seats} seats left"
}
```

**Types can come from where it's used.** When a closure is passed to a parameter, stored with its type written, put in a typed list or returned by a function, its parameter and result types come from there, so you can leave them out:

```
fn keep(flights: List[Flight], wanted: fn(Flight) -> Bool) -> List[Flight] { ... }

let open = keep(flights, fn(f) => f.seats_left > 0)     // f is a Flight
let cheap: fn(Flight) -> Bool = fn(f) => f.price < 500
```

A closure that grows from one line to several only loses its `=>`: `fn(f) => f.price < 500` becomes `fn(f) {`, the lines, and `}`. The types can still be left out, `return` works, and the last line is the answer:

```binx
let cheap: fn(Flight) -> Bool = fn(f) {
  if f.seats_left == 0 {
    return false
  }
  f.price < 500
}
```

(After `=>`, a `{` begins a Map: `fn(f) => {"price": f.price}`.)

Anywhere else, write the parameter types (`fn(x: Int) => ...`); BinX says so if one is missing. The result type is worked out from the body; write it (`-> Int`) when the body uses `return`.

**A closure copies the variables it uses** when it's created, the way passing them to a function would:

```
let city = "Montreal"
let from_here = fn(f: Flight) => f.from == city    // has its own copy of city
```

So a closure can't change a variable from outside it: `total = total + x` or `cities.push(x)` inside one is an error, which says to return the new value instead. And changing a variable after the closure was made doesn't change the closure's copy. Copying keeps BinX's promises: a closure can be sent to another process (`spawn worker(fn(x) => x + offset)`) with no data shared, and since a closure never refers to itself, reference counting frees it as soon as it's no longer used, with no garbage collector.

To build up a result, let the function that calls the closure collect it, or have the closure return the new value:

```
var total = 0
let add_tax = fn(price: Int) => price * 115 / 100
for p in prices {
  total = total + add_tax(p)
}
```

**Functions that make functions:**

```
fn discount(percent: Int) -> fn(Int) -> Int {
  fn(price) => price - price * percent / 100
}

let summer = discount(15)
print(summer(400))            // 340
```

**In types and lists:** a field or a list item can hold a function (`test: fn(Int) -> Bool`, `List[fn(Int) -> Int]`). Call it where it is: `rule.test(5)`, `checks[0](5)`. What a call gives back can be called too: `discount(15)(400)`.

**A function that may be missing** has its type in parentheses, then `?`:

```binx
type Options {
  key: (fn(String) -> String)? = none
}

fn shown(text: String, o: Options) -> String {
  match o.key {
    some(f) -> f(text)
    none -> text
  }
}

fn main() {
  print(shown("Laval", Options()))                          // Laval
  print(shown("Laval", Options(key: fn(s) => s.upper())))   // LAVAL
}
```

Without the parentheses, `fn(String) -> String?` is a function that gives back a `String?`. A function that may fail to be given is `(fn(Int) -> Int)!`.

**What a closure costs:** one that uses nothing from outside costs exactly what a named function costs. One that copies variables makes one small object when it's created (the copies, plus where its code is), freed after its last use; each call then costs one extra memory read. A web handler written as a closure (`http.serve(8080, fn(req) => ...)`) is made once, when the server starts.

## Processes and channels

```
fn worker(id: Int, jobs: Channel[String], done: Channel[Int]) {
  for job in jobs {
    print("worker {id}: {job}")
  }
  done.send(id)
}

fn main() {
  let jobs: Channel[String] = channel()
  let done: Channel[Int] = channel()
  for w in 0..4 {
    spawn worker(w, jobs, done)
  }
  jobs.send("a")
  jobs.send("b")
  jobs.close()
  for i in 0..4 {
    let _ = done.receive()
  }
}
```

- `spawn f(args)` starts `f` as a new lightweight process and continues at once. Any named function or method can be spawned, yours or a library's (`spawn time.sleep(200)`), or a function kept in a variable, but not a built-in like `print`.
- Used as a value, `let p = spawn f(args)` gives a `Process`: with `import process`, `p.wait()` says whether it finished, crashed or was stopped, `p.stop()` stops it, `process.link(p)` ties two processes together, and `process.supervise([...])` restarts processes that crash or go over a memory limit. See the [concurrency guide](concurrency.md#knowing-when-a-process-ends-and-why).
- The arguments are copied into the new process, so processes never share data.
- `ch.send(x)` doesn't wait on a plain `channel()`, which has no fixed capacity. A channel with a size, `channel(1000)`, makes a sender wait while it's full (see [channels with a size](concurrency.md#channels-with-a-size-a-slow-reader-slows-the-writer)).
- On a channel with a size, `ch.send(x)` waits for room. `ch.send_within(x, ms)` waits at most `ms` milliseconds, and gives `false` when there was none.
- `ch.receive()` waits for a message and gives `T?`, which is `none` once the channel is closed and empty. `ch.receive_within(ms)` waits at most `ms` milliseconds and answers `Message(x)`, `TimedOut` or `Closed`; `.value()` on that gives a `T?` (see [time limits](concurrency.md#time-limits-dont-wait-forever)).
- `let inbox: Channel[Email] = channel_named("mailer")` gives the program's channel with that name, the same one for every process that asks (see [names](concurrency.md#names-find-a-service-after-it-restarts)).
- `for x in ch` receives until the channel is closed and empty.
- A channel can't carry optional values (`Channel[Int?]`): `none` from a channel means it's closed. See [when there is nothing to send](concurrency.md#when-there-is-nothing-to-send).
- `ch.close()` closes the channel. Sending on a closed channel stops the process.

The [concurrency guide](concurrency.md) explains scheduling, crashes and deadlock detection.

## JSON

```
import json

let text = json.encode(User("Ana", 31, none))   // {"name":"Ana","age":31,"email":null}
let user: User? = json.decode(text)              // none if the text doesn't fit the type; `User` or `User!`: an error that says why
```

A parameter of type `Json` accepts any encodable value and receives its JSON text, so your own functions can take "anything as JSON" the way `http.json` does. Given on to another `Json` parameter, it goes as it is: `fn created(data: Json) -> http.Response { http.json(data).status(201) }`. Fields marked [`#[Sensitive]`](#hiding-secrets-sensitive) are written `"[hidden]"`. Encodable values: `Int`, `Float`, `Decimal`, `Bool`, `String`, lists, Maps, optionals, and your own types made of those. A Map is a JSON object with its keys in order; `Int` keys are written as strings (`{"12": "x"}`), and decoding rejects keys that aren't whole numbers. A `Decimal` is written exactly, with its decimal places (`19.90`), and read exactly from any JSON number. A `Float` is written the way `print` writes it, and `NaN` or infinity become `null` (JSON has no such numbers). Decoding a `Float` accepts any JSON number (`3` is `3.0`) and rejects numbers too large for a `Float`. See the [standard library](stdlib.md#json).

## Hiding secrets: `#[Sensitive]`

Mark a field that holds a secret (a password, an API key, a card number) with `#[Sensitive]` on the line above it:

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

**Where it's hidden.** Everywhere BinX writes a value for you, so a secret can't end up in a log by accident:

- `json.encode`, and every value passed as `Json`: a log line, a span attribute in the [`observe` package](https://github.com/binx-packages/observe), an HTTP response from `http.json`, a body from `.post(url, data)`. The field is written `"[hidden]"`.
- `dump` and `dd`: `password: [hidden]`.
- A value of your own type can't go into text (`"{login}"`) or `print` at all, so those never show it either.

**Where it isn't.** The code that reads the field on purpose gets the real value: `login.password` is the password. Reading JSON fills it as usual (`json.decode` of a login form), so a hidden field can still come in.

**Sending a secret on purpose.** `json.encode_with_secrets(value)` writes every field as it is, for the one place that must send it, like a login to a partner's API: `http.request().with_body(json.encode_with_secrets(login), "application/json").send("POST", url)`. The long name stands out in a code review.

**A whole type.** `#[Sensitive]` above `type` hides every field of it, and any field that holds it, so a secret wrapped in its own type is hidden wherever it goes:

```binx
import json

#[Sensitive]
type ApiKey {
  value: String
}

type Partner {
  name: String
  key: ApiKey
}

fn main() {
  print(json.encode(Partner("Desjardins", ApiKey("k-123"))))
}
// prints:
// {"name":"Desjardins","key":"[hidden]"}
```

Rules:

- An attribute goes on its own line, above the field or the `type` it marks. `#[Sensitive]` and [`#[Tag(...)]`](attributes.md#tags-tag) are the attributes so far.
- `#[Sensitive]` on a method, a function or an `enum` is an error, and so is any other name (`#[Validate]`, `#[SensitiveParameter]`): the message says where it goes. BinX never shows a function's arguments (a panic shows its message, not the call), so there's nothing to hide on a parameter.
- `binx fmt` keeps attributes as written.

All settings and attributes on one page: [Settings and attributes](attributes.md).

## Built-in functions

| Function | Meaning |
|---|---|
| `print(a, b, ...)` | Prints the values (`Int`, `Float`, `Decimal`, `Bool`, `String`) joined together with no separator, then a newline. `print()` prints an empty line. |
| `channel()` | Makes a new channel; its type comes from the variable: `let ch: Channel[Int] = channel()`. `channel(1000)` holds at most 1000 messages: a sender waits while it's full. |
| `error("message")` | The error of a result: `return error("user {id} not found")` in a function returning `User!` or `!`. See [Errors](#errors-t-catch-and-failure-kinds). |
| `panic("message")` | Stops the process with the message and the line it was called on: `panic: user 23 not found (at app.bx:12)`. It has no value, so it fits anywhere one is expected: `let user = find(23) ?? panic("user 23 not found")`. |
| `assert(condition)`, `assert(condition, "message")` | Panics if the condition is `false`: with `assertion failed`, or with your message. |
| `assert_eq(actual, expected)` | Panics if the two values differ, showing both: `assert_eq failed: got 114.98, expected 100.00` (two `Decimal`s). Works with everything [`==` compares](#comparing-with-): lists, Maps, types and enums are shown whole, as `dump` shows them. And with optionals: `assert_eq(xs.first(), 5)`, `assert_eq(find(7), none)`. |
| `dump(a, b, ...)` | Debugging: prints any values readably, then the program goes on. See below. |
| `dd(a, b, ...)` | Debugging: prints like `dump`, then stops the whole program ("dump and die"). |

Their names can't be reused for your own functions: `fn panic(...)` is a compile error.

### Debugging with `dump` and `dd`

`dump` shows any values, of any type, with the line it was called on and each expression as you wrote it. `dd` does the same and then stops the program, with exit status 1:

```
fn main() {
  let user = find_user(23)
  let cities = ["Montreal", "Quebec City"]
  dump(user, cities)
  dd(user.email, cities.len())
}
```

```
dump at app.bx:4
  user = User {
    name: "Ana Silva",
    email: none,
    balance: 1234.50,
    address: Address { street: "123 Rue Sainte-Catherine", city: "Montreal" },
    tags: ["admin", "beta"],
  }
  cities = ["Montreal", "Quebec City"]
dd at app.bx:5
  user.email = none
  cities.len() = 2
```

- Your own types show their field names; lists, maps and optionals show their contents (`none` when empty); strings are quoted, so spaces and special characters are visible. A value that fits in 80 columns stays on one line; a longer one gets one line per field or item.
- Values can hold others without end (a `next: Node?` in each `Node`), so `dump` shows 100 inside one another, then `...` for what the last one holds: `next: Node { ... }`. The environment variable `BINX_DUMP_DEPTH`, 1 to 1000, changes that.
- Channels and functions show only what they are (`<channel>`, `<function>`).
- The output goes to standard error, so it doesn't mix with what your program prints for its users. A dump is written all at once, so dumps from different processes never interleave.
- `dd` isn't treated as the end of the function, so you can put one in the middle of working code without the "unreachable code" error for the lines below it.

They're for development only: `binx run`, `binx test`, `binx check` and the playground accept them, and **`binx build` refuses any leftover `dd` or `dump`**, pointing at each one, so a debug dump can never reach a program you ship. There is no flag to allow them in a build.

## Errors the compiler catches

Before your program runs, the compiler rejects:

- **Types:** a value of the wrong type anywhere, unknown names, comparing different types, and implicit conversions.
- **Optionals:** using an optional without checking it, and a `match` that doesn't handle every case.
- **Functions:** a function that can finish without its result, `return` with a value in a function that has none, and calls with the wrong number of arguments.
- **Variables:** changing a `let`, and `push` or `remove` on a list or Map that isn't stored in a `var`.
- **Maps:** a key of the wrong type (`Float` keys aren't allowed), optional values, and a `for` loop over a Map itself.
- **Structure:** code outside functions, a missing `}`, and statements sharing a line.
- **Familiar slips:** `null`, `$var`, `;`, `!`, `&&`, `||`, and `int` instead of `Int`.

Every error points at the exact spot and says how to fix it on its `help:` line. [Error messages](errors.md) lists all of them, each with a program that causes it:

```
error: this value might be none (User?)
  --> app.bx:62:9
   |
62 |   print(find(users, "Ana").name)
   |         ^^^^^^^^^^^^^^^^^^
   = help: unwrap it first: `match x` with `some(v) -> ...` and `none -> ...`, or use `??`
```

The checks that happen while the program runs are described in [Safety and security](security.md).
