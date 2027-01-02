// BinX runtime: Decimal, exact base-10 numbers for money and business.
//
// A Decimal is coefficient × 10^-scale: a whole number of at most 38 digits
// (|c| < 10^38) and a scale (decimal places) from 0 to 38. Values are
// immutable. Everyday values live inside the reference word itself, with
// nothing allocated:
//
//   word = c << 7 | scale << 1 | 1      (|c| < 2^56: about 16 digits)
//
// Bigger ones are heap objects, reference counted like strings:
//
//   Decimal { rc, desc, scale @16, lo @24, hi @32 }   (c = hi:lo, two's complement)
//
// Objects are 16-byte aligned, so bit 0 tells the two apart; bx_retain,
// bx_release and bx_deep_copy leave inline words alone. Every function here
// takes both forms, and results are inline whenever they fit.
//
// + - * are exact. / is exact when the quotient ends within 38 significant
// digits; otherwise it keeps 38 significant digits, rounded half to even.
// A result that needs more than 38 digits (or 38 decimal places) is an
// error, never silently shortened: the functions return NULL and the
// compiled code stops the program at the line that did it. The interpreter
// (src/decimal.rs) implements the same rules; tests compare both with exact
// rational arithmetic.

#include "bx.h"
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

typedef __int128 i128;
typedef unsigned __int128 u128;

typedef struct {
    BxHdr h;
    int64_t scale;
    uint64_t lo;
    int64_t hi;
} BxDec;

static const BxDesc DEC_DESC = {K_DEC, 0, 0}; // results; literals have none (see bx.h)

// 10^0 .. 10^38, and FITS[k] = (10^38 - 1) / 10^k: the largest magnitude
// that can be scaled up by 10^k and still fit (a 128-bit division is slow,
// so it is done once here).
static u128 POW10[39], FITS[39];

// Filled before main runs, so no thread ever sees half a table.
__attribute__((constructor)) static void fill_pow10(void) {
    u128 p = 1;
    for (int i = 0; i <= 38; i++, p *= 10) POW10[i] = p;
    for (int i = 0; i <= 38; i++) FITS[i] = (POW10[38] - 1) / POW10[i];
}

static inline void init_pow10(void) {}

#define LIMIT POW10[38] // |coefficient| must stay below 10^38

#define INLINE_MAX ((int64_t)1 << 56) // inline coefficients: |c| < 2^56

static inline int is_inline(const void *d) { return (int)((uintptr_t)d & 1); }
static inline int64_t inline_coef(const void *d) { return (int64_t)(uintptr_t)d >> 7; }

static inline i128 coef(const void *p) {
    if (is_inline(p)) return inline_coef(p);
    const BxDec *d = p;
    return (i128)(((u128)(uint64_t)d->hi << 64) | d->lo);
}

static inline int64_t scale_of(const void *p) {
    return is_inline(p) ? (int64_t)(((uintptr_t)p >> 1) & 63) : ((const BxDec *)p)->scale;
}

static void *mk(i128 c, int64_t scale) {
    if (c > -INLINE_MAX && c < INLINE_MAX) return (void *)(((uint64_t)(int64_t)c << 7) | ((uint64_t)scale << 1) | 1);
    BxDec *d = bx_alloc(sizeof(BxDec));
    d->h.rc = 1;
    d->h.desc = &DEC_DESC;
    d->scale = scale;
    d->lo = (uint64_t)(u128)c;
    d->hi = (int64_t)((u128)c >> 64);
    return d;
}

static inline u128 mag(i128 c) { return c < 0 ? (u128)0 - (u128)c : (u128)c; }
static inline i128 with_sign(u128 m, int neg) { return neg ? -(i128)m : (i128)m; }

// ---------------------------------------------------------------- 256-bit helpers

typedef struct {
    u128 hi, lo;
} u256;

