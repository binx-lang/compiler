// BinX runtime: JSON encoding.
//
// The compiler emits a shape descriptor for every type that is converted to
// JSON (see json_desc in src/codegen.rs), so encoding never looks anything up
// by name at run time: it walks the value and the descriptor together.
//
//   kind 0 Int, 1 Bool, 2 String, 7 null, 8 Float, 9 Decimal
//   kind 10 Map:      { 10, key_desc, value_desc }   (an object; Int keys as "12")
//   kind 3 type:      { 3, nfields, key0, desc0, key1, desc1, ... }
//                     key = the String `"name":` (with a leading comma after the first)
//   kind 4 List:      { 4, item_desc }
//   kind 5 optional:  { 5, inner_desc }   (reference inside; NULL = none)
//   kind 6 optional:  { 6, inner_desc }   (Int/Float/Bool in a box; NULL = none)
//   kind 15 hidden:   { 15, real_desc }    (a `#[Sensitive]` field: written as
//                     "[hidden]", except by json.encode_with_secrets; read as usual)
//   kind 16 enum:     { 16, ncases, quoted0, text0, value0, quoted1, ... }
//                     quoted = the String `"paid"`, value = the case (never freed):
//                     { -1, descriptor, text, which one it is }, from codegen.rs
//
// Kinds 2 to 7 and 16 hold references; 0, 1 and 8 are plain values.

#include "bx.h"
#include <math.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

typedef struct {
    char *p;
    int64_t len, cap;
    int reveal; // json.encode_with_secrets: `#[Sensitive]` fields as they are
    char local[512];
} Buf;

static void grow(Buf *b, int64_t need) {
    int64_t cap = b->cap * 2;
    while (cap < b->len + need) cap *= 2;
    if (b->p == b->local) {
        char *n = malloc((size_t)cap);
        if (!n) bx_fatal("out of memory");
        memcpy(n, b->local, (size_t)b->len);
        b->p = n;
    } else {
        b->p = realloc(b->p, (size_t)cap);
        if (!b->p) bx_fatal("out of memory");
    }
    b->cap = cap;
}

static inline void put(Buf *b, const char *s, int64_t n) {
    if (b->len + n > b->cap) grow(b, n);
    memcpy(b->p + b->len, s, (size_t)n);
    b->len += n;
}

static inline void putc1(Buf *b, char c) {
    if (b->len + 1 > b->cap) grow(b, 1);
    b->p[b->len++] = c;
}

static void put_int(Buf *b, int64_t v) {
    char tmp[24];
    int i = 24;
    uint64_t u = v < 0 ? 0 - (uint64_t)v : (uint64_t)v;
    do {
        tmp[--i] = (char)('0' + u % 10);
        u /= 10;
    } while (u);
    if (v < 0) tmp[--i] = '-';
    put(b, tmp + i, 24 - i);
}

static void put_str(Buf *b, const BxStr *s) {
    static const char hex[] = "0123456789abcdef";
    putc1(b, '"');
    const unsigned char *p = (const unsigned char *)s->data;
    int64_t n = s->len, run = 0;
    for (int64_t i = 0; i < n; i++) {
        unsigned char c = p[i];
        if (c >= 0x20 && c != '"' && c != '\\') continue;
        put(b, (const char *)p + run, i - run);
        run = i + 1;
        switch (c) {
        case '"': put(b, "\\\"", 2); break;
        case '\\': put(b, "\\\\", 2); break;
        case '\n': put(b, "\\n", 2); break;
        case '\r': put(b, "\\r", 2); break;
        case '\t': put(b, "\\t", 2); break;
        default: {
            char u[6] = {'\\', 'u', '0', '0', hex[c >> 4], hex[c & 15]};
            put(b, u, 6);
        }
        }
    }
    put(b, (const char *)p + run, n - run);
    putc1(b, '"');
}

// ---------------------------------------------------------------- time.Time
// A time.Time is written as ISO 8601 text in UTC, as std/time.bx's iso()
// writes it (2026-12-17T14:30:05Z, a fraction only when there is one), and
// read from the text time.parse accepts.

static int64_t time_fdiv(int64_t a, int64_t b) {
    int64_t q = a / b;
    return (a % b != 0 && ((a < 0) != (b < 0))) ? q - 1 : q;
}

static int64_t days_from_civil(int64_t y, int64_t m, int64_t d) {
    y -= m <= 2;
    int64_t era = time_fdiv(y, 400), yoe = y - era * 400;
    int64_t doy = (153 * ((m + 9) % 12) + 2) / 5 + d - 1;
    return era * 146097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719468;
}

