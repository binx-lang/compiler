// BinX runtime: Float (64-bit IEEE 754 numbers).
//
// A Float travels in general registers as its bit pattern, like an Int, so
// every function here takes and returns int64_t bits; the conversions are
// free (`fmov`). The interpreter (src/interp.rs) follows the same rules, and
// tests check both print every Float identically.

#include "bx.h"
#include <math.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

static inline double F(int64_t b) {
    double d;
    memcpy(&d, &b, 8);
    return d;
}

static inline int64_t B(double d) {
    int64_t b;
    memcpy(&b, &d, 8);
    return b;
}

// Is x exactly halfway between `sci` (nd significant digits) and the next
// candidate away from zero, and does that candidate read back as x?
static int round_away_ok(double x, const char *sci, int nd) {
    // Cheap filter: in a tie, the next three digits print as "500".
    char more[48];
    snprintf(more, sizeof more, "%.*e", nd + 2, x);
    const char *e = strchr(more, 'e');
    if (!e || memcmp(e - 3, "500", 3) != 0) return 0;
    static _Thread_local char exact[800];
    snprintf(exact, sizeof exact, "%.*e", 780, x); // every digit of x: doubles have at most 767
    // exact = [-]d.dddd...e..; digit nd (0-based) must be 5 and the rest 0,
    // and printf must have kept the truncated digits (rounded down).
    const char *m = exact + (exact[0] == '-');
    char d[800];
    int n = 0;
    for (; *m && *m != 'e'; m++)
        if (*m != '.') d[n++] = *m;
    if (n <= nd || d[nd] != '5') return 0;
    for (int k = nd + 1; k < n; k++)
        if (d[k] != '0') return 0;
    const char *r = sci + (sci[0] == '-');
    for (int k = 0; k < nd; r++) {
        if (*r == '.') continue;
        if (*r != d[k++]) return 0; // printf already took the candidate away from zero
    }
    // The candidate one unit up in the last digit, read back. In a tie
    // printf kept the even digit, so the last digit is at most 8 and goes
    // up without a carry.
    char up[40];
    int i = 0, neg = sci[0] == '-';
    char digs[20];
    int ndig = 0;
    const char *q = sci + neg;
    for (; *q != 'e'; q++)
        if (*q != '.') digs[ndig++] = *q;
    int exp = atoi(q + 1);
    digs[ndig - 1]++;
    if (neg) up[i++] = '-';
    up[i++] = digs[0];
    up[i++] = '.';
    memcpy(up + i, digs + 1, (size_t)(ndig - 1));
    i += ndig - 1;
    snprintf(up + i, sizeof up - (size_t)i, "e%d", exp);
    return strtod(up, NULL) == x;
}

// `sci`, x in 16 digits, doesn't read back as x: does the next text of 16
// digits, away from zero? Then it's `sci` from now on. Only for a power of
// two: the numbers after it are twice as far apart as those before, so the
// nearest text, on the near side, can miss while one farther away doesn't
// (2^-24 is 5.960464477539063e-8, and ...062 is another number).
static int next_text(double x, char *sci, size_t size) {
    int e;
    if (frexp(fabs(x), &e) != 0.5) return 0;
    int64_t digits = 0;
    const char *q = sci + (sci[0] == '-');
    for (; *q != 'e'; q++)
        if (*q != '.') digits = digits * 10 + (*q - '0');
    char up[40], text[24];
    // (Never 9999999999999999: no power of two is written so.)
    snprintf(text, sizeof text, "%lld", (long long)digits + 1);
    snprintf(up, sizeof up, "%s%c.%s%s", x < 0 ? "-" : "", text[0], text + 1, q);
    if (strtod(up, NULL) != x) return 0;
    snprintf(sci, size, "%s", up);
    return 1;
}