static u256 mul128(u128 a, u128 b) {
    uint64_t a0 = (uint64_t)a, a1 = (uint64_t)(a >> 64), b0 = (uint64_t)b, b1 = (uint64_t)(b >> 64);
    u128 p00 = (u128)a0 * b0, p01 = (u128)a0 * b1, p10 = (u128)a1 * b0, p11 = (u128)a1 * b1;
    u128 mid = (p00 >> 64) + (uint64_t)p01 + (uint64_t)p10;
    u256 r;
    r.lo = (mid << 64) | (uint64_t)p00;
    r.hi = p11 + (p01 >> 64) + (p10 >> 64) + (mid >> 64);
    return r;
}

static int cmp256(u256 a, u256 b) {
    if (a.hi != b.hi) return a.hi < b.hi ? -1 : 1;
    if (a.lo != b.lo) return a.lo < b.lo ? -1 : 1;
    return 0;
}

static u256 sub256(u256 a, u256 b) {
    u256 r;
    r.lo = a.lo - b.lo;
    r.hi = a.hi - b.hi - (a.lo < b.lo);
    return r;
}

// a / 10 and a % 10.
static u256 divmod10(u256 a, unsigned *rem) {
    uint64_t limb[4] = {(uint64_t)(a.hi >> 64), (uint64_t)a.hi, (uint64_t)(a.lo >> 64), (uint64_t)a.lo};
    u128 r = 0;
    for (int i = 0; i < 4; i++) {
        u128 cur = (r << 64) | limb[i];
        limb[i] = (uint64_t)(cur / 10);
        r = cur % 10;
    }
    *rem = (unsigned)r;
    u256 q = {((u128)limb[0] << 64) | limb[1], ((u128)limb[2] << 64) | limb[3]};
    return q;
}

// ---------------------------------------------------------------- arithmetic

// a and b with a common scale (the larger); 0 if that needs more than 38 digits.
static int align(const BxDec *a, const BxDec *b, i128 *ca, i128 *cb, int64_t *scale) {
    init_pow10();
    int64_t s = scale_of(a) > scale_of(b) ? scale_of(a) : scale_of(b);
    i128 x = coef(a), y = coef(b);
    if (mag(x) > FITS[s - scale_of(a)] || mag(y) > FITS[s - scale_of(b)]) return 0;
    *ca = x * (i128)POW10[s - scale_of(a)];
    *cb = y * (i128)POW10[s - scale_of(b)];
    *scale = s;
    return 1;
}

// a + b, or a - b, when one of them needs more than 38 digits at the common
// scale: the result may still fit (1 - 0.333...3 does). In 256 bits; NULL when
// it doesn't.
static void *wide_sum(const BxDec *a, const BxDec *b, int minus) {
    int64_t s = scale_of(a) > scale_of(b) ? scale_of(a) : scale_of(b);
    i128 x = coef(a), y = coef(b);
    int nx = x < 0, ny = (y < 0) != minus;
    if (nx == ny) return NULL; // further from zero than the one that doesn't fit
    u256 mx = mul128(mag(x), POW10[s - scale_of(a)]), my = mul128(mag(y), POW10[s - scale_of(b)]);
    int c = cmp256(mx, my);
    u256 r = c >= 0 ? sub256(mx, my) : sub256(my, mx);
    if (r.hi || r.lo >= LIMIT) return NULL;
    return mk(with_sign(r.lo, c >= 0 ? nx : ny), s);
}

void *bx_dec_add(const BxDec *a, const BxDec *b) {
    if (is_inline(a) & is_inline(b) && ((uintptr_t)a & 127) == ((uintptr_t)b & 127)) // same scale
        return mk((i128)inline_coef(a) + inline_coef(b), scale_of(a));
    i128 x, y;
    int64_t s;
    if (!align(a, b, &x, &y, &s)) return wide_sum(a, b, 0);
    i128 r = x + y; // |x|, |y| < 10^38: no i128 overflow (< 2 * 10^38 < 2^127)
    if (mag(r) >= LIMIT) return NULL;
    return mk(r, s);
}

