# {{name}}

A [BinX](https://binx-lang.org) program.

```sh
binx run main.bx               # Bonjour from {{name}}!
binx build main.bx -o {{name}}   # one file, nothing to install
```

The program runs in a sandbox: no network, no files. The day it needs them, allow them in `"sandbox"`, in `binx.json` ([how](https://binx-lang.org/docs/sandbox)).
