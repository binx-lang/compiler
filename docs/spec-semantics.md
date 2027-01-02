# Specification: semantics

Edition 2027. Compiler version 0.1.0.

This part of the specification defines what a BinX program means: which programs are accepted (static semantics) and what an accepted program does when it runs (dynamic semantics). The lexical and syntactic grammar is defined in [the grammar part](spec-grammar.md); how the parts fit together is in [the specification's overview](spec.md). This part refers to syntactic forms by their usual written shape (`let x = e`, `a + b`, `match e { ... }`).

## 0. Conventions

- **Must** states a requirement on programs: a program that breaks it is rejected by the compiler with an error.
- **Is**, **does** and **never** state a guarantee that every conforming implementation gives.
- **Unspecified** means the implementation may choose, and need not document or keep its choice. Programs must not depend on it.
- **Implementation-defined** means the implementation chooses and documents its choice.
- A **panic** is a run-time stop of the current process (section 4.12).
- A **compile error** is a diagnostic that stops the build. Every compile error has a message and a `help:` line. The messages quoted in this part are those of the reference compiler; a second compiler need not use the same wording.
- The reference implementation is the compiler in `src/` (type checker `src/check.rs`), the native runtime in `runtime/*.c`, and the interpreter `src/interp.rs` (used by the playground and `binx interp`). The native build and the interpreter give the same results for everything this part defines; `tests/spec.rs` and `tests/evaluation.rs` check it.

Every example in a ```binx block is a complete file accepted by `binx check`. An example ending in `// prints:` prints exactly the lines that follow. An example ending in `// panics:` stops with a failure exit status and that text on standard error. A ```binx-error block is rejected, with the quoted text in the error.

---

## 1. Programs and modules

### 1.1 Programs

A **program** is a set of modules. One of them is the **root module**: the file given to the compiler (`binx run app.bx`, `binx build app.bx`). The other modules are those the root module imports, directly or through other modules.

A module is one `.bx` file. At its top level it holds only `import` declarations, `type` declarations (records), `enum` declarations and `fn` declarations. Order does not matter: a function or type can be used before the line that declares it, in the same module or in another one.

The root module must declare a function named `main`. It must take no parameters. Its result must be either nothing (`fn main()`) or a unit result (`fn main() -> !`, see 2.11). Any other form is an error:

```binx-error
// error: `main` takes no parameters and returns no value
fn main() -> Int {
  0
}
```

A program without `main` in its root module is rejected with `this program has no `main` function`. A function named `main` in an imported module is an ordinary function. The root module of a program with a `main` can't be imported by its other modules (`main.bx is the file the program starts in, so no file can import it`).

Running a program runs `main` in a new process (section 5). The program ends when `main` ends. Processes still running at that moment are stopped. The exit status is:

| How `main` ends | Exit status |
|---|---|
| It returns normally (or `-> !` and succeeds) | 0 |
| `-> !` and a failure reaches its end | depends on the failure kind (table in 2.11) |
| It panics, or is stopped through a link, or goes over its memory limit | 101 |
| `dd(...)` is called anywhere | 1 |
| A deadlock is detected (5.9) | 101 |

### 1.2 Modules and `import`

`import name` makes module `name` available in the importing module. The name is looked up in this order:

1. A standard module (1.5).
2. A package named `name` in the dependencies of the project or package that contains the importing file (`binx.json`, 1.6).
3. The file `name.bx` in the same folder as the importing file.
4. The file `name.bx` in the project's folder (the one with `binx.json`), or in the package's for a package's file.

If none exists, the import is an error: `module `name` not found`. It is also an error when a dependency and a file `name.bx` beside the importing file both exist.

Rules:

- Each module is loaded once per program, however many modules import it.
- Imports may form cycles (`a` imports `b` and `b` imports `a`). Every declaration of every module is known before any body is checked, so cycles need no special treatment.
- Imports are per module. A module sees another module's declarations only if it imports that module itself. Importing a module does not make that module's own imports visible.
- An import that the module never uses is an error in your own files: `module `json` is imported but never used`. It is not reported for the standard library or for packages.
- There is no wildcard import. A use of another module's declaration is qualified by the module's name, unless the import lists it (below).

**Folders.** `import f.g.m` imports the file `f/g/m.bx`, looked up as in steps 3 and 4 (never a standard module or a package). The module's name in the importing file is the last one, `m`, and everything said here of `import m` applies to it, aliases and listed names included. When `f.g` is a folder, `import f.g.{a, B}` is one import for each name: `a`, starting with a small letter, is `import f.g.a`; `B`, starting with a capital, is `import f.g.b.{B}`, where the file's name is `B` in small letters with `_` before each word (`OrderLine`: `order_line`, `HTTPClient`: `http_client`). A file `m.bx` is found before a folder `m`. These are errors: a folder imported whole (`` `models` is a folder ``), a path that doesn't exist (`` module `f.m` not found ``), and one written with other capitals than the file's (`` it's called `models`, not `Models` ``). Two files of the same name in different folders are different modules, with different types. A package's files are reached by that package only.

**Aliases.** `import m as a` makes module `m` available under the name `a` only: `a.f()` is `m.f()`, and `m.f()` is an error (`module `m` is not imported`) unless the file also has `m` under its own name, which is itself an error (`` `m` is already imported as `a` ``): a module is imported once per file. The alias may not be the module's own name (`` `import math as math` gives `math` the name it already has ``) or the name of a standard module (`` `json` is the name of a standard module ``). Two imports may not use the same name (`` `m` is imported twice ``).

**Listed names.** `import m.{x, y}` imports `m` as usual and, in the importing module only, makes each listed name mean `m.x`. Before checking, every use of a listed name in that module (a call, a value, a type in a signature, a field, a `let`, a closure or a constant) is rewritten to the qualified form, so the listed name and the qualified name are the same declaration in every respect. Each listed name must be a function, record type, enum type or constant declared in `m` (methods and enum cases are not: `` `m` has no `x` ``, with the closest name offered). These are errors, reported at the listed name:

- the same name listed twice in one import (`` `x` is listed twice ``), or by two imports (`` `x` is imported from both `m` and `n` ``);
- a listed name that the importing module declares itself (`` `x` is both imported from `m` and a function of this file ``), or that names a module imported there;
- a built-in name: `print`, `error`, `some`, `none`, `ok`, `err`, `main`, the failure kinds, or a built-in type (`` `print` is built into BinX ``);
- a `private` function or type of `m` (`` `x` is private to the `m` module ``), unless the program is a test file (its main file's name ends in `_test.bx`) and `m` is one of its own modules, not a package's or the standard library's;
- a local variable, parameter or binding with a listed name, anywhere in the module (`` `x` is imported from `m` in this file ``);
- a listed name the module never uses (`` `x` is imported but never used ``).

**Exported names.** `export m.{x, y}` in module `e` is `import m.{x, y}` there, except that a name `e` doesn't use is no error. It also makes `e.x`, in every module that imports `e`, mean the declaration `x` of `m`, in every respect and under both ways of importing it (`e.x`, and `import e.{x}`). `m` is a file of the same project or package as `e`, or a package that it depends on: the names of a standard module can't be exported (`` `m` is a module of BinX, so its names can't be exported ``). `x` is declared in `m` or exported by it in turn. When `x` is an enum, its cases are exported with it, as `e.C`. A variable named `e` is meant before the module, as for any module. These are errors, reported at the exported name:

- the same name exported from two modules (`` `x` is exported from both `m` and `n` ``), or also declared by `e` (`` `x` is both exported from `m` and a function of this file ``);
- a case of an exported enum with the name of another export, or of a declaration or a case of `e` (`` `K` has a case `C`, and this file offers something else with that name ``);
- a `private` function or type of `m`, in a test file too.

No rule makes an unlisted name usable without its module, so adding a declaration to `m` never changes the meaning of code that imports it.

```binx
import math.{pi}

fn main() {
  print(pi() == math.pi())
}
// prints:
// true
```

```binx-error
// error: `pi` is imported from `math` in this file
import math.{pi}

fn main() {
  let pi = 3
  print(pi)
}
```

### 1.3 Name resolution

Each module has one namespace for its top-level declarations: functions, record types, enum types and enum cases share it. Declaring the same name twice in a module is an error (`function `f` is defined twice`, `type `T` is defined twice`, `` `Circle` is already the name of a type or a case``). There is no overloading.

Inside a function body, a plain name is resolved as follows:

1. A local variable or parameter of an enclosing block, innermost first.
2. A function of the current module (used as a value, 2.12).
3. An enum case of the current module with no fields (`Cash`).
4. Otherwise, the name is an error. If it is the name of a standard module that is not imported, the message is `module `json` is not imported`.

A call `f(args)` is resolved as follows:

1. If `f` is one of the built-in names `error`, `panic`, `print`, `dump`, `dd`, `channel`, `channel_named`, it is that built-in (but see the failure kinds below). `assert` and `assert_eq` are always the built-ins.
2. If a local variable `f` of a function type is in scope, the call goes through that value. A local variable of another type makes the call an error: `` `f` is a value, not a function``.
3. Otherwise a record type, an enum case or a function `f` of the current module.

The failure kinds (`NotFound`, `Invalid`, `Unauthorized`, `Forbidden`, `Conflict`, `Unavailable`, `Failed`, see 2.11) are used as built-ins only when the current module has no local variable, function, type or enum case with that name. A program's own declaration always wins.

Qualified names `m.x` refer to declaration `x` of an imported module `m`: `m.f(args)` calls a function, `m.T(args)` creates a record or an enum case, `m.f` (without a call) is a function value or a field-less enum case, and `m.T` in a type position names a type. A local variable named `m` hides the module: `m.x` then reads a field or calls a method of the variable.

Built-in type names (`Int`, `Float`, `Decimal`, `Bool`, `String`, `Bytes`, `List`, `Error`) cannot be declared again: `` `String` is a built-in type``. The names `print`, `channel`, `channel_named`, `dump`, `dd`, `error`, `panic`, `assert` and `assert_eq` cannot name a function: `` `print` is a built-in function and cannot be redefined``.

```binx-error
// error: `panic` is a built-in function and cannot be redefined
fn panic(m: String) {
  print(m)
}

fn main() {
}
```

**Methods.** A method is a function written inside a `type` or `enum`,
after its fields or cases, taking `self` first. Inside the type `T` declared
in module `m`, method `f` is distinct from every function and from methods of
other types: `T.f` and `U.f` may both exist, and so may a function `f`.

`x.f(a, b)` is a method call. It finds, in this order:

1. a built-in method of `x`'s type (sections 2.3 to 2.9), then
2. a method `f` of `x`'s type, for a record or enum value, then
3. for a `Process` value, the function `f` of the `process` module, when the
   current module is `process` or imports it (`p.wait()`).

Nothing else is searched: a function `f` whose first parameter accepts `x`
is never found by `x.f(...)`, and a method is never found by `f(x, ...)`. Both
are errors that name the other spelling. Adding a function or method anywhere
therefore never changes which one an existing call reaches.

**Functions of a type.** A function written in the same place without `self` belongs to `T` itself. It's called as `T.f(a, b)`, or `m.T.f(a, b)` from another module, with `T` written as a type is there (a listed name included), and `T.f` with no call after it is a function value. Methods and functions of a type share one set of names. Calling one on a value (`x.f()`), a method on the type (`T.g()`), or either by its bare name, is an error that says how to write it. A local variable named `T` hides the type in both forms. A `var fn` always takes `self`. `private` holds such a function to the functions and methods of `T`. In an `extend T { ... }`, `T` must be a type with a name (not `List[Int]`), and the files that can call the function are those that could call a method added there.

- A method can't share its name with a field of its type.
- In a plain method `self` is immutable.
- A `private fn` method may be called only from methods of the same type.
- A `private` field may be read, assigned or given a value only in the module that declares the type, in the methods of a part of the type (see `extend`), in the functions of a mark that the type or its field carries (who wrote the type put it there), and in a test file of the same project. Elsewhere a value of the type may be built only when each private field has a default, which it then takes. Such a type isn't converted to or from JSON, nor filled from a form or a row. Equality, copies and `dump` include private fields.
- A `var fn` method may assign to `self`. It may be called only on a place
  rooted at a `var` local (or `self` in another `var fn`), through fields but
  no index. `x.f(a)` then stores the changed value back: it means
  `x = x.f'(a)`, where `f'` is `f` returning its `self`.
- A `var fn` with a result type gives its answer as well. The call must be what
  its statement evaluates first: the value of a `let`, an assignment, a
  `return` or a statement of its own, what an `if` or a `match` looks at, or a
  `for`'s list, also as the left side of `??` or `catch` there.
  It's evaluated once, then the changed value is stored in `x`, then the rest
  of the statement is evaluated. Elsewhere (an argument, the right side of an
  operator, a `while` condition, `spawn`) it's an error. When the call fails,
  the changes made to `self` before the failure are stored too.

```binx
type City {
  name: String
  people: Int

  fn describe(self, unit: String) -> String {
    "{self.name}: {self.people} {unit}"
  }

  var fn grow(self, n: Int) {
    self.people += n
  }
}

fn main() {
  var c = City("Laval", 438366)
  print(c.describe("people"))
  c.grow(1000)
  print(c.describe("people"))
}

// prints:
// Laval: 438366 people
// Laval: 439366 people
```

**Constants.** `let NAME = value` at the top level declares a constant of
the module, used as `NAME` in it and as `m.NAME` elsewhere. Its value is
restricted to literals, `none`, other constants, enum cases, values of
declared types, lists and maps of them, string interpolation of them, and
unary and binary operators; its type is written, or read from the value (an
empty list or map, `none`, a value of a generic type, and whole numbers too
large for an `Int`, need it written). Constants form no cycle, through the
defaults of fields either. No local, parameter,
loop variable or binding of the module may take a constant's name, and a
constant can't be assigned. Numbers, texts and Bools are folded where they're
used; any other value is made once, at its first use, and shared by every
process.

```binx
let CITY = "Montreal"
let LIMIT = 2 * 50

fn main() {
  print("{CITY}: {LIMIT}")
}

// prints:
// Montreal: 100
```

### 1.4 Visibility

Every top-level declaration of a module is visible to every module that imports it, except a `private fn`, `private type` or `private enum`. There is no `pub`: functions are public unless marked `private`. (The word `pub` is reserved, 1.7.)

A `private fn` may be called, or named as a value, only from its own module and from a test file: a program whose main file's name ends in `_test.bx` may use the private functions of its own project's modules, those in folders included, never those of a package or of the standard library. From anywhere else, the call or value is an error: `` `shop.taxes` is private to the `shop` module ``. The same holds for naming a `private type` or `private enum`, or a case of one; a value of such a type may still pass through code that doesn't name it. Constants have no `private`.

The other exception: an `extern fn` (a function implemented in C) may be called only from its own module: `` `bx_x` is internal to the `json` module``. In a package it needs the `"c"` permission of the project that uses the package. Code without C reaches the operating system only through the standard modules' BinX functions.

### Methods added with `extend`

`extend T { ... }` declares methods of the type `T`, which another module or the language declares. `T` may be a record, an enum, a built-in type, or one instance of a built-in generic type (`List[Int]`).

- The methods are visible in the declaring module and in every module that imports it directly. Elsewhere `x.m()` is an error that names the module to import.
- `m` may not be a method or field `T` already has, nor be added twice by one module. When two imported modules add the same `m` to `T`, `x.m(...)` is an error that names both.
- `M.m(x, ...)`, where `M` is the name the module is imported under, calls the method that this module adds for the type of `x`, whatever other modules add. A function `m` declared by the module comes first. A `var fn` can't be called this way.
- A type declared in the same module can't be extended: its methods go inside it.
- **Parts of a type.** When the module that declares `T` imports the module with the `extend`, the methods are a part of `T`: they are visible wherever `T` is, whatever the module imports, and that import counts as used. The private methods of `T` and of all its parts are callable from the methods of `T` and of all its parts. Two parts that add the same name are an error, at the second one (`` `T` has a method named `f` already ``).
- Otherwise, the methods have no access to `T`'s private methods, and a `private fn` among them is callable only from the methods that the same module adds to `T`.

A program's meaning therefore never depends on the order of imports, and adding a method with `extend` never changes what an existing call reaches.

### Marks

A record declared with `#[Mark]` is a mark. Its fields have the type `String`, `Int`, `Float`, `Decimal`, `Bool` or an enum that has texts (written as the text of a case), a `List` of one, or an optional one, and none is called `type_name`, `plural`, `columns` or `fields`.

- `#[M(...)]` above a record or a field of one, where `M` names a mark as a type is named, gives it that mark once. The arguments are those of a construction of `M`, and each is a literal, a negated number, `none`, or a list of them. A field without an argument takes its default; without either it's an error.
- `extend #[M] { ... }` declares functions for every record `T` with the mark `M`, except those that `T` declares under the same name. In them `Self` is `T`. Names mean what they mean in the module with the `extend`. The functions are visible wherever `T` is. A `private fn` among them is callable only from the functions of the same mark. A field of `T` with the name of one is an error.
- `Self.v` is the value `v` of the mark. `Self.type_name`, `Self.plural` and `Self.columns` are String constants: `T`'s name; that name in snake case with an English plural; and the names of the fields that a database column can hold, separated by `, `.
- `for f in Self.fields { B }` stands for `B` once per field of `T`, in order, each in a scope of its own. `f` can be used only as `f.name`, `f.type`, `f.optional`, `f.column`, `f.value` (`self`'s field), `f.has(M)` and `f.get(M).v`. `break` and `continue` may not leave the loop.
- An `if` whose condition is made of these constants, `==`, `!=`, `and`, `or` and `not` is replaced by the branch taken. The other isn't checked.

Functions for a mark are checked for each type that has it. No code runs during compilation.

### 1.5 Standard modules

The standard modules are `base64`, `crypto`, `env`, `fs`, `gzip`, `http`, `io`, `json`, `math`, `net`, `os`, `process`, `testing`, `time` and `tls`. They are written in BinX (`std/*.bx`), built into the compiler, and always read in the newest edition. Their contents are specified in the standard-library part. Some functions there are used by the language itself:

- `json.decode(text)` takes the type it reads from the place its value goes (2.13).
- The `process` module supplies the methods of `Process` values (`wait`, `stop`, ...) and the `Exit` enum (`Finished`, `Crashed(message)`, `Stopped(reason)`).

### 1.6 Packages

A **project** is a folder with a `binx.json` file. A source file belongs to the project of the nearest folder above it that has one. `binx.json` lists dependencies (packages), each with its own `binx.json`, resolved and pinned in `binx.lock`. A package's main file is `<name>.bx` in its folder, and it is imported as `import <name>` (or under the alias the dependency list gives it). Inside a package, `import x` looks first at that package's own dependencies, then at `x.bx` in the package's folder; such modules belong to the package.

Differences between your own modules and package modules:

- Unused variables, unused imports and unreachable code are errors only in your own modules.
- An `@unchecked` setting in a package is ignored (and the build says so) unless the project's `binx.json` lists that package in `"build": {"allow_unchecked": [...]}`.
- A package may import the standard modules that reach outside the program (`net`, `tls`, `http`, `websocket`, `fs`, `sqlite`, `env`, `command`) only if the project's `"permissions"` allows it; a forbidden import is a build error.

The package format, resolution and signing are specified in the packages part.

### 1.7 Editions

An **edition** is a named set of language rules. The compiler knows a list of editions (today only `2027`) and reads each module in the rules of its own edition. Modules of different editions can be part of one program.

A module's edition is decided as follows:

| Module | Edition |
|---|---|
| A standard module | the newest the compiler knows |
| A file of a project | the `"edition"` of the project's `binx.json`; `2027` (the first) when the key is absent |
| A file of a package | the `"edition"` of the package's own `binx.json` |
| A file outside any project | the newest |
| A playground program | the newest |

An `"edition"` the compiler does not know is an error.

What an edition may change: only rules that would break existing code (a word becoming a keyword, an operator changing meaning). Everything else (new functions, new syntax that was an error before) is added to every edition. A module in an older edition is translated to the newest form as it is read, so the rest of the compiler sees one language.

Edition 2027 reserves these words: `as`, `const`, `defer`, `impl`, `interface`, `is`, `macro`, `pub`, `select`, `trait`, `unsafe`, `where`, `yield`. (`interface` starts a declaration; the others have no meaning yet.) A reserved word cannot name a variable, parameter, function, type, enum case or module. It may still be a field name (in a type declaration and in a named argument) and may follow a dot.

```binx-error
// error: `select` is a reserved word in edition 2027
fn main() {
  let select = 3
  print(select)
}
```

```binx
type Job {
  select: Int
}

fn main() {
  let j = Job(select: 2)
  print(j.select)
}

// prints:
// 2
```

---

## 2. Types and values

### 2.1 Overview

| Type | Values | `==` | Ordering `<` | In `"{...}"` and `print` | Map key | JSON |
|---|---|---|---|---|---|---|
| `Int` | 64-bit two's complement integers | yes | yes | yes | yes | yes |
| `Float` | IEEE 754 binary64 | yes | yes | yes | no | yes |
| `Decimal` | exact decimals, at most 38 digits | yes | yes | yes | no | yes |
| `Bool` | `true`, `false` | yes | no | yes | no | yes |
| `String` | immutable valid UTF-8 text | yes | yes | yes | yes | yes |
| `Bytes` | immutable byte sequences | yes | yes | no | no | no |
| `List[T]` | ordered sequences | if `T` is | no | no | no | if `T` is |
| `Map[K, V]` | insertion-ordered maps | if `V` is | no | no | no | if `V` is |
| `T?` | a `T`, or `none` | no | no | no | no | if `T` is |
| `T!`, `!` | a `T` (nothing for `!`), or an `Error` | no | no | no | no | no |
| `Channel[T]` | a shared channel | no | no | no | no | no |
| `Process` | a shared process handle | no | no | no | no | no |
| `fn(A, B) -> R` | functions and closures | no | no | no | no | no |
| record `type` | records with named fields | if every field is | no | no | no | if every field is |
| `enum` | one of several cases | if every field is | no | no | no | if it has texts (2.13) |
| `Error`, `Failure` | built-in record and enum (2.11) | no | no | no | no | no |
| `Json` | only as a parameter type (2.13) | | | | | |

The built-in generic forms are `List[T]`, `Map[K, V]`, `Channel[T]`, `Received[T]`, `T?`, `T!` and function types. A program declares others: 2.15. An `interface` is a type too: 2.16.

**No implicit conversions.** A value of one type is never used as another type, with these exceptions only:

1. A value of type `T` is accepted where `T?` is expected (it becomes "some").
2. A value of type `T` is accepted where `T!` is expected (it becomes the success case), and an `Error` value is accepted where a result is returned (2.11).
3. An integer literal is accepted where a `Float` is expected, if its magnitude is at most 2^53 (so the conversion is exact). This covers a typed `let`, an argument, the other operand of an arithmetic or comparison operator whose one operand is a `Float`, and an item of a list or map literal whose other items are `Float`, and the items of a list literal compared with a `List[Float]`.
4. A number literal (integer or decimal, of any size up to 38 digits) is accepted where a `Decimal` is expected, in the same positions, and is read exactly from its digits.

5. A text literal without interpolation is accepted where an enum that has texts (2.9) is expected, in the same positions and as a pattern of a `match` on it, if it is exactly the text of one of its cases: it is that case. Any other text literal there is an error.

Rules 3 to 5 cover every place that has a type, a function's or a closure's result included. An optional or a result of the type counts (`Float?`, `Decimal!`), and so do the values that an `if`, a `match` or a `catch` gives there: in a function returning `Decimal!`, `if member { 0.10 } else { 0 }` gives two Decimals.

Only literals convert. A variable always needs an explicit conversion method:

```binx-error
// error: the value of `y` must be Float, but this is Int
fn main() {
  let x: Int = 3
  let y: Float = x
  print(y)
}
```

```binx
fn half(x: Float) -> Float {
  x / 2
}

fn main() {
  print(half(3))
  let price: Decimal = 19.90
  print(price * 3)
}

// prints:
// 1.5
// 59.70
```

### 2.2 Value semantics

Every BinX value behaves as a value, never as a reference to a shared, changeable object. Assigning a value to a variable, passing it as an argument, storing it in a list, map or record, capturing it in a closure, returning it, sending it on a channel and passing it to `spawn` all give the receiver a value that is logically a separate copy: a later change through one name is never seen through another.

Implementations are expected to share memory and copy on the first change (copy-on-write, section 6), but that is not observable.

The only exceptions are `Channel[T]` and `Process`: copies of these refer to the same channel or process. They are the only way two processes can affect each other.

```binx
type City {
  name: String
  people: Int
}

fn main() {
  var a = City("Montreal", 1762949)
  var b = a
  b.people = 0
  var xs = ["Quebec"]
  var ys = xs
  ys.push("Gatineau")
  print(a.people)
  print(xs.len(), " ", ys.len())
}

// prints:
// 1762949
// 1 2
```

### 2.3 `Int`

`Int` is a 64-bit signed integer in two's complement: from -9223372036854775808 to 9223372036854775807.

- `+`, `-`, `*`, unary `-` and `/` **panic** with `integer overflow` when the exact result is outside that range (including `-9223372036854775808 / -1` and `-(-9223372036854775808)`). This holds in every build mode except where overflow checks are turned off (below).
- `+%`, `-%`, `*%` compute the result modulo 2^64 (wrap around). They never panic.
- `/` truncates toward zero. `%` gives the remainder with the sign of the left operand: `a == (a / b) * b + a % b` always. `x % -1` is 0 for every `x`, including the smallest `Int`.
- `/` and `%` by zero **panic** with `division by zero`, in every build mode, checks on or off.
- `&`, `|`, `^`, `~` act on the 64 bits. `~x` is `-x - 1`.
- `a << n` and `a >> n` need `0 <= n <= 63`. A literal count outside that range is a compile error (`shifting by 64 is out of range`). A computed count outside it panics with `shift out of range`. `<<` does not check bits shifted out at the top (`1 << 63` is the smallest `Int`). `>>` is arithmetic: it copies the sign bit (`-16 >> 2` is `-4`).
- An integer literal larger than the largest `Int` is a compile error (`number is too large for Int`), unless it is used as a `Decimal` (2.5).

**Overflow checks turned off.** `@unchecked(overflow)` on a function, `@unchecked` (both), the `go`, `rust` and `c` build profiles, and the `--unchecked` command-line flag turn off the overflow check in the code they cover. There, `+`, `-` and `*` wrap around modulo 2^64. Unary `-` and `/` of the smallest `Int` by -1 wrap too (both give the smallest `Int`), and a shift count is taken modulo 64 (`1 << 65` is 2). Division by zero always panics.

```binx
@unchecked(overflow)
fn edges(min: Int, k: Int) {
  print(-min)
  print(min / -1)
  print(1 << (64 + k))
}

fn main() {
  edges(-9223372036854775807 - 1, 1)
}

// prints:
// -9223372036854775808
// -9223372036854775808
// 2
```

```binx
fn main() {
  let big = 9223372036854775807
  print(big +% 1)
  print(-7 / 2, " ", -7 % 2, " ", 7 % -2)
  print(-16 >> 2, " ", 1 << 63, " ", ~5)
  print(0xFF & 0b1010, " ", 6 | 1, " ", 6 ^ 3)
}

// prints:
// -9223372036854775808
// -3 -1 1
// -4 -9223372036854775808 -6
// 10 7 5
```

```binx
fn main() {
  let big = 9223372036854775807
  print(big + 1)
}

// panics:
// integer overflow
```

```binx
fn main() {
  var zero = 0
  zero += 0
  print(10 / zero)
}

// panics:
// division by zero
```

Methods: `n.to_float()` (exact up to 2^53, otherwise the nearest `Float`) and `n.to_decimal()` (exact).

### 2.4 `Float`

`Float` is an IEEE 754 binary64 number. `+`, `-`, `*`, `/` follow IEEE 754 with round-to-nearest-even, and never panic: `1.0 / 0.0` is `inf`, `0.0 / 0.0` is `NaN`. `%` is not defined on `Float` (compile error). `==` is IEEE equality: `NaN == NaN` is `false`, `-0.0 == 0.0` is `true`. The ordering operators are IEEE comparisons (`false` when either side is `NaN`).

A `Float` is written as text (by `print`, in `"{x}"`, by `dump`) as the shortest decimal that reads back as the same number. It is positional when 1e-4 <= |x| < 1e16 (and for zero), always with at least one digit after the point (`2.0`, `1000000000000000.0`), and scientific otherwise (`1e16`, `1e-5`, `1.5e-7`). The special values are written `NaN`, `inf` and `-inf`; negative zero is `-0.0`.

Conversions: `x.to_int()` is `Int?`, truncating toward zero, `none` for `NaN`, infinities and values outside the `Int` range. `x.to_decimal()` is `Decimal?`, from the shortest text of `x`, `none` for `NaN`, infinities and values that a `Decimal` can't hold. Other methods (`round`, `floor`, `ceil`, `trunc`, `abs`, `sqrt`, `min`, `max`, `is_nan`, `fixed`) are listed in the standard-library part. `round` rounds halves away from zero; `fixed(n)` rounds half to even.

```binx
fn main() {
  let nan = 0.0 / 0.0
  print(nan == nan, " ", nan.is_nan())
  print(1e15, " ", 1e16, " ", 0.0001, " ", 0.00001)
  print(0.1 + 0.2)
  print((-7.9).to_int() ?? 0, " ", 2.5.round(), " ", 0.125.fixed(2))
  print(1.0 / 0.0, " ", -1.0 / 0.0, " ", nan)
}

// prints:
// false true
// 1000000000000000.0 1e16 0.0001 1e-5
// 0.30000000000000004
// -7 3.0 0.12
// inf -inf NaN
```

### 2.5 `Decimal`

A `Decimal` is an exact decimal number: a coefficient `c` with |c| < 10^38 (at most 38 digits) and a scale `s` from 0 to 38 (digits after the point). Its value is c × 10^-s. Values are immutable.

- **Literals.** A number literal becomes a `Decimal` only where a `Decimal` is expected (2.1). `let x = 19.99` alone is a `Float`. The literal's scale is the number of digits written after the point: `19.90` has scale 2.
- `+` and `-` are exact; the result's scale is the larger of the two scales. `*` is exact; the result's scale is the sum of the scales, less the zeros at its end that must go for the result to fit.
- `/` gives the exact quotient when it has at most 38 significant digits, with the scale of the left side less the right side's (0 when that is negative), or the next larger one that represents it exactly: `10 / 4` is `2.5`, and `20.00 / 2` is `10.00`, so an amount of money keeps its cents. Otherwise it keeps as many digits as fit, at most 38 in total and at most 38 after the point, rounded half to even (`2 / 3` is `0.66666666666666666666666666666666666667`).
- A result whose coefficient would need more than 38 digits, or whose scale would exceed 38, **panics** with `Decimal overflow`. This is never turned off by any setting.
- Division by zero panics with `division by zero`.
- `%` is not defined on `Decimal` (compile error).
- Comparison (`==`, `<`, ...) compares numeric values, ignoring the scale: `1.50 == 1.5`. Printing keeps the scale: `1.50` prints as `1.50`.
- Methods: `round(n)` (half away from zero), `round_even(n)`, `trunc(n)`, `floor(n)`, `ceil(n)` (each to `n` places, padding with zeros), `abs()`, `places()` (the scale), `to_float()` (nearest), `to_int()` (`Int?`, toward zero).
- `Decimal` never mixes with `Int` or `Float` variables: `price * qty` with `qty: Int` is an error; write `qty.to_decimal()`.

```binx
fn main() {
  let a: Decimal = 1.10
  let ten: Decimal = 10
  let two: Decimal = 2
  print(a * a, " ", ten / 4, " ", ten - 10.00)
  print(two / 3)
  let x: Decimal = 2.345
  print(x.round(2), " ", x.round_even(2), " ", (-x).round(2))
  let y: Decimal = 1.50
  print(y == 1.5, " ", y, " ", y.places())
}

// prints:
// 1.2100 2.5 0.00
// 0.66666666666666666666666666666666666667
// 2.35 2.34 -2.35
// true 1.50 2
```

```binx
fn main() {
  let a: Decimal = 99999999999999999999999999999999999999
  print(a + 1)
}

// panics:
// Decimal overflow
```

### 2.6 `Bool`

`true` and `false`. `and`, `or` and `not` take only `Bool` operands. Conditions of `if`, `while` and the short `if` (`c ? a : b`) must be `Bool`: there is no "truthy" value.

```binx-error
// error: an `if` condition must be Bool, but this is Int
fn main() {
  let n = 3
  if n {
    print(n)
  }
}
```

### 2.7 `String` and `Bytes`

A `String` is an immutable sequence of bytes that is always valid UTF-8. Every operation that could produce invalid UTF-8 either returns an optional (`String.from_bytes(list)`, `b.to_string()`) or panics (`slice`).

Bytes from outside follow the same rule. Reading a file, a line or a piece of one as text fails when it isn't UTF-8 (`fs`, `io`). In the program's arguments, environment variables, names in a folder, what a command wrote, and the address, headers and cookies of a web request, each byte that isn't UTF-8 becomes U+FFFD. Two places hand over the bytes exactly as they came, in a `String` that may not be UTF-8: the `body` of an `http.Request` or `http.Response` (an upload travels in it), and `read` of a `net.Conn` or `tls.Conn`. For data that may not be text, use `req.body_bytes()` and `conn.read_bytes()`.

- `s.len()` is the length in **bytes**. `s.byte(i)` is the byte at byte index `i` (0 to 255); an index outside `0 .. len()-1` panics.
- `s.slice(a, b)` is bytes `a` up to (not including) `b`. It panics with `string slice out of range` when not `0 <= a <= b <= len()`, and with `string slice would cut a character in half` when `a` or `b` is not at a character boundary. These checks are never turned off.
- `s.find(t)` gives `Int?`, a byte position.
- Strings cannot be indexed with `[]`.
- `==` and `!=` compare bytes. `<`, `>`, `<=`, `>=` compare byte by byte, as unsigned numbers; a string that begins another comes before it.
- `+` joins two strings. A string never joins with a non-string: `"total: " + 5` is an error; use interpolation.
- `"...{e}..."` (interpolation) puts the text of `e` into the string. `e` must be `Int`, `Float`, `Decimal`, `Bool` or `String`. Numbers are written as `print` writes them. Other types are an error (`cannot put List[Int] into a string`).
- `lower()` and `upper()` change ASCII letters only.

`Bytes` is an immutable sequence of bytes, not necessarily text. It has `len()`, `byte(i)`, `slice(a, b)` (any positions), fixed-width integer reads (`int32_be(at)`, ...), `records(size)`, `find`, `to_string()` (`String?`), `hex()`. `+` joins two `Bytes`, `==` compares them. `Bytes` cannot be interpolated or printed. `"text".to_bytes()` and `Bytes.from_list(list)` (`Bytes?`, `none` if an item is outside 0 to 255) make them.

```binx
fn main() {
  let s = "Québec"
  print(s.len(), " ", s.byte(0), " ", s.slice(0, 1))
  print(s.find("bec") ?? -1)
  let b = "Hi".to_bytes()
  print(b.hex(), " ", b == "Hi".to_bytes())
  print(String.from_bytes([81, 67]) ?? "?")
}

// prints:
// 7 81 Q
// 4
// 4869 true
// QC
```

```binx
fn main() {
  let s = "Québec"
  print(s.slice(0, 3))
}

// panics:
// string slice would cut a character in half
```

### 2.8 `List[T]`

A list is an ordered sequence of values of one type `T`. Indexes start at 0.

- `xs[i]` with `i` outside `0 .. len()-1` **panics** with `list index out of bounds: the index is I, but the list has N items ...`. Under `@unchecked(bounds)`, `@unchecked`, the `c` profile or `--unchecked`, the check is removed and an out-of-range index has undefined behaviour (it may read or write unrelated memory).
- `xs.len()`, `xs.push(x)` (appends; needs a `var`, 3.3), `xs.join(sep)` (only for `List[String]`), and `List.filled(n, v)` (a new list of `n` copies of `v`; panics if `n < 0`).
- `xs[i] = v` and compound assignments on items need the list's root variable to be a `var`.
- `[]` alone has no item type: it needs a type from context (`var xs: List[Int] = []`).
- `xs == ys` is true if they have the same length and `xs[i] == ys[i]` for every `i`. It needs a `T` that can be compared (4.4), or an optional of one.
- **Reading**: `contains(v)` gives `Bool`, `find(v)` the first index of an item equal to `v` (`Int?`); both need a `T` that can be compared. `first()` and `last()` give `T?`, `none` for an empty list. `slice(a, b)` gives a new list of the items `a .. b-1`; it panics unless `0 <= a <= b <= len()`.
- **Made from another**: `map(change)` takes a function from `T` to a `U` and gives a `List[U]` of what it gives for each item, in order. `filter(keep)` takes a `fn(T) -> Bool` and gives a `List[T]` of the items for which it gives `true`, in order. The function is called once per item, from the first to the last. If it gives a `U!` (or a `Bool!`), the call gives a `List[U]!` (or a `List[T]!`): the first failure ends it, and the items after that one aren't looked at. A function that gives nothing is an error for `map`. For a `List[Byte]`, the function takes an `Int`, and `filter` gives a `List[Byte]`.
- **Changing** (each needs a `var`, 3.3): `pop()` removes the last item and gives it (`T?`); `insert(i, v)` panics unless `0 <= i <= len()`; `remove_at(i)` removes and gives an item, and panics unless `0 <= i < len()`; `truncate(n)` keeps the first `n` items and panics if `n < 0`; `reverse()`.
- `first`, `last` and `pop` are errors when `T` is an optional.
- **`List[Byte]`** keeps each item in one byte. `Byte` is only an item type, never the type of a value. Reading an item (`xs[i]`, `for`, `first`, `pop`, the functions given to `sort_by` and `sort_with`) gives an `Int` from 0 to 255. Storing one (`xs[i] = v`, `push`, `insert`, a literal, `List.filled`) takes an `Int`; outside 0 to 255 it's an error when compiling if `v` is a number written there, and otherwise panics with `N doesn't fit in a byte (0 to 255)`, in every build mode. `contains` and `find` take any `Int`. `xs.append(b)` adds the bytes of `b: Bytes` at the end, `xs.to_bytes()` gives `Bytes`, and `b.to_list()` on `Bytes` gives a `List[Byte]`. It's a type of its own: a `List[Int]` isn't one.
- **Sorting** is stable. `sort()` orders `Int`, `Float`, `Decimal`, `String` and `Bytes`, smallest first; for `Float`, `-0.0` comes before `0.0` and every `NaN` last. `sort_by(key)` takes a function from `T` to one of those types and orders by what it gives (`-0.0` and `0.0` are then equal). `sort_with(before)` takes a `fn(T, T) -> Bool` that says if its first argument goes before its second. How many times these functions are called, and on which items, is not defined. If `before` contradicts itself, the result is the same items in an undefined order.

```binx
fn main() {
  var xs = [3, 1, 2]
  xs.push(4)
  xs[1] = 10
  xs[0] *= 2
  print(xs.len(), " ", xs[0], " ", xs[1])
  let cities = ["Montreal", "Quebec", "Laval"]
  print(cities.join(", "))
  let marks = List.filled(3, true)
  print(marks.len())
}

// prints:
// 4 6 10
// Montreal, Quebec, Laval
// 3
```

```binx
fn main() {
  let xs = [1, 2, 3]
  var i = 2
  i += 3
  print(xs[i])
}

// panics:
// list index out of bounds: the index is 5, but the list has 3 items
```

### 2.9 `Map[K, V]`

A map associates keys with values.

- The key type `K` must be `Int` or `String` (`a Map key can't be Float`).
- The value type `V` must not be an optional (`a Map can't hold optional values`): a missing key already reads as `none`.
- `m[k]` (reading) has type `V?`: `none` when the key is absent. It never panics.
- `m[k] = v` adds or replaces (needs a `var`). `m.remove(k)` removes and gives `Bool` (whether it was present; needs a `var`). `m.has(k)`, `m.len()`, `m.keys()` (`List[K]`), `m.values()` (`List[V]`).
- **Iteration order is guaranteed**: `keys()` and `values()` list entries in the order their keys were first added. Replacing a value keeps its position. Removing a key and adding it again moves it to the end. A map literal with a repeated key keeps the first position and the last value.
- Keys are hashed with a seed chosen at random when the program starts. The seed never affects the iteration order or any other observable result, only speed.
- `for k, v in m` takes each key with its value. With one name a `for` loop cannot iterate over a map: iterate `m.keys()` or `m.values()`.
- `m["a"]["b"] = 1` is an error: `m["a"]` is an optional. Read the inner map, change it, store it back.
- `{}` alone needs a type from context. Two maps are equal if they have the same keys, each with an equal value; the order of the keys doesn't count.

```binx
fn main() {
  var population = {"Montreal": 1762949, "Laval": 438366}
  population["Gatineau"] = 291041
  population["Montreal"] = 1800000
  let removed = population.remove("Laval")
  population["Laval"] = 440000
  for city, people in population {
    print(city, " ", people)
  }
  print(removed, " ", population["Toronto"] ?? -1)
}

// prints:
// Montreal 1800000
// Gatineau 291041
// Laval 440000
// true -1
```

### 2.10 Optionals: `T?` and `none`

`T?` holds a `T` or the value `none`. `T` can be any type except an optional (`Int??` is an error: `a type can only be optional once`), a result, or "nothing".

- A `T` is accepted where `T?` is expected.
- The value inside can be used only after it is checked: with `match` (`some(v)` / `none`), with `??` (a default), or by passing the optional on. Fields, methods, arithmetic and comparison on a `T?` are errors (`this value might be none (Int?)`, `` `+` cannot be used with Int? and Int``).
- `none` alone has no type: `let x = none` is an error; write `let x: Int? = none`.
- Optionals have no `==`: `x == none` is an error. Use `match`.

```binx
fn find(cities: List[String], wanted: String) -> Int? {
  var i = 0
  for c in cities {
    if c == wanted {
      return i
    }
    i += 1
  }
  none
}

fn main() {
  let cities = ["Montreal", "Quebec"]
  match find(cities, "Quebec") {
    some(i) -> print("found at {i}")
    none -> print("missing")
  }
  print(find(cities, "Laval") ?? -1)
}

// prints:
// found at 1
// -1
```

### 2.11 Results: `T!`, `!`, `Error` and failure kinds

`T!` (a **result**) holds either a `T` (success) or an `Error` (failure). `!` alone is the unit result: success with no value, or an `Error`. `T?!` (an optional inside a result) is allowed. `T!?` and `T!!` are not types (`` `!` must come last in a type``).

A result is an enum with two cases, `ok` (field `value: T`; no field for `!`) and `err` (field `error: Error`). All result types share the same `err` case.

`Error` is a built-in record with fields `message: String`, `kind: Failure` and `fields: Map[String, String]`. `Failure` is a built-in enum with cases, in this order: `NotFound`, `Invalid`, `Unauthorized`, `Forbidden`, `Conflict`, `Unavailable`, `Failed`.

Making a failure:

| Expression | `kind` | `fields` |
|---|---|---|
| `error(message)` | `Failed` | empty |
| `NotFound(message)` (and every other kind) | that kind | empty |
| `Invalid(message, fields)` (any kind, two arguments) | that kind | `fields` (`Map[String, String]`) |

These expressions have a special type ("an error") that fits any result type. They are allowed only where their value becomes a result: in `return`, as the value a function returns (its last expression, or the last expression of an `if` or `match` arm that is), or where a result is expected. Where an `Error` or `Error?` is expected, and where nothing says what is (`let why = NotFound("...")`, an item of a list, an argument for a `T`), they give an `Error` value, which is kept like any other and fails nothing by itself. As a statement on a line of its own it is a compile error, because it would be dropped (`this makes an error and drops it: ...`).

**Handling a result.** An expression of type `T!` is handled when it is:

1. followed by `?` (passes the failure to the caller; the value is the `T`),
2. the left side of `??` (the default replaces any failure; not allowed for `!`). A `T?!` isn't handled by it: the failure passes to the caller as in rule 1, the default replaces only a missing value, and the result is a `T`. Where the function has no result type, that is an error; so is the default `none`,
3. the left side of `catch` (below),
4. the scrutinee of a `match` with `ok(v)` / `err(e)` arms,
5. stored where a result type is expected (`let r: Int! = f()`, an argument of type `Int!`, a list of results), or
6. returned as the function's result.

**Automatic propagation.** In a function whose return type is a result (`-> T!` or `-> !`), every expression of a result type that is not handled as above passes its failure up by itself, exactly as if `?` were written after it. Its value is then the `T`.

In a function whose return type is not a result (including `fn main()`), an unhandled result is a compile error:

- as a statement: `` `half(4)` gives a value or a failure, and both are thrown away`` (or `` `save(u)` can fail, and nothing here handles that`` for `!`);
- where a plain value is wanted: `the value of `h` must be Int, but this is Int!, which can be an error`;
- `?` there: `` `?` passes the error on to the caller, but `main` doesn't return a result``.

**`catch`.** `e catch x`, `e catch name { block }`, `e catch Kind { block }` and `e catch Kind(name) { block }`:

- `e` must be a result. `catch` on anything else is an error.
- When `e` succeeds, the value is its `T`, and the block is not run.
- When `e` fails, `catch x` gives `x`; a block runs with the `Error` bound to `name` (if given), and the block's value is used instead. The block may leave with `return`.
- `catch Kind` handles only failures of that kind; other failures pass up, so it is allowed only in a function that returns a result. `Kind` must be one of the seven kinds.
- For a `!` result the block gives nothing.
- Inside a function that returns a result, `return e` (or any `Error` value returned) passes that error up unchanged: same kind, message and fields.

**`fn main() -> !`.** A failure that reaches the end of `main` prints `error: <message>` on standard error, flushes open files and exits with a status chosen by its kind:

| Kind | Exit status |
|---|---|
| `NotFound` | 66 |
| `Invalid` | 65 |
| `Unauthorized`, `Forbidden` | 77 |
| `Conflict` | 75 |
| `Unavailable` | 69 |
| `Failed` (and `error(...)`) | 1 |

A `-> !` function may end with any call or method call whose value is discarded; its failure still passes up.

**A spawned function's failure.** When a process runs a function that returns a result (`spawn f(x)` with `f` returning `T!`), a success is discarded and the process ends as `Finished`. A failure has nobody left to handle it, so the process crashes with `a failure nothing handled: ` and the failure's message (5.1, 5.4).

```binx
import process

fn save(id: Int) -> Int! {
  if id < 0 {
    return Invalid("bad id")
  }
  id
}

fn main() {
  let good = spawn save(1)
  let bad = spawn save(-1)
  for p in [good, bad] {
    match p.wait() {
      Finished -> print("finished")
      Crashed(why) -> print("crashed: {why}")
      Stopped(why) -> print("stopped: {why}")
    }
  }
}
// prints:
// finished
// crashed: a failure nothing handled: bad id
```

```binx
fn find(id: Int) -> String! {
  if id <= 0 {
    return Invalid("ids are positive", {"id": "must be positive"})
  }
  if id > 100 {
    return NotFound("no city {id}")
  }
  "Quebec"
}

fn twice(id: Int) -> String! {
  let a = find(id)
  "{a} {a}"
}

fn main() {
  print(find(5) ?? "none")
  let c = find(-1) catch e {
    print(e.message, ": ", e.fields["id"] ?? "")
    "fallback"
  }
  print(c)
  match twice(200) {
    ok(v) -> print(v)
    err(e) -> match e.kind {
      NotFound -> print("not found: {e.message}")
      _ -> print("other")
    }
  }
  print(twice(3) catch "x")
}

// prints:
// Quebec
// ids are positive: must be positive
// fallback
// not found: no city 200
// Quebec Quebec
```

```binx
fn half(n: Int) -> Int! {
  if n % 2 != 0 {
    return Invalid("{n} is odd")
  }
  n / 2
}

fn keep(n: Int) -> Int! {
  let r = half(n) catch e {
    print("cleaning up after: {e.message}")
    return e
  }
  r
}

fn main() {
  match keep(5) {
    ok(v) -> print(v)
    err(e) -> match e.kind {
      Invalid -> print("still Invalid")
      _ -> print("changed")
    }
  }
}

// prints:
// cleaning up after: 5 is odd
// still Invalid
```

```binx-error
// error: gives a value or a failure, and both are thrown away
fn half(n: Int) -> Int! {
  n / 2
}

fn main() {
  half(4)
}
```

### 2.12 Function types and closures

`fn(A, B) -> R` is the type of a function value taking `A` and `B` and giving `R`. `fn(A)` (no arrow) gives nothing. Function values are made by naming a function (`inc`, `module.inc`), by naming a method of a value (`shop.price`, below) or by a closure expression:

- `fn(x: Int) => expr` (one expression), or `fn(x: Int) -> R { block }`.
- Parameter types may be left out when the closure is written where a function type is expected: an argument, a typed `let`, an item of a typed list, the returned value of a function whose result is a function type. Elsewhere they are required (`parameter `x` needs a type`).
- The result type is inferred from the body when not written. A closure whose result type is inferred may not use `return` (`a `return` in a closure needs the closure's result type written`).

**Methods as values.** `x.m`, where `m` is a method of `x`'s type and no call follows, is a function value taking `m`'s parameters without `self`. `x` is evaluated once, when the value is made, and copied into it: `x.m` means `fn(a, ...) => x'.m(a, ...)` with `x'` that copy. A `var fn` can't be named this way.

**A function that can't fail where one that may is wanted.** Where a value of type `fn(A) -> R!` is expected, a value of type `fn(A) -> R` is accepted, and its results are `ok`. Where `fn(A) -> !` is expected, `fn(A)` is. The other way round is a type error. It holds for a function value itself, not for lists or records of them.

**Capture.** A closure captures every outer variable it reads, by copying its value **when the closure is created**. Later changes to the outer variable are not seen by the closure. A closure must not assign to, `push` to or `remove` from a captured variable (`a closure can't change `total`: ...`). A closure cannot refer to itself, so it cannot be recursive; named functions can.

Calling: a variable or parameter of function type is called like a function, `f(x)`. A function stored in a record field or a list item is called where it is: `rule.test(5)`, `checks[0](5)`. A method of the type wins over a field with its name. Named functions implemented in C (`extern`) and functions with a `Json` parameter cannot be used as values. Named arguments are not allowed in calls through a function value.

Function values cannot be compared, printed or encoded. They can be stored, passed, returned, sent on channels and passed to `spawn`; sending a closure copies what it captured.

```binx
fn discount(percent: Int) -> fn(Int) -> Int {
  fn(price) => price - price * percent / 100
}

fn twice(f: fn(Int) -> Int, x: Int) -> Int {
  f(f(x))
}

fn main() {
  var rate = 10
  let times_rate = fn(x: Int) => x * rate
  rate = 20
  print(times_rate(2), " ", rate)
  let summer = discount(15)
  print(summer(400))
  print(twice(fn(n) => n + 1, 5))
}

// prints:
// 20 20
// 340
// 7
```

```binx-error
// error: a closure can't change `total`
fn main() {
  var total = 0
  let add = fn(x: Int) -> Int {
    total = total + x
    total
  }
  print(add(1))
}
```

### 2.13 Records (`type`), enums and `Json`

**Records.** `type Name { field: Type ... }` declares a record with named fields, any number of them. A value is made with its fields given, positionally, in declaration order (`City("Laval", 438366)`), by name in any order (`City(people: 438366, name: "Laval")`), or the first ones positionally and the rest by name (`City("Laval", people: 438366)`). A value without a name after a named one is an error (`the values with a name come last`), and so is a field given twice. A field may have a default (`city: String = "Montreal"`), a fixed value: by name, any field with a default may be left out; positionally, the last fields may be, when every field left out has a default. Leaving a field out is the same as giving its default. `r.field` reads a field. `r.field = v` and compound assignments need the root variable to be a `var`. A record type must not contain itself through non-optional record fields (`type `Node` contains itself, so it could never be created`); `next: Node?` and `children: List[Node]` are allowed.

**Enums.** `enum Name { Case ... Case(field: Type, ...) }` declares a type whose values are one of its cases. A case with fields is made like a record (`Card("4242", 1250)`, or with names). A case without fields is written as a bare name (`Cash`, or `module.Cash`). Case names share the module's namespace with types and functions. An enum may refer to itself in a case's fields, as long as at least one of its cases can be made without a value of the enum (directly or through records): otherwise no value could ever be created, and it is an error (`` every case of `Chain` needs a `Chain` value, so none could ever be created``).

```binx-error
// error: every case of `Chain` needs a `Chain` value
enum Chain {
  Link(next: Chain)
}

fn main() {
}
```

Two values of an enum are equal if they are the same case with equal fields. 
**The text of a case.** An enum has texts when none of its cases has fields, it has no type parameters and it is not an interface. The text of a case is the one written after its `=`, or else its name; two cases of one enum with the same text are an error. In such an enum `E`:

- in an interpolated string, and as an argument of `print`, a value is its text;
- `e.text()` is that text, a `String`; `E.from(text)` is an `E!`, the case whose text is exactly `text`, or an error of the kind `Invalid`; `E.all()` is a `List[E]` of its cases in the order they are written. A function `text`, `from` or `all` that the enum declares, or that an `extend` adds where it is seen, is used in place of these;
- `text` is there for an interface that needs `fn text(self) -> String`;
- it is encodable: in JSON a value is its text, and any other JSON value is refused.

Any other enum cannot be interpolated, printed or encoded to JSON; use `match`.

```binx
enum Status {
  Paid = "paid"
  Lost
}

fn main() -> ! {
  print("{Paid} {Lost}")             // paid Lost
  print("{Status.from("paid")}")     // paid
}
```

```binx-error
// error: `Paid` and `Done` have the same text
enum Status {
  Paid = "paid"
  Done = "paid"
}

fn main() {
}
```

**`Json`.** `Json` may only be the type of a function parameter. Such a parameter accepts any value of an encodable type (`Int`, `Float`, `Decimal`, `Bool`, `String`, lists, maps and optionals of those, and records made only of those); the caller converts the argument to JSON text, and inside the function the parameter is a `String`. `json.decode(text)` reads the type expected where its value goes, which must be an optional (`let u: User? = json.decode(text)`); it gives `none` for text that does not fit.

```binx
enum Payment {
  Cash
  Card(last4: String, cents: Int)
  Transfer(bank: String, cents: Int)

  fn describe(self) -> String {
    match self {
      Cash -> "cash"
      Card(last4, _) -> "card ending {last4}"
      Transfer(bank, cents) -> "{cents} cents from {bank}"
    }
  }
}

fn main() {
  print(Cash.describe())
  print(Card("4242", 1250).describe())
  print(Transfer(cents: 9900, bank: "Desjardins").describe())
}

// prints:
// cash
// card ending 4242
// 9900 cents from Desjardins
```

### 2.14 `Channel[T]` and `Process`

`Channel[T]` carries values of type `T` between processes (section 5). `channel()` and `channel(n)` take their item type from where the value goes (`let ch: Channel[Int] = channel()`). `channel_named(name)` does the same and must have its type written where it is kept. A `Process` is the handle `spawn` gives when used as a value. Both are shared handles: copies refer to the same channel or process.

---

### 2.15 Generic declarations

A `type`, an `enum`, an `interface` or a function may declare **type parameters** after its name: `type Page[T]`, `fn first_or[T](...)`. A parameter's name starts with a capital letter and is a type inside the declaration.

- **Each different use is a type, or a function, of its own.** `Page[Int]` and `Page[String]` are two types, and neither fits where the other is expected. Running a program with a generic declaration gives the same result as writing one declaration per use.
- **In a type**, the arguments are written, one per parameter: `Page[Int]`. **In a call** they never are: each is the type that makes the arguments fit, taken from left to right, then from the type expected of the result. A parameter that nothing determines is an error.
- **A bound** says what a parameter must be: `T: Number` (`Int`, `Float`, `Decimal`), `T: Ordered` (those and `String`), `T: Key` (`Int`, `String`), or `T: I`, any type that implements the interface `I`, and `I` itself.
- **The declaration is checked once**, for all the types its bounds allow, used or not. Without a bound, a `T` can only be stored, passed, returned and compared with `==`. A body that compares a `T` with `==`, or has a `Map` of `T`s, can't be used with an optional for `T`: the rules for optionals (4.4) hold there too.
- For a `List[Byte]`, a parameter that stands for its items is `Byte` as the item of a list and `Int` anywhere else. A list or a generic value that the body makes from such an item, without saying its type, holds `Int`s: where a `List[T]` or a `Cell[T]` goes, that's an error for a `List[Byte]` alone. With its type written (`let pair: List[T] = [x, x]`), it's right for every type.
- A generic function used as a value takes its types from the function type expected there.
- A use that would need an endless number of types (`f[T]` calling `f[List[T]]`) is an error, and so is a mark on a generic type.

```binx
type Pair[A, B] {
  first: A
  second: B

  fn swap(self) -> Pair[B, A] {
    Pair(self.second, self.first)
  }
}

fn largest[T: Ordered](items: List[T], least: T) -> T {
  var top = least
  for i in items {
    if i > top {
      top = i
    }
  }
  top
}

fn main() {
  let p = Pair("Montreal", 514).swap()
  print("{p.first} {p.second}")
  print("{largest([3, 9, 4], 0)} {largest(["b", "a"], "")}")
}

// prints:
// 514 Montreal
// 9 b
```

```binx-error
// error: nothing here tells what `T` of `Box[T]` is
type Box[T] {
  items: List[T] = []
}

fn main() {
  let b = Box()
  print(b.items.len())
}
```

### 2.16 Interfaces

`interface I { ... }` declares a type whose values are the values of every type that implements `I`.

- **What it needs.** Each function without a body must be there in a type that implements `I`, with the same parameters and result. A function may give `T` where `I` says `T!`, and may be a plain `fn` that gives nothing where `I` says `var fn`. A function with a body belongs to every implementer that doesn't declare its own.
- **Who implements it** is always said: `type A implements I, J { ... }`, `enum E implements I { ... }`, or `extend m.B implements I { ... }`, where the functions that `m.B` has already count. Saying it twice, or for another interface, is an error.
- **A value of an implementer is accepted where `I` is expected**, also inside an optional or a result, as an item of a list or a Map written there, and as each result of an `if`, a `match`, a `catch` or a `??`. It stays the same value. A `List[A]` is not a `List[I]`.
- **What it can do.** The functions of `I`, and `==` with another `I`: true for two equal values of the same type. It has no fields, `match` can't take it apart, and it can't be converted to or from JSON. A `var fn` changes the value in place, as for any other type, and one with a result must have the same result in the implementer (or `T` where `I` says `T!`, as above; nothing where it says `!`).

```binx
interface Shown {
  fn text(self) -> String

  fn loud(self) -> String {
    self.text().upper()
  }
}

type City implements Shown {
  name: String

  fn text(self) -> String {
    self.name
  }
}

type Quiet implements Shown {
  fn text(self) -> String {
    "..."
  }

  fn loud(self) -> String {
    "(still quiet)"
  }
}

fn main() {
  let all: List[Shown] = [City("Laval"), Quiet()]
  for s in all {
    print("{s.text()} {s.loud()}")
  }
  print("{all[0] == all[1]}")
}

// prints:
// Laval LAVAL
// ... (still quiet)
// false
```

```binx-error
// error: City implements `Shown`, but has no `text`
interface Shown {
  fn text(self) -> String
}

type City implements Shown {
  name: String
}

fn main() {
  print("x")
}
```

## 3. Static rules

### 3.1 Type inference

Types are checked function by function. Every function parameter has a written type. A function's result type is written after `->`; without it, the function gives nothing.

A `let` or `var` without a type takes the type of its value. The value must have a complete type: `[]`, `{}`, `none` and `channel()` alone (or a list of them) do not, and the declaration is an error (`cannot tell what type `xs` should have`). A value that gives nothing cannot be stored (`this expression produces no value to store`). With a written type, the value must fit that type (2.1).

There is no inference from later uses: the type of a variable is fixed by its declaration.

Branches that give a value (`if`/`else`, `match` arms, the value and the `catch` block) must give one type. Their joined type is that type, with these extensions: `none` in one branch and `T` in another give `T?`; `T` and `T?` give `T?`; an error (`error(...)`) and `T` give `T!`; a branch that never finishes (`return`, `panic`, `break`, `continue`) fits any type.

### 3.2 Declarations and scope

- Every variable is declared with a starting value; there is no uninitialized variable, so definite assignment is always satisfied.
- A block opens a scope. A name cannot be declared twice in the same block (`` `x` is already declared in this block``). An inner block may declare a name that hides an outer one until the inner block ends.
- Function parameters are immutable. `for` loop variables and the names bound by `match` patterns and `catch` are immutable.
- A local variable hides a function of the same name.

### 3.3 Mutability

- `let` declares an immutable variable; `var` a mutable one.
- Assigning to a variable (`x = v`, `x += v`, `x++`) needs `var` (`cannot change `x`: it was declared with `let``).
- Changing part of a value needs its **root variable** to be a `var`: `r.f = v`, `xs[i] = v`, `m[k] = v`, `xs.push(v)`, `m.remove(k)`, compound assignments on fields and items (`cannot modify `xs`: it was declared with `let``). `push` and `remove` need a variable as receiver, not an arbitrary expression.
- `++` and `--` are statements, never expressions.

```binx-error
// error: cannot modify `xs`: it was declared with `let`
fn main() {
  let xs = [1, 2]
  xs.push(3)
  print(xs.len())
}
```

### 3.4 Unused and unreachable code

In your own modules (not the standard library or packages) these are **errors** that stop the build:

- A `let` or `var` whose value is never read: `` `x` is declared but never used``, or `` `x` is assigned but its value is never used`` when it is only assigned. Plain assignment does not count as use; `x += 1` does (it reads `x`). Names starting with `_`, and `let _ = e`, are exempt. Parameters, pattern bindings and the variable of a `for` with one name are exempt. In a `for` with two names, one that is never read is an error: write `_` in its place.
- An `import` never used (1.2).
- A statement after a `return`, `break`, `continue`, `panic(...)`, an `if`/`match` whose every branch never finishes, or a `while true` loop with no `break`: `this code never runs`.

`dd(...)` does not count as never finishing.

In every module, a statement that only calculates is an error: `the result of this line goes nowhere`. It is one whose expression is a literal, a name, a unary or binary operator, a field, an index, a list or a map, `??` or `?:` (unless its right side gives no value, like `panic(...)`), and that isn't the result of its block. Calls are allowed, with their value unused.

```binx-error
// error: the result of this line goes nowhere
fn main() {
  var price = 100
  price == 5
  print(price)
}
```

```binx-error
// error: `x` is declared but never used
fn main() {
  let x = 1
}
```

```binx-error
// error: this code never runs
fn main() {
  return
  print(1)
}
```

### 3.5 Functions and returns

- A function with a result type must give a value on every path: its body's last expression is its value, and every `if` used as that value needs an `else` (`` `f` must return Int, but its body can finish without a value``).
- `return v` in a function without a result type is an error; `return` without a value in a function with one is an error (except `-> !`).
- A function body that ends in `while true { ... }` without `break` needs nothing after it.
- A function has at most 8 parameters (`functions with more than 8 parameters are not supported yet`, reported where it is declared). A closure that uses a value from around it has at most 7: that value takes the place of one. So has one that is called where it's kept, `rule.test(...)`; with 8, put it in a variable first.
- Recursion, direct and mutual, is allowed. Its depth is limited only by the stack (4.12).
- A call must give exactly as many arguments as there are parameters. Arguments are positional: named arguments are allowed only when creating a record or enum case (`named arguments are only used when creating a type's value`).

### 3.6 `match`

`match e { pattern -> body ... }` checks each arm's pattern against the type of `e`:

| Pattern | Allowed when `e` is |
|---|---|
| `_` | any type |
| an integer literal (`42`, `-1`) | `Int` |
| a string literal | `String` |
| `true`, `false` | `Bool` |
| `some(name)`, `some(_)`, `none` | `T?` |
| `some(P)`, `P` being a pattern of this table other than `none` and `some` | `T?`, where `P` is allowed for `T` |
| `err(NotFound)`, or another failure kind | a result |
| `Case`, `Case(a, _, b)` | an enum (including results: `ok(v)`, `err(e)`, and `Failure`) |

A case pattern with names must name every field, in order (`_` skips one), or none. There are no patterns for `Float`, `Decimal`, records or lists, and a case's fields take names, not patterns.

**`some(P)` and `err(Kind)`** take the values that fit; the arms after them take the others. They mean the same as one arm, where the first of them stands, with a `match` inside: `some("a") -> x`, `some(b) -> y` is `some(v) -> match v { "a" -> x  b... -> y }`, and for `err` the `match` is on the error's `kind`. An outer `_` also takes the values that no `some(...)` or `err(...)` names.

**Exhaustiveness.** A `match` must handle every possible value: an optional needs `some(...)` and `none`; a `Bool` needs `true` and `false`; an enum needs every case; any other type needs `_`. A `_` arm makes any match exhaustive. Otherwise the error is `this `match` does not handle every possible value`, listing missing enum cases. Arms are tried in order (4.5), so an arm after `_`, or one that repeats an earlier arm's pattern, is an error (`this arm never runs`). A name inside a case is a new variable: naming it after a case of the enum it would hold (`Order(Paid)`) is an error too, because it would take every value. A `match` on `none` itself is an error (`this value is always none`).

```binx-error
// error: this `match` does not handle every possible value
fn main() {
  let n = 3
  match n {
    1 -> print("one")
  }
}
```

```binx-error
// error: this arm never runs
fn main() {
  let n = 3
  match n {
    1 -> print("one")
    1 -> print("one again")
    _ -> print("many")
  }
}
```

### 3.7 Operators: operand types

| Operators | Operands | Result |
|---|---|---|
| `+ - * /` | two `Int`, two `Float` or two `Decimal` | the same type |
| `%` | two `Int` | `Int` |
| `+% -% *%` | two `Int` | `Int` |
| `+` | two `String`, or two `Bytes` | the same type |
| `& \| ^ << >>`, unary `~` | `Int` | `Int` |
| unary `-` | `Int`, `Float` or `Decimal` | the same type |
| `== !=` | two of `Int`, `Float`, `Decimal`, `Bool`, `String`, `Bytes`, the same type | `Bool` |
| `< <= > >=` | two of `Int`, `Float`, `Decimal`, the same type | `Bool` |
| `and or`, `not` | `Bool` | `Bool` |
| `a ?? b` | `a: T?` or `a: T!` (not `!`), `b: T` | `T` |
| `a ?: b` | `a: String`, `Bytes`, `List[T]` or `Map[K, V]`; `b` the same type | that type |
| `c ? a : b` | `c: Bool`; `a`, `b` joined (3.1) | the joined type |
| `e?` | `e: T!` in a function returning a result | `T` |

Comparisons do not chain (`1 < 2 < 3` is an error: `comparisons cannot be chained`). Mixing operand types is always an error (`` `*` cannot be used with Float and Int``), except for the literal conversions of 2.1.

A call that is a statement, or the last line of a `-> !` function, must not give a value: `` `f(x)` gives Int, and nothing uses it``. The exceptions are a call whose type is a result (3.7: its failure passes up), `m.remove(k)`, `ch.receive()`, and a function marked `@ignorable` (3.8). `let _ = f(x)` drops a value on purpose.

### 3.8 Function settings

A function may be preceded by settings, one per line:

| Setting | Effect on meaning |
|---|---|
| `@inline`, `@noinline`, `@cold` | none (speed hints only) |
| `@ignorable` | none: a call of the function may be a statement although it gives a value |
| `@endless` | none. The function must have exactly one `while true` outside its closures. A project whose `binx.json` says `"critical": true` accepts that loop, and no other `while` ([Critical mode](critical-mode.md)) |
| `@sql(p, ...)`, `@html(p, ...)`, `@code(p, ...)` | none: an argument for the String parameter `p` must hold only the program's own text of that kind. Own text is a literal, a constant, a value whose type holds no text, the answer of a function marked `@trusted` (or `@trusted` with that kind), and what is built only from own text; inside the function, `p` is own text. Such a function can't be used as a value |
| `@trusted`, `@trusted(sql, html, code)` | none: the function's answer is own text, of every kind or of those named |
| `@unchecked(overflow)` | `+ - *` on `Int` wrap instead of panicking in this function (2.3) |
| `@unchecked(bounds)` | list index and byte position checks are removed in this function; a bad index is undefined behaviour |
| `@unchecked` | both |
| `@checked` | every check stays on in this function, whatever the build profile turns off |

An unknown setting, an unknown argument, a repeated setting, `@inline` with `@noinline` and `@checked` with `@unchecked` are errors. Every setting in effect is listed on standard error by `binx build`, `run`, `test` and `check`. `--strict` removes every `@unchecked`. A package's `@unchecked` is ignored unless allowed (1.6). Settings never change a program that does not overflow or index out of range.

```binx
@unchecked(overflow)
fn hash_step(h: Int, b: Int) -> Int {
  (h ^ b) * 1099511628211
}

fn main() {
  print(hash_step(1469598103934665603, 77))
}

// prints:
// 4953245820025403146
```

---

## 4. Evaluation

### 4.1 Order of evaluation

**What a calculation may contain.** An expression is *part of a calculation* when it is an operand of a unary or binary operator, an argument (of a call, a method, a record or an enum case), a method's receiver, a field's or index's base, an index, an item, key or value of a literal, or a `{...}` of a string. In the blocks of an `if`, `match` or `catch` that is part of a calculation, these are errors, unless they concern only that block:

- assigning a variable declared outside the block, or an item or field of it, or calling its `push` or a `var fn` on it: ``this changes `stock` in the middle of a calculation``;
- a `break` or `continue` of a loop outside the block, or a `return`: `` `continue` in the middle of a calculation``.

The whole value of a `let`, an assignment, a `return`, a statement or a block's result is not part of a calculation, nor are a condition, a `match`'s value, a `for`'s range or list, and both sides of `??` and `?:` when the `??` or `?:` is itself whole. In `place += value`, `value` may leave, and may change any variable but the one at the root of `place`. A closure's body starts afresh. `e?` and automatic propagation (4.10) are allowed anywhere: the values already computed are released.

```binx-error
// error: this changes `stock` in the middle of a calculation
fn main() {
  var stock = 10
  let n = stock + (if stock > 5 {
    stock = 3
    stock
  } else {
    0
  })
  print(n)
}
```

```binx
fn main() {
  var total = 0
  for text in ["1", "x", "3"] {
    total += match text.to_int() {
      some(n) -> n
      none -> continue
    }
  }
  print(total)
}

// prints:
// 4
```

**Order.**

Evaluation is strict and sequential within a process.

- Statements of a block run in order.
- The operands of a binary operator are evaluated left to right, then the operator is applied (except `and`, `or`, `??`, `?:` and `c ? a : b`, below).
- The arguments of a call are evaluated left to right, then the call is made. For `x.f(a)`, `x` is evaluated first.
- The arguments of a record or enum-case construction are evaluated in the order written, also when they are named in another order than the fields.
- List and map literals evaluate their items (key, then value) left to right.
- The parts of an interpolated string are evaluated left to right.
- In an assignment `place = value`, the index expressions in `place` are evaluated first, left to right, then `value`. Each is evaluated **once**, also in `place += value` and `place++`, which read and write the same item. The variable at the root of `place` is not an expression with effects.

```binx
fn say(s: String, v: Int) -> Int {
  print(s)
  v
}

fn add3(a: Int, b: Int, c: Int) -> Int {
  a + b + c
}

fn main() {
  let x = say("left", 1) - say("right", 2)
  print(add3(say("a", 1), say("b", 2), say("c", 3)) + x)
}

// prints:
// left
// right
// a
// b
// c
// 5
```

```binx
fn say(s: String, v: Int) -> Int {
  print(s)
  v
}

fn main() {
  var grid = [[0, 0], [0, 0]]
  grid[say("row", 1)][say("col", 0)] = say("value", 5)
  grid[say("row", 1)][say("col", 0)] += say("added", 4)
  print(grid[1][0])
}

// prints:
// row
// col
// value
// row
// col
// added
// 9
```

### 4.2 Short-circuit and conditional operators

- `a and b`: `b` is evaluated only if `a` is `true`. `a or b`: `b` only if `a` is `false`.
- `a ?? b`: `b` is evaluated only if `a` is `none` (or a failure).
- `a ?: b`: `b` is evaluated only if `a` is empty (`""`, empty `Bytes`, `[]`, `{}`).
- `c ? a : b` and `if c { a } else { b }`: only the chosen branch is evaluated.

```binx
fn loud(s: String) -> Bool {
  print(s)
  true
}

fn main() {
  let a = loud("p") or loud("q")
  let b = not loud("r") and loud("s")
  print(a, " ", b)
  let name = ""
  print(name ?: "Anonymous")
}

// prints:
// p
// r
// true false
// Anonymous
```

### 4.3 Arithmetic

As defined in 2.3 to 2.5. Summary of run-time failures:

| Operation | Run-time behaviour |
|---|---|
| `Int` `+ - *`, unary `-`, `/` overflow | panic `integer overflow` (unless turned off, 2.3) |
| `Int` `/` or `%` by zero | panic `division by zero`, always |
| `Int` shift count outside 0..63 | panic `shift out of range` (with overflow checks off: the count modulo 64) |
| `+% -% *%` | wrap, never panic |
| `Float` anything | IEEE 754, never panic |
| `Decimal` result over 38 digits or 38 places | panic `Decimal overflow`, always |
| `Decimal` `/` by zero | panic `division by zero`, always |

### 4.4 Comparisons

`==` on `Int`, `Bool` compares values; on `String` and `Bytes`, the bytes; on `Float`, IEEE equality; on `Decimal`, numeric value. `<`, `<=`, `>`, `>=` compare two numbers of one type, two `String`s or two `Bytes` (byte by byte, 2.6).

Structured values of one type are compared part by part: records field by field, enums by case and then its fields, lists by length and items, maps by keys and values. Inside them, two optionals are equal if both are `none`, or both hold equal values. As parts are compared with `==`, a value holding a `NaN` is not equal to itself. The order in which parts are compared is not defined, and can't be observed: comparing never panics.

`==` is a compile error for an optional itself (`x == none`; use `match` or `??`), a result, a function, a channel, a process, `Received[T]`, and any type with one of these last five inside.

### 4.5 Control flow

- `if c { ... } else { ... }`: `c` is evaluated once.
- `while c { ... }`: `c` is evaluated before each turn.
- `for x in a..b`: `a` and `b` are evaluated once, before the first turn. `x` takes `a, a+1, ..., b-1`; nothing happens when `b <= a`. Changing a variable used in `b` inside the loop does not change the number of turns.
- `for x in xs` (a list): iterates the value `xs` had when the loop started. Changes to the variable `xs` inside the loop are not seen by the loop.
- `for i, x in xs` (a list): the same, and `i` is the item's number: 0, 1, 2, and so on.
- `for k, v in m` (a map): each key with its value, in the map's order, as the map was when the loop started: changes to the variable `m` inside the loop are not seen by the loop.
- `for x in ch` (a channel): receives until the channel is closed and empty (5.3).
- `break` leaves the innermost loop; `continue` starts its next turn. Both are errors outside a loop.
- `match`: the scrutinee is evaluated once; arms are tried from top to bottom and the first that matches runs.
- `return` leaves the function.

```binx
fn main() {
  var xs = [1, 2, 3]
  for x in xs {
    xs.push(x * 10)
  }
  var n = 3
  var count = 0
  for i in 0..n {
    n = 10
    count += i
  }
  print(xs.len(), " ", count, " ", n)
  match 1 {
    1 -> print("first arm")
    _ -> print("any other")
  }
}

// prints:
// 6 3 10
// first arm
```

### 4.6 String interpolation and printing

`"a{e}b"` evaluates `e` and inserts its text. `print(a, b, ...)` writes the text of each argument with no separator, then a newline, to standard output; `print()` writes an empty line. The text of a value:

| Type | Text |
|---|---|
| `Int` | decimal, with `-` for negatives |
| `Float` | as in 2.4 |
| `Decimal` | digits with exactly its scale after the point (`2.50`) |
| `Bool` | `true` or `false` |
| `String` | itself |

`dump(...)` and `dd(...)` write any values in a readable form to standard error; the form is implementation-defined. `dd` then ends the program with exit status 1. `binx build` rejects programs that contain them.

### 4.7 Indexing

`xs[i]` on a list: panics outside `0 .. len()-1` (2.8). `m[k]` on a map: `V?`, `none` when missing, never panics. `s.byte(i)` and `b.byte(i)`: panic outside the string or bytes.

### 4.8 Calls and argument passing

Arguments are passed by value (2.2). A function cannot change a caller's variable. A function's parameters are immutable; to change a copy, declare a `var` from it.

```binx
type City {
  name: String
  people: Int

  fn grow(self) -> City {
    var d = self
    d.people += 1
    d
  }
}

fn main() {
  let a = City("Sherbrooke", 172950)
  let b = a.grow()
  print(a.people, " ", b.people)
}

// prints:
// 172950 172951
```

### 4.9 Optionals at run time

`a ?? b` gives the value inside `a`, or `b` when `a` is `none`. `match` binds the value inside with `some(v)`. Wrapping a `T` into `T?` happens where 2.1 allows it.

### 4.10 Results at run time

`e?` and automatic propagation: when `e` is a failure, the current function returns that same `Error` immediately (no later statement of the function runs); otherwise the value is the success value. `catch` and `??` as in 2.11.

### 4.11 `assert` and `assert_eq`

- `assert(c)` panics with `assertion failed` when `c` is `false`. `assert(c, message)` panics with `message`.
- `assert_eq(actual, expected)` evaluates each argument once, compares them with `==` (so they must be of a type `==` accepts), and panics with `assert_eq failed: got A, expected E` when they differ. A number, a `Bool` or a `String` is written as inside a string; anything else as `dump` writes it.
- A user function named `assert` or `assert_eq` is accepted but never called: these names always mean the built-ins.

```binx
fn main() {
  assert_eq(1 + 1, 3)
}

// panics:
// assert_eq failed: got 2, expected 3
```

### 4.12 Panics

A **panic** stops the current process. It is caused by `panic(message)`, a failed `assert`, or a failed run-time check: integer overflow, division by zero, shift out of range, list index out of bounds, a byte position outside a string or bytes, a bad string slice, `Decimal overflow`, sending on a closed channel, a channel size below 1, a stack that would grow past its limit (`stack overflow (is there a function that calls itself forever?)`), a named channel used with another item type, a memory limit (5.7), or a deadlock (5.9).

`panic(message)` has no value ("never"), so it fits anywhere a value is expected: `let user = find(23) ?? panic("not found")`.

When a process panics:

1. The message is written to standard error, starting with `panic: ` and the message, with the source position when known.
2. The process stops. Its values are released, its stack is freed, its sockets are closed, its open files are flushed and closed, its timers are dropped.
3. Other processes are not affected, except processes linked to it (5.6), which are stopped, and processes waiting for it, which see `Crashed(message)`.
4. If the process is `main`, the whole program ends with exit status 101.

A panic is not a failure (2.11): `catch` and `?` never see a panic.

```binx
fn main() {
  panic("stop at Montreal")
}

// panics:
// panic: stop at Montreal
```

```binx
fn depth(n: Int) -> Int {
  depth(n + 1) + 1
}

fn main() {
  print(depth(0))
}

// panics:
// stack overflow
```

---

## 5. Processes and channels

### 5.1 Processes

A **process** is a sequential thread of BinX evaluation with its own values. `main` runs in the first process. `spawn f(a, b)` starts a new process that runs `f(a, b)`:

- `f` must be a named function of the program (not a built-in, not an `extern` function, not a function value or closure variable): `only your own functions can be spawned`. `f` may give a value, which is discarded when the process ends. If `f` returns a result and it is a **failure**, nothing can handle it any more, so the process crashes (5.4) with the message `a failure nothing handled: ` followed by the failure's message.
- The arguments are evaluated in the spawning process, left to right, then **deep-copied** into the new process. After `spawn`, the two processes share no value. Channels and `Process` handles in the arguments are shared, not copied.
- `spawn` returns immediately. Whether the new process starts running before, after or at the same time as the spawner's next statement is unspecified.
- As a statement, `spawn f(...)` keeps no handle. As an expression, it gives a `Process`.
- When `main` ends, every other process stops.

Processes run concurrently, possibly in parallel on several threads.

### 5.2 Channels

A channel is a shared FIFO queue of messages of one type.

| Operation | Meaning |
|---|---|
| `channel()` | a new channel with no size limit |
| `channel(n)` | a new channel holding at most `n` messages; `n < 1` panics (`a channel's size must be at least 1`) |
| `channel_named(name)` | the program's one channel with that name, made on first use; every later call from any process gives the same channel |
| `ch.send(x)` | adds a deep copy of `x` at the end |
| `ch.receive()` | `T?`: takes the first message, waiting while the channel is open and empty; `none` once it is closed and empty |
| `ch.send_within(x, ms)` | `Bool`: as `send`, waiting at most `ms` milliseconds for room (`ms <= 0`: not at all). `true` once the message is in the channel; `false` if it stayed full, and then nothing was sent |
| `ch.receive_within(ms)` | `Received[T]`: `Message(x)` with the first message, waiting at most `ms` milliseconds for it; `Closed` once the channel is closed and empty; `TimedOut` if nothing came in time (`ms <= 0` takes only what is already there). When both hold, the answer is `Closed` |
| `r.value()` | on a `Received[T]`, `T?`: the message, or `none` for `TimedOut` and `Closed` |
| `ch.close()` | closes the channel; closing a closed channel does nothing |
| `for x in ch` | receives until `receive` would give `none` |

Rules:

- **No optional messages.** The item type must not be an optional (`a Channel can't carry optional values`): `none` from `receive` means closed. An optional inside a message, as a field, is allowed.
- **`Received[T]`** is a built-in enum with the cases `Message(value: T)`, `TimedOut` and `Closed`. Only `receive_within` makes its values. Its case names aren't reserved: a pattern names a case of the type being matched.
- **Send on an unsized channel never waits.** On `channel(n)`, a sender waits while `n` messages are waiting. Waiting senders are woken in the order they began to wait, one for each message taken. A process that hasn't waited may take the room before the woken one runs: that one then waits again, in the place it had, ahead of those that began to wait after it.
- **Send on a closed channel panics** (`send on a closed channel`), including a sender that was waiting for room when the channel was closed.
- **Messages are copied.** The receiver gets its own copy. Channels and `Process` handles inside a message are shared.
- **Order.** Messages are received in the order they were added to the channel. Messages sent by one process to one channel are therefore received in the order that process sent them. The relative order of messages sent concurrently by different processes is unspecified. Each message is received by exactly one receiver. When several processes wait to receive on one channel, which one gets the next message is unspecified (the reference runtime serves them in the order they began to wait).
- **Closed channels.** Messages sent before `close` are still received. After the last one, every `receive` gives `none` at once, and waiting receivers wake with `none`.
- **No lost message.** A message that arrives as a `receive_within` times out is either returned by it or stays in the channel.
- **`select`** evaluates the channels of its lines from top to bottom, then the limit of `after`, each once. It then takes one message: of the first line, as written, whose channel has one or is closed and empty (which gives `none`), waiting until there is such a line. With `after ms`, when no line had one for `ms` milliseconds (0 or less: at once), the `after` line runs. Messages in the other channels stay where they are. A message that arrives for a process that takes another one, whose time runs out, or that is stopped, goes to the next receiver waiting on that channel.
- **Named channels.** All users of a name must use one item type. A process that asks for an existing name with another item type panics (`the channel named "mailer" carries another type of message`). A named channel lives as long as the program.

```binx
fn squares(input: Channel[Int], output: Channel[Int]) {
  for n in input {
    output.send(n * n)
  }
  output.close()
}

fn main() {
  let input: Channel[Int] = channel()
  let output: Channel[Int] = channel(2)
  spawn squares(input, output)
  for n in 1..5 {
    input.send(n)
  }
  input.close()
  for sq in output {
    print(sq)
  }
  print(output.receive() ?? -1)
}

// prints:
// 1
// 4
// 9
// 16
// -1
```

```binx
fn worker(inbox: Channel[List[String]], done: Channel[Int]) {
  var cities = inbox.receive() ?? []
  cities.push("Laval")
  done.send(cities.len())
}

fn main() {
  let inbox: Channel[List[String]] = channel()
  let done: Channel[Int] = channel()
  var cities = ["Montreal", "Quebec"]
  inbox.send(cities)
  cities.push("Gatineau")
  cities.push("Sherbrooke")
  spawn worker(inbox, done)
  print(done.receive() ?? 0, " ", cities.len())
}

// prints:
// 3 4
```

```binx
fn main() {
  let ch: Channel[Int] = channel()
  ch.close()
  ch.send(1)
}

// panics:
// send on a closed channel
```

```binx
fn main() {
  let quotes: Channel[String] = channel()
  match quotes.receive_within(20) {
    Message(q) -> print(q)
    TimedOut -> print("no quote within 20 ms")
    Closed -> print("no more quotes")
  }
}

// prints:
// no quote within 20 ms
```

### 5.3 Waiting

A process waits (is parked) in `receive`, `receive_within`, a `send` on a full sized channel, `time.sleep`, `Process.wait`, and network operations. A parked process uses no CPU; other processes run meanwhile. Every wait looks blocking to the code; there is no `async`.

### 5.4 Crashes

A panic stops only its own process (4.12), as does a failure returned by a spawned function (5.1). The program goes on.

```binx
import process

fn check(n: Int) -> ! {
  if n < 0 {
    return Invalid("negative: {n}")
  }
}

fn main() {
  let p = spawn check(-5)
  match p.wait() {
    Crashed(why) -> print(why)
    _ -> print("no crash")
  }
}

// prints:
// a failure nothing handled: negative: -5
```

If a crashed process was expected to send something, its receivers may wait forever, which the deadlock detector (5.9) or a time limit catches.

### 5.5 `Process` values (`import process`)

| Operation | Meaning |
|---|---|
| `p.wait()` | waits until `p` ends; gives `Finished`, `Crashed(message)` or `Stopped(reason)` (`process.Exit`). Any number of processes may wait; a process that ended long ago answers at once |
| `p.wait_within(ms)` | as `wait`, or `none` after `ms` milliseconds (the process keeps running) |
| `p.watch(ch)` | sends the `Exit` on `ch` once `p` ends |
| `p.watch_as(who, ch)` | sends `Exited(who, how)` on `ch` once `p` ends, `how` being its `Exit` |
| `p.stop()`, `p.stop_with(reason)` | asks `p` to stop; `wait` then gives `Stopped(reason)` (`asked to stop` by default). Stopping an ended process does nothing |
| `process.current()` | the calling process |
| `process.link(p)` | links the caller and `p`: if either crashes or is stopped, the other is stopped with `a linked process crashed: ...`; a normal finish stops nobody |
| `process.supervise(children)` | restarts children that crashed or were stopped by a memory limit (5.7), with their original arguments; a child stopped on purpose (`stop`, a link) isn't restarted; gives up after 5 restarts within 10 seconds (or the limits of `supervise_with`), stops the other children and gives `Crashed` |
| `process.register(p, name)`, `named(name)`, `unregister(name)` | process names, removed when the process ends |
| `level.set_priority()` | `High`, `Normal` (default) or `Low` for the calling process |
| `process.limit_memory(size)`, `share_memory(size)` | memory limits (5.7) |
| `process.share_cores(n)` | how many of a group run at once (5.7) |

**When a stop takes effect.** A process asked to stop:

- while running: stops at its next function call or loop turn (a **preemption point**);
- while waiting on a channel, on another process or in `time.sleep`: stops at once;
- while waiting on a socket: stops at once.

A stopped process is released like a crashed one, without printing a panic.

```binx
import process

fn spin() {
  var n = 0
  while true {
    n = n +% 1
  }
}

fn work(xs: List[Int], n: Int) {
  print("item {xs[n]}")
}

fn main() {
  let p = spawn spin()
  p.stop_with("no longer needed")
  match p.wait() {
    Stopped(r) -> print("stopped: {r}")
    _ -> print("other")
  }
  let q = spawn work([1, 2, 3], 1)
  match q.wait() {
    Finished -> print("finished")
    _ -> print("other")
  }
}

// prints:
// stopped: no longer needed
// item 2
// finished
```

```binx
import process

fn work(xs: List[Int], n: Int) {
  print("item {xs[n]}")
}

fn main() {
  let q = spawn work([1, 2, 3], 9)
  match q.wait() {
    Crashed(m) -> print("crashed: {m.starts_with("list index out of bounds")}")
    _ -> print("other")
  }
  print("main goes on")
}

// prints:
// crashed: true
// main goes on
```

### 5.6 Scheduling, fairness and preemption

What is **guaranteed**:

- Processes of the same priority that are ready to run take turns: a process that runs for a time slice (10 ms in the reference runtime) without waiting is made to yield at its next preemption point (a function call or a loop turn), so one busy process cannot keep others of its priority from running. Exception: with `--no-preempt` (or the `rust` and `c` profiles), a process switches only when it waits or ends.
- A ready `High` process runs before ready `Normal` and `Low` ones; when one becomes ready, a lower-priority process running on its thread yields at its next preemption point.
- A ready `Low` process is never starved by `Normal` ones: it runs when no higher process is ready, and also periodically among normal ones (in the reference runtime, after every 8 normal turns).
- Within one process, everything happens in program order (4.1).
- Channel order as in 5.2.

What is **unspecified**:

- Which ready process runs next, how processes are spread over threads, and how many run in parallel.
- The interleaving of the output of different processes (each `print` call writes its line whole).
- When a spawned process first runs.
- The order in which concurrent senders' messages enter a channel.

Priorities are not real-time guarantees: the operating system schedules the runtime's threads.

### 5.7 Memory limits

`process.limit_memory(size)` sets a limit on the memory the calling process holds, and on processes it starts afterwards. `process.share_memory(size)` puts the caller and the processes it starts afterwards in a group with a shared limit. `binx.json`'s `"processes": {"memory": ...}` sets them for every process but `main`. A process over its own limit is stopped (as by `stop`) at its next preemption point, with the reason `it used more than <size>, its memory limit`; `wait` gives `Stopped(reason)`, and `process.supervise` restarts it. When a group is over its limit, the process of the group holding the most memory is stopped, and restarted by `process.supervise` in the same way. If the process is `main`, the program ends with exit status 101. The exact amount by which a process may go over its limit before it is stopped is implementation-defined. What counts is the values a process holds; a message counts for the process that holds it.

`process.share_cores(n)` puts the caller and the processes it starts afterwards into a group of which at most `n` run at the same moment. A process counts while it runs, not while it waits. The group is inside the one its caller was started in, whose limit holds too; calling it again replaces the caller's own group. `n` below 1 panics; `n` at or above the number of worker threads sets no limit.

### 5.8 No sharing

Processes never share a changeable value. Spawn arguments and messages are deep-copied (5.1, 5.2). The only shared objects are channels and `Process` handles, whose operations are atomic with respect to each other. Therefore BinX programs have no data races, and no locks are needed or available.

### 5.9 Deadlock detection

When every process of the program is waiting on a channel or on another process, and no timer, time-limited wait or socket can wake any of them, the program ends with `panic: deadlock: every process is waiting on a channel, and nothing can wake them` and exit status 101. A process in `receive_within` or `time.sleep` is not stuck: its time limit will wake it.

```binx
fn main() {
  let ch: Channel[Int] = channel()
  print(ch.receive() ?? 0)
}

// panics:
// deadlock: every process is waiting on a channel
```

---

## 6. Memory model

- **Reference counting.** Every heap value counts its users and is freed the moment the count reaches zero: when the last variable holding it goes out of scope, is overwritten, or the last value containing it is freed. There is no garbage collector and no pause. Freeing a value frees what it contains, so dropping a large value costs time proportional to its size, at that point in the code.
- **Copy-on-write.** Assigning or passing a value shares its memory. Changing a value whose memory is shared (count above one) first copies the outer level (a list's items, a record's fields, a map's entries are then shared one level down). Changing an unshared value happens in place. Observable behaviour is that of 2.2: copies are independent.
- **No cycles.** A cycle needs two values that refer to each other. A value can only contain copies of other values, never a reference to a changeable value; a closure copies what it captures and cannot refer to itself; a record cannot contain itself except through `T?` or `List[T]`, which hold copies. Values alone therefore never form a cycle, and reference counting frees every one of them. Channels and process handles are shared, and can: a channel's message, or the arguments a process handle keeps, may hold the same channel, directly or through others. When the last reference to such a channel from outside messages and handles goes, the implementation frees every channel and handle that is referred to only from messages and arguments of others in the same group, with the messages in them. This can't be observed, except that the memory is free: nothing could have received those messages.
- **Per process.** Each value belongs to one process. Its count is changed by one thread at a time and needs no atomic instructions. Channels and process handles are the only objects shared between processes, and they are synchronized.
- **When a process ends** (normally, by a panic or by being stopped), everything it holds is released: values, stack, sockets, TLS state, unread messages it had received, timers. Files it was the last to use are flushed and closed.
- **No manual memory management.** There is no pointer, no address-of, no `free`. Use after free and double free cannot happen in programs that keep their checks (that is, outside `@unchecked(bounds)` and the other unchecked modes, where an out-of-range index is undefined behaviour).

---

## 7. Guaranteed, implementation-defined and unspecified

**Guaranteed** (every conforming implementation):

- The results of all `Int`, `Decimal`, `Bool`, `String` and `Bytes` operations, including every panic of 2.3 to 2.8.
- `Float` arithmetic is IEEE 754 binary64 with round-to-nearest-even, bit for bit, and its text form (2.4).
- Evaluation order within a process (4.1).
- Map iteration order (2.9).
- Channel FIFO order and per-sender order (5.2).
- Exit statuses (1.1, 2.11).
- Value semantics (2.2) and the absence of sharing between processes (5.8).

**Implementation-defined:**

- The exact text of compile errors, help lines and panic messages beyond the leading message, and the form of `dump`/`dd` output.
- The time-slice length, the number of worker threads (`BINX_WORKERS`), the initial and maximum stack size (reference: 256 bytes growing to 1 GB), and how exactly memory limits are measured.
- The seeded deterministic mode (`binx test --seed N`, environment `BINX_SEED`): one thread, scheduling chosen by the seed, a virtual clock starting at 2027-01-01T00:00:00Z.

**Unspecified:**

- Scheduling order, thread placement and parallelism (5.6); when a spawned process starts; the interleaving of output from several processes.
- The order of messages sent concurrently by different processes to one channel; which of several waiting receivers gets a message.
- The map hash seed (never observable through results).
- Behaviour after an out-of-range index under `@unchecked(bounds)` or `--unchecked` (undefined).

