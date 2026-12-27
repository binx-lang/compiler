// binx.h: what a package's C code includes (docs/c-libraries.md). BinX adds
// the shape of each function the package declares with `extern fn` at the
// end, so C that disagrees with them doesn't compile.
#ifndef BINX_H
#define BINX_H

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

// A String: `len` bytes of UTF-8, and a 0 after them, as C expects. It's a
// copy, gone when your function returns. A `String?` that is `none` has
// `data` NULL.
typedef struct {
    const char *data;
    size_t len;
} binx_text;

// Bytes: read them, never write them, and not after your function returns.
// No 0 after them. A `Bytes?` that is `none` has `data` NULL.
typedef struct {
    const uint8_t *data;
    size_t len;
} binx_bytes;

// What a function that gives a String or Bytes returns: made by `binx_give`
// or `binx_none`, never by hand.
typedef struct {
    void *binx;
} binx_result;

// Gives a copy of these `len` bytes: what `data` points to stays yours, to
// free if you made it. Call it in the function BinX called, not in a thread
// of your own.
binx_result binx_give(const void *data, size_t len);

// `none`, for a `String?` or `Bytes?`.
static inline binx_result binx_none(void) {
    binx_result r = {NULL};
    return r;
}

#endif
