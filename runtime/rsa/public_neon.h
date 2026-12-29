// public_neon.h: x^e mod n with the 128-bit registers of an ARM processor (see README.md).
// A part of rsa_public.c. Numbers are limbs of 28 bits, so a 64-bit column has room for 256
// products, and carries can wait.

#include <arm_neon.h>

#define BITS 28
#define LOW ((1u << BITS) - 1)
#define LIMBS 148   // for 4096 bits: a multiple of 4, with room above the number

typedef struct {
    _Alignas(16) uint32_t n[LIMBS];
    unsigned __int128 inv;   // -1/n mod 2^128
    int limbs;
} Neon;

/* t[j] += x[0] * b[j] + x[1] * b[j-1] + x[2] * b[j-2] + x[3] * b[j-3], for `limbs` columns
   and the three after them. */
static inline __attribute__((always_inline)) void four_rows(uint64_t *t, uint32x4_t x, const uint32_t *b, int limbs) {
    uint32x4_t before = vdupq_n_u32(0);
    for (int j = 0; j < limbs; j += 4) {
        const uint32x4_t b0 = vld1q_u32(b + j);
        const uint32x4_t b1 = vextq_u32(before, b0, 3), b2 = vextq_u32(before, b0, 2), b3 = vextq_u32(before, b0, 1);
        uint64x2_t u = vld1q_u64(t + j), w = vld1q_u64(t + j + 2);
        u = vmlal_laneq_u32(u, vget_low_u32(b0), x, 0);
        w = vmlal_high_laneq_u32(w, b0, x, 0);
        u = vmlal_laneq_u32(u, vget_low_u32(b1), x, 1);
        w = vmlal_high_laneq_u32(w, b1, x, 1);
        u = vmlal_laneq_u32(u, vget_low_u32(b2), x, 2);
        w = vmlal_high_laneq_u32(w, b2, x, 2);
        u = vmlal_laneq_u32(u, vget_low_u32(b3), x, 3);
        w = vmlal_high_laneq_u32(w, b3, x, 3);
        vst1q_u64(t + j, u);
        vst1q_u64(t + j + 2, w);
        before = b0;
    }
    const uint32x4_t none = vdupq_n_u32(0);
    const uint32x4_t b1 = vextq_u32(before, none, 3), b2 = vextq_u32(before, none, 2), b3 = vextq_u32(before, none, 1);
    uint64x2_t u = vld1q_u64(t + limbs), w = vld1q_u64(t + limbs + 2);
    u = vmlal_laneq_u32(u, vget_low_u32(b1), x, 1);
    u = vmlal_laneq_u32(u, vget_low_u32(b2), x, 2);
    u = vmlal_laneq_u32(u, vget_low_u32(b3), x, 3);
    w = vmlal_high_laneq_u32(w, b3, x, 3);
    vst1q_u64(t + limbs, u);
    vst1q_u64(t + limbs + 2, w);
}

// The products of a[i..i+4) with themselves and, twice, with all that comes after.
static inline __attribute__((always_inline)) void square_rows(uint64_t *t, const uint32_t *a, int i, int limbs) {
    const uint64_t x0 = a[i], x1 = a[i + 1], x2 = a[i + 2], x3 = a[i + 3];
    uint64_t *u = t + 2 * i;
    u[0] += x0 * x0;
    u[1] += 2 * x0 * x1;
    u[2] += 2 * x0 * x2 + x1 * x1;
    u[3] += 2 * (x0 * x3 + x1 * x2);
    u[4] += 2 * x1 * x3 + x2 * x2;
    u[5] += 2 * x2 * x3;
    u[6] += x3 * x3;
    if (i + 4 < limbs) four_rows(u + 4, vshlq_n_u32(vld1q_u32(a + i), 1), a + i + 4, limbs - i - 4);
}

/* A multiple of n that makes the four lowest columns a multiple of 2^112; then only their
   carry is needed. */
