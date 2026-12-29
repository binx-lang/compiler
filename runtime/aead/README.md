# AES-GCM and ChaCha20-Poly1305

What HTTPS encrypts everything with, and `crypto.aes256_gcm_seal` and its companions, using the processor's own instructions.

## The files

| File | What it is |
|---|---|
| `boringssl/*.S` | The assembler, unchanged, from [BoringSSL](https://boringssl.googlesource.com/boringssl) (Google; Chrome and Android use it) at `f24cd3cd5e22fcfda0080cfe2da127db5b26e8d3`: the generated files of `gen/bcm` and `gen/crypto`. Apache License 2.0 (`LICENSE-boringssl`). |
| `include/openssl/*.h` | What those files include, unchanged, except `prefix_symbols_internal_S.h`: BoringSSL's own place for giving its functions another name. It puts `bx_` before each, so that a package whose C brings a BoringSSL isn't in the way. |
| `aead.c`, `aead.h` | BinX's own part: which instructions the processor has, and what isn't a whole number of blocks. |

## Which way is used

| Processor | AES-GCM | ChaCha20-Poly1305 |
|---|---|---|
| ARM with AES and SHA-3 (every Apple one, newer servers) | 2: eight blocks at a time, with `EOR3` | 1: NEON |
| ARM with AES | 1 | 1: NEON |
| Intel and AMD with VAES and AVX2 (since about 2020) | 3: two blocks in each instruction | 2: AVX2 |
| Intel and AMD with AVX | 2 | 1: SSE 4.1, or 2 with AVX2 |
| Intel and AMD with AES | 1 | 1: SSE 4.1 |
| Others | Mbed TLS's | Mbed TLS's |

BoringSSL has one more way, with registers of 512 bits: it isn't here, because the machines that test BinX don't all have them, and nothing enters without a test.

## How it is joined

`mbedtls_gcm_crypt_and_tag` and Mbed TLS's ChaCha20-Poly1305 ask here first, for whole messages (TLS sends nothing else): the lines marked `BinX` in `runtime/mbedtls/library/gcm.c` and `chachapoly.c`, kept in `runtime/mbedtls/binx.patch`. Messages given piece by piece, and nonces that aren't 12 bytes long, stay with Mbed TLS.

## How it is checked

`tests/aead.rs`: every way that the processor has gives the bytes of Mbed TLS's own code, for each length up to 1,100 bytes and some up to 70,000, in another place and in the same one, once more with the checks for memory and arithmetic; and Google's attack vectors (Project Wycheproof) through `crypto`.

## Another version

Copy the same files of the new version over these, then run the test: it says when a function has no name with `bx_`.
