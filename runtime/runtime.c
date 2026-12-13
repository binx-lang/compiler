// BinX runtime: memory management (reference counting with copy-on-write),
// strings, lists, printing and runtime errors. Linked into every BinX program.
//
// Every heap value starts with a header { rc, desc }:
//   rc   reference count; negative = immortal (string literals in the binary)
//   desc describes the value's layout so it can be copied and freed
//
// Layouts (offsets in bytes):
//   String  { rc, desc, len @16, bytes @24 }
//   List    { rc, desc, len @16, cap @24, items @32 }
//   Struct  { rc, desc, fields @16 ... }
//   Box     { rc, desc, value @16 }          (an Int? or Bool? that is present)
//
// Programs are single-threaded for now; when processes arrive each will own
// its heap, so these counts never need atomic operations.

#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

enum { K_STR = 0, K_STRUCT = 1, K_LIST = 2, K_BOX = 3 };

typedef struct {
    int64_t kind;
    int64_t nfields;  // structs: number of fields
    uint64_t refmask; // structs: bit i set = field i is a reference; lists: 1 = items are references
} BxDesc;

typedef struct {
    int64_t rc;
    const BxDesc *desc;
} BxHdr;

typedef struct {
    BxHdr h;
    int64_t len;
    char data[];
} BxStr;

typedef struct {
    BxHdr h;
    int64_t len;
    int64_t cap;
    void **items;
} BxList;

typedef struct {
    BxHdr h;
    void *f[];
} BxStruct;

typedef struct {
    BxHdr h;
    int64_t v;
} BxBox;

static const BxDesc STR_DESC = {K_STR, 0, 0};
static const BxDesc BOX_DESC = {K_BOX, 0, 0};
static const BxDesc LIST_VAL_DESC = {K_LIST, 0, 0};
static const BxDesc LIST_REF_DESC = {K_LIST, 0, 1};

void bx_panic_msg(const char *msg);

static void *bx_alloc(size_t size) {
    void *p = malloc(size);
    if (!p) bx_panic_msg("out of memory");
    return p;
}

// ---------------------------------------------------------------- refcounts

void *bx_retain(void *o) {
    BxHdr *h = o;
    if (h && h->rc > 0) h->rc++;
    return o;
}

static void bx_drop(BxHdr *h);

void bx_release(void *o) {
    BxHdr *h = o;
    if (h && h->rc > 0 && --h->rc == 0) bx_drop(h);
}

static void bx_drop(BxHdr *h) {
    switch (h->desc->kind) {
    case K_STRUCT: {
        BxStruct *s = (BxStruct *)h;
        for (int64_t i = 0; i < h->desc->nfields; i++)
            if (h->desc->refmask >> i & 1) bx_release(s->f[i]);
        break;
    }
    case K_LIST: {
        BxList *l = (BxList *)h;
        if (h->desc->refmask)
            for (int64_t i = 0; i < l->len; i++) bx_release(l->items[i]);
        free(l->items);
        break;
    }
    default:
        break;
    }
    free(h);
}

// Before modifying a struct or list in place: if it is shared, give the
// caller its own copy (copy-on-write). Returns the object to modify.
void *bx_make_unique(void *o) {
    BxHdr *h = o;
    if (h->rc == 1) return o;
    void *copy;
    if (h->desc->kind == K_STRUCT) {
        int64_t n = h->desc->nfields;
        BxStruct *s = (BxStruct *)h;
        BxStruct *c = bx_alloc(sizeof(BxHdr) + 8 * (size_t)n);
        c->h.desc = h->desc;
        for (int64_t i = 0; i < n; i++) {
            c->f[i] = s->f[i];
            if (h->desc->refmask >> i & 1) bx_retain(c->f[i]);
        }
        copy = c;
    } else {
        BxList *l = (BxList *)h;
        BxList *c = bx_alloc(sizeof(BxList));
        c->h.desc = h->desc;
        c->len = l->len;
        c->cap = l->len < 4 ? 4 : l->len;
        c->items = bx_alloc(8 * (size_t)c->cap);
        memcpy(c->items, l->items, 8 * (size_t)l->len);
        if (h->desc->refmask)
            for (int64_t i = 0; i < l->len; i++) bx_retain(c->items[i]);
        copy = c;
    }
    ((BxHdr *)copy)->rc = 1;
    bx_release(o);
    return copy;
}

