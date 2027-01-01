# Exact invoice totals

Five million invoice lines: a price times a quantity, plus Quebec's sales taxes (14.975%) rounded to the cent, added up. Exact to the cent.

BinX has a `Decimal` of its own (`money.bx`). Rust and Go have none in their standard libraries, so these versions use each language's most popular one:

- `rust/`: [rust_decimal](https://crates.io/crates/rust_decimal) (`cargo build --release`)
- `go/`: [shopspring/decimal](https://github.com/shopspring/decimal) (`go build -o money .`)

All print `862513750.00`.

Each folder of [`bench/`](../README.md) is one benchmark: the same program in each language, a `run.sh`, and the results.

```sh
./run.sh              # the best of 5 rounds
ROUNDS=7 ./run.sh     # more rounds
```

## Results

Apple M1, best of 5 runs; all print the same total.

| Program | Time | Processor cycles | Memory |
|---|---|---|---|
| **BinX `Decimal`** (every check on) | **0.08 s** | **260 M** | 1.6 MB |
| Rust + rust_decimal | 0.21 s | 676 M | 1.6 MB |
| Go + shopspring/decimal | 1.46 s | 4,864 M | 10.1 MB |

BinX compiles the loop with LLVM and keeps each Decimal in registers, as a 128-bit number and its scale; `+`, `*`, comparisons and `round(2)` are a few instructions each, and every overflow check stays (a result past 38 digits stops the program). Before this, each operation was a call into the runtime: 0.23 s and 741 M cycles, 9% behind rust_decimal.

For reference, the same job in whole cents (`money.c`, `money.rs`, `money.go` and `money_cents.bx`) takes about 0.01 s in every language: an integer add is one instruction. Decimal is for when the amounts have to be exact without you managing the cents yourself.
