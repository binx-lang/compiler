/* What modinv64_impl.h needs of secp256k1's int128.h, with the compiler's
   own 128-bit numbers. */
#ifndef BX_P256_INT128_H
#define BX_P256_INT128_H

#include <stdint.h>

typedef __int128 secp256k1_int128;

static inline void secp256k1_i128_mul(secp256k1_int128 *r, int64_t a, int64_t b) {
    *r = (__int128)a * b;
}

static inline void secp256k1_i128_accum_mul(secp256k1_int128 *r, int64_t a, int64_t b) {
    *r += (__int128)a * b;
}

static inline void secp256k1_i128_rshift(secp256k1_int128 *r, unsigned n) {
    *r >>= n;
}

static inline uint64_t secp256k1_i128_to_u64(const secp256k1_int128 *a) {
    return (uint64_t)*a;
}

static inline int64_t secp256k1_i128_to_i64(const secp256k1_int128 *a) {
    return (int64_t)*a;
}

#endif
