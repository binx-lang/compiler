# X25519

The key exchange that begins most HTTPS connections, and `crypto.x25519_public_key` and `crypto.x25519_shared`.

| File | What it is |
|---|---|
| `s2n/*.S` | The assembler, unchanged, from [s2n-bignum](https://github.com/awslabs/s2n-bignum) (Amazon) at `8426974d94b1d64539658dffcba70ae8eca135f0`. Its authors prove with a computer that each function calculates what it should. Apache License 2.0, ISC or MIT-0 (`LICENSE-s2n-bignum`). |
| `s2n/*.h` | What those files include. One change, marked `BinX`: `bx_` before each name, so that a package whose C brings an s2n-bignum isn't in the way. |
| `shared.S`, `public.S` | Which of those files this processor and system use. |
| `shared_older.S`, `public_older.S` | For Intel and AMD processors without BMI2 and ADX (before 2015 and 2017): the program chooses while it runs. |
| `x25519.c`, `x25519.h` | BinX's part: that choice, and the check for a result of only zeros. |

Apple's processors use the files `…_alt.S`, other ARM ones those without: which is faster depends on how a processor multiplies.

On an Apple M1, a shared secret takes about 21 µs and a public key 6.5 µs.

HTTPS uses it through `ecp_mul_mxz` in `runtime/mbedtls/library/ecp.c` (the lines marked `BinX`, kept in `runtime/mbedtls/binx.patch`).

`tests/aead.rs` compares it with Monocypher's portable C (random keys, the points at the edges, once more with the checks for memory and arithmetic) and with Google's 518 vectors (Project Wycheproof).
