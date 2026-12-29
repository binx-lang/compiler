// x25519.h: X25519 (RFC 7748) with s2n-bignum's assembler (see README.md).

#ifndef BX_X25519_H
#define BX_X25519_H

#include <stdint.h>

// `key` may be any 32 bytes: the bits that RFC 7748 fixes are set on the way.
void bx_x25519_public(uint8_t out[32], const uint8_t key[32]);

// False when the result is all zeros, which only a public key made for that gives.
int bx_x25519_shared(uint8_t out[32], const uint8_t key[32], const uint8_t other[32]);

// For the tests: 1 takes away the way of newer processors. Gives how many there are.
int bx_x25519_ways(int most);

#endif
