# Ideas

Ideas for BinX that aren't on the [roadmap](docs/roadmap.md) yet, or that need a decision first. An idea moves to the roadmap once it's clear that it fits BinX and how it would work. Suggestions are welcome: see the Ideas page on the website for how to send one.

## Tools

- **`binx doc`**: pages made from the comments above a package's functions and types.
- **A website for packages**: search them, read their docs, and see their versions and the permissions each one asks for.

## Language

- **`&&`, `||` and `!` beside `and`, `or` and `not`**: today the compiler explains which word to write. Accepting both would let more habits just work, and `binx fmt` could keep one spelling in a codebase. The question is whether two ways to say the same thing are worth it.
- **A hint about names**: BinX writes `snake_case` for functions and variables and `PascalCase` for types. The compiler could suggest the usual form when a name is written another way.

## Platforms

- **BinX programs as WebAssembly**: the [playground](https://binx-lang.org/playground) already runs BinX in a browser. Compiling whole programs to WebAssembly would take them to web pages and edge servers.
