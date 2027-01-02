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

// ---------------------------------------------------------------- shortest digits
//
// The shortest decimal number that reads back as x, found with whole numbers
// only: Raffaello Giulietti's Schubfach method ("The Schubfach way to render
// doubles"), as Java's Double.toString. x and the two halfway points around
// it, which bound what reads back as x, are multiplied by the power of ten
// that leaves 1 or 2 digits to choose between.

typedef unsigned __int128 u128;

// 10^(28 j), j from -11 to 11: its first 192 bits. With 5^0 to 5^27 they give
// the first 128 bits of every power a Float needs (10^-292 to 10^324), rounded
// up; tests/floats.rs writes numbers of every exponent, which takes them all.
static const uint64_t TENS[23][3] = {
    {0xe61acf033d1a45dfull, 0x6fb92487298e33bdull, 0xadd7728c20b99bd1ull}, // 10^-308
    {0xe858ad248f5c22c9ull, 0xd1b3400f8f9cff68ull, 0xf910f9f648232f14ull}, // 10^-280
    {0xea9c227723ee8bcbull, 0x465e15a979c1cadcull, 0x0a0ce827eac11f2dull}, // 10^-252
    {0xece53cec4a314ebdull, 0xa4f8bf5635246428ull, 0x4609ac5c7899ca36ull}, // 10^-224
    {0xef340a98172aace4ull, 0x86fb897116c87c34ull, 0x9c39c1da4c49278dull}, // 10^-196
    {0xf18899b1bc3f8ca1ull, 0xdc44e6c3cb279ac1ull, 0xf80f36174730ca34ull}, // 10^-168
    {0xf3e2f893dec3f126ull, 0x5a89dba3c3efccfaull, 0xd8ecb58659be9c90ull}, // 10^-140
    {0xf64335bcf065d37dull, 0x4d4617b5ff4a16d5ull, 0xaa09501d5954a559ull}, // 10^-112
    {0xf8a95fcf88747d94ull, 0x75a44c6397ce912aull, 0x33cca6c06b07b74dull}, // 10^-84
    {0xfb158592be068d2eull, 0xeed6e2f0f0d56712ull, 0xac2e4f162cfad40aull}, // 10^-56
    {0xfd87b5f28300ca0dull, 0x8bca9d6e188853fcull, 0x76dcb60081ce0fa5ull}, // 10^-28
    {0x8000000000000000ull, 0x0000000000000000ull, 0x0000000000000000ull}, // 10^0
    {0x813f3978f8940984ull, 0x4000000000000000ull, 0x0000000000000000ull}, // 10^28
    {0x82818f1281ed449full, 0xbff8f10e7a8921a4ull, 0x2000000000000000ull}, // 10^56
    {0x83c7088e1aab65dbull, 0x792667c6da79e0faull, 0x0861d3ee22d1cc53ull}, // 10^84
    {0x850fadc09923329eull, 0x03e2cf6bc604ddb0ull, 0x74a7ef0198791097ull}, // 10^112
    {0x865b86925b9bc5c2ull, 0x0b8a2392ba45a9b2ull, 0x5c6658d409fb8bf7ull}, // 10^140
    {0x87aa9aff79042286ull, 0x90fb44d2f05d0842ull, 0xfb118fc9c217a1d2ull}, // 10^168
    {0x88fcf317f22241e2ull, 0x441fece3bdf81f03ull, 0x12f274928400100dull}, // 10^196
    {0x8a5296ffe33cc92full, 0x82bd6b70d99aaa6full, 0xbc10c5c5cda97c8dull}, // 10^224
    {0x8bab8eefb6409c1aull, 0x1ad089b6c2f7548eull, 0x25c7b885ba466e37ull}, // 10^252
    {0x8d07e33455637eb2ull, 0xdb0b487b6423e1e8ull, 0x7ec63730f500b406ull}, // 10^280
    {0x8e679c2f5e44ff8full, 0x570f09eaa7ea7648ull, 0x5961db50c6d2b886ull}, // 10^308
};
static const uint64_t FIVES[28] = {
    1ull, 5ull, 25ull, 125ull, 625ull, 3125ull, 15625ull,
    78125ull, 390625ull, 1953125ull, 9765625ull, 48828125ull, 244140625ull, 1220703125ull,
    6103515625ull, 30517578125ull, 152587890625ull, 762939453125ull, 3814697265625ull, 19073486328125ull, 95367431640625ull,
    476837158203125ull, 2384185791015625ull, 11920928955078125ull, 59604644775390625ull, 298023223876953125ull, 1490116119384765625ull, 7450580596923828125ull,
};