// As std/time.bx's iso() writes it (runtime/date.c).
static void put_time(Buf *b, int64_t ns, int64_t off) {
    char buf[48];
    buf[0] = '"';
    int n = 1 + bx_date_iso(buf + 1, ns, off);
    buf[n++] = '"';
    put(b, buf, n);
}

static int num(const char *s, int at, int len, int64_t *v) {
    *v = 0;
    for (int i = at; i < at + len; i++) {
        if (s[i] < '0' || s[i] > '9') return 0;
        *v = *v * 10 + (s[i] - '0');
    }
    return 1;
}

// The text of time.parse: 2026-12-17, 2026-12-17T14:30[:05[.123]][Z|-05:00[:32]].
static int parse_time(const char *s, int n, int64_t *out, int64_t *out_off) {
    int64_t y, mo, d, h = 0, mi = 0, sec = 0, frac = 0, off = 0;
    if (n < 10 || s[4] != '-' || s[7] != '-' || !num(s, 0, 4, &y) || !num(s, 5, 2, &mo) || !num(s, 8, 2, &d)) return 0;
    static const int mdays[] = {31, 28, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31};
    int leap = (y % 4 == 0 && y % 100 != 0) || y % 400 == 0;
    if (mo < 1 || mo > 12 || d < 1 || d > mdays[mo - 1] + (mo == 2 && leap)) return 0;
    int i = 10;
    if (n > 10) {
        if ((s[10] != 'T' && s[10] != 't' && s[10] != ' ') || n < 16 || s[13] != ':') return 0;
        if (!num(s, 11, 2, &h) || !num(s, 14, 2, &mi)) return 0;
        i = 16;
        if (i < n && s[i] == ':') {
            if (n < 19 || !num(s, 17, 2, &sec)) return 0;
            i = 19;
        }
        if (h > 23 || mi > 59 || sec > 60) return 0;
        // Of a second: 14:30.5 would be half a minute, which time.parse refuses too.
        if (i == 19 && i < n && (s[i] == '.' || s[i] == ',')) {
            int w = 0;
            for (i++; i < n && s[i] >= '0' && s[i] <= '9'; i++)
                if (w < 9) { frac = frac * 10 + (s[i] - '0'); w++; }
            if (!w) return 0;
            for (; w < 9; w++) frac *= 10;
        }
        if (i < n) {
            if ((s[i] == 'Z' || s[i] == 'z') && i + 1 == n) i = n;
            else if ((s[i] == '+' || s[i] == '-') && (i + 6 == n || (i + 9 == n && s[i + 6] == ':')) && s[i + 3] == ':') {
                int64_t oh, om, os = 0;
                if (!num(s, i + 1, 2, &oh) || !num(s, i + 4, 2, &om) || oh > 23 || om > 59) return 0;
                if (i + 9 == n && (!num(s, i + 7, 2, &os) || os > 59)) return 0;
                off = ((oh * 60 + om) * 60 + os) * (s[i] == '-' ? -1 : 1);
                i = n;
            } else return 0;
        }
    }
    // Seconds fit any year; nanoseconds only 1677-09-21 to 2262-04-11.
    int64_t secs = ((days_from_civil(y, mo, d) * 24 + h) * 60 + mi) * 60 + sec - off;
    if (secs < -9223372037LL || secs > 9223372036LL) return 0;
    if (secs == -9223372037LL && frac < 145224192) return 0;
    if (secs == 9223372036LL && frac > 854775807) return 0;
    *out = secs < 0 ? (secs + 1) * 1000000000 + (frac - 1000000000) : secs * 1000000000 + frac;
    *out_off = off;
    return 1;
}

// A Map's key, always a string in JSON, and its colon.
static void put_key(Buf *b, int64_t key, const int64_t *kd) {
    if (kd[0] == 2) put_str(b, (const BxStr *)key);
    else {
        putc1(b, '"');
        put_int(b, key);
        putc1(b, '"');
    }
    putc1(b, ':');
}

// Values may be nested without end (`next: Node?`), but the C stack ends:
// below this depth, encode_deep takes over.
enum { NEST = 200 };

static void encode_deep(Buf *b, int64_t v, const int64_t *d);

