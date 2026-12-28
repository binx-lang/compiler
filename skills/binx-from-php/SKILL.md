---
name: binx-from-php
description: Translate PHP and Laravel code, habits and architecture into idiomatic BinX (.bx), and explain BinX to PHP developers. Use when porting PHP or Laravel code to BinX, when a PHP developer asks how to do something in BinX, or when code written in BinX still looks like PHP.
---

# From PHP and Laravel to BinX

BinX was designed to feel familiar to PHP developers, but it is compiled and typed: the compiler checks types, missing values and failures before the program runs. Translate the **intent**, not the syntax: a Laravel feature usually maps to a plain function, a type, a result (`T!`) or a process.

## Syntax, side by side

| PHP | BinX |
|---|---|
| `$name = "Ana";` | `let name = "Ana"` (or `var` if it changes) |
| `"Hello $name"`, `"Total: {$order->total}"` | `"Hello {name}"`, `"Total: {order.total}"` |
| `$a . $b` | `a + b` (both strings) |
| `[1, 2, 3]`, `$xs[] = 4` | `var xs = [1, 2, 3]`, `xs.push(4)` |
| `['Ana' => 31]`, `$ages['Ana'] ?? 0` | `var ages = {"Ana": 31}`, `ages["Ana"] ?? 0` |
| `count($xs)`, `foreach ($xs as $x)` | `xs.len()`, `for x in xs { ... }` |
| `foreach ($ages as $name => $age)` | `for name in ages.keys() { let age = ages[name] ?? 0 ... }` |
| `for ($i = 0; $i < 10; $i++)` | `for i in 0..10 { ... }` |
| `&&`, `\|\|`, `!` | `and`, `or`, `not` |
| `elseif` | `else if` |
| `$x ?: "default"` | `x ?: "default"` (only for String, List, Map: `0` and `false` are real values) |
| `null`, `?string`, `$user?->name ?? ''` | `none`, `String?`, and a `match` with a `some(u) -> u.name` arm and a `none -> ""` arm |
| `match($status) { 1 => 'a', default => 'b' }` | `match status {`, then one arm per line: `1 -> "a"`, `_ -> "b"`, then `}` |
| `function add(int $a, int $b): int { return $a + $b; }` | `fn add(a: Int, b: Int) -> Int { a + b }` |
| `fn ($x) => $x * 2` | `fn(x: Int) => x * 2`; types can be left out where they're known: `keep(users, fn(u) => u.active)` |
| `function ($x) use ($rate) { ... }` | `fn(x: Int) -> Int { ... }`: it copies `rate` by itself. `use (&$total)` has no equivalent: a closure can't change outside variables, so return the new value |
| `str_contains`, `explode`, `trim`, `ltrim`, `rtrim`, `strtolower` | `s.contains(t)`, `s.split(sep)`, `s.trim()`, `s.trim_start()`, `s.trim_end()`, `s.lower()` |
| `intval("42")` | `"42".to_int() ?? 0` (an optional: the text might not be a number) |
| `var_dump($x)`, `dd($x)` | `dump(x)`, `dd(x)` (a build refuses leftovers) |
| `laravel new shop` | `binx new web shop` (also `cli`, `lib`) |
| `php artisan tinker` | `binx repl` |
| `require 'shapes.php';` | `import shapes` |
| `use App\Services\Billing as B;` | `import billing as b` |
| `use function App\Helpers\money_format;` | `import helpers.{money_format}` |
| `json_encode($user)`, `json_decode($text)` | `json.encode(user)`, `let u: User = json.decode(text)` (an error names the wrong fields), or `User?` for `none` |
| `getenv('DB_HOST')`, `.env` | `env.get("DB_HOST")` (a `String?`), `env.load()?` |
| `file_get_contents($path)` | `fs.read(path)?` (a `String!`) |
| `composer require vendor/pkg` | `binx add github.com/vendor/pkg` |

## Classes become types with methods

