# P-256

ECDSA on P-256 for BinX: `crypto.p256_*`, and every P-256 certificate and signature in TLS. Several times faster than Mbed TLS's own, whose hooks (`MBEDTLS_ECDSA_SIGN_ALT`, `MBEDTLS_ECDSA_VERIFY_ALT`) it takes the place of, so `runtime/mbedtls` stays unchanged.

| File | What it is |
|---|---|
| `p256.c`, `p256.h` | Signing and checking. BinX's own; the points and multiplications follow BoringSSL's [p256.cc.inc](https://github.com/google/boringssl/blob/9ad24e37bd811266de61a78e96e79b115c74ce1a/crypto/fipsmodule/ec/p256.cc.inc) and fiat-crypto's point formulas (Apache-2.0, `LICENSE-boringssl`, `LICENSE-fiat`) |
| `fiat_p256_scalar_64.h` | Arithmetic modulo the group's order: `fiat-c/src/p256_scalar_64.c` of [fiat-crypto](https://github.com/mit-plv/fiat-crypto) at `88d4884b1206953d47654a6d91b0fab7849a4866`, unchanged. Generated, and proven correct (Apache-2.0) |
| `modinv64_impl.h`, `modinv64.h` | Inversion: `src/` of [secp256k1](https://github.com/bitcoin-core/secp256k1) at `813a75ea98aa5fde3956951114bdab0000e7d66d`, unchanged (MIT, `LICENSE-secp256k1`) |
| `util.h`, `int128.h` | The little those two need of secp256k1's files of the same names. BinX's own |
| `p256_ecdsa.c` | The hooks |
| `ecdsa_any.c` | Mbed TLS's own ECDSA under other names, for the other curves (P-384) |

## Secrets

Signing never branches on a secret or reads memory at an address that depends on one: the tables are read whole, choices are made with masks, and inversion is the constant-time one. The one-time number comes from RFC 6979 (deterministic), so a weak random number can't leak a key. Checking a signature works on public numbers only, and takes the faster ways.

## How it's checked

- `tests/p256/compare.c`: the arithmetic modulo p, which is BinX's own, against fiat-crypto's proven one (`tests/p256/fiat_p256_64.h`, the same commit), above all on numbers at the edges, where a lost carry hides; inversion; and whole signatures against Mbed TLS, both ways, with changed ones refused. `cargo test --test p256` runs it with a new seed each time.
- `tests/p256.rs`: Project Wycheproof's vectors, RFC 6979's, and OpenSSL both ways.

Speed on an Apple M1, one core, in microseconds:

| | BinX | Go 1.25 | OpenSSL 4.1 | Mbed TLS 3.6 |
|---|---|---|---|---|
| Sign | 17 | 24 | 17 | 182 |
| Check | 53 | 58 | 55 | 617 |

The first use in a program also works out a table of multiples of the base point (0.2 ms, 40 KB).