static void encode(Buf *b, int64_t v, const int64_t *d, int depth) {
    if (__builtin_expect(depth > NEST, 0)) {
        encode_deep(b, v, d);
        return;
    }
    switch (d[0]) {
    case 15:
        if (b->reveal) encode(b, v, (const int64_t *)d[1], depth);
        else put(b, "\"[hidden]\"", 10);
        return;
    case 0: put_int(b, v); return;
    case 1: v ? put(b, "true", 4) : put(b, "false", 5); return;
    case 8: {
        double x;
        memcpy(&x, &v, 8);
        if (!isfinite(x)) { put(b, "null", 4); return; } // JSON has no NaN or infinity
        char buf[32];
        put(b, buf, bx_fmt_float(buf, x));
        return;
    }
    case 2: put_str(b, (const BxStr *)v); return;
    case 14: put_time(b, ((const int64_t *)v)[2], ((const int64_t *)v)[3]); return; // a time.Time
    case 16: {
        const BxStr *quoted = (const BxStr *)d[2 + 3 * ((const int64_t *)v)[3]];
        put(b, quoted->data, quoted->len);
        return;
    }
    case 9: { // exact: 19.90 stays 19.90
        char buf[48];
        put(b, buf, bx_dec_fmt(buf, (const void *)v));
        return;
    }
    case 3: {
        const int64_t *fields = (const int64_t *)v + 2;
        putc1(b, '{');
        for (int64_t i = 0; i < d[1]; i++) {
            const BxStr *key = (const BxStr *)d[2 + 2 * i];
            put(b, key->data, key->len);
            encode(b, fields[i], (const int64_t *)d[3 + 2 * i], depth + 1);
        }
        putc1(b, '}');
        return;
    }
    case 4: {
        const BxList *l = (const BxList *)v;
        putc1(b, '[');
        for (int64_t i = 0; i < l->len; i++) {
            if (i) putc1(b, ',');
            encode(b, bx_list_get(l, i), (const int64_t *)d[1], depth + 1);
        }
        putc1(b, ']');
        return;
    }
    case 10: {
        const int64_t *kd = (const int64_t *)d[1];
        int64_t pos = 0, key, val;
        putc1(b, '{');
        for (int first = 1; bx_map_next((const void *)v, &pos, &key, &val); first = 0) {
            if (!first) putc1(b, ',');
            put_key(b, key, kd);
            encode(b, val, (const int64_t *)d[2], depth + 1);
        }
        putc1(b, '}');
        return;
    }
    case 5:
        if (!v) put(b, "null", 4);
        else encode(b, v, (const int64_t *)d[1], depth);
        return;
    case 6:
        if (!v) put(b, "null", 4);
        else encode(b, ((const BxBox *)v)->v, (const int64_t *)d[1], depth);
        return;
    default: put(b, "null", 4); return;
    }
}

// A struct, list or map being written: `i` is how far it got.
typedef struct {
    const int64_t *d;
    int64_t v, i;
} Open;

// As `encode`, for any depth: the structs, lists and maps being written are
// in a list instead of being calls inside one another (a little slower).
static void encode_deep(Buf *b, int64_t v, const int64_t *d) {
    Open *open = NULL;
    int64_t n = 0, cap = 0;
    for (;;) {
        // Out of its option, if it's there.
        while (v && (d[0] == 5 || d[0] == 6 || (d[0] == 15 && b->reveal))) {
            if (d[0] == 6) v = ((const BxBox *)v)->v;
            d = (const int64_t *)d[1];
        }
        if (d[0] == 3 || d[0] == 4 || d[0] == 10) {
            if (n == cap) {
                cap = cap ? cap * 2 : 64;
                open = realloc(open, sizeof *open * (size_t)cap);
                if (!open) bx_fatal("out of memory");
            }
            open[n++] = (Open){d, v, 0};
            putc1(b, d[0] == 4 ? '[' : '{');
        } else {
            encode(b, v, d, 0);
        }
        // The next value of the innermost one; those with no more are closed.
        for (;;) {
            if (!n) {
                free(open);
                return;
            }
            Open *o = &open[n - 1];
            if (o->d[0] == 3 && o->i < o->d[1]) {
                const BxStr *key = (const BxStr *)o->d[2 + 2 * o->i];
                put(b, key->data, key->len);
                v = ((const int64_t *)o->v)[2 + o->i];
                d = (const int64_t *)o->d[3 + 2 * o->i];
                o->i++;
                break;
            }
            if (o->d[0] == 4 && o->i < ((const BxList *)o->v)->len) {
                if (o->i) putc1(b, ',');
                v = bx_list_get((const BxList *)o->v, o->i++);
                d = (const int64_t *)o->d[1];
                break;
            }
            int64_t key;
            int first = o->i == 0;
            if (o->d[0] == 10 && bx_map_next((const void *)o->v, &o->i, &key, &v)) {
                if (!first) putc1(b, ',');
                put_key(b, key, (const int64_t *)o->d[1]);
                d = (const int64_t *)o->d[2];
                break;
            }
            putc1(b, o->d[0] == 4 ? ']' : '}');
            n--;
        }
    }
}

