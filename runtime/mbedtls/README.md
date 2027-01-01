# mbedTLS, for BinX's TLS (HTTPS)

This folder is [Mbed TLS](https://www.trustedfirmware.org/projects/mbed-tls/) **3.6.8** (the 3.6 long-term support branch), from the official release, with two additions of BinX's:

- Source: https://github.com/Mbed-TLS/mbedtls/releases/tag/mbedtls-3.6.8
- Archive: `mbedtls-3.6.8.tar.bz2`, SHA-256 `bc54b818e87f49c0b3281dd85d24adaede0e63b4e822e3fbd49c005a38b9595b` (matches the checksum published with the release)
- License: Apache-2.0 (Mbed TLS is dual-licensed Apache-2.0 or GPL-2.0-or-later; BinX uses it under Apache-2.0). See [LICENSE](LICENSE).

**What BinX adds** is in [`binx.patch`](binx.patch), and marked `BinX` in the files. Everything else is unchanged:

- The key exchange X25519MLKEM768, which this version doesn't have: about 70 lines that only call [`../tls_hybrid.c`](../tls_hybrid.c), where the work is.
- A server's alert after its Finished message goes out with the keys that the client reads by then (one line in `library/ssl_tls13_server.c`): a client without the certificate it needs is told so, with the number that TLS 1.3 has for it (`library/ssl_tls13_generic.c`).
- A client doesn't send an IP address as the server's name (four lines in `library/ssl_client.c`).
- `mbedtls_rsa_public` and `mbedtls_rsa_numbers` ask [`../rsa`](../rsa/README.md) first, which does the usual sizes faster: a dozen lines in `library/rsa.c`.

Only what BinX builds is here: `include/` (all public headers), the private headers in `library/`, and the `library/*.c` files that contain code under BinX's configuration ([`../tls_config.h`](../tls_config.h), applied on top of the default one). Tests, programs, docs and build files are left out.

BinX compiles these files once per machine, the first time a program uses TLS, and keeps the objects in `~/.binx/cache`. Programs that don't use TLS never include any of it.

## Updating

1. Download the new 3.6.x release archive and check its SHA-256 against the one in the release notes.
2. Replace `include/`, `library/` and `LICENSE` the same way (keep the `.c` files that compile to code with `../tls_config.h`, plus `aesni.c` and `padlock.c` for x86-64).
3. Put the addition back: `git apply runtime/mbedtls/binx.patch` in the repository's folder (`tests/quantum.rs`, `tests/rsa_numbers.rs` and `tests/other_programs.rs` fail without it).
4. Update the version and checksum above, and run the TLS tests on every platform (`cargo test --release --test tls`, `ci/linux/test.sh`, `ci/linux/test.sh --amd64`).
