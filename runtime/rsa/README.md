# RSA, faster

RSA has two operations: signing (and decrypting) with the private key, which is slow, and checking (and encrypting) with the public one. All of this is BinX's own code, in plain C, with NEON intrinsics where the processor is an ARM.

**With the private key**, for 2048, 3072 and 4096 bits, on ARM processors (Apple's, and Linux on ARM). It takes two powers, one modulo each prime of the key. Mbed TLS does them one after the other with 64-bit multiplications; here they are done **at the same time**, one in each lane of the 128-bit registers. On Intel and AMD, Mbed TLS does it.

**With the public key**, for 1024 to 4096 bits, everywhere.

It serves `crypto`, and TLS with an RSA certificate. On an Apple M1, one core, in µs, without reading the key:

| | Here | ring 0.17 | AWS-LC | Mbed TLS |
|---|---|---|---|---|
| Sign, 2048 bits | 410 | 537 | 487 | about 2,300 |
| Sign, 3072 bits | 1,270 | 1,561 | 1,564 | |
| Sign, 4096 bits | 2,820 | 3,424 | 3,310 | |
| Check, 2048 bits | 14 | 18 | 15 | 46 |
| Check, 3072 bits | 28 | | | 104 |
| Check, 4096 bits | 50 | | | 188 |

On Linux on the same processor, with gcc, signing with 2048 bits takes about 490 µs; with clang, 420.

## The files

- `rsa_two.c`: the helpers, the three sizes, and `bx_rsa_numbers`, which Mbed TLS asks first (see `../mbedtls/binx.patch`).
- `two_lanes.h`: the work itself, included once for each size.
- `rsa_public.c`: `bx_rsa_public`, the public operation in plain C, and `public_neon.h`, the same for ARM.

## How signing works

1. The key's numbers are cut into limbs of 28 or 29 bits, so a 64-bit column has room for the sum of a whole product. Carries wait until the end.
2. Products use Montgomery's method, four limbs at a time. A block of the product and a block of the reduction take turns, so that one works while the other waits for its results.
3. The power takes five bits of the exponent at a time, from a table of 32 numbers.
4. Garner's formula makes one number modulo n of the two halves.
5. **The answer is checked before it leaves**: raised to the public exponent it has to give the input again, modulo both primes. One wrong half would otherwise give the key away to whoever sees the signature.

When a key isn't sound (n isn't p × q, an even number, a prime with fewer bits) or the check fails, nothing is given out and Mbed TLS does the work its own way.

## How checking works

Everything is public there, so it can branch as it likes. On ARM the number is cut into limbs of 28 bits, four of them in a register, with four rows of a product at a time. In plain C two rows are done together, so that the processor works on one chain of carries while it waits for the other. For the usual exponent, 65537, it's 16 squares and one product, and a few steps to get in and out of Montgomery's form.

## Secrets

- No branch and no address depends on a secret. The table is read whole for every pick, and the last subtraction is chosen with a mask.
- There is no blinding, as in Go and ring: there is nothing in the time it takes that blinding would hide.
- The key's copies, the table and the used stack are cleared at the end.

This says how it was written, not that a laboratory has measured it.

## How it's checked

`cargo test --release --test rsa_numbers` (`tests/rsa_numbers/compare.c`) compares both operations with Mbed TLS's plain powers:

- **Private**: new keys of each size every time, with the smaller prime first and last, numbers at the edges (0, 1, n - 1, multiples of a prime), and the largest and smallest primes a key can have, where a lost carry hides. Each number of a key is damaged one bit at a time: the answer has to be refused, and nothing given out.
- **Public**: thirteen sizes, each with random numbers and those made of the largest and smallest digits, and five exponents, the largest of 64 bits. The plain C runs on ARM too.

All of it runs once more with a C compiler's checks for memory and arithmetic. `tests/signatures.rs` and `tests/rsa_sign.rs` compare the finished signatures with OpenSSL's, and `tests/signatures.rs` has Project Wycheproof's.
