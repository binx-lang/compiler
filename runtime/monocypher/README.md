# Monocypher

Monocypher 4.0.3 (https://monocypher.org), unchanged: `monocypher.c`,
`monocypher.h` and the optional Ed25519 files `monocypher-ed25519.c` and
`monocypher-ed25519.h` from the release `monocypher-4.0.3.tar.gz`
(SHA-512 40904ada5c7ee4f7741733e38b69a30a4b0561cbffba5ffe7c2dce16136d5402
51ec0d9056ff606510d3b5b708fb8a40db7e0870d4a0b2dc17ba2bfb880f8965, as
published on monocypher.org).

BinX uses it for Ed25519 signatures only (`crypto.ed25519_*`), which
Mbed TLS doesn't have. Like Mbed TLS, it's compiled only into programs that
use cryptography. Licence: CC0-1.0 or BSD-2-Clause, see LICENCE.md.
