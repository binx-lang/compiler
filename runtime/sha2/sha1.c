/*
  SHA-1's inner step, with the processor's own instructions when it has them,
  asked once as the program runs: every Apple Silicon and most ARM servers,
  and Intel and AMD since about 2016. mbedTLS has plain code only; it calls
  this file for each block of 64 bytes (MBEDTLS_SHA1_PROCESS_ALT in
  tls_config.h). tests/sha2.rs compares both ways.

  SHA-1 is broken as a signature. What still asks for it: the codes of a
  phone (TOTP), WebSocket's greeting, MySQL's older passwords, old webhooks.
*/
#include "mbedtls/build_info.h"

#include "mbedtls/sha1.h"

#include <stdint.h>
#include <string.h>

static inline uint32_t turn(uint32_t x, int n) { return x << n | x >> (32 - n); }

// Any processor (FIPS 180-4, 6.1.2).
static void sha1_plain(uint32_t state[5], const unsigned char *data) {
    uint32_t w[80], a = state[0], b = state[1], c = state[2], d = state[3], e = state[4];
    for (int i = 0; i < 16; i++) {
        memcpy(&w[i], data + 4 * i, 4);
        w[i] = __builtin_bswap32(w[i]);
    }
    for (int i = 16; i < 80; i++) w[i] = turn(w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16], 1);
    for (int i = 0; i < 80; i++) {
        uint32_t f = i < 20 ? (d ^ (b & (c ^ d))) + 0x5A827999
                   : i < 40 ? (b ^ c ^ d) + 0x6ED9EBA1
                   : i < 60 ? ((b & c) | (d & (b | c))) + 0x8F1BBCDC
                            : (b ^ c ^ d) + 0xCA62C1D6;
        uint32_t t = turn(a, 5) + f + e + w[i];
        e = d;
        d = c;
        c = turn(b, 30);
        b = a;
        a = t;
    }
    state[0] += a;
    state[1] += b;
    state[2] += c;
    state[3] += d;
    state[4] += e;
}

#if defined(__aarch64__)

#include <arm_neon.h>
#if defined(__linux__)
#include <sys/auxv.h>
#endif

__attribute__((target("sha2"))) static void sha1_own(uint32_t state[5], const unsigned char *data) {
    static const uint32_t K[4] = {0x5A827999, 0x6ED9EBA1, 0x8F1BBCDC, 0xCA62C1D6};
    uint32x4_t abcd = vld1q_u32(state), w[4]; // w: the last 16 words of the schedule
    uint32_t e = state[4];

    // Four rounds at a time. (Written out by the compiler: choosing the kind
    // of round as it runs takes as long as the rounds.)
#pragma clang loop unroll(full)
    for (int i = 0; i < 20; i++) {
        uint32x4_t *now = &w[i & 3];
        if (i < 4) *now = vreinterpretq_u32_u8(vrev32q_u8(vld1q_u8(data + 16 * i)));
        else *now = vsha1su1q_u32(vsha1su0q_u32(*now, w[(i + 1) & 3], w[(i + 2) & 3]), w[(i + 3) & 3]);
        uint32x4_t t = vaddq_u32(*now, vdupq_n_u32(K[i / 5]));
        uint32_t next = vsha1h_u32(vgetq_lane_u32(abcd, 0));
        abcd = i < 5                ? vsha1cq_u32(abcd, e, t)
             : i >= 10 && i < 15    ? vsha1mq_u32(abcd, e, t)
                                    : vsha1pq_u32(abcd, e, t);
        e = next;
    }
    vst1q_u32(state, vaddq_u32(abcd, vld1q_u32(state)));
    state[4] += e;
}

static int has_sha1(void) {
#if defined(__APPLE__)
    return 1;
#elif defined(__linux__)
    return (getauxval(AT_HWCAP) >> 5 & 1) != 0; // HWCAP_SHA1; a table in memory, not a call to the system
#else
    return 0;
#endif
}

#elif defined(__x86_64__)

#include <cpuid.h>
#include <immintrin.h>
#include <stdatomic.h>

__attribute__((target("sha,sse4.1,ssse3"))) static void sha1_own(uint32_t state[5], const unsigned char *data) {
    const __m128i swap = _mm_set_epi64x(0x0001020304050607LL, 0x08090a0b0c0d0e0fLL);

    // The instructions want the letters from A down, and E alone at the top.
    const __m128i was = _mm_shuffle_epi32(_mm_loadu_si128((const __m128i *)state), 0x1B);
    __m128i abcd = was, before = was, e = _mm_set_epi32((int)state[4], 0, 0, 0), w[4];

    // Four rounds at a time. (Written out by the compiler: choosing the kind
    // of round as it runs takes as long as the rounds.)
#pragma clang loop unroll(full)
    for (int i = 0; i < 20; i++) {
        __m128i *now = &w[i & 3];
        if (i < 4) *now = _mm_shuffle_epi8(_mm_loadu_si128((const __m128i *)(data + 16 * i)), swap);
        else *now = _mm_sha1msg2_epu32(_mm_xor_si128(_mm_sha1msg1_epu32(*now, w[(i + 1) & 3]), w[(i + 2) & 3]), w[(i + 3) & 3]);
        __m128i t = i ? _mm_sha1nexte_epu32(before, *now) : _mm_add_epi32(e, *now);
        before = abcd;
        // (The kind of round is part of the instruction: a constant.)
        abcd = i < 5    ? _mm_sha1rnds4_epu32(abcd, t, 0)
             : i < 10   ? _mm_sha1rnds4_epu32(abcd, t, 1)
             : i < 15   ? _mm_sha1rnds4_epu32(abcd, t, 2)
                        : _mm_sha1rnds4_epu32(abcd, t, 3);
    }
    e = _mm_sha1nexte_epu32(before, e);
    _mm_storeu_si128((__m128i *)state, _mm_shuffle_epi32(_mm_add_epi32(abcd, was), 0x1B));
    state[4] = (uint32_t)_mm_extract_epi32(e, 3);
}

static int has_sha1(void) {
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

#else

static void sha1_own(uint32_t state[5], const unsigned char *data) { sha1_plain(state, data); }
static int has_sha1(void) { return 0; }

#endif

int mbedtls_internal_sha1_process(mbedtls_sha1_context *ctx, const unsigned char data[64]) {
    if (has_sha1()) sha1_own(ctx->MBEDTLS_PRIVATE(state), data);
    else sha1_plain(ctx->MBEDTLS_PRIVATE(state), data);
    return 0;
}