// The JSON text of `v` (borrowed), shaped by descriptor `d`.
static BxStr *encode_value(int64_t v, const int64_t *d, int reveal) {
    Buf b;
    b.p = b.local;
    b.len = 0;
    b.cap = sizeof b.local;
    b.reveal = reveal;
    encode(&b, v, d, 0);
    BxStr *s = bx_str_from(b.p, b.len);
    if (b.p != b.local) free(b.p);
    return s;
}

// json.encode, and every value passed as `Json`: `#[Sensitive]` fields as "[hidden]".
BxStr *bx_json_encode(int64_t v, const int64_t *d) { return encode_value(v, d, 0); }

// json.encode_with_secrets: every field as it is.
BxStr *bx_json_encode_revealed(int64_t v, const int64_t *d) { return encode_value(v, d, 1); }

// ---------------------------------------------------------------- decoding
//
// json.decode: parses JSON text into a value shaped by descriptor `d` (the
// same descriptors as encoding; a type's descriptor also ends with its
// struct descriptor). Strict: the text must be exactly one JSON value of
// the right shape. Unknown object keys are ignored; a missing key gives the
// field's default value, or none for an optional without one, and is an
// error otherwise. Any error gives NULL (none) and releases whatever was
// built.

// The default values of the fields a text may leave out, made by the program
// just before the call: `table` is a count, then for each the type's
// descriptor and the field's position; `values` holds them, in the opposite
// order, 16 bytes apart (the program's stack). NULL when no field has one.
typedef struct {
    const int64_t *table, *values;
} BxDefaults;

typedef struct {
    const unsigned char *p, *end;
    int depth;
    BxDefaults defaults;
    int strict; // a name the type doesn't have is a mistake
} Rd;

enum { MAX_DEPTH = 200 };

// Whether a value of shape `d` is a reference.
static int holds_ref(const int64_t *d) {
    if (d[0] == 15) d = (const int64_t *)d[1]; // a hidden field: its real shape
    return (d[0] >= 2 && d[0] <= 7) || d[0] == 9 || d[0] == 10 || d[0] == 14 || d[0] == 16;
}

static void ws(Rd *r) {
    while (r->p < r->end && (*r->p == ' ' || *r->p == '\t' || *r->p == '\n' || *r->p == '\r')) r->p++;
}

static int lit(Rd *r, const char *w, int n) {
    if (r->end - r->p < n || memcmp(r->p, w, (size_t)n) != 0) return 0;
    r->p += n;
    return 1;
}

static int hex4(Rd *r, uint32_t *out) {
    if (r->end - r->p < 4) return 0;
    uint32_t v = 0;
    for (int i = 0; i < 4; i++) {
        unsigned char c = r->p[i];
        v <<= 4;
        if (c >= '0' && c <= '9') v |= (uint32_t)(c - '0');
        else if (c >= 'a' && c <= 'f') v |= (uint32_t)(c - 'a' + 10);
        else if (c >= 'A' && c <= 'F') v |= (uint32_t)(c - 'A' + 10);
        else return 0;
    }
    r->p += 4;
    *out = v;
    return 1;
}

static void put_utf8(Buf *b, uint32_t c) {
    char u[4];
    int n;
    if (c < 0x80) { u[0] = (char)c; n = 1; }
    else if (c < 0x800) { u[0] = (char)(0xC0 | c >> 6); u[1] = (char)(0x80 | (c & 63)); n = 2; }
    else if (c < 0x10000) { u[0] = (char)(0xE0 | c >> 12); u[1] = (char)(0x80 | (c >> 6 & 63)); u[2] = (char)(0x80 | (c & 63)); n = 3; }
    else { u[0] = (char)(0xF0 | c >> 18); u[1] = (char)(0x80 | (c >> 12 & 63)); u[2] = (char)(0x80 | (c >> 6 & 63)); u[3] = (char)(0x80 | (c & 63)); n = 4; }
    put(b, u, n);
}

int bx_utf8_valid(const unsigned char *p, int64_t n); // runtime.c