// ---------------------------------------------------------------- structs, boxes

void *bx_struct_new(const BxDesc *desc) {
    BxStruct *s = bx_alloc(sizeof(BxHdr) + 8 * (size_t)desc->nfields);
    s->h.rc = 1;
    s->h.desc = desc;
    return s;
}

void *bx_box(int64_t v) {
    BxBox *b = bx_alloc(sizeof(BxBox));
    b->h.rc = 1;
    b->h.desc = &BOX_DESC;
    b->v = v;
    return b;
}

// ---------------------------------------------------------------- lists

// A list of `n` items (filled in by the caller).
void *bx_list_new(int64_t refs, int64_t n) {
    BxList *l = bx_alloc(sizeof(BxList));
    l->h.rc = 1;
    l->h.desc = refs ? &LIST_REF_DESC : &LIST_VAL_DESC;
    l->len = n;
    l->cap = n < 4 ? 4 : n;
    l->items = bx_alloc(8 * (size_t)l->cap);
    return l;
}

// Appends `item` (ownership moves into the list). `l` must be unique.
// `refs` says whether items are references: an empty literal `[]` cannot know
// its item type when created, but every push site does.
void bx_list_push(BxList *l, void *item, int64_t refs) {
    l->h.desc = refs ? &LIST_REF_DESC : &LIST_VAL_DESC;
    if (l->len == l->cap) {
        l->cap *= 2;
        l->items = realloc(l->items, 8 * (size_t)l->cap);
        if (!l->items) bx_panic_msg("out of memory");
    }
    l->items[l->len++] = item;
}

// ---------------------------------------------------------------- strings

static BxStr *str_alloc(int64_t len) {
    BxStr *s = bx_alloc(sizeof(BxStr) + (size_t)len);
    s->h.rc = 1;
    s->h.desc = &STR_DESC;
    s->len = len;
    return s;
}

int64_t bx_str_eq(const BxStr *a, const BxStr *b) {
    return a->len == b->len && memcmp(a->data, b->data, (size_t)a->len) == 0;
}

BxStr *bx_str_concat(const BxStr *a, const BxStr *b) {
    BxStr *s = str_alloc(a->len + b->len);
    memcpy(s->data, a->data, (size_t)a->len);
    memcpy(s->data + a->len, b->data, (size_t)b->len);
    return s;
}

BxStr *bx_int_to_str(int64_t v) {
    char buf[24];
    int n = snprintf(buf, sizeof buf, "%lld", (long long)v);
    BxStr *s = str_alloc(n);
    memcpy(s->data, buf, (size_t)n);
    return s;
}

BxStr *bx_bool_to_str(int64_t v) {
    const char *t = v ? "true" : "false";
    int64_t n = (int64_t)strlen(t);
    BxStr *s = str_alloc(n);
    memcpy(s->data, t, (size_t)n);
    return s;
}

// Joins `n` strings pushed on the stack (16 bytes apart, first pushed is
// deepest) and releases them. Used for "text {interpolation}".
BxStr *bx_str_join(BxStr **stack, int64_t n) {
    int64_t total = 0;
    for (int64_t i = 0; i < n; i++) total += stack[(n - 1 - i) * 2]->len;
    BxStr *s = str_alloc(total);
    char *p = s->data;
    for (int64_t i = 0; i < n; i++) {
        BxStr *part = stack[(n - 1 - i) * 2];
        memcpy(p, part->data, (size_t)part->len);
        p += part->len;
        bx_release(part);
    }
    return s;
}

// ---------------------------------------------------------------- printing

void bx_print_int(int64_t v) { printf("%lld", (long long)v); }

void bx_print_bool(int64_t v) { fputs(v ? "true" : "false", stdout); }

void bx_print_str(const BxStr *s) { fwrite(s->data, 1, (size_t)s->len, stdout); }

void bx_print_newline(void) { putchar('\n'); }

// ---------------------------------------------------------------- errors

// Called by compiled code on overflow, division by zero, bad index, etc.
// Exits with status 101 instead of continuing with a wrong result.
void bx_panic(const BxStr *msg, int64_t line) {
    fflush(stdout);
    fprintf(stderr, "panic: %.*s (line %lld)\n", (int)msg->len, msg->data, (long long)line);
    exit(101);
}

void bx_panic_msg(const char *msg) {
    fflush(stdout);
    fprintf(stderr, "panic: %s\n", msg);
    exit(101);
}
