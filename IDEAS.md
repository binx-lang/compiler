# Ideas

Ideas for BinX that aren't on the [roadmap](docs/roadmap.md) yet, or that need a decision first. An idea moves to the roadmap once it's clear it fits BinX and how it would work. Suggestions are welcome: see the Ideas page on the website for how to send one.

## Tools

- **Editor support**: a VS Code extension with syntax highlighting (the grammar exists already, in `editors/binx-grammar/`), then a language server for errors as you type, go-to-definition and autocompletion in any editor.
- **`binx test`**: a built-in test runner. Functions named `test_*` run in their own processes, so one failing test can't stop the others.
- **`binx doc`**: documentation generated from comments above functions and types, for packages.
- **A REPL**: type BinX line by line and see results immediately.
- **`binx new`**: create a project with a `binx.json`, a `main.bx` and a `.gitignore`.

## Language

- **A syntax review**: the syntax is still cheap to change, and the creator plans to review it. `binx fmt` would be able to rewrite old code to a new syntax automatically.
- **`unsafe` in packages, with permission**: packages that need to call C libraries (database drivers, for example) could be allowed to, if your `binx.json` names them.
- **Enums with data** (`type Shape = Circle(r: Int) | Square(side: Int)`) with `match` over them. Needed for compilers, parsers and state machines.
- **Generics**, so packages can offer their own collection types.
- **Closures**: functions without a name that can use variables around them.

## Platforms

- **A WebAssembly back end**: compile BinX to WebAssembly, to run on the web and on edge platforms at near-native speed.
- **Windows**.
- **A package registry website**: search packages, read their docs, see versions and which packages use `unsafe`.
