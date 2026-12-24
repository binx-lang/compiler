/* What modinv64_impl.h needs of secp256k1's util.h: BinX's own, small. */
#ifndef BX_P256_UTIL_H
#define BX_P256_UTIL_H

#include <stdint.h>
#include <string.h>

#define SECP256K1_WIDEMUL_INT128 1
#define SECP256K1_INLINE inline
#define VERIFY_CHECK(cond) ((void)0)

static inline int secp256k1_ctz64_var(uint64_t x) {
    return __builtin_ctzll(x);
}

#endif