A PHP class becomes a `type`: its fields first, then its methods, each taking `self` (PHP's `$this`). `private fn` is a private method. `interface` and `implements` work as in PHP. There's no inheritance, and no `static` properties; a PHP class constant becomes `let NAME = value` at the top of the file.

| PHP | BinX |
|---|---|
| `class Order { public int $cents; }` | `type Order { cents: Int }` |
| `public function total(): int` | `fn total(self) -> Int` inside the type |
| `private function check(): bool` | `private fn check(self) -> Bool` |
| `private int $cents;` | `private cents: Int` (private to the file that declares the type) |
| `$this->paid = true;` in a method | `var fn mark_paid(self) { self.paid = true }`, called `order.mark_paid()` on a `var order` |
| a method returning a changed copy | `fn with_city(self, c: String) -> Order {`, then `var o = self`, `o.city = c` and `o`, one per line, then `}` |
| `const TAX = 0.15;` | `let TAX: Decimal = 0.15` at the top of the file (without the type it's a `Float`, wrong for money) |
| `Order::create(...)` (static method) | a plain function outside the type: `fn new_order(...) -> Order` |

```binx
type Order {
  id: Int
  customer: String
  cents: Int
  paid: Bool

  fn is_free_shipping(self) -> Bool {
    self.cents >= 5000
  }

  // Changes the order it's called on: `order.mark_paid()` on a `var`.
  var fn mark_paid(self) {
    self.paid = true
  }
}

fn main() {
  let order = Order(id: 42, customer: "Ana", cents: 6400, paid: false)
  var paid = order                      // a copy
  paid.mark_paid()
  print("{paid.customer}: paid {paid.paid}, free shipping {paid.is_free_shipping()}")
  print("the original is unchanged: paid {order.paid}")
}
```

- A PHP object is shared by reference; a BinX value is copied. A `var fn` changes the variable it's called on, and only that one; a function that receives a value and should change it **returns the changed value** instead.
- PHP enums (`enum Status: string`) become BinX enums, one case per line, with the same text: `Paid = "paid"`. `->value` is `status.text()` (or `"{status}"`), `::from` is `Status.from(x)`, `::tryFrom($x) ?? y` is `Status.from(x) ?? y`, `::cases()` is `Status.all()`. Laravel's enum casts and `Rule::enum` need nothing: a field of the type `Status` does it, in rows, JSON and forms. A case can carry data too: `Card(last4: String)`.

## Exceptions become results

| Laravel / PHP | BinX |
|---|---|
| `throw new Exception("...")` | `return error("...")` in a function returning `T!` or `!` |
| `abort(404)`, `findOrFail()`, `ModelNotFoundException` | `return NotFound("order {id} not found")` |
| `ValidationException::withMessages(['email' => 'required'])` | `return Invalid("check the form", {"email": "required"})` |
| `AuthenticationException`, `AuthorizationException` | `Unauthorized(...)`, `Forbidden(...)` |
| Letting an exception bubble up | Nothing to write: in a function returning `T!`, failures pass up by themselves |
| `try { ... } catch (ModelNotFoundException $e) { ... }` | `find(id) catch NotFound { ... }` (other kinds pass up) |
| `try { ... } catch (Exception $e) { report($e); }` | `save(o) catch e { print(e.message) }` |
| The exception handler that renders 404/422/500 | `http.answer(result)`: picks the status from the failure kind |

```binx
type Signup {
  email: String
  age: Int

  fn validate(self) -> Signup! {
    if not self.email.contains("@") {
      return Invalid("check the form", {"email": "must be an email address"})
    }
    if self.age < 18 {
      return Forbidden("you must be 18 or older")
    }
    self
  }

  fn register(self) -> String! {
    let ok = self.validate()            // a failure passes up, like an exception
    "welcome, {ok.email}"
  }
}

fn main() {
  print(Signup("ana@example.com", 31).register() ?? "")
  match Signup("not-an-email", 31).register() {
    ok(msg) -> print(msg)
    err(e) -> print("{e.message}: {e.fields["email"] ?? ""}")
  }
}
```

## Laravel pieces, and what to use

| Laravel | BinX |
|---|---|
| Routes and controllers | `http.routes().get('/orders/{id}', orders.show).post("/orders", orders.store)`, where `orders` is a type holding the database; `.serve(8080)` |
| `$request->query('page', 1)`, `->input()`, `->cookie()` | `req.query("page").int() ?? 1`, `req.form("email").text()`, `req.cookie("theme").text()` |
| Form Request, `$request->validate()` | `let order: NewOrder = req.validated()`: a type with defaults and optionals; checks of your own come after, with `Invalid(msg, fields)` |
| `$request->file('photo')->store()` | `req.file("photo")`, then `f.store("photos")?` |
| `redirect()`, `cookie()` | `http.redirect("/orders")`, `res.with_cookie("theme", "dark")` |
| Macros | `extend http.Request { ... }` |
| A controller action that can fail | `fn show(req: http.Request) -> http.Response!`, wrapped as `http.answer(show(req))` |
| `response()->json($data)` | `http.json(value)` (any type you declared); `.status(201)` |
| Middleware | `.before(check)` (`fn(req) -> !`) or `.around(wrap)` (`fn(req, next) -> http.Response!`) on the routes or a group |
| Form Requests and validation | A `validate` function returning `T!` with `Invalid(message, fields)` |
| Queues and jobs (`dispatch`, Horizon) | The `queue` package (github.com/binx-packages/queue) for jobs that must survive a restart; inside one program, processes and channels: `spawn worker(jobs)` reading from `channel_named("emails")`; `process.supervise` restarts crashed workers |
| `php artisan queue:work --memory=128` | `process.limit_memory("128 MB")`, or `binx.json` `"processes": {"memory": "128 MB"}` |
| Scheduled tasks | A process with a loop and `time.sleep(ms)` |
| Carbon / `date()` / `strtotime` | `time.now()`, `t.add_days(30)`, `t.format("YYYY-MM-DD HH:mm:ss")` (PHP's `"Y-m-d H:i:s"`), `time.parse("2026-12-17T09:30:00-05:00")?`; Carbon's helpers have the same names in snake_case: `t.is_weekend()`, `t.start_of_week()`, `t.next(time.Monday)`, `t.diff_in_days(u)`, `t.ago()`; zones with `time.zone("America/Montreal")?` and `t.in_zone(z)` |
| Eloquent / PDO | The `postgres` package (`binx add github.com/binx-packages/postgres`): `let user: User = db.one("select * from users where id = {id}")`: the row fills your type, and `{id}` is sent apart from the SQL (never string building). The same with `mysql` and the built-in `sqlite` |
| Collections (`->map()->filter()`) | A `for` loop building a new list, or your own `fn keep[T](xs: List[T], wanted: fn(T) -> Bool) -> List[T]`, called with a closure (list methods like `filter` are planned) |
| `config/*.php`, `.env` | `env.load()?` and `env.get("NAME")`; project settings in `binx.json` |
| `Hash::make`, `Hash::check`, `Hash::needsRehash` (`password_hash` with `PASSWORD_ARGON2ID`) | `crypto.password_hash(pw)?`, `crypto.password_verify(pw, stored, crypto.Argon2())`, `crypto.password_needs_rehash(stored, crypto.Argon2())`: the same `$argon2id$...` text, so PHP's stored hashes keep working, bcrypt ones (`$2y$`) included; `password_needs_rehash` is true for those, so store a new hash at sign-in and users move to Argon2id |
| `response()->stream()`, `response()->eventStream()` | `http.stream(content_type, run)` and `http.events(run)`, writing through `s.write`, `s.send(http.Event(...))`, while `s.alive()` |
| PHPUnit / Pest | `binx test`: `test_...` functions in `*_test.bx` files with `assert` and `assert_eq` |
| PHP-FPM + nginx | Nothing: `binx build` gives one executable that serves HTTP (and HTTPS with `http.serve_tls`) |

## What changes in how you think

- **Types first.** Declare a `type` for every JSON shape you send or receive; `let o: Order = json.decode(text)` passes up an error naming every wrong field when the input doesn't fit (`Order?` gives `none`), so validation of the shape is free.
- **No null.** A value that can be missing is `T?`, and the compiler makes every caller decide what happens when it is.
- **Failures are in the signature.** `-> Order!` tells every caller that it can fail; `binx check --failures` shows where each failure goes.
- **Processes, not requests that die.** A BinX server stays running; each request is its own process, so a crash in one never affects another. Long-lived state lives in a process that owns it, reached through a channel, not in a global variable.
- **Unused code is an error.** Remove unused variables and imports; `binx check --fix` does it after showing you.

The full side-by-side guide, every example of which runs: `references/from-php.md` of the `binx` skill.
