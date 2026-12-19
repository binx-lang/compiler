# The BinX specification

This is the definition of the BinX language, edition 2027: precise enough to write a second compiler from, and to tell, for any program, whether a compiler gets it right.

The [language guide](language.md) teaches BinX. This specification defines it. When they disagree, the specification is right, and the guide is a bug to report.

## The parts

| Part | What it defines |
|---|---|
| [Grammar](spec-grammar.md) | Which texts are BinX programs: source text, comments, line breaks, tokens, and the syntax in EBNF, with every ambiguity and how it's resolved |
| [Semantics](spec-semantics.md) | What a program means: modules and names, every type and its exact rules (overflow, rounding, indexing), the static rules a program must follow, evaluation order, processes and channels, and memory |
| [Standard library](stdlib.md) | What each standard module's functions do |
| [Packages](packages.md) and [settings](settings.md) | `binx.json`, `binx.lock`, how packages are found, pinned and signed |

## Words with a fixed meaning

- **Must** is a rule for programs: a program that breaks it is refused by the compiler, with an error.
- **Is**, **does** and **never** are guarantees: every correct implementation gives them.
- **Unspecified** means an implementation may choose, and need not say or keep its choice. Programs must not depend on it. Example: which of two processes that are both ready runs first.
- **Implementation-defined** means an implementation chooses and documents its choice. Example: how `dump` lays out a value.
- A **panic** stops the current process at run time, with a message.
- A **compile error** stops the build, with a message and a `help:` line. The messages quoted here are the reference compiler's; another compiler may word them differently, but must refuse the same programs.

## The examples are tests

Every example in these pages is checked by the compiler on every change ([`tests/spec.rs`](https://github.com/binx-lang/compiler/blob/main/tests/spec.rs)):

- **A `binx` block** is a complete file that `binx check` accepts.
- **One that ends with `// prints:`** prints exactly the lines after it when run.
- **One that ends with `// panics:`** stops with a failure, and that text on standard error.
- **A `binx-error` block** starts with `// error: text` and is refused, with that text in the error.

So the specification and the compiler can't drift apart: a change that makes them disagree fails the build. Together with the [conformance suite](critical-systems.md#failures-you-can-see) (every example program with its expected output, and every error message with the program that causes it), they're what a second implementation is measured against.

## The reference implementation

"The compiler" in these pages means BinX's own:

- the compiler in `src/`;
- the runtime in `runtime/`;
- the interpreter (`src/interp.rs`), which runs the playground and `binx interp`.

The native build and the interpreter give the same results for every program, except where a page says "implementation-defined". The test suite checks that: every example program is run both ways.

## How the specification changes

Within an edition, a program's meaning never changes. New functions, and new syntax that was an error before, can be added to every edition. A change that would break code that works today (a word becoming a keyword, an operator changing meaning) waits for a new edition, and [`binx upgrade`](cli.md#binx-upgrade) moves code to it. Each edition has its own version of this specification.

## What these pages don't cover yet

- **The standard library** is defined by its [reference](stdlib.md), not here.
- **The machine level**: the layout of values in memory, the calling convention, and how compiled code talks to the runtime. These belong to the implementation, and can change between versions without changing any program's meaning.
