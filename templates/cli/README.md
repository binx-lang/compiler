# {{name}}

A command-line tool written in [BinX](https://binx-lang.org).

```sh
binx run main.bx Montreal Laval    # Bonjour, Montreal! / Bonjour, Laval!
binx test                          # run the tests in greet_test.bx
binx build main.bx -o {{name}}       # one file, nothing to install
./{{name}} Quebec
```

- `greet.bx`: the tool's work.
- `main.bx`: reads the arguments and prints.
- `greet_test.bx`: the tests.
