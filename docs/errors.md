# Error messages

The errors BinX reports when it checks your code, each with a small program that causes it and exactly what BinX prints. Each message says where the problem is and, on the `help:` line, how to fix it.

This page is generated from the compiler's tests (`tests/errors/`), so it always matches what BinX prints. Errors that happen while a program runs (like a list index out of range) are described in [Safety and security](security.md).

The same explanations are built into binx, so they work offline: `binx explain` with an error message, or a few words of it, shows its entry here (`binx explain "a closure can't change"`), and an error in your terminal ends with the exact command. `binx explain --list` lists them all.

## Closures

### a closure can't change `total`: it works on its own copy, made when the closure was created

```binx
fn main() {
  var total = 0
  let add = fn(x: Int) {
    total = total + x
  }
  add(5)
  print(total)
}
```

```text
error: a closure can't change `total`: it works on its own copy, made when the closure was created
 --> app.bx:4:5
  |
4 |     total = total + x
  |     ^^^^^
  = help: have the closure return the new value, and store it outside: `total = update(total)`
```

### a closure can't change `cities`: it works on its own copy, made when the closure was created

```binx
fn main() {
  var cities: List[String] = []
  let remember = fn(city: String) {
    cities.push(city)
  }
  remember("Laval")
  print(cities.len())
}
```

```text
error: a closure can't change `cities`: it works on its own copy, made when the closure was created
 --> app.bx:4:5
  |
4 |     cities.push(city)
  |     ^^^^^^
  = help: have the closure return the new value, and store it outside: `cities = update(cities)`
```

### after `=>` comes the closure's result, which can't be an assignment

```binx
fn main() {
  var total = 0
  let add = fn(x: Int) => total = total + x
  add(5)
  print(total)
}
```

```text
error: after `=>` comes the closure's result, which can't be an assignment
 --> app.bx:3:33
  |
3 |   let add = fn(x: Int) => total = total + x
  |                                 ^
  = help: a closure can't change variables from outside it: have it return the new value instead, like `fn(x: Int) => total + x`
```

### parameter `price` needs a type

```binx
fn main() {
  let with_tax = fn(price) => price * 115 / 100
  print(with_tax(200))
}
```

```text
error: parameter `price` needs a type
 --> app.bx:2:21
  |
2 |   let with_tax = fn(price) => price * 115 / 100
  |                     ^^^^^
  = help: nothing here says what it is, so write it: `fn(price: Int) => ...`
```

### a `return` in a closure needs the closure's result type written

```binx
fn main() {
  let size = fn(n: Int) {
    if n > 100 {
      return "big"
    }
    "small"
  }
  print(size(5))
}
```

```text
error: a `return` in a closure needs the closure's result type written
 --> app.bx:4:7
  |
4 |       return "big"
  |       ^^^^^^^^^^^^
  = help: write it after the parameters: `fn(x: Int) -> Int { ... }`
```

### this closure takes 2 value(s), but fn(Int) -> Int is expected here

```binx
fn apply(f: fn(Int) -> Int) -> Int {
  f(10)
}

fn main() {
  print(apply(fn(a, b) => a + b))
}
```

```text
error: this closure takes 2 value(s), but fn(Int) -> Int is expected here
 --> app.bx:6:15
  |
6 |   print(apply(fn(a, b) => a + b))
  |               ^^^^^^^^^^^^^^^^^
  = help: give it exactly the parameters that type lists, in order
```

### parameter `name` is String, but Int is expected here

```binx
fn apply(f: fn(Int) -> Int) -> Int {
  f(10)
}

fn main() {
  print(apply(fn(name: String) => name.len()))
}
```

```text
error: parameter `name` is String, but Int is expected here
 --> app.bx:6:18
  |
6 |   print(apply(fn(name: String) => name.len()))
  |                  ^^^^
  = help: write `name: Int`, or leave the type out
```

### the closure must return Int, but its body ends with a value of type String

```binx
fn apply(f: fn(Int) -> Int) -> Int {
  f(10)
}

fn main() {
  print(apply(fn(n) => "#{n}"))
}
```

```text
error: the closure must return Int, but its body ends with a value of type String
 --> app.bx:6:24
  |
6 |   print(apply(fn(n) => "#{n}"))
  |                        ^^^^^^
  = help: the last expression of a function is its result; every `if` used as a result needs an `else`
```

### this is Int, not a function: it can't be called

```binx
fn main() {
  let ages = [18, 65]
  print(ages[0](5))
}
```

```text
error: this is Int, not a function: it can't be called
 --> app.bx:3:9
  |
3 |   print(ages[0](5))
  |         ^^^^^^^
  = help: remove the last `(...)` to use the value
```

### `adult.test` takes 1 argument(s), but 2 were given

```binx
type Rule {
  name: String
  test: fn(Int) -> Bool
}

fn main() {
  let adult = Rule("adult", fn(age) => age >= 18)
  print(adult.test(20, 21))
}
```

```text
error: `adult.test` takes 1 argument(s), but 2 were given
 --> app.bx:8:9
  |
8 |   print(adult.test(20, 21))
  |         ^^^^^^^^^^^^^^^^^^
  = help: pass exactly the values its type lists, in order
```

### `rule.test` may be missing: it can't be called yet

```binx
type Rule {
  test: (fn(Int) -> Bool)? = none
}

fn main() {
  let rule = Rule()
  print(rule.test(20))
}
```

```text
error: `rule.test` may be missing: it can't be called yet
 --> app.bx:7:9
  |
7 |   print(rule.test(20))
  |         ^^^^^^^^^^^^^
  = help: see whether it's there: `match rule.test { some(f) -> f(...)  none -> ... }`
```

### `rules[0](5)` gives Int, and nothing uses it

```binx
fn main() {
  let rules = [fn(n: Int) => n + 1]
  rules[0](5)
}
```

```text
error: `rules[0](5)` gives Int, and nothing uses it
 --> app.bx:3:3
  |
3 |   rules[0](5)
  |   ^^^^^^^^^^^
  = help: keep it (`let answer = rules[0](5)`) or use it (`print(...)`, `return ...`); to ignore it on purpose, write `let _ = rules[0](5)`
```

### after `=>` comes one value, not a block of lines

```binx
fn twice(work: fn(Int) -> Int) -> Int {
  work(work(5))
}

fn main() {
  print(twice(fn(x: Int) => {
    let more = x + 1
    more * 2
  }))
}
```

```text
error: after `=>` comes one value, not a block of lines
 --> app.bx:6:29
  |
6 |   print(twice(fn(x: Int) => {
  |                             ^
  = help: for several lines, take the `=>` away and keep the rest: `fn(x) { ... }`. The last line is the answer, as in any function
```

### after `=>` comes one value, not a block of lines

```binx
fn main() {
  let greet = fn(name: String) => { print(name) }
  greet("Laval")
}
```

```text
error: after `=>` comes one value, not a block of lines
 --> app.bx:2:35
  |
2 |   let greet = fn(name: String) => { print(name) }
  |                                   ^
  = help: for several lines, take the `=>` away and keep the rest: `fn(x) { ... }`. The last line is the answer, as in any function
```

### a closure can't change `a`: it works on its own copy, made when the closure was created

```binx
type Count {
  n: Int

  var fn add(self) {
    self.n += 1
  }
}

fn main() {
  var a = Count(1)
  let more = fn() { a.add() }
  more()
  a.add()
  print(a.n)
}
```

```text
error: a closure can't change `a`: it works on its own copy, made when the closure was created
  --> app.bx:11:21
   |
11 |   let more = fn() { a.add() }
   |                     ^
   = help: have the closure return the new value, and store it outside: `a = update(a)`
```

### `rule.test` has 8 parameters: that's one too many to call it where it's kept

```binx
type Rule {
  test: fn(Int, Int, Int, Int, Int, Int, Int, Int) -> Int
}

fn sum(a: Int, b: Int, c: Int, d: Int, e: Int, f: Int, g: Int, h: Int) -> Int {
  a + b + c + d + e + f + g + h
}

fn main() {
  let rule = Rule(sum)
  print(rule.test(1, 2, 3, 4, 5, 6, 7, 8))
}
```

```text
error: `rule.test` has 8 parameters: that's one too many to call it where it's kept
  --> app.bx:11:9
   |
11 |   print(rule.test(1, 2, 3, 4, 5, 6, 7, 8))
   |         ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^
   = help: put it in a variable first: `let f = ...`, then `f(...)`
```

## Databases

### this gives a list of rows, and User is wanted here

```binx
import sqlite

type User {
  id: Int
  name: String
}

fn main() -> ! {
  let db = sqlite.open("shop.db")
  let user: User = db.query("select id, name from users")
  print(user.name)
}
```

```text
error: this gives a list of rows, and User is wanted here
  --> app.bx:10:20
   |
10 |   let user: User = db.query("select id, name from users")
   |                    ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^
   = help: a list is `List[User]`; for one row, call `one`
```

### this gives one row, and List[User] is wanted here

```binx
import sqlite

type User {
  id: Int
  name: String
}

fn main() -> ! {
  let db = sqlite.open("shop.db")
  let users: List[User] = db.one("select id, name from users")
  print("{users.len()}")
}
```

```text
error: this gives one row, and List[User] is wanted here
  --> app.bx:10:27
   |
10 |   let users: List[User] = db.one("select id, name from users")
   |                           ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^
   = help: for a list, call `query`
```

### this value is inside a comment, which begins with `--` or `/*`: it would never be sent

```binx
import sqlite

fn main() -> ! {
  let db = sqlite.open("shop.db")
  let city = "Laval"
  let least = 5
  db.exec("delete from orders where city = {city}
    -- and cents < {least}
    and paid = 0")
}
```

```text
error: this value is inside a comment, which begins with `--` or `/*`: it would never be sent
 --> app.bx:8:21
  |
8 |     -- and cents < {least}
  |                     ^^^^^
  = help: take the comment out, or the value: `-- and city = ...`
```

### this value is inside quotes, where the database reads only text

```binx
import sqlite

fn main() -> ! {
  let db = sqlite.open("shop.db")
  let city = "Laval"
  let _ = db.exec("delete from orders where city = '{city}'")
}
```

```text
error: this value is inside quotes, where the database reads only text
 --> app.bx:6:54
  |
6 |   let _ = db.exec("delete from orders where city = '{city}'")
  |                                                      ^^^^
  = help: take the quotes away: `where city = {city}`; for a part of a text, build it first: `let start = "{name}%"`, then `where name like {start}`
```

### a value can't go after `order by`: the database needs a name there

```binx
import sqlite

fn main() -> ! {
  let db = sqlite.open("shop.db")
  let by = "name"
  let rows = db.query("select id, name from users order by {by}")
  print("{rows.len()}")
}
```

```text
error: a value can't go after `order by`: the database needs a name there
 --> app.bx:6:61
  |
6 |   let rows = db.query("select id, name from users order by {by}")
  |                                                             ^^
  = help: write the name in the SQL. To choose between some, take a text of your own for each (`let order = if newest { "id desc" } else { "id" }`) and give the list of values too: then every `{...}` is part of the SQL, and the values go in the list (`?`)
```

### the SQL has a `?`, but `exec` got no list of values

```binx
import sqlite

fn main() -> ! {
  let db = sqlite.open("shop.db")
  let _ = db.exec("delete from orders where id = ?")
}
```

```text
error: the SQL has a `?`, but `exec` got no list of values
 --> app.bx:5:19
  |
5 |   let _ = db.exec("delete from orders where id = ?")
  |                   ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^
  = help: put the value where it goes, `where city = {city}`, or give the list after the SQL
```

### SQL can't have a zero byte in it

```binx
import sqlite

fn main() -> ! {
  let db = sqlite.open(":memory:")
  db.run("create table t (a text)")
  db.exec("insert into t (a) values ('x\u{0}y')")
}
```

```text
error: SQL can't have a zero byte in it
 --> app.bx:6:11
  |
6 |   db.exec("insert into t (a) values ('x\u{0}y')")
  |           ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^
  = help: give the text apart from the SQL, as a value: `where name = {name}`
```

### SQL can't have a zero byte in it

```binx
import sqlite

fn main() -> ! {
  let db = sqlite.open(":memory:")
  let a = "q"
  db.run("create table t (a text, b text)")
  db.exec("insert into t (a, b) values ('x\u{0}y', {a})")
}
```

```text
error: SQL can't have a zero byte in it
 --> app.bx:7:11
  |
7 |   db.exec("insert into t (a, b) values ('x\u{0}y', {a})")
  |           ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^
  = help: give the text apart from the SQL, as a value: `where name = {name}`
```

## Types and functions

### this number doesn't fit in a Decimal

```binx
fn main() {
  let d: Decimal = 1234567890123456789012345678901234567890.5
  print(d)
}
```

```text
error: this number doesn't fit in a Decimal
 --> app.bx:2:20
  |
2 |   let d: Decimal = 1234567890123456789012345678901234567890.5
  |                    ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^
  = help: a Decimal has at most 38 digits, and at most 38 of them after the point
```

### `Int` is a built-in type

```binx
type Int {
  x: Int
}

fn main() {
}
```

```text
error: `Int` is a built-in type
 --> app.bx:1:6
  |
1 | type Int {
  |      ^^^
  = help: built-in types (Int, Float, Decimal, Bool, String, Bytes, List, Map, Channel, Received, Process, Json, Error) keep their names: pick another name for your type
```

### type `User` is defined twice

```binx
type User {
  name: String
}

type User {
  age: Int
}

fn main() {
}
```

```text
error: type `User` is defined twice
 --> app.bx:5:6
  |
5 | type User {
  |      ^^^^
  = help: rename one of them, or put all the fields in one `type User { ... }`
```

### field `name` is declared twice

```binx
type User {
  name: String
  name: String
}

fn main() {
}
```

```text
error: field `name` is declared twice
 --> app.bx:3:3
  |
3 |   name: String
  |   ^^^^
  = help: remove one of them, or give it another name
```

### type `Node` contains itself, so it could never be created

```binx
type Node {
  next: Node
}

fn main() {
}
```

```text
error: type `Node` contains itself, so it could never be created
 --> app.bx:1:6
  |
1 | type Node {
  |      ^^^^
  = help: make the field optional (like `next: Node?`) or a list
```

### type `A` contains itself, so it could never be created

```binx
type A {
  b: B
}

type B {
  a: A
}

fn main() {
}
```

```text
error: type `A` contains itself, so it could never be created
 --> app.bx:1:6
  |
1 | type A {
  |      ^
  = help: make the field optional (like `next: Node?`) or a list
```

### `dd` is a built-in function and cannot be redefined

```binx
fn dd(s: String) {
  print(s)
}

fn main() {
  dd("Montreal")
}
```

```text
error: `dd` is a built-in function and cannot be redefined
 --> app.bx:1:4
  |
1 | fn dd(s: String) {
  |    ^^
  = help: pick another name, like `my_dd`
```

### `print` is a built-in function and cannot be redefined

```binx
fn print(s: String) {
}

fn main() {
}
```

```text
error: `print` is a built-in function and cannot be redefined
 --> app.bx:1:4
  |
1 | fn print(s: String) {
  |    ^^^^^
  = help: pick another name, like `my_print`
```

### `User` is already the name of a type

```binx
type User {
  name: String
}

fn User() {
}

fn main() {
}
```

```text
error: `User` is already the name of a type
 --> app.bx:5:4
  |
5 | fn User() {
  |    ^^^^
  = help: functions and types share one set of names: rename the function (function names are lowercase by convention, like `make_user`)
```

### function `f` is defined twice

```binx
fn f() {
}

fn f() {
}

fn main() {
}
```

```text
error: function `f` is defined twice
 --> app.bx:4:4
  |
4 | fn f() {
  |    ^
  = help: rename one of them: BinX has no overloading, so each function name is used once per file
```

### ok: app.bx

```binx
fn helper() {
}
```

```text
ok: app.bx
```

### `main` takes no parameters and returns no value

```binx
fn main(x: Int) {
}
```

```text
error: `main` takes no parameters and returns no value
 --> app.bx:1:4
  |
1 | fn main(x: Int) {
  |    ^^^^
  = help: write it as `fn main()`, or `fn main() -> !` if it can fail
```

### `main` takes no parameters and returns no value

```binx
fn main() -> Int {
  1
}
```

```text
error: `main` takes no parameters and returns no value
 --> app.bx:1:4
  |
1 | fn main() -> Int {
  |    ^^^^
  = help: write it as `fn main()`, or `fn main() -> !` if it can fail
```

### number is too large for Int

```binx
fn main() {
  let x = -9223372036854775809
}
```

```text
error: number is too large for Int
 --> app.bx:2:11
  |
2 |   let x = -9223372036854775809
  |           ^^^^^^^^^^^^^^^^^^^^
  = help: an Int goes up to 9223372036854775807; for bigger whole numbers use a Decimal (up to 38 digits): `let n: Decimal = 9223372036854775808`
```

### a Map key can't be Bool

```binx
fn f(m: Map[Bool, Int]) {
}

fn main() {
}
```

```text
error: a Map key can't be Bool
 --> app.bx:1:13
  |
1 | fn f(m: Map[Bool, Int]) {
  |             ^^^^
  = help: Map keys are Int or String, e.g. `Map[String, Int]`
```

### a Map can't hold optional values

```binx
fn f(m: Map[String, Int?]) {
}

fn main() {
}
```

```text
error: a Map can't hold optional values
 --> app.bx:1:21
  |
1 | fn f(m: Map[String, Int?]) {
  |                     ^^^^
  = help: leave the key out instead: reading a missing key already gives none
```

### a Channel can't carry optional values

```binx
fn f(c: Channel[Int?]) {
}

fn main() {
}
```

```text
error: a Channel can't carry optional values
 --> app.bx:1:17
  |
1 | fn f(c: Channel[Int?]) {
  |                 ^^^^
  = help: `none` from a channel means it's closed: send a type with a `Int?` field, an enum with a case for "nothing", or use `Channel[Int!]` and send a failure like `NotFound(...)`
```

### `Json` can only be the type of a function parameter

```binx
fn f() -> Json {
  1
}

fn main() {
}
```

```text
error: `Json` can only be the type of a function parameter
 --> app.bx:1:11
  |
1 | fn f() -> Json {
  |           ^^^^
  = help: a `Json` parameter accepts any value and receives it as JSON text (a String)
```

### `List` needs an item type

```binx
fn f(xs: List) {
}

fn main() {
}
```

```text
error: `List` needs an item type
 --> app.bx:1:10
  |
1 | fn f(xs: List) {
  |          ^^^^
  = help: e.g. `List[Int]`
```

### `Channel` needs a message type

```binx
fn f(c: Channel) {
}

fn main() {
}
```

```text
error: `Channel` needs a message type
 --> app.bx:1:9
  |
1 | fn f(c: Channel) {
  |         ^^^^^^^
  = help: e.g. `Channel[String]`
```

### module `http` is not imported

```binx
fn f(r: http.Request) {
}

fn main() {
}
```

```text
error: module `http` is not imported
 --> app.bx:1:9
  |
1 | fn f(r: http.Request) {
  |         ^^^^^^^^^^^^
  = help: add `import http` at the top of the file
```

### unknown type `int`

```binx
fn f(x: int) {
}

fn main() {
}
```

```text
error: unknown type `int`
 --> app.bx:1:9
  |
1 | fn f(x: int) {
  |         ^^^
  = help: did you mean `Int`?
```

### unknown type `bool`

```binx
fn f(x: bool) {
}

fn main() {
}
```

```text
error: unknown type `bool`
 --> app.bx:1:9
  |
1 | fn f(x: bool) {
  |         ^^^^
  = help: did you mean `Bool`?
```

### unknown type `string`

```binx
fn f(x: string) {
}

fn main() {
}
```

```text
error: unknown type `string`
 --> app.bx:1:9
  |
1 | fn f(x: string) {
  |         ^^^^^^
  = help: did you mean `String`?
```

### unknown type `array`

```binx
fn f(x: array) {
}

fn main() {
}
```

```text
error: unknown type `array`
 --> app.bx:1:9
  |
1 | fn f(x: array) {
  |         ^^^^^
  = help: did you mean `List[...]`?
```

### unknown type `Thing`

```binx
fn f(x: Thing) {
}

fn main() {
}
```

```text
error: unknown type `Thing`
 --> app.bx:1:9
  |
1 | fn f(x: Thing) {
  |         ^^^^^
  = help: built-in types are Int, Bool, String and List[T]; declare your own with `type`
```

### parameter `a` is declared twice

```binx
fn f(a: Int, a: Int) {
}

fn main() {
}
```

```text
error: parameter `a` is declared twice
 --> app.bx:1:14
  |
1 | fn f(a: Int, a: Int) {
  |              ^
  = help: give each parameter its own name
```

### `f` must return Int, but its body can finish without a value

```binx
fn f(n: Int) -> Int {
  if n > 0 {
    1
  }
}

fn main() {
  print(f(1))
}
```

```text
error: `f` must return Int, but its body can finish without a value
 --> app.bx:2:3
  |
2 |   if n > 0 {
  |   ^^^^^^^^^^
  = help: the last expression of a function is its result; every `if` used as a result needs an `else`
```

### `Bytes` is a built-in type

```binx
type Bytes {
  n: Int
}

fn main() {
  print("hi")
}
```

```text
error: `Bytes` is a built-in type
 --> app.bx:1:6
  |
1 | type Bytes {
  |      ^^^^^
  = help: built-in types (Int, Float, Decimal, Bool, String, Bytes, List, Map, Channel, Received, Process, Json, Error) keep their names: pick another name for your type
```

### `Map` is a built-in type

```binx
type Map[K, V] {
  keys: List[K]
  values: List[V]
}

fn main() {
  print("hi")
}
```

```text
error: `Map` is a built-in type
 --> app.bx:1:6
  |
1 | type Map[K, V] {
  |      ^^^
  = help: built-in types (Int, Float, Decimal, Bool, String, Bytes, List, Map, Channel, Received, Process, Json, Error) keep their names: pick another name for your type
```

### `Process` is a built-in type

```binx
enum Process {
  Brewing
  Served
}

fn main() {
  print("hi")
}
```

```text
error: `Process` is a built-in type
 --> app.bx:1:6
  |
1 | enum Process {
  |      ^^^^^^^
  = help: built-in types (Int, Float, Decimal, Bool, String, Bytes, List, Map, Channel, Received, Process, Json, Error) keep their names: pick another name for your type
```

### there is no setting `@fast`

```binx
@fast
fn add(a: Int, b: Int) -> Int {
  a + b
}

fn main() {
  print(add(1, 2))
}
```

```text
error: there is no setting `@fast`
 --> app.bx:1:2
  |
1 | @fast
  |  ^^^^
  = help: the settings are `@inline`, `@noinline`, `@cold`, `@ignorable` (a call may ignore the answer), `@endless` (its `while true` is the work a critical program does until it stops), `@checked` (every check on, whatever the profile), `@unchecked` (or `@unchecked(overflow)`, `@unchecked(bounds)`), `@sql(text)`, `@html(text)` and `@code(text)` (a parameter that takes only text the program wrote), `@trusted` (its answer counts as such text), and `@fills(blocks)` and `@values(params, postgres)` for a database driver
```

### `@unchecked` doesn't know `speed`

```binx
@unchecked(speed)
fn add(a: Int, b: Int) -> Int {
  a + b
}

fn main() {
  print(add(1, 2))
}
```

```text
error: `@unchecked` doesn't know `speed`
 --> app.bx:1:12
  |
1 | @unchecked(speed)
  |            ^^^^^
  = help: `@unchecked` can turn off `overflow` (integer overflow checks) or `bounds` (index checks): `@unchecked(overflow)`
```

### `@inline` doesn't know `always`

```binx
@inline(always)
fn add(a: Int, b: Int) -> Int {
  a + b
}

fn main() {
  print(add(1, 2))
}
```

```text
error: `@inline` doesn't know `always`
 --> app.bx:1:9
  |
1 | @inline(always)
  |         ^^^^^^
  = help: `@inline` takes nothing in parentheses: write just `@inline`
```

### `@unchecked` is written twice

```binx
@unchecked(overflow)
@unchecked(bounds)
fn add(a: Int, b: Int) -> Int {
  a + b
}

fn main() {
  print(add(1, 2))
}
```

```text
error: `@unchecked` is written twice
 --> app.bx:2:2
  |
2 | @unchecked(bounds)
  |  ^^^^^^^^^
  = help: write each setting once; `@unchecked(overflow, bounds)` turns off both checks
```

### `@inline` and `@noinline` contradict each other

```binx
@noinline
@inline
fn add(a: Int, b: Int) -> Int {
  a + b
}

fn main() {
  print(add(1, 2))
}
```

```text
error: `@inline` and `@noinline` contradict each other
 --> app.bx:2:2
  |
2 | @inline
  |  ^^^^^^
  = help: keep one of them
```

### `@checked` and `@unchecked` contradict each other

```binx
@unchecked(overflow)
@checked
fn add(a: Int, b: Int) -> Int {
  a + b
}

fn main() {
  print(add(1, 2))
}
```

```text
error: `@checked` and `@unchecked` contradict each other
 --> app.bx:2:2
  |
2 | @checked
  |  ^^^^^^^
  = help: keep one of them: `@checked` keeps every check on in this function, whatever the profile
```

### `@checked` doesn't know `overflow`

```binx
@checked(overflow)
fn add(a: Int, b: Int) -> Int {
  a + b
}

fn main() {
  print(add(1, 2))
}
```

```text
error: `@checked` doesn't know `overflow`
 --> app.bx:1:10
  |
1 | @checked(overflow)
  |          ^^^^^^^^
  = help: `@checked` takes nothing in parentheses: write just `@checked`
```

### a setting like `@inline` goes right before a function, but this is `type`

```binx
@inline
type Point {
  x: Int
}

fn main() {
  print("hi")
}
```

```text
error: a setting like `@inline` goes right before a function, but this is `type`
 --> app.bx:2:1
  |
2 | type Point {
  | ^^^^
  = help: write it on the line above `fn`, like `@inline` then `fn add(a: Int, b: Int) -> Int {`
```

### `select` is a reserved word in edition 2027

```binx
fn main() {
  let select = 1
  print(select)
}
```

```text
error: `select` is a reserved word in edition 2027
 --> app.bx:2:7
  |
2 |   let select = 1
  |       ^^^^^^
  = help: `select` waits for the first of several channels: `select { job = jobs.receive() -> ... }`; as a name, call it for example `select_` (`binx upgrade --fix` renames it everywhere)
error: `select` is a reserved word in edition 2027
 --> app.bx:3:9
  |
3 |   print(select)
  |         ^^^^^^
  = help: `select` waits for the first of several channels: `select { job = jobs.receive() -> ... }`; as a name, call it for example `select_` (`binx upgrade --fix` renames it everywhere)

2 names use a word reserved in edition 2027: `binx upgrade --fix` renames them
```

### `unsafe` is a reserved word in edition 2027

```binx
fn copy(unsafe: Int) -> Int {
  unsafe
}

fn main() {
  print(copy(1))
}
```

```text
error: `unsafe` is a reserved word in edition 2027
 --> app.bx:1:9
  |
1 | fn copy(unsafe: Int) -> Int {
  |         ^^^^^^
  = help: edition 2027 keeps `unsafe` for a feature to come (direct memory access for hardware); rename it, for example to `unsafe_` (`binx upgrade --fix` renames it everywhere)
error: `unsafe` is a reserved word in edition 2027
 --> app.bx:2:3
  |
2 |   unsafe
  |   ^^^^^^
  = help: edition 2027 keeps `unsafe` for a feature to come (direct memory access for hardware); rename it, for example to `unsafe_` (`binx upgrade --fix` renames it everywhere)

2 names use a word reserved in edition 2027: `binx upgrade --fix` renames them
```

### `trait` is a reserved word in edition 2027

```binx
type trait {
  name: String
}

fn main() {
}
```

```text
error: `trait` is a reserved word in edition 2027
 --> app.bx:1:6
  |
1 | type trait {
  |      ^^^^^
  = help: `trait` is `interface` in BinX: `interface Priced { fn price(self) -> Int }`; as a name, call it for example `trait_` (`binx upgrade --fix` renames it everywhere)

1 name uses a word reserved in edition 2027: `binx upgrade --fix` renames it
```

### type `City` is defined twice

```binx
type City {
  name: String
}

type City {
  code: String
}

fn main() {}
```

```text
error: type `City` is defined twice
 --> app.bx:5:6
  |
5 | type City {
  |      ^^^^
  = help: rename one of them, or put all the fields in one `type City { ... }`
```

### field `name` is declared twice

```binx
type City {
  name: String
  name: String
}

fn main() {}
```

```text
error: field `name` is declared twice
 --> app.bx:3:3
  |
3 |   name: String
  |   ^^^^
  = help: remove one of them, or give it another name
```

### parameter `n` is declared twice

```binx
fn add(n: Int, n: Int) -> Int {
  n
}

fn main() {
  print(add(1, 2))
}
```

```text
error: parameter `n` is declared twice
 --> app.bx:1:16
  |
1 | fn add(n: Int, n: Int) -> Int {
  |                ^
  = help: give each parameter its own name
```

### BinX has no `class`

```binx
class City {
  name: String
}
```

```text
error: BinX has no `class`
 --> app.bx:1:1
  |
1 | class City {
  | ^^^^^
  = help: declare the data and its methods with `type`: `type City { name: String }`, with methods inside: `fn describe(self) -> String { ... }`, called as `x.describe()`
```

### BinX has no `function`

```binx
function total(n) {
  return n
}
```

```text
error: BinX has no `function`
 --> app.bx:1:1
  |
1 | function total(n) {
  | ^^^^^^^^
  = help: functions start with `fn`: `fn total(...) {`
```

### `panic` is a built-in function and cannot be redefined

```binx
fn panic(m: String) {
  print(m)
}

fn main() {
}
```

```text
error: `panic` is a built-in function and cannot be redefined
 --> app.bx:1:4
  |
1 | fn panic(m: String) {
  |    ^^^^^
  = help: pick another name, like `my_panic`
```

### `assert_eq` is a built-in function and cannot be redefined

```binx
fn assert_eq(a: Int, b: Int) {
  print(a == b)
}

fn main() {
}
```

```text
error: `assert_eq` is a built-in function and cannot be redefined
 --> app.bx:1:4
  |
1 | fn assert_eq(a: Int, b: Int) {
  |    ^^^^^^^^^
  = help: pick another name, like `my_assert_eq`
```

### functions with more than 8 parameters are not supported yet

```binx
fn address(street: String, number: Int, unit: Int, city: String, province: String, postal: String, country: String, floor: Int, door: String) -> String {
  "{number} {street}, {city}"
}

fn main() {
}
```

```text
error: functions with more than 8 parameters are not supported yet
 --> app.bx:1:4
  |
1 | fn address(street: String, number: Int, unit: Int, city: String, province: String, postal: String, country: String, floor: Int, door: String) -> String {
  |    ^^^^^^^
  = help: group related values into a type (`type Options { ... }`) and pass one value of it
```

### a function that uses a value from around it has at most 7 parameters

```binx
fn ask(price: fn(Int, Int, Int, Int, Int, Int, Int, Int) -> Int) -> Int {
  price(1, 2, 3, 4, 5, 6, 7, 8)
}

fn main() {
  let tip = 5
  print(ask(fn(a, b, c, d, e, f, g, h) => a + b + c + d + e + f + g + h + tip))
}
```

```text
error: a function that uses a value from around it has at most 7 parameters
 --> app.bx:7:13
  |
7 |   print(ask(fn(a, b, c, d, e, f, g, h) => a + b + c + d + e + f + g + h + tip))
  |             ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^
  = help: what it uses takes the place of the eighth: group related parameters into a type (`type Options { ... }`) and pass one value of it
```

### the default of `Order.cents` must be Int, but it's String

```binx
type Order {
  city: String = "Montreal"
  cents: Int = "free"
}

fn main() {
  print(Order().cents)
}
```

```text
error: the default of `Order.cents` must be Int, but it's String
 --> app.bx:3:16
  |
3 |   cents: Int = "free"
  |                ^^^^^^
  = help: give it a value of type Int
```

### a field's default must be a fixed value, and calling `today` isn't

```binx
fn today() -> String {
  "2027-01-01"
}

type Order {
  day: String = today()
}

fn main() {
  print(Order().day)
}
```

```text
error: a field's default must be a fixed value, and calling `today` isn't
 --> app.bx:6:17
  |
6 |   day: String = today()
  |                 ^^^^^^^
  = help: a default is a literal, a constant, `none`, a list or map of them, an enum case, or a type built from them: the same every time. For a value worked out each time, write a function that builds the type
```

### `Order` needs a value for `city`

```binx
type Order {
  city: String
  cents: Int = 0
}

fn main() {
  print(Order(cents: 1200).city)
}
```

```text
error: `Order` needs a value for `city`
 --> app.bx:7:9
  |
7 |   print(Order(cents: 1200).city)
  |         ^^^^^^^^^^^^^^^^^^
  = help: add `city: ...`, or give it a default in the type: `city: Type = value`
```

### `Order` has 3 field(s), but 1 value(s) were given

```binx
type Order {
  city: String
  cents: Int = 0
  note: String
}

fn main() {
  print(Order("Laval").city)
}
```

```text
error: `Order` has 3 field(s), but 1 value(s) were given
 --> app.bx:8:9
  |
8 |   print(Order("Laval").city)
  |         ^^^^^^^^^^^^^^
  = help: give every field a value: Order(city: ..., cents: ..., note: ...); fields with a default can be left out: the last ones, or any when the others are named
```

### a field's default must be a fixed value, and `city` isn't

```binx
fn main() {
  let city = "Laval"
  print(city)
}

type Order {
  place: String = city
}
```

```text
error: a field's default must be a fixed value, and `city` isn't
 --> app.bx:7:19
  |
7 |   place: String = city
  |                   ^^^^
  = help: a default is a literal, a constant, `none`, a list or map of them, an enum case, or a type built from them: the same every time. For a value worked out each time, write a function that builds the type
```

### a field's default must be a fixed value, and calling `time.now` isn't

```binx
import time

type Order {
  made: time.Time = time.now()
}

fn main() {
  print(Order().made.year())
}
```

```text
error: a field's default must be a fixed value, and calling `time.now` isn't
 --> app.bx:4:21
  |
4 |   made: time.Time = time.now()
  |                     ^^^^^^^^^^
  = help: a default is a literal, a constant, `none`, a list or map of them, an enum case, or a type built from them: the same every time. For a value worked out each time, write a function that builds the type
```

### a field's default must be a fixed value, and `math.PI2` isn't

```binx
import math

type Circle {
  turn: Float = math.PI2
}

fn main() {
  print(Circle().turn)
}
```

```text
error: a field's default must be a fixed value, and `math.PI2` isn't
 --> app.bx:4:17
  |
4 |   turn: Float = math.PI2
  |                 ^^^^^^^^
  = help: a default is a literal, a constant, `none`, a list or map of them, an enum case, or a type built from them: the same every time. For a value worked out each time, write a function that builds the type
```

### a field's default must be a fixed value, and this isn't

```binx
type Order {
  cents: Int = if true { 1 } else { 2 }
}

fn main() {
  print(Order().cents)
}
```

```text
error: a field's default must be a fixed value, and this isn't
 --> app.bx:2:16
  |
2 |   cents: Int = if true { 1 } else { 2 }
  |                ^^^^^^^^^^^^^^^^^^^^^^^^
  = help: a default is a literal, a constant, `none`, a list or map of them, an enum case, or a type built from them: the same every time. For a value worked out each time, write a function that builds the type
```

### `assert_eq` cannot compare Int? and String

```binx
fn main() {
  let xs = [5]
  assert_eq(xs.first(), "5")
}
```

```text
error: `assert_eq` cannot compare Int? and String
 --> app.bx:3:3
  |
3 |   assert_eq(xs.first(), "5")
  |   ^^^^^^^^^^^^^^^^^^^^^^^^^^
  = help: only values of the same type can be compared; `"1" == 1` is always an error in BinX
```

### `assert_eq` cannot compare none and none

```binx
fn main() {
  assert_eq(none, none)
}
```

```text
error: `assert_eq` cannot compare none and none
 --> app.bx:2:3
  |
2 |   assert_eq(none, none)
  |   ^^^^^^^^^^^^^^^^^^^^^
  = help: both sides are `none`, and nothing says what they would hold: compare with a value that has a type
```

### `A` is already a case of `E`

```binx
enum E {
  A
  B
}
let A = 1
fn main() {
  let e = E.all()[0]
  match e {
    A -> print("case")
    B -> print("b")
  }
  print(A)
}
```

```text
error: `A` is already a case of `E`
 --> app.bx:5:5
  |
5 | let A = 1
  |     ^
  = help: each name means one thing in a file: rename the constant (constants are usually written in capitals, like `MAX_LINES`)
```

### there's no constant or case `Lo` here

```binx
enum Level {
  Low
  High
}

type Order {
  level: Level = Lo
}

fn main() {
  print(Order().level == High)
}
```

```text
error: there's no constant or case `Lo` here
 --> app.bx:7:18
  |
7 |   level: Level = Lo
  |                  ^^
  = help: did you mean `Low`?
```

## enum_texts

### `Paid` and `Done` have the same text, "paid"

```binx
enum Status {
  Paid = "paid"
  Done = "paid"
}

fn main() {
}
```

```text
error: `Paid` and `Done` have the same text, "paid"
 --> app.bx:3:10
  |
3 |   Done = "paid"
  |          ^^^^^^
  = help: each case needs its own, or a text could mean either of them; without `= "..."`, a case's text is its name
```

### `Paid` and `Done` have the same text, "Done"

```binx
enum Status {
  Paid = "Done"
  Done
}

fn main() {
}
```

```text
error: `Paid` and `Done` have the same text, "Done"
 --> app.bx:3:3
  |
3 |   Done
  |   ^^^^
  = help: each case needs its own, or a text could mean either of them; without `= "..."`, a case's text is its name
```

### `Visa` has fields, so it can't have a text

```binx
enum Card {
  Visa(last: String) = "visa"
  Cash
}

fn main() {
}
```

```text
error: `Visa` has fields, so it can't have a text
 --> app.bx:2:24
  |
2 |   Visa(last: String) = "visa"
  |                        ^^^^^^
  = help: a text says which case it is, and the values of the fields would be lost: take the `= ...` out
```

### the text of `High` must be a plain text

```binx
enum Level {
  Low = "1"
  High = 2
}

fn main() {
}
```

```text
error: the text of `High` must be a plain text
 --> app.bx:3:10
  |
3 |   High = 2
  |          ^
  = help: write the number in quotes, `High = "2"`: a case is always a text outside the program
```

### the text of `High` must be a plain text

```binx
enum Level {
  Low = "1"
  High = "2" + "3"
}

fn main() {
}
```

```text
error: the text of `High` must be a plain text
 --> app.bx:3:10
  |
3 |   High = "2" + "3"
  |          ^^^
  = help: write the text itself in quotes, like `High = "high"`: no `{...}`, no constant, no calculation
```

### the text of `Low` must be a plain text

```binx
let ONE = "1"

enum Level {
  Low = ONE
  High
}

fn main() {
}
```

```text
error: the text of `Low` must be a plain text
 --> app.bx:4:9
  |
4 |   Low = ONE
  |         ^^^
  = help: write the text itself in quotes, like `Low = "low"`: no `{...}`, no constant, no calculation
```

### the text of `Low` must be a plain text

```binx
enum Level {
  Low = "{1}"
  High
}

fn main() {
}
```

```text
error: the text of `Low` must be a plain text
 --> app.bx:2:9
  |
2 |   Low = "{1}"
  |         ^^^^^
  = help: write the text itself in quotes, like `Low = "low"`: no `{...}`, no constant, no calculation
```

### cannot put Card into a string

```binx
enum Card {
  Visa(last: String)
  Cash = "cash"
}

fn main() {
  print("{Cash}")
}
```

```text
error: cannot put Card into a string
 --> app.bx:7:11
  |
7 |   print("{Cash}")
  |           ^^^^
  = help: only an enum whose cases all have no fields has a text, and `Visa` of `Card` has some: write a `match` that says what each case is
```

### a Card can't be printed directly

```binx
enum Card {
  Visa(last: String)
  Cash = "cash"
}

fn main() {
  print(Cash)
}
```

```text
error: a Card can't be printed directly
 --> app.bx:7:9
  |
7 |   print(Cash)
  |         ^^^^
  = help: only an enum whose cases all have no fields has a text, and `Visa` of `Card` has some: write a `match` that says what each case is; to look at it while debugging: `dump(Cash)`
```

### Card has no method `text`

```binx
enum Card {
  Visa(last: String)
  Cash = "cash"
}

fn main() {
  print(Cash.text())
}
```

```text
error: Card has no method `text`
 --> app.bx:7:14
  |
7 |   print(Cash.text())
  |              ^^^^
  = help: only an enum whose cases all have no fields has a text, and `Visa` of `Card` has some: write a `match` that says what each case is
```

### the type `Card` has no function `all`

```binx
enum Card {
  Visa(last: String)
  Cash = "cash"
}

fn main() {
  print("{Card.all().len()}")
}
```

```text
error: the type `Card` has no function `all`
 --> app.bx:7:16
  |
7 |   print("{Card.all().len()}")
  |                ^^^
  = help: only an enum whose cases all have no fields has `from` and `all`, and `Visa` of `Card` has some: write a `match` that says what each case is
```

### the type `Card` has no function `from`

```binx
enum Card {
  Visa(last: String)
  Cash = "cash"
}

fn main() -> ! {
  let card = Card.from("cash")
  dump(card)
}
```

```text
error: the type `Card` has no function `from`
 --> app.bx:7:19
  |
7 |   let card = Card.from("cash")
  |                   ^^^^
  = help: only an enum whose cases all have no fields has `from` and `all`, and `Visa` of `Card` has some: write a `match` that says what each case is
```

### argument 1 of `show` must be String, but this is Status

```binx
enum Status {
  Pending = "pending"
  Paid = "paid"
}

fn show(text: String) {
  print(text)
}

fn main() {
  let status = Paid
  show(status)
}
```

```text
error: argument 1 of `show` must be String, but this is Status
  --> app.bx:12:8
   |
12 |   show(status)
   |        ^^^^^^
   = help: its text is `status.text()`
```

### argument 1 of `show` must be Status, but this is String

```binx
enum Status {
  Pending = "pending"
  Paid = "paid"
}

fn show(status: Status) {
  print(status)
}

fn main() {
  let text = "paid"
  show(text)
}
```

```text
error: argument 1 of `show` must be Status, but this is String
  --> app.bx:12:8
   |
12 |   show(text)
   |        ^^^^
   = help: read it from the text: `Status.from(text)`, which fails with any text that isn't one of its own
```

### "payd" isn't a Status

```binx
enum Status {
  Pending = "pending"
  Paid = "paid"
}

fn show(status: Status) {
  print(status)
}

fn main() {
  show("payd")
}
```

```text
error: "payd" isn't a Status
  --> app.bx:11:8
   |
11 |   show("payd")
   |        ^^^^^^
   = help: did you mean "paid"?
```

### "lost" isn't a Status

```binx
enum Status {
  Pending = "pending"
  Paid = "paid"
}

fn main() {
  print("{Paid == "lost"}")
}
```

```text
error: "lost" isn't a Status
 --> app.bx:7:19
  |
7 |   print("{Paid == "lost"}")
  |                   ^^^^^^
  = help: it can be "pending", "paid"
```

### "lost" isn't a Status

```binx
enum Status {
  Pending = "pending"
  Paid = "paid"
}

fn main() {
  let all: List[Status] = ["paid", "lost"]
  print("{all.len()}")
}
```

```text
error: "lost" isn't a Status
 --> app.bx:7:36
  |
7 |   let all: List[Status] = ["paid", "lost"]
  |                                    ^^^^^^
  = help: it can be "pending", "paid"
```

### "lost" isn't a Status

```binx
enum Status {
  Pending = "pending"
  Paid = "paid"
}

fn main() {
  let last: Status? = "lost"
  print("{last ?? Paid}")
}
```

```text
error: "lost" isn't a Status
 --> app.bx:7:23
  |
7 |   let last: Status? = "lost"
  |                       ^^^^^^
  = help: it can be "pending", "paid"
```

### "lost" isn't a Status

```binx
enum Status {
  Pending = "pending"
  Paid = "paid"
}

fn main() {
  match Status.all()[0] {
    "paid" -> print("thanks")
    "lost" -> print("sorry")
    _ -> print("soon")
  }
}
```

```text
error: "lost" isn't a Status
 --> app.bx:9:5
  |
9 |     "lost" -> print("sorry")
  |     ^^^^^^
  = help: it can be "pending", "paid"
```

### this `match` does not handle every possible value

```binx
enum Status {
  Pending = "pending"
  Paid = "paid"
}

fn main() {
  match Status.all()[0] {
    "pending" -> print("soon")
  }
}
```

```text
error: this `match` does not handle every possible value
 --> app.bx:7:3
  |
7 |   match Status.all()[0] {
  |   ^^^^^^^^^^^^^^^^^^^^^^^
  = help: add the missing case(s): "paid", or `_ -> ...` for every other case
```

### this arm never runs

```binx
enum Status {
  Pending = "pending"
  Paid = "paid"
}

fn main() {
  match Status.all()[0] {
    "paid" -> print("thanks")
    Paid -> print("again")
    _ -> print("soon")
  }
}
```

```text
error: this arm never runs
 --> app.bx:9:5
  |
9 |     Paid -> print("again")
  |     ^^^^
  = help: another `Paid` is above it, and the first arm that fits is the one that runs: remove one of them, or join the two with an `if`
```

### "shift" isn't a Key

```binx
enum Key {
  A = "a"
  B = "b"
  C = "c"
  D = "d"
  E = "e"
  F = "f"
  G = "g"
  H = "h"
  I = "i"
  J = "j"
  K = "k"
  L = "l"
  M = "m"
  N = "n"
}

fn main() {
  let key: Key = "shift"
  print(key)
}
```

```text
error: "shift" isn't a Key
  --> app.bx:19:18
   |
19 |   let key: Key = "shift"
   |                  ^^^^^^^
   = help: it can be "a", "b", "c", "d", "e", "f", "g", "h", "i", "j", "k", "l" and 2 more
```

### this pattern cannot match a value of type Card

```binx
enum Card {
  Visa(last: String)
  Cash
}

fn main() {
  match Visa("1234") {
    "Cash" -> print("cash")
    _ -> print("card")
  }
}
```

```text
error: this pattern cannot match a value of type Card
 --> app.bx:8:5
  |
8 |     "Cash" -> print("cash")
  |     ^^^^^^
  = help: it's one of its cases, by name: Visa, Cash
```

### `==` cannot be used with String and Status

```binx
enum Status {
  Pending = "pending"
  Paid = "paid"
}

fn main() {
  let status = Paid
  let text = "paid"
  print("{text == status}")
}
```

```text
error: `==` cannot be used with String and Status
 --> app.bx:9:11
  |
9 |   print("{text == status}")
  |           ^^^^^^^^^^^^^^
  = help: compare its text: `status.text()`
```

### `==` cannot be used with Card and String

```binx
enum Card {
  Visa(last: String)
  Cash = "cash"
}

fn main() {
  print("{Cash == "cash"}")
}
```

```text
error: `==` cannot be used with Card and String
 --> app.bx:7:11
  |
7 |   print("{Cash == "cash"}")
  |           ^^^^^^^^^^^^^^
  = help: an enum is compared with one of its cases, or read with `match`
```

### a Map key can't be Status

```binx
enum Status {
  Pending = "pending"
  Paid = "paid"
}

fn main() {
  let counts: Map[Status, Int] = {}
  print("{counts.len()}")
}
```

```text
error: a Map key can't be Status
 --> app.bx:7:19
  |
7 |   let counts: Map[Status, Int] = {}
  |                   ^^^^^^
  = help: Map keys are Int or String: use the enum's text, `Map[String, Int]`, and `m[status.text()]`
```

### a Map key can't be Status

```binx
enum Status {
  Pending = "pending"
  Paid = "paid"
}

fn main() {
  let counts = {Paid: 1}
  print("{counts.len()}")
}
```

```text
error: a Map key can't be Status
 --> app.bx:7:17
  |
7 |   let counts = {Paid: 1}
  |                 ^^^^
  = help: Map keys are Int or String: use the enum's text, like `Paid.text()`
```

### Status has no method `txt`

```binx
enum Status {
  Pending = "pending"
  Paid = "paid"
}

fn main() {
  print(Paid.txt())
}
```

```text
error: Status has no method `txt`
 --> app.bx:7:14
  |
7 |   print(Paid.txt())
  |              ^^^
  = help: did you mean `text`?
```

### the type `Status` has no function `form`

```binx
enum Status {
  Pending = "pending"
  Paid = "paid"
}

fn main() -> ! {
  let status = Status.form("paid")
  print(status)
}
```

```text
error: the type `Status` has no function `form`
 --> app.bx:7:23
  |
7 |   let status = Status.form("paid")
  |                       ^^^^
  = help: did you mean `Status.from`?
```

### `Level.all` is private to `Level`

```binx
enum Level {
  Low
  High

  private fn all() -> List[Level] {
    [High]
  }

  fn first() -> Level {
    Level.all()[0]
  }
}

fn main() {
  print("{Level.first()} {Level.all().len()}")
}
```

```text
error: `Level.all` is private to `Level`
  --> app.bx:15:33
   |
15 |   print("{Level.first()} {Level.all().len()}")
   |                                 ^^^
   = help: only the functions and methods of `Level` can call it
```

## enums

### this `match` does not handle every possible value

```binx
enum Shape {
  Circle(radius: Float)
  Square(side: Float)
  Empty
}

fn main() {
  match Circle(1.0) {
    Circle(r) -> print("{r}")
  }
}
```

```text
error: this `match` does not handle every possible value
 --> app.bx:8:3
  |
8 |   match Circle(1.0) {
  |   ^^^^^^^^^^^^^^^^^^^
  = help: add the missing case(s): Square(side), Empty, or `_ -> ...` for every other case
```

### `Circel` is not a case of `Shape`

```binx
enum Shape {
  Circle(radius: Float)
  Empty
}

fn main() {
  match Empty {
    Circel(r) -> print("{r}")
    _ -> {}
  }
}
```

```text
error: `Circel` is not a case of `Shape`
 --> app.bx:8:5
  |
8 |     Circel(r) -> print("{r}")
  |     ^^^^^^^^^
  = help: did you mean `Circle`?
```

### `Circle` has 1 field(s), but the pattern names 2

```binx
enum Shape {
  Circle(radius: Float)
  Empty
}

fn main() {
  match Empty {
    Circle(r, x) -> print("{r} {x}")
    _ -> {}
  }
}
```

```text
error: `Circle` has 1 field(s), but the pattern names 2
 --> app.bx:8:5
  |
8 |     Circle(r, x) -> print("{r} {x}")
  |     ^^^^^^^^^^^^
  = help: name each field in order, like `Circle(radius)`, using `_` for ones you don't need, or write just `Circle` to match without them
```

### `Circle` needs a value for its fields

```binx
enum Shape {
  Circle(radius: Float)
  Empty
}

fn main() {
  let s = Circle
  dump(s)
}
```

```text
error: `Circle` needs a value for its fields
 --> app.bx:7:11
  |
7 |   let s = Circle
  |           ^^^^^^
  = help: write Circle(radius: ...)
```

### `Shape` is an enum: create one of its cases

```binx
enum Shape {
  Circle(radius: Float)
  Empty
}

fn main() {
  let s = Shape(1.0)
  dump(s)
}
```

```text
error: `Shape` is an enum: create one of its cases
 --> app.bx:7:11
  |
7 |   let s = Shape(1.0)
  |           ^^^^^
  = help: its cases are: Circle, Empty
```

### `Circle` cannot match a value of type Int

```binx
enum Shape {
  Circle(radius: Float)
  Empty
}

fn main() {
  match 3 {
    Circle(r) -> print("{r}")
    _ -> {}
  }
}
```

```text
error: `Circle` cannot match a value of type Int
 --> app.bx:8:5
  |
8 |     Circle(r) -> print("{r}")
  |     ^^^^^^^^^
  = help: a name followed by its fields, like `Circle(r)`, matches a case of an enum; for other values use a number, a string, true, false, some(x), none or _
```

### `Circle` is a case of `Shape`, not a type

```binx
enum Shape {
  Circle(radius: Float)
  Empty
}

fn area(s: Circle) -> Float {
  0.0
}

fn main() {
  print(area(Empty))
}
```

```text
error: `Circle` is a case of `Shape`, not a type
 --> app.bx:6:12
  |
6 | fn area(s: Circle) -> Float {
  |            ^^^^^^
  = help: use the enum's name, `Shape`
```

### enum Shape cannot be converted to JSON

```binx
import json

enum Shape {
  Circle(radius: Float)
  Empty
}

fn main() {
  print(json.encode(Empty))
}
```

```text
error: enum Shape cannot be converted to JSON
 --> app.bx:9:21
  |
9 |   print(json.encode(Empty))
  |                     ^^^^^
  = help: an enum goes to and from JSON as the text of its case, so only when none of its cases has fields: convert this one to a type with fields first, using `match`
```

### `Light` has no cases

```binx
enum Light {
}

fn main() {
}
```

```text
error: `Light` has no cases
 --> app.bx:1:6
  |
1 | enum Light {
  |      ^^^^^
  = help: list its cases between the braces, one per line, like `Circle(radius: Float)`
```

### `Circle` is already the name of a type or a case

```binx
enum Shape {
  Circle(radius: Float)
}

type Circle {
  x: Int
}

fn main() {
}
```

```text
error: `Circle` is already the name of a type or a case
 --> app.bx:2:3
  |
2 |   Circle(radius: Float)
  |   ^^^^^^
  = help: cases share one set of names with types in a file: rename this case
```

### every case of `Chain` needs a `Chain` value, so none could ever be created

```binx
enum Chain {
  Link(next: Chain)
}

fn main() {
}
```

```text
error: every case of `Chain` needs a `Chain` value, so none could ever be created
 --> app.bx:1:6
  |
1 | enum Chain {
  |      ^^^^^
  = help: give the enum a case without one, like `End`, or make the field optional (like `next: Chain?`) or a list
```

### every case of `Route` needs a `Route` value, so none could ever be created

```binx
enum Route {
  Hop(stop: Stop)
}

type Stop {
  city: String
  next: Route
}

fn main() {
}
```

```text
error: every case of `Route` needs a `Route` value, so none could ever be created
 --> app.bx:1:6
  |
1 | enum Route {
  |      ^^^^^
  = help: give the enum a case without one, like `End`, or make the field optional (like `next: Chain?`) or a list
```

### `Waiting` here would be a new variable that takes every value, not the case `Waiting`

```binx
enum Status {
  Waiting
  Sent
}

enum Event {
  Moved(to: Status)
  Closed
}

fn main() {
  let e = Moved(Sent)
  match e {
    Moved(Waiting) -> print("soon")
    _ -> print("on its way")
  }
}
```

```text
error: `Waiting` here would be a new variable that takes every value, not the case `Waiting`
  --> app.bx:14:5
   |
14 |     Moved(Waiting) -> print("soon")
   |     ^^^^^^^^^^^^^^
   = help: give the value a name and look at it inside: `x -> match x { Waiting -> ...  _ -> ... }`
```

### `NotFound` here would be a new variable that takes every value, not the case `NotFound`

```binx
enum Step {
  Done
  Stopped(why: Error)
}

fn show(s: Step) {
  match s {
    Stopped(NotFound) -> print("nothing there")
    _ -> print("done")
  }
}

fn main() {
  show(Done)
}
```

```text
error: `NotFound` here would be a new variable that takes every value, not the case `NotFound`
 --> app.bx:8:5
  |
8 |     Stopped(NotFound) -> print("nothing there")
  |     ^^^^^^^^^^^^^^^^^
  = help: give the error a name and look at its kind inside: `e -> match e.kind { NotFound -> ...  _ -> ... }`
```

### `some(...)` always holds a value: there's no optional in it

```binx
fn main() {
  let city: String? = "Laval"
  match city {
    some(none) -> print("no city")
    some(c) -> print(c)
    none -> print("nothing")
  }
}
```

```text
error: `some(...)` always holds a value: there's no optional in it
 --> app.bx:4:10
  |
4 |     some(none) -> print("no city")
  |          ^^^^
  = help: `none -> ...`, an arm of its own, is for when there's no value
```

### this arm never runs

```binx
fn main() {
  let city: String? = "Laval"
  match city {
    some(c) -> print(c)
    none -> print("no city")
    some(c) -> print("to {c}")
  }
}
```

```text
error: this arm never runs
 --> app.bx:6:5
  |
6 |     some(c) -> print("to {c}")
  |     ^^^^^^^
  = help: another `some(...)` is above it, and the first arm that fits is the one that runs: remove one of them, or join the two with an `if`
```

### this arm never runs

```binx
fn main() {
  match 3 {
    1 -> print("one")
    _ -> print("many")
    2 -> print("two")
  }
}
```

```text
error: this arm never runs
 --> app.bx:5:5
  |
5 |     2 -> print("two")
  |     ^
  = help: `_`, which takes every value, is above it, and the first arm that fits is the one that runs: remove one of them, or join the two with an `if`
```

### this arm never runs

```binx
fn main() {
  match "Laval" {
    "Laval" -> print("north")
    "Laval" -> print("again")
    _ -> print("elsewhere")
  }
}
```

```text
error: this arm never runs
 --> app.bx:4:5
  |
4 |     "Laval" -> print("again")
  |     ^^^^^^^
  = help: the same value is above it, and the first arm that fits is the one that runs: remove one of them, or join the two with an `if`
```

### `other` is not a pattern

```binx
enum Pay {
  Cash
  Card(last: String)
}

fn main() {
  let p = Cash
  match p {
    Cash -> print("cash")
    other -> print("{other}")
  }
}
```

```text
error: `other` is not a pattern
  --> app.bx:10:5
   |
10 |     other -> print("{other}")
   |     ^^^^^
   = help: everything else is `_ -> ...`, and the value itself is still `p`
```

### `n` is not a pattern

```binx
fn main() {
  match 2 + 3 {
    1 -> print("one")
    n -> print("{n}")
  }
}
```

```text
error: `n` is not a pattern
 --> app.bx:4:5
  |
4 |     n -> print("{n}")
  |     ^
  = help: everything else is `_ -> ...`; to use the value there, keep it first: `let n = ...`
```

### a `match` names a case without `shop.`

```binx
import shop

fn name(p: shop.Pay) -> String {
  match p {
    shop.Cash -> "cash"
    _ -> "card"
  }
}

fn main() {
  print(name(shop.Cash))
}
```

```text
error: a `match` names a case without `shop.`
 --> app.bx:5:5
  |
5 |     shop.Cash -> "cash"
  |     ^^^^^
  = help: write only the case: `Circle(r) -> ...`. The value says which enum it is
```

### several patterns are separated by commas

```binx
fn main() {
  match "sat" {
    "sat" | "sun" -> print("weekend")
    _ -> print("a day")
  }
}
```

```text
error: several patterns are separated by commas
 --> app.bx:3:11
  |
3 |     "sat" | "sun" -> print("weekend")
  |           ^
  = help: write `"sat", "sun" -> ...`
```

### `last` would have a value only for one of these patterns

```binx
enum Pay {
  Cash
  Card(last: String)
}

fn main() {
  let p = Cash
  match p {
    Card(last), Cash -> print(last)
  }
}
```

```text
error: `last` would have a value only for one of these patterns
 --> app.bx:9:5
  |
9 |     Card(last), Cash -> print(last)
  |     ^^^^^^^^^^
  = help: write `_` for the values you don't need, or give this pattern an arm of its own
```

### `x` would have a value only for one of these patterns

```binx
fn main() {
  let n = [5].first()
  match n {
    some(x), none -> print("{x}")
  }
}
```

```text
error: `x` would have a value only for one of these patterns
 --> app.bx:4:5
  |
4 |     some(x), none -> print("{x}")
  |     ^^^^^^^
  = help: write `_` for the values you don't need, or give this pattern an arm of its own
```

### `d` would have a value only for one of these patterns

```binx
fn find(id: Int) -> Int?! {
  id
}

fn main() {
  match find(1) {
    ok(some(d)), ok(none) -> print("{d}")
    err(e) -> print(e.message)
  }
}
```

```text
error: `d` would have a value only for one of these patterns
 --> app.bx:7:5
  |
7 |     ok(some(d)), ok(none) -> print("{d}")
  |     ^^^^^^^^^^^
  = help: write `_` for the values you don't need, or give this pattern an arm of its own
```

### this `match` does not handle every possible value

```binx
fn find(id: Int) -> Int?! {
  id
}

fn main() {
  match find(1) {
    ok(some(3)) -> print("three")
    ok(none) -> print("nothing")
    err(e) -> print(e.message)
  }
}
```

```text
error: this `match` does not handle every possible value
 --> app.bx:7:8
  |
7 |     ok(some(3)) -> print("three")
  |        ^^^^^^^
  = help: add `ok(some(_)) -> ...` to handle every other value it can hold
```

### this `match` does not handle every possible value

```binx
fn find(id: Int) -> Int?! {
  id
}

fn main() {
  match find(1) {
    ok(some(d)) -> print("{d}")
    err(e) -> print(e.message)
  }
}
```

```text
error: this `match` does not handle every possible value
 --> app.bx:7:5
  |
7 |     ok(some(d)) -> print("{d}")
  |     ^^^^^^^^^^^
  = help: handle both `ok(some(value)) -> ...` and `ok(none) -> ...`
```

### `some` can't be the name of a case without fields

```binx
enum Level {
  some
  high
}

fn main() {
  print("{Level.high}")
}
```

```text
error: `some` can't be the name of a case without fields
 --> app.bx:2:3
  |
2 |   some
  |   ^^^^
  = help: in a `match`, `some(...)` is the value of an optional: choose another word, like `a_few`
```

## Values, operators and calls

### `json.decode` takes one argument: the JSON text

```binx
import json

type User {
  name: String
}

fn main() {
  let u: User? = json.decode('{}', 1)
  print(u == none)
}
```

```text
error: `json.decode` takes one argument: the JSON text
 --> app.bx:8:18
  |
8 |   let u: User? = json.decode('{}', 1)
  |                  ^^^^^^^^^^^^^^^^^^^^
  = help: the type to read comes from where the value goes: `let user: User? = json.decode(text)`
```

### the value of `u` must be User, but this is User!, which can be an error

```binx
import json

type User {
  name: String
}

fn main() {
  let u: User = json.decode('{}')
  print(u.name)
}
```

```text
error: the value of `u` must be User, but this is User!, which can be an error
 --> app.bx:8:17
  |
8 |   let u: User = json.decode('{}')
  |                 ^^^^^^^^^^^^^^^^^
  = help: give a default for when it fails: `json.decode(...) ?? ...`; or handle the failure: `json.decode(...) catch e { ... }`
```

### Channel[Int] cannot be read from JSON

```binx
import json

fn main() {
  let c: Channel[Int]? = json.decode("1")
  print(c == none)
}
```

```text
error: Channel[Int] cannot be read from JSON
 --> app.bx:4:26
  |
4 |   let c: Channel[Int]? = json.decode("1")
  |                          ^^^^^^^^^^^^^^^^
  = help: JSON works with Int, Bool, String, lists, optionals and your own types made of those
```

### `json.decode` needs to know which type to read

```binx
import json

fn main() {
  print(json.decode("1"))
}
```

```text
error: `json.decode` needs to know which type to read
 --> app.bx:4:9
  |
4 |   print(json.decode("1"))
  |         ^^^^^^^^^^^^^^^^
  = help: say it where the value goes: `let user: User = json.decode(text)?` in a function that can fail, or `let user: User? = json.decode(text)`
```

### the branches of this `if` have different types: Int and String

```binx
fn main() {
  let x = if true { 1 } else { "one" }
  print(x)
}
```

```text
error: the branches of this `if` have different types: Int and String
 --> app.bx:2:11
  |
2 |   let x = if true { 1 } else { "one" }
  |           ^^^^^^^^^^^^^^^^^^^^^^^^^^^^
  = help: every branch must give a value of the same type: convert one of them (text from a number: "{n}"; a number from text: `s.to_int()`)
```

### `nope` is not declared

```binx
fn main() {
  print(nope)
}
```

```text
error: `nope` is not declared
 --> app.bx:2:9
  |
2 |   print(nope)
  |         ^^^^
  = help: declare it before using it: `let nope = ...`
```

### cannot put List[Int] into a string

```binx
fn main() {
  let xs = [1, 2]
  print("items: {xs}")
}
```

```text
error: cannot put List[Int] into a string
 --> app.bx:3:18
  |
3 |   print("items: {xs}")
  |                  ^^
  = help: only numbers, Bool and String values can go inside text; for a List of String: `{names.join(", ")}`; for your own type, one field at a time: `{user.name}`
```

### this produces no value to put in a Map

```binx
fn nothing() {
}

fn main() {
  let m = {"a": nothing()}
  print(m.len())
}
```

```text
error: this produces no value to put in a Map
 --> app.bx:5:17
  |
5 |   let m = {"a": nothing()}
  |                 ^^^^^^^^^
  = help: this function gives no result: declare one in its signature (`fn name() -> Int`), or put another value here
```

### a Map key can't be Bool

```binx
fn main() {
  let m = {true: 1}
  print(m.len())
}
```

```text
error: a Map key can't be Bool
 --> app.bx:2:12
  |
2 |   let m = {true: 1}
  |            ^^^^
  = help: Map keys are Int or String
```

### a Map can't hold optional values

```binx
fn main() {
  let n: Int? = none
  let m = {"a": n}
  print(m.len())
}
```

```text
error: a Map can't hold optional values
 --> app.bx:3:11
  |
3 |   let m = {"a": n}
  |           ^^^^^^^^
  = help: leave the key out instead: reading a missing key already gives none
```

### this produces no value to put in a list

```binx
fn nothing() {
}

fn main() {
  let xs = [nothing()]
  print(xs.len())
}
```

```text
error: this produces no value to put in a list
 --> app.bx:5:13
  |
5 |   let xs = [nothing()]
  |             ^^^^^^^^^
  = help: this function gives no result: declare one in its signature (`fn name() -> Int`), or put another value here
```

### `%` cannot be used with Float and Float

```binx
fn main() {
  print(5.5 % 2.0)
}
```

```text
error: `%` cannot be used with Float and Float
 --> app.bx:2:9
  |
2 |   print(5.5 % 2.0)
  |         ^^^^^^^^^
  = help: `%` works on Int values; for Float use `x - (x / y).trunc() * y`
```

### `%` cannot be used with Decimal and Decimal

```binx
fn main() {
  let a: Decimal = 5.50
  print(a % a)
}
```

```text
error: `%` cannot be used with Decimal and Decimal
 --> app.bx:3:9
  |
3 |   print(a % a)
  |         ^^^^^
  = help: `%` works on Int values; for Decimal use `x - (x / y).trunc(0) * y`
```

### `+` cannot be used with Decimal and Int

```binx
fn main() {
  let a: Decimal = 5.50
  let n = 1
  print(a + n)
}
```

```text
error: `+` cannot be used with Decimal and Int
 --> app.bx:4:9
  |
4 |   print(a + n)
  |         ^^^^^
  = help: BinX never mixes Decimal with Int or Float silently: convert one side, e.g. `n.to_decimal()` or `price.to_float()`
```

### `+` cannot be used with Int and Float

```binx
fn main() {
  let n = 1
  let x = 2.5
  print(n + x)
}
```

```text
error: `+` cannot be used with Int and Float
 --> app.bx:4:9
  |
4 |   print(n + x)
  |         ^^^^^
  = help: BinX never mixes Int and Float silently: convert one side, e.g. `n.to_float()` or `x.round().to_int()`
```

### `+` cannot be used with String and Int

```binx
fn main() {
  print("total: " + 5)
}
```

```text
error: `+` cannot be used with String and Int
 --> app.bx:2:9
  |
2 |   print("total: " + 5)
  |         ^^^^^^^^^^^^^
  = help: to combine text with other values, use interpolation: "total: {n}"
```

### `+` cannot be used with Int? and Int

```binx
fn main() {
  let n: Int? = none
  print(n + 1)
}
```

```text
error: `+` cannot be used with Int? and Int
 --> app.bx:3:9
  |
3 |   print(n + 1)
  |         ^^^^^
  = help: an optional might be none: unwrap it with `match` or `??` first
```

### `+` cannot be used with List[Int] and List[Int]

```binx
fn main() {
  let all = [525, 725] + [350]
  print("{all.len()}")
}
```

```text
error: `+` cannot be used with List[Int] and List[Int]
 --> app.bx:2:13
  |
2 |   let all = [525, 725] + [350]
  |             ^^^^^^^^^^^^^^^^^^
  = help: lists don't join with `+`: `all.append(more)` puts one at the end of the other, with `all` a `var`
```

### `append` adds a whole list, and this is one item

```binx
fn main() {
  var cities = ["Montreal"]
  cities.append("Laval")
  print(cities.join(", "))
}
```

```text
error: `append` adds a whole list, and this is one item
 --> app.bx:3:17
  |
3 |   cities.append("Laval")
  |                 ^^^^^^^
  = help: for one item: `cities.push("Laval")`
```

### what to add must be List[String], but this is List[Int]

```binx
fn main() {
  var cities = ["Montreal"]
  cities.append([1, 2])
  print(cities.join(", "))
}
```

```text
error: what to add must be List[String], but this is List[Int]
 --> app.bx:3:17
  |
3 |   cities.append([1, 2])
  |                 ^^^^^^
  = help: BinX never converts types on its own: convert the value, or change the declared type to List[Int]
```

### what to add must be Bytes, but this is String

```binx
fn main() {
  var out: List[Byte] = []
  out.append("Laval")
  print("{out.len()}")
}
```

```text
error: what to add must be Bytes, but this is String
 --> app.bx:3:14
  |
3 |   out.append("Laval")
  |              ^^^^^^^
  = help: BinX never converts types on its own: convert the value, or change the declared type to String
```

### `+` cannot be used with Bool and Bool

```binx
fn main() {
  print(true + true)
}
```

```text
error: `+` cannot be used with Bool and Bool
 --> app.bx:2:9
  |
2 |   print(true + true)
  |         ^^^^^^^^^^^
  = help: arithmetic works on Int values; BinX never converts types implicitly
```

### `<` cannot be used with String and Int

```binx
fn main() {
  print("a" < 1)
}
```

```text
error: `<` cannot be used with String and Int
 --> app.bx:2:9
  |
2 |   print("a" < 1)
  |         ^^^^^^^
  = help: ordering comparisons work on two numbers of the same type, two Strings or two Bytes
```

### `==` cannot be used with String and Int

```binx
fn main() {
  print("1" == 1)
}
```

```text
error: `==` cannot be used with String and Int
 --> app.bx:2:9
  |
2 |   print("1" == 1)
  |         ^^^^^^^^
  = help: only values of the same type can be compared; `"1" == 1` is always an error in BinX
```

### `and` cannot be used with Int and Int

```binx
fn main() {
  print(1 and 2)
}
```

```text
error: `and` cannot be used with Int and Int
 --> app.bx:2:9
  |
2 |   print(1 and 2)
  |         ^^^^^^^
  = help: `and` / `or` work on Bool values
```

### `??` needs an optional on its left, but this is Int

```binx
fn main() {
  print(1 ?? 2)
}
```

```text
error: `??` needs an optional on its left, but this is Int
 --> app.bx:2:9
  |
2 |   print(1 ?? 2)
  |         ^
  = help: `a ?? b` gives the value inside `a`, or `b` when `a` is none (or an error)
```

### `panic` takes one message

```binx
fn main() {
  panic("a", "b")
}
```

```text
error: `panic` takes one message
 --> app.bx:2:3
  |
2 |   panic("a", "b")
  |   ^^^^^
  = help: panic("the total can't be negative")
```

### `print` does not take named arguments

```binx
fn main() {
  print(x: 1)
}
```

```text
error: `print` does not take named arguments
 --> app.bx:2:9
  |
2 |   print(x: 1)
  |         ^
  = help: pass the values in order: print("total: {n}")
```

### `dump` does not take named arguments

```binx
fn main() {
  let total = 42
  dump(value: total)
}
```

```text
error: `dump` does not take named arguments
 --> app.bx:3:8
  |
3 |   dump(value: total)
  |        ^^^^^
  = help: pass the values in order: dump(user, cities)
```

### a List[Int] can't be printed directly

```binx
fn main() {
  print([1, 2])
}
```

```text
error: a List[Int] can't be printed directly
 --> app.bx:2:9
  |
2 |   print([1, 2])
  |         ^^^^^^
  = help: to look at it while debugging: `dump([1, 2])`
```

### `channel` takes at most one argument: how many messages it holds

```binx
fn main() {
  let c: Channel[Int] = channel(5, 10)
  c.close()
}
```

```text
error: `channel` takes at most one argument: how many messages it holds
 --> app.bx:2:25
  |
2 |   let c: Channel[Int] = channel(5, 10)
  |                         ^^^^^^^^^^^^^^
  = help: `channel()` has no limit; `channel(1000)` makes a sender wait while 1000 messages are waiting
```

### a channel's size must be Int, but this is String

```binx
fn main() {
  let c: Channel[Int] = channel("5")
  c.close()
}
```

```text
error: a channel's size must be Int, but this is String
 --> app.bx:2:33
  |
2 |   let c: Channel[Int] = channel("5")
  |                                 ^^^
  = help: remove the quotes to write a number: `5`, not `"5"`
```

### `f` takes 1 argument(s), but 2 were given

```binx
fn main() {
  let f: fn(Int) -> Int = double
  print(f(1, 2))
}

fn double(n: Int) -> Int {
  n * 2
}
```

```text
error: `f` takes 1 argument(s), but 2 were given
 --> app.bx:3:9
  |
3 |   print(f(1, 2))
  |         ^^^^^^^
  = help: pass exactly the values its type lists, in order
```

### `f` may be missing: it can't be called yet

```binx
fn main() {
  let f: (fn(Int) -> Int)? = none
  print("{f(1)}")
}
```

```text
error: `f` may be missing: it can't be called yet
 --> app.bx:3:11
  |
3 |   print("{f(1)}")
  |           ^
  = help: see whether it's there: `match f { some(f) -> f(...)  none -> ... }`
```

### `n` is a value, not a function

```binx
fn main() {
  let n = 1
  print(n())
}
```

```text
error: `n` is a value, not a function
 --> app.bx:3:9
  |
3 |   print(n())
  |         ^
  = help: remove the `()` to use the value; if a function has this name too, the variable hides it: rename the variable
```

### `len()` takes no arguments

```binx
fn main() {
  print("abc".len(1))
}
```

```text
error: `len()` takes no arguments
 --> app.bx:2:9
  |
2 |   print("abc".len(1))
  |         ^^^^^^^^^^^^
  = help: write `.len()` with nothing between the parentheses
```

### `has` takes 1 argument(s)

```binx
fn main() {
  let m = {"a": 1}
  print(m.has())
}
```

```text
error: `has` takes 1 argument(s)
 --> app.bx:3:9
  |
3 |   print(m.has())
  |         ^^^^^^^
  = help: e.g. `ages.has("Ana")`
```

### `remove` needs a Map stored in a `var`

```binx
fn make() -> Map[String, Int] {
  {"a": 1}
}

fn main() {
  print(make().remove("a"))
}
```

```text
error: `remove` needs a Map stored in a `var`
 --> app.bx:6:9
  |
6 |   print(make().remove("a"))
  |         ^^^^^^
  = help: store the Map in a variable first: `var m = make()`, then `m.remove(key)`
```

### cannot modify `m`: it was declared with `let`

```binx
fn main() {
  let m = {"a": 1}
  print(m.remove("a"))
}
```

```text
error: cannot modify `m`: it was declared with `let`
 --> app.bx:3:9
  |
3 |   print(m.remove("a"))
  |         ^
  = help: declare it with `var m = ...` to remove keys
```

### `push` needs a list stored in a `var`

```binx
fn make() -> List[Int] {
  [1]
}

fn main() {
  make().push(2)
}
```

```text
error: `push` needs a list stored in a `var`
 --> app.bx:6:3
  |
6 |   make().push(2)
  |   ^^^^^^
  = help: store the list in a variable first: `var xs = make()`, then `xs.push(item)`
```

### cannot modify `xs`: it was declared with `let`

```binx
fn main() {
  let xs = [1]
  xs.push(2)
}
```

```text
error: cannot modify `xs`: it was declared with `let`
 --> app.bx:3:3
  |
3 |   xs.push(2)
  |   ^^
  = help: declare it with `var xs = ...` to add items
```

### `push` takes exactly one item

```binx
fn main() {
  var xs = [1]
  xs.push(2, 3)
}
```

```text
error: `push` takes exactly one item
 --> app.bx:3:3
  |
3 |   xs.push(2, 3)
  |   ^^^^^^^^^^^^^
  = help: push items one at a time: `xs.push(a)`, then `xs.push(b)`
```

### `send` takes 1 argument(s)

```binx
fn main() {
  let c: Channel[Int] = channel()
  c.send()
}
```

```text
error: `send` takes 1 argument(s)
 --> app.bx:3:3
  |
3 |   c.send()
  |   ^^^^^^^^
  = help: e.g. `jobs.send(job)`
```

### `replace` takes 2 argument(s), but 1 were given

```binx
fn main() {
  print("abc".replace("a"))
}
```

```text
error: `replace` takes 2 argument(s), but 1 were given
 --> app.bx:2:9
  |
2 |   print("abc".replace("a"))
  |         ^^^^^^^^^^^^^^^^^^
  = help: call it as `.replace(String, String)`
```

### String has no method `shout`

```binx
fn main() {
  print("abc".shout())
}
```

```text
error: String has no method `shout`
 --> app.bx:2:15
  |
2 |   print("abc".shout())
  |               ^^^^^
  = help: String methods: len, starts_with, ends_with, contains, find, find_last, find_any, find_any_ignoring_case, byte, slice, split, trim, trim_start, trim_end, lower, upper, replace, repeat, pad_left, pad_right, to_int, to_float, to_decimal, to_bytes
```

### Int has no method `shout`

```binx
fn main() {
  print(5.shout())
}
```

```text
error: Int has no method `shout`
 --> app.bx:2:11
  |
2 |   print(5.shout())
  |           ^^^^^
  = help: Int methods: to_float, to_decimal
```

### List[Int] has no method `shout`

```binx
fn main() {
  print([1].shout())
}
```

```text
error: List[Int] has no method `shout`
 --> app.bx:2:13
  |
2 |   print([1].shout())
  |             ^^^^^
  = help: List methods: len, push, contains, find, first, last, slice, sort, reverse, pop, insert, remove_at, truncate, append, sort_by, sort_with, map, filter, and join (for a List of String)
```

### Map[String, Int] has no method `shout`

```binx
fn main() {
  print({"a": 1}.shout())
}
```

```text
error: Map[String, Int] has no method `shout`
 --> app.bx:2:18
  |
2 |   print({"a": 1}.shout())
  |                  ^^^^^
  = help: Map methods: len, has, remove, keys, values
```

### Channel[Int] has no method `shout`

```binx
fn main() {
  let c: Channel[Int] = channel()
  c.shout()
}
```

```text
error: Channel[Int] has no method `shout`
 --> app.bx:3:5
  |
3 |   c.shout()
  |     ^^^^^
  = help: Channel methods: send, send_within, receive, receive_within, close
```

### Bool has no method `shout`

```binx
fn main() {
  print(true.shout())
}
```

```text
error: Bool has no method `shout`
 --> app.bx:2:14
  |
2 |   print(true.shout())
  |              ^^^^^
  = help: write it inside `type Bool`: `fn shout(self) {`
```

### module `math` has no function `nope`

```binx
import math

fn main() {
  let f = math.nope
  f()
}
```

```text
error: module `math` has no function `nope`
 --> app.bx:4:16
  |
4 |   let f = math.nope
  |                ^^^^
  = help: check the spelling; docs/stdlib.md lists what `math` offers
```

### `User` has no field `age`

```binx
type User {
  name: String
}

fn main() {
  let u = User("Ana")
  print(u.age)
}
```

```text
error: `User` has no field `age`
 --> app.bx:7:11
  |
7 |   print(u.age)
  |           ^^^
  = help: its fields are: name
```

### this value might be none (User?)

```binx
type User {
  name: String
}

fn main() {
  let u: User? = none
  print(u.name)
}
```

```text
error: this value might be none (User?)
 --> app.bx:7:9
  |
7 |   print(u.name)
  |         ^
  = help: unwrap it first: `match x` with `some(v) -> ...` and `none -> ...`, or use `??`
```

### Int has no field `size`

```binx
fn main() {
  let n = 1
  print(n.size)
}
```

```text
error: Int has no field `size`
 --> app.bx:3:11
  |
3 |   print(n.size)
  |           ^^^^
  = help: only your own types (declared with `type`) have fields
```

### cannot index into Int

```binx
fn main() {
  let n = 1
  print(n[0])
}
```

```text
error: cannot index into Int
 --> app.bx:3:9
  |
3 |   print(n[0])
  |         ^
  = help: lists and Maps can be indexed, like `items[0]` or `ages["Ana"]`
```

### cannot index into Bytes

```binx
fn main() {
  let b = "abc".to_bytes()
  print(b[0])
}
```

```text
error: cannot index into Bytes
 --> app.bx:3:9
  |
3 |   print(b[0])
  |         ^
  = help: read one byte with `b.byte(i)` (a number from 0 to 255), or a range with `b.slice(from, to)`
```

### cannot index into String

```binx
fn main() {
  let s = "abc"
  print(s[0])
}
```

```text
error: cannot index into String
 --> app.bx:3:9
  |
3 |   print(s[0])
  |         ^
  = help: take a piece of text with `s.slice(from, to)` (positions count bytes)
```

### cannot index into Map[String, Int]?

```binx
fn main() {
  let m = {"a": {"b": 1}}
  print(m["a"]["b"] ?? 0)
}
```

```text
error: cannot index into Map[String, Int]?
 --> app.bx:3:9
  |
3 |   print(m["a"]["b"] ?? 0)
  |         ^^^^^^
  = help: reading a Map gives an optional: take the inner value out first, e.g. `var inner = m["a"] ?? {}`, change it, then put it back with `m["a"] = inner`
```

### function `nope` is not defined

```binx
fn main() {
  nope()
}
```

```text
error: function `nope` is not defined
 --> app.bx:2:3
  |
2 |   nope()
  |   ^^^^
  = help: define it: `fn nope() { ... }`, or, if it's in a module, call it with the module's name, like `math.sin(x)`
```

### `f` takes 1 argument(s), but 0 were given

```binx
fn f(n: Int) {
  print(n)
}

fn main() {
  f()
}
```

```text
error: `f` takes 1 argument(s), but 0 were given
 --> app.bx:6:3
  |
6 |   f()
  |   ^^^
  = help: it is declared as `fn f(Int)`
```

### functions with more than 8 parameters are not supported yet

```binx
fn f(a: Int, b: Int, c: Int, d: Int, e: Int, g: Int, h: Int, i: Int, j: Int) {
}

fn main() {
  f(1, 2, 3, 4, 5, 6, 7, 8, 9)
}
```

```text
error: functions with more than 8 parameters are not supported yet
 --> app.bx:1:4
  |
1 | fn f(a: Int, b: Int, c: Int, d: Int, e: Int, g: Int, h: Int, i: Int, j: Int) {
  |    ^
  = help: group related values into a type (`type Options { ... }`) and pass one value of it
```

### named arguments are only used when creating a type's value

```binx
fn f(n: Int) {
  print(n)
}

fn main() {
  f(n: 1)
}
```

```text
error: named arguments are only used when creating a type's value
 --> app.bx:6:5
  |
6 |   f(n: 1)
  |     ^
  = help: pass the values in order, without names: names are for creating a value of a type, like User(name: "Ana")
```

### fn() cannot be converted to JSON

```binx
import json

fn hi() {
}

fn main() {
  print(json.encode([hi]))
}
```

```text
error: fn() cannot be converted to JSON
 --> app.bx:7:21
  |
7 |   print(json.encode([hi]))
  |                     ^^^^
  = help: JSON works with Int, Bool, String, lists, optionals and your own types made of those
```

### this produces no value to convert to JSON

```binx
import json

fn nothing() {
}

fn main() {
  print(json.encode(nothing()))
}
```

```text
error: this produces no value to convert to JSON
 --> app.bx:7:21
  |
7 |   print(json.encode(nothing()))
  |                     ^^^^^^^^^
  = help: JSON works with Int, Bool, String, lists, optionals and your own types made of those
```

### the values with a name come last

```binx
type User {
  name: String
  age: Int
}

fn main() {
  let u = User(name: "Ana", 31)
  print(u.age)
}
```

```text
error: the values with a name come last
 --> app.bx:7:11
  |
7 |   let u = User(name: "Ana", 31)
  |           ^^^^^^^^^^^^^^^^^^^^^
  = help: first the ones in order, then the named ones: `User("Ana", age: 31)`
```

### `User` has 2 field(s), but 1 value(s) were given

```binx
type User {
  name: String
  age: Int
}

fn main() {
  let u = User("Ana")
  print(u.age)
}
```

```text
error: `User` has 2 field(s), but 1 value(s) were given
 --> app.bx:7:11
  |
7 |   let u = User("Ana")
  |           ^^^^^^^^^^^
  = help: give every field a value: User(name: ..., age: ...); fields with a default can be left out: the last ones, or any when the others are named
```

### `User` has no field `email`

```binx
type User {
  name: String
}

fn main() {
  let u = User(email: "a")
  print(u.name)
}
```

```text
error: `User` has no field `email`
 --> app.bx:6:16
  |
6 |   let u = User(email: "a")
  |                ^^^^^
  = help: its fields are: name
```

### field `name` is given twice

```binx
type User {
  name: String
  age: Int
}

fn main() {
  let u = User(name: "a", name: "b")
  print(u.age)
}
```

```text
error: field `name` is given twice
 --> app.bx:7:33
  |
7 |   let u = User(name: "a", name: "b")
  |                                 ^^^
  = help: give each field one value
```

### this value is always none

```binx
fn main() {
  match none {
    _ -> print(1)
  }
}
```

```text
error: this value is always none
 --> app.bx:2:9
  |
2 |   match none {
  |         ^^^^
  = help: `match` on a value that can hold something, like a variable of type `Int?`
```

### this pattern cannot match a value of type Int

```binx
fn main() {
  match 1 {
    none -> print(1)
    _ -> print(2)
  }
}
```

```text
error: this pattern cannot match a value of type Int
 --> app.bx:3:5
  |
3 |     none -> print(1)
  |     ^^^^
  = help: `some(...)` and `none` match optional values (like `User?`)
```

### this pattern cannot match a value of type Int

```binx
fn main() {
  match 1 {
    some(v) -> print(v)
    _ -> print(2)
  }
}
```

```text
error: this pattern cannot match a value of type Int
 --> app.bx:3:5
  |
3 |     some(v) -> print(v)
  |     ^^^^^^^
  = help: `some(...)` and `none` match optional values (like `User?`)
```

### this `match` does not handle every possible value

```binx
fn main() {
  let n: Int? = none
  match n {
    some(v) -> print(v)
  }
}
```

```text
error: this `match` does not handle every possible value
 --> app.bx:3:3
  |
3 |   match n {
  |   ^^^^^^^^^
  = help: handle both `some(value) -> ...` and `none -> ...`
```

### this `match` does not handle every possible value

```binx
fn main() {
  match true {
    true -> print(1)
  }
}
```

```text
error: this `match` does not handle every possible value
 --> app.bx:2:3
  |
2 |   match true {
  |   ^^^^^^^^^^^^
  = help: handle both `true` and `false`
```

### this `match` does not handle every possible value

```binx
fn main() {
  match 3 {
    1 -> print(1)
  }
}
```

```text
error: this `match` does not handle every possible value
 --> app.bx:2:3
  |
2 |   match 3 {
  |   ^^^^^^^^^
  = help: add `_ -> ...` to handle every other value
```

### `time.bx_time_now_ms` is internal to the `time` module

```binx
import time

fn main() {
  print(time.bx_time_now_ms())
}
```

```text
error: `time.bx_time_now_ms` is internal to the `time` module
 --> app.bx:4:14
  |
4 |   print(time.bx_time_now_ms())
  |              ^^^^^^^^^^^^^^
  = help: use the functions `time` offers instead
```

### `time.bx_time_now_ms` is implemented in C and cannot be used as a value

```binx
import time

fn main() {
  let f = time.bx_time_now_ms
  print(f())
}
```

```text
error: `time.bx_time_now_ms` is implemented in C and cannot be used as a value
 --> app.bx:4:11
  |
4 |   let f = time.bx_time_now_ms
  |           ^^^^^^^^^^^^^^^^^^^
  = help: call it directly: `time.bx_time_now_ms(...)`
```

### `json.encode` takes a `Json` parameter, so it cannot be used as a value

```binx
import json

fn main() {
  let f = json.encode
  print(f(1))
}
```

```text
error: `json.encode` takes a `Json` parameter, so it cannot be used as a value
 --> app.bx:4:11
  |
4 |   let f = json.encode
  |           ^^^^^^^^^^^
  = help: call it directly: `json.encode(value)`
```

### `totl` is not declared

```binx
fn main() {
  let total = 10
  print(totl)
}
```

```text
error: `totl` is not declared
 --> app.bx:3:9
  |
3 |   print(totl)
  |         ^^^^
  = help: did you mean `total`?
```

### function `avrage` is not defined

```binx
fn average(a: Int, b: Int) -> Int {
  (a + b) / 2
}

fn main() {
  print(avrage(1, 3))
}
```

```text
error: function `avrage` is not defined
 --> app.bx:6:9
  |
6 |   print(avrage(1, 3))
  |         ^^^^^^
  = help: did you mean `average`?
```

### `average` takes 2 argument(s), but 1 were given

```binx
fn average(a: Int, b: Int) -> Int {
  (a + b) / 2
}

fn main() {
  print(average(1))
}
```

```text
error: `average` takes 2 argument(s), but 1 were given
 --> app.bx:6:9
  |
6 |   print(average(1))
  |         ^^^^^^^^^^
  = help: it is declared as `fn average(Int, Int)`
```

### function `math.coss` is not defined

```binx
import math

fn main() {
  print(math.coss(1.0))
}
```

```text
error: function `math.coss` is not defined
 --> app.bx:4:14
  |
4 |   print(math.coss(1.0))
  |              ^^^^
  = help: did you mean `cos`?
```

### `replace` takes 2 argument(s), but 1 were given

```binx
fn main() {
  print("abc".replace("a"))
}
```

```text
error: `replace` takes 2 argument(s), but 1 were given
 --> app.bx:2:9
  |
2 |   print("abc".replace("a"))
  |         ^^^^^^^^^^^^^^^^^^
  = help: call it as `.replace(String, String)`
```

### `List` has no function `fill`

```binx
fn main() {
  let xs = List.fill(3, 0)
  print(xs.len())
}
```

```text
error: `List` has no function `fill`
 --> app.bx:2:17
  |
2 |   let xs = List.fill(3, 0)
  |                 ^^^^
  = help: `List.filled(count, value)` makes a list of `count` copies of `value`; other list functions are methods, like `items.len()`
```

### `List.filled` takes 2 arguments, but 1 were given

```binx
fn main() {
  let xs = List.filled(3)
  print(xs.len())
}
```

```text
error: `List.filled` takes 2 arguments, but 1 were given
 --> app.bx:2:12
  |
2 |   let xs = List.filled(3)
  |            ^^^^^^^^^^^^^^
  = help: give the number of items and the value of each: `List.filled(10, 0)`
```

### cannot tell the item type from none

```binx
fn main() {
  let xs = List.filled(3, none)
  print(xs.len())
}
```

```text
error: cannot tell the item type from none
 --> app.bx:2:27
  |
2 |   let xs = List.filled(3, none)
  |                           ^^^^
  = help: fill it with a value of a known type, or a variable declared with one: `let empty: List[Int] = []`
```

### this produces no value to fill the list with

```binx
fn nothing() {
}

fn main() {
  let xs = List.filled(3, nothing())
  print(xs.len())
}
```

```text
error: this produces no value to fill the list with
 --> app.bx:5:27
  |
5 |   let xs = List.filled(3, nothing())
  |                           ^^^^^^^^^
  = help: give the value every item starts with, like `List.filled(10, 0)`
```

### `join` takes 1 argument, but 0 were given

```binx
fn main() {
  print(["a", "b"].join())
}
```

```text
error: `join` takes 1 argument, but 0 were given
 --> app.bx:2:9
  |
2 |   print(["a", "b"].join())
  |         ^^^^^^^^^^^^^^^^^
  = help: give the text to put between the items: `names.join(", ")`, or `""` for none
```

### the separator must be String, but this is Int

```binx
fn main() {
  print(["a", "b"].join(1))
}
```

```text
error: the separator must be String, but this is Int
 --> app.bx:2:25
  |
2 |   print(["a", "b"].join(1))
  |                         ^
  = help: turn it into text: `"{1}"`
```

### `String` has no function `from_list`

```binx
fn main() {
  let s = String.from_list([72])
  print(s ?? "")
}
```

```text
error: `String` has no function `from_list`
 --> app.bx:2:18
  |
2 |   let s = String.from_list([72])
  |                  ^^^^^^^^^
  = help: `String.from_bytes(bytes)` makes a string from a list of bytes; other string functions are methods, like `name.len()`
```

### `String.from_bytes` takes 1 argument, but 2 were given

```binx
fn main() {
  let s = String.from_bytes([72], [105])
  print(s ?? "")
}
```

```text
error: `String.from_bytes` takes 1 argument, but 2 were given
 --> app.bx:2:11
  |
2 |   let s = String.from_bytes([72], [105])
  |           ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^
  = help: give a list of bytes, each from 0 to 255: `String.from_bytes([72, 105])` is `"Hi"`
```

### the bytes must be List[Int], but this is String

```binx
fn main() {
  let s = String.from_bytes("Hi")
  print(s ?? "")
}
```

```text
error: the bytes must be List[Int], but this is String
 --> app.bx:2:29
  |
2 |   let s = String.from_bytes("Hi")
  |                             ^^^^
  = help: BinX never converts types on its own: convert the value, or change the declared type to String
```

### `&` cannot be used with Bool and Bool

```binx
fn main() {
  let ok = true & false
}
```

```text
error: `&` cannot be used with Bool and Bool
 --> app.bx:2:12
  |
2 |   let ok = true & false
  |            ^^^^^^^^^^^^
  = help: for Bool values, write `and`: `a and b`
```

### `<<` cannot be used with Float and Int

```binx
fn main() {
  let x = 1.5 << 2
}
```

```text
error: `<<` cannot be used with Float and Int
 --> app.bx:2:11
  |
2 |   let x = 1.5 << 2
  |           ^^^^^^^^
  = help: bit operators work on Int values
```

### shifting by 64 is out of range

```binx
fn main() {
  let x = 1 << 64
}
```

```text
error: shifting by 64 is out of range
 --> app.bx:2:16
  |
2 |   let x = 1 << 64
  |                ^^
  = help: an Int has 64 bits: shift by 0 to 63
```

### `~` flips the bits of an Int

```binx
fn main() {
  let x = ~true
}
```

```text
error: `~` flips the bits of an Int
 --> app.bx:2:11
  |
2 |   let x = ~true
  |           ^^^^^
  = help: to negate a Bool, write `not`: `not done`
```

### a short `if` needs a space before its `?`

```binx
fn main() {
  let n = 5
  let label = n > 0? "positive" : "not positive"
  print(label)
}
```

```text
error: a short `if` needs a space before its `?`
 --> app.bx:3:20
  |
3 |   let label = n > 0? "positive" : "not positive"
  |                    ^
  = help: write `condition ? value_if_true : value_if_false`, with spaces around `?`. A `?` right after a value, like `load(path)?`, returns the error if there is one
```

### expected `:` in the short `if`, found end of line

```binx
fn main() {
  let n = 5
  let label = n > 0 ? "positive"
  print(label)
}
```

```text
error: expected `:` in the short `if`, found end of line
 --> app.bx:3:33
  |
3 |   let label = n > 0 ? "positive"
  |                                 ^
  = help: a short `if` has both values: `condition ? value_if_true : value_if_false`. Add `:` and the value for when the condition is false
```

### the branches of this `if` have different types: String and Int

```binx
fn main() {
  let n = 5
  let label = n > 0 ? "positive" : 0
  print(label)
}
```

```text
error: the branches of this `if` have different types: String and Int
 --> app.bx:3:15
  |
3 |   let label = n > 0 ? "positive" : 0
  |               ^^^^^^^^^^^^^^^^^^^^^^
  = help: every branch must give a value of the same type: convert one of them (text from a number: "{n}"; a number from text: `s.to_int()`)
```

### an `if` condition must be Bool, but this is Int

```binx
fn main() {
  let n = 5
  let label = n ? "positive" : "not positive"
  print(label)
}
```

```text
error: an `if` condition must be Bool, but this is Int
 --> app.bx:3:15
  |
3 |   let label = n ? "positive" : "not positive"
  |               ^
  = help: BinX has no "truthy" numbers: compare instead, like `if count > 0 {` or `if count != 0 {`
```

### `?:` gives a default for empty text, Lists and Maps, but this is Int

```binx
fn main() {
  let qty = 0
  print(qty ?: 1)
}
```

```text
error: `?:` gives a default for empty text, Lists and Maps, but this is Int
 --> app.bx:3:9
  |
3 |   print(qty ?: 1)
  |         ^^^
  = help: in BinX 0 and false are real values, never "empty": say when to use the default, like `qty > 0 ? qty : 1`
```

### `?:` gives a default for empty text, Lists and Maps, but this is String?

```binx
fn main() {
  let city: String? = none
  print(city ?: "Montreal")
}
```

```text
error: `?:` gives a default for empty text, Lists and Maps, but this is String?
 --> app.bx:3:9
  |
3 |   print(city ?: "Montreal")
  |         ^^^^
  = help: for a value that might be none, use `??`: `a ?? b` gives the value, or `b` when it is none
```

### `?:` gives a default for empty text, Lists and Maps, but this is User

```binx
type User {
  name: String
}

fn main() {
  let u = User(name: "")
  print((u ?: User(name: "Anonymous")).name)
}
```

```text
error: `?:` gives a default for empty text, Lists and Maps, but this is User
 --> app.bx:7:10
  |
7 |   print((u ?: User(name: "Anonymous")).name)
  |          ^
  = help: `a ?: b` is `a`, or `b` when `a` is "", [] or {}; for a value that might be none (or an error), use `??`
```

### the default after `?:` must be String, but this is Int

```binx
fn main() {
  let name = ""
  print(name ?: 3)
}
```

```text
error: the default after `?:` must be String, but this is Int
 --> app.bx:3:17
  |
3 |   print(name ?: 3)
  |                 ^
  = help: turn it into text: `"{3}"`
```

### cannot put Bytes into a string

```binx
fn main() {
  let b = "hi".to_bytes()
  print("data: {b}")
}
```

```text
error: cannot put Bytes into a string
 --> app.bx:3:17
  |
3 |   print("data: {b}")
  |                 ^
  = help: Bytes may not be text: show them as hex with `{b.hex()}`, or as text with `{b.to_string_lossy()}`
```

### `+` cannot be used with Bytes and String

```binx
fn main() {
  let b = "hi".to_bytes()
  print((b + "!").len())
}
```

```text
error: `+` cannot be used with Bytes and String
 --> app.bx:3:10
  |
3 |   print((b + "!").len())
  |          ^^^^^^^
  = help: Bytes join only with Bytes: turn text into Bytes with `s.to_bytes()`, or Bytes into text with `b.to_string()`
```

### `Bytes` has no function `new`

```binx
fn main() {
  let b = Bytes.new(4)
  print(b.len())
}
```

```text
error: `Bytes` has no function `new`
 --> app.bx:2:17
  |
2 |   let b = Bytes.new(4)
  |                 ^^^
  = help: `Bytes.from_list([0x48, 0x69])` makes Bytes from a list of numbers; text becomes Bytes with `"Hi".to_bytes()`
```

### `Bytes.from_list` takes 1 argument, but 2 were given

```binx
fn main() {
  let b = Bytes.from_list([1], [2]) ?? "".to_bytes()
  print(b.len())
}
```

```text
error: `Bytes.from_list` takes 1 argument, but 2 were given
 --> app.bx:2:11
  |
2 |   let b = Bytes.from_list([1], [2]) ?? "".to_bytes()
  |           ^^^^^^^^^^^^^^^^^^^^^^^^^
  = help: give a list of numbers, each from 0 to 255: `Bytes.from_list([72, 105])`
```

### Bytes has no method `upper`

```binx
fn main() {
  let b = "hi".to_bytes()
  print(b.upper())
}
```

```text
error: Bytes has no method `upper`
 --> app.bx:3:11
  |
3 |   print(b.upper())
  |           ^^^^^
  = help: Bytes methods: len, byte, slice, records, find, find_last, find_any, find_any_ignoring_case, to_string, to_string_lossy, to_list, hex, int16_be, int32_be, int64_be, uint16_be, uint32_be, int16_le, int32_le, int64_le, uint16_le, uint32_le
```

### the value of `s` must be String, but this is Bytes

```binx
fn main() {
  let s: String = "hi".to_bytes()
  print(s)
}
```

```text
error: the value of `s` must be String, but this is Bytes
 --> app.bx:2:19
  |
2 |   let s: String = "hi".to_bytes()
  |                   ^^^^^^^^^^^^^^^
  = help: BinX never converts types on its own: convert the value, or change the declared type to Bytes
```

### `+%` cannot be used with Float and Float

```binx
fn main() {
  let x = 1.5 +% 2.0
  print(x)
}
```

```text
error: `+%` cannot be used with Float and Float
 --> app.bx:2:11
  |
2 |   let x = 1.5 +% 2.0
  |           ^^^^^^^^^^
  = help: `+%` wraps around on overflow, which only Int values do: for other numbers write `+`
```

### module `math` is not imported

```binx
fn main() {
  print(math.sqrt(4.0))
}
```

```text
error: module `math` is not imported
 --> app.bx:2:9
  |
2 |   print(math.sqrt(4.0))
  |         ^^^^
  = help: add `import math` at the top of the file
```

### `True` is not a BinX name

```binx
fn main() {
  let ok = True
  print(ok)
}
```

```text
error: `True` is not a BinX name
 --> app.bx:2:12
  |
2 |   let ok = True
  |            ^^^^
  = help: BinX writes `true` in lowercase
```

### `undefined` is not a BinX name

```binx
fn main() {
  let x = undefined
  print(x)
}
```

```text
error: `undefined` is not a BinX name
 --> app.bx:2:11
  |
2 |   let x = undefined
  |           ^^^^^^^^^
  = help: a missing value is `none`, and only optional types (like `String?`) can hold it
```

### function `len` is not defined

```binx
fn main() {
  let cities = ["Montreal", "Laval"]
  print(len(cities))
}
```

```text
error: function `len` is not defined
 --> app.bx:3:9
  |
3 |   print(len(cities))
  |         ^^^
  = help: length is a method: `cities.len()`, `name.len()`
```

### function `str` is not defined

```binx
fn main() {
  print(str(5))
}
```

```text
error: function `str` is not defined
 --> app.bx:2:9
  |
2 |   print(str(5))
  |         ^^^
  = help: to turn a value into text, put it in a string: `"{n}"`
```

### function `range` is not defined

```binx
fn main() {
  for i in range(10) {
    print(i)
  }
}
```

```text
error: function `range` is not defined
 --> app.bx:2:12
  |
2 |   for i in range(10) {
  |            ^^^^^
  = help: loop over numbers with `for i in 0..10 {`
```

### function `mb_strlen` is not defined

```binx
fn main() {
  print("{mb_strlen("Québec")}")
}
```

```text
error: function `mb_strlen` is not defined
 --> app.bx:2:11
  |
2 |   print("{mb_strlen("Québec")}")
  |           ^^^^^^^^^
  = help: `name.len()` counts bytes; for characters: `text.code_point_count(name)`, from github.com/binx-packages/text
```

### function `mb_strtoupper` is not defined

```binx
fn main() {
  print(mb_strtoupper("Québec"))
}
```

```text
error: function `mb_strtoupper` is not defined
 --> app.bx:2:9
  |
2 |   print(mb_strtoupper("Québec"))
  |         ^^^^^^^^^^^^^
  = help: `name.upper()` changes a to z; for every letter: `text.upper(name)`, from github.com/binx-packages/text
```

### function `mb_ereg` is not defined

```binx
fn main() {
  print("{mb_ereg("Québec")}")
}
```

```text
error: function `mb_ereg` is not defined
 --> app.bx:2:11
  |
2 |   print("{mb_ereg("Québec")}")
  |           ^^^^^^^
  = help: a String is always UTF-8, and its own methods never cut a letter in half; what goes by characters is in the `text` package, from github.com/binx-packages/text
```

### function `var_dump` is not defined

```binx
fn main() {
  var_dump(5)
}
```

```text
error: function `var_dump` is not defined
 --> app.bx:2:3
  |
2 |   var_dump(5)
  |   ^^^^^^^^
  = help: to look at any value while debugging: `dump(value)`
```

### `greet` returns a value, but its first line doesn't say what type

```binx
fn greet(name: String) {
  return "Bonjour {name}"
}

fn main() {
  greet("Ana")
}
```

```text
error: `greet` returns a value, but its first line doesn't say what type
 --> app.bx:2:10
  |
2 |   return "Bonjour {name}"
  |          ^^^^^^^^^^^^^^^^
  = help: write `fn greet(name: String) -> String {`
```

### a List[Int] can't be printed directly

```binx
fn main() {
  let xs = [1, 2]
  print(xs)
}
```

```text
error: a List[Int] can't be printed directly
 --> app.bx:3:9
  |
3 |   print(xs)
  |         ^^
  = help: to look at it while debugging: `dump(xs)`
```

### String has no field `length`

```binx
fn main() {
  let city = "Montreal"
  print(city.length)
}
```

```text
error: String has no field `length`
 --> app.bx:3:14
  |
3 |   print(city.length)
  |              ^^^^^^
  = help: `len` is a method, so it needs parentheses: `.len()`
```

### List[String] has no method `array_merge`

```binx
fn main() {
  var cities = ["Montreal"]
  cities.array_merge(["Laval"])
}
```

```text
error: List[String] has no method `array_merge`
 --> app.bx:3:10
  |
3 |   cities.array_merge(["Laval"])
  |          ^^^^^^^^^^^
  = help: List methods: len, push, contains, find, first, last, slice, sort, reverse, pop, insert, remove_at, truncate, append, sort_by, sort_with, map, filter, and join (for a List of String)
```

### String has no method `toUpperCase`

```binx
fn main() {
  let city = "Montreal"
  print(city.toUpperCase())
}
```

```text
error: String has no method `toUpperCase`
 --> app.bx:3:14
  |
3 |   print(city.toUpperCase())
  |              ^^^^^^^^^^^
  = help: did you mean `upper`? It's written `.upper(...)` in BinX
```

### `False` is not a BinX name

```binx
fn main() {
  let done = False
  print(done)
}
```

```text
error: `False` is not a BinX name
 --> app.bx:2:14
  |
2 |   let done = False
  |              ^^^^^
  = help: BinX writes `false` in lowercase
```

### `this` is not a BinX name

```binx
type City {
  name: String
}

fn describe(c: City) -> String {
  this.name
}

fn main() {
  print(describe(City("Laval")))
}
```

```text
error: `this` is not a BinX name
 --> app.bx:6:3
  |
6 |   this.name
  |   ^^^^
  = help: only a method has `self` (and there's no `this`): write `fn describe(self) -> String { ... }` inside `type City { ... }`, and call it as `city.describe()`
```

### function `explode` is not defined

```binx
fn main() {
  let parts = explode(",", "a,b")
  print(parts.len())
}
```

```text
error: function `explode` is not defined
 --> app.bx:2:15
  |
2 |   let parts = explode(",", "a,b")
  |               ^^^^^^^
  = help: splitting is a method of the text: `line.split(",")`
```

### function `implode` is not defined

```binx
fn main() {
  print(implode(", ", ["a", "b"]))
}
```

```text
error: function `implode` is not defined
 --> app.bx:2:9
  |
2 |   print(implode(", ", ["a", "b"]))
  |         ^^^^^^^
  = help: joining is a method of the list: `names.join(", ")`
```

### function `sprintf` is not defined

```binx
fn main() {
  print(sprintf("%s is %d", "Ana", 31))
}
```

```text
error: function `sprintf` is not defined
 --> app.bx:2:9
  |
2 |   print(sprintf("%s is %d", "Ana", 31))
  |         ^^^^^^^
  = help: put values straight into the text: `"{name} is {age}"`
```

### function `isset` is not defined

```binx
fn main() {
  let name = "Ana"
  print(isset(name))
}
```

```text
error: function `isset` is not defined
 --> app.bx:3:9
  |
3 |   print(isset(name))
  |         ^^^^^
  = help: a value that may be missing has an optional type (`String?`): give a default with `x ?? ""`, or `match` it
```

### function `floatval` is not defined

```binx
fn main() {
  print(floatval("4.5"))
}
```

```text
error: function `floatval` is not defined
 --> app.bx:2:9
  |
2 |   print(floatval("4.5"))
  |         ^^^^^^^^
  = help: to read a number from text: `"4.5".to_float() ?? 0.0`; from an Int: `n.to_float()`
```

### function `die` is not defined

```binx
fn main() {
  die("bad")
}
```

```text
error: function `die` is not defined
 --> app.bx:2:3
  |
2 |   die("bad")
  |   ^^^
  = help: to stop with a message: `panic("what went wrong")`; to stop quietly, `return` from `main`
```

### `channel_named` takes the channel's name

```binx
fn main() {
  let c: Channel[Int] = channel_named()
  c.send(1)
}
```

```text
error: `channel_named` takes the channel's name
 --> app.bx:2:25
  |
2 |   let c: Channel[Int] = channel_named()
  |                         ^^^^^^^^^^^^^^^
  = help: e.g. `let inbox: Channel[Email] = channel_named("mailer")`
```

### named arguments are only used when creating a type's value

```binx
fn area(w: Int, h: Int) -> Int {
  w * h
}

fn main() {
  print(area(w: 2, h: 3))
}
```

```text
error: named arguments are only used when creating a type's value
 --> app.bx:6:14
  |
6 |   print(area(w: 2, h: 3))
  |              ^
  = help: pass the values in order, without names: names are for creating a value of a type, like User(name: "Ana")
```

### String has no method `strip`

```binx
fn main() {
  print(" a ".strip())
}
```

```text
error: String has no method `strip`
 --> app.bx:2:15
  |
2 |   print(" a ".strip())
  |               ^^^^^
  = help: did you mean `trim`? It's written `.trim(...)` in BinX
```

### String has no method `substr`

```binx
fn main() {
  print("Montreal".substr(0, 3))
}
```

```text
error: String has no method `substr`
 --> app.bx:2:20
  |
2 |   print("Montreal".substr(0, 3))
  |                    ^^^^^^
  = help: did you mean `slice`? It's written `.slice(...)` in BinX
```

### String has no method `startsWith`

```binx
fn main() {
  print("Montreal".startsWith("Mon"))
}
```

```text
error: String has no method `startsWith`
 --> app.bx:2:20
  |
2 |   print("Montreal".startsWith("Mon"))
  |                    ^^^^^^^^^^
  = help: did you mean `starts_with`? It's written `.starts_with(...)` in BinX
```

### String has no method `str_replace`

```binx
fn main() {
  print("a-b".str_replace("-", "+"))
}
```

```text
error: String has no method `str_replace`
 --> app.bx:2:15
  |
2 |   print("a-b".str_replace("-", "+"))
  |               ^^^^^^^^^^^
  = help: did you mean `replace`? It's written `.replace(...)` in BinX
```

### Map[String, Int] has no method `unset`

```binx
fn main() {
  var ages = {"Ana": 31}
  ages.unset("Ana")
}
```

```text
error: Map[String, Int] has no method `unset`
 --> app.bx:3:8
  |
3 |   ages.unset("Ana")
  |        ^^^^^
  = help: did you mean `remove`? It's written `.remove(...)` in BinX
```

### Map[String, Int] has no method `hasOwnProperty`

```binx
fn main() {
  let ages = {"Ana": 31}
  print(ages.hasOwnProperty("Ana"))
}
```

```text
error: Map[String, Int] has no method `hasOwnProperty`
 --> app.bx:3:14
  |
3 |   print(ages.hasOwnProperty("Ana"))
  |              ^^^^^^^^^^^^^^
  = help: did you mean `has`? It's written `.has(...)` in BinX
```

### the value of `total` must be Float, but this is String

```binx
fn main() {
  let price = "4.5"
  let total: Float = price
  print(total)
}
```

```text
error: the value of `total` must be Float, but this is String
 --> app.bx:3:22
  |
3 |   let total: Float = price
  |                      ^^^^^
  = help: read a number from the text: `price.to_float() ?? 0.0`
```

### the value of `x` must be Float, but this is Int

```binx
fn main() {
  let n = 3
  let x: Float = n
  print(x)
}
```

```text
error: the value of `x` must be Float, but this is Int
 --> app.bx:3:18
  |
3 |   let x: Float = n
  |                  ^
  = help: `n.to_float()`
```

### the default after `??` must be Decimal, but this is Int

```binx
fn main() {
  let discount: Decimal? = none
  print("{discount ?? 1 / 4}")
}
```

```text
error: the default after `??` must be Decimal, but this is Int
 --> app.bx:3:23
  |
3 |   print("{discount ?? 1 / 4}")
  |                       ^^^^^
  = help: `value.to_decimal()`
```

### the default after `??` must be Decimal, but this is Float

```binx
fn main() {
  let discount: Decimal? = none
  let half = 0.5
  print("{discount ?? half + 1}")
}
```

```text
error: the default after `??` must be Decimal, but this is Float
 --> app.bx:4:23
  |
4 |   print("{discount ?? half + 1}")
  |                       ^^^^^^^^
  = help: BinX never converts types on its own: convert the value, or change the declared type to Float
```

### the branches of this `if` have different types: Float and Decimal

```binx
fn main() {
  let price: Decimal = 2.0
  let half = 0.5
  print("{price > 1 ? half : price}")
}
```

```text
error: the branches of this `if` have different types: Float and Decimal
 --> app.bx:4:11
  |
4 |   print("{price > 1 ? half : price}")
  |           ^^^^^^^^^^^^^^^^^^^^^^^^
  = help: every branch must give a value of the same type: convert one of them (text from a number: "{n}"; a number from text: `s.to_int()`)
```

### the value of `x` must be Decimal, but this is Int

```binx
fn main() {
  let n = 3
  let x: Decimal = n
  print(x)
}
```

```text
error: the value of `x` must be Decimal, but this is Int
 --> app.bx:3:20
  |
3 |   let x: Decimal = n
  |                    ^
  = help: `n.to_decimal()`
```

### the value of `n` must be Int, but this is Float

```binx
fn main() {
  let x = 2.5
  let n: Int = x
  print(n)
}
```

```text
error: the value of `n` must be Int, but this is Float
 --> app.bx:3:16
  |
3 |   let n: Int = x
  |                ^
  = help: `x.to_int() ?? 0` (it drops the decimals), or declare it as Float
```

### this changes `stock` in the middle of a calculation

```binx
fn main() {
  var stock = 10
  let total = stock + (if stock > 5 {
    stock = 3
    stock
  } else {
    0
  })
  print(total)
}
```

```text
error: this changes `stock` in the middle of a calculation
 --> app.bx:4:5
  |
4 |     stock = 3
  |     ^^^^^^^^^
  = help: a calculation reads its values from left to right, so its result would depend on where `stock` is: change it on a line before, or store this value first: `let value = if ...`, then use `value`
```

### this changes `cities` in the middle of a calculation

```binx
fn main() {
  var cities = ["Montreal"]
  let n = cities.len() + (if cities.len() == 1 {
    cities.push("Laval")
    1
  } else {
    0
  })
  print(n)
}
```

```text
error: this changes `cities` in the middle of a calculation
 --> app.bx:4:5
  |
4 |     cities.push("Laval")
  |     ^^^^^^^^^^^^^^^^^^^^
  = help: a calculation reads its values from left to right, so its result would depend on where `cities` is: change it on a line before, or store this value first: `let value = if ...`, then use `value`
```

### this changes `stock` in the middle of a calculation

```binx
fn main() {
  var stock = {"latte": 3}
  let n = stock.len() + (if stock.has("latte") {
    stock.remove("latte")
    1
  } else {
    0
  })
  print(n)
}
```

```text
error: this changes `stock` in the middle of a calculation
 --> app.bx:4:5
  |
4 |     stock.remove("latte")
  |     ^^^^^^^^^^^^^^^^^^^^^
  = help: a calculation reads its values from left to right, so its result would depend on where `stock` is: change it on a line before, or store this value first: `let value = if ...`, then use `value`
```

### this changes `cities` in the middle of a calculation

```binx
fn main() {
  var cities = ["Montreal", "Laval"]
  let n = cities.len() + (if cities.len() == 2 {
    let last = cities.pop() ?? ""
    last.len()
  } else {
    0
  })
  print(n)
}
```

```text
error: this changes `cities` in the middle of a calculation
 --> app.bx:4:5
  |
4 |     let last = cities.pop() ?? ""
  |     ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^
  = help: a calculation reads its values from left to right, so its result would depend on where `cities` is: change it on a line before, or store this value first: `let value = if ...`, then use `value`
```

### this changes `total` in the middle of a calculation

```binx
fn main() {
  var total = 1
  total += if total > 0 {
    total = 100
    1
  } else {
    0
  }
  print(total)
}
```

```text
error: this changes `total` in the middle of a calculation
 --> app.bx:4:5
  |
4 |     total = 100
  |     ^^^^^^^^^^^
  = help: a calculation reads its values from left to right, so its result would depend on where `total` is: change it on a line before, or store this value first: `let value = if ...`, then use `value`
```

### `continue` in the middle of a calculation

```binx
fn main() {
  for i in 0..4 {
    let total = 100 + (if i == 2 {
      continue
    } else {
      i
    })
    print(total)
  }
}
```

```text
error: `continue` in the middle of a calculation
 --> app.bx:4:7
  |
4 |       continue
  |       ^^^^^^^^
  = help: the calculation would be left half done: store this value first, `let value = match ... { ... -> continue }`, then calculate with `value`
```

### `return` in the middle of a calculation

```binx
fn show(a: Int, b: Int) {
  print("{a} {b}")
}

fn main() {
  let n: Int? = none
  show(1, match n {
    some(v) -> v
    none -> return
  })
}
```

```text
error: `return` in the middle of a calculation
 --> app.bx:9:13
  |
9 |     none -> return
  |             ^^^^^^
  = help: the calculation would be left half done: store this value first, `let value = match ... { ... -> return }`, then calculate with `value`
```

### Truck has no method `drive`

```binx
type Truck {
  city: String = "Laval"
  stops: Int
}

fn main() {
  let t = Truck(stops: 3)
  t.drive()
}
```

```text
error: Truck has no method `drive`
 --> app.bx:8:5
  |
8 |   t.drive()
  |     ^^^^^
  = help: write it inside `type Truck`: `fn drive(self) {`
```

### field `id` is given twice

```binx
type Order {
  id: Int
  city: String = "Montreal"
}

fn main() {
  let o = Order(5, id: 6)
  print(o.city)
}
```

```text
error: field `id` is given twice
 --> app.bx:7:24
  |
7 |   let o = Order(5, id: 6)
  |                        ^
  = help: give each field one value
```

### `Order` has no field `town`

```binx
type Order {
  id: Int
  city: String = "Montreal"
}

fn main() {
  let o = Order(5, "Laval", town: "Longueuil")
  print(o.city)
}
```

```text
error: `Order` has no field `town`
 --> app.bx:7:29
  |
7 |   let o = Order(5, "Laval", town: "Longueuil")
  |                             ^^^^
  = help: its fields are: id, city
```

### `Invalid` is a kind of failure: look at it with `match`

```binx
fn read(n: Int) -> Int! {
  if n < 0 {
    return Invalid("below zero")
  }
  n
}

fn main() {
  let n = read(-1) catch e {
    if e.kind == Invalid {
      print("no")
    }
    0
  }
  print("{n}")
}
```

```text
error: `Invalid` is a kind of failure: look at it with `match`
  --> app.bx:10:18
   |
10 |     if e.kind == Invalid {
   |                  ^^^^^^^
   = help: `match e.kind { Invalid -> ...  _ -> ... }`, or handle only that kind where it happens: `find(id) catch Invalid { ... }`
```

### `unix` is a method of `Time`, not a function

```binx
import time

fn main() {
  let t = time.unix(5)
  print("{t.unix()}")
}
```

```text
error: `unix` is a method of `Time`, not a function
 --> app.bx:4:16
  |
4 |   let t = time.unix(5)
  |                ^^^^
  = help: did you mean `time.from_unix(...)`?
```

### unknown type `process.Process`

```binx
import process

fn wait(p: process.Process) {
  let _ = p.wait()
}

fn main() {
  wait(process.self())
}
```

```text
error: unknown type `process.Process`
 --> app.bx:3:12
  |
3 | fn wait(p: process.Process) {
  |            ^^^^^^^^^^^^^^^
  = help: it's written without the module: `Process`
```

### in single quotes, `{name}` isn't the value of `name`

```binx
fn main() {
  let name = "Ana"
  print("start {name}")
  print('Hello {name}')
}
```

```text
error: in single quotes, `{name}` isn't the value of `name`
 --> app.bx:4:9
  |
4 |   print('Hello {name}')
  |         ^^^^^^^^^^^^^^
  = help: write the text in double quotes to put the value in it; to keep `{name}` as it is, write it in double quotes as `\{name}`
```

### in single quotes, `{name}` isn't the value of `name`

```binx
fn main() {
  let name = "Ana"
  print('Hello {name}, you never used that name')
}
```

```text
error: in single quotes, `{name}` isn't the value of `name`
 --> app.bx:3:9
  |
3 |   print('Hello {name}, you never used that name')
  |         ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^
  = help: write the text in double quotes to put the value in it; to keep `{name}` as it is, write it in double quotes as `\{name}`
```

### in single quotes, `{order}` isn't the value of `order`

```binx
type Order {
  city: String
}

fn label(order: Order) -> String {
  'To: {order.city}'
}

fn main() {
  print(label(Order("Laval")))
}
```

```text
error: in single quotes, `{order}` isn't the value of `order`
 --> app.bx:6:3
  |
6 |   'To: {order.city}'
  |   ^^^^^^^^^^^^^^^^^^
  = help: write the text in double quotes to put the value in it; to keep `{order}` as it is, write it in double quotes as `\{order}`
```

### in single quotes, `{item}` isn't the value of `item`

```binx
fn main() {
  let items = ["latte"]
  let lines = fn(item: String) => '- {item}'
  print(lines(items[0]))
}
```

```text
error: in single quotes, `{item}` isn't the value of `item`
 --> app.bx:3:35
  |
3 |   let lines = fn(item: String) => '- {item}'
  |                                   ^^^^^^^^^^
  = help: write the text in double quotes to put the value in it; to keep `{item}` as it is, write it in double quotes as `\{item}`
```

## files

### `fs.write("notes.txt", "Montreal")` can fail, and nothing here handles that

```binx
import fs

fn main() {
  fs.write("notes.txt", "Montreal")
}
```

```text
error: `fs.write("notes.txt", "Montreal")` can fail, and nothing here handles that
 --> app.bx:4:3
  |
4 |   fs.write("notes.txt", "Montreal")
  |   ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^
  = help: simplest: change `fn main() {` to `fn main() -> ! {` and write `fs.write("notes.txt", "Montreal")?`; or handle it here: `fs.write("notes.txt", "Montreal") catch e { print(e.message) }`
```

### `fs.read("notes.txt")` gives a value or a failure, and both are thrown away

```binx
import fs

fn main() {
  fs.read("notes.txt")
}
```

```text
error: `fs.read("notes.txt")` gives a value or a failure, and both are thrown away
 --> app.bx:4:3
  |
4 |   fs.read("notes.txt")
  |   ^^^^^^^^^^^^^^^^^^^^
  = help: simplest: change `fn main() {` to `fn main() -> ! {` and write `fs.read("notes.txt")?`; or handle it here: `fs.read("notes.txt") catch e { print(e.message) }`
```

### `?` passes the error on to the caller, but `main` doesn't return a result

```binx
import fs

fn main() {
  let text = fs.read("notes.txt")?
  print(text)
}
```

```text
error: `?` passes the error on to the caller, but `main` doesn't return a result
 --> app.bx:4:14
  |
4 |   let text = fs.read("notes.txt")?
  |              ^^^^^^^^^^^^^^^^^^^^^
  = help: change `fn main() {` to `fn main() -> ! {`, so a failure stops the program with its message; or handle it here: `fs.read("notes.txt") catch e { print(e.message) }`
```

### the value of `text` must be String, but this is String!, which can be an error

```binx
import fs

fn main() {
  let text: String = fs.read("notes.txt")
  print(text)
}
```

```text
error: the value of `text` must be String, but this is String!, which can be an error
 --> app.bx:4:22
  |
4 |   let text: String = fs.read("notes.txt")
  |                      ^^^^^^^^^^^^^^^^^^^^
  = help: give a default for when it fails: `fs.read("notes.txt") ?? ""`; or handle the failure: `fs.read("notes.txt") catch e { ... }`
```

### function `fs.read_file` is not defined

```binx
import fs

fn main() {
  print(fs.read_file("notes.txt") ?? "")
}
```

```text
error: function `fs.read_file` is not defined
 --> app.bx:4:12
  |
4 |   print(fs.read_file("notes.txt") ?? "")
  |            ^^^^^^^^^
  = help: check the spelling; docs/stdlib.md lists what `fs` offers
```

### the value of `url` must be String, but this is String?

```binx
import env

fn main() {
  let url: String = env.get("DATABASE_URL")
  print(url)
}
```

```text
error: the value of `url` must be String, but this is String?
 --> app.bx:4:21
  |
4 |   let url: String = env.get("DATABASE_URL")
  |                     ^^^^^^^^^^^^^^^^^^^^^^^
  = help: `env.get("DATABASE_URL")` might be none: give a default, `env.get("DATABASE_URL") ?? ""`, or check it with `match env.get("DATABASE_URL") { some(v) -> ...  none -> ... }`
```

### `?` needs a result (`T!`) on its left, but this is String?

```binx
import env

fn load() -> String! {
  env.get("CITY")?
}

fn main() {
  print(load() ?? "Laval")
}
```

```text
error: `?` needs a result (`T!`) on its left, but this is String?
 --> app.bx:4:3
  |
4 |   env.get("CITY")?
  |   ^^^^^^^^^^^^^^^^
  = help: this is an optional: give a default with `??`, or handle none with `match`
```

### `env.load()` can fail, and nothing here handles that

```binx
import env

fn main() {
  env.load()
}
```

```text
error: `env.load()` can fail, and nothing here handles that
 --> app.bx:4:3
  |
4 |   env.load()
  |   ^^^^^^^^^^
  = help: simplest: change `fn main() {` to `fn main() -> ! {` and write `env.load()?`; or handle it here: `env.load() catch e { print(e.message) }`
```

### `c.receive()` may give a failure (Int!?), and nothing looks at it

```binx
// (Of a list too: `xs.pop()`, `xs.remove_at(i)`.)
fn load(n: Int) -> Int! {
  if n < 0 {
    return Invalid("no")
  }
  n
}

fn main() {
  let c: Channel[Int!] = channel(1)
  c.send(load(-1))
  c.receive()
}
```

```text
error: `c.receive()` may give a failure (Int!?), and nothing looks at it
  --> app.bx:12:3
   |
12 |   c.receive()
   |   ^^^^^^^^^^^
   = help: keep it and look at it: `match c.receive() {` with `some(r) -> ...` and `none -> ...`; to ignore it on purpose, write `let _ = c.receive()`
```

### `m.pop()` may give a failure (Int!?), and nothing looks at it

```binx
fn load(n: Int) -> Int! {
  if n < 0 {
    return Invalid("no")
  }
  n
}

fn main() {
  var m = [load(1)]
  m.pop()
}
```

```text
error: `m.pop()` may give a failure (Int!?), and nothing looks at it
  --> app.bx:10:3
   |
10 |   m.pop()
   |   ^^^^^^^
   = help: keep it and look at it: `match m.pop() {` with `some(r) -> ...` and `none -> ...`; to ignore it on purpose, write `let _ = m.pop()`
```

## generics

### `f` would need copies for ever longer types, without end (in `f[List[List[List[List[List[List[List[List[List[List[List[List[List[List[List[List[List[List[List[List[List[List[Int]]]]]]]]]]]]]]]]]]]]]]]`)

```binx
fn f[T](x: T) -> T {
  let xs: List[List[T]] = [[x]]
  let y = f(xs)
  x
}

fn main() {
  print("{f(1)}")
}
```

```text
error: `f` would need copies for ever longer types, without end (in `f[List[List[List[List[List[List[List[List[List[List[List[List[List[List[List[List[List[List[List[List[List[List[Int]]]]]]]]]]]]]]]]]]]]]]]`)
 --> app.bx:3:11
  |
3 |   let y = f(xs)
  |           ^
  = help: inside `f`, something uses it again with a type made from its own, like `f[List[T]]`: use it there with `T` itself
```

### nothing here tells what `T` of `none_of[T]` is

```binx
fn none_of[T]() -> List[T] {
  []
}

fn main() {
  let x = none_of()
  print("{x.len()}")
}
```

```text
error: nothing here tells what `T` of `none_of[T]` is
 --> app.bx:6:11
  |
6 |   let x = none_of()
  |           ^^^^^^^
  = help: say it where the value goes: `let found: ... = none_of(...)`
```

### nothing here tells what `T` of `none_of[T]` is

```binx
fn none_of[T](_why: String) -> List[T] {
  []
}

fn main() {
  let xs = [none_of("a"), none_of("b")]
  print("{xs.len()}")
}
```

```text
error: nothing here tells what `T` of `none_of[T]` is
 --> app.bx:6:13
  |
6 |   let xs = [none_of("a"), none_of("b")]
  |             ^^^^^^^
  = help: say it where the value goes: `let found: ... = none_of(...)`
```

### the items of this list have different types: List[Int] and List[String]

```binx
fn one_of[T](x: T) -> List[T] {
  [x]
}

fn none_of[T](_why: String) -> List[T] {
  []
}

fn main() {
  let xs = [none_of("a"), one_of(1), one_of("b")]
  print("{xs.len()}")
}
```

```text
error: the items of this list have different types: List[Int] and List[String]
  --> app.bx:10:12
   |
10 |   let xs = [none_of("a"), one_of(1), one_of("b")]
   |            ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^
   = help: every branch must give a value of the same type: convert one of them (text from a number: "{n}"; a number from text: `s.to_int()`)
```

### argument 2 of `first_or` must be String, but this is Int

```binx
fn first_or[T](items: List[T], fallback: T) -> T {
  items.first() ?? fallback
}

fn main() {
  print(first_or(["a"], 5))
}
```

```text
error: argument 2 of `first_or` must be String, but this is Int
 --> app.bx:6:25
  |
6 |   print(first_or(["a"], 5))
  |                         ^
  = help: turn it into text: `"{5}"`
```

### `Page` needs to know which type it's for

```binx
type Page[T] {
  items: List[T]
}

fn show(p: Page) {
  print("{p.items.len()}")
}

fn main() {
  show(Page([1]))
}
```

```text
error: `Page` needs to know which type it's for
 --> app.bx:5:12
  |
5 | fn show(p: Page) {
  |            ^^^^
  = help: it's declared as `Page[T]`: write, say, `Page[Int]`
```

### `+` cannot be used with T and T

```binx
fn sum[T](a: T, b: T) -> T {
  a + b
}

fn main() {
  print("{sum(1, 2)}")
}
```

```text
error: `+` cannot be used with T and T
 --> app.bx:2:3
  |
2 |   a + b
  |   ^^^^^
  = help: `T` can be any type here: to calculate with it, write `[T: Number]` (Int, Float, Decimal)
```

### T has no method `nope`

```binx
fn never[T](x: T) -> Int {
  x.nope()
}

fn main() {
  print("ok")
}
```

```text
error: T has no method `nope`
 --> app.bx:2:5
  |
2 |   x.nope()
  |     ^^^^
  = help: `T` can be any type here: say what it must have, `interface Named { fn nope(self) -> String }`, then ask for one that does, `[T: Named]`
```

### cannot put T into a string

```binx
fn text[T](x: T) -> String {
  "{x}"
}

fn main() {
  print(text(1))
}
```

```text
error: cannot put T into a string
 --> app.bx:2:5
  |
2 |   "{x}"
  |     ^
  = help: `T` can be any type here: `[T: Ordered]` has only numbers and text; or ask for an interface with a function that gives the text
```

### a Map key can't be K

```binx
fn index[K, V](items: List[V], key: fn(V) -> K) -> Map[K, V] {
  var out: Map[K, V] = {}
  for i in items {
    out[key(i)] = i
  }
  out
}

fn main() {
  print("{index([1], fn(x) => x).len()}")
}
```

```text
error: a Map key can't be K
 --> app.bx:1:56
  |
1 | fn index[K, V](items: List[V], key: fn(V) -> K) -> Map[K, V] {
  |                                                        ^
  = help: `K` can be any type here: to use it as a Map key, write `[K: Key]` (Int, String)
```

### `same[T]` must return T, but its body ends with a value of type Int

```binx
fn same[T](a: T) -> T {
  5
}

fn main() {
  print("{same(1)}")
}
```

```text
error: `same[T]` must return T, but its body ends with a value of type Int
 --> app.bx:2:3
  |
2 |   5
  |   ^
  = help: the last expression of a function is its result; every `if` used as a result needs an `else`
```

### type `Bad` contains itself, so it could never be created

```binx
type Box[T] {
  x: T
}

type Bad {
  b: Box[Bad]
}

fn show(b: Bad) {
  print("bad")
}

fn main() {
}
```

```text
error: type `Bad` contains itself, so it could never be created
 --> app.bx:5:6
  |
5 | type Bad {
  |      ^^^
  = help: make the field optional (like `next: Node?`) or a list
```

### `T` already stands for a type of `Page`

```binx
type Page[T] {
  items: List[T]

  fn map[T](self, change: fn(T) -> T) -> Page[T] {
    self
  }
}

fn main() {
  print("{Page([1]).items.len()}")
}
```

```text
error: `T` already stands for a type of `Page`
 --> app.bx:4:10
  |
4 |   fn map[T](self, change: fn(T) -> T) -> Page[T] {
  |          ^
  = help: give this one another name, like `U`; or remove it, if it's the `T` of `Page[T]`
```

### `double` is for many types, and nothing here tells which one

```binx
fn double[T: Number](x: T) -> T {
  x + x
}

fn main() {
  let f = double
  print("{f(2)}")
}
```

```text
error: `double` is for many types, and nothing here tells which one
 --> app.bx:6:11
  |
6 |   let f = double
  |           ^^^^^^
  = help: give a function that calls it: `fn(x) => double(x)`; or say the type: `let f: fn(Int) -> Int = double`
```

### `#[Model]` can't be on `Box[T]`, which is many types

```binx
#[Mark]
type Model {
  table: String = ""
}

#[Model(table: "boxes")]
type Box[T] {
  item: T
}

fn main() {
  print("{Box(1).item}")
}
```

```text
error: `#[Model]` can't be on `Box[T]`, which is many types
 --> app.bx:6:1
  |
6 | #[Model(table: "boxes")]
  | ^^^^^^^^^^^^^^^^^^^^^^^^
  = help: put the mark on a type without `[...]`, and use that one inside this
```

### this list of types is empty

```binx
type Page[] {
  items: List[Int]
}

fn main() {
}
```

```text
error: this list of types is empty
 --> app.bx:1:11
  |
1 | type Page[] {
  |           ^
  = help: name the type that each use decides, `Page[T]`, or take the `[]` out
```

### `item` stands for a type, so it starts with a capital letter

```binx
fn first[item](items: List[item]) -> item? {
  items.first()
}

fn main() {
}
```

```text
error: `item` stands for a type, so it starts with a capital letter
 --> app.bx:1:10
  |
1 | fn first[item](items: List[item]) -> item? {
  |          ^^^^
  = help: one letter is usual: `first[T]`
```

### `T` is listed twice

```binx
type Pair[T, T] {
  a: T
}

fn main() {
}
```

```text
error: `T` is listed twice
 --> app.bx:1:14
  |
1 | type Pair[T, T] {
  |              ^
  = help: give each type its own letter: `Pair[K, V]`
```

### `City` does not take a type argument

```binx
type City {
  name: String
}

fn show(c: City[Int]) {
  print(c.name)
}

fn main() {
}
```

```text
error: `City` does not take a type argument
 --> app.bx:5:12
  |
5 | fn show(c: City[Int]) {
  |            ^^^^^^^^^
  = help: only `List[T]`, `Map[K, V]`, `Channel[T]` and `Received[T]` take them, and types declared with one, like `type Page[T] { ... }`
```

### `first` takes 1 argument(s), but 2 were given

```binx
fn first[T](items: List[T]) -> T? {
  items.first()
}

fn main() {
  print("{first([1], 2) ?? 0}")
}
```

```text
error: `first` takes 1 argument(s), but 2 were given
 --> app.bx:6:11
  |
6 |   print("{first([1], 2) ?? 0}")
  |           ^^^^^^^^^^^^^
  = help: it is declared as `fn first(List[T])`
```

### type `Page` is defined twice

```binx
type Page[T] {
  a: T
}

type Page {
  b: Int
}

fn main() {
}
```

```text
error: type `Page` is defined twice
 --> app.bx:1:6
  |
1 | type Page[T] {
  |      ^^^^
  = help: rename one of them
```

### function `same` is defined twice

```binx
fn same[T](a: T) -> T {
  a
}

fn same(a: Int) -> Int {
  a
}

fn main() {
}
```

```text
error: function `same` is defined twice
 --> app.bx:5:4
  |
5 | fn same(a: Int) -> Int {
  |    ^^^^
  = help: rename one of them: BinX has no overloading, so each function name is used once per file
```

### `sum` needs a Number, but this is Bool

```binx
fn sum[T: Number](a: T, b: T) -> T {
  a + b
}

fn main() {
  print("{sum(true, false)}")
}
```

```text
error: `sum` needs a Number, but this is Bool
 --> app.bx:6:11
  |
6 |   print("{sum(true, false)}")
  |           ^^^
  = help: a Number is one of Int, Float, Decimal
```

### `<` cannot be used with T and T

```binx
fn less[T](a: T, b: T) -> Bool {
  a < b
}

fn main() {
}
```

```text
error: `<` cannot be used with T and T
 --> app.bx:2:3
  |
2 |   a < b
  |   ^^^^^
  = help: `T` can be any type here: to compare it with `<`, write `[T: Ordered]` (Int, Float, Decimal, String)
```

### `Page` takes 1 type(s), but 2 were given

```binx
type Page[T] {
  items: List[T]
}

fn show(p: Page[Int, Int]) {
  print("{p.items.len()}")
}

fn main() {
}
```

```text
error: `Page` takes 1 type(s), but 2 were given
 --> app.bx:5:12
  |
5 | fn show(p: Page[Int, Int]) {
  |            ^^^^^^^^^^^^^^
  = help: it's declared as `Page[T]`
```

### `f` would need copies for ever longer types, without end (in `f[fn() -> fn() -> fn() -> fn() -> fn() -> fn() -> fn() -> fn() -> fn() -> fn() -> fn() -> fn() -> fn() -> fn() -> fn() -> fn() -> fn() -> fn() -> fn() -> fn() -> fn() -> fn() -> fn() -> Int]`)

```binx
fn f[T](x: T, n: Int) -> Int {
  n == 0 ? 0 : f(fn() => x, n - 1)
}

fn main() {
  print(f(1, 2))
}
```

```text
error: `f` would need copies for ever longer types, without end (in `f[fn() -> fn() -> fn() -> fn() -> fn() -> fn() -> fn() -> fn() -> fn() -> fn() -> fn() -> fn() -> fn() -> fn() -> fn() -> fn() -> fn() -> fn() -> fn() -> fn() -> fn() -> fn() -> fn() -> Int]`)
 --> app.bx:2:16
  |
2 |   n == 0 ? 0 : f(fn() => x, n - 1)
  |                ^
  = help: inside `f`, something uses it again with a type made from its own, like `f[List[T]]`: use it there with `T` itself
```

### `f` would need copies for ever longer types, without end (in `f[fn(fn(fn(fn(Int) -> Int) -> fn(Int) -> Int) -> fn(fn(Int) -> Int) -> fn(Int) -> Int) -> fn(fn(fn(Int) -> Int) -> fn(Int) -> Int) -> fn(fn(Int) -> Int) -> fn(Int) -> Int]`)

```binx
fn f[T](x: T, n: Int) -> Int {
  n == 0 ? 0 : f(fn(y: T) => y, n - 1)
}

fn main() {
  print(f(1, 2))
}
```

```text
error: `f` would need copies for ever longer types, without end (in `f[fn(fn(fn(fn(Int) -> Int) -> fn(Int) -> Int) -> fn(fn(Int) -> Int) -> fn(Int) -> Int) -> fn(fn(fn(Int) -> Int) -> fn(Int) -> Int) -> fn(fn(Int) -> Int) -> fn(Int) -> Int]`)
 --> app.bx:2:16
  |
2 |   n == 0 ? 0 : f(fn(y: T) => y, n - 1)
  |                ^
  = help: inside `f`, something uses it again with a type made from its own, like `f[List[T]]`: use it there with `T` itself
```

### unknown type `Bax`

```binx
type Box[T] {
  item: T
}

fn main() {
  let b: Bax[Int] = Box(1)
  print(b.item)
}
```

```text
error: unknown type `Bax`
 --> app.bx:6:10
  |
6 |   let b: Bax[Int] = Box(1)
  |          ^^^^^^^^
  = help: built-in types are Int, Bool, String and List[T]; declare your own with `type`
```

## imports

### `import math as math` gives `math` the name it already has

```binx
import math as math

fn main() {
  print(math.pi())
}
```

```text
error: `import math as math` gives `math` the name it already has
 --> app.bx:1:16
  |
1 | import math as math
  |                ^^^^
  = help: write `import math`
```

### `json` is the name of a standard module

```binx
import math as json

fn main() {
  print(json.pi())
}
```

```text
error: `json` is the name of a standard module
 --> app.bx:1:16
  |
1 | import math as json
  |                ^^^^
  = help: pick another name for `math`, so `json.` always means the standard `json` (docs/stdlib.md)
```

### `math` is already imported as `m`

```binx
import math as m
import math

fn main() {
  print(m.pi())
}
```

```text
error: `math` is already imported as `m`
 --> app.bx:2:8
  |
2 | import math
  |        ^^^^
  = help: one name per module in a file: remove this line and write `m.` there
```

### `m` is imported twice

```binx
import math as m
import base64 as m

fn main() {
  print(m.pi())
}
```

```text
error: `m` is imported twice
 --> app.bx:2:18
  |
2 | import base64 as m
  |                  ^
  = help: each module is imported once per file: remove one of the two lines
```

### `pi` is listed twice

```binx
import math.{pi, pi}

fn main() {
  print(pi())
}
```

```text
error: `pi` is listed twice
 --> app.bx:1:18
  |
1 | import math.{pi, pi}
  |                  ^^
  = help: remove one of them: `import math.{pi}`
```

### no names between the braces of `import math.{}`

```binx
import math.{}

fn main() {
  print(math.pi())
}
```

```text
error: no names between the braces of `import math.{}`
 --> app.bx:1:13
  |
1 | import math.{}
  |             ^
  = help: list what to use without `math.`, like `import math.{name}`, or write `import math`
```

### a name in braces keeps its name

```binx
import base64.{encode as e64}

fn main() {
  print(e64("a".to_bytes()))
}
```

```text
error: a name in braces keeps its name
 --> app.bx:1:23
  |
1 | import base64.{encode as e64}
  |                       ^^
  = help: give the file another one: `import base64 as other`, then write `other.encode` (when `encode` is a file in the folder `base64`: `import base64.encode as other`)
```

### an import takes a list of names or a new name, not both

```binx
import math.{pi} as m

fn main() {
  print(pi())
}
```

```text
error: an import takes a list of names or a new name, not both
 --> app.bx:1:18
  |
1 | import math.{pi} as m
  |                  ^^
  = help: pick one: `import math.{...}` to use those names alone, or `import math as m` to call the module `m`
```

### `math` has no `pie`

```binx
import math.{pie}

fn main() {
  print(pie())
}
```

```text
error: `math` has no `pie`
 --> app.bx:1:14
  |
1 | import math.{pie}
  |              ^^^
  = help: did you mean `pi`?
```

### `pi` is both imported from `math` and a function of this file

```binx
import math.{pi}

fn pi() -> Float {
  3.0
}

fn main() {
  print(pi())
}
```

```text
error: `pi` is both imported from `math` and a function of this file
 --> app.bx:1:14
  |
1 | import math.{pi}
  |              ^^
  = help: each name means one thing in a file: remove `pi` from the braces and write `math.pi`, or rename yours
```

### `print` is built into BinX

```binx
import math.{print}

fn main() {
  print(1)
}
```

```text
error: `print` is built into BinX
 --> app.bx:1:14
  |
1 | import math.{print}
  |              ^^^^^
  = help: a listed name can't hide it: remove `print` from the braces and write `math.print`
```

### `pi` is imported from `math` in this file

```binx
import math.{pi}

fn main() {
  let pi = 3
  print(pi)
}
```

```text
error: `pi` is imported from `math` in this file
 --> app.bx:4:7
  |
4 |   let pi = 3
  |       ^^
  = help: a variable can't have an imported name, or `pi` would mean two things here: pick another name
```

### `tau` is imported but never used

```binx
import math.{pi, tau}

fn main() {
  print(pi())
}
```

```text
error: `tau` is imported but never used
 --> app.bx:1:18
  |
1 | import math.{pi, tau}
  |                  ^^^
  = help: remove `tau` from the braces of the `import` line (`binx check --fix` can do this)

1 piece of unused or unreachable code: run `binx check --fix app.bx` to see the fix and apply it
```

### `encode` is imported from both `base64` and `json`

```binx
import base64.{encode}
import json.{encode}

fn main() {
  print(encode("x".to_bytes()))
}
```

```text
error: `encode` is imported from both `base64` and `json`
 --> app.bx:2:14
  |
2 | import json.{encode}
  |              ^^^^^^
  = help: take it from one of them, and write the other as `json.encode`
```

### `base64` is already imported as `b64`

```binx
import base64 as b64
import base64.{encode}

fn main() {
  print(encode("x".to_bytes()))
}
```

```text
error: `base64` is already imported as `b64`
 --> app.bx:2:8
  |
2 | import base64.{encode}
  |        ^^^^^^
  = help: one name per module in a file: remove this line and write `b64.` there
```

### BinX has no `from`

```binx
from math import pi

fn main() {
  print(pi())
}
```

```text
error: BinX has no `from`
 --> app.bx:1:1
  |
1 | from math import pi
  | ^^^^
  = help: modules come in with `import`: `import stats`, then `stats.average(xs)`; `import stats.{average}` to write `average(xs)`; `import stats as s` to call it `s`
```

### module `math` is not imported

```binx
import math as m

fn main() {
  print(math.pi())
}
```

```text
error: module `math` is not imported
 --> app.bx:4:9
  |
4 |   print(math.pi())
  |         ^^^^
  = help: add `import math` at the top of the file
```

### `math` is imported twice

```binx
import math
import math

fn main() {
  print(math.pi())
}
```

```text
error: `math` is imported twice
 --> app.bx:2:8
  |
2 | import math
  |        ^^^^
  = help: each module is imported once per file: remove one of the two lines
```

### `math` has no `json`

```binx
import json
import math.{json}

fn main() {
  print(json.encode(1))
}
```

```text
error: `math` has no `json`
 --> app.bx:2:14
  |
2 | import math.{json}
  |              ^^^^
  = help: functions, types and constants of `math` can be listed; methods are called on a value
```

### `time` has no `Monday`

```binx
import time.{Monday}

fn main() {
  print(time.Monday)
}
```

```text
error: `time` has no `Monday`
 --> app.bx:1:14
  |
1 | import time.{Monday}
  |              ^^^^^^
  = help: `Monday` is a case of `Weekday`: import the type (`import time.{Weekday}`); its cases are written `time.Monday`
```

### `time` has no `in_zone`

```binx
import time.{in_zone}

fn main() {
  print(1)
}
```

```text
error: `time` has no `in_zone`
 --> app.bx:1:14
  |
1 | import time.{in_zone}
  |              ^^^^^^^
  = help: functions, types and constants of `time` can be listed; methods are called on a value
```

### `time` has no `Durration`

```binx
import time.{Durration}

fn main() {
  print(1)
}
```

```text
error: `time` has no `Durration`
 --> app.bx:1:14
  |
1 | import time.{Durration}
  |              ^^^^^^^^^
  = help: did you mean `Duration`?
```

### `limit` is not declared

```binx
fn main() {
  print(limit.per_minute(5))
}
```

```text
error: `limit` is not declared
 --> app.bx:2:9
  |
2 |   print(limit.per_minute(5))
  |         ^^^^^
  = help: declare it before using it: `let limit = ...`; or, if you mean the official package, `import limit` at the top of the file (`binx add github.com/binx-packages/limit` brings it)
```

### module `limit` not found

```binx
import limit

fn main() {
  print(limit.per_minute(5))
}
```

```text
error: module `limit` not found
 --> app.bx:1:8
  |
1 | import limit
  |        ^^^^^
  = help: it's an official package: `binx add github.com/binx-packages/limit` in this folder brings it (or create `limit.bx` next to this file, for one of your own)
```

### this belongs to `math`, and constants never change

```binx
import math

fn main() {
  math.pi += 1.0
}
```

```text
error: this belongs to `math`, and constants never change
 --> app.bx:4:3
  |
4 |   math.pi += 1.0
  |   ^^^^^^^
  = help: for a value that changes, copy it to a variable: `var count = ...`
```

## interfaces

### FileCache implements `Cache`, but has no `put`

```binx
interface Cache {
  fn get(self, key: String) -> String?
  fn put(self, key: String, value: String) -> !
}

type FileCache implements Cache {
  folder: String

  fn get(self, key: String) -> String? {
    none
  }
}

fn main() {
}
```

```text
error: FileCache implements `Cache`, but has no `put`
 --> app.bx:6:27
  |
6 | type FileCache implements Cache {
  |                           ^^^^^
  = help: add it: `fn put(self, key: String, value: String) -> ! { ... }`
```

### `price` of Order isn't the one that `Priced` needs

```binx
interface Priced {
  fn price(self) -> Int
}

type Order implements Priced {
  total: Int

  fn price(self) -> String {
    "{self.total}"
  }
}

fn main() {
}
```

```text
error: `price` of Order isn't the one that `Priced` needs
 --> app.bx:8:6
  |
8 |   fn price(self) -> String {
  |      ^^^^^
  = help: `Priced` says `fn price(self) -> Int`, but this is `fn price(self) -> String`
```

### argument 1 of `show` must be Priced, but this is Order

```binx
interface Priced {
  fn price(self) -> Int
}

type Order {
  total: Int

  fn price(self) -> Int {
    self.total
  }
}

fn show(p: Priced) {
  print("{p.price()}")
}

fn main() {
  show(Order(5))
}
```

```text
error: argument 1 of `show` must be Priced, but this is Order
  --> app.bx:18:8
   |
18 |   show(Order(5))
   |        ^^^^^^^^
   = help: say that it does, and give it the functions of `Priced`: `type Order implements Priced {`
```

### `total` needs a type that implements `Priced`, but City doesn't

```binx
interface Priced {
  fn price(self) -> Int
}

type City {
  name: String
}

fn total[T: Priced](items: List[T]) -> Int {
  var sum = 0
  for i in items {
    sum += i.price()
  }
  sum
}

fn main() {
  print("{total([City("Laval")])}")
}
```

```text
error: `total` needs a type that implements `Priced`, but City doesn't
  --> app.bx:18:11
   |
18 |   print("{total([City("Laval")])}")
   |           ^^^^^
   = help: say that it does, and give it the functions of `Priced`: `type City implements Priced {`
```

### T has no method `price`

```binx
interface Priced {
  fn price(self) -> Int
}

fn plain[T](item: T) -> Int {
  item.price()
}

fn main() {
}
```

```text
error: T has no method `price`
 --> app.bx:6:8
  |
6 |   item.price()
  |        ^^^^^
  = help: `T` can be any type here: ask for one that has it, `[T: Priced]`
```

### unknown type `Prised`

```binx
interface Priced {
  fn price(self) -> Int
}

type Order implements Prised {
  total: Int
}

fn main() {
}
```

```text
error: unknown type `Prised`
 --> app.bx:5:23
  |
5 | type Order implements Prised {
  |                       ^^^^^^
  = help: built-in types are Int, Bool, String and List[T]; declare your own with `type`
```

### a `Priced` can be any type that implements it, so `match` can't list them

```binx
interface Priced {
  fn price(self) -> Int
}

type Order implements Priced {
  total: Int

  fn price(self) -> Int {
    self.total
  }
}

fn main() {
  let p: Priced = Order(1)
  match p {
    Order(t) -> print("{t}")
    _ -> print("no")
  }
}
```

```text
error: a `Priced` can be any type that implements it, so `match` can't list them
  --> app.bx:15:9
   |
15 |   match p {
   |         ^
   = help: add a function to `Priced`, and let each type give its own answer; or use an `enum`, whose cases are all known
```

### interface Priced cannot be converted to JSON

```binx
import json

interface Priced {
  fn price(self) -> Int
}

type Order implements Priced {
  total: Int

  fn price(self) -> Int {
    self.total
  }
}

fn main() {
  let p: Priced = Order(1)
  print(json.encode(p))
}
```

```text
error: interface Priced cannot be converted to JSON
  --> app.bx:17:21
   |
17 |   print(json.encode(p))
   |                     ^
   = help: it can be any type that implements it: give the interface a function for this, like `fn to_json(self) -> String`, and let each type answer with `json.encode(self)`
```

### City isn't an interface

```binx
type City {
  name: String
}

type Order implements City {
  total: Int
}

fn main() {
}
```

```text
error: City isn't an interface
 --> app.bx:5:23
  |
5 | type Order implements City {
  |                       ^^^^
  = help: `implements` names what a type can do, declared with `interface Priced { fn price(self) -> Int }`
```

### Order says twice that it implements `Priced`

```binx
interface Priced {
  fn price(self) -> Int
}

type Order implements Priced, Priced {
  total: Int

  fn price(self) -> Int {
    self.total
  }
}

fn main() {
}
```

```text
error: Order says twice that it implements `Priced`
 --> app.bx:5:31
  |
5 | type Order implements Priced, Priced {
  |                               ^^^^^^
  = help: once is enough: remove one of them
```

### `Priced` asks for nothing

```binx
interface Priced {
}

fn main() {
}
```

```text
error: `Priced` asks for nothing
 --> app.bx:1:11
  |
1 | interface Priced {
  |           ^^^^^^
  = help: write the functions a type must have, one per line: `fn price(self) -> Int`
```

### an interface holds functions, but this is `cents`

```binx
interface Priced {
  cents: Int
}

fn main() {
}
```

```text
error: an interface holds functions, but this is `cents`
 --> app.bx:2:3
  |
2 |   cents: Int
  |   ^^^^^
  = help: say what a type must be able to do: `fn price(self) -> Int`. Fields stay in the types: a function gives their value
```

### a function of an interface starts with `self`

```binx
interface Priced {
  fn price() -> Int
}

fn main() {
}
```

```text
error: a function of an interface starts with `self`
 --> app.bx:2:6
  |
2 |   fn price() -> Int
  |      ^^^^^
  = help: write `fn price(self, ...)`: it's called on a value
```

### a function of an interface can't be private

```binx
interface Priced {
  private fn price(self) -> Int
}

fn main() {
}
```

```text
error: a function of an interface can't be private
 --> app.bx:2:14
  |
2 |   private fn price(self) -> Int
  |              ^^^^^
  = help: an interface is what others may call: take `private` out
```

### a function of an interface can't have types of its own

```binx
interface Boxed {
  fn put[T](self, item: T)
}

fn main() {
}
```

```text
error: a function of an interface can't have types of its own
 --> app.bx:2:6
  |
2 |   fn put[T](self, item: T)
  |      ^^^
  = help: give them to the interface: `interface Boxed[T]`
```

### Priced is an interface itself

```binx
interface Priced {
  fn price(self) -> Int
}

interface Sold {
  fn sold(self) -> Bool
}

extend Priced implements Sold {
  fn sold(self) -> Bool {
    true
  }
}

fn main() {
}
```

```text
error: Priced is an interface itself
 --> app.bx:9:26
  |
9 | extend Priced implements Sold {
  |                          ^^^^
  = help: a type implements interfaces: name both after the type, `implements Cache, Counter`
```

### `price` is private, but `Priced` offers it to everyone

```binx
interface Priced {
  fn price(self) -> Int
}

type Order implements Priced {
  total: Int

  private fn price(self) -> Int {
    self.total
  }
}

fn main() {
}
```

```text
error: `price` is private, but `Priced` offers it to everyone
 --> app.bx:8:14
  |
8 |   private fn price(self) -> Int {
  |              ^^^^^
  = help: take `private` out
```

### BinX has no `trait`

```binx
trait Priced {
  fn price(self) -> Int
}

fn main() {
}
```

```text
error: BinX has no `trait`
 --> app.bx:1:1
  |
1 | trait Priced {
  | ^^^^^
  = help: say which functions a type must have with `interface`: `interface Priced { fn name(self) -> String }`, then `type Order implements Priced { ... }`
```

### `impl` is a reserved word in edition 2027

```binx
interface Priced {
  fn price(self) -> Int
}

type Order {
  total: Int
}

impl Priced for Order {
}

fn main() {
}
```

```text
error: `impl` is a reserved word in edition 2027
 --> app.bx:9:1
  |
9 | impl Priced for Order {
  | ^^^^
  = help: a BinX type says what it implements itself, `type Order implements Priced { ... }`, or `extend shop.Order implements Priced { ... }` for one of another file; as a name, call it for example `impl_` (`binx upgrade --fix` renames it everywhere)

1 name uses a word reserved in edition 2027: `binx upgrade --fix` renames it
```

### `Sold` is an interface, and types implement those

```binx
interface Sold implements Priced {
  fn sold(self) -> Bool
}

interface Priced {
  fn price(self) -> Int
}

fn main() {
}
```

```text
error: `Sold` is an interface, and types implement those
 --> app.bx:1:16
  |
1 | interface Sold implements Priced {
  |                ^^^^^^^^^^
  = help: a type can say several: `type Order implements Sold, Shown { ... }`
```

### `Priced` is an interface: it has no values of its own

```binx
interface Priced {
  fn price(self) -> Int
}

fn main() {
  let p = Priced(1)
  print("{p.price()}")
}
```

```text
error: `Priced` is an interface: it has no values of its own
 --> app.bx:6:11
  |
6 |   let p = Priced(1)
  |           ^^^^^^
  = help: create a value of a type that implements it, and say where it goes: `let x: Priced = ...`
```

### `add` of Simple isn't the one that `Counter` needs

```binx
interface Counter {
  fn add(self, n: Int)
}

type Simple implements Counter {
  n: Int

  var fn add(self, n: Int) {
    self.n += n
  }
}

fn main() {
}
```

```text
error: `add` of Simple isn't the one that `Counter` needs
 --> app.bx:8:10
  |
8 |   var fn add(self, n: Int) {
  |          ^^^
  = help: `Counter` says `fn add(self, n: Int)`, but this is `var fn add(self, n: Int)`
```

### argument 1 of `total` must be List[Priced], but this is List[Order]

```binx
interface Priced {
  fn price(self) -> Int
}

type Order implements Priced {
  total: Int

  fn price(self) -> Int {
    self.total
  }
}

fn total(items: List[Priced]) -> Int {
  items.len()
}

fn main() {
  let orders = [Order(1)]
  print("{total(orders)}")
}
```

```text
error: argument 1 of `total` must be List[Priced], but this is List[Order]
  --> app.bx:19:17
   |
19 |   print("{total(orders)}")
   |                 ^^^^^^
   = help: every Order is a Priced, but this list only takes Order: say what it's for where it's made, `let items: List[Priced] = [...]`; or let the function take a list of any one type, `[T: Priced](items: List[T])`
```

### argument 1 of `show` must be Priced, but this is Int

```binx
interface Priced {
  fn price(self) -> Int
}

fn show(p: Priced) {
  print("{p.price()}")
}

fn main() {
  show(5)
}
```

```text
error: argument 1 of `show` must be Priced, but this is Int
  --> app.bx:10:8
   |
10 |   show(5)
   |        ^
   = help: from here, give it the functions of `Priced`: `extend Int implements Priced { ... }`
```

### expected `{` to start the fields of `Order`, found `extends`

```binx
interface Priced {
  fn price(self) -> Int
}

type Order extends Priced {
  total: Int
}

fn main() {
}
```

```text
error: expected `{` to start the fields of `Order`, found `extends`
 --> app.bx:5:12
  |
5 | type Order extends Priced {
  |            ^^^^^^^
  = help: a block is written in braces: `if total > 0 {` ... `}`
```

### Priced has no field `total`

```binx
interface Priced {
  fn price(self) -> Int
}

type Order implements Priced {
  total: Int

  fn price(self) -> Int {
    self.total
  }
}

fn main() {
  let p: Priced = Order(1)
  print("{p.total}")
}
```

```text
error: Priced has no field `total`
  --> app.bx:15:13
   |
15 |   print("{p.total}")
   |             ^^^^^
   = help: only your own types (declared with `type`) have fields
```

### `Box` needs a type that implements `Shown`, but Own doesn't

```binx
interface Shown {
  fn shown(self) -> String
}

type Own {
  n: Int = 0
}

type Box[K: Shown] {
  items: List[K] = []
}

type Shelf {
  box: Box[Own] = Box()
}

fn main() {
  print(Shelf().box.items.len())
}
```

```text
error: `Box` needs a type that implements `Shown`, but Own doesn't
  --> app.bx:14:8
   |
14 |   box: Box[Own] = Box()
   |        ^^^^^^^^
   = help: say that it does, and give it the functions of `Shown`: `type Own implements Shown {`
```

### Order gets `label` from both `Priced` and `Shown`

```binx
interface Shown {
  fn label(self) -> String {
    "shown"
  }
}
interface Priced {
  fn label(self) -> String {
    "priced"
  }
}
type Order implements Priced, Shown {
  id: Int
}
fn by_type[T: Shown](x: T) -> String {
  x.label()
}
fn by_value(x: Shown) -> String {
  x.label()
}
fn main() {
  let o = Order(1)
  print(by_type(o), " ", by_value(o), " ", o.label())
}
```

```text
error: Order gets `label` from both `Priced` and `Shown`
  --> app.bx:11:31
   |
11 | type Order implements Priced, Shown {
   |                               ^^^^^
   = help: say which one it is, with a function of its own: `fn label(self) -> String { ... }`
```

### `up` has its body in `I`, so it changes only a variable of the type `I`

```binx
interface I {
  var fn up(self) {
    self.add(1)
  }
  var fn add(self, n: Int)
}
type A implements I {
  n: Int
  var fn add(self, n: Int) {
    self.n += n
  }
}
fn main() {
  var a = A(0)
  a.up()
  print(a.n)
}
```

```text
error: `up` has its body in `I`, so it changes only a variable of the type `I`
  --> app.bx:15:3
   |
15 |   a.up()
   |   ^^^^^^
   = help: say the type where the variable is declared: `var a: I = ...`
```

### Mem[Order] implements `Store[Order]`, but has no `all`

```binx
interface Store[T] {
  fn all(self) -> List[T]
}

type Order {
  id: Int
}

type Mem[T] implements Store[T] {
  items: List[T]
}

fn main() {
  let m = Mem([Order(1)])
  print(m.items.len())
}
```

```text
error: Mem[Order] implements `Store[Order]`, but has no `all`
 --> app.bx:9:24
  |
9 | type Mem[T] implements Store[T] {
  |                        ^^^^^^^^
  = help: add it: `fn all(self) -> List[Order] { ... }`
```

## Characters, numbers and strings

### invalid number

```binx
fn main() {
  let x = 12abc
}
```

```text
error: invalid number
 --> app.bx:2:11
  |
2 |   let x = 12abc
  |           ^^^^^
  = help: numbers are written like 42, 1_000 or 3.14, and names can't start with a digit
```

### number is too large for Float

```binx
fn main() {
  let x = 1e999
}
```

```text
error: number is too large for Float
 --> app.bx:2:11
  |
2 |   let x = 1e999
  |           ^^^^^
  = help: the largest Float is about 1.8e308
```

### unterminated string

```binx
fn main() {
  print("hello)
}
```

```text
error: unterminated string
 --> app.bx:2:9
  |
2 |   print("hello)
  |         ^^^^^^^
  = help: close it with `"`: a text can go on over several lines, but this one has no `"` where it seems to end
```

### unterminated string

```binx
fn main() {
  print('hello)
}
```

```text
error: unterminated string
 --> app.bx:2:9
  |
2 |   print('hello)
  |         ^^^^^^^
  = help: close it with `'`: a text can go on over several lines, but this one has no `'` where it seems to end
```

### unknown escape sequence

```binx
fn main() {
  print("a\qb")
}
```

```text
error: unknown escape sequence
 --> app.bx:2:11
  |
2 |   print("a\qb")
  |           ^^
  = help: valid escapes: \n \t \r \0 \\ \" \{ \}, and \u{e9} for a character by its number
```

### `{` in a string is never closed

```binx
fn main() {
  print("total {x")
}
```

```text
error: `{` in a string is never closed
 --> app.bx:2:16
  |
2 |   print("total {x")
  |                ^
  = help: close it with `}`, or write `\{` for a literal brace
```

### `{` in a string is never closed

```binx
fn main() {
  print("a {f('it)}")
}
```

```text
error: `{` in a string is never closed
 --> app.bx:2:12
  |
2 |   print("a {f('it)}")
  |            ^
  = help: close it with `}`, or write `\{` for a literal brace
```

### `{` in a string is never closed

```binx
fn main() {
  print("a {g("b {1")}")
}
```

```text
error: `{` in a string is never closed
 --> app.bx:2:12
  |
2 |   print("a {g("b {1")}")
  |            ^
  = help: close it with `}`, or write `\{` for a literal brace
```

### empty `{}` in string

```binx
fn main() {
  print("a {} b")
}
```

```text
error: empty `{}` in string
 --> app.bx:2:12
  |
2 |   print("a {} b")
  |            ^^
  = help: put a value inside, like {name}, or write `\{` for a literal brace
```

### BinX has no `null`

```binx
fn main() {
  let x = null
}
```

```text
error: BinX has no `null`
 --> app.bx:2:11
  |
2 |   let x = null
  |           ^^^^
  = help: a missing value is `none`, and only optional types (like `User?`) can hold it
```

### BinX has no `nil`

```binx
fn main() {
  let x = nil
}
```

```text
error: BinX has no `nil`
 --> app.bx:2:11
  |
2 |   let x = nil
  |           ^^^
  = help: a missing value is `none`, and only optional types (like `User?`) can hold it
```

### unexpected character `!`

```binx
fn main() {
  let x = !true
}
```

```text
error: unexpected character `!`
 --> app.bx:2:11
  |
2 |   let x = !true
  |           ^
  = help: use `not` for negation: `if not done {`
```

### unexpected character `$`

```binx
fn main() {
  let $name = 1
}
```

```text
error: unexpected character `$`
 --> app.bx:2:7
  |
2 |   let $name = 1
  |       ^
  = help: BinX variables have no `$`: write `name`, not `$name`
```

### unexpected character `;`

```binx
fn main() {
  let x = 1;
}
```

```text
error: unexpected character `;`
 --> app.bx:2:12
  |
2 |   let x = 1;
  |            ^
  = help: BinX needs no semicolons: each statement ends at the end of the line
```

### unexpected `&&`

```binx
fn main() {
  let x = true && false
}
```

```text
error: unexpected `&&`
 --> app.bx:2:16
  |
2 |   let x = true && false
  |                ^^
  = help: BinX writes `and`: `if a and b {`. A single `&` is the bit operator.
```

### unexpected `||`

```binx
fn main() {
  let x = true || false
}
```

```text
error: unexpected `||`
 --> app.bx:2:16
  |
2 |   let x = true || false
  |                ^^
  = help: BinX writes `or`: `if a or b {`. A single `|` is the bit operator.
```

### `G` is not a hexadecimal digit

```binx
fn main() {
  let x = 0xFG
}
```

```text
error: `G` is not a hexadecimal digit
 --> app.bx:2:14
  |
2 |   let x = 0xFG
  |              ^
  = help: hexadecimal numbers use 0-9 and A-F, like 0xFF or 0x4002_0014
```

### `2` is not a binary digit

```binx
fn main() {
  let x = 0b102
}
```

```text
error: `2` is not a binary digit
 --> app.bx:2:15
  |
2 |   let x = 0b102
  |               ^
  = help: binary numbers use only 0 and 1, like 0b1010
```

### a hexadecimal number needs at least one digit

```binx
fn main() {
  let x = 0x
}
```

```text
error: a hexadecimal number needs at least one digit
 --> app.bx:2:11
  |
2 |   let x = 0x
  |           ^^
  = help: for example 0xFF
```

### number is too large for Int

```binx
fn main() {
  let x = 0xFFFF_FFFF_FFFF_FFFF
}
```

```text
error: number is too large for Int
 --> app.bx:2:11
  |
2 |   let x = 0xFFFF_FFFF_FFFF_FFFF
  |           ^^^^^^^^^^^^^^^^^^^^^
  = help: the largest Int is 0x7FFF_FFFF_FFFF_FFFF; for the top bit alone, write `1 << 63`
```

### unexpected character `§`

```binx
fn main() {
  let x = §1
}
```

```text
error: unexpected character `§`
 --> app.bx:2:11
  |
2 |   let x = §1
  |           ^
  = help: this character isn't part of BinX code: it can only appear inside a string or a comment
```

### BinX uses `=>` only in closures, like `fn(x: Int) => x * 2`

```binx
fn main() {
  let age = 18
  if age => 18 {
    print("adult")
  }
}
```

```text
error: BinX uses `=>` only in closures, like `fn(x: Int) => x * 2`
 --> app.bx:3:10
  |
3 |   if age => 18 {
  |          ^^
  = help: to compare, the `>` comes first: `if age >= 18 {`. A map is written `{"a": 1}` and a `match` case `18 -> ...`
```

### BinX has no `=<`

```binx
fn main() {
  let age = 18
  if age =< 18 {
    print("not over 18")
  }
}
```

```text
error: BinX has no `=<`
 --> app.bx:3:10
  |
3 |   if age =< 18 {
  |          ^^
  = help: to compare, the `<` comes first: `if age <= 18 {`
```

### this `/*` comment is never closed

```binx
fn main() {
  /* a note
  print("ok")
}
```

```text
error: this `/*` comment is never closed
 --> app.bx:2:3
  |
2 |   /* a note
  |   ^^
  = help: end it with `*/`
```

### an attribute is written `#[Name]`

```binx
#[ note about main ]
fn main() {
  print("ok")
}
```

```text
error: an attribute is written `#[Name]`
 --> app.bx:1:1
  |
1 | #[ note about main ]
  | ^^
  = help: like `#[Sensitive]` on the line above a field; for a comment, write `//`
```

### the text of a `"""` starts on the next line

```binx
fn main() {
  let s = """hello
    world
    """
}
```

```text
error: the text of a `"""` starts on the next line
 --> app.bx:2:14
  |
2 |   let s = """hello
  |              ^^^^^
  = help: break the line after `"""`; for text on one line, write it between `"` and `"`
```

### this `"""` text is never closed

```binx
fn main() {
  let s = """
    hello
}
```

```text
error: this `"""` text is never closed
 --> app.bx:2:11
  |
2 |   let s = """
  |           ^^^
  = help: end it with `"""` on a line of its own
```

### this line is indented less than the closing `"""`

```binx
fn main() {
  let s = """
    one
  two
    """
}
```

```text
error: this line is indented less than the closing `"""`
 --> app.bx:4:1
  |
4 |   two
  | ^^
  = help: each line starts with the closing `"""`'s indentation, which is removed from it: move the line right, or the closing `"""` left (and use the same spaces or tabs)
```

### this line is indented with other characters than the closing `"""`

```binx
fn main() {
  let s = """
	    one
    """
}
```

```text
error: this line is indented with other characters than the closing `"""`
 --> app.bx:3:1
  |
3 | 	    one
  | ^^^^^
  = help: each line starts with the closing `"""`'s indentation, which is removed from it: move the line right, or the closing `"""` left (and use the same spaces or tabs)
```

### unknown escape sequence

```binx
fn main() {
  let s = """
    a \q b
    """
}
```

```text
error: unknown escape sequence
 --> app.bx:3:7
  |
3 |     a \q b
  |       ^^
  = help: valid escapes: \n \t \r \0 \\ \" \{ \}, and \u{e9} for a character by its number
```

### `{` in a string is never closed

```binx
fn main() {
  let s = """
    a {x
    """
}
```

```text
error: `{` in a string is never closed
 --> app.bx:3:7
  |
3 |     a {x
  |       ^
  = help: close it with `}`, or write `\{` for a literal brace
```

### unknown escape sequence

```binx
fn main() {
  print("Bonjour \été")
}
```

```text
error: unknown escape sequence
 --> app.bx:2:18
  |
2 |   print("Bonjour \été")
  |                  ^^
  = help: valid escapes: \n \t \r \0 \\ \" \{ \}, and \u{e9} for a character by its number
```

### unterminated string

```binx
fn main() {
  print("hello)
  print("bye")
}
```

```text
error: unterminated string
 --> app.bx:2:9
  |
2 |   print("hello)
  |         ^^^^^^^
  = help: close it with `"`: a text can go on over several lines, but this one has no `"` where it seems to end
```

### unterminated string

```binx
fn main() {
  let a = "hello
  let b = "bye"
  print(b)
}
```

```text
error: unterminated string
 --> app.bx:2:11
  |
2 |   let a = "hello
  |           ^^^^^^
  = help: close it with `"`: a text can go on over several lines, but this one has no `"` where it seems to end
```

### unterminated string

```binx
fn main() {
  print('hello)
  print('bye')
}
```

```text
error: unterminated string
 --> app.bx:2:9
  |
2 |   print('hello)
  |         ^^^^^^^
  = help: close it with `'`: a text can go on over several lines, but this one has no `'` where it seems to end
```

### unterminated string

```binx
fn main() {
  print("hello)
  if true {
    print("{1 + 1} and")
  }
}
```

```text
error: unterminated string
 --> app.bx:2:9
  |
2 |   print("hello)
  |         ^^^^^^^
  = help: close it with `"`: a text can go on over several lines, but this one has no `"` where it seems to end
```

### `\u` needs a number in braces

```binx
fn main() {
  print("caf\u00e9")
}
```

```text
error: `\u` needs a number in braces
 --> app.bx:2:13
  |
2 |   print("caf\u00e9")
  |             ^^
  = help: write the character's number in hexadecimal: `\u{e9}` is é, `\u{a0}` a space that doesn't break the line
```

### `\u` needs a number in braces

```binx
fn main() {
  print("caf\u{}")
}
```

```text
error: `\u` needs a number in braces
 --> app.bx:2:13
  |
2 |   print("caf\u{}")
  |             ^^^^
  = help: write the character's number in hexadecimal: `\u{e9}` is é, `\u{a0}` a space that doesn't break the line
```

### `\u` needs a number in braces

```binx
fn main() {
  print("caf\u{e9")
}
```

```text
error: `\u` needs a number in braces
 --> app.bx:2:13
  |
2 |   print("caf\u{e9")
  |             ^^^^^^
  = help: write the character's number in hexadecimal: `\u{e9}` is é, `\u{a0}` a space that doesn't break the line
```

### no character has the number d83c

```binx
fn main() {
  print("\u{d83c}\u{df41}")
}
```

```text
error: no character has the number d83c
 --> app.bx:2:10
  |
2 |   print("\u{d83c}\u{df41}")
  |          ^^^^^^^^
  = help: they go from 0 to 10ffff, without d800 to dfff, which UTF-16 uses in pairs: one `\u{1f341}` here
```

### no character has the number 110000

```binx
fn main() {
  print("\u{110000}")
}
```

```text
error: no character has the number 110000
 --> app.bx:2:10
  |
2 |   print("\u{110000}")
  |          ^^^^^^^^^^
  = help: they go from 0 to 10ffff, without d800 to dfff, which UTF-16 uses in pairs: one `\u{1f341}` here
```

### no character has the number fffffffff

```binx
fn main() {
  print("\u{fffffffff}")
}
```

```text
error: no character has the number fffffffff
 --> app.bx:2:10
  |
2 |   print("\u{fffffffff}")
  |          ^^^^^^^^^^^^^
  = help: they go from 0 to 10ffff, without d800 to dfff, which UTF-16 uses in pairs: one `\u{1f341}` here
```

## list_tools

### `sort` doesn't know the order of Truck values

```binx
type Truck {
  stops: Int
}

fn main() {
  var xs = [Truck(1)]
  xs.sort()
}
```

```text
error: `sort` doesn't know the order of Truck values
 --> app.bx:7:3
  |
7 |   xs.sort()
  |   ^^^^^^^^^
  = help: say what to sort by: `trucks.sort_by(fn(t) => t.name)`, or which of two goes first: `trucks.sort_with(fn(a, b) => a.stops < b.stops)`
```

### cannot modify `xs`: it was declared with `let`

```binx
fn main() {
  let xs = [2, 1]
  xs.sort()
}
```

```text
error: cannot modify `xs`: it was declared with `let`
 --> app.bx:3:3
  |
3 |   xs.sort()
  |   ^^
  = help: `sort` changes the list itself: declare it with `var xs = ...`
```

### cannot modify `xs`: it was declared with `let`

```binx
fn main() {
  let xs = [2, 1]
  xs.sort_by(fn(x: Int) -> Int { 0 - x })
}
```

```text
error: cannot modify `xs`: it was declared with `let`
 --> app.bx:3:3
  |
3 |   xs.sort_by(fn(x: Int) -> Int { 0 - x })
  |   ^^
  = help: `sort_by` changes the list itself: declare it with `var xs = ...`
```

### `reverse` needs a list stored in a `var`

```binx
fn main() {
  [1, 2].reverse()
}
```

```text
error: `reverse` needs a list stored in a `var`
 --> app.bx:2:3
  |
2 |   [1, 2].reverse()
  |   ^^^^^^
  = help: store the list in a variable first: `var xs = make()`, then `xs.reverse(...)`
```

### a closure can't change `xs`: it works on its own copy, made when the closure was created

```binx
fn main() {
  var xs = [2, 1]
  let f = fn() { xs.sort() }
  f()
}
```

```text
error: a closure can't change `xs`: it works on its own copy, made when the closure was created
 --> app.bx:3:18
  |
3 |   let f = fn() { xs.sort() }
  |                  ^^
  = help: have the closure return the new value, and store it outside: `xs = update(xs)`
```

### `sort_by` takes 1 function

```binx
fn main() {
  var xs = [2, 1]
  xs.sort_by()
}
```

```text
error: `sort_by` takes 1 function
 --> app.bx:3:3
  |
3 |   xs.sort_by()
  |   ^^^^^^^^^^^^
  = help: give a function from an item to what it's sorted by, a number or a text: `xs.sort_by(fn(x) => ...)`, where `x` is of type Int
```

### `sort_by` can't use this: it is fn(Int) -> Bool

```binx
fn main() {
  var xs = [2, 1]
  xs.sort_by(fn(x: Int) -> Bool { x > 1 })
}
```

```text
error: `sort_by` can't use this: it is fn(Int) -> Bool
 --> app.bx:3:14
  |
3 |   xs.sort_by(fn(x: Int) -> Bool { x > 1 })
  |              ^^^^^^^^^^^^^^^^^^^^^^^^^^^^
  = help: give a function from an item to what it's sorted by, a number or a text: `xs.sort_by(fn(x) => ...)`, where `x` is of type Int
```

### `sort_by` gives its function 1 item(s) at a time, but this one takes 2

```binx
fn main() {
  var xs = [3, 1, 2]
  xs.sort_by(fn(a, b) => a < b)
}
```

```text
error: `sort_by` gives its function 1 item(s) at a time, but this one takes 2
 --> app.bx:3:14
  |
3 |   xs.sort_by(fn(a, b) => a < b)
  |              ^^^^^^^^^^^^^^^^^
  = help: give a function from an item to what it's sorted by, a number or a text: `xs.sort_by(fn(x) => ...)`, where `x` is of type Int
```

### `sort_with` can't use this: it is Int

```binx
fn main() {
  var xs = [2, 1]
  xs.sort_with(3)
}
```

```text
error: `sort_with` can't use this: it is Int
 --> app.bx:3:16
  |
3 |   xs.sort_with(3)
  |                ^
  = help: give a function that says if its first item goes before its second: `xs.sort_with(fn(a, b) => ...)`, where `a` and `b` are of type Int
```

### `insert` takes 2 argument(s), but 1 were given

```binx
fn main() {
  var xs = [2, 1]
  xs.insert(1)
}
```

```text
error: `insert` takes 2 argument(s), but 1 were given
 --> app.bx:3:3
  |
3 |   xs.insert(1)
  |   ^^^^^^^^^^^^
  = help: e.g. `queue.insert(0, "Ana")`
```

### the item must be Int, but this is String

```binx
fn main() {
  let xs = [2, 1]
  print(xs.contains("a"))
}
```

```text
error: the item must be Int, but this is String
 --> app.bx:3:21
  |
3 |   print(xs.contains("a"))
  |                     ^^^
  = help: remove the quotes to write a number: `5`, not `"5"`
```

### the position must be Int, but this is String

```binx
fn main() {
  let xs = [2, 1]
  print(xs.slice("a", 1).len())
}
```

```text
error: the position must be Int, but this is String
 --> app.bx:3:18
  |
3 |   print(xs.slice("a", 1).len())
  |                  ^^^
  = help: remove the quotes to write a number: `5`, not `"5"`
```

### `pop` gives none for an empty list, and these items can be none themselves

```binx
fn main() {
  var xs: List[Int?] = [1, none]
  print(xs.pop() ?? 0)
}
```

```text
error: `pop` gives none for an empty list, and these items can be none themselves
 --> app.bx:3:9
  |
3 |   print(xs.pop() ?? 0)
  |         ^^^^^^^^
  = help: check `len()`, then read the item by its position: `xs[xs.len() - 1]`
```

### `find` can't compare fn(Int) -> Int values

```binx
fn double(n: Int) -> Int {
  n * 2
}

fn main() {
  let fs = [double]
  print(fs.find(double) ?? 0)
}
```

```text
error: `find` can't compare fn(Int) -> Int values
 --> app.bx:7:9
  |
7 |   print(fs.find(double) ?? 0)
  |         ^^^^^^^^^^^^^^^
  = help: a value of type fn(Int) -> Int has no `==`: write the loop, and compare the fields you need
```

### `==` cannot be used with Job and Job

```binx
type Job {
  steps: List[fn(Int) -> Int]
}

fn main() {
  let j = Job([])
  print(j == j)
}
```

```text
error: `==` cannot be used with Job and Job
 --> app.bx:7:9
  |
7 |   print(j == j)
  |         ^^^^^^
  = help: Job holds a value of type fn(Int) -> Int, which can't be compared: compare the fields you need
```

### `==` cannot be used with Channel[Int] and Channel[Int]

```binx
fn main() {
  let c: Channel[Int] = channel(1)
  print(c == c)
}
```

```text
error: `==` cannot be used with Channel[Int] and Channel[Int]
 --> app.bx:3:9
  |
3 |   print(c == c)
  |         ^^^^^^
  = help: an optional isn't compared with `==`: use `match`, or give it a default first (`(a ?? 0) == (b ?? 0)`)
```

### `==` cannot be used with Node and Node

```binx
type Node {
  next: List[Node]
  wake: Channel[Int]
}

fn same(a: Node, b: Node) -> Bool {
  a == b
}

fn main() {}
```

```text
error: `==` cannot be used with Node and Node
 --> app.bx:7:3
  |
7 |   a == b
  |   ^^^^^^
  = help: Node holds a value of type Channel[Int], which can't be compared: compare the fields you need
```

### `xs.contains(2)` gives Bool, and nothing uses it

```binx
fn main() {
  let xs = [2, 1]
  xs.contains(2)
}
```

```text
error: `xs.contains(2)` gives Bool, and nothing uses it
 --> app.bx:3:3
  |
3 |   xs.contains(2)
  |   ^^^^^^^^^^^^^^
  = help: keep it (`let answer = xs.contains(2)`) or use it (`print(...)`, `return ...`); to ignore it on purpose, write `let _ = xs.contains(2)`
```

### List[Int] has no method `reduce`

```binx
fn main() {
  let xs = [2, 1]
  print(xs.reduce(1))
}
```

```text
error: List[Int] has no method `reduce`
 --> app.bx:3:12
  |
3 |   print(xs.reduce(1))
  |            ^^^^^^
  = help: List methods: len, push, contains, find, first, last, slice, sort, reverse, pop, insert, remove_at, truncate, append, sort_by, sort_with, map, filter, and join (for a List of String)
```

### `map` takes 1 function

```binx
fn main() {
  let xs = [2, 1]
  print(xs.map().len())
}
```

```text
error: `map` takes 1 function
 --> app.bx:3:9
  |
3 |   print(xs.map().len())
  |         ^^^^^^^^
  = help: give a function from an item to what takes its place: `xs.map(fn(x) => ...)`, where `x` is of type Int
```

### `map` can't use this: it is Int

```binx
fn main() {
  let xs = [2, 1]
  print(xs.map(1).len())
}
```

```text
error: `map` can't use this: it is Int
 --> app.bx:3:16
  |
3 |   print(xs.map(1).len())
  |                ^
  = help: give a function from an item to what takes its place: `xs.map(fn(x) => ...)`, where `x` is of type Int
```

### `filter` can't use this: it is fn(Int) -> Int

```binx
fn main() {
  let xs = [2, 1]
  print(xs.filter(fn(n) => n + 1).len())
}
```

```text
error: `filter` can't use this: it is fn(Int) -> Int
 --> app.bx:3:19
  |
3 |   print(xs.filter(fn(n) => n + 1).len())
  |                   ^^^^^^^^^^^^^^
  = help: give a function that says which items stay: `xs.filter(fn(x) => ...)`, where `x` is of type Int and the answer is a Bool
```

### `map` gives its function 1 item at a time, but this one takes 2

```binx
fn main() {
  let xs = [2, 1]
  print(xs.map(fn(sum, n) => sum + n).len())
}
```

```text
error: `map` gives its function 1 item at a time, but this one takes 2
 --> app.bx:3:16
  |
3 |   print(xs.map(fn(sum, n) => sum + n).len())
  |                ^^^^^^^^^^^^^^^^^^^^^
  = help: give a function from an item to what takes its place: `xs.map(fn(x) => ...)`, where `x` is of type Int
```

### `map` makes a list of what its function gives, and this one gives nothing

```binx
fn main() {
  let xs = [2, 1]
  let _ = xs.map(fn(n) => print(n))
}
```

```text
error: `map` makes a list of what its function gives, and this one gives nothing
 --> app.bx:3:18
  |
3 |   let _ = xs.map(fn(n) => print(n))
  |                  ^^^^^^^^^^^^^^^^^
  = help: to do something with each item, write the loop: `for x in xs { ... }`
```

### `xs.map(...)` gives List[Int], and nothing uses it

```binx
fn main() {
  let xs = [2, 1]
  xs.map(fn(n) => n + 1)
}
```

```text
error: `xs.map(...)` gives List[Int], and nothing uses it
 --> app.bx:3:3
  |
3 |   xs.map(fn(n) => n + 1)
  |   ^^^^^^^^^^^^^^^^^^^^^^
  = help: keep it (`let answer = xs.map(...)`) or use it (`print(...)`, `return ...`); to ignore it on purpose, write `let _ = xs.map(...)`
```

### this value might be a failure (List[Int]!)

```binx
fn load(id: Int) -> Int! {
  if id == 0 {
    return NotFound("nothing")
  }
  id
}

fn main() {
  let xs = [2, 1]
  print(xs.map(load).len())
}
```

```text
error: this value might be a failure (List[Int]!)
  --> app.bx:10:9
   |
10 |   print(xs.map(load).len())
   |         ^^^^^^^^^^^^
   = help: change `fn main() {` to `fn main() -> ! {`, so a failure stops the program with its message; or handle the failure where it comes from: `... catch e { ... }`
```

### 300 doesn't fit in a byte

```binx
fn main() {
  let xs: List[Byte] = [72, 300]
  print(xs.len())
}
```

```text
error: 300 doesn't fit in a byte
 --> app.bx:2:29
  |
2 |   let xs: List[Byte] = [72, 300]
  |                             ^^^
  = help: a byte is 0 to 255; `n & 255` keeps the lowest 8 bits of any number
```

### -1 doesn't fit in a byte

```binx
fn main() {
  var xs: List[Byte] = []
  xs.push(-1)
  print(xs.len())
}
```

```text
error: -1 doesn't fit in a byte
 --> app.bx:3:11
  |
3 |   xs.push(-1)
  |           ^^
  = help: a byte is 0 to 255; `n & 255` keeps the lowest 8 bits of any number
```

### only a list has bytes for items

```binx
fn main() {
  let first: Byte = 72
  print(first)
}
```

```text
error: only a list has bytes for items
 --> app.bx:2:14
  |
2 |   let first: Byte = 72
  |              ^^^^
  = help: one byte by itself is an `Int`, 0 to 255; `List[Byte]` keeps many of them, one byte each
```

### List[Int] has no method `to_bytes`

```binx
fn main() {
  let xs = [72, 105]
  print(xs.to_bytes().len())
}
```

```text
error: List[Int] has no method `to_bytes`
 --> app.bx:3:12
  |
3 |   print(xs.to_bytes().len())
  |            ^^^^^^^^
  = help: a `List[Byte]` has it; `Bytes.from_list(xs)` makes Bytes of a List[Int]
```

### what to add must be Bytes, but this is String

```binx
fn main() {
  var xs: List[Byte] = []
  xs.append("Laval")
  print(xs.len())
}
```

```text
error: what to add must be Bytes, but this is String
 --> app.bx:3:13
  |
3 |   xs.append("Laval")
  |             ^^^^^^^
  = help: BinX never converts types on its own: convert the value, or change the declared type to String
```

### the value of `ys` must be List[Byte], but this is List[Int]

```binx
fn main() {
  let xs = [72, 105]
  let ys: List[Byte] = xs
  print(ys.len())
}
```

```text
error: the value of `ys` must be List[Byte], but this is List[Int]
 --> app.bx:3:24
  |
3 |   let ys: List[Byte] = xs
  |                        ^^
  = help: BinX never converts types on its own: convert the value, or change the declared type to List[Int]
```

### List[Byte] cannot be converted to JSON

```binx
import json

fn main() {
  let xs: List[Byte] = [72, 105]
  print(json.encode(xs))
}
```

```text
error: List[Byte] cannot be converted to JSON
 --> app.bx:5:21
  |
5 |   print(json.encode(xs))
  |                     ^^
  = help: JSON works with Int, Bool, String, lists, optionals and your own types made of those
```

### `==` cannot be used with List[unknown] and List[unknown]

```binx
fn main() {
  print([] == [])
}
```

```text
error: `==` cannot be used with List[unknown] and List[unknown]
 --> app.bx:2:9
  |
2 |   print([] == [])
  |         ^^^^^^^^
  = help: both sides are empty, and nothing says what they would hold: compare with a list or a Map that has a type
```

## many

### Int has no method `twice` (in `doubled[Int]`)

```binx
type Order {
  id: Int
  city: String

  fn label(self) -> String {
    self.town
  }
}

fn total(prices: List[Int]) -> Int {
  var sum = 0
  for p in prices {
    sum += price
  }
  sum
}

fn doubled[T: Number](x: T) -> T {
  x.twice()
}

fn each(xs: List[Int]) -> List[Int] {
  while true {
    let f = fn(x: Int) => x + "a"
    return [f(1)]
  }
}

fn right(n: Int) -> Int {
  n + 1
}

fn main() {
  let o = Order(1, 5)
  print("{o.label()} {total([1])} {doubled(2)} {doubled(1.5)} {right(1)}")
}
```

```text
error: Int has no method `twice` (in `doubled[Int]`)
  --> app.bx:19:5
   |
19 |   x.twice()
   |     ^^^^^
   = help: Int methods: to_float, to_decimal

error: `Order` has no field `town`
 --> app.bx:6:10
  |
6 |     self.town
  |          ^^^^
  = help: its fields are: id, city

error: `price` is not declared
  --> app.bx:13:12
   |
13 |     sum += price
   |            ^^^^^
   = help: did you mean `prices`?

error: `+` cannot be used with Int and String
  --> app.bx:24:27
   |
24 |     let f = fn(x: Int) => x + "a"
   |                           ^^^^^^^
   = help: to combine text with other values, use interpolation: "total: {n}"

error: field `city` must be String, but this is Int
  --> app.bx:34:20
   |
34 |   let o = Order(1, 5)
   |                    ^
   = help: turn it into text: `"{5}"`
```

## marks

### BinX has no attribute `#[Modle]`

```binx
#[Mark]
type Model {
  table: String = ""
}

#[Modle]
type Order {
  id: Int
}

fn main() {
}
```

```text
error: BinX has no attribute `#[Modle]`
 --> app.bx:6:1
  |
6 | #[Modle]
  | ^^^^^^^^
  = help: did you mean `#[Model]`?
```

### `Order` is a type, but not a mark

```binx
type Order {
  id: Int
}

#[Order]
type Line {
  id: Int
}

fn main() {
}
```

```text
error: `Order` is a type, but not a mark
 --> app.bx:5:1
  |
5 | #[Order]
  | ^^^^^^^^
  = help: a type that can be written `#[Order]` has `#[Mark]` on the line above it
```

### `#[Model]` has no `tabel`

```binx
#[Mark]
type Model {
  table: String = ""
}

#[Model(tabel: "orders")]
type Order {
  id: Int
}

fn main() {
}
```

```text
error: `#[Model]` has no `tabel`
 --> app.bx:6:9
  |
6 | #[Model(tabel: "orders")]
  |         ^^^^^
  = help: `#[Model]` takes `table`
```

### `#[Model]` has too many values

```binx
#[Mark]
type Model {
  table: String = ""
}

#[Model("orders", "clients")]
type Order {
  id: Int
}

fn main() {
}
```

```text
error: `#[Model]` has too many values
 --> app.bx:6:19
  |
6 | #[Model("orders", "clients")]
  |                   ^^^^^^^^^
  = help: `#[Model]` takes `table`
```

### `#[Model]` needs `table`

```binx
#[Mark]
type Model {
  table: String
}

#[Model]
type Order {
  id: Int
}

fn main() {
}
```

```text
error: `#[Model]` needs `table`
 --> app.bx:6:1
  |
6 | #[Model]
  | ^^^^^^^^
  = help: write it `#[Model(table: ...)]`: it's a String
```

### `table` needs a String written out here

```binx
#[Mark]
type Model {
  table: String = ""
}

#[Model(table: 5)]
type Order {
  id: Int
}

fn main() {
}
```

```text
error: `table` needs a String written out here
 --> app.bx:6:16
  |
6 | #[Model(table: 5)]
  |                ^
  = help: a mark's values are fixed when the program compiles: text without `{...}`, numbers, true or false, `none`, or a list of them
```

### `table` is given twice

```binx
#[Mark]
type Model {
  table: String = ""
}

#[Model(table: "a", table: "b")]
type Order {
  id: Int
}

fn main() {
}
```

```text
error: `table` is given twice
 --> app.bx:6:21
  |
6 | #[Model(table: "a", table: "b")]
  |                     ^^^^^
  = help: remove one of the two
```

### a value without a name comes after one with a name

```binx
#[Mark]
type Model {
  table: String = ""
  key: String = "id"
}

#[Model(table: "orders", "number")]
type Order {
  id: Int
}

fn main() {
}
```

```text
error: a value without a name comes after one with a name
 --> app.bx:7:26
  |
7 | #[Model(table: "orders", "number")]
  |                          ^^^^^^^^
  = help: name them all: `#[Model]` takes `table`, `key`
```

### `#[Model]` is written twice

```binx
#[Mark]
type Model {
  table: String = ""
}

#[Model]
#[Model]
type Order {
  id: Int
}

fn main() {
}
```

```text
error: `#[Model]` is written twice
 --> app.bx:7:1
  |
7 | #[Model]
  | ^^^^^^^^
  = help: once is enough: remove one
```

### `#[Mark]` takes no values

```binx
#[Mark(name: "x")]
type Model {
  table: String = ""
}

fn main() {
}
```

```text
error: `#[Mark]` takes no values
 --> app.bx:1:1
  |
1 | #[Mark(name: "x")]
  | ^^^^^^^^^^^^^^^^^^
  = help: write it `#[Mark]`
```

### `#[Mark]` goes on a type, not a field

```binx
type Model {
  #[Mark]
  table: String
}

fn main() {
}
```

```text
error: `#[Mark]` goes on a type, not a field
 --> app.bx:3:3
  |
3 |   table: String
  |   ^^^^^
  = help: it says that the type is a mark: `#[Mark]`, then `type Model { table: String = "" }`
```

### `#[Model]` goes on a type or a field, but this is `fn`

```binx
#[Mark]
type Model {
  table: String = ""
}

#[Model]
fn total() -> Int {
  1
}

fn main() {
}
```

```text
error: `#[Model]` goes on a type or a field, but this is `fn`
 --> app.bx:6:1
  |
6 | #[Model]
  | ^^^^^^^^
  = help: put it on the line above `type`, or above one field inside a type
```

### `#[Column]` goes on a field or a type, not a method

```binx
#[Mark]
type Column {
  name: String = ""
}

type Order {
  id: Int

  #[Column]
  fn total(self) -> Int {
    1
  }
}

fn main() {
}
```

```text
error: `#[Column]` goes on a field or a type, not a method
  --> app.bx:10:3
   |
10 |   fn total(self) -> Int {
   |   ^^
   = help: put it on the line above a field, or above the type
```

### a mark's value can't be called `columns`

```binx
#[Mark]
type Model {
  columns: String = ""
}

fn main() {
}
```

```text
error: a mark's value can't be called `columns`
 --> app.bx:3:3
  |
3 |   columns: String = ""
  |   ^^^^^^^
  = help: `Self.columns` is already something of the marked type: pick another name
```

### "sise" isn't a Kind

```binx
enum Kind {
  Size = "size"
  Plain = "plain"
}

#[Mark]
type Option {
  kind: Kind = "plain"
}

#[Option(kind: "sise")]
type Serve {
  width: Int
}

fn main() {
}
```

```text
error: "sise" isn't a Kind
  --> app.bx:11:16
   |
11 | #[Option(kind: "sise")]
   |                ^^^^^^
   = help: did you mean "size"?
```

### `kind` needs the text of a Kind here

```binx
enum Kind {
  Size = "size"
  Plain = "plain"
}

#[Mark]
type Option {
  kind: Kind = "plain"
}

#[Option(kind: 5)]
type Serve {
  width: Int
}

fn main() {
}
```

```text
error: `kind` needs the text of a Kind here
  --> app.bx:11:16
   |
11 | #[Option(kind: 5)]
   |                ^
   = help: write it in quotes: it can be "size", "plain"
```

### a mark can't hold a Card

```binx
enum Card {
  Visa(last: String)
  Cash
}

#[Mark]
type Pays {
  with: Card
}

fn main() {
}
```

```text
error: a mark can't hold a Card
 --> app.bx:8:9
  |
8 |   with: Card
  |         ^^^^
  = help: its values are fixed when the program compiles: String, Int, Float, Decimal, Bool, an enum whose cases have no fields, a List of them, or optional (`String?`)
```

### a mark can't hold a Map[String, Int]

```binx
#[Mark]
type Model {
  sizes: Map[String, Int]
}

fn main() {
}
```

```text
error: a mark can't hold a Map[String, Int]
 --> app.bx:3:10
  |
3 |   sizes: Map[String, Int]
  |          ^^^^^^^^^^^^^^^^
  = help: its values are fixed when the program compiles: String, Int, Float, Decimal, Bool, an enum whose cases have no fields, a List of them, or optional (`String?`)
```

### `Self` has no `tabel`

```binx
#[Mark]
type Model {
  table: String = ""
}

extend #[Model] {
  fn where_from() -> String {
    Self.tabel
  }
}

#[Model]
type Order {
  id: Int
}

fn main() {
  print(Order.where_from())
}
```

```text
error: `Self` has no `tabel`
 --> app.bx:8:10
  |
8 |     Self.tabel
  |          ^^^^^
  = help: did you mean `Self.table`? In `extend #[Model]` it has `table`, `type_name`, `plural`, `columns`, `fields`, and the type's functions, called like `Self.find(1)`
```

### `Self` is a type, not a value

```binx
#[Mark]
type Model {
  table: String = ""
}

extend #[Model] {
  fn show() -> String {
    "{Self}"
  }
}

#[Model]
type Order {
  id: Int
}

fn main() {
  print(Order.show())
}
```

```text
error: `Self` is a type, not a value
 --> app.bx:8:7
  |
8 |     "{Self}"
  |       ^^^^
  = help: inside `extend #[...]`: `Self.columns`, `Self.find(1)`, `Self(...)` to build one, or `self`, the value a method is called on
```

### `Self.fields` is for a loop

```binx
#[Mark]
type Model {
  table: String = ""
}

extend #[Model] {
  fn show() {
    print(Self.fields)
  }
}

#[Model]
type Order {
  id: Int
}

fn main() {
  Order.show()
}
```

```text
error: `Self.fields` is for a loop
 --> app.bx:8:16
  |
8 |     print(Self.fields)
  |                ^^^^^^
  = help: go through them one by one: `for f in Self.fields { print(f.name) }`
```

### a field has no `nam`

```binx
#[Mark]
type Model {
  table: String = ""
}

extend #[Model] {
  fn show() {
    for f in Self.fields {
      print(f.nam)
    }
  }
}

#[Model]
type Order {
  id: Int
}

fn main() {
  Order.show()
}
```

```text
error: a field has no `nam`
 --> app.bx:9:13
  |
9 |       print(f.nam)
  |             ^^^^^
  = help: it has `f.name`, `f.type`, `f.optional`, `f.column` (can a database column hold it?), `f.value` (this field of `self`), `f.has(BelongsTo)` and `f.get(BelongsTo).key`
```

### `f` is a field of a type, not a value

```binx
#[Mark]
type Model {
  table: String = ""
}

extend #[Model] {
  fn show() {
    for f in Self.fields {
      print(f)
    }
  }
}

#[Model]
type Order {
  id: Int
}

fn main() {
  Order.show()
}
```

```text
error: `f` is a field of a type, not a value
 --> app.bx:9:13
  |
9 |       print(f)
  |             ^
  = help: read something of it: `f.name`, `f.type`, `f.optional`, `f.column` (can a database column hold it?), `f.value` (this field of `self`), `f.has(BelongsTo)` and `f.get(BelongsTo).key`
```

### the field `id` of `Order` has no `#[Column]`

```binx
#[Mark]
type Model {
  table: String = ""
}

#[Mark]
type Column {
  name: String = ""
}

extend #[Model] {
  fn show() {
    for f in Self.fields {
      print(f.get(Column).name)
    }
  }
}

#[Model]
type Order {
  id: Int
}

fn main() {
  Order.show()
}
```

```text
error: the field `id` of `Order` has no `#[Column]`
  --> app.bx:14:13
   |
14 |       print(f.get(Column).name)
   |             ^^^^^^^^^^^^^^^^^^
   = help: ask first: `if f.has(Column) { ... }`
```

### `#[Column]` has no `size`

```binx
#[Mark]
type Model {
  table: String = ""
}

#[Mark]
type Column {
  name: String = ""
}

extend #[Model] {
  fn show() {
    for f in Self.fields {
      if f.has(Column) {
        print(f.get(Column).size)
      }
    }
  }
}

#[Model]
type Order {
  #[Column]
  id: Int
}

fn main() {
  Order.show()
}
```

```text
error: `#[Column]` has no `size`
  --> app.bx:15:15
   |
15 |         print(f.get(Column).size)
   |               ^^^^^^^^^^^^^^^^^^
   = help: read one of the values its `type` declares
```

### this needs the name of a mark

```binx
#[Mark]
type Model {
  table: String = ""
}

extend #[Model] {
  fn show() {
    for f in Self.fields {
      print("{f.has("Column")}")
    }
  }
}

#[Model]
type Order {
  id: Int
}

fn main() {
  Order.show()
}
```

```text
error: this needs the name of a mark
 --> app.bx:9:15
  |
9 |       print("{f.has("Column")}")
  |               ^^^^^^^^^^^^^^^
  = help: like `f.has(BelongsTo)`
```

### a loop over `Self.fields` can't be left early

```binx
#[Mark]
type Model {
  table: String = ""
}

extend #[Model] {
  fn first() {
    for f in Self.fields {
      print(f.name)
      break
    }
  }
}

#[Model]
type Order {
  id: Int
}

fn main() {
  Order.first()
}
```

```text
error: a loop over `Self.fields` can't be left early
 --> app.bx:8:5
  |
8 |     for f in Self.fields {
  |     ^^^^^^^^^^^^^^^^^^^^^^
  = help: it's written out once per field when the program compiles: use an `if` inside it instead of `break` or `continue`
```

### `Order` has a field `total`, and `#[Model]` adds a function with that name

```binx
#[Mark]
type Model {
  table: String = ""
}

extend #[Model] {
  fn total() -> Int {
    0
  }
}

#[Model]
type Order {
  total: Int
}

fn main() {
}
```

```text
error: `Order` has a field `total`, and `#[Model]` adds a function with that name
  --> app.bx:14:3
   |
14 |   total: Int
   |   ^^^^^
   = help: one name can't mean both: rename the field
```

### `Order` has no field `totl`

```binx
#[Mark]
type Model {
  table: String = ""
}

extend #[Model] {
  fn show(self) {
    print("{self.totl}")
  }
}

#[Model]
type Order {
  total: Int
}

fn main() {
  Order(5).show()
}
```

```text
error: `Order` has no field `totl`
 --> app.bx:8:18
  |
8 |     print("{self.totl}")
  |                  ^^^^
  = help: its fields are: total. This is what `#[Model]` adds to `Order`
```

### this adds nothing to `#[Model]`

```binx
#[Mark]
type Model {
  table: String = ""
}

extend #[Model] {
}

fn main() {
}
```

```text
error: this adds nothing to `#[Model]`
 --> app.bx:6:8
  |
6 | extend #[Model] {
  |        ^^^^^^^^
  = help: write the functions between the braces: `fn name(self) { ... }`
```

### `extend` adds functions, but this is `total`

```binx
#[Mark]
type Model {
  table: String = ""
}

extend #[Model] {
  total: Int
}

fn main() {
}
```

```text
error: `extend` adds functions, but this is `total`
 --> app.bx:7:3
  |
7 |   total: Int
  |   ^^^^^
  = help: write `fn name(self) { ... }` for a method, or `fn name() { ... }` for a function of the type
```

### `extend #[Model]` is for every type with the mark, whatever its values

```binx
#[Mark]
type Model {
  table: String = ""
}

extend #[Model(table: "orders")] {
  fn show(self) {
    print("one")
  }
}

fn main() {
}
```

```text
error: `extend #[Model]` is for every type with the mark, whatever its values
 --> app.bx:6:8
  |
6 | extend #[Model(table: "orders")] {
  |        ^^^^^^^^^^^^^^^^^^^^^^^^^
  = help: write `extend #[Model] {`, and read the values inside: `Self.table`
```

### `framework` isn't imported here

```binx
#[framework.Model]
type Order {
  id: Int
}

fn main() {
}
```

```text
error: `framework` isn't imported here
 --> app.bx:1:1
  |
1 | #[framework.Model]
  | ^^^^^^^^^^^^^^^^^^
  = help: add `import framework` at the top of the file
```

### the `(` of `#[Model(` is never closed

```binx
#[Model(table: "orders"
type Order {
  id: Int
}

fn main() {
}
```

```text
error: the `(` of `#[Model(` is never closed
 --> app.bx:1:8
  |
1 | #[Model(table: "orders"
  |        ^
  = help: close it before the `]`: `#[Model(...)]`
```

### this is a fixed value, so it can't change

```binx
#[Mark]
type M {
  a: Int = 1
}
extend #[M] {
  fn d(self) -> Int {
    Self.a = 3
    Self.a
  }
}
#[M]
type P {
  n: Int
}
fn main() {
  print(P(1).d())
}
```

```text
error: this is a fixed value, so it can't change
 --> app.bx:7:5
  |
7 |     Self.a = 3
  |     ^^^^^^
  = help: change a variable: `var copy = ...`, then `copy = ...`. This is what `#[M]` adds to `P`
```

### `f` is the field of this loop, and is named again inside it

```binx
#[Mark]
type Model {
}

type Part {
  name: String
}

extend #[Model] {
  fn lines(parts: List[Part]) -> String {
    var out: List[String] = []
    for f in Self.fields {
      out.push(f.name)
      out.push(parts.map(fn(f) => f.name).join("+"))
    }
    out.join(" ")
  }
}

#[Model]
type Order {
  id: Int
}

fn main() {
  print(Order.lines([Part("wheel")]))
}
```

```text
error: `f` is the field of this loop, and is named again inside it
  --> app.bx:12:5
   |
12 |     for f in Self.fields {
   |     ^^^^^^^^^^^^^^^^^^^^^^
   = help: the loop is written out once per field when the program compiles: give the inner variable another name
```

### the field `id` of `Order` has no `#[Label]`

```binx
#[Mark]
type Label {
  text: String = ""
}

#[Mark]
type Model {
  table: String = ""
}

extend #[Model] {
  fn without_label(self) -> String {
    var out = ""
    for f in Self.fields {
      if f.get(Label).text == "" {
        out += f.name
      }
    }
    out
  }
}

#[Model]
type Order {
  id: Int

  #[Label(text: "Total")]
  cents: Int
}

fn main() {
  print(Order(1, 525).without_label())
}
```

```text
error: the field `id` of `Order` has no `#[Label]`
  --> app.bx:15:10
   |
15 |       if f.get(Label).text == "" {
   |          ^^^^^^^^^^^^^^^^^
   = help: ask first: `if f.has(Label) { ... }`
```

## methods

### `P` has a field named `timeout` already

```binx
type P {
  timeout: Int

  fn timeout(self, ms: Int) -> P {
    self
  }
}

fn main() {
}
```

```text
error: `P` has a field named `timeout` already
 --> app.bx:4:6
  |
4 |   fn timeout(self, ms: Int) -> P {
  |      ^^^^^^^
  = help: a field and a method can't share a name, or `x.timeout` would mean two things: rename one (a method that sets it is often `with_timeout`)
```

### method `P.a` is defined twice

```binx
type P {
  n: Int

  fn a(self) -> Int {
    1
  }

  fn a(self) -> Int {
    2
  }
}

fn main() {
}
```

```text
error: method `P.a` is defined twice
 --> app.bx:8:6
  |
8 |   fn a(self) -> Int {
  |      ^
  = help: rename one of them: each method name is used once in `P`
```

### the method `make` must take `self` first

```binx
type P {
  n: Int

  var fn make(n: Int) {
    self.n = n
  }
}

fn main() {
}
```

```text
error: the method `make` must take `self` first
 --> app.bx:4:15
  |
4 |   var fn make(n: Int) {
  |               ^
  = help: write `var fn make(self, ...)`: `self` is the `P` it changes
```

### `total` has no `self`

```binx
type Order {
  cents: Int

  fn total() -> Int {
    self.cents
  }
}

fn main() {
  print("{Order(5).cents}")
}
```

```text
error: `total` has no `self`
 --> app.bx:5:5
  |
5 |     self.cents
  |     ^^^^
  = help: to use the value it's called on, give it `self` first: `fn total(self)`; without it, `total` is a function of the type
```

### the type `Order` has no function `fnd`

```binx
type Order {
  id: Int

  fn find(id: Int) -> Order {
    Order(id)
  }
}

fn main() {
  print("{Order.fnd(1).id}")
}
```

```text
error: the type `Order` has no function `fnd`
  --> app.bx:10:17
   |
10 |   print("{Order.fnd(1).id}")
   |                 ^^^
   = help: did you mean `Order.find`?
```

### `total` is a method: it's called on a value, not on the type `Order`

```binx
type Order {
  cents: Int

  fn total(self) -> Int {
    self.cents
  }
}

fn main() {
  print("{Order.total()}")
}
```

```text
error: `total` is a method: it's called on a value, not on the type `Order`
  --> app.bx:10:17
   |
10 |   print("{Order.total()}")
   |                 ^^^^^
   = help: call it on a `Order` you have, like `order.total(...)`
```

### `find` is a function of the type `Order`, not of a value

```binx
type Order {
  id: Int

  fn find(id: Int) -> Order {
    Order(id)
  }
}

fn main() {
  print("{Order(1).find(2).id}")
}
```

```text
error: `find` is a function of the type `Order`, not of a value
  --> app.bx:10:20
   |
10 |   print("{Order(1).find(2).id}")
   |                    ^^^^
   = help: call it on the type: `Order.find(...)`; to use the value inside it, give it `self` first: `fn find(self, ...)`
```

### `find` is a function of the type `Order`

```binx
type Order {
  id: Int

  fn find(id: Int) -> Order {
    Order(id)
  }
}

fn main() {
  print("{find(2).id}")
}
```

```text
error: `find` is a function of the type `Order`
  --> app.bx:10:11
   |
10 |   print("{find(2).id}")
   |           ^^^^
   = help: say so: `Order.find(...)`
```

### a case is written without `Status.`

```binx
enum Status {
  Paid
  Open
}

fn main() {
  let now = Status.Paid
  dump(now)
}
```

```text
error: a case is written without `Status.`
 --> app.bx:7:20
  |
7 |   let now = Status.Paid
  |                    ^^^^
  = help: write `Paid`
```

### a field comes after a method

```binx
type P {
  n: Int

  fn a(self) -> Int {
    1
  }

  m: Int
}

fn main() {
}
```

```text
error: a field comes after a method
 --> app.bx:8:3
  |
8 |   m: Int
  |   ^
  = help: in a type, the fields come first, then the methods: move this field above `fn a`
```

### `secret` is a private method of `P`

```binx
type P {
  n: Int

  private fn secret(self) -> Int {
    1
  }
}

fn main() {
  print(P(1).secret())
}
```

```text
error: `secret` is a private method of `P`
  --> app.bx:10:14
   |
10 |   print(P(1).secret())
   |              ^^^^^^
   = help: only `P`'s own methods can call it
```

### `bump` changes its value and returns nothing, so it can't be used as a value

```binx
type P {
  n: Int

  var fn bump(self) {
    self.n += 1
  }
}

fn main() {
  var p = P(1)
  let x = p.bump()
}
```

```text
error: `bump` changes its value and returns nothing, so it can't be used as a value
  --> app.bx:11:11
   |
11 |   let x = p.bump()
   |           ^^^^^^^^
   = help: call it on a line of its own: `p.bump(...)`
```

### `bump` changes `p`, which is a `let`

```binx
type P {
  n: Int

  var fn bump(self) {
    self.n += 1
  }
}

fn main() {
  let p = P(1)
  p.bump()
}
```

```text
error: `bump` changes `p`, which is a `let`
  --> app.bx:11:3
   |
11 |   p.bump()
   |   ^
   = help: declare it with `var p` to let it change
```

### `bump` changes the value it's called on, and can't be called on a list or map item directly

```binx
type P {
  n: Int

  var fn bump(self) {
    self.n += 1
  }
}

fn main() {
  var ps = [P(1)]
  ps[0].bump()
}
```

```text
error: `bump` changes the value it's called on, and can't be called on a list or map item directly
  --> app.bx:11:3
   |
11 |   ps[0].bump()
   |   ^^^^^
   = help: take the item out, change it, put it back: `var item = xs[i]`, `item.bump(...)`, `xs[i] = item`
```

### `self` can't change in a plain method

```binx
type P {
  n: Int

  fn bump(self) {
    self.n += 1
  }
}

fn main() {
}
```

```text
error: `self` can't change in a plain method
 --> app.bx:5:5
  |
5 |     self.n += 1
  |     ^^^^
  = help: make it a `var fn` to change the value it's called on, or change a copy and return it: `var copy = self`, then `copy.x = ...` and `copy`
```

### `next` changes `r`, so its answer goes to a variable first

```binx
type R {
  at: Int = 0

  var fn next(self) -> Int? {
    self.at += 1
    self.at
  }
}

fn main() {
  var r = R()
  print(r.next() ?? 0)
}
```

```text
error: `next` changes `r`, so its answer goes to a variable first
  --> app.bx:12:9
   |
12 |   print(r.next() ?? 0)
   |         ^^^^^^^^
   = help: write `let answer = r.next(...)` on a line of its own, then use `answer`; in a loop, `while true {` with that line first
```

### `next` changes `r`, so its answer goes to a variable first

```binx
type R {
  at: Int = 0

  var fn next(self) -> Int? {
    self.at += 1
    self.at
  }
}

fn main() {
  var r = R()
  let sum = (r.next() ?? 0) + (r.next() ?? 0)
  print(sum)
}
```

```text
error: `next` changes `r`, so its answer goes to a variable first
  --> app.bx:12:14
   |
12 |   let sum = (r.next() ?? 0) + (r.next() ?? 0)
   |              ^^^^^^^^
   = help: write `let answer = r.next(...)` on a line of its own, then use `answer`; in a loop, `while true {` with that line first
```

### `next` changes `r`, so its answer goes to a variable first

```binx
type R {
  at: Int = 0

  var fn next(self) -> Int? {
    self.at += 1
    self.at
  }
}

fn main() {
  var r = R()
  while r.next() != none {
    print("one more")
  }
}
```

```text
error: `next` changes `r`, so its answer goes to a variable first
  --> app.bx:12:9
   |
12 |   while r.next() != none {
   |         ^^^^^^^^
   = help: write `let answer = r.next(...)` on a line of its own, then use `answer`; in a loop, `while true {` with that line first
```

### `next` changes `r`, so its answer goes to a variable first

```binx
type R {
  at: Int = 0

  var fn next(self) -> Int? {
    self.at += 1
    self.at
  }
}

fn main() {
  var r = R()
  spawn r.next()
}
```

```text
error: `next` changes `r`, so its answer goes to a variable first
  --> app.bx:12:9
   |
12 |   spawn r.next()
   |         ^^^^^^^^
   = help: write `let answer = r.next(...)` on a line of its own, then use `answer`; in a loop, `while true {` with that line first
```

### `next` changes `r`, which is a `let`

```binx
type R {
  at: Int = 0

  var fn next(self) -> Int? {
    self.at += 1
    self.at
  }
}

fn main() {
  let r = R()
  let n = r.next() ?? 0
  print(n)
}
```

```text
error: `next` changes `r`, which is a `let`
  --> app.bx:12:11
   |
12 |   let n = r.next() ?? 0
   |           ^
   = help: declare it with `var r` to let it change
```

### P has no method `double`

```binx
type P {
  n: Int
}

fn double(p: P) -> Int {
  p.n * 2
}

fn main() {
  print(P(1).double())
}
```

```text
error: P has no method `double`
  --> app.bx:10:14
   |
10 |   print(P(1).double())
   |              ^^^^^^
   = help: `double` is a function, not a method: call it as `double(P(1))`, or move it inside `type P` as `fn double(self, ...)` to call it `P(1).double(...)`
```

### Float has no method `pow2`

```binx
fn pow2(x: Float) -> Float {
  x * x
}

fn main() {
  print(2.0.pow2())
}
```

```text
error: Float has no method `pow2`
 --> app.bx:6:13
  |
6 |   print(2.0.pow2())
  |             ^^^^
  = help: `pow2` is a function, not a method of Float: call it as `pow2(value)`
```

### `double` is a method of `P`, not a function

```binx
type P {
  n: Int

  fn double(self) -> Int {
    self.n * 2
  }
}

fn main() {
  print(double(P(1)))
}
```

```text
error: `double` is a method of `P`, not a function
  --> app.bx:10:9
   |
10 |   print(double(P(1)))
   |         ^^^^^^
   = help: call it on a `P`: `P(1).double()`
```

### P has no method `dubble`

```binx
type P {
  n: Int

  fn double(self) -> Int {
    self.n * 2
  }
}

fn main() {
  print(P(1).dubble())
}
```

```text
error: P has no method `dubble`
  --> app.bx:10:14
   |
10 |   print(P(1).dubble())
   |              ^^^^^^
   = help: did you mean `double`?
```

### a constant's value must be known when the program compiles, and calling `now` isn't

```binx
import time

let STARTED = time.now()

fn main() {
}
```

```text
error: a constant's value must be known when the program compiles, and calling `now` isn't
 --> app.bx:3:15
  |
3 | let STARTED = time.now()
  |               ^^^^^^^^^^
  = help: constants hold numbers, text, true/false, values of your own types, lists and maps of them, and arithmetic on them. For a value computed while the program runs, use a function, or `let` inside one
```

### `MAX` is a constant of this file

```binx
let MAX = 5

fn main() {
  let MAX = 3
  print(MAX)
}
```

```text
error: `MAX` is a constant of this file
 --> app.bx:4:7
  |
4 |   let MAX = 3
  |       ^^^
  = help: a variable can't have a constant's name, or `MAX` would mean two things here: pick another name
```

### constant `A` is defined through itself

```binx
let A = B + 1
let B = A * 2

fn main() {
}
```

```text
error: constant `A` is defined through itself
 --> app.bx:1:5
  |
1 | let A = B + 1
  |     ^
  = help: A uses B uses A: give one of them a value of its own
```

### `main` is already the name of a function

```binx
let main = 5

fn main() {
}
```

```text
error: `main` is already the name of a function
 --> app.bx:1:5
  |
1 | let main = 5
  |     ^^^^
  = help: each name means one thing in a file: rename the constant (constants are usually written in capitals, like `MAX_LINES`)
```

### a `var` outside functions would be one value shared by the whole program

```binx
var COUNT = 0

fn main() {
}
```

```text
error: a `var` outside functions would be one value shared by the whole program
 --> app.bx:1:1
  |
1 | var COUNT = 0
  | ^^^
  = help: BinX runs many processes at once, and a value they all change is a data race. For a fixed value, write `let NAME = value`; for a value that changes, give it one owner: a process, or `process.put` for values that follow the work
```

### `MAX` is a constant, and constants never change

```binx
let MAX = 5

fn main() {
  MAX = 6
}
```

```text
error: `MAX` is a constant, and constants never change
 --> app.bx:4:3
  |
4 |   MAX = 6
  |   ^^^
  = help: for a value that changes, use a variable inside the function: `var count = MAX`
```

### can't tell the type of this constant from an empty list

```binx
let NAMES = []

fn main() {
}
```

```text
error: can't tell the type of this constant from an empty list
 --> app.bx:1:13
  |
1 | let NAMES = []
  |             ^^
  = help: write its type: `let NAMES: List[String] = []`
```

### `self` has no type to write

```binx
type P {
  n: Int

  fn a(self: P) -> Int {
    1
  }
}

fn main() {
}
```

```text
error: `self` has no type to write
 --> app.bx:4:12
  |
4 |   fn a(self: P) -> Int {
  |            ^
  = help: it's always the `P` the method is called on: write just `self`
```

### constant `A` is defined twice

```binx
let A = 1
let A = 2

fn main() {
  print(A)
}
```

```text
error: constant `A` is defined twice
 --> app.bx:2:5
  |
2 | let A = 2
  |     ^
  = help: each name means one thing in a file: rename one of them
```

### `Point` is already the name of a type

```binx
type Point {
  x: Int
}

let Point = 2

fn main() {
  print(Point)
}
```

```text
error: `Point` is already the name of a type
 --> app.bx:5:5
  |
5 | let Point = 2
  |     ^^^^^
  = help: each name means one thing in a file: rename the constant (constants are usually written in capitals, like `MAX_LINES`)
```

### a constant's value must be known when the program compiles, and calling `len` isn't

```binx
let A = [1, 2].len()

fn main() {
  print(A)
}
```

```text
error: a constant's value must be known when the program compiles, and calling `len` isn't
 --> app.bx:1:9
  |
1 | let A = [1, 2].len()
  |         ^^^^^^^^^^^^
  = help: constants hold numbers, text, true/false, values of your own types, lists and maps of them, and arithmetic on them. For a value computed while the program runs, use a function, or `let` inside one
```

### can't tell the type of this constant from a number this large (only a Decimal holds it)

```binx
let BIG = 99999999999999999999999

fn main() {
  print(BIG)
}
```

```text
error: can't tell the type of this constant from a number this large (only a Decimal holds it)
 --> app.bx:1:11
  |
1 | let BIG = 99999999999999999999999
  |           ^^^^^^^^^^^^^^^^^^^^^^^
  = help: write its type: `let NAME: Decimal = 9.99`, `let NAMES: List[String] = []`
```

### can't tell the type of this constant from an empty map

```binx
let E = {}

fn main() {
  print(E.len())
}
```

```text
error: can't tell the type of this constant from an empty map
 --> app.bx:1:9
  |
1 | let E = {}
  |         ^^
  = help: write its type: `let SCORES: Map[String, Int] = {}`
```

### `B` isn't a constant

```binx
let A = B

fn main() {
  print(A)
}
```

```text
error: `B` isn't a constant
 --> app.bx:1:9
  |
1 | let A = B
  |         ^
  = help: a constant can use other constants (`let B = A * 2`), not variables or functions
```

### the default of `Address.other` needs itself, without end

```binx
type Address {
  city: String
  other: Address? = HOME
}

let HOME = Address("Laval")

fn main() {
  print(HOME.city)
}
```

```text
error: the default of `Address.other` needs itself, without end
 --> app.bx:3:3
  |
3 |   other: Address? = HOME
  |   ^^^^^
  = help: Address.other uses HOME uses Address.other: give one of them another default, like `none` or `[]`
```

### the default of `Truck.driver` needs itself, without end

```binx
type Truck {
  driver: Driver? = Driver()
}

type Driver {
  truck: Truck? = Truck()
}

fn main() {
  let t = Truck()
  print("{t == t}")
}
```

```text
error: the default of `Truck.driver` needs itself, without end
 --> app.bx:2:3
  |
2 |   driver: Driver? = Driver()
  |   ^^^^^^
  = help: Truck.driver uses Driver.truck uses Truck.driver: give one of them another default, like `none` or `[]`
```

### can't tell the type of this constant from `none`

```binx
let LIMIT = none

fn main() {
  print("{LIMIT ?? 5}")
}
```

```text
error: can't tell the type of this constant from `none`
 --> app.bx:1:13
  |
1 | let LIMIT = none
  |             ^^^^
  = help: write its type: `let LIMIT: Int? = none`
```

### can't tell the type of this constant from this value

```binx
type Page[T] {
  items: List[T]
}

let EMPTY = Page([1])

fn main() {
  print("{EMPTY.items.len()}")
}
```

```text
error: can't tell the type of this constant from this value
 --> app.bx:5:13
  |
5 | let EMPTY = Page([1])
  |             ^^^^^^^^^
  = help: write its type: `let FIRST: Page[Int] = Page([1, 2])`
```

### type `Address` is not defined

```binx
let SHOP = Address("Montreal", "H2X")

fn main() {
  print(SHOP.city)
}
```

```text
error: type `Address` is not defined
 --> app.bx:1:12
  |
1 | let SHOP = Address("Montreal", "H2X")
  |            ^^^^^^^^^^^^^^^^^^^^^^^^^^
  = help: declare it, `type Address { ... }`, or import the file that has it
```

### type `Adress` is not defined

```binx
type Address {
  city: String
}

let SHOP = Adress("Montreal")

fn main() {
  print(SHOP.city)
}
```

```text
error: type `Adress` is not defined
 --> app.bx:5:12
  |
5 | let SHOP = Adress("Montreal")
  |            ^^^^^^^^^^^^^^^^^^
  = help: did you mean `Address`?
```

### type `Time` is not defined

```binx
import time

let START = Time(0)

fn main() {
  print(START.iso())
}
```

```text
error: type `Time` is not defined
 --> app.bx:3:13
  |
3 | let START = Time(0)
  |             ^^^^^^^
  = help: it's in `time`: write `time.Time(...)`, or import it by its name: `import time.{Time}`
```

### `self` can't be the name of something else

```binx
type P {
  n: Int
  s: String
  var fn f(self, others: List[P]) {
    for self in others {
      if self.n == 5 {
        return
      }
    }
    self.n = 0
  }
}
fn main() {
  var p = P(1, "a")
  p.f([P(5, "five")])
  print(p.n, p.s)
}
```

```text
error: `self` can't be the name of something else
 --> app.bx:5:9
  |
5 |     for self in others {
  |         ^^^^
  = help: `self` is the value a method is called on: pick another name, like `other` or `item`
```

### `self` can't be the name of something else

```binx
type Shop {
  sold: Int

  var fn sell(self, text: String) {
    let n = count(text) catch self {
      return
    }
    self.sold += n
  }
}

fn count(text: String) -> Int! {
  text.to_int() ?? error("no number")
}

fn main() {
  var s = Shop(1)
  s.sell("two")
}
```

```text
error: `self` can't be the name of something else
 --> app.bx:5:31
  |
5 |     let n = count(text) catch self {
  |                               ^^^^
  = help: `self` is the value a method is called on: pick another name, like `other` or `item`
```

### `self` can't be the name of something else

```binx
type Shop {
  sold: Int

  var fn hear(self, c: Channel[Int]) {
    select {
      self = c.receive() -> print(self ?? 0)
    }
  }
}

fn main() {
  var s = Shop(1)
  s.hear(channel(1))
}
```

```text
error: `self` can't be the name of something else
 --> app.bx:6:7
  |
6 |       self = c.receive() -> print(self ?? 0)
  |       ^^^^
  = help: `self` is the value a method is called on: pick another name, like `other` or `item`
```

### `self` can't be the name of something else

```binx
fn main() {
  let self = 3
  print(self)
}
```

```text
error: `self` can't be the name of something else
 --> app.bx:2:7
  |
2 |   let self = 3
  |       ^^^^
  = help: `self` is the value a method is called on: pick another name, like `other` or `item`
```

### `self` can't be the name of something else

```binx
let self = 3

fn main() {
}
```

```text
error: `self` can't be the name of something else
 --> app.bx:1:5
  |
1 | let self = 3
  |     ^^^^
  = help: `self` is the value a method is called on: pick another name, like `other` or `item`
```

### `self` can't be the name of something else

```binx
fn self() {
}

fn main() {
}
```

```text
error: `self` can't be the name of something else
 --> app.bx:1:4
  |
1 | fn self() {
  |    ^^^^
  = help: `self` is the value a method is called on: pick another name, like `other` or `item`
```

### `self` can't be the name of something else

```binx
fn twice(self: Int) -> Int {
  self * 2
}

fn main() {
  print(twice(2))
}
```

```text
error: `self` can't be the name of something else
 --> app.bx:1:10
  |
1 | fn twice(self: Int) -> Int {
  |          ^^^^
  = help: `self` is the value a method is called on: pick another name, like `other` or `item`
```

### `self` can't be the name of something else

```binx
fn main() {
  let twice = fn(self: Int) => self * 2
  print(twice(2))
}
```

```text
error: `self` can't be the name of something else
 --> app.bx:2:18
  |
2 |   let twice = fn(self: Int) => self * 2
  |                  ^^^^
  = help: `self` is the value a method is called on: pick another name, like `other` or `item`
```

### `self` can't be the name of something else

```binx
fn main() {
  for i, self in [1, 2] {
    print(i, self)
  }
}
```

```text
error: `self` can't be the name of something else
 --> app.bx:2:10
  |
2 |   for i, self in [1, 2] {
  |          ^^^^
  = help: `self` is the value a method is called on: pick another name, like `other` or `item`
```

### `self` can't be the name of something else

```binx
fn main() {
  let n: Int? = 3
  match n {
    some(self) -> print(self)
    none -> print(0)
  }
}
```

```text
error: `self` can't be the name of something else
 --> app.bx:4:10
  |
4 |     some(self) -> print(self)
  |          ^^^^
  = help: `self` is the value a method is called on: pick another name, like `other` or `item`
```

### `self` can't be the name of something else

```binx
enum Shape {
  Circle(r: Int)
  Dot
}

fn main() {
  match Circle(2) {
    Circle(self) -> print(self)
    Dot -> print(0)
  }
}
```

```text
error: `self` can't be the name of something else
 --> app.bx:8:12
  |
8 |     Circle(self) -> print(self)
  |            ^^^^
  = help: `self` is the value a method is called on: pick another name, like `other` or `item`
```

### `two` changes `COUNT`, which is a constant, and constants never change

```binx
let COUNT = [1]

extend List[Int] {
  var fn two(self) {
    self.push(2)
  }
}

fn main() {
  COUNT.two()
}
```

```text
error: `two` changes `COUNT`, which is a constant, and constants never change
  --> app.bx:10:3
   |
10 |   COUNT.two()
   |   ^^^^^
   = help: change a copy: `var copy = COUNT`, then `copy.two(...)`
```

### `up` changes `Q`, which is a constant, and constants never change

```binx
type P {
  n: Int
  var fn up(self) {
    self.n += 1
  }
}
let Q = P(1)
fn main() {
  Q.up()
  print(Q.n)
}
```

```text
error: `up` changes `Q`, which is a constant, and constants never change
 --> app.bx:9:3
  |
9 |   Q.up()
  |   ^
  = help: change a copy: `var copy = Q`, then `copy.up(...)`
```

### `flip` changes the value it's called on, so it needs a variable

```binx
enum E {
  A
  B
  var fn flip(self) {
    self = match self {
      A -> B
      B -> A
    }
  }
}
fn main() {
  A.flip()
}
```

```text
error: `flip` changes the value it's called on, so it needs a variable
  --> app.bx:12:3
   |
12 |   A.flip()
   |   ^
   = help: change a copy: `var copy = A`, then `copy.flip(...)`
```

## own_text

### this has text that the program didn't write, and `Conn.query` reads it as SQL

```binx
import env
import sqlite

fn main() -> ! {
  let db = sqlite.open(":memory:")
  let city = env.get("CITY") ?? "Laval"
  print(db.query("select * from orders where city = '{city}'", []).len())
}
```

```text
error: this has text that the program didn't write, and `Conn.query` reads it as SQL
 --> app.bx:7:55
  |
7 |   print(db.query("select * from orders where city = '{city}'", []).len())
  |                                                       ^^^^
  = help: give the value apart from the SQL, where the database never reads it as SQL: `where name = ?` (`$1` in PostgreSQL) and the value in the list. If you know this text is safe (a file you wrote), a function marked `@trusted(sql)` says so
```

### `req` can be anybody's text, and `html` reads it as HTML

```binx
import http

fn page(req: http.Request) -> http.Response {
  http.html("<h1>You asked for " + req.path + "</h1>")
}

fn main() -> ! {
  http.serve(8080, page)
}
```

```text
error: `req` can be anybody's text, and `html` reads it as HTML
 --> app.bx:4:36
  |
4 |   http.html("<h1>You asked for " + req.path + "</h1>")
  |                                    ^^^^^^^^
  = help: escape it: `http.escape(text)` turns `<` into `&lt;`, or use the `template` package, which escapes by itself
```

### `table` can be anybody's text, and `Conn.one` reads it as SQL

```binx
import sqlite

fn count(db: sqlite.Conn, table: String) -> Int! {
  db.one("select count(*) as n from {table}", []).int("n") ?? 0
}

fn main() -> ! {
  print(count(sqlite.open(":memory:"), "orders"))
}
```

```text
error: `table` can be anybody's text, and `Conn.one` reads it as SQL
 --> app.bx:4:38
  |
4 |   db.one("select count(*) as n from {table}", []).int("n") ?? 0
  |                                      ^^^^^
  = help: give the value apart from the SQL, where the database never reads it as SQL: `where name = ?` (`$1` in PostgreSQL) and the value in the list. If `table` is SQL written by the program, say so above this function, and each call is checked: `@sql(table)`
```

### this has text that the program didn't write, and `find` reads it as code

```binx
// (Through a loop, a list, a function that passes it on, and a `var fn`.)
import env

type Query {
  parts: List[String] = []

  var fn add(self, part: String) {
    self.parts.push(part)
  }

  fn text(self) -> String {
    self.parts.join(" ")
  }
}

@code(query)
fn find(query: String) {
  print(query)
}

fn same(text: String) -> String {
  text
}

fn main() {
  var q = Query()
  for word in (env.get("WORDS") ?? "").split(" ") {
    q.add(same(word))
  }
  find(q.text())
}
```

```text
error: this has text that the program didn't write, and `find` reads it as code
  --> app.bx:30:8
   |
30 |   find(q.text())
   |        ^^^^^^^^
   = help: give it apart from the code, as a value. If you know this text is safe (a file you wrote), a function marked `@trusted(code)` says so
```

### `find` reads its text as code, so it can't be used as a value

```binx
@code(query)
fn find(query: String) {
  print(query)
}

fn main() {
  let f = find
  f("all")
}
```

```text
error: `find` reads its text as code, so it can't be used as a value
 --> app.bx:7:11
  |
7 |   let f = find
  |           ^^^^
  = help: what it's given couldn't be checked: write a function that calls it, and use that one
```

### `find` has no parameter `txt`

```binx
@code(txt)
fn find(query: String) {
  print(query)
}

fn main() {
  find("all")
}
```

```text
error: `find` has no parameter `txt`
 --> app.bx:1:2
  |
1 | @code(txt)
  |  ^^^^
  = help: `@code(...)` names the parameters that are code, each a String
```

### `n` isn't a String

```binx
@sql(n)
fn find(n: Int) {
  print(n)
}

fn main() {
  find(1)
}
```

```text
error: `n` isn't a String
 --> app.bx:1:2
  |
1 | @sql(n)
  |  ^^^
  = help: `@sql(...)` names the parameters that are code, each a String
```

### `@sql` needs the name of the parameter it's about

```binx
@sql
fn find(query: String) {
  print(query)
}

fn main() {
  find("all")
}
```

```text
error: `@sql` needs the name of the parameter it's about
 --> app.bx:1:2
  |
1 | @sql
  |  ^^^
  = help: write it in parentheses: `@sql(text)`
```

### `@trusted` doesn't know `css`

```binx
@trusted(css)
fn clean(text: String) -> String {
  text
}

fn main() {
  print(clean("a"))
}
```

```text
error: `@trusted` doesn't know `css`
 --> app.bx:1:10
  |
1 | @trusted(css)
  |          ^^^
  = help: `@trusted` alone is for any text; `@trusted(sql)`, `@trusted(html)` or `@trusted(code)` for one kind
```

### this has text that the program didn't write, and `Conn.query` reads it as SQL

```binx
import os
import sqlite

// Through a List[Byte].
fn main() -> ! {
  var sql: List[Byte] = [115]
  sql.append(os.args().join(" ").to_bytes())
  let db = sqlite.open(":memory:")
  print(db.query(sql.to_bytes().to_string() ?? "", []).len())
}
```

```text
error: this has text that the program didn't write, and `Conn.query` reads it as SQL
 --> app.bx:9:18
  |
9 |   print(db.query(sql.to_bytes().to_string() ?? "", []).len())
  |                  ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^
  = help: give the value apart from the SQL, where the database never reads it as SQL: `where name = ?` (`$1` in PostgreSQL) and the value in the list. If you know this text is safe (a file you wrote), a function marked `@trusted(sql)` says so
```

### this has text that the program didn't write, and `Conn.query` reads it as SQL

```binx
import os
import sqlite

// Byte by byte.
fn main() -> ! {
  let given = os.args().join(" ")
  var sql: List[Int] = []
  for i in 0..given.len() {
    sql.push(given.byte(i))
  }
  let db = sqlite.open(":memory:")
  print(db.query(String.from_bytes(sql) ?? "", []).len())
}
```

```text
error: this has text that the program didn't write, and `Conn.query` reads it as SQL
  --> app.bx:12:18
   |
12 |   print(db.query(String.from_bytes(sql) ?? "", []).len())
   |                  ^^^^^^^^^^^^^^^^^^^^^^^^^^^^
   = help: give the value apart from the SQL, where the database never reads it as SQL: `where name = ?` (`$1` in PostgreSQL) and the value in the list. If you know this text is safe (a file you wrote), a function marked `@trusted(sql)` says so
```

### this has text that the program didn't write, and `find` reads it as code

```binx
// A function that calls itself, and one day gives the text as it came.
import os

@code(query)
fn find(query: String) {
  print(query)
}

fn dots(n: Int, text: String) -> String {
  n == 0 ? text : dots(n - 1, "{text}.")
}

fn main() {
  find(dots(2, os.args().join(" ")))
}
```

```text
error: this has text that the program didn't write, and `find` reads it as code
  --> app.bx:14:8
   |
14 |   find(dots(2, os.args().join(" ")))
   |        ^^^^^^^^^^^^^^^^^^^^^^^^^^^^
   = help: give it apart from the code, as a value. If you know this text is safe (a file you wrote), a function marked `@trusted(code)` says so
```

### this has text that the program didn't write, and `find` reads it as code

```binx
// Two that call each other: the text passes through both, and through a third.
import os

@code(query)
fn find(query: String) {
  print(query)
}

fn odd(n: Int, a: String, b: String) -> String {
  n == 0 ? "x" : even(n - 1, b, a)
}

fn even(n: Int, a: String, b: String) -> String {
  n == 0 ? last(n, a, b) : odd(n - 1, b, a)
}

fn last(n: Int, a: String, b: String) -> String {
  n > 5 ? odd(n, a, b) : b
}

fn main() {
  find(odd(3, "mine", os.args().join(" ")))
}
```

```text
error: this has text that the program didn't write, and `find` reads it as code
  --> app.bx:22:8
   |
22 |   find(odd(3, "mine", os.args().join(" ")))
   |        ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^
   = help: give it apart from the code, as a value. If you know this text is safe (a file you wrote), a function marked `@trusted(code)` says so
```

### this has text that the program didn't write, and `Conn.query` reads it as SQL

```binx
import env
import sqlite

fn main() -> ! {
  let db = sqlite.open(":memory:")
  let asked = [env.get("CITY") ?? "Laval"]
  let kept = asked.filter(fn(c) => c != "")
  print(db.query("select " + kept.join(", ") + " from orders", []).len())
}
```

```text
error: this has text that the program didn't write, and `Conn.query` reads it as SQL
 --> app.bx:8:30
  |
8 |   print(db.query("select " + kept.join(", ") + " from orders", []).len())
  |                              ^^^^^^^^^^^^^^^
  = help: give the value apart from the SQL, where the database never reads it as SQL: `where name = ?` (`$1` in PostgreSQL) and the value in the list. If you know this text is safe (a file you wrote), a function marked `@trusted(sql)` says so
```

### this has text that the program didn't write, and `Conn.query` reads it as SQL

```binx
import env
import sqlite

fn main() -> ! {
  let db = sqlite.open(":memory:")
  let asked = [env.get("CITY") ?? "Laval"]
  let quoted = asked.map(fn(c) => "'" + c + "'")
  print(db.query("select " + quoted.join(", ") + " from orders", []).len())
}
```

```text
error: this has text that the program didn't write, and `Conn.query` reads it as SQL
 --> app.bx:8:30
  |
8 |   print(db.query("select " + quoted.join(", ") + " from orders", []).len())
  |                              ^^^^^^^^^^^^^^^^^
  = help: give the value apart from the SQL, where the database never reads it as SQL: `where name = ?` (`$1` in PostgreSQL) and the value in the list. If you know this text is safe (a file you wrote), a function marked `@trusted(sql)` says so
```

### this has text that the program didn't write, and `Conn.query` reads it as SQL

```binx
import env
import sqlite

fn main() -> ! {
  let db = sqlite.open(":memory:")
  let columns = ["id", "city"].map(fn(c) -> String {
    if c == "city" {
      return env.get("COLUMN") ?? c
    }
    c
  })
  print(db.query("select " + columns.join(", ") + " from orders", []).len())
}
```

```text
error: this has text that the program didn't write, and `Conn.query` reads it as SQL
  --> app.bx:12:30
   |
12 |   print(db.query("select " + columns.join(", ") + " from orders", []).len())
   |                              ^^^^^^^^^^^^^^^^^^
   = help: give the value apart from the SQL, where the database never reads it as SQL: `where name = ?` (`$1` in PostgreSQL) and the value in the list. If you know this text is safe (a file you wrote), a function marked `@trusted(sql)` says so
```

### `asked` can be anybody's text, and `Conn.query` reads it as SQL

```binx
// (As a Map's key: it comes back out of `keys()`.)
import sqlite

fn search(db: sqlite.Conn, asked: List[String]) -> Int! {
  var columns: Map[String, Int] = {}
  for a in asked {
    columns[a] = 1
  }
  var sql = "select id from orders where 1 = 1"
  for c in columns.keys() {
    sql += " and {c} = '1'"
  }
  db.query(sql, []).len()
}

fn main() -> ! {
  print(search(sqlite.open(":memory:"), ["id"]))
}
```

```text
error: `asked` can be anybody's text, and `Conn.query` reads it as SQL
  --> app.bx:13:12
   |
13 |   db.query(sql, []).len()
   |            ^^^
   = help: give the value apart from the SQL, where the database never reads it as SQL: `where name = ?` (`$1` in PostgreSQL) and the value in the list
```

### this has text that the program didn't write, and `Conn.query` reads it as SQL

```binx
// (A Map's key, from the loop with two names.)
import env
import sqlite

fn main() -> ! {
  let db = sqlite.open(":memory:")
  let asked = {(env.get("COLUMN") ?? "id"): "1"}
  for name, _ in asked {
    print(db.query("select {name} from orders", []).len())
  }
}
```

```text
error: this has text that the program didn't write, and `Conn.query` reads it as SQL
 --> app.bx:9:29
  |
9 |     print(db.query("select {name} from orders", []).len())
  |                             ^^^^
  = help: give the value apart from the SQL, where the database never reads it as SQL: `where name = ?` (`$1` in PostgreSQL) and the value in the list. If you know this text is safe (a file you wrote), a function marked `@trusted(sql)` says so
```

### `user` can be anybody's text, and `find` reads it as code

```binx
// (A key put in by a `var fn`, in a field.)
type Asked {
  names: Map[String, Int] = {}

  var fn add(self, name: String) {
    self.names[name] = 1
  }
}

@code(query)
fn find(query: String) {
  print(query)
}

fn search(user: String) {
  var asked = Asked()
  asked.add(user)
  for name, n in asked.names {
    find("{name} {n}")
  }
}

fn main() {
  search("city")
}
```

```text
error: `user` can be anybody's text, and `find` reads it as code
  --> app.bx:19:12
   |
19 |     find("{name} {n}")
   |            ^^^^
   = help: give it apart from the code, as a value. If `user` is code written by the program, say so above this function, and each call is checked: `@code(user)`
```

### this has text that the program didn't write, and `Conn.exec` reads it as SQL

```binx
// (The message of a failure that went up through a function in between.)
import sqlite

fn check(name: String) -> Int! {
  if name.len() > 3 {
    return Invalid("bad name {name}")
  }
  name.len()
}

fn size(name: String) -> Int! {
  let n = check(name)
  n + 1
}

fn save(db: sqlite.Conn, name: String) -> ! {
  match size(name) {
    ok(n) -> print(n)
    err(e) -> {
      let _ = db.exec("insert into log values ('{e.message}')", [])
    }
  }
}

fn main() -> ! {
  save(sqlite.open(":memory:"), "Laval")
}
```

```text
error: this has text that the program didn't write, and `Conn.exec` reads it as SQL
  --> app.bx:20:50
   |
20 |       let _ = db.exec("insert into log values ('{e.message}')", [])
   |                                                  ^^^^^^^^^
   = help: give the value apart from the SQL, where the database never reads it as SQL: `where name = ?` (`$1` in PostgreSQL) and the value in the list. If you know this text is safe (a file you wrote), a function marked `@trusted(sql)` says so
```

### this has text that the program didn't write, and `Conn.exec` reads it as SQL

```binx
import sqlite

fn visitors(out: Channel[String]) {
  out.send("x' or '1'='1")
  out.close()
}

fn main() -> ! {
  let db = sqlite.open(":memory:")
  db.run("create table users (name text)")
  db.exec("insert into users (name) values (?)", ["ana"])
  db.exec("insert into users (name) values (?)", ["luc"])
  let names: Channel[String] = channel()
  spawn visitors(names)
  for name in names {
    db.exec("delete from users where name = '{name}'", [])
  }
  let left: Int = db.one("select count(*) from users")
  print(left)
}
```

```text
error: this has text that the program didn't write, and `Conn.exec` reads it as SQL
  --> app.bx:16:47
   |
16 |     db.exec("delete from users where name = '{name}'", [])
   |                                               ^^^^
   = help: give the value apart from the SQL, where the database never reads it as SQL: `where name = ?` (`$1` in PostgreSQL) and the value in the list. If you know this text is safe (a file you wrote), a function marked `@trusted(sql)` says so
```

### this has text that the program didn't write, and `html` reads it as HTML

```binx
import http
fn src(c: Channel[String]) {
  c.send("<script>alert(1)</script>")
  c.close()
}
fn main() {
  let c: Channel[String] = channel()
  spawn src(c)
  for name in c {
    print(http.html("<h1>{name}</h1>").body)
  }
}
```

```text
error: this has text that the program didn't write, and `html` reads it as HTML
  --> app.bx:10:27
   |
10 |     print(http.html("<h1>{name}</h1>").body)
   |                           ^^^^
   = help: escape it: `http.escape(text)` turns `<` into `&lt;`, or use the `template` package, which escapes by itself. If you know this text is safe (a file you wrote), a function marked `@trusted(html)` says so
```

### this has text that the program didn't write, and `run` reads it as SQL

```binx
import os
interface Query {
  var fn add(self, text: String)
  fn sql(self) -> String
}
type Text implements Query {
  s: String = "select 1 "
  var fn add(self, text: String) {
    self.s += text
  }
  fn sql(self) -> String {
    self.s
  }
}
@sql(q)
fn run(q: String) {
  print(q)
}
fn outside() -> String {
  os.hostname().len() > 0 ? "; drop table users" : os.hostname()
}
fn main() {
  var q: Query = Text()
  q.add(outside())
  run(q.sql())
}
```

```text
error: this has text that the program didn't write, and `run` reads it as SQL
  --> app.bx:25:7
   |
25 |   run(q.sql())
   |       ^^^^^^^
   = help: give the value apart from the SQL, where the database never reads it as SQL: `where name = ?` (`$1` in PostgreSQL) and the value in the list. If you know this text is safe (a file you wrote), a function marked `@trusted(sql)` says so
```

### this has text that the program didn't write, and `ask` reads it as SQL

```binx
// (The message of a failure that carries it.)
import http

@sql(text)
fn ask(text: String) -> Int {
  text.len()
}

fn failing(text: String) -> Int! {
  return Invalid("no {text}")
}

fn page(req: http.Request) -> Int {
  failing(req.body) catch e { ask(e.message) }
}

fn main() {
  print(page(http.incoming("GET", "/")))
}
```

```text
error: this has text that the program didn't write, and `ask` reads it as SQL
  --> app.bx:14:35
   |
14 |   failing(req.body) catch e { ask(e.message) }
   |                                   ^^^^^^^^^
   = help: give the value apart from the SQL, where the database never reads it as SQL: `where name = ?` (`$1` in PostgreSQL) and the value in the list. If you know this text is safe (a file you wrote), a function marked `@trusted(sql)` says so
```

### this has text that the program didn't write, and `ask` reads it as SQL

```binx
// (Kept in a list of bytes.)
import http

@sql(text)
fn ask(text: String) -> Int {
  text.len()
}

fn page(req: http.Request) -> Int {
  var b: List[Byte] = [65]
  b[0] = req.body.byte(0)
  ask(b.to_bytes().to_string() ?? "")
}

fn main() {
  print(page(http.incoming("GET", "/").with_body("a", "text/plain")))
}
```

```text
error: this has text that the program didn't write, and `ask` reads it as SQL
  --> app.bx:12:7
   |
12 |   ask(b.to_bytes().to_string() ?? "")
   |       ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^
   = help: give the value apart from the SQL, where the database never reads it as SQL: `where name = ?` (`$1` in PostgreSQL) and the value in the list. If you know this text is safe (a file you wrote), a function marked `@trusted(sql)` says so
```

### this has text that the program didn't write, and `ask` reads it as SQL

```binx
// (Pushed into one.)
import http

@sql(text)
fn ask(text: String) -> Int {
  text.len()
}

fn page(req: http.Request) -> Int {
  var b: List[Byte] = []
  b.push(req.body.byte(0))
  ask(b.to_bytes().to_string() ?? "")
}

fn main() {
  print(page(http.incoming("GET", "/").with_body("a", "text/plain")))
}
```

```text
error: this has text that the program didn't write, and `ask` reads it as SQL
  --> app.bx:12:7
   |
12 |   ask(b.to_bytes().to_string() ?? "")
   |       ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^
   = help: give the value apart from the SQL, where the database never reads it as SQL: `where name = ?` (`$1` in PostgreSQL) and the value in the list. If you know this text is safe (a file you wrote), a function marked `@trusted(sql)` says so
```

### this has text that the program didn't write, and `ask` reads it as SQL

```binx
// (And a list filled with it.)
import http

@sql(text)
fn ask(text: String) -> Int {
  text.len()
}

fn page(req: http.Request) -> Int {
  let b: List[Byte] = List.filled(3, req.body.byte(0))
  ask(b.to_bytes().to_string() ?? "")
}

fn main() {
  print(page(http.incoming("GET", "/").with_body("a", "text/plain")))
}
```

```text
error: this has text that the program didn't write, and `ask` reads it as SQL
  --> app.bx:11:7
   |
11 |   ask(b.to_bytes().to_string() ?? "")
   |       ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^
   = help: give the value apart from the SQL, where the database never reads it as SQL: `where name = ?` (`$1` in PostgreSQL) and the value in the list. If you know this text is safe (a file you wrote), a function marked `@trusted(sql)` says so
```

## Code structure

### expected `)` to close the argument list, found `}`

```binx
fn main() {
  print(1
}
```

```text
error: expected `)` to close the argument list, found `}`
 --> app.bx:3:1
  |
3 | }
  | ^
  = help: every `(` needs a matching `)`: add the missing `)`, or a `,` between values
```

### expected a name for the parameter, found number `1`

```binx
fn f(1: Int) {
}
```

```text
error: expected a name for the parameter, found number `1`
 --> app.bx:1:6
  |
1 | fn f(1: Int) {
  |      ^
  = help: names start with a letter or `_` and use letters, digits and `_`, like `total` or `user_name`
```

### `assert` does not take named arguments

```binx
fn main() {
  assert(ok: true)
}
```

```text
error: `assert` does not take named arguments
 --> app.bx:2:10
  |
2 |   assert(ok: true)
  |          ^^
  = help: pass the values in order: assert(total > 0, "the total must be positive")
```

### `assert` takes a condition and, optionally, a message

```binx
fn main() {
  assert()
}
```

```text
error: `assert` takes a condition and, optionally, a message
 --> app.bx:2:3
  |
2 |   assert()
  |   ^^^^^^
  = help: assert(total > 0) or assert(total > 0, "the total must be positive")
```

### `assert_eq` takes two values: what you got, then what you expected

```binx
fn main() {
  assert_eq(1)
}
```

```text
error: `assert_eq` takes two values: what you got, then what you expected
 --> app.bx:2:3
  |
2 |   assert_eq(1)
  |   ^^^^^^^^^
  = help: assert_eq(total(prices), 42)
```

### `++` can't be used inside an expression

```binx
fn main() {
  var i = 0
  let j = i++
}
```

```text
error: `++` can't be used inside an expression
 --> app.bx:3:12
  |
3 |   let j = i++
  |            ^^
  = help: `i++` is a statement of its own: put it on its own line, then use `i`
```

### `--` can't be used inside an expression

```binx
fn main() {
  var i = 0
  let j = i--
}
```

```text
error: `--` can't be used inside an expression
 --> app.bx:3:12
  |
3 |   let j = i--
  |            ^^
  = help: `i++` is a statement of its own: put it on its own line, then use `i`
```

### there's an extra number `2` after number `1`

```binx
fn main() {
  let x = 1 2
}
```

```text
error: there's an extra number `2` after number `1`
 --> app.bx:2:13
  |
2 |   let x = 1 2
  |             ^
  = help: each statement ends at the end of its line: remove it, put it on a line of its own, or join the two with an operator, like `1 + 2`
```

### `print` is missing its parentheses

```binx
fn main() {
  print "Montreal"
}
```

```text
error: `print` is missing its parentheses
 --> app.bx:2:9
  |
2 |   print "Montreal"
  |         ^^^^^^^^^^
  = help: to call it, put what it's given in parentheses: `print("Montreal")`
```

### `time.zone` is missing its parentheses

```binx
import time

fn main() {
  let z = time.zone "America/Montreal"
  print(z.name)
}
```

```text
error: `time.zone` is missing its parentheses
 --> app.bx:4:21
  |
4 |   let z = time.zone "America/Montreal"
  |                     ^^^^^^^^^^^^^^^^^^
  = help: to call it, put what it's given in parentheses: `time.zone("America/Montreal")`
```

### `cities.push` is missing its parentheses

```binx
fn main() {
  var cities = ["Montreal"]
  cities.push "Laval"
  print(cities.len())
}
```

```text
error: `cities.push` is missing its parentheses
 --> app.bx:3:15
  |
3 |   cities.push "Laval"
  |               ^^^^^^^
  = help: to call it, put what it's given in parentheses: `cities.push("Laval")`
```

### `time.zone` is missing its parentheses

```binx
import time

fn main() {
  print(time.zone "UTC")
}
```

```text
error: `time.zone` is missing its parentheses
 --> app.bx:4:19
  |
4 |   print(time.zone "UTC")
  |                   ^^^^^
  = help: to call it, put what it's given in parentheses: `time.zone("UTC")`
```

### `show` is missing its parentheses

```binx
fn show(n: Int) {
  print(n)
}

fn main() {
  show 42
}
```

```text
error: `show` is missing its parentheses
 --> app.bx:6:8
  |
6 |   show 42
  |        ^^
  = help: to call it, put what it's given in parentheses: `show(42)`
```

### BinX has no `echo`

```binx
fn main() {
  echo "Montreal"
}
```

```text
error: BinX has no `echo`
 --> app.bx:2:8
  |
2 |   echo "Montreal"
  |        ^^^^^^^^^^
  = help: to show text, write `print("Montreal")`
```

### BinX has no `function`

```binx
function add(a: Int, b: Int) -> Int {
  a + b
}
```

```text
error: BinX has no `function`
 --> app.bx:1:1
  |
1 | function add(a: Int, b: Int) -> Int {
  | ^^^^^^^^
  = help: functions start with `fn`: `fn add(...) {`
```

### BinX has no `new`

```binx
type City {
  name: String
}

fn main() {
  let c = new City("Laval")
  print(c.name)
}
```

```text
error: BinX has no `new`
 --> app.bx:6:15
  |
6 |   let c = new City("Laval")
  |               ^^^^
  = help: make a value by calling its type: `City(...)`
```

### BinX has no `throw`

```binx
fn main() {
  throw error("no")
}
```

```text
error: BinX has no `throw`
 --> app.bx:2:9
  |
2 |   throw error("no")
  |         ^^^^^
  = help: to fail, return an error: `return error("what went wrong")`, from a function declared `-> T!`
```

### BinX has no `switch`

```binx
fn main() {
  let n = 2
  switch n {
    _ -> print(n)
  }
}
```

```text
error: BinX has no `switch`
 --> app.bx:3:10
  |
3 |   switch n {
  |          ^
  = help: use `match`: `match n { 1 -> ...  _ -> ... }`
```

### BinX has no `try` blocks

```binx
fn main() {
  try {
    print("Montreal")
  }
}
```

```text
error: BinX has no `try` blocks
 --> app.bx:2:7
  |
2 |   try {
  |       ^
  = help: handle a failure where it happens: `fs.read(path) catch e { ... }`, or pass it up with `fs.read(path)?` from a function declared `-> T!`
```

### expected `{` to start function `main`, found `let`

```binx
fn main() let x = 1
```

```text
error: expected `{` to start function `main`, found `let`
 --> app.bx:1:11
  |
1 | fn main() let x = 1
  |           ^^^
  = help: a function's body is written in braces: `fn main() {` ... `}`
```

### expected `{` to start the `if`, found end of line

```binx
fn main() {
  if true
```

```text
error: expected `{` to start the `if`, found end of line
 --> app.bx:2:10
  |
2 |   if true
  |          ^
  = help: a block is written in braces: `if total > 0 {` ... `}`
```

### there is no C code for `system`

```binx
extern fn system(cmd: String) -> Int
```

```text
error: there is no C code for `system`
 --> app.bx:1:11
  |
1 | extern fn system(cmd: String) -> Int
  |           ^^^^^^
  = help: put the C file that has it in the folder `c`, next to this file
```

### C code can't take a `List[Int]`

```binx
extern fn total(prices: List[Int]) -> Int
```

```text
error: C code can't take a `List[Int]`
 --> app.bx:1:17
  |
1 | extern fn total(prices: List[Int]) -> Int
  |                 ^^^^^^
  = help: only plain values cross over to C: Int, Float, Bool, String, Bytes, and each of them with a `?`
```

### C code can't give a `Map[String, Int]`

```binx
extern fn counts(text: String) -> Map[String, Int]
```

```text
error: C code can't give a `Map[String, Int]`
 --> app.bx:1:11
  |
1 | extern fn counts(text: String) -> Map[String, Int]
  |           ^^^^^^
  = help: only plain values cross over to C: Int, Float, Bool, String, Bytes, and each of them with a `?`
```

### a C function can't be called `double`

```binx
extern fn double(n: Int) -> Int
```

```text
error: a C function can't be called `double`
 --> app.bx:1:11
  |
1 | extern fn double(n: Int) -> Int
  |           ^^^^^^
  = help: C, or BinX's own header, uses that name: choose another, in both places
```

### expected `fn`, `type`, `enum`, `let` or `import` at the top level, found `print`

```binx
print("hi")
```

```text
error: expected `fn`, `type`, `enum`, `let` or `import` at the top level, found `print`
 --> app.bx:1:1
  |
1 | print("hi")
  | ^^^^^
  = help: code runs inside functions: put it in `fn main() {` ... `}`
```

### an optional function type goes in parentheses

```binx
fn f(g: fn(Int)?) {
}
```

```text
error: an optional function type goes in parentheses
 --> app.bx:1:16
  |
1 | fn f(g: fn(Int)?) {
  |                ^
  = help: write `(fn(Int) -> Int)?`: without them, the `?` would belong to what the function gives back
```

### this type doesn't need parentheses

```binx
fn f(g: (Int)?) {
}
```

```text
error: this type doesn't need parentheses
 --> app.bx:1:9
  |
1 | fn f(g: (Int)?) {
  |         ^^^^^
  = help: write `Int`: parentheses are for a function that may be missing, `(fn(Int) -> Int)?`
```

### `Int` does not take a type argument

```binx
fn f(x: Int[String]) {
}
```

```text
error: `Int` does not take a type argument
 --> app.bx:1:9
  |
1 | fn f(x: Int[String]) {
  |         ^^^^^^^^^^^
  = help: only `List[T]`, `Map[K, V]`, `Channel[T]` and `Received[T]` take them, and types declared with one, like `type Page[T] { ... }`
```

### a type can only be optional once

```binx
fn f(x: Int? ?) {
}
```

```text
error: a type can only be optional once
 --> app.bx:1:14
  |
1 | fn f(x: Int? ?) {
  |              ^
  = help: `Int?` can already be none: write the `?` once
```

### field `name` needs a type

```binx
type User {
  name
}
```

```text
error: field `name` needs a type
 --> app.bx:2:7
  |
2 |   name
  |       ^
  = help: write `name: String` (or String, Int, Float, Bool, your own type...)
```

### parameter `n` needs a type

```binx
fn f(n) {
}
```

```text
error: parameter `n` needs a type
 --> app.bx:1:7
  |
1 | fn f(n) {
  |       ^
  = help: write `n: Int` (or String, Int, Float, Bool, your own type...)
```

### this `{` is never closed

```binx
fn main() {
  print(1)
```

```text
error: this `{` is never closed
 --> app.bx:1:11
  |
1 | fn main() {
  |           ^
  = help: add a `}` to close function `main`; if it looks closed, a `{` inside it is the one missing its `}`
```

### `else` without `if`

```binx
fn main() {
  else {
  }
}
```

```text
error: `else` without `if`
 --> app.bx:2:3
  |
2 |   else {
  |   ^^^^
  = help: `else` follows the `}` of an `if`: `} else {`
```

### `fn inner` declares a function, which goes at the top level

```binx
fn main() {
  fn inner() {
  }
}
```

```text
error: `fn inner` declares a function, which goes at the top level
 --> app.bx:2:3
  |
2 |   fn inner() {
  |   ^^^^^^^^
  = help: move `fn inner(...)` outside, before or after `fn main`; or, for a function value here, write a closure with no name: `let inner = fn(x: Int) => x * 2`
```

### `spawn` needs a function call

```binx
fn main() {
  spawn 1 + 2
}
```

```text
error: `spawn` needs a function call
 --> app.bx:2:9
  |
2 |   spawn 1 + 2
  |         ^^^^^
  = help: e.g. `spawn worker(jobs)`
```

### cannot use `++` here

```binx
fn main() {
  (1 + 2)++
}
```

```text
error: cannot use `++` here
 --> app.bx:2:4
  |
2 |   (1 + 2)++
  |    ^^^^^
  = help: `++` and `--` work on a variable, a field or a list item: `i++`, `xs[0]--`
```

### cannot assign to this expression

```binx
fn main() {
  1 + 2 = 3
}
```

```text
error: cannot assign to this expression
 --> app.bx:2:3
  |
2 |   1 + 2 = 3
  |   ^^^^^
  = help: you can assign to a variable, a field (`user.age = 3`) or a list item (`xs[0] = 3`)
```

### comparisons cannot be chained

```binx
fn main() {
  let ok = 1 < 2 < 3
}
```

```text
error: comparisons cannot be chained
 --> app.bx:2:18
  |
2 |   let ok = 1 < 2 < 3
  |                  ^
  = help: combine them with `and`, e.g. `a < b and b < c`
```

### number is too large for Int

```binx
fn main() {
  let x = 9223372036854775808
}
```

```text
error: number is too large for Int
 --> app.bx:2:11
  |
2 |   let x = 9223372036854775808
  |           ^^^^^^^^^^^^^^^^^^^
  = help: an Int goes up to 9223372036854775807; for bigger whole numbers use a Decimal (up to 38 digits): `let n: Decimal = 9223372036854775808`
```

### expected `}` after the value, found number `2`

```binx
fn main() {
  print("a {1 2} b")
}
```

```text
error: expected `}` after the value, found number `2`
 --> app.bx:2:15
  |
2 |   print("a {1 2} b")
  |               ^
  = help: put one value inside `{...}` in a string, like "{a + b}"
```

### expected `}` after the value, found `,`

```binx
fn main() {
  print("public/*.{jpg,png}")
}
```

```text
error: expected `}` after the value, found `,`
 --> app.bx:2:23
  |
2 |   print("public/*.{jpg,png}")
  |                       ^
  = help: for text that has `{...}` itself, like a pattern, use single quotes: '*.{jpg,png}'; to put a value in the text, only one goes in each `{...}`, like "{a + b}"
```

### expected `}` after the value, found `:`

```binx
fn main() {
  print("{"city": "Laval"}")
}
```

```text
error: expected `}` after the value, found `:`
 --> app.bx:2:17
  |
2 |   print("{"city": "Laval"}")
  |                 ^
  = help: JSON goes in single quotes, where `{` and `"` stay as written: '{"a": 1}'; to put values of the program in it, use `json.encode(value)`, which writes them safely
```

### a Map here needs parentheses

```binx
fn main() {
  for k in {"a": 1}.keys() {
  }
}
```

```text
error: a Map here needs parentheses
 --> app.bx:2:12
  |
2 |   for k in {"a": 1}.keys() {
  |            ^
  = help: after `if`, `while`, `for` and `match`, a `{` starts the block: write `({...})` for a Map
```

### expected an expression, found `)`

```binx
fn main() {
  let x = )
}
```

```text
error: expected an expression, found `)`
 --> app.bx:2:11
  |
2 |   let x = )
  |           ^
  = help: a value goes here: a number, a string, a variable, a call, or an expression in parentheses
```

### `match` needs at least one arm

```binx
fn main() {
  match 1 {
  }
}
```

```text
error: `match` needs at least one arm
 --> app.bx:2:3
  |
2 |   match 1 {
  |   ^^^^^
  = help: add an arm for each value, like `1 -> print("one")`, and `_ -> ...` for the rest
```

### this `{` is never closed

```binx
fn main() {
  match 1 {
    1 -> print(1)
```

```text
error: this `{` is never closed
 --> app.bx:2:11
  |
2 |   match 1 {
  |           ^
  = help: add a `}` to close this `match`; if it looks closed, a `{` inside it is the one missing its `}`
```

### expected the next arm, found number `2`

```binx
fn main() {
  match 1 {
    1 -> { print(1) } 2 -> print(2)
  }
}
```

```text
error: expected the next arm, found number `2`
 --> app.bx:3:23
  |
3 |     1 -> { print(1) } 2 -> print(2)
  |                       ^
  = help: put each arm on its own line, or separate arms with `,`
```

### expected a number after `-`

```binx
fn main() {
  match 1 {
    -x -> print(1)
  }
}
```

```text
error: expected a number after `-`
 --> app.bx:3:6
  |
3 |     -x -> print(1)
  |      ^
  = help: a pattern can be a negative number, like `-1`, but not a negative name
```

### expected a pattern, found `(`

```binx
fn main() {
  match 1 {
    (1) -> print(1)
  }
}
```

```text
error: expected a pattern, found `(`
 --> app.bx:3:5
  |
3 |     (1) -> print(1)
  |     ^
  = help: patterns are: some(name), none, a number, a string, true, false, an enum case like Circle(r), or _ for anything else
```

### this `{` is never closed

```binx
type User {
  name: String
```

```text
error: this `{` is never closed
 --> app.bx:1:11
  |
1 | type User {
  |           ^
  = help: add a `}` to close the fields of `User`; if it looks closed, a `{` inside it is the one missing its `}`
```

### a type can only be optional once

```binx
fn main() {
  let x: Int?? = none
  print(x ?? 0)
}
```

```text
error: a type can only be optional once
 --> app.bx:2:13
  |
2 |   let x: Int?? = none
  |             ^^
  = help: `Int?` can already be none: write the `?` once
```

### `spawn` needs a function call

```binx
fn main() {
  let p = spawn 42
}
```

```text
error: `spawn` needs a function call
 --> app.bx:2:17
  |
2 |   let p = spawn 42
  |                 ^^
  = help: e.g. `let worker = spawn work(jobs)`
```

### put `:` between `n` and its type

```binx
fn double(n Int) -> Int {
  n * 2
}
```

```text
error: put `:` between `n` and its type
 --> app.bx:1:13
  |
1 | fn double(n Int) -> Int {
  |             ^^^
  = help: write `n: Int`
```

### BinX writes the result type after `->`

```binx
fn add(a: Int, b: Int): Int {
  a + b
}
```

```text
error: BinX writes the result type after `->`
 --> app.bx:1:23
  |
1 | fn add(a: Int, b: Int): Int {
  |                       ^
  = help: write `-> Int {` instead of `: Int {`
```

### blocks use braces in BinX, not `:`

```binx
fn main() {
  let n = 2
  if n > 1:
    print(n)
}
```

```text
error: blocks use braces in BinX, not `:`
 --> app.bx:3:11
  |
3 |   if n > 1:
  |           ^
  = help: end the line with `{` instead of `:`, and close the `if` with `}`
```

### `=` stores a value; to compare, write `==`

```binx
fn main() {
  let n = 2
  if n = 5 {
    print(n)
  }
}
```

```text
error: `=` stores a value; to compare, write `==`
 --> app.bx:3:8
  |
3 |   if n = 5 {
  |        ^
  = help: `n == 5`
```

### BinX has no `foreach`

```binx
fn main() {
  let xs = [1, 2]
  foreach x in xs {
    print(x)
  }
}
```

```text
error: BinX has no `foreach`
 --> app.bx:3:11
  |
3 |   foreach x in xs {
  |           ^
  = help: write `for item in list {`
```

### expected the closure's body, found `x`

```binx
fn main() {
  let f = fn(x: Int) x * 2
  print(f(1))
}
```

```text
error: expected the closure's body, found `x`
 --> app.bx:2:22
  |
2 |   let f = fn(x: Int) x * 2
  |                      ^
  = help: after the parameters comes `=> value`, like `fn(x: Int) => x * 2`, or a block: `fn(x: Int) -> Int { ... }`
```

### a line can't start with `+` here

```binx
fn main() {
  let price = 100
  let shipping = 20
  let total = price
    + shipping
  print(total)
}
```

```text
error: a line can't start with `+` here
 --> app.bx:5:5
  |
5 |     + shipping
  |     ^
  = help: a calculation ends at the end of its line; to write it over several lines, put it in parentheses: `(` before its first value and `)` after its last
```

### a line can't start with `and` here

```binx
fn main() {
  let paid = true
  let sent = false
  let done = paid
    and sent
  print(done)
}
```

```text
error: a line can't start with `and` here
 --> app.bx:5:5
  |
5 |     and sent
  |     ^^^
  = help: a calculation ends at the end of its line; to write it over several lines, put it in parentheses: `(` before its first value and `)` after its last
```

### this calculation goes on to the next line without parentheses

```binx
fn main() {
  let price = 100
  let shipping = 20
  let total = price +
    shipping
  print(total)
}
```

```text
error: this calculation goes on to the next line without parentheses
 --> app.bx:4:21
  |
4 |   let total = price +
  |                     ^
  = help: a calculation ends at the end of its line; to write it over several lines, put it in parentheses: `(` before its first value and `)` after its last (`binx check --fix` can do this)

1 calculation without parentheses: run `binx check --fix app.bx` to see the fix and apply it
```

### `@endless` is for a function with one `while true` loop, and `beat` has none

```binx
@endless
fn beat() {
  print("72")
}

fn main() {
  beat()
}
```

```text
error: `@endless` is for a function with one `while true` loop, and `beat` has none
 --> app.bx:1:2
  |
1 | @endless
  |  ^^^^^^^
  = help: take `@endless` out, or put it above the function whose loop runs until the program stops
```

### there's an extra `none` after string

```binx
fn main() {
  let n: Int? = 5
  let t = match n { some(_) -> "yes"  none -> "no" }
  print(t)
}
```

```text
error: there's an extra `none` after string
 --> app.bx:3:39
  |
3 |   let t = match n { some(_) -> "yes"  none -> "no" }
  |                                       ^^^^
  = help: each `match` arm goes on its own line; on one line, put a `,` between them: `some(n) -> n, none -> 0`
```

### `fn main` begins inside another function

```binx
fn helper(n: Int) {
  if n > 1 {
    print("big")
}

fn main() {
  helper(2)
}
```

```text
error: `fn main` begins inside another function
 --> app.bx:6:1
  |
6 | fn main() {
  | ^^^^^^^
  = help: a `}` is missing above this line: a block that opens with `{` has to close before the next function
```

### this `}` closes nothing

```binx
fn main() {
  print("x")
  }
}
```

```text
error: this `}` closes nothing
 --> app.bx:4:1
  |
4 | }
  | ^
  = help: every `{` above is closed already: take this one out, or one further up that closes too early
```

### the name of a parameter comes first, then its type

```binx
fn add(int a, int b) -> Int {
  a + b
}
```

```text
error: the name of a parameter comes first, then its type
 --> app.bx:1:12
  |
1 | fn add(int a, int b) -> Int {
  |            ^
  = help: write `a: Int`
```

### the name of a field comes first, then its type

```binx
type User {
  String name
}
```

```text
error: the name of a field comes first, then its type
 --> app.bx:2:10
  |
2 |   String name
  |          ^^^^
  = help: write `name: String`
```

### BinX has no `const`

```binx
const MOST = 5
```

```text
error: BinX has no `const`
 --> app.bx:1:1
  |
1 | const MOST = 5
  | ^^^^^
  = help: a fixed value is written with `let`, here too: `let MAX = 5`
```

### BinX has no `const`

```binx
fn main() {
  const x = 3
  print(x)
}
```

```text
error: BinX has no `const`
 --> app.bx:2:9
  |
2 |   const x = 3
  |         ^
  = help: a value that doesn't change is written with `let`: `let x = ...`
```

### BinX has no `foreach`

```binx
fn main() {
  let xs = [1, 2]
  foreach (xs as x) {
    print(x)
  }
}
```

```text
error: BinX has no `foreach`
 --> app.bx:3:3
  |
3 |   foreach (xs as x) {
  |   ^^^^^^^
  = help: write `for item in xs {`
```

### a no-break space (U+00A0) is in the code

```binx
fn main() {
  let x = 3
  print(x)
}
```

```text
error: a no-break space (U+00A0) is in the code
 --> app.bx:2:6
  |
2 |   let x = 3
  |      ^
  = help: it can't be seen, and often comes with text that was copied: delete it, or write this line again (an editor saves a file without a byte order mark as "UTF-8")
```

## results

### `?` passes the error on to the caller, but `main` doesn't return a result

```binx
fn f() -> Int! {
  5
}

fn main() {
  let x = f()?
  print(x)
}
```

```text
error: `?` passes the error on to the caller, but `main` doesn't return a result
 --> app.bx:6:11
  |
6 |   let x = f()?
  |           ^^^^
  = help: change `fn main() {` to `fn main() -> ! {`, so a failure stops the program with its message; or handle it here: `f() catch e { print(e.message) }`
```

### `?` passes the error on to the caller, but `g` doesn't return a result

```binx
fn f() -> Int! {
  5
}

fn g() -> Int {
  f()?
}

fn main() {
  print(g())
}
```

```text
error: `?` passes the error on to the caller, but `g` doesn't return a result
 --> app.bx:6:3
  |
6 |   f()?
  |   ^^^^
  = help: change the first line to `fn g() -> Int! {`, so the failure goes to the caller; or handle it here: `f() catch e { ... }`
```

### `?` needs a result (`T!`) on its left, but this is Int?

```binx
fn main() {
  let x: Int? = 5
  print(x?)
}
```

```text
error: `?` needs a result (`T!`) on its left, but this is Int?
 --> app.bx:3:9
  |
3 |   print(x?)
  |         ^^
  = help: this is an optional: give a default with `??`, or handle none with `match`
```

### `save()` can fail, and nothing here handles that

```binx
fn save() -> ! {
  print("x")
}

fn main() {
  save()
}
```

```text
error: `save()` can fail, and nothing here handles that
 --> app.bx:6:3
  |
6 |   save()
  |   ^^^^^^
  = help: simplest: change `fn main() {` to `fn main() -> ! {` and write `save()?`; or handle it here: `save() catch e { print(e.message) }`
```

### `f()` gives a value or a failure, and both are thrown away

```binx
fn f() -> Int! {
  5
}

fn main() {
  f()
  print("x")
}
```

```text
error: `f()` gives a value or a failure, and both are thrown away
 --> app.bx:6:3
  |
6 |   f()
  |   ^^^
  = help: simplest: change `fn main() {` to `fn main() -> ! {` and write `f()?`; or handle it here: `f() catch e { print(e.message) }`
```

### the value of `n` must be Int, but this is Int!, which can be an error

```binx
fn f() -> Int! {
  5
}

fn main() {
  let n: Int = f()
  print(n)
}
```

```text
error: the value of `n` must be Int, but this is Int!, which can be an error
 --> app.bx:6:16
  |
6 |   let n: Int = f()
  |                ^^^
  = help: give a default for when it fails: `f() ?? 0`; or handle the failure: `f() catch e { ... }`
```

### the return value must be Int, but this is an error

```binx
fn age(text: String) -> Int {
  if text == "" {
    return Invalid("no age")
  }
  text.len()
}

fn main() {
  print(age(""))
}
```

```text
error: the return value must be Int, but this is an error
 --> app.bx:3:12
  |
3 |     return Invalid("no age")
  |            ^^^^^^^^^^^^^^^^^
  = help: a function that can fail says so in its type: `-> Int!`
```

### `age` must return Int, but its body ends with a value of type an error

```binx
fn age(text: String) -> Int {
  Invalid("no age in {text}")
}

fn main() {
  print(age(""))
}
```

```text
error: `age` must return Int, but its body ends with a value of type an error
 --> app.bx:2:3
  |
2 |   Invalid("no age in {text}")
  |   ^^^^^^^^^^^^^^^^^^^^^^^^^^^
  = help: a function that can fail says so in its type: `-> Int!`
```

### argument 1 of `show` must be String, but this is an error

```binx
fn show(text: String) {
  print(text)
}

fn main() {
  show(NotFound("no order 5"))
}
```

```text
error: argument 1 of `show` must be String, but this is an error
 --> app.bx:6:8
  |
6 |   show(NotFound("no order 5"))
  |        ^^^^^^^^^^^^^^^^^^^^^^
  = help: this makes a failure, and a String goes here: `return` it instead, from a function that can fail
```

### `error` takes one message

```binx
fn f() -> Int! {
  error("a", "b")
}

fn main() {
  print(f() ?? 0)
}
```

```text
error: `error` takes one message
 --> app.bx:2:3
  |
2 |   error("a", "b")
  |   ^^^^^
  = help: return error("user {id} not found")
```

### the message of `error` must be String, but this is Int

```binx
fn f() -> Int! {
  error(404)
}

fn main() {
  print(f() ?? 0)
}
```

```text
error: the message of `error` must be String, but this is Int
 --> app.bx:2:9
  |
2 |   error(404)
  |         ^^^
  = help: turn it into text: `"{404}"`
```

### this `match` does not handle every possible value

```binx
fn f() -> Int! {
  5
}

fn main() {
  match f() {
    ok(v) -> print(v)
  }
}
```

```text
error: this `match` does not handle every possible value
 --> app.bx:6:3
  |
6 |   match f() {
  |   ^^^^^^^^^^^
  = help: add the missing case(s): err(error), or `_ -> ...` for every other case
```

### `!` must come last in a type

```binx
fn f() -> Int!? {
  5
}
```

```text
error: `!` must come last in a type
 --> app.bx:1:15
  |
1 | fn f() -> Int!? {
  |               ^
  = help: `User?!` is a user, none, or an error; `User!?` isn't a type: write the `?` before the `!`
```

### unexpected character `!`

```binx
fn main() {
  let a = true
  if !a {
    print(1)
  }
}
```

```text
error: unexpected character `!`
 --> app.bx:3:6
  |
3 |   if !a {
  |      ^
  = help: use `not` for negation: `if not done {`
```

### `f` returns `!` (nothing, or an error), but its body ends with Int

```binx
fn f() -> ! {
  5
}

fn main() {
  match f() {
    ok -> print(1)
    err(e) -> print(e.message)
  }
}
```

```text
error: `f` returns `!` (nothing, or an error), but its body ends with Int
 --> app.bx:2:3
  |
2 |   5
  |   ^
  = help: a `-> !` function gives no value: remove the last expression, or declare `-> T!` to return it
```

### `??` needs an optional on its left, but this is !

```binx
fn f() -> ! {
  print(1)
}

fn main() {
  let x = f() ?? 0
  print(x)
}
```

```text
error: `??` needs an optional on its left, but this is !
 --> app.bx:6:11
  |
6 |   let x = f() ?? 0
  |           ^^^
  = help: `a ?? b` gives the value inside `a`, or `b` when `a` is none (or an error)
```

### the return value must be Int!, but this is String

```binx
fn f() -> Int! {
  return "five"
}

fn main() {
  print(f() ?? 0)
}
```

```text
error: the return value must be Int!, but this is String
 --> app.bx:2:10
  |
2 |   return "five"
  |          ^^^^^^
  = help: BinX never converts types on its own: convert the value, or change the declared type to String
```

### `Error` is a built-in type

```binx
type Error {
  code: Int
}
```

```text
error: `Error` is a built-in type
 --> app.bx:1:6
  |
1 | type Error {
  |      ^^^^^
  = help: built-in types (Int, Float, Decimal, Bool, String, Bytes, List, Map, Channel, Received, Process, Json, Error) keep their names: pick another name for your type
```

### the arms of this `match` have different types: Int! and String!

```binx
fn a() -> Int! {
  1
}

fn b() -> String! {
  "x"
}

fn pick(x: Bool) -> Int! {
  match x {
    true -> a()
    false -> b()
  }
}

fn main() {
  print(pick(true) ?? 0)
}
```

```text
error: the arms of this `match` have different types: Int! and String!
  --> app.bx:10:3
   |
10 |   match x {
   |   ^^^^^^^^^
   = help: every branch must give a value of the same type
```

### `error` is a built-in function and cannot be redefined

```binx
fn error(msg: String) -> String {
  msg
}

fn main() {
  print(error("x"))
}
```

```text
error: `error` is a built-in function and cannot be redefined
 --> app.bx:1:4
  |
1 | fn error(msg: String) -> String {
  |    ^^^^^
  = help: pick another name, like `my_error`
```

### `NotFound` takes a message, and optionally the fields that are wrong

```binx
fn find() -> Int! {
  return NotFound()
}

fn main() {
  print(find() ?? 0)
}
```

```text
error: `NotFound` takes a message, and optionally the fields that are wrong
 --> app.bx:2:10
  |
2 |   return NotFound()
  |          ^^^^^^^^
  = help: return NotFound("order {id} not found"), or NotFound("check the form", {"email": "required"})
```

### the message of `Invalid` must be String, but this is Int

```binx
fn check() -> ! {
  return Invalid(42)
}

fn main() {
  print(check() ?? 0)
}
```

```text
error: the message of `Invalid` must be String, but this is Int
 --> app.bx:2:18
  |
2 |   return Invalid(42)
  |                  ^^
  = help: turn it into text: `"{42}"`

error: `??` needs an optional on its left, but this is !
 --> app.bx:6:9
  |
6 |   print(check() ?? 0)
  |         ^^^^^^^
  = help: `a ?? b` gives the value inside `a`, or `b` when `a` is none (or an error)
```

### the fields of `Invalid` must be Map[String, String], but this is List[String]

```binx
fn check() -> ! {
  return Invalid("check the form", ["email"])
}

fn main() {
  match check() {
    ok -> print("ok")
    err(e) -> print(e.message)
  }
}
```

```text
error: the fields of `Invalid` must be Map[String, String], but this is List[String]
 --> app.bx:2:36
  |
2 |   return Invalid("check the form", ["email"])
  |                                    ^^^^^^^^^
  = help: BinX never converts types on its own: convert the value, or change the declared type to List[String]
```

### `Missing` is not a case of `Failure`

```binx
fn find() -> Int! {
  return NotFound("gone")
}

fn main() {
  match find() {
    ok(n) -> print(n)
    err(e) -> match e.kind {
      Missing -> print("gone")
      _ -> print("other")
    }
  }
}
```

```text
error: `Missing` is not a case of `Failure`
 --> app.bx:9:7
  |
9 |       Missing -> print("gone")
  |       ^^^^^^^
  = help: its cases are: NotFound, Invalid, Unauthorized, Forbidden, Conflict, Unavailable, Failed
```

### `catch` handles a failure, but this can't fail: it is Int

```binx
fn main() {
  let n = 5 catch 0
  print(n)
}
```

```text
error: `catch` handles a failure, but this can't fail: it is Int
 --> app.bx:2:11
  |
2 |   let n = 5 catch 0
  |           ^
  = help: `catch` goes after something that can fail (`T!`), like `fs.read(path) catch e { ... }`
```

### `Missing` is not a kind of failure

```binx
fn find() -> Int! {
  return NotFound("gone")
}

fn total() -> Int! {
  let n = find() catch Missing {
    return 0
  }
  n
}

fn main() {
  print(total() ?? 0)
}
```

```text
error: `Missing` is not a kind of failure
 --> app.bx:6:24
  |
6 |   let n = find() catch Missing {
  |                        ^^^^^^^
  = help: the kinds are: NotFound, Invalid, Unauthorized, Forbidden, Conflict, Unavailable, Failed
```

### `catch NotFound` passes other kinds of failure on to the caller, but `main` doesn't return a result

```binx
fn find() -> Int! {
  return NotFound("gone")
}

fn main() {
  let n = find() catch NotFound {
    0
  }
  print(n)
}
```

```text
error: `catch NotFound` passes other kinds of failure on to the caller, but `main` doesn't return a result
 --> app.bx:6:24
  |
6 |   let n = find() catch NotFound {
  |                        ^^^^^^^^
  = help: handle every kind here with `catch e { ... }`, or make `main` return one: `-> !`
```

### the `catch` before this one handles every failure, so nothing reaches this one

```binx
fn find(id: Int) -> Int! {
  if id == 0 {
    return Invalid("no such number")
  }
  id
}

fn main() {
  let n = find(0) catch e {
    print(e.message)
    0
  } catch NotFound {
    1
  }
  print(n)
}
```

```text
error: the `catch` before this one handles every failure, so nothing reaches this one
  --> app.bx:12:5
   |
12 |   } catch NotFound {
   |     ^^^^^
   = help: put the ones that name a kind first: `find(id) catch NotFound { ... } catch e { ... }`
```

### another `catch` before this one handles `Invalid` already

```binx
fn find(id: Int) -> Int! {
  if id == 0 {
    return Invalid("no such number")
  }
  id
}

fn main() {
  let n = find(0) catch Invalid {
    0
  } catch Invalid {
    1
  } catch _ {
    2
  }
  print(n)
}
```

```text
error: another `catch` before this one handles `Invalid` already
  --> app.bx:11:11
   |
11 |   } catch Invalid {
   |           ^^^^^^^
   = help: remove one of them
```

### the values these `catch` give have different types: Int and String

```binx
fn find(id: Int) -> Int! {
  if id == 0 {
    return Invalid("no such number")
  }
  id
}

fn main() {
  let n = find(0) catch Invalid {
    0
  } catch _ {
    "none"
  }
  print(n)
}
```

```text
error: the values these `catch` give have different types: Int and String
 --> app.bx:9:11
  |
9 |   let n = find(0) catch Invalid {
  |           ^^^^^^^^^^^^^^^^^^^^^^^
  = help: every branch must give a value of the same type: convert one of them (text from a number: "{n}"; a number from text: `s.to_int()`)
```

### `catch Invalid` passes other kinds of failure on to the caller, but `main` doesn't return a result

```binx
fn find(id: Int) -> Int! {
  if id == 0 {
    return Invalid("no such number")
  }
  id
}

fn main() {
  let n = find(0) catch Invalid {
    0
  } catch NotFound {
    1
  }
  print(n)
}
```

```text
error: `catch Invalid` passes other kinds of failure on to the caller, but `main` doesn't return a result
 --> app.bx:9:25
  |
9 |   let n = find(0) catch Invalid {
  |                         ^^^^^^^
  = help: handle every kind here with `catch e { ... }`, or make `main` return one: `-> !`
```

### this can't give a value: what `catch` handles gives none, but this is Int

```binx
fn save() -> ! {
  return Conflict("taken")
}

fn main() {
  save() catch e {
    5
  }
}
```

```text
error: this can't give a value: what `catch` handles gives none, but this is Int
 --> app.bx:7:5
  |
7 |     5
  |     ^
  = help: after something that gives nothing (`-> !`), a `catch` only does something, like logging the error
```

### the value and its `catch` have different types: Int and String

```binx
fn find() -> Int! {
  return NotFound("gone")
}

fn main() {
  let n = find() catch "none"
  print(n)
}
```

```text
error: the value and its `catch` have different types: Int and String
 --> app.bx:6:11
  |
6 |   let n = find() catch "none"
  |           ^^^^^^^^^^^^^^^^^^^
  = help: every branch must give a value of the same type: convert one of them (text from a number: "{n}"; a number from text: `s.to_int()`)
```

### this makes an error and drops it: the function goes on as if nothing failed

```binx
fn save(x: Int) -> ! {
  if x == 0 {
    error("zero")
  }
  print("saved {x}")
}

fn main() {
  save(0) catch e { print(e.message) }
}
```

```text
error: this makes an error and drops it: the function goes on as if nothing failed
 --> app.bx:3:5
  |
3 |     error("zero")
  |     ^^^^^^^^^^^^^
  = help: to fail here, return it: `return error("...")`
```

### this makes an error and drops it: the function goes on as if nothing failed

```binx
fn save(n: Int) -> ! {
  if n < 0 {
    Invalid("negative")
  }
}

fn main() -> ! {
  save(-1)
}
```

```text
error: this makes an error and drops it: the function goes on as if nothing failed
 --> app.bx:3:5
  |
3 |     Invalid("negative")
  |     ^^^^^^^^^^^^^^^^^^^
  = help: to fail here, return it: `return error("...")`
```

### `save()` can fail, and nothing here handles that

```binx
fn save() -> ! {
  return error("disk full")
}

fn main() {
  let run = fn(n: Int) {
    if n > 0 {
      save()
    }
  }
  run(1)
}
```

```text
error: `save()` can fail, and nothing here handles that
 --> app.bx:8:7
  |
8 |       save()
  |       ^^^^^^
  = help: simplest: change `fn main() {` to `fn main() -> ! {` and write `save()?`; or handle it here: `save() catch e { print(e.message) }`
```

### `find(1)` can fail, and `??` is only for a value that isn't there

```binx
fn find(id: Int) -> Int?! {
  if id == 0 {
    return Unavailable("the database is down")
  }
  none
}

fn main() {
  print(find(1) ?? 0)
}
```

```text
error: `find(1)` can fail, and `??` is only for a value that isn't there
 --> app.bx:9:9
  |
9 |   print(find(1) ?? 0)
  |         ^^^^^^^
  = help: let the failure pass up: write `-> !` before this function's `{`; or, to go on without the value when it fails, `(find(1) catch _ { none }) ?? ...` (`catch e` names the failure, to look at it)
```

### `?? none` changes nothing: `find(1)` gives none by itself when there is no value

```binx
fn find(id: Int) -> Int?! {
  if id == 0 {
    return Unavailable("the database is down")
  }
  none
}

fn main() -> ! {
  let found = find(1) ?? none
  print(found ?? 0)
}
```

```text
error: `?? none` changes nothing: `find(1)` gives none by itself when there is no value
 --> app.bx:9:26
  |
9 |   let found = find(1) ?? none
  |                          ^^^^
  = help: take `?? none` away, and a failure passes up; to go on without the value when it fails: `find(1) catch _ { none }`
```

### this value might be a failure (Way!)

```binx
type Way {
  nodes: List[String]

  fn count(self) -> Int {
    self.nodes.len()
  }
}

fn way() -> Way! {
  Way(["a"])
}

fn main() {
  let w = way()
  print(w.nodes.len())
}
```

```text
error: this value might be a failure (Way!)
  --> app.bx:15:9
   |
15 |   print(w.nodes.len())
   |         ^
   = help: change `fn main() {` to `fn main() -> ! {`, so a failure stops the program with its message; or handle the failure where it comes from: `... catch e { ... }`
```

### this value might be a failure (Way!)

```binx
type Way {
  nodes: List[String]

  fn count(self) -> Int {
    self.nodes.len()
  }
}

fn way() -> Way! {
  Way(["a"])
}

fn main() {
  let w = way()
  print(w.count())
}
```

```text
error: this value might be a failure (Way!)
  --> app.bx:15:9
   |
15 |   print(w.count())
   |         ^
   = help: change `fn main() {` to `fn main() -> ! {`, so a failure stops the program with its message; or handle the failure where it comes from: `... catch e { ... }`
```

### this value might be a failure (Way!)

```binx
type Way {
  nodes: List[String]

  fn count(self) -> Int {
    self.nodes.len()
  }
}

fn way() -> Way! {
  Way(["a"])
}

fn main() {
  let w = way()
  for n in w {
    print(n)
  }
}
```

```text
error: this value might be a failure (Way!)
  --> app.bx:15:12
   |
15 |   for n in w {
   |            ^
   = help: change `fn main() {` to `fn main() -> ! {`, so a failure stops the program with its message; or handle the failure where it comes from: `... catch e { ... }`
```

### this value might be a failure (Way!)

```binx
type Way {
  nodes: List[String]

  fn count(self) -> Int {
    self.nodes.len()
  }
}

fn way() -> Way! {
  Way(["a"])
}

fn size() -> Int {
  let w = way()
  w.count()
}

fn main() {
  print(size())
}
```

```text
error: this value might be a failure (Way!)
  --> app.bx:15:3
   |
15 |   w.count()
   |   ^
   = help: change the first line to `fn size() -> Int! {`, so a failure goes to the caller; or handle the failure where it comes from: `... catch e { ... }`
```

### an Error can't be printed directly

```binx
fn find() -> Int! {
  NotFound("order 7")
}

fn main() {
  let _ = find() catch e {
    print(e)
    0
  }
}
```

```text
error: an Error can't be printed directly
 --> app.bx:7:11
  |
7 |     print(e)
  |           ^
  = help: print one field: `print(e.message)`, or put several in a string: `print("{e.message}")`; to see it all while debugging: `dump(e)`
```

## sensitive

### BinX has no attribute `#[Validate]`

```binx
type Login {
  #[Validate]
  user: String
}

fn main() {
  print(Login("ana").user)
}
```

```text
error: BinX has no attribute `#[Validate]`
 --> app.bx:2:3
  |
2 |   #[Validate]
  |   ^^^^^^^^^^^
  = help: BinX knows `#[Sensitive]` (hides a value from logs and dumps), on a field or a type, and `#[Tag(name)]` (marks code for `binx tags`). Others are marks that a file or a package declares: a `type` with `#[Mark]` above it
```

### BinX has no attribute `#[SensitiveParameter]`

```binx
type Login {
  #[SensitiveParameter]
  password: String
}

fn main() {
  print(Login("x").password)
}
```

```text
error: BinX has no attribute `#[SensitiveParameter]`
 --> app.bx:2:3
  |
2 |   #[SensitiveParameter]
  |   ^^^^^^^^^^^^^^^^^^^^^
  = help: write it `#[Sensitive]`
```

### `#[Sensitive]` goes on a field or a type, not a method

```binx
type Login {
  password: String

  #[Sensitive]
  fn show(self) -> String {
    self.password
  }
}

fn main() {
  print(Login("x").show())
}
```

```text
error: `#[Sensitive]` goes on a field or a type, not a method
 --> app.bx:5:3
  |
5 |   fn show(self) -> String {
  |   ^^
  = help: put it on the line above the field to hide: `#[Sensitive]` then `password: String`
```

### `#[Sensitive]` goes on a type or a field, but this is `fn`

```binx
#[Sensitive]
fn main() {
  print("hi")
}
```

```text
error: `#[Sensitive]` goes on a type or a field, but this is `fn`
 --> app.bx:1:1
  |
1 | #[Sensitive]
  | ^^^^^^^^^^^^
  = help: put it on the line above `type`, to hide every field, or above one field inside the type
```

### `#[Sensitive]` is written twice

```binx
type Login {
  #[Sensitive]
  #[Sensitive]
  password: String
}

fn main() {
  print(Login("x").password)
}
```

```text
error: `#[Sensitive]` is written twice
 --> app.bx:3:3
  |
3 |   #[Sensitive]
  |   ^^^^^^^^^^^^
  = help: once is enough: remove one
```

### an attribute goes on its own line

```binx
type Login {
  #[Sensitive] password: String
}

fn main() {
  print(Login("x").password)
}
```

```text
error: an attribute goes on its own line
 --> app.bx:2:16
  |
2 |   #[Sensitive] password: String
  |                ^^^^^^^^
  = help: put what it marks on the next line: `#[Sensitive]`, then `password: String`
```

## settings

### `env.settings` takes the type to fill

```binx
import env

fn main() -> ! {
  let c = env.settings()?
  print(c)
}
```

```text
error: `env.settings` takes the type to fill
 --> app.bx:4:15
  |
4 |   let c = env.settings()?
  |               ^^^^^^^^
  = help: write the type's name: `env.settings(Config)?`, or with a prefix for its variables: `env.settings(Config, "APP_")?`
```

### `Nope` isn't a type

```binx
import env

fn main() -> ! {
  let c = env.settings(Nope)?
  print(c)
}
```

```text
error: `Nope` isn't a type
 --> app.bx:4:11
  |
4 |   let c = env.settings(Nope)?
  |           ^^^^^^^^^^^^^^^^^^
  = help: `env.settings` fills a type with fields: `type Config { port: Int }`, then `env.settings(Config)?`
```

### `Config.tags` is a List[String], which an environment variable can't hold

```binx
import env

type Config {
  tags: List[String]
}

fn main() -> ! {
  let c = env.settings(Config)?
  print(c.tags)
}
```

```text
error: `Config.tags` is a List[String], which an environment variable can't hold
 --> app.bx:8:11
  |
8 |   let c = env.settings(Config)?
  |           ^^^^^^^^^^^^^^^^^^^^
  = help: settings are String, Int, Float, Decimal, Bool or an enum whose cases have no fields, or optional (`Int?`) when they may be missing
```

### `Mode` has no fields to fill

```binx
import env

enum Mode {
  Fast
  Slow
}

fn main() -> ! {
  let c = env.settings(Mode)?
  print(c)
}
```

```text
error: `Mode` has no fields to fill
 --> app.bx:9:11
  |
9 |   let c = env.settings(Mode)?
  |           ^^^^^^^^^^^^^^^^^^
  = help: `env.settings` fills a type with fields, one per variable: `type Config { port: Int }`
```

### `env.settings` takes the type to fill

```binx
import env

fn main() -> ! {
  let c = env.settings(1)?
  print(c)
}
```

```text
error: `env.settings` takes the type to fill
 --> app.bx:4:15
  |
4 |   let c = env.settings(1)?
  |               ^^^^^^^^
  = help: write the type's name: `env.settings(Config)?`, or with a prefix for its variables: `env.settings(Config, "APP_")?`
```

### `env.settings` takes the type to fill

```binx
import env
import time

fn main() -> ! {
  let c = env.settings(time.zone.x)?
  print(c)
}
```

```text
error: `env.settings` takes the type to fill
 --> app.bx:5:15
  |
5 |   let c = env.settings(time.zone.x)?
  |               ^^^^^^^^
  = help: write the type's name: `env.settings(Config)?`, or with a prefix for its variables: `env.settings(Config, "APP_")?`
```

## Variables, loops and returns

### `n` is assigned but its value is never used

```binx
fn main() {
  var n = 1
  n = 2
}
```

```text
error: `n` is assigned but its value is never used
 --> app.bx:2:7
  |
2 |   var n = 1
  |       ^
  = help: remove it, or name it `_n` to keep it on purpose (`binx check --fix` can do this)

1 piece of unused or unreachable code: run `binx check --fix app.bx` to see the fix and apply it
```

### `n` is assigned but its value is never used

```binx
fn one() -> Int {
  1
}

fn main() {
  var n = one()
  n = 2
}
```

```text
error: `n` is assigned but its value is never used
 --> app.bx:6:7
  |
6 |   var n = one()
  |       ^
  = help: its value calls a function or could stop the program, so this needs your decision: remove it, or rename it `_n` everywhere to keep it on purpose

1 piece of unused or unreachable code to fix by hand
```

### `x` is already declared in this block

```binx
fn main() {
  let x = 1
  let x = 2
  print(x)
}
```

```text
error: `x` is already declared in this block
 --> app.bx:3:7
  |
3 |   let x = 2
  |       ^
  = help: to change it, declare it with `var` and assign: `x = ...`
```

### this expression produces no value to store

```binx
fn nothing() {
}

fn main() {
  let x = nothing()
  print(x)
}
```

```text
error: this expression produces no value to store
 --> app.bx:5:11
  |
5 |   let x = nothing()
  |           ^^^^^^^^^
  = help: this function gives no result: declare one in its signature (`fn name() -> Int`), or don't store it
```

### cannot tell what type `xs` should have

```binx
fn main() {
  var xs = []
  print(xs.len())
}
```

```text
error: cannot tell what type `xs` should have
 --> app.bx:2:12
  |
2 |   var xs = []
  |            ^^
  = help: write the type, e.g. `var xs: List[Int] = []`
```

### cannot tell what type `m` should have

```binx
fn main() {
  var m = {}
  print(m.len())
}
```

```text
error: cannot tell what type `m` should have
 --> app.bx:2:11
  |
2 |   var m = {}
  |           ^^
  = help: write the type, e.g. `var m: Map[String, Int] = {}`
```

### cannot tell what type `n` should have

```binx
fn main() {
  let n = none
  print(n ?? 0)
}
```

```text
error: cannot tell what type `n` should have
 --> app.bx:2:11
  |
2 |   let n = none
  |           ^^^^
  = help: write the type, e.g. `let n: Int? = none`
```

### `y` is not declared

```binx
fn main() {
  y = 1
}
```

```text
error: `y` is not declared
 --> app.bx:2:3
  |
2 |   y = 1
  |   ^
  = help: declare it first: `var y = ...`
```

### cannot change `x`: it was declared with `let`

```binx
fn main() {
  let x = 1
  x = 2
  print(x)
}
```

```text
error: cannot change `x`: it was declared with `let`
 --> app.bx:3:3
  |
3 |   x = 2
  |   ^
  = help: declare it with `var x = ...` if it needs to change
```

### cannot modify `xs`: it was declared with `let`

```binx
fn main() {
  let xs = [1, 2]
  xs[0] = 3
  print(xs.len())
}
```

```text
error: cannot modify `xs`: it was declared with `let`
 --> app.bx:3:3
  |
3 |   xs[0] = 3
  |   ^^
  = help: declare it with `var xs = ...` if it needs to change
```

### cannot loop over a Map directly

```binx
fn main() {
  let m = {"a": 1}
  for k in m {
    print(k)
  }
}
```

```text
error: cannot loop over a Map directly
 --> app.bx:3:12
  |
3 |   for k in m {
  |            ^
  = help: name both the key and the value: `for key, value in m`; or loop over one of them: `for key in m.keys()`, `for value in m.values()`
```

### cannot loop over Int

```binx
fn main() {
  for k in 5 {
    print(k)
  }
}
```

```text
error: cannot loop over Int
 --> app.bx:2:12
  |
2 |   for k in 5 {
  |            ^
  = help: `for` loops over a list, a channel, or a range of numbers like `0..10`
```

### only your own functions can be spawned

```binx
fn main() {
  spawn print("x")
}
```

```text
error: only your own functions can be spawned
 --> app.bx:2:9
  |
2 |   spawn print("x")
  |         ^^^^^^^^^^
  = help: write a function for the process to run, then `spawn that_function(args)`
```

### `break` and `continue` can only be used inside a loop

```binx
fn main() {
  break
}
```

```text
error: `break` and `continue` can only be used inside a loop
 --> app.bx:2:3
  |
2 |   break
  |   ^^^^^
  = help: to leave a function early, use `return`
```

### `f` must return Int, but this `return` has no value

```binx
fn f() -> Int {
  return
}

fn main() {
  print(f())
}
```

```text
error: `f` must return Int, but this `return` has no value
 --> app.bx:2:3
  |
2 |   return
  |   ^^^^^^
  = help: give the `return` a value: `return 0`
```

### `f` returns a value, but its first line doesn't say what type

```binx
fn f() {
  return 1
}

fn main() {
  f()
}
```

```text
error: `f` returns a value, but its first line doesn't say what type
 --> app.bx:2:10
  |
2 |   return 1
  |          ^
  = help: write `fn f() -> Int {`
```

### the value of `n` must be Int, but this is String

```binx
fn main() {
  let n: Int = "one"
  print(n)
}
```

```text
error: the value of `n` must be Int, but this is String
 --> app.bx:2:16
  |
2 |   let n: Int = "one"
  |                ^^^^^
  = help: remove the quotes to write a number: `5`, not `"5"`
```

### the value of `n` must be Int, but this is Int?

```binx
fn main() {
  let m = {"a": 1}
  let n: Int = m["a"]
  print(n)
}
```

```text
error: the value of `n` must be Int, but this is Int?
 --> app.bx:3:16
  |
3 |   let n: Int = m["a"]
  |                ^^^^^^
  = help: `m["a"]` might be none: give a default, `m["a"] ?? 0`, or check it with `match m["a"] { some(v) -> ...  none -> ... }`
```

### this value might be none (City?)

```binx
type City {
  people: Int
}

fn main() {
  var m = {"Laval": City(438_366)}
  m["Laval"].people = 1
}
```

```text
error: this value might be none (City?)
 --> app.bx:7:3
  |
7 |   m["Laval"].people = 1
  |   ^^^^^^^^^^
  = help: reading a Map gives an optional, so a value inside a Map can't be changed in place: read it, change the copy, then store it back: `var v = m[k] ?? default`, change `v`, `m[k] = v`
```

### this value might be none (List[Int]?)

```binx
fn main() {
  var m: Map[String, List[Int]] = {}
  m["a"].push(1)
}
```

```text
error: this value might be none (List[Int]?)
 --> app.bx:3:3
  |
3 |   m["a"].push(1)
  |   ^^^^^^
  = help: reading a Map gives an optional, so a value inside a Map can't be changed in place: read it, change the copy, then store it back: `var v = m[k] ?? default`, change `v`, `m[k] = v`
```

### this value might be none (List[Int]?)

```binx
fn main() {
  let xs: List[Int]? = none
  print(xs.len())
}
```

```text
error: this value might be none (List[Int]?)
 --> app.bx:3:9
  |
3 |   print(xs.len())
  |         ^^
  = help: unwrap it first with `match`, or give a default with `??`
```

### this code never runs

```binx
fn first(xs: List[Int]) -> Int {
  return xs[0]
  print("done")
}

fn main() {
  print(first([1]))
}
```

```text
error: this code never runs
 --> app.bx:3:3
  |
3 |   print("done")
  |   ^^^^^^^^^^^^^
  = help: it comes after the `return` above it: remove it, or move it before (`binx check --fix` removes it)

1 piece of unused or unreachable code: run `binx check --fix app.bx` to see the fix and apply it
```

### this code never runs

```binx
fn main() {
  for i in 0..3 {
    break
    print(i)
  }
}
```

```text
error: this code never runs
 --> app.bx:4:5
  |
4 |     print(i)
  |     ^^^^^^^^
  = help: it comes after the `break` above it: remove it, or move it before (`binx check --fix` removes it)

1 piece of unused or unreachable code: run `binx check --fix app.bx` to see the fix and apply it
```

### this code never runs

```binx
fn main() {
  panic("stop")
  print("after")
}
```

```text
error: this code never runs
 --> app.bx:3:3
  |
3 |   print("after")
  |   ^^^^^^^^^^^^^^
  = help: it comes after the `panic` above it: remove it, or move it before (`binx check --fix` removes it)

1 piece of unused or unreachable code: run `binx check --fix app.bx` to see the fix and apply it
```

### this code never runs

```binx
fn sign(n: Int) -> Int {
  if n < 0 {
    return -1
  } else {
    return 1
  }
  return 0
}

fn main() {
  print(sign(2))
}
```

```text
error: this code never runs
 --> app.bx:7:3
  |
7 |   return 0
  |   ^^^^^^^^
  = help: it comes after the statement above it, which never finishes (every branch returns, breaks or panics): remove it, or move it before (`binx check --fix` removes it)

1 piece of unused or unreachable code: run `binx check --fix app.bx` to see the fix and apply it
```

### this code never runs

```binx
fn first_even(xs: List[Int]) -> Int {
  var i = 0
  while true {
    if xs[i] % 2 == 0 {
      return xs[i]
    }
    i += 1
  }
  -1
}

fn main() {
  print(first_even([1, 2]))
}
```

```text
error: this code never runs
 --> app.bx:9:3
  |
9 |   -1
  |   ^^
  = help: it comes after the `while true` loop above it, which has no `break` (only `return` leaves it): remove it, or move it before (`binx check --fix` removes it)

1 piece of unused or unreachable code: run `binx check --fix app.bx` to see the fix and apply it
```

### `first_even` must return Int, but its body can finish without a value

```binx
fn first_even(xs: List[Int]) -> Int {
  var i = 0
  while true {
    if xs[i] % 2 == 0 {
      return xs[i]
    }
    if i > 10 {
      break
    }
    i += 1
  }
}

fn main() {
  print(first_even([1, 2]))
}
```

```text
error: `first_even` must return Int, but its body can finish without a value
 --> app.bx:3:3
  |
3 |   while true {
  |   ^^^^^^^^^^^^
  = help: the last expression of a function is its result; every `if` used as a result needs an `else`
```

### BinX has no `elseif`

```binx
fn main() {
  let x = 1
  if x > 0 {
    print(x)
  } elseif x < 0 {
    print(0)
  }
}
```

```text
error: BinX has no `elseif`
 --> app.bx:5:5
  |
5 |   } elseif x < 0 {
  |     ^^^^^^
  = help: write `} else if condition {`, with a space between `else` and `if`
```

### an `if` condition must be Bool, but this is Int

```binx
fn main() {
  let count = 3
  if count {
    print(count)
  }
}
```

```text
error: an `if` condition must be Bool, but this is Int
 --> app.bx:3:6
  |
3 |   if count {
  |      ^^^^^
  = help: BinX has no "truthy" numbers: compare instead, like `if count > 0 {` or `if count != 0 {`
```

### a `while` condition must be Bool, but this is String

```binx
fn main() {
  let name = "Ana"
  while name {
    print(name)
  }
}
```

```text
error: a `while` condition must be Bool, but this is String
 --> app.bx:3:9
  |
3 |   while name {
  |         ^^^^
  = help: BinX has no "truthy" strings: compare instead, like `if name != "" {` or `if name.len() > 0 {`
```

### an `if` condition must be Bool, but this is List[Int]

```binx
fn main() {
  let items = [1, 2]
  if items {
    print(items.len())
  }
}
```

```text
error: an `if` condition must be Bool, but this is List[Int]
 --> app.bx:3:6
  |
3 |   if items {
  |      ^^^^^
  = help: compare the length instead, like `if items.len() > 0 {`
```

### an `if` condition must be Bool, but this is Int?

```binx
fn main() {
  let n: Int? = 3
  if n {
    print(1)
  }
}
```

```text
error: an `if` condition must be Bool, but this is Int?
 --> app.bx:3:6
  |
3 |   if n {
  |      ^
  = help: to check for a value, use `match x { some(v) -> ...  none -> ... }`, or give a default with `??`
```

### only your own functions can be spawned

```binx
fn main() {
  let p = spawn print("x")
  print("{p}")
}
```

```text
error: only your own functions can be spawned
 --> app.bx:2:17
  |
2 |   let p = spawn print("x")
  |                 ^^^^^^^^^^
  = help: write a function for the process to run, then `spawn that_function(args)`
```

### Process has no method `wait`

```binx
fn w() {
}

fn main() {
  let p = spawn w()
  let _ = p.wait()
}
```

```text
error: Process has no method `wait`
 --> app.bx:6:13
  |
6 |   let _ = p.wait()
  |             ^^^^
  = help: `import process`: what a process can be asked, like `wait`, `stop` and `watch`, comes from that module
```

### argument 1 of `process.wait` must be Process, but this is Int

```binx
import process

fn main() {
  let _ = process.wait(3)
}
```

```text
error: argument 1 of `process.wait` must be Process, but this is Int
 --> app.bx:4:24
  |
4 |   let _ = process.wait(3)
  |                        ^
  = help: BinX never converts types on its own: convert the value, or change the declared type to Int
```

### `_` is not a BinX name

```binx
fn main() {
  let _ = 1
  print(_)
}
```

```text
error: `_` is not a BinX name
 --> app.bx:3:9
  |
3 |   print(_)
  |         ^
  = help: `_` throws a value away, so it can't be read: give it a name, like `let result = ...`
```

### the time limit (milliseconds) must be Int, but this is String

```binx
fn main() {
  let c: Channel[Int] = channel()
  let _ = c.receive_within("5 seconds")
}
```

```text
error: the time limit (milliseconds) must be Int, but this is String
 --> app.bx:3:28
  |
3 |   let _ = c.receive_within("5 seconds")
  |                            ^^^^^^^^^^^
  = help: remove the quotes to write a number: `5`, not `"5"`
```

### this pattern cannot match a value of type Received[Int]

```binx
fn main() {
  let c: Channel[Int] = channel()
  match c.receive_within(200) {
    some(n) -> print(n)
    none -> print("nothing")
  }
}
```

```text
error: this pattern cannot match a value of type Received[Int]
 --> app.bx:4:5
  |
4 |     some(n) -> print(n)
  |     ^^^^^^^
  = help: `receive_within` answers `Message(x)`, `TimedOut` or `Closed`; for a value or none, add `.value()`
```

### `??` needs an optional on its left, but this is Received[Int]

```binx
fn main() {
  let c: Channel[Int] = channel()
  print(c.receive_within(200) ?? 0)
}
```

```text
error: `??` needs an optional on its left, but this is Received[Int]
 --> app.bx:3:9
  |
3 |   print(c.receive_within(200) ?? 0)
  |         ^^^^^^^^^^^^^^^^^^^^^
  = help: add `.value()` first: `ch.receive_within(200).value() ?? 0` gives the default when the time is up and when the channel is closed; use `match` to tell them apart
```

### `value` takes no arguments

```binx
fn main() {
  let c: Channel[Int] = channel()
  print(c.receive_within(200).value(0) ?? 0)
}
```

```text
error: `value` takes no arguments
 --> app.bx:3:9
  |
3 |   print(c.receive_within(200).value(0) ?? 0)
  |         ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^
  = help: e.g. `jobs.receive_within(200).value() ?? 0`
```

### `send_within` takes 2 argument(s)

```binx
fn main() {
  let c: Channel[Int] = channel(1)
  if c.send_within(5) {
    print("sent")
  }
}
```

```text
error: `send_within` takes 2 argument(s)
 --> app.bx:3:6
  |
3 |   if c.send_within(5) {
  |      ^^^^^^^^^^^^^^^^
  = help: e.g. `if not jobs.send_within(job, 50) { ... }` (waits at most 50 ms for room)
```

### `receive_within` takes 1 argument(s)

```binx
fn main() {
  let c: Channel[Int] = channel()
  let _ = c.receive_within()
}
```

```text
error: `receive_within` takes 1 argument(s)
 --> app.bx:3:11
  |
3 |   let _ = c.receive_within()
  |           ^^^^^^^^^^^^^^^^^^
  = help: e.g. `jobs.receive_within(5000)` (waits at most 5 seconds)
```

### cannot tell what this named channel carries

```binx
fn main() {
  channel_named("orders").close()
}
```

```text
error: cannot tell what this named channel carries
 --> app.bx:2:3
  |
2 |   channel_named("orders").close()
  |   ^^^^^^^^^^^^^^^^^^^^^^^
  = help: write its type where you keep it: `let inbox: Channel[Email] = channel_named("mailer")`
```

### cannot tell what type `c` should have

```binx
fn main() {
  let c = channel_named("orders")
  c.close()
}
```

```text
error: cannot tell what type `c` should have
 --> app.bx:2:11
  |
2 |   let c = channel_named("orders")
  |           ^^^^^^^^^^^^^^^^^^^^^^^
  = help: write the type, e.g. `let c: List[Int] = []`
```

### the channel's name must be String, but this is Int

```binx
fn main() {
  let c: Channel[Int] = channel_named(42)
  c.close()
}
```

```text
error: the channel's name must be String, but this is Int
 --> app.bx:2:39
  |
2 |   let c: Channel[Int] = channel_named(42)
  |                                       ^^
  = help: turn it into text: `"{42}"`
```

### `channel_named` is a built-in function and cannot be redefined

```binx
fn channel_named(name: String) -> Int {
  1
}

fn main() {
  print(channel_named("x"))
}
```

```text
error: `channel_named` is a built-in function and cannot be redefined
 --> app.bx:1:4
  |
1 | fn channel_named(name: String) -> Int {
  |    ^^^^^^^^^^^^^
  = help: pick another name, like `my_channel_named`
```

### the result of this line goes nowhere

```binx
fn main() {
  let price = 100
  let discount = 30
  let total = price
    - discount
  print(total)
}
```

```text
error: the result of this line goes nowhere
 --> app.bx:5:5
  |
5 |     - discount
  |     ^^^^^^^^^^
  = help: to go on with the calculation of the line above, put the whole calculation in parentheses: `let total = (`, one value per line, then `)`
```

### the result of this line goes nowhere

```binx
fn main() {
  var price = 100
  price == 5
  print(price)
}
```

```text
error: the result of this line goes nowhere
 --> app.bx:3:3
  |
3 |   price == 5
  |   ^^^^^^^^^^
  = help: `==` compares: to change the variable, write a single `=`
```

### the result of this line goes nowhere

```binx
fn main() {
  var price = 100
  price * 2
  print(price)
}
```

```text
error: the result of this line goes nowhere
 --> app.bx:3:3
  |
3 |   price * 2
  |   ^^^^^^^^^
  = help: keep it in a variable (`let total = ...`), use it (`print(...)`, `return ...`), or remove the line
```

### the result of this line goes nowhere

```binx
fn total(price: Int, shipping: Int) {
  price + shipping
}

fn main() {
  total(100, 20)
}
```

```text
error: the result of this line goes nowhere
 --> app.bx:2:3
  |
2 |   price + shipping
  |   ^^^^^^^^^^^^^^^^
  = help: if it is what `total` returns, say so in its first line: `fn total(price: Int, shipping: Int) -> Int {`; if not, remove the line
```

### the result of this line goes nowhere

```binx
fn main() {
  let city: String? = none
  match city {
    some(name) -> print(name)
    none -> false
  }
}
```

```text
error: the result of this line goes nowhere
 --> app.bx:5:13
  |
5 |     none -> false
  |             ^^^^^
  = help: use the value, or remove the line; where there is nothing to do, like in a `match` case, write `{}`
```

### `greet("Ana")` gives String, and nothing uses it

```binx
fn greet(name: String) -> String {
  "Bonjour {name}"
}

fn main() {
  greet("Ana")
}
```

```text
error: `greet("Ana")` gives String, and nothing uses it
 --> app.bx:6:3
  |
6 |   greet("Ana")
  |   ^^^^^^^^^^^^
  = help: keep it (`let answer = greet("Ana")`) or use it (`print(...)`, `return ...`); to ignore it on purpose, write `let _ = greet("Ana")`
```

### `add([1, 2, 3], 4)` gives List[Int], and nothing uses it

```binx
fn add(xs: List[Int], n: Int) -> List[Int] {
  var out = xs
  out.push(n)
  out
}

fn save() -> ! {
  add([1, 2, 3], 4)
}

fn main() -> ! {
  save()
}
```

```text
error: `add([1, 2, 3], 4)` gives List[Int], and nothing uses it
 --> app.bx:8:3
  |
8 |   add([1, 2, 3], 4)
  |   ^^^^^^^^^^^^^^^^^
  = help: keep it (`let answer = add([1, 2, 3], 4)`) or use it (`print(...)`, `return ...`); to ignore it on purpose, write `let _ = add([1, 2, 3], 4)`
```

### `slug` is not declared

```binx
fn show(path: String) {
  print(path)
}

fn main() {
  show("/posts/{slug}")
}
```

```text
error: `slug` is not declared
 --> app.bx:6:17
  |
6 |   show("/posts/{slug}")
  |                 ^^^^
  = help: a route's path goes in single quotes, where `{slug}` stays as written: `'/posts/{slug}'`; in double quotes it's the value of a variable
```

### a part of `order` can't change while it may be a failure

```binx
type Order {
  city: String
}

fn find(id: Int) -> Order! {
  Order("Montreal")
}

fn moved() -> Order! {
  var order: Order! = Order("Quebec")
  order = find(1)
  order.city = "Laval"
  order
}

fn main() -> ! {
  print(moved()?.city)
}
```

```text
error: a part of `order` can't change while it may be a failure
  --> app.bx:12:3
   |
12 |   order.city = "Laval"
   |   ^^^^^^^^^^
   = help: take the value out into a `var`, which passes a failure up, change that one, and put it back
```

### a line of `select` receives from a channel

```binx
fn main() {
  let c: Channel[Int] = channel(1)
  select {
    x = c -> print(x)
  }
}
```

```text
error: a line of `select` receives from a channel
 --> app.bx:4:9
  |
4 |     x = c -> print(x)
  |         ^
  = help: each line waits for a message, `job = jobs.receive() -> work(job)`, or, once, for the time: `after 5_000 -> ...` (milliseconds)
```

### in a `select`, the time limit is a line of its own

```binx
fn main() {
  let c: Channel[Int] = channel(1)
  select {
    x = c.receive_within(50) -> print("{x.value() ?? 0}")
  }
}
```

```text
error: in a `select`, the time limit is a line of its own
 --> app.bx:4:9
  |
4 |     x = c.receive_within(50) -> print("{x.value() ?? 0}")
  |         ^^^^^^^^^^^^^^^^^^^^
  = help: write `jobs.receive()` here, and `after 5_000 -> ...` as the last line: it counts for all the channels
```

### a line of `select` has no `let`

```binx
fn main() {
  let c: Channel[Int] = channel(1)
  select {
    let x = c.receive() -> print("{x ?? 0}")
  }
}
```

```text
error: a line of `select` has no `let`
 --> app.bx:4:5
  |
4 |     let x = c.receive() -> print("{x ?? 0}")
  |     ^^^
  = help: write only the name: `job = jobs.receive() -> work(job)`
```

### `select` needs at least one channel

```binx
fn main() {
  select {
    after 50 -> print("late")
  }
}
```

```text
error: `select` needs at least one channel
 --> app.bx:2:3
  |
2 |   select {
  |   ^^^^^^
  = help: add a line for each channel, like `job = jobs.receive() -> work(job)`; to wait only for the time, use `time.sleep(ms)`
```

### this `select` has two time limits

```binx
fn main() {
  let c: Channel[Int] = channel(1)
  select {
    c.receive() -> print("heard")
    after 50 -> print("late")
    after 80 -> print("later")
  }
}
```

```text
error: this `select` has two time limits
 --> app.bx:6:5
  |
6 |     after 80 -> print("later")
  |     ^^^^^
  = help: keep the shorter one: the other never comes
```

### `select` waits for channels, but this is List[Int]

```binx
fn main() {
  let xs = [1, 2]
  select {
    xs.receive() -> print("heard")
  }
}
```

```text
error: `select` waits for channels, but this is List[Int]
 --> app.bx:3:3
  |
3 |   select {
  |   ^^^^^^
  = help: let a process send what comes from elsewhere to a channel: `spawn read(conn, lines)`, and here `lines.receive()`
```

### the time limit of a `select` must be Int, but this is String

```binx
fn main() {
  let c: Channel[Int] = channel(1)
  select {
    c.receive() -> print("heard")
    after "5 seconds" -> print("late")
  }
}
```

```text
error: the time limit of a `select` must be Int, but this is String
 --> app.bx:5:11
  |
5 |     after "5 seconds" -> print("late")
  |           ^^^^^^^^^^^
  = help: it's a number of milliseconds: `after 5_000 -> ...` is 5 seconds
```

### `x` is declared but never used

```binx
fn main() {
  let c: Channel[Int] = channel(1)
  select {
    x = c.receive() -> print("heard")
  }
}
```

```text
error: `x` is declared but never used
 --> app.bx:4:5
  |
4 |     x = c.receive() -> print("heard")
  |     ^
  = help: remove it, or name it `_x` to keep it on purpose (`binx check --fix` can do this)

1 piece of unused or unreachable code: run `binx check --fix app.bx` to see the fix and apply it
```

### this `{` is never closed

```binx
fn main() {
  let c: Channel[Int] = channel(1)
  select {
    c.receive() -> print("heard")
```

```text
error: this `{` is never closed
 --> app.bx:3:10
  |
3 |   select {
  |          ^
  = help: add a `}` to close this `select`; if it looks closed, a `{` inside it is the one missing its `}`
```

### a loop over a range has one name

```binx
fn main() {
  for i, n in 0..3 {
    print("{i} {n}")
  }
}
```

```text
error: a loop over a range has one name
 --> app.bx:2:10
  |
2 |   for i, n in 0..3 {
  |          ^
  = help: a range's items are the numbers themselves: `for i in 0..10 {`
```

### a loop over a channel has one name

```binx
fn main() {
  let c: Channel[Int] = channel(1)
  for i, n in c {
    print("{i} {n}")
  }
}
```

```text
error: a loop over a channel has one name
 --> app.bx:3:15
  |
3 |   for i, n in c {
  |               ^
  = help: messages have no number: `for x in channel`, and count them in a `var`
```

### a loop has one or two names

```binx
fn main() {
  for a, b, c in ["x"] {
    print("{a}{b}{c}")
  }
}
```

```text
error: a loop has one or two names
 --> app.bx:2:11
  |
2 |   for a, b, c in ["x"] {
  |           ^
  = help: `for x in list`, `for i, x in list` or `for key, value in map`
```

### both names of this loop are `x`

```binx
fn main() {
  for x, x in ["a"] {
    print(x)
  }
}
```

```text
error: both names of this loop are `x`
 --> app.bx:2:10
  |
2 |   for x, x in ["a"] {
  |          ^
  = help: give the number and the item a name each: `for i, x in list`
```

### cannot loop over String with two names

```binx
fn main() {
  for i, letter in "abc" {
    print("{i} {letter}")
  }
}
```

```text
error: cannot loop over String with two names
 --> app.bx:2:20
  |
2 |   for i, letter in "abc" {
  |                    ^^^^^
  = help: `for i, x in list` gives each item with its number, `for key, value in map` each key with its value
```

### nothing says what this holds, and it's empty

```binx
fn main() {
  for i, x in [] {
    print("{i} {x}")
  }
}
```

```text
error: nothing says what this holds, and it's empty
 --> app.bx:2:15
  |
2 |   for i, x in [] {
  |               ^^
  = help: give it a name and a type first: `let list: List[Int] = []`
```

### `i` is declared but never used

```binx
fn main() {
  for i, city in ["Laval"] {
    print(city)
  }
}
```

```text
error: `i` is declared but never used
 --> app.bx:2:7
  |
2 |   for i, city in ["Laval"] {
  |       ^
  = help: remove it, or name it `_i` to keep it on purpose (`binx check --fix` can do this)

1 piece of unused or unreachable code: run `binx check --fix app.bx` to see the fix and apply it
```

### expected `in` after the loop variables, found `cities`

```binx
fn main() {
  let cities = ["Laval"]
  for i, city cities {
    print("{i} {city}")
  }
}
```

```text
error: expected `in` after the loop variables, found `cities`
 --> app.bx:3:15
  |
3 |   for i, city cities {
  |               ^^^^^^
  = help: a loop is written `for item in list {`, `for i, item in list {` or `for i in 0..10 {`
```

### this value might be a failure (List[Int]!)

```binx
fn load() -> List[Int]! {
  [1]
}

fn main() {
  for i, x in load() {
    print("{i} {x}")
  }
}
```

```text
error: this value might be a failure (List[Int]!)
 --> app.bx:6:15
  |
6 |   for i, x in load() {
  |               ^^^^^^
  = help: change `fn main() {` to `fn main() -> ! {`, so a failure stops the program with its message; or handle the failure where it comes from: `... catch e { ... }`
```

## tags

### a tag needs at least one name in parentheses

```binx
#[Tag]
fn total() -> Int {
  42
}

fn main() {
  print(total())
}
```

```text
error: a tag needs at least one name in parentheses
 --> app.bx:1:1
  |
1 | #[Tag]
  | ^^^^^
  = help: a tag is written `#[Tag(sql)]`, or with several names and a title and description: `#[Tag(sql, payments, title: "Refund an order", description: "...")]`
```

### a tag needs at least one name

```binx
#[Tag()]
fn total() -> Int {
  42
}

fn main() {
  print(total())
}
```

```text
error: a tag needs at least one name
 --> app.bx:1:1
  |
1 | #[Tag()]
  | ^^^^^^^
  = help: a tag is written `#[Tag(sql)]`, or with several names and a title and description: `#[Tag(sql, payments, title: "Refund an order", description: "...")]`
```

### `Sql` isn't a tag name

```binx
#[Tag(Sql)]
fn total() -> Int {
  42
}

fn main() {
  print(total())
}
```

```text
error: `Sql` isn't a tag name
 --> app.bx:1:7
  |
1 | #[Tag(Sql)]
  |       ^^^
  = help: a tag name is in lowercase letters, digits, `_`, `-` and `.`, and starts with a letter: `sql`, `payments`, `db.read`
```

### the tag `sql` is written twice

```binx
#[Tag(sql, reports, sql)]
fn total() -> Int {
  42
}

fn main() {
  print(total())
}
```

```text
error: the tag `sql` is written twice
 --> app.bx:1:21
  |
1 | #[Tag(sql, reports, sql)]
  |                     ^^^
  = help: once is enough: remove one
```

### a tag has no option `titel`

```binx
#[Tag(sql, titel: "Orders by city")]
fn total() -> Int {
  42
}

fn main() {
  print(total())
}
```

```text
error: a tag has no option `titel`
 --> app.bx:1:12
  |
1 | #[Tag(sql, titel: "Orders by city")]
  |            ^^^^^
  = help: a tag takes `title:` and `description:`, each once, after its names
```

### `title:` is written twice in this tag

```binx
#[Tag(sql, title: "Orders", title: "Orders by city")]
fn total() -> Int {
  42
}

fn main() {
  print(total())
}
```

```text
error: `title:` is written twice in this tag
 --> app.bx:1:29
  |
1 | #[Tag(sql, title: "Orders", title: "Orders by city")]
  |                             ^^^^^
  = help: once is enough: remove one
```

### `title:` takes text in quotes

```binx
#[Tag(sql, title: Orders)]
fn total() -> Int {
  42
}

fn main() {
  print(total())
}
```

```text
error: `title:` takes text in quotes
 --> app.bx:1:19
  |
1 | #[Tag(sql, title: Orders)]
  |                   ^
  = help: like `title: "Orders by city"`
```

### `description:` is empty

```binx
#[Tag(sql, description: " ")]
fn total() -> Int {
  42
}

fn main() {
  print(total())
}
```

```text
error: `description:` is empty
 --> app.bx:1:25
  |
1 | #[Tag(sql, description: " ")]
  |                         ^^^
  = help: write something, or leave the option out
```

### the tag name `payments` comes after an option

```binx
#[Tag(sql, title: "Refunds", payments)]
fn total() -> Int {
  42
}

fn main() {
  print(total())
}
```

```text
error: the tag name `payments` comes after an option
 --> app.bx:1:30
  |
1 | #[Tag(sql, title: "Refunds", payments)]
  |                              ^^^^^^^^
  = help: write the names first, then `title:` and `description:`: `#[Tag(sql, payments, title: "...")]`
```

### a tag ends with `)]`

```binx
#[Tag(sql)
fn total() -> Int {
  42
}

fn main() {
  print(total())
}
```

```text
error: a tag ends with `)]`
 --> app.bx:1:10
  |
1 | #[Tag(sql)
  |          ^
  = help: a tag is written `#[Tag(sql)]`, or with several names and a title and description: `#[Tag(sql, payments, title: "Refund an order", description: "...")]`
```

### a comma or `)]` was expected here

```binx
#[Tag(sql payments)]
fn total() -> Int {
  42
}

fn main() {
  print(total())
}
```

```text
error: a comma or `)]` was expected here
 --> app.bx:1:11
  |
1 | #[Tag(sql payments)]
  |           ^
  = help: a tag is written `#[Tag(sql)]`, or with several names and a title and description: `#[Tag(sql, payments, title: "Refund an order", description: "...")]`
```

### a tag name or option was expected here, but the line ends first

```binx
#[Tag(sql,
fn total() -> Int {
  42
}

fn main() {
  print(total())
}
```

```text
error: a tag name or option was expected here, but the line ends first
 --> app.bx:1:11
  |
1 | #[Tag(sql,
  |           ^
  = help: a tag is written `#[Tag(sql)]`, or with several names and a title and description: `#[Tag(sql, payments, title: "Refund an order", description: "...")]`
```

### this text is never closed

```binx
#[Tag(sql, title: "Orders by city)]
fn total() -> Int {
  42
}

fn main() {
  print(total())
}
```

```text
error: this text is never closed
 --> app.bx:1:19
  |
1 | #[Tag(sql, title: "Orders by city)]
  |                   ^^^^^^^^^^^^^^^^^
  = help: end it with `"` on the same line
```

### a tag goes on its own line

```binx
fn main() {
  #[Tag(sql)] let total = 42
  print(total)
}
```

```text
error: a tag goes on its own line
 --> app.bx:2:3
  |
2 |   #[Tag(sql)] let total = 42
  |   ^^^^^^^^^^^
  = help: put what it marks on the next line: `#[Tag(sql)]`, then the code
```

### this tag marks nothing

```binx
fn main() {
  let total = 42
  print(total)
  #[Tag(sql)]
}
```

```text
error: this tag marks nothing
 --> app.bx:4:3
  |
4 |   #[Tag(sql)]
  |   ^^^^^^^^^^^
  = help: a tag goes on the line above what it marks: a function, a type, a field, a constant or a statement
```

### a tag can't go inside `(...)` or `[...]`

```binx
fn main() {
  let cities = [
    #[Tag(places)]
    "Montreal",
    "Quebec",
  ]
  print(cities.len())
}
```

```text
error: a tag can't go inside `(...)` or `[...]`
 --> app.bx:3:5
  |
3 |     #[Tag(places)]
  |     ^^^^^^^^^^^^^^
  = help: put it above the whole statement or declaration
```

### BinX has no attribute `#[tag]`

```binx
#[tag(sql)]
fn total() -> Int {
  42
}

fn main() {
  print(total())
}
```

```text
error: BinX has no attribute `#[tag]`
 --> app.bx:1:1
  |
1 | #[tag(sql)]
  | ^^^^^
  = help: write it `#[Tag(...)]`, like `#[Tag(sql)]`
```

## web

### `http.Request` has a method named `header` already

```binx
import http

extend http.Request {
  fn header(self) -> Int {
    1
  }
}

fn main() {
}
```

```text
error: `http.Request` has a method named `header` already
 --> app.bx:4:6
  |
4 |   fn header(self) -> Int {
  |      ^^^^^^
  = help: `extend` adds methods and never replaces one, so what a type does can't change from outside: pick another name
```

### `http.Request` has a field named `body` already

```binx
import http

extend http.Request {
  fn body(self) -> Int {
    1
  }
}

fn main() {
}
```

```text
error: `http.Request` has a field named `body` already
 --> app.bx:4:6
  |
4 |   fn body(self) -> Int {
  |      ^^^^
  = help: a field and a method can't share a name, or `x.body` would mean two things: rename one (a method that sets it is often `with_body`)
```

### `String` has a method named `upper` already

```binx
extend String {
  fn upper(self) -> Int {
    1
  }
}

fn main() {
}
```

```text
error: `String` has a method named `upper` already
 --> app.bx:2:6
  |
2 |   fn upper(self) -> Int {
  |      ^^^^^
  = help: `extend` adds methods and never replaces one, so what a type does can't change from outside: pick another name
```

### `List[Int]` has a method named `sort` already

```binx
extend List[Int] {
  fn sort(self) -> Int {
    1
  }
}

fn main() {
}
```

```text
error: `List[Int]` has a method named `sort` already
 --> app.bx:2:6
  |
2 |   fn sort(self) -> Int {
  |      ^^^^
  = help: `extend` adds methods and never replaces one, so what a type does can't change from outside: pick another name
```

### `Channel[Int]` has a method named `send` already

```binx
extend Channel[Int] {
  fn send(self) -> Int {
    1
  }
}

fn main() {
}
```

```text
error: `Channel[Int]` has a method named `send` already
 --> app.bx:2:6
  |
2 |   fn send(self) -> Int {
  |      ^^^^
  = help: `extend` adds methods and never replaces one, so what a type does can't change from outside: pick another name
```

### `Process` has a method named `wait` already

```binx
import process

extend Process {
  fn wait(self) -> Int {
    1
  }
}

fn main() {
  print(process.memory().bytes)
}
```

```text
error: `Process` has a method named `wait` already
 --> app.bx:4:6
  |
4 |   fn wait(self) -> Int {
  |      ^^^^
  = help: `extend` adds methods and never replaces one, so what a type does can't change from outside: pick another name
```

### `Order` is a type of this file

```binx
type Order {
  id: Int
}

extend Order {
  fn total(self) -> Int {
    1
  }
}

fn main() {
}
```

```text
error: `Order` is a type of this file
 --> app.bx:6:12
  |
6 |   fn total(self) -> Int {
  |            ^^^^
  = help: write `total` inside it: `extend` is for the types of other files
```

### method `Int.half` is defined twice

```binx
extend Int {
  fn half(self) -> Int {
    self / 2
  }
}

extend Int {
  fn half(self) -> Int {
    self / 2
  }
}

fn main() {
}
```

```text
error: method `Int.half` is defined twice
 --> app.bx:8:6
  |
8 |   fn half(self) -> Int {
  |      ^^^^
  = help: rename one of them: each method name is used once in `Int`
```

### `extend` adds methods to a type, and `Int?` can't have any

```binx
extend Int? {
  fn half(self) -> Int {
    1
  }
}

fn main() {
}
```

```text
error: `extend` adds methods to a type, and `Int?` can't have any
 --> app.bx:1:8
  |
1 | extend Int? {
  |        ^^^^
  = help: name the type itself, like `extend http.Request {` or `extend String {`
```

### `extend` adds methods, but this is `n`

```binx
extend Int {
  n: Int
}

fn main() {
}
```

```text
error: `extend` adds methods, but this is `n`
 --> app.bx:2:3
  |
2 |   n: Int
  |   ^
  = help: a type's fields and cases can't be added to from outside: write methods, `fn name(self) { ... }`. To keep more with a value, declare a type of your own with a `Int` in it
```

### this adds nothing to `Int`

```binx
extend Int {
}

fn main() {
}
```

```text
error: this adds nothing to `Int`
 --> app.bx:1:8
  |
1 | extend Int {
  |        ^^^
  = help: write the methods between the braces: `fn name(self) { ... }`
```

### this `{` is never closed

```binx
extend Int {
  fn half(self) -> Int {
    1
  }
```

```text
error: this `{` is never closed
 --> app.bx:1:12
  |
1 | extend Int {
  |            ^
  = help: add a `}` to close the methods added to `Int`; if it looks closed, a `{` inside it is the one missing its `}`
```

### `walk` is a private method of `Routes`

```binx
import http

extend http.Routes {
  fn place(self) -> Int {
    self.walk(0, "/".to_bytes(), 0)
  }
}

fn main() {
}
```

```text
error: `walk` is a private method of `Routes`
 --> app.bx:5:10
  |
5 |     self.walk(0, "/".to_bytes(), 0)
  |          ^^^^
  = help: only `Routes`'s own methods can call it
```

### `walk` is a private method of `Routes`

```binx
import http

fn main() {
  let f = http.routes().walk
  let _ = f(0, "/".to_bytes(), 0)
}
```

```text
error: `walk` is a private method of `Routes`
 --> app.bx:4:25
  |
4 |   let f = http.routes().walk
  |                         ^^^^
  = help: only `Routes`'s own methods can use it
```

### `up` changes its value (`var fn`), so it can't be used as a value

```binx
type Counter {
  n: Int

  var fn up(self) {
    self.n += 1
  }
}

fn main() {
  let c = Counter(1)
  let f = c.up
  f()
}
```

```text
error: `up` changes its value (`var fn`), so it can't be used as a value
  --> app.bx:11:13
   |
11 |   let f = c.up
   |             ^^
   = help: a function value works on a copy, and the change would be lost: call it, `.up(...)`
```

### the value of `x` must be Int, but this is fn() -> Int

```binx
type Order {
  id: Int

  fn total(self) -> Int {
    1
  }
}

fn main() {
  let x: Int = Order(1).total
  print(x)
}
```

```text
error: the value of `x` must be Int, but this is fn() -> Int
  --> app.bx:10:16
   |
10 |   let x: Int = Order(1).total
   |                ^^^^^^^^^^^^^^
   = help: `total` is a method: call it with parentheses, `.total()`
```

### cannot put fn() -> Int into a string

```binx
type Order {
  id: Int

  fn total(self) -> Int {
    1
  }
}

fn main() {
  let o = Order(1)
  print("{o.total}")
}
```

```text
error: cannot put fn() -> Int into a string
  --> app.bx:11:11
   |
11 |   print("{o.total}")
   |           ^^^^^^^
   = help: `total` is a method: call it with parentheses, `.total()`
```

### `+` cannot be used with fn() -> Int and Int

```binx
type Order {
  id: Int

  fn total(self) -> Int {
    1
  }
}

fn main() {
  let o = Order(1)
  print(o.total + 1)
}
```

```text
error: `+` cannot be used with fn() -> Int and Int
  --> app.bx:11:9
   |
11 |   print(o.total + 1)
   |         ^^^^^^^^^^^
   = help: `total` is a method: call it with parentheses, `.total()`
```

### a fn() -> Int can't be printed directly

```binx
type Order {
  id: Int

  fn total(self) -> Int {
    1
  }
}

fn main() {
  print(Order(1).total)
}
```

```text
error: a fn() -> Int can't be printed directly
  --> app.bx:10:9
   |
10 |   print(Order(1).total)
   |         ^^^^^^^^^^^^^^
   = help: `total` is a method: call it with parentheses, `.total()`
```

### `validated` needs to know which type to fill

```binx
import http

fn store(req: http.Request) -> http.Response! {
  let order = req.validated()
  http.json(order)
}

fn main() {
  print(store(http.incoming("GET", "/")).code)
}
```

```text
error: `validated` needs to know which type to fill
 --> app.bx:4:19
  |
4 |   let order = req.validated()
  |                   ^^^^^^^^^
  = help: say it where the value goes: `let order: NewOrder = req.validated()`, with `NewOrder` a type of yours that has a field for each value

error: this value might be a failure (http.Response!)
 --> app.bx:9:9
  |
9 |   print(store(http.incoming("GET", "/")).code)
  |         ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^
  = help: change `fn main() {` to `fn main() -> ! {`, so a failure stops the program with its message; or handle the failure where it comes from: `... catch e { ... }`
```

### `query_values` fills a type of yours, but this must be Int

```binx
import http

fn page(req: http.Request) -> Int! {
  let n: Int = req.query_values()
  n
}

fn main() {
  print(page(http.incoming("GET", "/")) ?? 0)
}
```

```text
error: `query_values` fills a type of yours, but this must be Int
 --> app.bx:4:20
  |
4 |   let n: Int = req.query_values()
  |                    ^^^^^^^^^^^^
  = help: declare a type with a field for each value, like `type NewOrder { city: String  pallets: Int }`, and read it: `let order: NewOrder = req.query_values()`
```

### enum Size can't be filled from a form or JSON

```binx
import http

enum Size {
  Small
  Other(cm: Int)
}

type NewOrder {
  size: Size
}

fn store(req: http.Request) -> NewOrder! {
  req.validated()
}

fn main() {
  print(store(http.incoming("GET", "/")) catch e { return })
}
```

```text
error: enum Size can't be filled from a form or JSON
  --> app.bx:13:7
   |
13 |   req.validated()
   |       ^^^^^^^^^
   = help: its fields can be text, numbers, Bool, time.Time, enums whose cases have no fields, other types made of those, and lists and optionals of them

error: a NewOrder can't be printed directly
  --> app.bx:17:9
   |
17 |   print(store(http.incoming("GET", "/")) catch e { return })
   |         ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^
   = help: to look at it while debugging: `dump(...)`
```

### this path has no `{slug}` left for `req.param("slug")`

```binx
import http

fn show(req: http.Request) -> http.Response! {
  http.text(req.param("slug").text() ?? "none")
}

fn main() -> ! {
  let slug = "hello"
  http.routes().get("/posts/{slug}", show).serve(8080)
}
```

```text
error: this path has no `{slug}` left for `req.param("slug")`
 --> app.bx:9:30
  |
9 |   http.routes().get("/posts/{slug}", show).serve(8080)
  |                              ^^^^
  = help: in double quotes, `{slug}` is the value of the variable `slug`: write the path in single quotes, or `\{slug}` to keep this one as written
```

### this path has no `{slug}` left for `req.param("slug")`

```binx
import http

fn post(shop: String, req: http.Request) -> http.Response! {
  http.text("{shop}: {req.param("slug").text() ?? "none"}")
}

fn main() -> ! {
  let slug = "hello"
  http.routes().get("/posts/{slug}", fn(req) => post("Laval", req)).serve(8080)
}
```

```text
error: this path has no `{slug}` left for `req.param("slug")`
 --> app.bx:9:30
  |
9 |   http.routes().get("/posts/{slug}", fn(req) => post("Laval", req)).serve(8080)
  |                              ^^^^
  = help: in double quotes, `{slug}` is the value of the variable `slug`: write the path in single quotes, or `\{slug}` to keep this one as written
```

### this path has no `{slug}` left for `req.param("slug")`

```binx
import http

fn show(req: http.Request) -> http.Response! {
  http.text(req.param("slug").text() ?? "none")
}

fn posts() -> http.Routes {
  http.routes().get('/all', show)
}

fn main() -> ! {
  let slug = "hello"
  http.routes().group("/posts/{slug}", posts()).serve(8080)
}
```

```text
error: this path has no `{slug}` left for `req.param("slug")`
  --> app.bx:13:32
   |
13 |   http.routes().group("/posts/{slug}", posts()).serve(8080)
   |                                ^^^^
   = help: in double quotes, `{slug}` is the value of the variable `slug`: write the path in single quotes, or `\{slug}` to keep this one as written
```

### this path has no `{slug}` left for `req.param("slug")`

```binx
import http

fn show(req: http.Request) -> http.Response! {
  http.text(req.param("slug").text() ?? "none")
}

let slug = "hello"

fn main() -> ! {
  http.routes().get("/posts/{slug}", show).serve(8080)
}
```

```text
error: this path has no `{slug}` left for `req.param("slug")`
  --> app.bx:10:30
   |
10 |   http.routes().get("/posts/{slug}", show).serve(8080)
   |                              ^^^^
   = help: in double quotes, `{slug}` is the value of the variable `slug`: write the path in single quotes, or `\{slug}` to keep this one as written
```

### `http.Response` has no field `json`

```binx
import http

type Order {
  id: Int
}

fn main() -> ! {
  let answer = http.get("https://example.com/orders/1")
  let order: Order = answer.json[Order]()
  print(order.id)
}
```

```text
error: `http.Response` has no field `json`
 --> app.bx:9:29
  |
9 |   let order: Order = answer.json[Order]()
  |                             ^^^^
  = help: read its body into a type of yours: `let order: Order = json.decode(answer.body)` (with `import json`)
```

### http.Response has no method `header`

```binx
import http

fn main() -> ! {
  let answer = http.get("https://example.com/orders/1").header("Accept", "text/csv")
  print(answer.body)
}
```

```text
error: http.Response has no method `header`
 --> app.bx:4:57
  |
4 |   let answer = http.get("https://example.com/orders/1").header("Accept", "text/csv")
  |                                                         ^^^^^^
  = help: a header that came back is `answer.header_of("etag")`; one to send goes before the request: `http.with_headers({"Accept": "text/csv"}).get(url)`
```

### http.Routes has no method `use`

```binx
import http

fn main() -> ! {
  http.routes().get("/", fn(_req: http.Request) => http.text("Salut")).use(fn(req: http.Request) => req).serve(8080)
}
```

```text
error: http.Routes has no method `use`
 --> app.bx:4:72
  |
4 |   http.routes().get("/", fn(_req: http.Request) => http.text("Salut")).use(fn(req: http.Request) => req).serve(8080)
  |                                                                        ^^^
  = help: `.around(f)` runs your function around every route, and `.before(check)` runs one before them, which can refuse
```

### `with_header` is a method of `Request`, not a function

```binx
import http

fn main() -> ! {
  let answer = http.with_header("Accept", "text/csv").get("https://example.com")
  print(answer.body)
}
```

```text
error: `with_header` is a method of `Request`, not a function
 --> app.bx:4:21
  |
4 |   let answer = http.with_header("Accept", "text/csv").get("https://example.com")
  |                     ^^^^^^^^^^^
  = help: did you mean `http.with_headers(...)`?
```
