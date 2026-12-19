# {{name}}

A [BinX](https://binx-lang.org) package.

```sh
binx test       # run the tests in {{name}}_test.bx
```

To use it in another project, push it to a Git host and:

```sh
binx add github.com/<you>/{{name}}
```

```
import {{name}}

fn main() {
  print({{name}}.with_taxes(10.00))   // 11.50
}
```

See [Packages](https://binx-lang.org/docs/packages) for versions and tags.
