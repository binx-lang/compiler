// aead.h: AES-GCM and ChaCha20-Poly1305 with the processor's instructions (see README.md).
// Each answers 0 when it isn't for here (the processor hasn't what it takes, or the
// buffers overlap in an odd way): then nothing was written, and Mbed TLS does it.

#ifndef BX_AEAD_H
#define BX_AEAD_H

#include <stddef.h>
#include <stdint.h>

// A key made ready: AES's round keys, and the powers of H.
typedef struct {
    _Alignas(16) uint32_t round[60];
    uint32_t rounds, unused[3];
    uint64_t powers[16][2];
    int way;   // 0: not for here
} bx_gcm_key;

void bx_gcm_ready(bx_gcm_key *k, const unsigned char *key, unsigned bits);

// `out` has the length of `in`. Opening gives the tag that the data has: the caller compares.
int bx_gcm_seal(const bx_gcm_key *k, const unsigned char nonce[12], const unsigned char *ad, size_t ad_len,
                const unsigned char *in, size_t len, unsigned char *out, unsigned char tag[16]);
int bx_gcm_open(const bx_gcm_key *k, const unsigned char nonce[12], const unsigned char *ad, size_t ad_len,
                const unsigned char *in, size_t len, unsigned char *out, unsigned char tag[16]);

int bx_chacha_seal(const unsigned char key[32], const unsigned char nonce[12], const unsigned char *ad, size_t ad_len,
                   const unsigned char *in, size_t len, unsigned char *out, unsigned char tag[16]);
int bx_chacha_open(const unsigned char key[32], const unsigned char nonce[12], const unsigned char *ad, size_t ad_len,
                   const unsigned char *in, size_t len, unsigned char *out, unsigned char tag[16]);

// For the tests: only the first `most` ways, from the simplest on. Gives how many this
// processor has.
int bx_aead_ways(int most);

#endif
