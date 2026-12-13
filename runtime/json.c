// BinX runtime: JSON encoding.
//
// The compiler emits a shape descriptor for every type that is converted to
// JSON (see json_desc in src/codegen.rs), so encoding never looks anything up
// by name at run time: it walks the value and the descriptor together.
//
//   kind 0 Int, 1 Bool, 2 String, 7 null
//   kind 3 type:      { 3, nfields, key0, desc0, key1, desc1, ... }
//                     key = the String `"name":` (with a leading comma after the first)
//   kind 4 List:      { 4, item_desc }
//   kind 5 optional:  { 5, inner_desc }   (reference inside; NULL = none)
//   kind 6 optional:  { 6, inner_desc }   (Int/Bool in a box; NULL = none)

#include "bx.h"
#include <stdlib.h>
#include <string.h>

typedef struct {
    char *p;
    int64_t len, cap;
    char local[512];
} Buf;

static void grow(Buf *b, int64_t need) {
    int64_t cap = b->cap * 2;
    while (cap < b->len + need) cap *= 2;
    if (b->p == b->local) {
        char *n = malloc((size_t)cap);
        if (!n) bx_panic_msg("out of memory");
        memcpy(n, b->local, (size_t)b->len);
        b->p = n;
    } else {
        b->p = realloc(b->p, (size_t)cap);
        if (!b->p) bx_panic_msg("out of memory");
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

static void encode(Buf *b, int64_t v, const int64_t *d) {
    switch (d[0]) {
    case 0: put_int(b, v); return;
    case 1: v ? put(b, "true", 4) : put(b, "false", 5); return;
    case 2: put_str(b, (const BxStr *)v); return;
    case 3: {
        const int64_t *fields = (const int64_t *)v + 2;
        putc1(b, '{');
        for (int64_t i = 0; i < d[1]; i++) {
            const BxStr *key = (const BxStr *)d[2 + 2 * i];
            put(b, key->data, key->len);
            encode(b, fields[i], (const int64_t *)d[3 + 2 * i]);
        }
        putc1(b, '}');
        return;
    }
    case 4: {
        const BxList *l = (const BxList *)v;
        putc1(b, '[');
        for (int64_t i = 0; i < l->len; i++) {
            if (i) putc1(b, ',');
            encode(b, (int64_t)l->items[i], (const int64_t *)d[1]);
        }
        putc1(b, ']');
        return;
    }
    case 5:
        if (!v) put(b, "null", 4);
        else encode(b, v, (const int64_t *)d[1]);
        return;
    case 6:
        if (!v) put(b, "null", 4);
        else encode(b, ((const BxBox *)v)->v, (const int64_t *)d[1]);
        return;
    default: put(b, "null", 4); return;
    }
}

// The JSON text of `v` (borrowed), shaped by descriptor `d`.
BxStr *bx_json_encode(int64_t v, const int64_t *d) {
    Buf b;
    b.p = b.local;
    b.len = 0;
    b.cap = sizeof b.local;
    encode(&b, v, d);
    BxStr *s = bx_str_from(b.p, b.len);
    if (b.p != b.local) free(b.p);
    return s;
}