// How a Float is written: the shortest digits that read back as the same
// number, positional when 1e-4 <= |x| < 1e16 ("0.1", "1.0", "123.456",
// "0.0001"), otherwise scientific ("1e16", "1e-5", "1.5e-7"); "NaN",
// "inf", "-inf" for the rest. (Rust's `{:?}` rule, which the interpreter uses.)
// `out` needs 32 bytes. Returns the length.
int bx_fmt_float(char *out, double x) {
    if (isnan(x)) return (int)(memcpy(out, "NaN", 3), 3);
    if (isinf(x)) return x > 0 ? (int)(memcpy(out, "inf", 3), 3) : (int)(memcpy(out, "-inf", 4), 4);
    // Shortest round-trip digits: the first precision whose correctly rounded
    // text reads back exactly.
    char sci[40];
    for (int p = 0; p < 17; p++) {
        snprintf(sci, sizeof sci, "%.*e", p, x);
        if (strtod(sci, NULL) == x) break;
        if (p == 15 && next_text(x, sci, sizeof sci)) break;
    }
    // sci = [-]d[.ddd]e[+-]XX
    char digits[20];
    int nd = 0, i = 0, neg = 0;
    if (sci[i] == '-') neg = 1, i++;
    for (; sci[i] != 'e'; i++)
        if (sci[i] != '.') digits[nd++] = sci[i];
    int exp = atoi(sci + i + 1);
    // printf rounds an exact tie to the even digit; when x lies exactly
    // halfway between two shortest candidates, take the one farther from
    // zero if it also reads back as x (the choice Rust makes, so the
    // playground prints the same text).
    // (printf kept the even digit, at most 8: no carry.)
    if (round_away_ok(x, sci, nd)) digits[nd - 1]++;
    while (nd > 1 && digits[nd - 1] == '0') nd--;
    int n = 0;
    if (neg) out[n++] = '-';
    if (exp < -4 || exp >= 16) {
        out[n++] = digits[0];
        if (nd > 1) {
            out[n++] = '.';
            memcpy(out + n, digits + 1, (size_t)(nd - 1));
            n += nd - 1;
        }
        n += snprintf(out + n, 8, "e%d", exp);
    } else if (exp < 0) {
        out[n++] = '0';
        out[n++] = '.';
        for (int z = 0; z < -exp - 1; z++) out[n++] = '0';
        memcpy(out + n, digits, (size_t)nd);
        n += nd;
    } else {
        // exp+1 digits before the point (padded with zeros), the rest after.
        for (int k = 0; k <= exp; k++) out[n++] = k < nd ? digits[k] : '0';
        out[n++] = '.';
        if (nd > exp + 1) {
            memcpy(out + n, digits + exp + 1, (size_t)(nd - exp - 1));
            n += nd - exp - 1;
        } else {
            out[n++] = '0';
        }
    }
    return n;
}

BxStr *bx_float_to_str(int64_t v) {
    char buf[32];
    return bx_str_from(buf, bx_fmt_float(buf, F(v)));
}

int64_t bx_int_to_float(int64_t v) { return B((double)v); }

int64_t bx_float_abs(int64_t v) { return B(fabs(F(v))); }
int64_t bx_float_sqrt(int64_t v) { return B(sqrt(F(v))); }
int64_t bx_float_floor(int64_t v) { return B(floor(F(v))); }
int64_t bx_float_ceil(int64_t v) { return B(ceil(F(v))); }
int64_t bx_float_round(int64_t v) { return B(round(F(v))); }
int64_t bx_float_trunc(int64_t v) { return B(trunc(F(v))); }
int64_t bx_float_min(int64_t a, int64_t b) { return B(fmin(F(a), F(b))); }
int64_t bx_float_max(int64_t a, int64_t b) { return B(fmax(F(a), F(b))); }
int64_t bx_float_is_nan(int64_t v) { return isnan(F(v)); }

// Toward zero; none when the number has no Int (NaN, infinite, too large).
void *bx_float_to_int(int64_t v) {
    double x = F(v);
    if (!(x >= -9223372036854775808.0 && x < 9223372036854775808.0)) return NULL;
    return bx_box((int64_t)x);
}

// `digits` places after the point, rounded (ties to even on the exact value).
BxStr *bx_float_fixed(int64_t v, int64_t digits) {
    double x = F(v);
    if (!isfinite(x)) return bx_float_to_str(v);
    int p = digits < 0 ? 0 : digits > 30 ? 30 : (int)digits;
    int n = snprintf(NULL, 0, "%.*f", p, x);
    char local[64], *buf = n < (int)sizeof local ? local : malloc((size_t)n + 1);
    if (!buf) bx_fatal("out of memory");
    snprintf(buf, (size_t)n + 1, "%.*f", p, x);
    BxStr *s = bx_str_from(buf, n);
    if (buf != local) free(buf);
    return s;
}

