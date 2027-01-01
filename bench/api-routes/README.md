# A small API: routes, cookies and forms

The same small API with each language's usual tools: BinX's `http.routes()`, Go's
`net/http`, and Rust's axum 0.8 with serde. **read** answers
`/orders/42?page=2&city=Laval` with a value from the path, two from the query string and
one from a cookie. **form** fills a type from a posted form with five fields and answers
with it as JSON.

Each folder of [`bench/`](../README.md) is one benchmark: the same program in each language, a `run.sh`, and the results.

```sh
./run.sh            # SECS=3 ROUNDS=5 for the figures above
```

## Results

| December 26, 2026, 100 connections | read, req/s | form, req/s | Memory |
|---|---|---|---|
| **BinX, M1 Mac** | **123,900** | **121,900** | **4 MB** |
| Rust, axum | 117,700 | 115,300 | 8 MB |
| Go, net/http | 85,300 | 81,700 | 21 MB |
| **BinX, Linux on the same Mac** | **663,000** | **649,000** | |
| Rust, axum | 393,000 | 438,000 | |
| Go, net/http | 120,000 | 80,000 | |

On the Mac, each figure is the median of 5 rounds of 3 s, and BinX was ahead of axum in
each round. On Linux (64-bit ARM, in Docker, with `wrk` in the same container), it's the
average of 5 rounds of 2 s. `wrk` shares the 8 cores with the server in both.
