// Between BinX and a package's C (runtime/native.c): what the functions
// src/native.rs writes for each `extern fn` are made of.
#ifndef BX_NATIVE_GLUE_H
#define BX_NATIVE_GLUE_H

#include "bx.h"
#include "binx.h"

// Text up to this size is copied to the stack for C, longer text to the heap.
#define BX_SMALL_TEXT 256

// Whose C this thread is running, for the message if it crashes.
extern _Thread_local const char *bx_in_c;

binx_text bx_text_in(const BxStr *s, char small[BX_SMALL_TEXT]);
void bx_text_done(binx_text t, const char *small);
binx_bytes bx_bytes_in(const BxStr *s);
void bx_bytes_done(binx_bytes b);
void *bx_text_out(binx_result r, int may_be_none, const char *who);
void *bx_bytes_out(binx_result r, int may_be_none, const char *who);

// A Float travels as its 64 bits.
static inline double bx_as_double(int64_t v) {
    double d;
    memcpy(&d, &v, sizeof d);
    return d;
}
static inline int64_t bx_from_double(double d) {
    int64_t v;
    memcpy(&v, &d, sizeof v);
    return v;
}

#endif