// A JSON string (r->p at the opening quote) into `b`. 0 on error.
static int read_str(Rd *r, Buf *b) {
    if (r->p >= r->end || *r->p != '"') return 0;
    r->p++;
    for (;;) {
        const unsigned char *run = r->p;
        unsigned char high = 0;
        while (r->p < r->end && *r->p != '"' && *r->p != '\\' && *r->p >= 0x20) high |= *r->p++;
        // A String is UTF-8, also one from a body or a file with any bytes.
        if (high >= 0x80 && !bx_utf8_valid(run, r->p - run)) {
            r->p = run;
            return 0;
        }
        put(b, (const char *)run, r->p - run);
        if (r->p >= r->end || *r->p < 0x20) return 0; // unterminated, or a raw control character
        if (*r->p++ == '"') return 1;
        if (r->p >= r->end) return 0;
        unsigned char e = *r->p++;
        switch (e) {
        case '"': putc1(b, '"'); break;
        case '\\': putc1(b, '\\'); break;
        case '/': putc1(b, '/'); break;
        case 'b': putc1(b, '\b'); break;
        case 'f': putc1(b, '\f'); break;
        case 'n': putc1(b, '\n'); break;
        case 'r': putc1(b, '\r'); break;
        case 't': putc1(b, '\t'); break;
        case 'u': {
            uint32_t c;
            if (!hex4(r, &c)) return 0;
            if (c >= 0xD800 && c < 0xDC00) { // high surrogate: a low one must follow
                uint32_t lo;
                if (!lit(r, "\\u", 2) || !hex4(r, &lo) || lo < 0xDC00 || lo >= 0xE000) return 0;
                c = 0x10000 + ((c - 0xD800) << 10) + (lo - 0xDC00);
            } else if (c >= 0xDC00 && c < 0xE000) {
                return 0;
            }
            put_utf8(b, c);
            break;
        }
        default: return 0;
        }
    }
}

static void buf_init(Buf *b) {
    b->p = b->local;
    b->len = 0;
    b->cap = sizeof b->local;
    b->reveal = 0;
}

static void buf_free(Buf *b) {
    if (b->p != b->local) free(b->p);
}

static int read_int(Rd *r, int64_t *out) {
    int neg = 0;
    if (r->p < r->end && *r->p == '-') { neg = 1; r->p++; }
    if (r->p >= r->end || *r->p < '0' || *r->p > '9') return 0;
    if (*r->p == '0' && r->p + 1 < r->end && r->p[1] >= '0' && r->p[1] <= '9') return 0; // no leading zeros
    uint64_t v = 0, lim = neg ? (uint64_t)INT64_MAX + 1 : (uint64_t)INT64_MAX;
    while (r->p < r->end && *r->p >= '0' && *r->p <= '9') {
        uint64_t dgt = (uint64_t)(*r->p++ - '0');
        if (v > (lim - dgt) / 10) return 0; // does not fit an Int
        v = v * 10 + dgt;
    }
    // A fraction or exponent is not an Int.
    if (r->p < r->end && (*r->p == '.' || *r->p == 'e' || *r->p == 'E')) return 0;
    *out = neg ? (int64_t)(0 - v) : (int64_t)v;
    return 1;
}

// Skips any one JSON value (for keys the type doesn't have). 1 if valid.
static int skip_value(Rd *r) {
    ws(r);
    if (r->p >= r->end) return 0;
    unsigned char c = *r->p;
    if (c == '"') {
        Buf b;
        buf_init(&b);
        int ok = read_str(r, &b);
        buf_free(&b);
        return ok;
    }
    if (c == '{' || c == '[') {
        if (++r->depth > MAX_DEPTH) return 0;
        unsigned char close = c == '{' ? '}' : ']';
        r->p++;
        ws(r);
        if (r->p < r->end && *r->p == close) { r->p++; r->depth--; return 1; }
        for (;;) {
            if (c == '{') {
                ws(r);
                Buf b;
                buf_init(&b);
                int ok = read_str(r, &b);
                buf_free(&b);
                if (!ok) return 0;
                ws(r);
                if (r->p >= r->end || *r->p != ':') return 0;
                r->p++;
            }
            if (!skip_value(r)) return 0;
            ws(r);
            if (r->p < r->end && *r->p == ',') { r->p++; continue; }
            if (r->p < r->end && *r->p == close) { r->p++; r->depth--; return 1; }
            return 0;
        }
    }
    if (lit(r, "true", 4) || lit(r, "false", 5) || lit(r, "null", 4)) return 1;
    // A number: -?int(.digits)?([eE][+-]?digits)?
    if (c == '-') r->p++;
    if (r->p >= r->end || *r->p < '0' || *r->p > '9') return 0;
    if (*r->p == '0') r->p++;
    else while (r->p < r->end && *r->p >= '0' && *r->p <= '9') r->p++;
    if (r->p < r->end && *r->p == '.') {
        r->p++;
        if (r->p >= r->end || *r->p < '0' || *r->p > '9') return 0;
        while (r->p < r->end && *r->p >= '0' && *r->p <= '9') r->p++;
    }
    if (r->p < r->end && (*r->p == 'e' || *r->p == 'E')) {
        r->p++;
        if (r->p < r->end && (*r->p == '+' || *r->p == '-')) r->p++;
        if (r->p >= r->end || *r->p < '0' || *r->p > '9') return 0;
        while (r->p < r->end && *r->p >= '0' && *r->p <= '9') r->p++;
    }
    return 1;
}

