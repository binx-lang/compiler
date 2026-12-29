// RSA with a private key of 2048, 3072 or 4096 bits, both of its primes at once in the two
// lanes of NEON registers (see README.md). BinX's own.
//
// Mbed TLS asks here first (mbedtls_rsa_private, see ../mbedtls/binx.patch), and does it
// itself when the answer is 0: another size, another processor, or a check that failed.

#include <stdint.h>
#include <stdlib.h>
#include <string.h>

#define MBEDTLS_ALLOW_PRIVATE_ACCESS
#include "mbedtls/platform_util.h"
#include "mbedtls/rsa.h"

int bx_rsa_private(const mbedtls_rsa_context *rsa, const unsigned char *in, unsigned char *out);

#if defined(__aarch64__) && defined(__ARM_NEON) && defined(MBEDTLS_HAVE_INT64)
#include <arm_neon.h>

#define PAD 6           // zeros before and after, for the corners of a block of four rows
#define MASK ((1u << B) - 1)
#define ALONE static __attribute__((noinline))   // clang makes much slower code of these when it joins them
#ifdef __clang__
#define UNROLL _Pragma("clang loop unroll(full)")
#else
#define UNROLL _Pragma("GCC unroll 80")   // 15% faster
#endif
#define LIMB(x, j) ((x)->v[PAD + (j)])
#define FOUR(name, a, i) const uint32x2_t name[4] = {vld1_u32(LIMB(a, i)), vld1_u32(LIMB(a, (i) + 1)), vld1_u32(LIMB(a, (i) + 2)), vld1_u32(LIMB(a, (i) + 3))}

typedef uint64x2_t Wide;
// clang makes two instructions of vmlal_high_u32 here, an ext and an umlal.
static inline __attribute__((always_inline)) Wide high(Wide t, uint32x4_t a, uint32x4_t b) {
    __asm__("umlal2 %0.2d, %1.4s, %2.4s" : "+w"(t) : "w"(a), "w"(b));
    return t;
}

// r = w mod n for w below 2n, of `words` words and one more, without a branch.
static void below(uint64_t *r, const uint64_t *w, const uint64_t *n, int words) {
    uint64_t d[33], borrow = 0;
    for (int i = 0; i < words; i++) { unsigned __int128 x = (unsigned __int128)w[i] - n[i] - borrow; d[i] = (uint64_t)x; borrow = (uint64_t)(x >> 64) & 1; }
    uint64_t keep = 0 - (((w[words] ^ borrow) & borrow) & 1);
    __asm__("" : "+r"(keep));   // or a compiler could make a branch of it, on a secret
    for (int i = 0; i < words; i++) r[i] = (w[i] & keep) | (d[i] & ~keep);
}
// w = 2w mod n
static void twice(uint64_t *w, const uint64_t *n, int words) {
    uint64_t x[33], over = 0;
    for (int i = 0; i < words; i++) { x[i] = w[i] << 1 | over; over = w[i] >> 63; }
    x[words] = over;
    below(w, x, n, words);
}

// A number of Mbed TLS's in `words` words, 0 when it doesn't fit.
static int words_of(uint64_t *w, int words, const mbedtls_mpi *x) {
    if (x->s < 0) return 0;
    for (size_t i = 0; i < x->n; i++) {
        if (i < (size_t)words) w[i] = x->p[i];
        else if (x->p[i] != 0) return 0;
    }
    return 1;
}
static int is_less(const uint64_t *a, const uint64_t *b, int words) {
    uint64_t borrow = 0;
    for (int i = 0; i < words; i++) borrow = (uint64_t)(((unsigned __int128)a[i] - b[i] - borrow) >> 64) & 1;
    return (int)borrow;
}
static int is_product(const uint64_t *n, const uint64_t *p, const uint64_t *q, int words) {
    uint64_t x[64] = {0}, wrong = 0;
    for (int i = 0; i < words; i++) {
        unsigned __int128 a = 0;
        for (int j = 0; j < words; j++) {
            a += (unsigned __int128)p[i] * q[j] + x[i + j];
            x[i + j] = (uint64_t)a;
            a >>= 64;
        }
        x[i + words] = (uint64_t)a;
    }
    for (int i = 0; i < 2 * words; i++) wrong |= x[i] ^ n[i];
    return wrong == 0;
}

// Overwrites the stack that the functions below have used: their working copies are secret.
ALONE void wipe_stack(void) {
    unsigned char used[6 * 1024];
    mbedtls_platform_zeroize(used, sizeof used);
}

#define WORDS 16
#define L 36
#define B 29
#define DOUBLE 281      // R = 2^1044 = (2^261)^4
#define SQUARE 2
#define CROWDED 1
#define NAME(x) x##_2048
#include "two_lanes.h"

#define WORDS 24
#define L 56
#define B 28
#define DOUBLE 81       // R = 2^1568 = (2^49)^32
#define SQUARE 5
#define CROWDED 0
#define NAME(x) x##_3072
#include "two_lanes.h"

#define WORDS 32
#define L 76
#define B 28
#define DOUBLE 213      // R = 2^2128 = (2^133)^16
#define SQUARE 4
#define CROWDED 0
#define NAME(x) x##_4096
#include "two_lanes.h"

int bx_rsa_private(const mbedtls_rsa_context *rsa, const unsigned char *in, unsigned char *out) {
    switch (rsa->len) {
    case 256: return whole_2048(rsa, in, out);
    case 384: return whole_3072(rsa, in, out);
    case 512: return whole_4096(rsa, in, out);
    default: return 0;
    }
}

#else
int bx_rsa_private(const mbedtls_rsa_context *rsa, const unsigned char *in, unsigned char *out) {
    (void)rsa; (void)in; (void)out;
    return 0;
}
#endif
