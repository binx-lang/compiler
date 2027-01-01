# Generics and interfaces

Two ways to write code once and use it with many types:

- An **interface** is a promise: "anything that has these functions will do". Your code asks for a `Cache`, and doesn't care whether it's kept in memory, in files or in Redis.
- **Generics** are a blank to fill in: "a page of *something*". You write `Page[T]` once, and use it as `Page[Order]`, `Page[User]` or `Page[Int]`.

If you've seen these words in other languages and never knew what they were for, start with the next two sections: each begins with the problem.

## Contents

- [What an interface is for](#what-an-interface-is-for)
- [What generics are for](#what-generics-are-for)
- [Interfaces](#interfaces)
  - [Saying that a type implements one](#saying-that-a-type-implements-one)
  - [Where an interface goes](#where-an-interface-goes)
  - [Functions every type gets](#functions-every-type-gets)
  - [Functions that change the value](#functions-that-change-the-value)
  - [Types from other files](#types-from-other-files)
  - [Testing with a pretend one](#testing-with-a-pretend-one)
- [Generics](#generics)
  - [Generic types](#generic-types)
  - [Generic functions](#generic-functions)
  - [Generic enums](#generic-enums)
  - [Asking something of `T`](#asking-something-of-t)
  - [Generic interfaces](#generic-interfaces)
  - [Giving back the same type](#giving-back-the-same-type)
- [Which one do I need?](#which-one-do-i-need)
- [What it costs](#what-it-costs)
- [What isn't there](#what-isnt-there)
- [The same in other languages](#the-same-in-other-languages)

## What an interface is for

Think of a wall socket. The lamp doesn't know whether the power comes from a dam or a solar panel: it needs two holes of the right shape. The interface is the shape of the socket.

Here is the problem in code. A shop sends receipts by e-mail:

```binx
type Mailer {
  from: String

  fn send(self, to: String, text: String) {
    print("mail from {self.from} to {to}: {text}")
  }
}

fn receipt(mailer: Mailer, customer: String) {
  mailer.send(customer, "Thank you!")
}
```

Then somebody wants receipts by text message. `receipt` only takes a `Mailer`, so you'd write a second `receipt`, or an `if` in every function that sends something. And in your tests, you want to send nothing at all.

What `receipt` really needs isn't a `Mailer`: it's *something that can send*. An interface gives that a name:

```binx
interface Sender {
  fn send(self, to: String, text: String)
}

type Mailer implements Sender {
  from: String

  fn send(self, to: String, text: String) {
    print("mail from {self.from} to {to}: {text}")
  }
}

type Phone implements Sender {
  number: String

  fn send(self, to: String, text: String) {
    print("text from {self.number} to {to}: {text}")
  }
}

fn receipt(sender: Sender, customer: String) {
  sender.send(customer, "Thank you!")
}

fn main() {
  receipt(Mailer("shop@example.com"), "Ana")
  receipt(Phone("514-555-0100"), "Luc")
}
```

```
mail from shop@example.com to Ana: Thank you!
text from 514-555-0100 to Luc: Thank you!
```

`receipt` is written once. Tomorrow's third way to send is a new type that `implements Sender`, and `receipt` doesn't change.

A cache works the same way: with files, Redis or a database behind it, `cache.get("x")` stays as it is, because each of them implements the same interface. You change a line in the settings, not your code.

## What generics are for

Think of a box with a label. The box is the same whether it holds shoes or books; the label says which, so nobody looks for a book in the shoe box.

The problem: your site shows orders in pages of 20.

```binx
type Order {
  id: Int
  city: String
}

type OrderPage {
  items: List[Order]
  number: Int
  total: Int

  fn has_more(self) -> Bool {
    self.number * 20 < self.total
  }
}
```

Then it shows customers in pages too, and products. Without generics you copy `OrderPage` into `CustomerPage` and `ProductPage`: three types that only differ in one word, and a mistake in `has_more` to fix three times.

With generics, that word is left blank. The blank is called `T`, for "type":

```binx
type Page[T] {
  items: List[T]
  number: Int
  total: Int

  fn has_more(self) -> Bool {
    self.number * 20 < self.total
  }
}

type Order {
  id: Int
  city: String
}

fn main() {
  let page: Page[Order] = Page(items: [Order(1, "Montreal")], number: 1, total: 45)
  print("{page.items[0].city} {page.has_more()}")
}
```

`Page[Order]` is "a page of orders". The compiler fills in the blank, so `page.items[0]` is an `Order`, with its `city`, and putting a customer in that page is an error before the program runs.

You already use generics: `List[Int]`, `Map[String, Order]` and `Channel[Job]` are the same idea, and now you can write your own.

It's part of the language, not a comment: always checked, and the editor knows what's inside.

## Interfaces

An interface lists functions, without saying what they do. They're written like the methods of a type, without their `{ ... }`:

```binx
interface Cache {
  fn get(self, key: String) -> String?!
  var fn put(self, key: String, value: String)
}
```

### Saying that a type implements one

`implements`, after the type's name. A type can implement several: `type Order implements Priced, Shown`.

```binx
interface Cache {
  fn get(self, key: String) -> String?!
  var fn put(self, key: String, value: String)
}

type MemoryCache implements Cache {
  held: Map[String, String] = {}

  fn get(self, key: String) -> String? {
    self.held[key]
  }

  var fn put(self, key: String, value: String) {
    self.held[key] = value
  }
}
```

The compiler checks the promise where it's made. Forget `put`, and it says so, with the line to add:

```
error: MemoryCache implements `Cache`, but has no `put`
  = help: add it: `var fn put(self, key: String, value: String) { ... }`
```

The functions must take the same values and give the same answer, with two freedoms, for a type that does better than what's asked:

- **One that can't fail** may stand where the interface says it can: the interface says `-> String?!`, and `MemoryCache` gives a plain `String?`.
- **One that changes nothing** (`fn`) may stand where the interface says `var fn`.

An `enum` can implement an interface too.

### Where an interface goes

Its name is a type like any other: for a parameter, a field, what a function gives, the items of a list, what a channel carries, with `?` and `!`.

```binx
interface Shape {
  fn area(self) -> Float
}

type Circle implements Shape {
  radius: Float

  fn area(self) -> Float {
    3.14159 * self.radius * self.radius
  }
}

type Square implements Shape {
  side: Float

  fn area(self) -> Float {
    self.side * self.side
  }
}

// Which one is decided while the program runs.
fn shape(kind: String, size: Float) -> Shape! {
  match kind {
    "circle" -> Circle(size)
    "square" -> Square(size)
    _ -> return NotFound("no shape called {kind}")
  }
}

fn main() -> ! {
  let all: List[Shape] = [Circle(1.0), Square(2.0), shape("square", 3.0)]
  var sum = 0.0
  for s in all {
    sum += s.area()
  }
  print("{sum.fixed(2)}")
}
```

With a value of an interface you can call its functions, and nothing else: `s.radius` is an error, because the next shape may have none. For the same reason `match` can't ask which type it is. When you need to, give the interface a function that answers, or use an `enum`: its cases are all known.

`==` works: two values are equal when they're of the same type and their fields are equal.

### Functions every type gets

A function *with* a body in an interface is there for every type that implements it. It can use the others:

```binx
interface Cache {
  fn get(self, key: String) -> String?!

  fn get_or(self, key: String, fallback: String) -> String! {
    self.get(key) ?? fallback
  }
}
```

Each cache writes `get`, and has `get_or` for free. A type that can do better writes its own `get_or`, which is then the one used.

When two interfaces of a type bring a function with the same name, the type writes its own: BinX doesn't choose one for you.

(`??` is for a key that isn't there. When the cache itself fails, `get_or` fails too, as [`??` after a `T?!`](language.md#-and-failures) always does: a cache that is down is never taken for an empty one. To use the fallback for that as well: `(self.get(key) catch _ { none }) ?? fallback`.)

### Functions that change the value

`var fn` in an interface, as in a type. The value it's called on must be a `var`:

```binx
interface Counter {
  var fn add(self, what: String)
  fn total(self) -> Int
}

type Simple implements Counter {
  n: Int = 0

  var fn add(self, _what: String) {
    self.n += 1
  }

  fn total(self) -> Int {
    self.n
  }
}

fn count(words: List[String]) -> Int {
  var c: Counter = Simple()
  for w in words {
    c.add(w)
  }
  c.total()
}
```

One that also [gives an answer](language.md#a-method-that-changes-and-answers), like `var fn next(self) -> Int?`, works the same way.

A `var fn` *with* a body in the interface changes a variable of the interface's type: `var c: Counter = Simple()`, then `c.add_twice("tea")`. On a `var c = Simple()` it's refused for now.

### Types from other files

A type of a package can't know your interface. `extend` adds it, from your side:

```binx
import shipping

interface Priced {
  fn price(self) -> Int
}

extend shipping.Parcel implements Priced {
  fn price(self) -> Int {
    self.grams * 2
  }
}
```

Functions that the type already has count: `extend shipping.Parcel implements Priced { }` is enough if a `Parcel` has a `price`. Built-in types work too: `extend List[Int] implements Shown { ... }`.

### Testing with a pretend one

This is where interfaces pay off most. A test shouldn't send real e-mails, so give it a sender that sends nothing:

```binx
interface Sender {
  fn send(self, to: String, text: String) -> !
}

type Broken implements Sender {
  fn send(self, _to: String, _text: String) -> ! {
    return Unavailable("the mail server is down")
  }
}

fn welcome(sender: Sender, name: String) -> String {
  sender.send(name, "Welcome!") catch {
    return "try again later"
  }
  "sent"
}

fn test_when_the_mail_server_is_down() {
  assert_eq(welcome(Broken(), "Ana"), "try again later")
}
```

## Generics

### Generic types

The blanks go in `[ ]` after the name, and can be used anywhere inside. There can be several, with any names; `T` is a habit, not a rule.

```binx
type Pair[A, B] {
  first: A
  second: B
}

type Stack[T] {
  items: List[T] = []

  // A function of the type itself: `Stack.of([1, 2])`.
  fn of(items: List[T]) -> Stack[T] {
    Stack(items)
  }

  var fn push(self, item: T) {
    self.items.push(item)
  }

  fn top(self) -> T? {
    self.items.last()
  }

  // A method can have blanks of its own.
  fn map[U](self, change: fn(T) -> U) -> Stack[U] {
    var out: List[U] = []
    for i in self.items {
      out.push(change(i))
    }
    Stack(out)
  }
}

fn main() {
  let pair = Pair("Montreal", 514)
  print("{pair.first} {pair.second}")
  var stack = Stack.of([1, 2])
  stack.push(3)
  let texts = stack.map(fn(n) => "number {n}")
  print(texts.top() ?? "empty")
  let empty: Stack[Float] = Stack()
  print("{empty.items.len()}")
}
```

In a type written down (`let empty: Stack[Float]`, a parameter, a field) you say what fills the blank. In a call you don't: `Pair("Montreal", 514)` is a `Pair[String, Int]` from what it was given, and `Stack()` is a `Stack[Float]` from where it goes. In a list, the items that know it tell the others: `[Stack([1.5]), Stack()]`. When nothing tells, the compiler asks:

```
error: nothing here tells what `T` of `Stack[T]` is
  = help: say it where the value goes: `let x: Stack[Int] = ...`
```

JSON works both ways: `json.encode(page)`, and `let page: Page[Order]? = json.decode(text)`.

### Generic functions

The same `[T]` after a function's name. It's never written in the call:

```binx
fn first_or[T](items: List[T], fallback: T) -> T {
  items.first() ?? fallback
}

fn only[T](items: List[T], keep: fn(T) -> Bool) -> List[T] {
  var out: List[T] = []
  for i in items {
    if keep(i) {
      out.push(i)
    }
  }
  out
}

fn main() {
  print(first_or(["Quebec", "Laval"], "Montreal"))
  print("{first_or([], 7)}")
  let long = only(["Laval", "Montreal"], fn(city) => city.len() > 5)
  print(long.join(", "))
}
```

A generic function can be passed to another: `each(prices, double)`, and a list of bytes counts as a list of numbers.

**A function that gives nothing** goes where a `fn(...) -> T!` is asked for: `T` is nothing then, and `T!` is `!`. Keep the whole result in a variable, and both kinds work:

```binx
fn timed[T](work: fn() -> T!) -> T! {
  let start = time.now_ms()
  let out: T! = work()
  print("took {time.now_ms() - start} ms")
  out
}
```

`let total = timed(fn() -> Int! { ... })` gives a number, and `timed(fn() -> ! { ... })` stands on a line of its own.

`T` must be the same everywhere in one call: `first_or(["Quebec"], 5)` is an error, "argument 2 must be String, but this is Int".

### Generic enums

```binx
enum Answer[T] {
  Found(value: T)
  Several(all: List[T])
  Nothing
}

fn search[T](items: List[T], wanted: fn(T) -> Bool) -> Answer[T] {
  var out: List[T] = []
  for i in items {
    if wanted(i) {
      out.push(i)
    }
  }
  match out.len() {
    0 -> Nothing
    1 -> Found(out[0])
    _ -> Several(out)
  }
}
```

### Asking something of `T`

By default nothing is known about a `T`: it can be stored, passed on, put in lists and compared with `==`. To do more, say what you need after a `:`, and only types that have it are accepted.

| Written | `T` can be | So you can |
|---|---|---|
| `[T]` | any type | store it, pass it on, `==` (when the type it stands for can be compared: a channel can't) |
| `[T: Number]` | `Int`, `Float`, `Decimal` | calculate and compare |
| `[T: Ordered]` | `Int`, `Float`, `Decimal`, `String` | `<`, `>`, sort, put it in text |
| `[T: Key]` | `Int`, `String` | use it as a `Map` key |
| `[T: Priced]` | any type that implements your interface `Priced` | call its functions |

```binx
fn sum[T: Number](items: List[T]) -> T {
  var total: T = 0
  for i in items {
    total += i
  }
  total
}

fn group_by[T, K: Key](items: List[T], key: fn(T) -> K) -> Map[K, List[T]] {
  var out: Map[K, List[T]] = {}
  for i in items {
    let k = key(i)
    var held = out[k] ?? []
    held.push(i)
    out[k] = held
  }
  out
}

fn main() {
  print("{sum([1, 2, 3])} {sum([1.5, 2.5])}")
  let by = group_by(["Laval", "Levis", "Montreal"], fn(c) => c.slice(0, 1))
  print("{(by["L"] ?? []).len()}")
}
```

You don't have to know the table by heart. Write the function with a plain `[T]`, and when it needs more, the error says what:

```
error: `+` cannot be used with T and T
  = help: `T` can be any type here: to calculate with it, write `[T: Number]` (Int, Float, Decimal)
```

The code of a generic function is checked once, by itself, for every type it accepts. If it compiles, it works with all of them: a mistake inside is shown to the one who wrote it, not to the one who calls it. Two things depend on the type that a call chooses, and are said there:

- with an optional for `T`, like `Int?`, a body that compares a `T` with `==`, keeps it in a Map or gives a `T?` is refused, as an optional of an optional is everywhere;
- `json.encode(x)` of a `T` needs a type that JSON can hold: a channel can't be written.

### Generic interfaces

The two together. A place to keep things, whatever the things and whatever the place:

```binx
interface Store[T] {
  fn find(self, id: Int) -> T!
  fn all(self) -> List[T]

  fn count(self) -> Int {
    self.all().len()
  }
}

type MemoryStore[T] implements Store[T] {
  items: List[T] = []

  fn find(self, id: Int) -> T! {
    if id < 0 or id >= self.items.len() {
      return NotFound("nothing has the number {id}")
    }
    self.items[id]
  }

  fn all(self) -> List[T] {
    self.items
  }
}

type Order {
  city: String
}

fn report(orders: Store[Order]) -> String {
  "{orders.count()} orders"
}

fn main() {
  print(report(MemoryStore([Order("Montreal"), Order("Laval")])))
}
```

### Giving back the same type

A function of an interface can give back the type that implements it, not only "something that can do this". Say it with a `T`, and ask for a type that does it with itself, `[T: Named[T]]`:

```binx
interface Named[T] {
  fn named(self, name: String) -> T
}

type Order implements Named[Order] {
  city: String
  name: String = ""

  fn named(self, name: String) -> Order {
    Order(self.city, name)
  }
}

fn numbered[T: Named[T]](items: List[T]) -> List[T] {
  var out: List[T] = []
  for item in items {
    out.push(item.named("number {out.len() + 1}"))
  }
  out
}

fn main() {
  for o in numbered([Order("Montreal"), Order("Laval")]) {
    print("{o.city}: {o.name}")  // Montreal: number 1, then Laval: number 2
  }
}
```

`numbered` gives a `List[Order]`: the orders still have their city.

## Which one do I need?

- "It works the same **whatever is inside**" (a page, a stack, the first of a list): **generics**.
- "Each type does it **its own way**" (send, save, draw): an **interface**.
- "It's one of these four things, and never another": an [`enum`](language.md), and `match`.
- One type, one use: neither. Start with plain types and functions, and come back when you're about to copy one.

A function can often be written both ways, and the difference is what may be mixed:

```binx
interface Priced {
  fn price(self) -> Int
}

// Any mix: an order, a gift card and a repair in one list.
fn total(items: List[Priced]) -> Int {
  var sum = 0
  for i in items {
    sum += i.price()
  }
  sum
}

// All of one type: a `List[Order]` or a `List[Repair]`, as it is. And the
// answer is an `Order`, not just "something with a price".
fn dearest[T: Priced](items: List[T]) -> T? {
  var top = items.first()
  for i in items {
    match top {
      some(t) -> if i.price() > t.price() {
        top = i
      }
      none -> {}
    }
  }
  top
}
```

## What it costs

- **Generics cost nothing while the program runs.** The compiler writes one copy per type used, as you would by hand. `Page[Order]` and `Page[User]` make the program a little bigger, not slower.
- **A call through an interface** looks at which type the value is, then jumps to its function: about as fast as calling the type itself. No memory is reserved: a `Square` put in a `Shape` is the same `Square`.

## What isn't there

- **No classes and no inheritance.** Types share what they *do* with interfaces, and what they *hold* by having a field. [Why BinX has no classes](faq.md).
- **Implementing is always said.** A type that happens to have the right functions doesn't implement the interface until it says `implements`: a promise nobody made can't be broken by accident.
- **An interface has functions, not fields.** Ask for `fn name(self) -> String`.
- **A mark can't go on a generic type** ([marks](attributes.md#marks-of-your-own-mark)).
- **JSON can't be made from an interface value**, as nothing says which type to read back. Give the interface a function for it.

## The same in other languages

| | BinX | PHP | Go | Rust |
|---|---|---|---|---|
| Interface | `interface Cache { ... }` | `interface Cache { ... }` | `type Cache interface { ... }` | `trait Cache { ... }` |
| Saying a type has it | `type A implements Cache` | `class A implements Cache` | not said: it fits or not | `impl Cache for A` |
| Adding it to someone else's type | `extend a.B implements Cache` | no | no | `impl Cache for a::B` |
| Generic type | `Page[T]` | comments, for tools | `Page[T any]` | `Page<T>` |
| Asking something of `T` | `[T: Priced]` | no | `[T Priced]` | `<T: Priced>` |
| When a generic function is checked | once, where it's written | never | once, where it's written | once, where it's written |
