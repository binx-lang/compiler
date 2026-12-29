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

// ---------------------------------------------------------------- isolated C
//
// binx.json's "c": "isolated": a package's C runs in a helper, a program of
// its own, and each call is a message there and one back.

// A message: numbers of 8 bytes, and text or bytes with their count before
// them and a 0 after them, filled up to 8.
typedef struct {
    char *p;
    size_t len, cap, at;
    char small[512];
} BxWire;

typedef struct BxCLib {
    void (*serve)(BxWire *in, BxWire *out); // in the helper: makes one call
    int parallel;
    bx_lock_t lock; // one call at a time, unless `parallel`
    int id;
    struct BxCLib *next;
} BxCLib;

void bx_c_register(BxCLib *lib); // before main
int bx_c_isolated(void); // whether some C runs in a program of its own
int bx_c_ask(BxCLib *lib, int *fd, BxWire *w);
void bx_c_crashed(BxWire *w, const char *who);
void bx_c_helper_start(void);

void bx_wire_start(BxWire *w);
void bx_wire_done(BxWire *w);
void bx_wire_put(BxWire *w, int64_t v);
void bx_wire_put_data(BxWire *w, const void *data, int64_t len); // NULL: none
void bx_wire_put_str(BxWire *w, const BxStr *s);
void bx_wire_put_box(BxWire *w, const BxBox *b);
void bx_wire_put_result(BxWire *w, binx_result r);
int64_t bx_wire_get(BxWire *w);
const char *bx_wire_get_data(BxWire *w, size_t *len);
binx_result bx_wire_get_result(BxWire *w);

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
