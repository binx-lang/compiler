# Benchmarks

One folder for each: the same program in each language, a `run.sh` that builds and times them, and a README with the results and what they mean. Every one was measured on the same M1 Mac, natively, and every program of a benchmark must print the same answer.

| Folder | What it measures |
|---|---|
| [`json-server`](json-server/README.md) | A JSON server under `wrk`, with 100 and 2,000 connections |
| [`api-routes`](api-routes/README.md) | A small API with the usual tools of each language: a route, a cookie, a form |
| [`million-processes`](million-processes/README.md) | A million processes alive at once |
| [`process-groups`](process-groups/README.md) | Two million processes, in groups of 100 |
| [`invoices`](invoices/README.md) | Exact decimal totals of five million invoice lines |
| [`fibonacci`](fibonacci/README.md) | Function calls |
| [`primes`](primes/README.md) | Loops and arithmetic |
| [`sieve`](sieve/README.md) | List indexing |
| [`matrices`](matrices/README.md) | Nested loops over lists |
| [`maps`](maps/README.md) | Maps with number and text keys |
| [`planets`](planets/README.md) | `Float` calculations |
| [`dna-reads`](dna-reads/README.md) | Statistics of a 318 MB FASTQ file |
| [`dna-words`](dna-words/README.md) | Counting every 8-letter word of 200 million bases |
| [`mainframe-records`](mainframe-records/README.md) | Totals of 2 GB of COBOL records |

## Running them

```sh
cargo build --release           # the compiler, once, at the repository's root
bench/json-server/run.sh        # one benchmark
bench/compute.sh                # all those that only calculate
```

`mainframe-records` has no script: it needs the `cobol` package beside the compiler, and its README has the steps.

They need what they compare with: Go, Rust and a C compiler, and for the servers `wrk`, Erlang and Elixir (`brew install wrk go erlang elixir`). Run them on a quiet machine, with heavy apps and containers closed, and compare medians or the best of several rounds, not single runs.