static inline __attribute__((always_inline)) void reduce_rows(uint64_t *t, const Neon *m) {
    const uint64_t t1 = t[1] + (t[0] >> BITS), t2 = t[2] + (t1 >> BITS), t3 = t[3] + (t2 >> BITS);
    const uint64_t low = (t[0] & LOW) | (t1 & LOW) << 28 | t2 << 56, high = (t2 & LOW) >> 8 | (t3 & LOW) << 20;
    const unsigned __int128 q = ((unsigned __int128)high << 64 | low) * m->inv;
    const uint64_t q0 = (uint64_t)q, q1 = (uint64_t)(q >> 56);
    uint32x4_t x = vcombine_u32(vcreate_u32((q0 & LOW) | (q0 >> 28 & LOW) << 32), vcreate_u32((q1 & LOW) | (q1 >> 28 & LOW) << 32));
    four_rows(t, x, m->n, m->limbs);
    uint64_t c = t[0] >> BITS;
    c = (t[1] + c) >> BITS;
    c = (t[2] + c) >> BITS;
    t[4] += (t[3] + c) >> BITS;
}

// One round of carries, for the columns that would get more than 256 products.
static void relieve(uint64_t *t, int columns) {
    uint64x2_t before = vdupq_n_u64(0);
    for (int j = 0; j < columns; j += 2) {
        const uint64x2_t x = vld1q_u64(t + j);
        vst1q_u64(t + j, vsraq_n_u64(vandq_u64(x, vdupq_n_u64(LOW)), vextq_u64(before, x, 1), BITS));
        before = x;
    }
}

// Two rounds of carries: every limb ends below 2^28 + 2^9.
static void settle(uint32_t *r, const uint64_t *t, int limbs) {
    const uint64x2_t low = vdupq_n_u64(LOW);
    uint64x2_t before = vdupq_n_u64(0), then = before;
    for (int j = 0; j < limbs; j += 4) {
        const uint64x2_t t0 = vld1q_u64(t + j), t1 = vld1q_u64(t + j + 2);
        const uint64x2_t x0 = vsraq_n_u64(vandq_u64(t0, low), vextq_u64(before, t0, 1), BITS);
        const uint64x2_t x1 = vsraq_n_u64(vandq_u64(t1, low), vextq_u64(t0, t1, 1), BITS);
        const uint64x2_t y0 = vsraq_n_u64(vandq_u64(x0, low), vextq_u64(then, x0, 1), BITS);
        const uint64x2_t y1 = vsraq_n_u64(vandq_u64(x1, low), vextq_u64(x0, x1, 1), BITS);
        vst1q_u32(r + j, vuzp1q_u32(vreinterpretq_u32_u64(y0), vreinterpretq_u32_u64(y1)));
        before = t1;
        then = x1;
    }
}

/* r = a * b / 2^(28 * limbs) mod n, a little above n at most. A square when b is a. Block i
   of the reduction needs the columns below i + 4 only, which the product has finished then:
   in turns, one works while the other waits for its numbers. */
static void multiply(uint32_t *r, const uint32_t *a, const uint32_t *b, const Neon *m) {
    _Alignas(16) uint64_t t[2 * LIMBS + 8];
    const int limbs = m->limbs;
    memset(t, 0, (size_t)(2 * limbs + 8) * 8);
    for (int i = 0; i < limbs; i += 4) {
        if (a == b) square_rows(t, a, i, limbs);
        else four_rows(t + i, vld1q_u32(a + i), b, limbs);
        reduce_rows(t + i, m);
        if (i == limbs / 2 / 4 * 4 && limbs > 120) relieve(t + i + 4, 2 * limbs + 4 - i);
    }
    settle(r, t + limbs, limbs);
}

static void to_limbs(uint32_t *r, const uint64_t *w, int words, int limbs) {
    for (int j = 0; j < limbs; j++) {
        const int at = j * BITS / 64, by = j * BITS % 64;
        uint64_t x = at < words ? w[at] >> by : 0;
        if (by > 64 - BITS && at + 1 < words) x |= w[at + 1] << (64 - by);
        r[j] = (uint32_t)x & LOW;
    }
}

