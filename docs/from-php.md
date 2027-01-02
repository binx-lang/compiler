# BinX for PHP developers

If you write PHP, you already know most of BinX. This page shows the PHP you'd write and the BinX for the same thing, side by side. Every BinX example on this page runs: they're all in `examples/from_php.bx` in the compiler's repository, which the test suite checks.

## The ten differences that matter

1. **No `$` and no `;`.** `$name = "Ana";` becomes `let name = "Ana"`.
2. **`let` or `var`.** `let` can't change after it's set; `var` can. Use `let` unless you need to change it.
3. **Types are checked before the program runs.** You write them on function parameters and results; inside functions BinX works them out (`let n = 5` is an `Int`).
4. **Types never convert by themselves.** `"5" + 5` is an error, not `10` or `"55"`. Use `"total: {n}"` to put a number in a string.
5. **No `null`.** A value that might be missing has a `?` in its type (`String?`), and BinX makes you handle the missing case. See [Optionals](#null--optionals).
6. **Arrays are two things:** lists (`[1, 2, 3]`) and maps (`{"Ana": 31}`).
7. **No classes.** A `type` holds data and the methods that work with it: `user.is_adult()`. There's no inheritance.
8. **The last line of a function is its result.** `return` is only for leaving early.
9. **`and`, `or`, `not`** instead of `&&`, `||`, `!`.
10. **Unused variables and imports stop the build**, like in Go. `binx check --fix` removes them for you.

## Variables

| PHP | BinX |
|---|---|
| `$city = "Montreal";` | `let city = "Montreal"` |
| `$visits = 0;` then `$visits = 5;` | `var visits = 0` then `visits = 5` |
| `$visits++;` | `visits++` |
| `$visits += 10;` | `visits += 10` |
| `const MAX = 10;` | `let MAX = 10` at the top of the file |

## Strings

| PHP | BinX |
|---|---|
| `"Hello, $name!"` or `"Hello, {$name}!"` | `"Hello, {name}!"` |
| `'No $interpolation here'` | `'No {interpolation} here'` (single quotes are literal, as in PHP) |
| `"Total: " . $n` | `"Total: {n}"`, or `+` between two strings: `"Total: " + text` |
| `strlen($name)` | `name.len()` |
| `strtoupper($name)` | `name.upper()` |
| `trim($s)` | `s.trim()` |
| `explode(",", $s)` | `s.split(",")` |
| `str_contains($s, "real")` | `s.contains("real")` |
| `strpos($s, "real")`, `strpos($s, "real", 10)` | `s.find("real")`, `s.find("real", 10)`: an `Int?`, `none` where PHP gives `false` |
| `strrpos($s, ".")` | `s.find_last(".")` |
| `strpbrk($s, "<>&")` | `s.find_any(["<", ">", "&"])`: the place, not the rest of the text |
| `str_replace("Mont", "Belle", $s)` | `s.replace("Mont", "Belle")` |
| `ltrim($s)`, `rtrim($s)` | `s.trim_start()`, `s.trim_end()` |
| `<<<TEXT ... TEXT;` (heredoc) | `""" ... """`: the closing line's indentation is removed too ([Strings](language.md#strings)) |
| `$name ?: "friend"` | `name ?: "friend"`, for text, Lists and Maps. A `0` isn't empty: `qty ?: 1` doesn't compile |
| `(int) "42"` | `"42".to_int() ?? 0` (`to_int` gives `none` if it isn't a number) |

### The `mb_` functions

PHP has two families of functions for text: `strlen` counts bytes, `mb_strlen` characters, and the wrong one breaks an `é`. In BinX a `String` is always valid UTF-8, and nothing you do to it changes that: `slice` stops the program rather than cut a letter in half. There's nothing to switch on, no `mb_internal_encoding`.

What goes by characters is in the [`text`](https://github.com/binx-packages/text) package, `binx add github.com/binx-packages/text`:

| PHP | BinX |
|---|---|
| `mb_strlen($s)` | `text.code_point_count(s)`: 6 for `"Québec"`, where `s.len()` is 7 bytes. What people see as one letter, a flag for instance: `text.grapheme_count(s)` |
| `mb_substr($s, 0, 3)` | `text.slice_code_points(s, 0, 3)` (from, and up to) |
| `mb_strtoupper($s)`, `mb_strtolower($s)` | `text.upper(s)`, `text.lower(s)`. (`s.upper()` changes only `a` to `z`, as PHP's `strtoupper`) |
| `mb_convert_case($s, MB_CASE_TITLE)` | `text.title(s)` |
| `mb_str_split($s)` | `text.graphemes(s)` |
| `mb_strpos`, `mb_strrpos` | `s.find(...)`, `s.find_last(...)`: always right, the place is in bytes |
| `mb_stripos($s, "montreal")` | `text.contains_match(s, "montreal")` finds `MONTRÉAL`, whatever its accents and capitals |
| `mb_str_pad($s, 8, ".", STR_PAD_LEFT)` | `s.pad_left(8, ".")` |
| `mb_strwidth($s)`, `mb_strimwidth` | `text.display_width(s)`, `text.truncate_with(s, 9, "…")` |
| `mb_check_encoding($s)`, `mb_scrub($s)` | For [Bytes](language.md#bytes) from outside: `data.to_string()` gives `none` when they aren't UTF-8, `data.to_string_lossy()` puts `�` |
| `mb_convert_encoding($s, "UTF-8", "Windows-1252")` | `text.decode_windows1252(data)`, `text.encode_windows1252(s, 63)?`; also Latin-1 and UTF-16 |
| `mb_ord("é")`, `mb_chr(233)` | `text.code_point_at("é", 0)`, `text.from_code_point(233)` |

## Arrays → lists

| PHP | BinX |
|---|---|
| `$cities = ["Montreal", "Quebec City"];` | `var cities = ["Montreal", "Quebec City"]` |
| `$cities[] = "Laval";` | `cities.push("Laval")` |
| `count($cities)` | `cities.len()` |
| `$cities[0]` | `cities[0]` |
| `foreach ($cities as $c) { ... }` | `for c in cities { ... }` |
| `for ($i = 0; $i < count($cities); $i++) { ... }` | `for i in 0..cities.len() { ... }` |

All the items of a list have the same type. Reading past the end stops the program with a clear message instead of giving `null`.

## Associative arrays → maps

| PHP | BinX |
|---|---|
| `$ages = ["Ana" => 31, "Bruno" => 45];` | `var ages = {"Ana": 31, "Bruno": 45}` |
| `$ages["Carla"] = 28;` | `ages["Carla"] = 28` |
| `$ages["Ana"] ?? 0` | `ages["Ana"] ?? 0` (the same!) |
| `isset($ages["Bruno"])` | `ages.has("Bruno")` |
| `unset($ages["Ana"]);` | `ages.remove("Ana")` |
| `foreach ($ages as $name => $age) { ... }` | `for name, age in ages { ... }` |

Maps keep the order keys were added, like PHP arrays. Reading a key gives an optional, because the key might not be there, so you always say what happens when it's missing (usually with `??`).

## Functions

```php
function fullName(string $first, string $last): string {
    return "$first $last";
}
```

```
fn full_name(first: String, last: String) -> String {
  "{first} {last}"
}
```

- `fn` instead of `function`; the type comes after the name (`first: String`), and the result type after `->`.
- The last line is the result, so no `return` is needed. Use `return` to leave early:

```
fn stock_label(stock: Int) -> String {
  if stock == 0 {
    return "sold out"
  }
  "{stock} left"
}
```

- BinX names are written `like_this` (snake_case), as in PHP's own functions (`str_replace`).

## Classes → types and functions

```php
class User {
    public function __construct(
        public string $name,
        public int $age,
        public ?string $email = null,
    ) {}

    public function isAdult(): bool {
        return $this->age >= 18;
    }
}

$ana = new User("Ana", 31);
echo $ana->name;
echo $ana->isAdult();
```

```
type User {
  name: String
  age: Int
  email: String?

  fn is_adult(self) -> Bool {
    self.age >= 18
  }
}

let ana = User(name: "Ana", age: 31, email: none)
print(ana.name)
print(ana.is_adult())       // true
```

- **`type` is the class.** Its fields come first, then its methods, written with `self` (PHP's `$this`) and called as `ana.is_adult()`. `private fn` is a private method and `private cents: Int` a private field (its whole file may use it); `var fn` is a method that changes the value it's called on. There's no inheritance and no `static` variables, and constants are written `let MAX = 50` at the top of the file.
- **`.` instead of `->`,** and no `new`.
- **Create it with named fields** (`User(name: "Ana", ...)`) or in order (`User("Ana", 31, none)`). Every field needs a value, unless the type gives it a default: `email: String? = none`.
- **Values are copies, not references.** Passing `ana` to a function gives it its own copy, so a function can never change your `ana` behind your back. To change one, return the new version:

```
fn birthday(u: User) -> User {
  var older = u
  older.age += 1
  older
}

let older = birthday(ana)    // ana.age is still 31; older.age is 32
```

## Enums

PHP 8.1's enums list fixed values. BinX's enums go further: each case can carry its own data, and `match` must handle every case, so a new case can't be forgotten anywhere.

```php
enum Status: string {
    case Active = 'active';
    case Banned = 'banned';
}

// A case with data needs a class per case in PHP:
final class Card { public function __construct(public string $last4) {} }
```

```
enum Status {
  Active
  Banned(reason: String)
}

fn status_label(s: Status) -> String {
  match s {
    Active -> "active"
    Banned(reason) -> "banned: {reason}"
  }
}

print(status_label(Banned("spam")))
```

**Backed enums** are enums whose cases have no fields, with the text after `=`. They do what PHP's do, and what Laravel's `casts` add:

```binx
enum Status {
  Active = "active"
  OnHold = "on_hold"
}

type Member {
  name: String
  status: Status = Active
}
```

| PHP, Laravel | BinX |
|---|---|
| `$status->value` | `status.text()`, or just `"{status}"` |
| `Status::from('active')` | `Status.from("active")`: it fails with an `Invalid` that lists the values |
| `Status::tryFrom($x) ?? Status::Active` | `Status.from(x) ?? Active` |
| `show(Status::Active)` | `show("active")` or `show(Active)`: a text written in the code is checked when it compiles |
| `Status::cases()` | `Status.all()` |
| `protected $casts = ['status' => Status::class]` | nothing: a field of the type `Status` is filled from its column, and `where status = {status}` sends its text |
| `'status' => [Rule::enum(Status::class)]` | nothing: `req.validated()` refuses other values, and says which ones it takes |
| `enum Level: int` | `High = "2"`: always a text, which goes in a column of numbers too |

## `null` → optionals

In PHP, almost anything can be `null`, and you find out at runtime. In BinX only a type with `?` can be missing, and the compiler won't let you use it until you've said what happens when it's missing:

| PHP | BinX |
|---|---|
| `?User` | `User?` |
| `return null;` | `none` (or `return none`) |
| `$user->email ?? "no email"` | `user.email ?? "no email"` |
| `$user?->email ?? "no email"` | `match user { some(u) -> u.email ?? "no email", none -> "no email" }` |
| `if ($user === null) { ... } else { ... }` | `match user { some(u) -> ..., none -> ... }` |

```
fn find_user(users: List[User], name: String) -> User? {
  for u in users {
    if u.name == name {
      return u
    }
  }
  none
}

match find_user(users, "Bruno") {
  some(u) -> print("found {u.name}")
  none -> print("not found")
}
```

`find_user(users, "Bruno").name` is a compile error ("this value might be none"): the "Call to a member function on null" crash can't happen.

## Conditions and loops

| PHP | BinX |
|---|---|
| `if ($a > 5 && $b) { ... } elseif ... else ...` | `if a > 5 and b { ... } else if ... { ... } else { ... }` |
| `$label = $visits > 5 ? "busy" : "quiet";` | `let label = if visits > 5 { "busy" } else { "quiet" }` |
| `while ($n < 3) { $n++; }` | `while n < 3 { n++ }` |
| `match ($city) { "Montreal" => "Bonjour!", default => "Hi!" }` | see below |

```
match city {
  "Montreal" -> print("Bonjour!")
  "Toronto" -> print("Hello!")
  _ -> print("Hi!")
}
```

- No parentheses around conditions; braces are always needed, on the same line: `if x {`.
- `_` is PHP's `default`. A `match` must cover every case, so the compiler tells you when one is missing.
- A condition must be a real `Bool`: `if count {` is an error; write `if count > 0 {`.

## Errors and exceptions

PHP throws exceptions; BinX makes failure part of the result's type, so it can't be forgotten:

| PHP | BinX |
|---|---|
| A function that returns `null` when something isn't found | It returns `User?`, and the caller must handle `none` |
| A function that throws `new Exception("user 23 not found")` | It returns `User!` and ends with `return NotFound("user 23 not found")` (or `error(...)`) |
| `abort(404)`, `findOrFail`, `ValidationException` | `NotFound(...)`, `Invalid("check the form", {"email": "required"})`: the web server picks the status (404, 422) |
| `try { $u = find(23); } catch (Exception $e) { echo $e->getMessage(); }` | `let u = find(23) catch e { print(e.message) ... }` |
| `catch (ModelNotFoundException $e)` | `find(23) catch NotFound { ... }`: other kinds pass up |
| Letting an exception bubble up to the caller | Nothing to write: in a function that can fail (`-> User!`), failures pass up by themselves |
| `throw new Exception("user 23 not found");` for a bug or impossible state | `panic("user 23 not found")`: stops only the current process (one request), with the file and line |
| `try { ... } catch (...) { ... }` at the top of a framework | Not needed: a crash in one process never takes down the others |

Unlike an exception, a BinX failure can't be forgotten: it is in the function's type, so the compiler knows every place it can go. In a function that can fail it passes up, like an exception; in one that can't, the compiler asks you to handle it. See [Errors](language.md#errors-t-catch-and-failure-kinds).

## Debugging

| PHP / Laravel | BinX |
|---|---|
| `var_dump($user, $cities);` / `dump(...)` | `dump(user, cities)` |
| `dd($user);` | `dd(user)` |
| `echo "hi";` / `print_r(...)` | `print("hi")` |
| `laravel new shop` / `composer create-project` | `binx new web shop` |
| `php artisan serve` (reloads on each request) | `binx run --watch app.bx` |
| `php artisan tinker` / `php -a` | `binx repl` (see [`binx repl`](cli.md#binx-repl)) |
| Reading an error you don't understand | `binx explain "the error message"` |
| Filing a bug with your setup | `binx report` |

`binx build` refuses any leftover `dd` or `dump`, so they never reach production. See [Debugging with `dump` and `dd`](language.md#debugging-with-dump-and-dd).

## Files, imports and JSON

| PHP | BinX |
|---|---|
| `require 'shapes.php';` | `import shapes` (loads `shapes.bx` from the same folder) |
| `use App\Models\{Order, Client};` | `import models.{Order, Client}` ([folders](language.md#files-in-folders-import-modelsorder); there's no `namespace` line) |
| `use App\Http\Controllers\OrderController;` | `import controllers.{orders}`, then `orders.show` |
| `use App\Services\Billing as B;` | `import billing as b`, then `b.charge(...)` |
| `use function App\Helpers\money_format;` | `import helpers.{money_format}`, then `money_format(...)` |
| `json_encode($user)` | `json.encode(user)` (after `import json`) |
| `json_decode($text)` | `let a: Address = json.decode(text)`: an error names the wrong fields if the text doesn't match the type (`Address?` gives `none` instead). `json.decode_strict` also refuses names the type doesn't have |
| `composer require vendor/package` | `binx add github.com/vendor/package`, which also asks before a package may use the network, files... (see [packages](packages.md#permissions-what-a-package-can-reach)) |
| `composer install` | `binx install`; every build also gets what's missing |
| `use Ana\Payments;` and `use Rui\Payments;` | `import payments` and `import rui_payments`: `binx add` gives [each its own name](packages.md#packages-with-the-same-name) |
| `composer outdated` / `composer why vendor/package` / `composer show --tree` | `binx outdated` / `binx why package` / `binx deps` |
| `composer audit` | `binx audit` (see [`binx audit`](cli.md#binx-audit)) |
| `composer run deploy` (`"scripts"` in `composer.json`) | `binx task deploy` (`"tasks"` in `binx.json`, see [`binx task`](cli.md#binx-task)) |
| `file_get_contents('notes.txt')` | `fs.read("notes.txt")?`, a `String!` (after `import fs`) |
| `file_put_contents('out.txt', $text)` | `fs.write("out.txt", text)?` |
| `fopen` + `fgets` in a loop | `let f = fs.open(path)?`, then `f.read_line()?` gives each line, `none` at the end |
| `gzopen('reads.fq.gz', 'r')` | `fs.open("reads.fq.gz")?`: gzip is read transparently |
| `file_exists`, `is_dir`, `mkdir($p, 0755, true)`, `unlink` | `fs.exists`, `fs.is_dir`, `fs.make_dir`, `fs.remove` |
| `copy`, `chmod($p, 0755)`, `touch`, `symlink`, `readlink`, `realpath` | `fs.copy`, `fs.set_permissions(p, "755")`, `fs.set_changed(p, time.now())`, `fs.link`, `fs.read_link`, `fs.real_path` |
| `filemtime`, `fileperms`, `stat` | `fs.info(p).changed`, `fs.info(p).permissions()`, `fs.info(p)` |
| `#[SensitiveParameter]` | [`#[Sensitive]`](language.md#hiding-secrets-sensitive), on a field |
| `getenv('DB_HOST')`, `.env` with `vlucas/phpdotenv` | `env.get("DB_HOST")` gives a `String?`; `env.load()?` reads `.env` (after `import env`) |
| `$argv`, `exit(2)` | `os.args()` (without the program's name) and `os.exit(2)` |

Where PHP returns `false` and you check it (or don't), a BinX file function returns a result: the compiler won't let you forget the failure, and the error says what happened, like `could not open "notes.txt": no such file or folder`.

## A small web endpoint

```php
// Laravel: routes/web.php
Route::get('/', fn () => ['message' => 'Hello from PHP', 'version' => 1]);
```

```
import http

type Hello {
  message: String
  version: Int
}

fn route(req: http.Request) -> http.Response {
  match req.path {
    "/" -> http.json(Hello(message: "Hello from BinX!", version: 1))
    _ -> http.text("not found").status(404)
  }
}

fn main() -> ! {
  http.serve(8080, route)
}
```

`binx build app.bx` gives one small executable (no PHP-FPM, no web server in front) that answers well over 100,000 requests a second in a few megabytes of memory.

## Everyday functions

| PHP | BinX |
|---|---|
| `fn ($x) => $x * 2` | `fn(x: Int) => x * 2`; it copies the variables it uses |
| `function ($x) use ($rate) { ... }` | `fn(x: Int) -> Int { ... }`: it uses `rate` by itself. `use (&$total)` isn't possible: return the new value |
| `$shop->price(...)`, a method given to a function | `shop.price` |
| `sort($cities)`, `usort(...)` | `cities.sort()`, `orders.sort_by(fn(o) => o.total)`, on a `var` |
| `in_array("Laval", $cities)` | `cities.contains("Laval")` |
| `array_slice($xs, 0, 3)`, `array_pop($xs)` | `xs.slice(0, 3)` (the list must have 3: a place past its end stops the program), `xs.pop()` |
| `array_search`, `array_merge`, `array_reverse` | `xs.find(x)` (an `Int?`), `xs.append(more)`, `xs.reverse()`; the last two change `xs`, a `var` |
| `array_map`, `array_filter`, `$c->map(...)->filter(...)` | `orders.map(fn(o) => o.city)`, `orders.filter(fn(o) => o.cents > 800)`, one after the other too |
| `foreach ($xs as $i => $x)` | `for i, x in xs { ... }` |
| `foreach ($ages as $name => $age)` | `for name, age in ages { ... }` |
| `str_repeat("-", 20)`, `str_pad($n, 6, "0", STR_PAD_LEFT)` | `"-".repeat(20)`, `"{n}".pad_left(6, "0")` |
| `number_format($x, 2)` | `price.round(2)` for a `Decimal`, which is what money goes in; `x.fixed(2)` for a `Float`, where 1.005 is a little less than it looks and gives 1.00 (no thousands separator) |
| `abs($n)`, `min($a, $b)` on whole numbers | `n < 0 ? -n : n`, `a < b ? a : b` |
| `date("Y-m-d")`, `date("Y-m-d H:i:s")` | `time.now().format("YYYY-MM-DD")`, `.format("YYYY-MM-DD HH:mm:ss")` |
| `random_int(1, 6)` | `math.random_int(1, 6)`, both ends included; for secrets, `crypto` |
| `fgets(STDIN)`, `fwrite(STDERR, $s)` | `io.read_line()`, `io.print_error(s)` |
| `password_hash`, `password_verify` | `crypto.password_hash(pw)?`, `crypto.password_verify(pw, stored, crypto.Argon2())` |
| `htmlspecialchars($name)`, `e($name)` | `http.escape(name)` |
| `$_GET['page'] ?? 1`, `$_POST`, `$_COOKIE`, `$_FILES` | `req.query("page").int() ?? 1`, `req.form(...)`, `req.cookie(...)`, `req.file(...)` ([how](web.md#reading-what-was-sent)) |
| `setcookie()`, `header('Location: ...')` | `res.with_cookie("theme", "dark")`, `http.redirect("/orders")` |
| `parse_url()`, `urlencode()`, `parse_str()` | [`url.parse`, `url.encode`, `url.pairs_in`](stdlib.md#url-addresses-and-the-values-in-them) |
| PHPUnit, Pest | `fn test_total() { assert_eq(total(2), 1050) }` in `shop_test.bx`, and `binx test` ([Testing](testing.md)) |

**SQL and HTML take only text your program wrote.** Building a query from a visitor's text, SQL injection's way in, doesn't compile: `db.query("... where city = '{city}'", [])` is an error, and `db.query("... where city = ?", [city])` is right. In HTML, `http.escape(name)` makes a visitor's text safe ([more](attributes.md#text-that-is-code)).

`match` takes several values per arm, like PHP's: `1, 2 -> ...`. A range is an `if`.

## From Laravel

| Laravel | BinX |
|---|---|
| Queues, Horizon | [`queue`](https://github.com/binx-packages/queue), over Redis, PostgreSQL, MySQL, SQS and others |
| Swagger (`l5-swagger`), Scribe | [`openapi`](https://github.com/binx-packages/openapi): each route says what it takes and gives, and that makes the page, the document, and the check of each request |
| Mail | [`mail`](https://github.com/binx-packages/mail) |
| Migrations | [`migrate`](https://github.com/binx-packages/migrate) |
| `DB::`, PDO | `let users: List[User] = db.query("select * from users where city = {city}")` ([Databases](databases.md)). SQLite is built in ([`sqlite`](sqlite.md)); [`postgres`](https://github.com/binx-packages/postgres), [`mysql`](https://github.com/binx-packages/mysql) and [`sqlserver`](https://github.com/binx-packages/sqlserver) are packages |
| `Redis::` | [`redis`](https://github.com/binx-packages/redis) |
| `Cache::lock`, `onOneServer()`, `Cache::add` | `team.lock`, `team.lead` and `stock.add` of [`cluster`](https://github.com/binx-packages/cluster), without a Redis in the middle: the servers agree among themselves |
| Blade | [`template`](https://github.com/binx-packages/template) |
| `$this->ask()`, `$this->secret()` in a command | `io.ask`, `io.ask_secret` |
| `Process::run(...)` | [`command`](stdlib.md#command-run-other-programs), built in |
| Carbon: `addMonthNoOverflow`, `isToday`, `startOfWeek` | [`time`](stdlib.md#time-dates-durations-and-waiting), with nearly the same names |
| `Hash::needsRehash` | `crypto.password_needs_rehash` |
| `Http::` | [`http`](http-client.md), built in, with nearly the same words |
| Reverb, broadcasting | [`websocket`](stdlib.md#websocket-two-way-connections), built in |
| `Route::get('/orders/{id}', ...)`, middleware, groups | `http.routes().get('/orders/{id}', orders.show)`, `.before(check)`, `.group("/admin", ...)` ([Routes](web.md#routes)) |
| `$request->query('page', 1)`, `->file('photo')`, `->ip()` | `req.query("page").int() ?? 1`, `req.file("photo")`, `req.ip()` ([all of them](#requests-and-routes)) |
| `$request->validate([...])`, Form Requests | `let order: NewOrder = req.validated()` ([Filling a type](web.md#filling-a-type)) |
| `Order::find(1)`, any static method | `Order.find(1)`: [a function in the type without `self`](language.md#functions-of-a-type-orderfind1) |
| `#[Attribute]` classes, read with reflection; a trait's static methods | [`#[Mark]` and `extend #[Model]`](attributes.md#marks-of-your-own-mark), read when the program compiles |
| Macros (`Request::macro`, `Str::macro`) | [`extend`](language.md#adding-methods-to-other-types-extend) |

### Requests and routes

[Requests, forms and routes](web.md) explains each of these.

| Laravel | BinX |
|---|---|
| `Route::get('/orders/{id}', [OrderController::class, 'show'])` | `.get('/orders/{id}', orders.show)` |
| `Route::prefix('admin')->middleware('admin')->group(...)` | `.group("/admin", admin.before(only_admins))` |
| Middleware | `.before(check)`, `.around(wrap)` |
| `$request->query('page', 1)` | `req.query("page").int() ?? 1` |
| `$request->input('email')` | `req.form("email").text()` |
| `$request->validate([...])`, a Form Request | `let order: NewOrder = req.validated()` |
| `$request->file('photo')->store('photos')` | `photo.store("photos")` |
| `$request->ip()`, `->url()`, `->header('X')` | `req.ip()`, `req.url().text()`, `req.header("X")` |
| `$request->cookie('theme')` | `req.cookie("theme").text()` |
| `response('...')->cookie('theme', 'dark', 43200)` | `.set_cookie(http.Cookie(name: "theme", value: "dark", days: 30))` |
| `redirect('/orders')` | `http.redirect("/orders")` |
| `Request::macro('bearerToken', ...)` | `extend http.Request { ... }` |

### The HTTP client

[Calling other servers](http-client.md) explains each of these.

| Laravel | BinX |
|---|---|
| `Http::get($url)` | `http.get(url)?` |
| `Http::withToken($t)->get($url)` | `http.with_token(t).get(url)?` |
| `Http::post($url, [...])` | `http.post(url, value)?` |
| `Http::asForm()->post($url, [...])` | `http.with_form({...}).send("POST", url)?` |
| `Http::timeout(5)` | `.timeout(5_000)` (milliseconds) |
| `Http::retry(3, 100)` | `.retry(3, 100)` |
| `Http::withOptions(['cert' => ...])` | `.with_cert(cert, key)` |
| `$response->json()` | `json.decode(r.body)` into a type |
| `$response->throw()` | `r.or_fail()?` |
| `Http::pool(fn ($pool) => [...])` | `http.pool([...])` |
| `Http::fake([...])`, `Http::assertSent(...)` | `http.fake({...})`, `http.assert_sent(...)` |
| `Http::fake(function ($request) { ... })` | `http.fake_with(fn(s) => ...)` |

## What PHP has that BinX doesn't yet

Until these arrive (see the [roadmap](roadmap.md)), here's what to use instead:

| PHP | For now in BinX |
|---|---|
| Inheritance (`extends`) | [Interfaces](generics-and-interfaces.md), which can come with functions already written; or put one type inside another |
| Your own exception classes | The built-in kinds (`NotFound`, `Invalid`, `Conflict`...), each with a message and a Map of fields |
| Sessions | Keep a random code in a [cookie](web.md#cookies), and what it stands for in your database or [`redis`](https://github.com/binx-packages/redis) |
| `preg_match` | String methods (`contains`, `find`, `split`), or the [`regex`](https://github.com/binx-packages/regex) package |
| Laravel itself | A Laravel-like framework is planned |

When you write something BinX doesn't have, the compiler usually recognises the PHP habit and explains the BinX way: `$x = 1;`, `null`, `&&` and `elseif` all get a message pointing to the replacement.
