// RSA with a public key: x^e mod n for keys of 1024 to 4096 bits (see README.md), BinX's own.
// Everything here is public, so it takes the short ways: nothing has to be hidden.
//
// Mbed TLS asks here first (mbedtls_rsa_public, see ../mbedtls/binx.patch), and does it
// itself when the answer is 0: another size, or an even number.

#include <stdint.h>
#include <string.h>

#define MBEDTLS_ALLOW_PRIVATE_ACCESS
#include "mbedtls/rsa.h"

int bx_rsa_public(const mbedtls_rsa_context *rsa, const unsigned char *in, unsigned char *out);

#if defined(__SIZEOF_INT128__) && defined(MBEDTLS_HAVE_INT64)

#define MOST 64   // words of 64 bits

typedef unsigned __int128 Wide;

static int is_below(const uint64_t *a, const uint64_t *b, int words) {
    for (int i = words - 1; i >= 0; i--) {
        if (a[i] != b[i]) return a[i] < b[i];
    }
    return 0;
}

// Gives what was missing at the top.
static uint64_t minus(uint64_t *a, const uint64_t *b, int words) {
    uint64_t borrow = 0;
    for (int i = 0; i < words; i++) {
        const Wide d = (Wide)a[i] - b[i] - borrow;
        a[i] = (uint64_t)d;
        borrow = (uint64_t)(d >> 64) & 1;
    }
    return borrow;
}

// BX_RSA_PLAIN: the tests also run the other way on an ARM processor.
#if defined(__aarch64__) && defined(__ARM_NEON) && !defined(BX_RSA_PLAIN)
#include "public_neon.h"
#else

/* t += (x + y * 2^64) * a, where a has `words` words (an even number) and t two more, whose
   old values count too. `cx` is a carry for the lowest word. Gives what leaves at the top.

   Two rows at once: each has its own chain of carries, so the processor works on one while
   it waits for the other. One row at a time takes almost twice as long. */
static inline __attribute__((always_inline)) uint64_t rows(uint64_t *t, const uint64_t *a, uint64_t x, uint64_t y,
                                                           uint64_t cx, int words) {
    uint64_t cy = 0;
    Wide p = (Wide)x * a[0] + t[0] + cx, q;
    t[0] = (uint64_t)p;
    int j = 1;
    for (; j + 1 < words; j += 2) {
        p = (Wide)x * a[j] + t[j] + (uint64_t)(p >> 64);
        q = (Wide)y * a[j - 1] + (uint64_t)p + cy;
        t[j] = (uint64_t)q;
        p = (Wide)x * a[j + 1] + t[j + 1] + (uint64_t)(p >> 64);
        q = (Wide)y * a[j] + (uint64_t)p + (uint64_t)(q >> 64);
        t[j + 1] = (uint64_t)q;
        cy = (uint64_t)(q >> 64);
    }
    p = (Wide)x * a[j] + t[j] + (uint64_t)(p >> 64);
    q = (Wide)y * a[j - 1] + (uint64_t)p + cy;
    t[j] = (uint64_t)q;
    q = (Wide)y * a[j] + (uint64_t)(p >> 64) + (uint64_t)(q >> 64);
    p = (Wide)t[words] + (uint64_t)q;
    t[words] = (uint64_t)p;
    p = (Wide)t[words + 1] + (uint64_t)(q >> 64) + (uint64_t)(p >> 64);
    t[words + 1] = (uint64_t)p;
    return (uint64_t)(p >> 64);
}

// r = t / R mod n, below R but not always below n. t has 2 * words and is used up.
static void reduce(uint64_t *r, uint64_t *t, const uint64_t *n, uint64_t inv, int words) {
    uint64_t over = 0;
    for (int i = 0; i < words; i += 2) {
        // What makes the two lowest words 0.
        const uint64_t x = t[i] * inv;
        const uint64_t c = (uint64_t)(((Wide)x * n[0] + t[i]) >> 64);
        const uint64_t y = (t[i + 1] + x * n[1] + c) * inv;
        // What left at the top before belongs to the word that is the lower of the two there now.
        const Wide s = (Wide)t[i + words] + over;
        t[i + words] = (uint64_t)s;
        const Wide u = (Wide)t[i + words + 1] + (uint64_t)(s >> 64);
        t[i + words + 1] = (uint64_t)u;
        over = (uint64_t)(u >> 64) + rows(t + i, n, x, y, 0, words);
    }
    if (over) {
        uint64_t borrow = 0;
        for (int i = 0; i < words; i++) {
            const Wide d = (Wide)t[i + words] - n[i] - borrow;
            r[i] = (uint64_t)d;
            borrow = (uint64_t)(d >> 64) & 1;
        }
    } else {
        memcpy(r, t + words, (size_t)words * 8);
    }
}

static void times(uint64_t *r, const uint64_t *a, const uint64_t *b, const uint64_t *n, uint64_t inv, int words) {
    uint64_t t[2 * MOST];
    memset(t, 0, (size_t)words * 16);
    for (int i = 0; i < words; i += 2) rows(t + i, b, a[i], a[i + 1], 0, words);
    reduce(r, t, n, inv, words);
}

