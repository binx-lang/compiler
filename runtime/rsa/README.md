# RSA with a private key, both primes at once

Signing with an RSA key is the slow half of RSA: two powers, one modulo each prime of the key. Mbed TLS does them one after the other with 64-bit multiplications. Here they are done **at the same time**, one in each lane of the ARM processor's 128-bit registers (NEON). All of it is BinX's own code, in plain C with NEON intrinsics.

It is used for keys of 2048, 3072 and 4096 bits on ARM processors (Apple's, and Linux on ARM): signatures, decrypting, and a server's certificate in TLS. Everything else, and everything on Intel and AMD, stays with Mbed TLS.

| On an Apple M1, one core, in µs | Here | ring | AWS-LC | Mbed TLS |
|---|---|---|---|---|
| RSA-2048 | 410 | 537 | 487 | about 2,300 |
| RSA-3072 | 1,270 | 1,561 | 1,564 | |
| RSA-4096 | 2,820 | 3,424 | 3,310 | |

## The files

- `rsa_two.c`: the helpers, the three sizes, and `bx_rsa_private`, which Mbed TLS asks first (see `../mbedtls/binx.patch`).
- `two_lanes.h`: the work itself, included once for each size.

## How it works

1. The key's numbers are cut into limbs of 28 or 29 bits, so a 64-bit column has room for the sum of a whole product. Carries wait until the end.
2. Products use Montgomery's method, four limbs at a time. A block of the product and a block of the reduction take turns, so that one works while the other waits for its results.
3. The power takes five bits of the exponent at a time, from a table of 32 numbers.
4. Garner's formula makes one number modulo n of the two halves.
5. **The answer is checked before it leaves**: raised to the public exponent it has to give the input again, modulo both primes. One wrong half would otherwise give the key away to whoever sees the signature.

When a key isn't sound (n isn't p × q, an even number, a prime with fewer bits) or the check fails, nothing is given out and Mbed TLS does the work its own way.

## Secrets

- No branch and no address depends on a secret. The table is read whole for every pick, and the last subtraction is chosen with a mask.
- There is no blinding, as in Go and ring: there is nothing in the time it takes that blinding would hide.
- The key's copies, the table and the used stack are cleared at the end.

This says how it was written, not that a laboratory has measured it.

## How it's checked

`cargo test --release --test rsa_private` (`tests/rsa_private/compare.c`) compares it with Mbed TLS: new keys of each size every time, with the smaller prime first and last, numbers at the edges (0, 1, n - 1, multiples of a prime), and the largest and smallest primes a key can have, where a lost carry hides. Each number of a key is damaged one bit at a time: the answer has to be refused, and nothing given out. It runs once more with clang's checks for memory and arithmetic. `tests/signatures.rs` and `tests/rsa_sign.rs` compare the finished signatures with OpenSSL's.
