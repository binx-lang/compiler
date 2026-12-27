// Values on their way to a package's C code and back (docs/c-libraries.md).
//
// The C never sees a BinX value: it gets plain numbers, text with a 0 at its
// end, and a pointer to bytes with their count. What it gives back is copied,
// and checked, since nothing it says can be trusted to be right.
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "native_glue.h"

int bx_utf8_valid(const unsigned char *p, int64_t n);

_Thread_local const char *bx_in_c;

static void *room(size_t n) {
    void *p = malloc(n ? n : 1);
    if (!p) bx_fatal("out of memory while calling a C function");
    return p;
}

// ---------------------------------------------------------------- going in

// A copy with a 0 after it: C code looks for one, and BinX text has none.
binx_text bx_text_in(const BxStr *s, char small[BX_SMALL_TEXT]) {
    if (!s) return (binx_text){NULL, 0};
    size_t n = (size_t)s->len;
    char *p = small;
#ifndef BX_ASAN
    if (n >= BX_SMALL_TEXT)
#endif
        p = room(n + 1); // (always with AddressSanitizer: it watches the end)
    memcpy(p, s->data, n);
    p[n] = 0;
    return (binx_text){p, n};
}

void bx_text_done(binx_text t, const char *small) {
    if (t.data != small) free((void *)t.data);
}

// Bytes aren't copied: a photo can be large, and C only reads them. With
// AddressSanitizer they are, into a block of exactly their size, so reading
// one byte too many is caught.
binx_bytes bx_bytes_in(const BxStr *s) {
    if (!s) return (binx_bytes){NULL, 0};
    size_t n = (size_t)s->len;
#ifdef BX_ASAN
    uint8_t *p = room(n);
    memcpy(p, s->data, n);
    return (binx_bytes){p, n};
#else
    return (binx_bytes){(const uint8_t *)s->data, n};
#endif
}

void bx_bytes_done(binx_bytes b) {
#ifdef BX_ASAN
    free((void *)b.data);
#else
    (void)b;
#endif
}

// ---------------------------------------------------------------- coming out

binx_result binx_give(const void *data, size_t len) {
    return (binx_result){bx_str_from(data, (int64_t)len)};
}

static void wrong(const char *who, const char *what) {
    char msg[256];
    snprintf(msg, sizeof msg, "the C function %s %s", who, what);
    bx_panic_msg(msg);
}

void *bx_bytes_out(binx_result r, int may_be_none, const char *who) {
    if (!r.binx && !may_be_none)
        wrong(who, "gave nothing, and its `extern fn` promises a value: add a `?` to its type if that can happen");
    return r.binx;
}

// BinX text is always UTF-8, which C knows nothing about.
void *bx_text_out(binx_result r, int may_be_none, const char *who) {
    BxStr *s = bx_bytes_out(r, may_be_none, who);
    if (s && !bx_utf8_valid((const unsigned char *)s->data, s->len)) {
        bx_release(s);
        wrong(who, "gave text that isn't UTF-8: declare it as Bytes, and use to_string()");
    }
    return s;
}