// A JSON number at r->p: its text in *p, *n (stricter than bx_float_syntax:
// no '+', no ".5" or "5.", no leading zeros). 0 if there is none.
static int json_number(Rd *r, const char **p, int64_t *n) {
    const unsigned char *start = r->p;
    if (r->p < r->end && *r->p == '-') r->p++;
    while (r->p < r->end && ((*r->p >= '0' && *r->p <= '9') || *r->p == '.' || *r->p == 'e' || *r->p == 'E' || *r->p == '+' || *r->p == '-')) r->p++;
    *n = r->p - start;
    *p = (const char *)start;
    const char *s = *p;
    if (!*n || s[0] == '+' || !bx_float_syntax(s, *n)) return 0;
    int64_t i = s[0] == '-';
    if (i >= *n || s[i] < '0' || s[i] > '9' || (s[i] == '0' && i + 1 < *n && s[i + 1] >= '0' && s[i + 1] <= '9')) return 0;
    for (int64_t k = i; k < *n; k++)
        if (s[k] == '.' && (k + 1 >= *n || s[k + 1] < '0' || s[k + 1] > '9')) return 0;
    return 1;
}

// The default value of field `i` of the type described by `d`, for text that
// leaves the field out: 1 and an owned value in *out if it has one.
static int take_default(const BxDefaults *df, const int64_t *d, int64_t i, int64_t *out) {
    int64_t n = df->table ? df->table[0] : 0;
    for (int64_t k = 0; k < n; k++) {
        if (df->table[1 + 2 * k] != (int64_t)d || df->table[2 + 2 * k] != i) continue;
        // Pushed in order, 16 bytes each: the last one is first in memory.
        int64_t v = df->values[2 * (n - 1 - k)];
        if (holds_ref((const int64_t *)d[3 + 2 * i]) && v) bx_retain((void *)v);
        *out = v;
        return 1;
    }
    return 0;
}

static int list_kind_of(const int64_t *item) {
    return item[0] == 0 || item[0] == 8 ? LIST_VALS : item[0] == 1 ? LIST_BYTES : LIST_REFS;
}

static void drop_value(int64_t v, const int64_t *d) {
    if (holds_ref(d) && v) bx_release((void *)v);
}

