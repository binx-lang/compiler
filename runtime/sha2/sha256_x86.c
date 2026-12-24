/*
  SHA-256's inner step on Intel and AMD, with the processor's own SHA
  instructions when it has them (2016 and later for most), asked once as the
  program runs. mbedTLS has this for ARM only; it calls this file for each
  block of 64 bytes (MBEDTLS_SHA256_PROCESS_ALT in tls_config.h).
  tests/sha2.rs compares both ways.
*/
#include "mbedtls/build_info.h"

#if defined(__x86_64__)

#include "mbedtls/sha256.h"

#include <cpuid.h>
#include <immintrin.h>
#include <stdatomic.h>
#include <stdint.h>
#include <string.h>

static const uint32_t K[64] __attribute__((aligned(16))) = {
    0x428A2F98, 0x71374491, 0xB5C0FBCF, 0xE9B5DBA5, 0x3956C25B, 0x59F111F1, 0x923F82A4, 0xAB1C5ED5,
    0xD807AA98, 0x12835B01, 0x243185BE, 0x550C7DC3, 0x72BE5D74, 0x80DEB1FE, 0x9BDC06A7, 0xC19BF174,
    0xE49B69C1, 0xEFBE4786, 0x0FC19DC6, 0x240CA1CC, 0x2DE92C6F, 0x4A7484AA, 0x5CB0A9DC, 0x76F988DA,
    0x983E5152, 0xA831C66D, 0xB00327C8, 0xBF597FC7, 0xC6E00BF3, 0xD5A79147, 0x06CA6351, 0x14292967,
    0x27B70A85, 0x2E1B2138, 0x4D2C6DFC, 0x53380D13, 0x650A7354, 0x766A0ABB, 0x81C2C92E, 0x92722C85,
    0xA2BFE8A1, 0xA81A664B, 0xC24B8B70, 0xC76C51A3, 0xD192E819, 0xD6990624, 0xF40E3585, 0x106AA070,
    0x19A4C116, 0x1E376C08, 0x2748774C, 0x34B0BCB5, 0x391C0CB3, 0x4ED8AA4A, 0x5B9CCA4F, 0x682E6FF3,
    0x748F82EE, 0x78A5636F, 0x84C87814, 0x8CC70208, 0x90BEFFFA, 0xA4506CEB, 0xBEF9A3F7, 0xC67178F2,
};

static inline uint32_t rotr(uint32_t x, int n) { return x >> n | x << (32 - n); }

// Any processor (FIPS 180-4, 6.2.2).
static void block_plain(uint32_t state[8], const unsigned char *data) {
    uint32_t w[64], s[8];
    for (int i = 0; i < 16; i++) {
        memcpy(&w[i], data + 4 * i, 4);
        w[i] = __builtin_bswap32(w[i]);
    }
    for (int i = 16; i < 64; i++) {
        uint32_t a = w[i - 15], b = w[i - 2];
        w[i] = w[i - 16] + w[i - 7] + (rotr(a, 7) ^ rotr(a, 18) ^ a >> 3) + (rotr(b, 17) ^ rotr(b, 19) ^ b >> 10);
    }
    memcpy(s, state, sizeof s);
    for (int i = 0; i < 64; i++) {
        // The eight letters turn instead of moving: a is s[-i mod 8].
#define L(k) s[(unsigned)((k) - i) & 7]
        uint32_t e = L(4), a = L(0);
        uint32_t t = L(7) + (rotr(e, 6) ^ rotr(e, 11) ^ rotr(e, 25)) + ((e & L(5)) ^ (~e & L(6))) + K[i] + w[i];
        L(3) += t;
        L(7) = t + (rotr(a, 2) ^ rotr(a, 13) ^ rotr(a, 22)) + ((a & L(1)) ^ (a & L(2)) ^ (L(1) & L(2)));
#undef L
    }
    for (int i = 0; i < 8; i++) state[i] += s[i];
}

__attribute__((target("sha,sse4.1,ssse3"))) static void block_sha(uint32_t state[8], const unsigned char *data) {
    const __m128i swap = _mm_set_epi64x(0x0c0d0e0f08090a0bLL, 0x0405060700010203LL);

    // The instructions want the state as ABEF and CDGH.
    __m128i t = _mm_shuffle_epi32(_mm_loadu_si128((const __m128i *)state), 0xB1);
    __m128i s1 = _mm_shuffle_epi32(_mm_loadu_si128((const __m128i *)(state + 4)), 0x1B);
    __m128i s0 = _mm_alignr_epi8(t, s1, 8);
    s1 = _mm_blend_epi16(s1, t, 0xF0);
    const __m128i was0 = s0, was1 = s1;

    __m128i m[4]; // the last 16 words of the schedule
    for (int i = 0; i < 16; i++) {
        __m128i *now = &m[i & 3];
        if (i < 4) {
            *now = _mm_shuffle_epi8(_mm_loadu_si128((const __m128i *)(data + 16 * i)), swap);
        } else {
            __m128i before = m[(i + 3) & 3];
            __m128i sum = _mm_add_epi32(_mm_sha256msg1_epu32(*now, m[(i + 1) & 3]), _mm_alignr_epi8(before, m[(i + 2) & 3], 4));
            *now = _mm_sha256msg2_epu32(sum, before);
        }
        __m128i k = _mm_add_epi32(*now, _mm_load_si128((const __m128i *)(K + 4 * i)));
        s1 = _mm_sha256rnds2_epu32(s1, s0, k);
        s0 = _mm_sha256rnds2_epu32(s0, s1, _mm_shuffle_epi32(k, 0x0E));
    }

    t = _mm_shuffle_epi32(_mm_add_epi32(s0, was0), 0x1B);
    s1 = _mm_shuffle_epi32(_mm_add_epi32(s1, was1), 0xB1);
    _mm_storeu_si128((__m128i *)state, _mm_blend_epi16(t, s1, 0xF0));
    _mm_storeu_si128((__m128i *)(state + 4), _mm_alignr_epi8(s1, t, 8));
}

static int has_sha(void) {
    static _Atomic int known; // 0 not asked, 1 no, 2 yes
    int k = atomic_load_explicit(&known, memory_order_relaxed);
    if (!k) {
        unsigned a, b, c, d;
        int simd = __get_cpuid(1, &a, &b, &c, &d) && (c & bit_SSSE3) && (c & bit_SSE4_1);
        k = simd && __get_cpuid_count(7, 0, &a, &b, &c, &d) && (b >> 29 & 1) ? 2 : 1;
        atomic_store_explicit(&known, k, memory_order_relaxed);
    }
    return k == 2;
}

int mbedtls_internal_sha256_process(mbedtls_sha256_context *ctx, const unsigned char data[64]) {
    if (has_sha()) block_sha(ctx->MBEDTLS_PRIVATE(state), data);
    else block_plain(ctx->MBEDTLS_PRIVATE(state), data);
    return 0;
}

#else
typedef int bx_only_for_x86_64;
#endif