static u128 power_of_ten(int k) {
    int j = (k + 308) / 28;
    const uint64_t *t = TENS[j];
    uint64_t five = FIVES[k + 308 - 28 * j];
    u128 low = (u128)t[2] * five;
    u128 mid = (u128)t[1] * five + (uint64_t)(low >> 64);
    u128 high = (u128)t[0] * five + (uint64_t)(mid >> 64);
    // Four words, moved up until the first bit is set.
    uint64_t w3 = (uint64_t)(high >> 64), w2 = (uint64_t)high, w1 = (uint64_t)mid, w0 = (uint64_t)low;
    if (!w3) w3 = w2, w2 = w1, w1 = w0, w0 = 0;
    int up = __builtin_clzll(w3);
    if (up) {
        w3 = w3 << up | w2 >> (64 - up);
        w2 = w2 << up | w1 >> (64 - up);
        w1 = w1 << up | w0 >> (64 - up);
        w0 <<= up;
    }
    return (((u128)w3 << 64) | w2) + ((w1 | w0) != 0);
}

// The whole part of g * c / 2^128, odd when something is left over.
static inline uint64_t scaled(u128 g, uint64_t c) {
    u128 low = (u128)(uint64_t)g * c;
    u128 high = (u128)(uint64_t)(g >> 64) * c + (uint64_t)(low >> 64);
    return (uint64_t)(high >> 64) | ((uint64_t)high > 1);
}

// |x| = digits * 10^exp, for a finite x other than 0.
static uint64_t shortest(double x, int *exp) {
    uint64_t bits = (uint64_t)B(x);
    uint64_t fraction = bits & 0xfffffffffffffull;
    int e = (int)(bits >> 52 & 0x7ff);
    uint64_t c = e ? fraction | 1ull << 52 : fraction; // x = c * 2^q
    int q = e ? e - 1075 : -1074;
    // A whole number below 2^53 has all its digits already.
    if (q <= 0 && q > -53 && !(c & ((1ull << -q) - 1))) {
        *exp = 0;
        return c >> -q;
    }
    int open = c & 1;                  // the halfway points read back as the even neighbour
    int close = fraction == 0 && e > 1; // a power of two: the number below is half as far
    int k = (q * 1262611 - (close ? 524031 : 0)) >> 22;
    int h = q + ((-k * 1741647) >> 19) + 1;
    u128 g = power_of_ten(-k);
    uint64_t below = scaled(g, (4 * c - 2 + (uint64_t)close) << h) + (uint64_t)open;
    uint64_t here = scaled(g, (4 * c) << h);
    uint64_t above = scaled(g, (4 * c + 2) << h) - (uint64_t)open;
    uint64_t s = here / 4;
    if (s >= 10) { // one digit fewer?
        uint64_t t = s / 10;
        int down = below <= 40 * t, up = 40 * t + 40 <= above;
        if (down != up) {
            *exp = k + 1;
            return t + (uint64_t)up;
        }
    }
    *exp = k;
    int down = below <= 4 * s, up = 4 * s + 4 <= above;
    if (down != up) return s + (uint64_t)up;
    // Both read back: the nearest one, and the larger of two as near (as Rust,
    // so the playground writes the same).
    return s + (here >= 4 * s + 2);
}

