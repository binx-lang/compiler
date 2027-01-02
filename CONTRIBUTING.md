# Contributing to BinX

Thank you for helping. The rules are short, and they're the same ones PHP, Rust and Go use:

1. **Every change comes with a test.** A new feature gets tests that show it working, including its error cases. A bug fix gets a test that fails without the fix. A test that needs something the computer may not have (`openssl`, four cores) says so with `skip("openssl", "why")` (`tests/skip/mod.rs`); on GitHub only what `BINX_MAY_SKIP` lists may be missing.
2. **Every existing test must still pass.** Run the whole suite before you open a pull request:

   ```sh
   cargo test --release          # every example in four build modes, plus the integration tests
   ci/linux/test.sh              # the same on Linux, in Docker (optional locally; CI runs it)
   ```

3. **The code is formatted.** `binx fmt examples bench std` for BinX code; `cargo fmt` for the compiler.
4. **The docs say what changed.** Update the guide in `docs/` that describes the feature, and add a line to `CHANGELOG.md`.
5. **Coverage never goes down.** CI measures which lines of the compiler (Rust) the tests run, on macOS and Linux together, and fails if the total drops below `ci/coverage-floor`. It measures the C runtime too, in every program the tests build and run, against `ci/coverage-floor-runtime` (on macOS for now; Mbed TLS, which isn't BinX's code, isn't counted). In practice: every line you add, in Rust or C, needs a test that runs it. The goal is 100% of both, and the floors only go up. To see your coverage and the lines your tests miss:

   ```sh
   ci/coverage.sh                                  # writes target/coverage/<os>.lcov and runtime-<os>.lcov
   ci/coverage-check.py target/coverage/darwin.lcov
   ci/coverage-check.py --runtime target/coverage/runtime-darwin.lcov
   ci/std-coverage.sh && ci/coverage-check.py --std target/std-coverage/darwin.lcov   # the standard library
   ci/coverage-check.py --update target/coverage/darwin.lcov   # after adding tests: raise the floor
   ```

   Code that can't run isn't tested: delete it. The one exception is a safety net for a case you can show is impossible but would rather not trust blindly: put `// can't happen: <why>` on the line that opens its block. The checker leaves that block out and prints how many lines it left out, so these stay visible and rare.

   A runtime path is easiest to test with a small program in `tests/runtime/`: `name.bx` with its expected output in `name.out` (and its stderr in `name.err`, if it writes any). They run like the examples, natively (with and without LLVM, checked and `--unchecked`) and in the interpreter.

GitHub runs the whole suite and the coverage check on macOS and Linux for every pull request (`.github/workflows/test.yml`), each system's tests divided over four machines (`ci/part.py`). A pull request is merged only when it's green. A branch called `wip/...` is tested at every push, before it has a pull request, and with it every official package (`.github/workflows/packages.yml`): a change to the standard library can break one. `PACKAGES="csv mail" ci/packages.sh target/release/binx` does it on your computer.

## Before you open an issue

- **Questions and open-ended ideas** go to the [discussions board](https://github.com/orgs/binx-lang/discussions), one for the whole project, where others can answer and vote. Issues are for bugs and concrete changes.
- **Search first:** the [issues](https://github.com/binx-lang/compiler/issues) and pull requests may already have it, or a fix in progress.
- **Start with `binx report`:** run it in your project's folder. It opens a bug report on GitHub with your binx version, system and project already filled in ([how it works](docs/cli.md#binx-report)).
- **Make it small:** for a bug, the shortest program that shows it and the command you ran. The issue forms ask for exactly that.
- **Use the right form:** a bug, a **confusing error message** (correct, but it didn't help you fix your program: those count as bugs here), or a feature request. A security problem goes to GitHub's private [Report a vulnerability](https://github.com/binx-lang/compiler/security/advisories/new) form, never a public issue.
- **For a feature, show the code you'd like to write.** A language change is easiest to judge from an example, and from how other languages solve the same thing.
- **Be kind.** Everyone here gives their time. Disagree with ideas, never with people, and accept that not every suggestion fits BinX's goals (simple, safe, fast).

## Before you open a pull request

- For anything bigger than a fix, open an issue first, so the design can be agreed before you spend time on code.
- One pull request per change: two features are two pull requests.
- The pull request form has the checklist below. CODEOWNERS asks the maintainer to review every pull request.

## Changes that would break someone's code

BinX [promises](docs/stability.md) that code that compiles keeps compiling. So:

- **Adding is always fine:** a function, a type, a setting, a field at the end of a type with a default.
- **The examples in `docs/` compile.** `cargo test --test docs_examples` checks each one. When an example uses a name it doesn't show (a `price`, a `User`), add it to `tests/docs/context.txt`.
- **A fixed mistake gets a test that shows it.** The smallest program that goes wrong becomes `tests/regressions/NAME.bx` with its `NAME.out`. Put the mistake back and see the test fail before you trust it.
- **Random programs look for what nobody thought of.** `tests/programs.rs` writes programs whose processes share values and runs each in eleven ways, which must agree. `tests/branches.rs` writes programs full of failures, `match` and empty branches, and works out itself what they must print. Run many after changing the code generator or the runtime: `BINX_PROGRAMS=300 cargo test --release --test programs --test branches`. A failure names its program: `BINX_PROGRAMS_FROM=1234 BINX_PROGRAMS=1` makes that one again.
- **Counts of values are checked by `tests/owner.rs`**, which runs every example with `--sanitize owner`. A new place in the runtime that hands a value to another process calls `bx_own_give`.
- **In the standard library, nothing public goes away or changes its types.** `tests/std_api.txt` lists it all, and `cargo test --test std_api` fails if a line disappears. After adding something, write the list again with `BINX_UPDATE_DOCS=1 cargo test --release --test std_api`.
- **A new compile error for code that compiled is a breaking change too**, even when that code was probably wrong: it waits for an edition.
- **A breaking change enters only a new edition, and only with its automatic fix** in `binx upgrade --fix` (`src/edition.rs`, `src/upgrade.rs`), and a test in `tests/editions.rs` with the old program, the rewritten one, and the same output from both. If it can't be fixed automatically, it doesn't enter.

## Where tests go

| What you changed | Add a test as |
|---|---|
| The language, the compiler or the runtime | An example program `examples/<name>.bx` with its expected output in `examples/<name>.out`. It runs in four modes (normal, BinX's own back end, `--unchecked`, `--no-preempt`), and every mode must print the same thing. For an expected error, start the file with `// test-panic: <message>`. |
| The standard library (`std/`) | The same: an example that uses the module, with its expected output. |
| A command (`binx test`, `binx add`, ...) | An integration test in `tests/`, like `tests/testrun.rs` and `tests/packages.rs`. |
| Something speed-related | Also a benchmark in `bench/`, with numbers before and after in the pull request. |

[Developing BinX](docs/development.md) explains how the compiler is put together, the test directives, and how to check for memory leaks.

## License of contributions

BinX is licensed under the [Apache License, Version 2.0](LICENSE). By sending a pull request, you agree that your contribution is licensed the same way (section 5 of the license), including its patent grant. Only send code you wrote yourself, or code whose license allows it to be included.

## Security problems

Please don't open a public issue or pull request for a vulnerability: use GitHub's [Report a vulnerability](https://github.com/binx-lang/compiler/security/advisories/new) form, which only the maintainers see. See [SECURITY.md](SECURITY.md).