void *bx_dec_sub(const BxDec *a, const BxDec *b) {
    if (is_inline(a) & is_inline(b) && ((uintptr_t)a & 127) == ((uintptr_t)b & 127))
        return mk((i128)inline_coef(a) - inline_coef(b), scale_of(a));
    i128 x, y;
    int64_t s;
    if (!align(a, b, &x, &y, &s)) return wide_sum(a, b, 1);
    i128 r = x - y;
    if (mag(r) >= LIMIT) return NULL;
    return mk(r, s);
}

void *bx_dec_mul(const BxDec *a, const BxDec *b) {
    if (is_inline(a) & is_inline(b)) {
        int64_t s = scale_of(a) + scale_of(b);
        if (s <= 38) return mk((i128)inline_coef(a) * inline_coef(b), s); // |c| < 2^112 < 10^38
    }
    init_pow10();
    i128 x = coef(a), y = coef(b);
    int neg = (x < 0) != (y < 0);
    u256 p = mul128(mag(x), mag(y));
    int64_t s = scale_of(a) + scale_of(b);
    u256 limit = {0, LIMIT};
    // Drop trailing zeros only while the result doesn't fit: exact, no digits lost.
    while ((cmp256(p, limit) >= 0 || s > 38) && s > 0) {
        unsigned r;
        u256 q = divmod10(p, &r);
        if (r) break;
        p = q;
        s--;
    }
    if (cmp256(p, limit) >= 0 || s > 38) return NULL;
    if (p.lo == 0) neg = 0;
    return mk(with_sign(p.lo, neg), s);
}

// Number of decimal digits of m (0 for 0).
static int ndigits(u128 m) {
    init_pow10();
    int n = 0;
    while (n < 39 && m >= POW10[n]) n++;
    return n;
}

// Division: NULL if the result needs 38+ digits before the point, and
// DIV_ZERO for a zero divisor: a word no Decimal can be, since inline ones
// are odd (0 itself is the word 1) and heap ones are aligned. codegen.rs
// compares with it too.
#define DIV_ZERO ((void *)2)
void *bx_dec_div(const BxDec *a, const BxDec *b) {
    init_pow10();
    i128 x = coef(a), y = coef(b);
    if (y == 0) return DIV_ZERO;
    int neg = (x < 0) != (y < 0);
    u128 A = mag(x), B = mag(y);
    u128 q = A / B, r = A % B;
    int64_t s = scale_of(a) - scale_of(b);
    if (q >= LIMIT) return NULL;
    // Next digits: while the scale is negative (they are whole-number
    // digits), or there is a remainder and room for more digits.
    while (s < 0 || (r != 0 && ndigits(q) < 38 && s < 38)) {
        // Another digit would make 39. (Only while s < 0: otherwise q has
        // fewer than 38 digits, so it is at most 10^37 - 1.)
        if (q > (LIMIT - 1) / 10) return NULL;
        // d = floor(10r / B), r = 10r - dB, in 256 bits (10r can exceed 2^128).
        u256 r10 = mul128(r, 10), dB;
        unsigned d = 9;
        for (;; d--) {
            dB = mul128(B, d);
            if (cmp256(dB, r10) <= 0) break;
        }
        r = sub256(r10, dB).lo;
        q = q * 10 + d;
        s++;
    }
    if (r != 0) {
        // Round half to even on the remainder: compare 2r with B.
        u256 r2 = mul128(r, 2), bb = {0, B};
        int c = cmp256(r2, bb);
        if (c > 0 || (c == 0 && (q & 1))) {
            q++;
            // 99..9 + 1 would need a / b within half a unit of a power of
            // ten in its 38th digit without being exact: more precision
            // than a and b hold with 38 digits (a search of 2 million
            // divisions found none). Kept as a safety net.
            if (q >= LIMIT) { // can't happen: see above
                if (s == 0) return NULL;
                q /= 10;
                s--;
            }
        }
    }
    if (q == 0) neg = 0;
    return mk(with_sign(q, neg), s);
}