// How a Float is written: the shortest digits that read back as the same
// number, positional when 1e-4 <= |x| < 1e16 ("0.1", "1.0", "123.456",
// "0.0001"), otherwise scientific ("1e16", "1e-5", "1.5e-7"); "NaN",
// "inf", "-inf" for the rest. (Rust's `{:?}` rule, which the interpreter uses.)
// `out` needs 32 bytes. Returns the length.
int bx_fmt_float(char *out, double x) {
    if (isnan(x)) return (int)(memcpy(out, "NaN", 3), 3);
    if (isinf(x)) return x > 0 ? (int)(memcpy(out, "inf", 3), 3) : (int)(memcpy(out, "-inf", 4), 4);
    int n = 0;
    if (signbit(x)) out[n++] = '-';
    if (x == 0) return (int)(memcpy(out + n, "0.0", 3), n + 3);
    int last;
    uint64_t v = shortest(x, &last);
    while (v % 10 == 0) v /= 10, last++;
    char digits[24];
    int nd = bx_fmt_int(digits, (int64_t)v);
    int exp = last + nd - 1; // of the first digit
    if (exp < -4 || exp >= 16) {
        out[n++] = digits[0];
        if (nd > 1) {
            out[n++] = '.';
            memcpy(out + n, digits + 1, (size_t)(nd - 1));
            n += nd - 1;
        }
        out[n++] = 'e';
        nd = bx_fmt_int(digits, exp);
        memcpy(out + n, digits, (size_t)nd);
        n += nd;
    } else if (exp < 0) {
        memcpy(out + n, "0.0000", 6);
        n += 1 - exp;
        memcpy(out + n, digits, (size_t)nd);
        n += nd;
    } else if (nd > exp + 1) { // digits on both sides of the point
        memcpy(out + n, digits, (size_t)(exp + 1));
        n += exp + 1;
        out[n++] = '.';
        memcpy(out + n, digits + exp + 1, (size_t)(nd - exp - 1));
        n += nd - exp - 1;
    } else { // a whole number: zeros up to the point
        memcpy(out + n, digits, (size_t)nd);
        memset(out + n + nd, '0', (size_t)(exp + 1 - nd));
        n += exp + 1;
        out[n++] = '.';
        out[n++] = '0';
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

// x * y + z, rounded once. An ARM processor has an instruction for it, and so
// have Intel's since 2013; `fma` does the same in many steps on an older one.
// What LLVM compiles asks `bx_has_fma` (two_ways in src/llvm.rs).
// The bit of a Float's sign, for signs_kept there.
const uint64_t bx_sign_bit = 1ull << 63;
#if defined(__x86_64__)
uint8_t bx_has_fma;

__attribute__((constructor)) static void look_for_fma(void) {
    __builtin_cpu_init();
    bx_has_fma = __builtin_cpu_supports("fma") && __builtin_cpu_supports("avx2");
}

__attribute__((target("fma"))) static double fused(double x, double y, double z) { return __builtin_fma(x, y, z); }

int64_t bx_float_multiply_add(int64_t x, int64_t y, int64_t z) {
    return B(bx_has_fma ? fused(F(x), F(y), F(z)) : fma(F(x), F(y), F(z)));
}

int64_t bx_math_has_multiply_add(void) { return bx_has_fma; }
#else
int64_t bx_float_multiply_add(int64_t x, int64_t y, int64_t z) { return B(fma(F(x), F(y), F(z))); }

int64_t bx_math_has_multiply_add(void) { return 1; }
#endif

int64_t bx_float_is_nan(int64_t v) { return isnan(F(v)); }

// Toward zero; none when the number has no Int (NaN, infinite, too large).
void *bx_float_to_int(int64_t v) {
    double x = F(v);
    if (!(x >= -9223372036854775808.0 && x < 9223372036854775808.0)) return NULL;
    return bx_box((int64_t)x);
}

static const uint64_t TEN_TO[20] = {
    1ull, 10ull, 100ull, 1000ull, 10000ull, 100000ull, 1000000ull, 10000000ull, 100000000ull, 1000000000ull,
    10000000000ull, 100000000000ull, 1000000000000ull, 10000000000000ull, 100000000000000ull,
    1000000000000000ull, 10000000000000000ull, 100000000000000000ull, 1000000000000000000ull,
    10000000000000000000ull,
};

// The same as printf's "%.*f", for the numbers whose digits fit in 64 bits:
// |x| * 10^p, exact in 128 bits, then rounded. 0 when it's another number.
static int fixed_digits(char out[48], double x, int p) {
    uint64_t bits = (uint64_t)B(x);
    int e = (int)(bits >> 52 & 0x7ff);
    int down = 1075 - e; // |x| = c / 2^down
    if (p > 19 || e == 0 || down < 1 || down > 120) return 0;
    u128 all = (u128)((bits & 0xfffffffffffffull) | 1ull << 52) * TEN_TO[p];
    u128 whole = all >> down, left = all - (whole << down), half = (u128)1 << (down - 1);
    if (whole >> 62) return 0;
    uint64_t v = (uint64_t)whole + (left > half || (left == half && (whole & 1)));
    int n = 0;
    if (signbit(x)) out[n++] = '-';
    char digits[24];
    int nd = bx_fmt_int(digits, (int64_t)v);
    if (nd <= p) { // "0.05"
        out[n++] = '0';
        out[n++] = '.';
        memset(out + n, '0', (size_t)(p - nd));
        n += p - nd;
        memcpy(out + n, digits, (size_t)nd);
        return n + nd;
    }
    memcpy(out + n, digits, (size_t)(nd - p));
    n += nd - p;
    if (p) {
        out[n++] = '.';
        memcpy(out + n, digits + nd - p, (size_t)p);
        n += p;
    }
    return n;
}

// `digits` places after the point, rounded (ties to even on the exact value).
BxStr *bx_float_fixed(int64_t v, int64_t digits) {
    double x = F(v);
    if (!isfinite(x)) return bx_float_to_str(v);
    int p = digits < 0 ? 0 : digits > 30 ? 30 : (int)digits;
    char quick[48];
    int q = fixed_digits(quick, x, p);
    if (q) return bx_str_from(quick, q);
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

// Most numbers people write: at most 19 digits that make a whole number up to
// 2^53, times or over a power of ten up to 10^22. Both are exact Floats, so one
// operation gives the nearest one. 0 when it's another number.
static int parse_exact(const char *p, int64_t n, double *out) {
    static const double TEN[23] = {1e0,  1e1,  1e2,  1e3,  1e4,  1e5,  1e6,  1e7,  1e8,  1e9,  1e10, 1e11,
                                   1e12, 1e13, 1e14, 1e15, 1e16, 1e17, 1e18, 1e19, 1e20, 1e21, 1e22};
    int64_t i = 0;
    int64_t digits = 0;
    int neg = p[0] == '-', exp = 0;
    if (p[0] == '-' || p[0] == '+') i++;
    uint64_t v = 0;
    for (; i < n && p[i] >= '0' && p[i] <= '9'; i++, digits++) v = v * 10 + (uint64_t)(p[i] - '0');
    if (i < n && p[i] == '.') {
        int64_t point = ++i;
        for (; i < n && p[i] >= '0' && p[i] <= '9'; i++, digits++) v = v * 10 + (uint64_t)(p[i] - '0');
        exp = (int)(point - i);
    }
    if (digits > 19 || v > 1ull << 53) return 0; // (before `exp` is looked at)
    if (i < n) { // e, a sign, digits
        int down = p[++i] == '-', e = 0;
        if (p[i] == '-' || p[i] == '+') i++;
        if (n - i > 4) return 0;
        for (; i < n; i++) e = e * 10 + (p[i] - '0');
        exp += down ? -e : e;
    }
    if (exp < -22 || exp > 22) return 0;
    double x = exp < 0 ? (double)v / TEN[-exp] : (double)v * TEN[exp];
    *out = neg ? -x : x;
    return 1;
}

// The number p[0..n) (already checked by bx_float_syntax), correctly rounded.
// 0 if it is too large for a Float.
int bx_float_parse(const char *p, int64_t n, double *out) {
    if (parse_exact(p, n, out)) return 1;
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
// A "signalling" NaN comes in as the ordinary one: `min` and `max` ignore that
// one on every processor, and ARM's instruction gives NaN for the other.
int64_t bx_math_float_from_bits(int64_t bits) {
    return isnan(F(bits)) ? bits | (int64_t)1 << 51 : bits;
}

// The bits of an Int. Compute functions have them as instructions instead
// (src/llvm.rs, BIT_EXTERNS).
int64_t bx_math_mul_high(int64_t a, int64_t b) {
    return (int64_t)((__int128)a * b >> 64);
}
int64_t bx_math_umul_high(int64_t a, int64_t b) {
    return (int64_t)((u128)(uint64_t)a * (uint64_t)b >> 64);
}
int64_t bx_math_clz(int64_t n) { return n ? __builtin_clzll((uint64_t)n) : 64; }
int64_t bx_math_ctz(int64_t n) { return n ? __builtin_ctzll((uint64_t)n) : 64; }
int64_t bx_math_ones(int64_t n) { return __builtin_popcountll((uint64_t)n); }
int64_t bx_math_rotl(int64_t n, int64_t by) {
    uint64_t u = (uint64_t)n;
    return (int64_t)(u << (by & 63) | u >> (-by & 63));
}
int64_t bx_math_rotl32(int64_t n, int64_t by) {
    uint32_t u = (uint32_t)n;
    return (int64_t)(uint32_t)(u << (by & 31) | u >> (-by & 31));
}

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