// One value of shape `d`. 1 on success (owned result in *out).
static int decode(Rd *r, const int64_t *d, int64_t *out) {
    ws(r);
    if (r->p >= r->end) return 0;
    switch (d[0]) {
    case 15: return decode(r, (const int64_t *)d[1], out); // hidden, but read as usual
    case 0: return read_int(r, out);
    case 8: {
        // A JSON number (integers too: 3 is 3.0), correctly rounded.
        const char *p;
        int64_t n;
        if (!json_number(r, &p, &n)) return 0;
        double x;
        if (!bx_float_parse(p, n, &x)) return 0;
        memcpy(out, &x, 8);
        return 1;
    }
    case 9: {
        // A JSON number, exactly: 19.90 keeps both decimals.
        const char *p;
        int64_t n;
        if (!json_number(r, &p, &n)) return 0;
        void *dec = bx_dec_parse(p, n);
        if (!dec) return 0;
        *out = (int64_t)dec;
        return 1;
    }
    case 10: {
        // An object: every key, in order; the last of repeated keys wins.
        if (*r->p != '{' || ++r->depth > MAX_DEPTH) return 0;
        r->p++;
        const int64_t *kd = (const int64_t *)d[1], *vd = (const int64_t *)d[2];
        int vref = vd[0] >= 2 && vd[0] != 8; // values that are references
        void *m = bx_map_new((kd[0] == 2) | (vref << 1));
        Buf key;
        buf_init(&key);
        int ok = 0;
        ws(r);
        if (r->p < r->end && *r->p == '}') {
            r->p++;
            ok = 1;
        } else
            for (;;) {
                ws(r);
                key.len = 0;
                if (!read_str(r, &key)) break;
                ws(r);
                if (r->p >= r->end || *r->p != ':') break;
                r->p++;
                int64_t k;
                if (kd[0] == 2) {
                    k = (int64_t)bx_str_from(key.p, key.len);
                } else {
                    Rd kr = {(const unsigned char *)key.p, (const unsigned char *)key.p + key.len, 0, {0, 0}, 0};
                    if (!read_int(&kr, &k) || kr.p != kr.end) break; // "12" for an Int key
                    if (!k && key.p[0] == '-') break;                // ("-0" would take the place of "0")
                }
                int64_t v;
                int got = decode(r, vd, &v);
                if (got) bx_map_put(m, k, v);
                if (kd[0] == 2) bx_release((void *)k);
                if (!got) break;
                ws(r);
                if (r->p < r->end && *r->p == ',') { r->p++; continue; }
                if (r->p < r->end && *r->p == '}') { r->p++; ok = 1; }
                break;
            }
        buf_free(&key);
        if (!ok) {
            bx_release(m);
            return 0;
        }
        r->depth--;
        *out = (int64_t)m;
        return 1;
    }
    case 1:
        if (lit(r, "true", 4)) { *out = 1; return 1; }
        if (lit(r, "false", 5)) { *out = 0; return 1; }
        return 0;
    case 2: {
        Buf b;
        buf_init(&b);
        int ok = read_str(r, &b);
        if (ok) *out = (int64_t)bx_str_from(b.p, b.len);
        buf_free(&b);
        return ok;
    }
    case 14: { // a time.Time, from ISO 8601 text
        Buf b;
        buf_init(&b);
        int64_t ns, off;
        int ok = read_str(r, &b) && parse_time(b.p, (int)b.len, &ns, &off);
        buf_free(&b);
        if (!ok) return 0;
        BxStruct *s = bx_struct_new((const BxDesc *)d[1]);
        // ns, offset, zone: read with the text's fixed offset, no named zone.
        ((int64_t *)s)[2] = ns;
        ((int64_t *)s)[3] = off;
        ((int64_t *)s)[4] = 0;
        *out = (int64_t)s;
        return 1;
    }
    case 16: { // an enum, from the text of a case
        const int64_t *cases = d + 2, n = d[1];
        for (int64_t i = 0; i < n; i++) {
            const BxStr *quoted = (const BxStr *)cases[3 * i];
            if (r->end - r->p < quoted->len || !bx_same(r->p, quoted->data, quoted->len)) continue;
            r->p += quoted->len;
            *out = cases[3 * i + 2];
            return 1;
        }
        // Written another way (`"\u0070aid"`), or none of them.
        Buf b;
        buf_init(&b);
        int ok = 0;
        if (read_str(r, &b))
            for (int64_t i = 0; i < n && !ok; i++) {
                const BxStr *text = (const BxStr *)cases[3 * i + 1];
                if (b.len != text->len || memcmp(b.p, text->data, (size_t)b.len) != 0) continue;
                *out = cases[3 * i + 2];
                ok = 1;
            }
        buf_free(&b);
        return ok;
    }
    case 5:
    case 6:
    case 7:
        if (lit(r, "null", 4)) { *out = 0; return 1; }
        if (d[0] == 7) return 0;
        if (d[0] == 5) return decode(r, (const int64_t *)d[1], out);
        int64_t v;
        if (!decode(r, (const int64_t *)d[1], &v)) return 0;
        *out = (int64_t)bx_box(v);
        return 1;
    case 4: {
        if (*r->p != '[' || ++r->depth > MAX_DEPTH) return 0;
        r->p++;
        const int64_t *item = (const int64_t *)d[1];
        int kind = list_kind_of(item);
        BxList *l = bx_list_new(kind, 0);
        ws(r);
        if (r->p < r->end && *r->p == ']') {
            r->p++;
            r->depth--;
            *out = (int64_t)l;
            return 1;
        }
        for (;;) {
            int64_t v;
            if (!decode(r, item, &v)) break;
            bx_list_push(l, (void *)v, kind);
            ws(r);
            if (r->p < r->end && *r->p == ',') { r->p++; continue; }
            if (r->p < r->end && *r->p == ']') {
                r->p++;
                r->depth--;
                *out = (int64_t)l;
                return 1;
            }
            break;
        }
        bx_release(l);
        return 0;
    }
    case 3: {
        if (*r->p != '{' || ++r->depth > MAX_DEPTH) return 0;
        r->p++;
        int64_t n = d[1];
        BxStruct *s = bx_struct_new((const BxDesc *)d[2 + 2 * n]);
        int64_t *fields = (int64_t *)s + 2;
        // bx_struct_new leaves the fields unset (constructors set them all).
        // Here a missing optional field must be none (0), and on an error
        // only the fields set so far may be released.
        memset(fields, 0, 8 * (size_t)n);
        // Which fields were given: a bit each, on the stack up to 256 fields.
        uint64_t few[4] = {0}, *seen = few;
        if (n > 256) {
            size_t bytes = (size_t)(n + 63) / 64 * 8;
            seen = bx_alloc(bytes);
            memset(seen, 0, bytes);
        }
        int ok = 0;
        Buf key;
        buf_init(&key);
        ws(r);
        if (r->p < r->end && *r->p == '}') {
            r->p++;
            ok = 1;
        } else
            for (;;) {
                ws(r);
                key.len = 0;
                if (!read_str(r, &key)) break;
                ws(r);
                if (r->p >= r->end || *r->p != ':') break;
                r->p++;
                int64_t fi = -1;
                for (int64_t i = 0; i < n && fi < 0; i++) {
                    // Keys are stored for encoding as `"name":`, after a comma from the second on.
                    const BxStr *k = (const BxStr *)d[2 + 2 * i];
                    int64_t off = i ? 2 : 1;
                    if (k->len - off - 2 == key.len && memcmp(k->data + off, key.p, (size_t)key.len) == 0) fi = i;
                }
                if (fi < 0) {
                    if (r->strict || !skip_value(r)) break;
                } else {
                    const int64_t *fd = (const int64_t *)d[3 + 2 * fi];
                    int64_t v;
                    if (!decode(r, fd, &v)) break;
                    if (seen[fi / 64] >> (fi % 64) & 1) drop_value(fields[fi], fd); // a repeated key: the last one wins
                    seen[fi / 64] |= 1ull << (fi % 64);
                    fields[fi] = v;
                }
                ws(r);
                if (r->p < r->end && *r->p == ',') { r->p++; continue; }
                if (r->p < r->end && *r->p == '}') { r->p++; ok = 1; }
                break;
            }
        buf_free(&key);
        // A field left out gets its default value; without one, only an
        // optional can be left out (none).
        for (int64_t i = 0; ok && i < n; i++) {
            if (seen[i / 64] >> (i % 64) & 1 || take_default(&r->defaults, d, i, &fields[i])) continue;
            const int64_t *fd = (const int64_t *)d[3 + 2 * i];
            int64_t k = (fd[0] == 15 ? (const int64_t *)fd[1] : fd)[0];
            if (k != 5 && k != 6 && k != 7) ok = 0;
        }
        if (seen != few) bx_free(seen);
        if (!ok) {
            bx_release(s); // fields not set are 0, which release ignores
            return 0;
        }
        r->depth--;
        *out = (int64_t)s;
        return 1;
    }
    default: return 0;
    }
}

