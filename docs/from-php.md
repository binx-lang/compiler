# BinX for PHP developers

If you write PHP, you already know most of BinX. This page shows the PHP you'd write and the BinX for the same thing, side by side. Every BinX example on this page runs: they're all in `examples/from_php.bx` in the compiler's repository, which the test suite checks.

## The ten differences that matter

1. **No `$` and no `;`.** `$name = "Ana";` becomes `let name = "Ana"`.
2. **`let` or `var`.** `let` can't change after it's set; `var` can. Use `let` unless you need to change it.
3. **Types are checked before the program runs.** You write them on function parameters and results; inside functions BinX works them out (`let n = 5` is an `Int`).
4. **Types never convert by themselves.** `"5" + 5` is an error, not `10` or `"55"`. Use `"total: {n}"` to put a number in a string.
5. **No `null`.** A value that might be missing has a `?` in its type (`String?`), and BinX makes you handle the missing case. See [Optionals](#null--optionals).
6. **Arrays are two things:** lists (`[1, 2, 3]`) and maps (`{"Ana": 31}`).
7. **No classes.** A `type` holds data; functions do the work, and can be called like methods: `user.is_adult()`.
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
| `const MAX = 10;` | `let max = 10` |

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
| `str_replace("Mont", "Belle", $s)` | `s.replace("Mont", "Belle")` |
| `(int) "42"` | `"42".to_int() ?? 0` (`to_int` gives `none` if it isn't a number) |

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
| `foreach ($ages as $name => $age) { ... }` | `for name in ages.keys() { let age = ages[name] ?? 0 ... }` |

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
}

fn is_adult(u: User) -> Bool {
  u.age >= 18
}

let ana = User(name: "Ana", age: 31, email: none)
print(ana.name)
print(ana.is_adult())       // the same as is_adult(ana)
```

- **`type` is the class.** Its fields come first, then its methods, written with `self` (PHP's `$this`): `fn is_adult(self) -> Bool { self.age >= 18 }`, called as `ana.is_adult()`. `private fn` is a private method; `var fn` is a method that changes the value it's called on. There's no inheritance and no `static` variables, and constants are written `let MAX = 50` at the top of the file.
- **`.` instead of `->`,** and no `new`.
- **Create it with named fields** (`User(name: "Ana", ...)`) or in order (`User("Ana", 31, none)`). Every field needs a value.
- **Values are copies, not references.** Passing `ana` to a function gives it its own copy, so a function can never change your `ana` behind your back. To change one, return the new version:

```
fn birthday(u: User) -> User {
  var older = u
  older.age += 1
  older
}

let older = ana.birthday()   // ana.age is still 31; older.age is 32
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

## `null` → optionals

In PHP, almost anything can be `null`, and you find out at runtime. In BinX only a type with `?` can be missing, and the compiler won't let you use it until you've said what happens when it's missing:

| PHP | BinX |
|---|---|
| `?User` | `User?` |
| `return null;` | `none` (or `return none`) |
| `$user?->email ?? "no email"` | `user.email ?? "no email"` |
| `if ($user === null) { ... } else { ... }` | `match user { some(u) -> ...  none -> ... }` |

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
| `use App\Services\Billing as B;` | `import billing as b`, then `b.charge(...)` |
| `use function App\Helpers\money_format;` | `import helpers.{money_format}`, then `money_format(...)` |
| `json_encode($user)` | `json.encode(user)` (after `import json`) |
| `json_decode($text)` | `let a: Address? = json.decode(text)`: gives `none` if the text doesn't match the type |
| `composer require vendor/package` | `binx add package`, which also asks before a package may use the network, files... (see [packages](packages.md#permissions-what-a-package-can-reach)) |
| `composer outdated` / `composer why vendor/package` / `composer show --tree` | `binx outdated` / `binx why package` / `binx deps` |
| `composer audit` | `binx audit` (see [`binx audit`](cli.md#binx-audit)) |
| `composer run deploy` (`"scripts"` in `composer.json`) | `binx task deploy` (`"tasks"` in `binx.json`, see [`binx task`](cli.md#binx-task)) |
| `file_get_contents('notes.txt')` | `fs.read("notes.txt")?`, a `String!` (after `import fs`) |
| `file_put_contents('out.txt', $text)` | `fs.write("out.txt", text)?` |
| `fopen` + `fgets` in a loop | `let f = fs.open(path)?`, then `f.read_line()?` gives each line, `none` at the end |
| `gzopen('reads.fq.gz', 'r')` | `fs.open("reads.fq.gz")?`: gzip is read transparently |
| `file_exists`, `is_dir`, `mkdir($p, 0755, true)`, `unlink` | `fs.exists`, `fs.is_dir`, `fs.make_dir`, `fs.remove` |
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
  http.serve(8080, route)?
}
```

`binx build app.bx` gives one small executable (no PHP-FPM, no web server in front) that answers well over 100,000 requests a second in a few megabytes of memory.

## What PHP has that BinX doesn't yet

These are planned (see the [roadmap](roadmap.md)); until then, here's what to use instead:

| PHP | For now in BinX |
|---|---|
| Closures, `fn ($x) => $x * 2` | A named function, passed by name: `twice(inc, 5)` |
| Classes, interfaces, inheritance | `type` plus functions called as methods |
| `try`/`catch` with exception types | `T!` results carry a message (`e.message`); custom error types with more fields are planned |
| `&&`, `\|\|`, `!` | `and`, `or`, `not` |
| `preg_match` | String methods (`contains`, `find`, `split`); regex is planned |
| A database driver (PDO) | PostgreSQL: the [`postgres` package](https://github.com/binx-packages/postgres), with parameters; MySQL and SQLite are planned |
| Laravel itself | A Laravel-like framework is planned |

When you write something BinX doesn't have, the compiler usually recognises the PHP habit and explains the BinX way: `$x = 1;`, `null`, `&&` and `elseif` all get a message pointing to the replacement.