// Is p[0..n) a decimal number: [+-]digits[.digits][(e|E)[+-]digits], with
// digits on at least one side of the point? (No "inf", "nan" or hex: the
// same text is accepted everywhere BinX reads numbers.)
int bx_float_syntax(const char *p, int64_t n) {
    int64_t i = 0, before = 0, after = 0;
    if (i < n && (p[i] == '+' || p[i] == '-')) i++;
    while (i < n && p[i] >= '0' && p[i] <= '9') i++, before++;
    if (i < n && p[i] == '.') {
        i++;
        while (i < n && p[i] >= '0' && p[i] <= '9') i++, after++;
    }
    if (!before && !after) return 0;
    if (i < n && (p[i] == 'e' || p[i] == 'E')) {
        i++;
        if (i < n && (p[i] == '+' || p[i] == '-')) i++;
        int64_t e = 0;
        while (i < n && p[i] >= '0' && p[i] <= '9') i++, e++;
        if (!e) return 0;
    }
    return i == n;
}

// The number p[0..n) (already checked by bx_float_syntax), correctly rounded.
// 0 if it is too large for a Float.
int bx_float_parse(const char *p, int64_t n, double *out) {
    char local[128], *buf = n < (int64_t)sizeof local ? local : malloc((size_t)n + 1);
    if (!buf) bx_fatal("out of memory");
    memcpy(buf, p, (size_t)n);
    buf[n] = 0;
    double x = strtod(buf, NULL);
    if (buf != local) free(buf);
    if (isinf(x)) return 0;
    *out = x;
    return 1;
}

// "  3.25 " -> 3.25; none if the text (spaces trimmed) isn't a number.
void *bx_str_to_float(const BxStr *s) {
    int64_t i = 0, n = s->len;
    while (i < n && (s->data[i] == ' ' || (s->data[i] >= '\t' && s->data[i] <= '\r'))) i++;
    while (n > i && (s->data[n - 1] == ' ' || (s->data[n - 1] >= '\t' && s->data[n - 1] <= '\r'))) n--;
    double x;
    if (!bx_float_syntax(s->data + i, n - i) || !bx_float_parse(s->data + i, n - i, &x)) return NULL;
    return bx_box(B(x));
}

// ---------------------------------------------------------------- math module
// std/math.bx. The LLVM back end calls the C functions directly instead
// (src/llvm.rs, MATH_EXTERNS): keep the two lists in step.
int64_t bx_math_sin(int64_t x) { return B(sin(F(x))); }
int64_t bx_math_cos(int64_t x) { return B(cos(F(x))); }
int64_t bx_math_tan(int64_t x) { return B(tan(F(x))); }
int64_t bx_math_asin(int64_t x) { return B(asin(F(x))); }
int64_t bx_math_acos(int64_t x) { return B(acos(F(x))); }
int64_t bx_math_atan(int64_t x) { return B(atan(F(x))); }
int64_t bx_math_atan2(int64_t y, int64_t x) { return B(atan2(F(y), F(x))); }
int64_t bx_math_exp(int64_t x) { return B(exp(F(x))); }
int64_t bx_math_ln(int64_t x) { return B(log(F(x))); }
int64_t bx_math_log10(int64_t x) { return B(log10(F(x))); }
int64_t bx_math_log2(int64_t x) { return B(log2(F(x))); }
int64_t bx_math_pow(int64_t x, int64_t y) { return B(pow(F(x), F(y))); }

// A Float already travels as its 64 bits: both ways are the same bits.
int64_t bx_math_float_bits(int64_t x) { return x; }
int64_t bx_math_float_from_bits(int64_t bits) { return bits; }

int64_t bx_math_float32_bits(int64_t x) {
    float f = (float)F(x);
    uint32_t u;
    memcpy(&u, &f, sizeof u);
    return (int64_t)u;
}

int64_t bx_math_float32_from_bits(int64_t bits) {
    uint32_t u = (uint32_t)bits;
    float f;
    memcpy(&f, &u, sizeof f);
    return B((double)f);
}