static void from_limbs(uint64_t *w, const uint32_t *a, int words, int limbs) {
    memset(w, 0, (size_t)(words + 1) * 8);
    unsigned __int128 held = 0;
    int bits = 0, at = 0;
    for (int j = 0; j < limbs && at <= words; j++) {
        held += (unsigned __int128)a[j] << bits;
        bits += BITS;
        if (bits >= 64) {
            w[at++] = (uint64_t)held;
            held >>= 64;
            bits -= 64;
        }
    }
    if (at <= words) w[at] = (uint64_t)held;
}

// y = y * 2^32 mod n, for a y below n: a digit of the division that is never too large, and
// at most three too small.
static void shift32(uint64_t *y, const uint64_t *n, int words) {
    const uint64_t q = y[words - 1] / ((n[words - 1] >> 32) + 1);
    uint64_t carry = 0, borrow = 0, before = 0;
    for (int i = 0; i < words; i++) {
        const unsigned __int128 p = (unsigned __int128)q * n[i] + carry;
        const uint64_t x = y[i] << 32 | before >> 32;
        before = y[i];
        carry = (uint64_t)(p >> 64);
        const unsigned __int128 d = (unsigned __int128)x - (uint64_t)p - borrow;
        y[i] = (uint64_t)d;
        borrow = (uint64_t)(d >> 64) & 1;
    }
    uint64_t top = (before >> 32) - carry - borrow;
    while (top || !is_below(y, n, words)) top -= minus(y, n, words);
}

// r = c^e mod n, all of `words` words, n odd with its highest bit set, c below n, e odd.
static void power(uint64_t *r, const uint64_t *c, uint64_t e, const uint64_t *n, int words) {
    Neon m;
    _Alignas(16) uint32_t x[LIMBS], y[LIMBS], plain[LIMBS];
    const int limbs = m.limbs = (words * 64 / BITS + 4) / 4 * 4;
    to_limbs(m.n, n, words, limbs);
    const unsigned __int128 n0 = (unsigned __int128)n[1] << 64 | n[0];
    m.inv = n0;
    for (int i = 0; i < 6; i++) m.inv *= 2 - n0 * m.inv;   // 1/n: 3 bits, then twice as many each time
    m.inv = 0 - m.inv;

    // R is 2^(28 * limbs). R * 2^k squared is R * 2^(2k): from an odd k (times 32) to R * R.
    int k = BITS * limbs, squares = 0;
    while (k % 64 == 0 || k > 300) k /= 2, squares++;
    uint64_t w[MOST + 1];
    for (int i = 0; i < words; i++) w[i] = ~n[i];
    w[0] += 1;   // 2^(64 * words) - n; n is odd, so nothing is carried
    int left = BITS * limbs + k - 64 * words;
    for (; left >= 32; left -= 32) shift32(w, n, words);
    for (; left > 0; left--) {
        const uint64_t top = w[words - 1] >> 63;
        for (int j = words - 1; j > 0; j--) w[j] = w[j] << 1 | w[j - 1] >> 63;
        w[0] <<= 1;
        if (top || !is_below(w, n, words)) minus(w, n, words);
    }
    to_limbs(y, w, words, limbs);
    for (int i = 0; i < squares; i++) multiply(y, y, y, &m);
    to_limbs(plain, c, words, limbs);
    multiply(x, plain, y, &m);

    // The last multiplication is by c as it came, so it also takes R out again.
    memcpy(y, x, sizeof y);
    for (int bit = 62 - __builtin_clzll(e); bit > 0; bit--) {
        multiply(y, y, y, &m);
        if (e >> bit & 1) multiply(y, y, x, &m);
    }
    multiply(y, y, y, &m);
    multiply(y, y, plain, &m);
    from_limbs(w, y, words, limbs);
    while (w[words] || !is_below(w, n, words)) w[words] -= minus(w, n, words);
    memcpy(r, w, (size_t)words * 8);
}