// Where `text` stops being JSON (or goes over 200 levels), -1 when it's fine.
int64_t bx_json_broken_at(const BxStr *text) {
    const unsigned char *p = (const unsigned char *)text->data;
    Rd r = {p, p + text->len, 0, {0, 0}, 0};
    if (skip_value(&r)) {
        ws(&r);
        if (r.p == r.end) return -1;
    }
    return r.p - p;
}

// Is that because it goes over 200 levels?
int64_t bx_json_too_deep(const BxStr *text) {
    const unsigned char *p = (const unsigned char *)text->data;
    Rd r = {p, p + text->len, 0, {0, 0}, 0};
    return !skip_value(&r) && r.depth > MAX_DEPTH;
}

// The text of a JSON string; "" when it isn't one.
BxStr *bx_json_unquote(const BxStr *text) {
    const unsigned char *p = (const unsigned char *)text->data;
    Rd r = {p, p + text->len, 0, {0, 0}, 0};
    Buf b;
    buf_init(&b);
    int ok = read_str(&r, &b);
    BxStr *s = bx_str_from(b.p, ok ? b.len : 0);
    buf_free(&b);
    return s;
}

// Whether a JSON string is a moment a `time.Time` can be read from.
int64_t bx_json_is_time(const BxStr *text) {
    const unsigned char *p = (const unsigned char *)text->data;
    Rd r = {p, p + text->len, 0, {0, 0}, 0};
    Buf b;
    buf_init(&b);
    int64_t ns, off;
    int ok = read_str(&r, &b) && parse_time(b.p, (int)b.len, &ns, &off);
    buf_free(&b);
    return ok;
}

// json.decode: the value (owned), or NULL (none) if `text` isn't JSON of
// shape `d`. For an Int/Bool result, the value comes boxed. `table` and
// `values`: the fields' default values (BxDefaults).
static void *decode_all(const BxStr *text, const int64_t *d, BxDefaults defaults, int strict) {
    const unsigned char *p = (const unsigned char *)text->data;
    Rd r = {p, p + text->len, 0, defaults, strict};
    int64_t v;
    if (!decode(&r, d, &v)) return NULL;
    ws(&r);
    if (r.p != r.end) { // trailing garbage
        drop_value(v, d);
        return NULL;
    }
    return d[0] <= 1 || d[0] == 8 ? bx_box(v) : (void *)v;
}

void *bx_json_decode(const BxStr *text, const int64_t *d, const int64_t *table, const int64_t *values) {
    return decode_all(text, d, (BxDefaults){table, values}, 0);
}

// json.decode_strict: also NULL for a name the type doesn't have.
void *bx_json_decode_strict(const BxStr *text, const int64_t *d, const int64_t *table, const int64_t *values) {
    return decode_all(text, d, (BxDefaults){table, values}, 1);
}