// -1, 0 or 1. Scales may differ: 1.50 == 1.5.
int64_t bx_dec_cmp(const BxDec *a, const BxDec *b) {
    if (is_inline(a) & is_inline(b) && ((uintptr_t)a & 127) == ((uintptr_t)b & 127)) {
        int64_t x = inline_coef(a), y = inline_coef(b);
        return (x > y) - (x < y);
    }
    init_pow10();
    i128 x = coef(a), y = coef(b);
    if ((x < 0) != (y < 0)) return x < 0 ? -1 : 1;
    int64_t s = scale_of(a) > scale_of(b) ? scale_of(a) : scale_of(b);
    u256 mx = mul128(mag(x), POW10[s - scale_of(a)]), my = mul128(mag(y), POW10[s - scale_of(b)]);
    int c = cmp256(mx, my);
    return x < 0 ? -c : c;
}

void *bx_dec_neg(const BxDec *a) { return mk(-coef(a), scale_of(a)); }
void *bx_dec_abs(const BxDec *a) { return mk((i128)mag(coef(a)), scale_of(a)); }

// ---------------------------------------------------------------- rounding

enum { R_HALF_UP, R_HALF_EVEN, R_DOWN, R_FLOOR, R_CEIL };

// `places` decimals (0 to 38, clamped). Fewer: rounded by `mode`; more:
// padded with zeros, so `round(2)` always gives exactly 2 decimals. NULL
// if the padded number needs 38+ digits.
static void *round_to(const BxDec *a, int64_t places, int mode) {
    init_pow10();
    if (places < 0) places = 0;
    if (places > 38) places = 38;
    i128 x = coef(a);
    if (places >= scale_of(a)) {
        if (mag(x) > FITS[places - scale_of(a)]) return NULL;
        return mk(x * (i128)POW10[places - scale_of(a)], places);
    }
    u128 f = POW10[scale_of(a) - places], m = mag(x), q, r;
    if (m >> 64 == 0 && f >> 64 == 0) { // the usual case: 64-bit division
        q = (uint64_t)m / (uint64_t)f;
        r = (uint64_t)m % (uint64_t)f;
    } else {
        q = m / f;
        r = m % f;
    }
    int neg = x < 0;
    if (r) {
        int up;
        switch (mode) {
        case R_HALF_UP: up = r * 2 >= f; break;
        case R_HALF_EVEN: up = r * 2 > f || (r * 2 == f && (q & 1)); break;
        case R_DOWN: up = 0; break;
        case R_FLOOR: up = neg; break;
        default: up = !neg; break; // R_CEIL
        }
        if (up) q++; // q < 10^38 / f + 1: no overflow
    }
    if (q == 0) neg = 0;
    return mk(with_sign(q, neg), places);
}

// Methods: NULL when the result doesn't fit; the compiled code stops the
// program at the line that called it, as for `+`.
static void *rounded(const BxDec *a, int64_t p, int mode) { return round_to(a, p, mode); }
void *bx_dec_round(const BxDec *a, int64_t p) { return rounded(a, p, R_HALF_UP); }
void *bx_dec_round_even(const BxDec *a, int64_t p) { return rounded(a, p, R_HALF_EVEN); }
void *bx_dec_trunc(const BxDec *a, int64_t p) { return rounded(a, p, R_DOWN); }
void *bx_dec_floor(const BxDec *a, int64_t p) { return rounded(a, p, R_FLOOR); }
void *bx_dec_ceil(const BxDec *a, int64_t p) { return rounded(a, p, R_CEIL); }

int64_t bx_dec_places(const BxDec *a) { return scale_of(a); }

// ---------------------------------------------------------------- text

