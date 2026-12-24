/*
  P-256 (secp256r1) for ECDSA: signing and checking, and nothing else.
  Numbers are 32 bytes, big-endian. See README.md for where it comes from.
*/
#ifndef BX_P256_H
#define BX_P256_H

#include <stdint.h>

// Signs `hash` with the private key `d` and the one-time number `k` (both
// from 1 to n - 1), in constant time. 0, or -1 when `k` gives no signature
// (never seen: about 1 in 2^256) and another is needed.
int bx_p256_sign(uint8_t r[32], uint8_t s[32], const uint8_t d[32], const uint8_t k[32], const uint8_t hash[32]);

// Whether (r, s) signs `hash` for the public key (x, y). False for a key
// that isn't on the curve and for numbers out of range.
int bx_p256_verify(const uint8_t x[32], const uint8_t y[32], const uint8_t r[32], const uint8_t s[32],
                   const uint8_t hash[32]);

#endif
