# Ideas

Ideas for BinX that aren't on the [roadmap](docs/roadmap.md) yet, or that need a decision first. An idea moves to the roadmap once it's clear it fits BinX and how it would work. Suggestions are welcome: see the Ideas page on the website for how to send one.

## Tools

- **Editor support**: a VS Code extension with syntax highlighting (the grammar exists already, in `editors/binx-grammar/`), then a language server for errors as you type, go-to-definition and autocompletion in any editor.
- **`binx test`**: a built-in test runner. Functions named `test_*` run in their own processes, so one failing test can't stop the others.
- **`binx doc`**: documentation generated from comments above functions and types, for packages.
- **A REPL**: type BinX line by line and see results immediately.
- **`binx new`**: create a project with a `binx.json`, a `main.bx` and a `.gitignore`.

## Language

- **One-line functions**, like PHP's `fn`. A named one-liner: `fn double(x: Int) -> Int => x * 2`. Later, with closures, anonymous ones: `users.map(fn(u) => u.name)`. `=>` reads the same as in PHP.
- **`&&`, `||` and `!` as well as `and`, `or` and `not`**, so code from PHP, JavaScript, Go and Rust habits just works. Unlike PHP, both spellings would mean exactly the same thing (PHP's `and` and `&&` differ in precedence, a known trap), and `binx fmt` would rewrite them to one canonical spelling, so a codebase stays consistent.
- **Conversions between number types**, once there is more than `Int` (`Float`, `Decimal`, `Int32`, `UInt8`…). Go writes `float64(x)`, Rust `x as f64`, and Rust's `as` silently truncates, which BinX shouldn't copy. Proposed: conversions that can't lose anything are plain (`Float(x)`); ones that can say so (`Int32.from(x)` gives `Int32?`, none if it doesn't fit), so a value never silently changes.
- **Naming style**: BinX uses `snake_case` for functions and variables (`starts_with`, `now_ms`) and `PascalCase` for types (`User`), like Rust and Python, and like PHP's own functions (`str_contains`). The proposal is to keep it and have the compiler suggest the conventional name, as Rust does. `camelCase` (Laravel's methods, JavaScript) is the alternative, to decide before the standard library grows.
- **Classes**: a `type` that holds its own methods, written inside it, with `self`. To a PHP developer it reads like a class, and `user.greet()` already works today, through functions that take the type first. Proposed: no inheritance. Shared behavior comes from interfaces (`impl Printable for User`, like PHP's interfaces, Go's and Rust's), and reuse from composition, which avoids the fragile base-class problems inheritance brings. Constructors keep the current `User(name: "Ana")`.
- **A syntax review**: the syntax is still cheap to change, and the creator plans to review it. `binx fmt` would be able to rewrite old code to a new syntax automatically.
- **`unsafe` in packages, with permission**: packages that need to call C libraries (database drivers, for example) could be allowed to, if your `binx.json` names them.
- **Enums with data** (`type Shape = Circle(r: Int) | Square(side: Int)`) with `match` over them. Needed for compilers, parsers and state machines.
- **Generics**, so packages can offer their own collection types.
- **Closures**: functions without a name that can use variables around them.
- **`?.` for optionals**, like PHP's `?->`: `user?.email` reads the field when `user` isn't none and gives none otherwise, so `(db.find_user(23)?.name) ?? "guest"` replaces a `match`. Handy with database rows, where many columns can be NULL (`String?`).

## Platforms

- **A WebAssembly back end**: compile BinX to WebAssembly, to run on the web and on edge platforms at near-native speed.
- **Windows**.
- **A package registry website**: search packages, read their docs, see versions and which packages use `unsafe`.