// "-123.4500": every decimal place shown. `out` needs 48 bytes.
int bx_dec_fmt(char *out, const void *d) {
    const BxDec *a = d;
    char digits[48];
    int n = 0;
    u128 m = mag(coef(a));
    do {
        digits[n++] = (char)('0' + (int)(m % 10));
        m /= 10;
    } while (m);
    while (n <= scale_of(a)) digits[n++] = '0'; // at least one digit before the point
    int o = 0;
    if (coef(a) < 0) out[o++] = '-';
    for (int i = n - 1; i >= 0; i--) {
        out[o++] = digits[i];
        if (i == scale_of(a) && i > 0) out[o++] = '.';
    }
    return o;
}

BxStr *bx_dec_to_str(const BxDec *a) {
    char buf[48];
    return bx_str_from(buf, bx_dec_fmt(buf, a));
}

// Parses [+-]digits[.digits][(e|E)[+-]digits] (checked by bx_float_syntax).
// NULL if it needs more than 38 digits or 38 decimal places.
void *bx_dec_parse(const char *p, int64_t n) {
    init_pow10();
    if (!bx_float_syntax(p, n)) return NULL;
    int64_t i = 0;
    int neg = 0;
    if (p[i] == '+' || p[i] == '-') neg = p[i++] == '-';
    u128 c = 0;
    int64_t scale = 0, nd = 0;
    int frac = 0;
    for (; i < n && p[i] != 'e' && p[i] != 'E'; i++) {
        if (p[i] == '.') {
            frac = 1;
            continue;
        }
        if (c == 0 && p[i] == '0') { // leading zeros take no room
            if (frac) scale++;
            continue;
        }
        if (++nd > 38) { // zeros at the end take no room either
            while (frac && i < n && p[i] == '0') i++;
            if (!frac || (i < n && p[i] != 'e' && p[i] != 'E')) return NULL;
            break;
        }
        c = c * 10 + (u128)(p[i] - '0');
        if (frac) scale++;
    }
    int64_t exp = 0;
    if (i < n) {
        i++;
        int eneg = 0;
        if (p[i] == '+' || p[i] == '-') eneg = p[i++] == '-';
        for (; i < n; i++) {
            exp = exp * 10 + (p[i] - '0');
            if (exp > 1000) return NULL;
        }
        if (eneg) exp = -exp;
    }
    scale -= exp;
    while (scale < 0) { // 1.5e3: whole-number digits
        if (c > (LIMIT - 1) / 10) return NULL;
        c *= 10;
        scale++;
    }
    while (scale > 38 && c % 10 == 0) c /= 10, scale--;
    if (scale > 38 || c >= LIMIT) return NULL;
    return mk(with_sign(c, neg && c), scale);
}

void *bx_str_to_decimal(const BxStr *s) {
    int64_t i = 0, n = s->len;
    while (i < n && (s->data[i] == ' ' || (s->data[i] >= '\t' && s->data[i] <= '\r'))) i++;
    while (n > i && (s->data[n - 1] == ' ' || (s->data[n - 1] >= '\t' && s->data[n - 1] <= '\r'))) n--;
    return bx_dec_parse(s->data + i, n - i);
}

void *bx_int_to_decimal(int64_t v) { return mk((i128)v, 0); }

// The shortest text of the Float, read exactly; none for NaN, infinity, or
// a number that needs more than 38 digits or places (1e-40).
void *bx_float_to_decimal(int64_t bits) {
    double x;
    memcpy(&x, &bits, 8);
    char buf[32];
    int n = bx_fmt_float(buf, x);
    if (buf[0] == 'N' || buf[n - 1] == 'f') return NULL; // NaN, inf, -inf
    return bx_dec_parse(buf, n);
}

int64_t bx_dec_to_float(const BxDec *a) {
    char buf[48];
    int n = bx_dec_fmt(buf, a);
    buf[n] = 0;
    double x = strtod(buf, NULL); // correctly rounded
    int64_t b;
    memcpy(&b, &x, 8);
    return b;
}

