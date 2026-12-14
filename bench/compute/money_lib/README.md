# money.bx with real decimal libraries

C, Rust and Go have no decimal type in their standard libraries, so
`../money.{c,rs,go}` use whole cents in an integer. These versions use each
language's most popular decimal library instead, for a like-for-like
comparison with BinX's `Decimal`:

- `rust/`: [rust_decimal](https://crates.io/crates/rust_decimal) (`cargo build --release`)
- `go/`: [shopspring/decimal](https://github.com/shopspring/decimal) (`go build -o money .`)

All print `862513750.00`, like `../money.bx`.