// Each product of two different words once, doubled, and then the squares.
static void square(uint64_t *r, const uint64_t *a, const uint64_t *n, uint64_t inv, int words) {
    uint64_t t[2 * MOST];
    memset(t, 0, (size_t)words * 16);
    for (int i = 0; i < words - 2; i += 2) {
        const Wide p = (Wide)a[i] * a[i + 1] + t[2 * i + 1];
        t[2 * i + 1] = (uint64_t)p;
        rows(t + 2 * i + 2, a + i + 2, a[i], a[i + 1], (uint64_t)(p >> 64), words - i - 2);
    }
    const Wide last = (Wide)a[words - 2] * a[words - 1] + t[2 * words - 3];
    t[2 * words - 3] = (uint64_t)last;
    t[2 * words - 2] += (uint64_t)(last >> 64);

    uint64_t high = 0, carry = 0;
    for (int i = 0; i < words; i++) {
        const Wide q = (Wide)a[i] * a[i];
        const uint64_t low = t[2 * i] << 1 | high, next = t[2 * i + 1] << 1 | t[2 * i] >> 63;
        high = t[2 * i + 1] >> 63;
        Wide s = (Wide)low + (uint64_t)q + carry;
        t[2 * i] = (uint64_t)s;
        s = (Wide)next + (uint64_t)(q >> 64) + (uint64_t)(s >> 64);
        t[2 * i + 1] = (uint64_t)s;
        carry = (uint64_t)(s >> 64);
    }
    reduce(r, t, n, inv, words);
}

// r = c^e mod n, all of `words` words, n odd with its highest bit set, c below n, e odd.
static void power(uint64_t *r, const uint64_t *c, uint64_t e, const uint64_t *n, int words) {
    uint64_t x[MOST], y[MOST], inv = n[0];
    for (int i = 0; i < 5; i++) inv *= 2 - n[0] * inv;   // 1/n mod 2^64: 3 bits, then twice as many each time
    inv = 0 - inv;

    // R = 2^(64 words) mod n is R - n. Doubled `words` times and squared 6 times it's R * 2^(64 words): R * R.
    for (int i = 0; i < words; i++) y[i] = ~n[i];
    y[0] += 1;   // n is odd, so nothing is carried
    for (int i = 0; i < words; i++) {
        const uint64_t top = y[words - 1] >> 63;
        for (int j = words - 1; j > 0; j--) y[j] = y[j] << 1 | y[j - 1] >> 63;
        y[0] <<= 1;
        if (top || !is_below(y, n, words)) minus(y, n, words);
    }
    for (int i = 0; i < 6; i++) square(y, y, n, inv, words);
    times(x, c, y, n, inv, words);

    // The last multiplication is by c as it came, so it also takes the number out again.
    memcpy(y, x, (size_t)words * 8);
    for (int bit = 62 - __builtin_clzll(e); bit > 0; bit--) {
        square(y, y, n, inv, words);
        if (e >> bit & 1) times(y, y, x, n, inv, words);
    }
    square(y, y, n, inv, words);
    times(y, y, c, n, inv, words);

    while (!is_below(y, n, words)) minus(y, n, words);
    memcpy(r, y, (size_t)words * 8);
}
#endif

int bx_rsa_public(const mbedtls_rsa_context *rsa, const unsigned char *in, unsigned char *out) {
    const int words = (int)(rsa->len / 8);
    if (rsa->len % 32 != 0 || words < 16 || words > MOST) return 0;
    if (rsa->N.s < 0 || rsa->E.s < 0 || rsa->N.n < (size_t)words || rsa->E.n < 1) return 0;
    for (size_t i = (size_t)words; i < rsa->N.n; i++) {
        if (rsa->N.p[i] != 0) return 0;
    }
    for (size_t i = 1; i < rsa->E.n; i++) {
        if (rsa->E.p[i] != 0) return 0;
    }
    const uint64_t *n = rsa->N.p, e = rsa->E.p[0];
    if (!(n[0] & 1) || !(n[words - 1] >> 63) || e < 3 || !(e & 1)) return 0;

    uint64_t c[MOST], y[MOST];
    for (int i = 0; i < words; i++) {
        uint64_t w;
        memcpy(&w, in + 8 * (words - 1 - i), 8);
        c[i] = __builtin_bswap64(w);
    }
    if (!is_below(c, n, words)) return 0;
    power(y, c, e, n, words);
    for (int i = 0; i < words; i++) {
        const uint64_t w = __builtin_bswap64(y[i]);
        memcpy(out + 8 * (words - 1 - i), &w, 8);
    }
    return 1;
}

#else
int bx_rsa_public(const mbedtls_rsa_context *rsa, const unsigned char *in, unsigned char *out) {
    (void)rsa; (void)in; (void)out;
    return 0;
}
#endif