// Toward zero; none if it doesn't fit in an Int.
void *bx_dec_to_int(const BxDec *a) {
    init_pow10();
    i128 q = coef(a) / (i128)POW10[scale_of(a)];
    if (q > INT64_MAX || q < INT64_MIN) return NULL;
    return bx_box((int64_t)q);
}

void *bx_dec_copy(const void *a) { return mk(coef(a), scale_of(a)); }

// For string interpolation and `-x`: these take the Decimal over (release it).
BxStr *bx_dec_into_str(BxDec *a) {
    BxStr *s = bx_dec_to_str(a);
    bx_release(a);
    return s;
}

void *bx_dec_neg_take(BxDec *a) {
    void *r = bx_dec_neg(a);
    bx_release(a);
    return r;
}

// ---------------------------------------------------------------- for LLVM code
//
// LLVM-compiled loops (src/llvm.rs) keep a Decimal as its coefficient and
// scale, in registers, and do the usual cases inline. These are the rest:
// each takes the values themselves, runs the function above on them, and
// writes the result to `out`. 1: done; 0: overflow (the caller stops the
// program at its line); 2: division by zero.

typedef struct {
    i128 c;
    int64_t s;
} BxDecV;

// A Decimal in heap form on the stack, so the functions above can read it.
typedef struct {
    BxDec d;
} __attribute__((aligned(16))) BxDecTmp;

static const BxDec *tmp(BxDecTmp *t, i128 c, int64_t s) {
    t->d.h.rc = -1;
    t->d.h.desc = &DEC_DESC;
    t->d.scale = s;
    t->d.lo = (uint64_t)(u128)c;
    t->d.hi = (int64_t)((u128)c >> 64);
    return &t->d;
}

static int64_t out_of(void *r, BxDecV *out) {
    if (!r) return 0;
    out->c = coef(r);
    out->s = scale_of(r);
    if (!is_inline(r)) bx_free(r);
    return 1;
}

int64_t bx_dec_sum_v(i128 a, int64_t sa, i128 b, int64_t sb, int64_t minus, BxDecV *out) {
    BxDecTmp x, y;
    const BxDec *l = tmp(&x, a, sa), *r = tmp(&y, b, sb);
    return out_of(minus ? bx_dec_sub(l, r) : bx_dec_add(l, r), out);
}

int64_t bx_dec_mul_v(i128 a, int64_t sa, i128 b, int64_t sb, BxDecV *out) {
    BxDecTmp x, y;
    return out_of(bx_dec_mul(tmp(&x, a, sa), tmp(&y, b, sb)), out);
}

int64_t bx_dec_div_v(i128 a, int64_t sa, i128 b, int64_t sb, BxDecV *out) {
    BxDecTmp x, y;
    void *r = bx_dec_div(tmp(&x, a, sa), tmp(&y, b, sb));
    if (r == DIV_ZERO) return 2;
    return out_of(r, out);
}

int64_t bx_dec_cmp_v(i128 a, int64_t sa, i128 b, int64_t sb) {
    BxDecTmp x, y;
    return bx_dec_cmp(tmp(&x, a, sa), tmp(&y, b, sb));
}

// mode: 0 half up, 1 half even, 2 down (trunc), 3 floor, 4 ceil.
int64_t bx_dec_round_v(i128 a, int64_t sa, int64_t places, int64_t mode, BxDecV *out) {
    BxDecTmp x;
    return out_of(round_to(tmp(&x, a, sa), places, (int)mode), out);
}

// The values to and from BinX's own form: an inline word or a heap object
// (owned by the caller).
void *bx_dec_pack(i128 c, int64_t s) { return mk(c, s); }
i128 bx_dec_coef_of(const void *d) { return coef(d); }
int64_t bx_dec_scale_of(const void *d) { return scale_of(d); }
