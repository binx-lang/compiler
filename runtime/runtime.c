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

#include <arpa/inet.h>
#include <ctype.h>
#include <errno.h>
#include <netinet/in.h>
#include <signal.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/socket.h>
#include <unistd.h>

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

void bx_list_push(BxList *l, void *item, int64_t refs);

static BxStr *str_from(const char *p, int64_t n) {
    BxStr *s = str_alloc(n);
    memcpy(s->data, p, (size_t)n);
    return s;
}

// Position of `needle` in `s`, or -1.
static int64_t str_index(const BxStr *s, const BxStr *needle, int64_t from) {
    if (needle->len == 0) return from;
    for (int64_t i = from; i + needle->len <= s->len; i++)
        if (memcmp(s->data + i, needle->data, (size_t)needle->len) == 0) return i;
    return -1;
}

int64_t bx_str_starts_with(const BxStr *s, const BxStr *p) {
    return p->len <= s->len && memcmp(s->data, p->data, (size_t)p->len) == 0;
}

int64_t bx_str_ends_with(const BxStr *s, const BxStr *p) {
    return p->len <= s->len && memcmp(s->data + s->len - p->len, p->data, (size_t)p->len) == 0;
}

int64_t bx_str_contains(const BxStr *s, const BxStr *p) { return str_index(s, p, 0) >= 0; }

// Byte position of the first `p` in `s` (an Int?).
void *bx_str_find(const BxStr *s, const BxStr *p) {
    int64_t i = str_index(s, p, 0);
    return i < 0 ? NULL : bx_box(i);
}

// Bytes [start, end). Panics if out of range or if it would cut a UTF-8
// character in half (a String is always valid UTF-8).
BxStr *bx_str_slice(const BxStr *s, int64_t start, int64_t end) {
    if (start < 0 || end < start || end > s->len) bx_panic_msg("string slice out of range");
    if ((start < s->len && (s->data[start] & 0xC0) == 0x80) || (end < s->len && (s->data[end] & 0xC0) == 0x80))
        bx_panic_msg("string slice would cut a character in half");
    return str_from(s->data + start, end - start);
}

void *bx_list_new(int64_t refs, int64_t n);

// Splits on every `sep`. An empty separator gives the whole string as one item.
void *bx_str_split(const BxStr *s, const BxStr *sep) {
    BxList *l = bx_list_new(1, 0);
    if (sep->len == 0) {
        bx_list_push(l, str_from(s->data, s->len), 1);
        return l;
    }
    int64_t from = 0;
    for (;;) {
        int64_t i = str_index(s, sep, from);
        if (i < 0) break;
        bx_list_push(l, str_from(s->data + from, i - from), 1);
        from = i + sep->len;
    }
    bx_list_push(l, str_from(s->data + from, s->len - from), 1);
    return l;
}

BxStr *bx_str_trim(const BxStr *s) {
    int64_t a = 0, b = s->len;
    while (a < b && isspace((unsigned char)s->data[a])) a++;
    while (b > a && isspace((unsigned char)s->data[b - 1])) b--;
    return str_from(s->data + a, b - a);
}

BxStr *bx_str_lower(const BxStr *s) {
    BxStr *r = str_from(s->data, s->len);
    for (int64_t i = 0; i < r->len; i++) r->data[i] = (char)tolower((unsigned char)r->data[i]);
    return r;
}

BxStr *bx_str_upper(const BxStr *s) {
    BxStr *r = str_from(s->data, s->len);
    for (int64_t i = 0; i < r->len; i++) r->data[i] = (char)toupper((unsigned char)r->data[i]);
    return r;
}

BxStr *bx_str_replace(const BxStr *s, const BxStr *from, const BxStr *to) {
    if (from->len == 0) return str_from(s->data, s->len);
    int64_t count = 0;
    for (int64_t i = str_index(s, from, 0); i >= 0; i = str_index(s, from, i + from->len)) count++;
    BxStr *r = str_alloc(s->len + count * (to->len - from->len));
    char *p = r->data;
    int64_t pos = 0;
    for (int64_t i = str_index(s, from, 0); i >= 0; i = str_index(s, from, pos)) {
        memcpy(p, s->data + pos, (size_t)(i - pos));
        p += i - pos;
        memcpy(p, to->data, (size_t)to->len);
        p += to->len;
        pos = i + from->len;
    }
    memcpy(p, s->data + pos, (size_t)(s->len - pos));
    return r;
}

// Parses an optional sign and digits (surrounding spaces allowed). none if
// it is not a whole number or does not fit in an Int.
void *bx_str_to_int(const BxStr *s) {
    int64_t i = 0, n = s->len;
    while (i < n && isspace((unsigned char)s->data[i])) i++;
    while (n > i && isspace((unsigned char)s->data[n - 1])) n--;
    int neg = 0;
    if (i < n && (s->data[i] == '-' || s->data[i] == '+')) neg = s->data[i++] == '-';
    if (i == n) return NULL;
    uint64_t v = 0;
    for (; i < n; i++) {
        if (s->data[i] < '0' || s->data[i] > '9') return NULL;
        v = v * 10 + (uint64_t)(s->data[i] - '0');
        if (v > (uint64_t)INT64_MAX + 1) return NULL;
    }
    if (!neg && v > (uint64_t)INT64_MAX) return NULL;
    return bx_box(neg ? (int64_t)(0 - v) : (int64_t)v);
}

// ---------------------------------------------------------------- networking
// Blocking for now. With lightweight processes (milestone 4) these park the
// calling process instead of blocking the thread.

int64_t bx_net_listen(int64_t port) {
    if (port < 0 || port > 65535) return -1;
    signal(SIGPIPE, SIG_IGN); // a client hanging up must not kill the server
    int fd = socket(AF_INET6, SOCK_STREAM, 0);
    if (fd < 0) return -1;
    int on = 1, off = 0;
    setsockopt(fd, SOL_SOCKET, SO_REUSEADDR, &on, sizeof on);
    setsockopt(fd, IPPROTO_IPV6, IPV6_V6ONLY, &off, sizeof off); // IPv4 too
    struct sockaddr_in6 addr;
    memset(&addr, 0, sizeof addr);
    addr.sin6_family = AF_INET6;
    addr.sin6_addr = in6addr_any;
    addr.sin6_port = htons((uint16_t)port);
    if (bind(fd, (struct sockaddr *)&addr, sizeof addr) < 0 || listen(fd, 1024) < 0) {
        close(fd);
        return -1;
    }
    return fd;
}

int64_t bx_net_accept(int64_t fd) {
    for (;;) {
        int c = accept((int)fd, NULL, NULL);
        if (c >= 0) {
            int on = 1;
            setsockopt(c, SOL_SOCKET, SO_NOSIGPIPE, &on, sizeof on);
            return c;
        }
        if (errno != EINTR) return -1;
    }
}

// Up to `max` bytes as a String?; none on end of stream or error.
void *bx_net_read(int64_t fd, int64_t max) {
    if (max <= 0) max = 1;
    BxStr *s = str_alloc(max);
    ssize_t n;
    do {
        n = read((int)fd, s->data, (size_t)max);
    } while (n < 0 && errno == EINTR);
    if (n <= 0) {
        free(s);
        return NULL;
    }
    s->len = n;
    if (n < max) {
        BxStr *small = realloc(s, sizeof(BxStr) + (size_t)n); // keep memory small
        if (small) s = small;
    }
    return s;
}

int64_t bx_net_write(int64_t fd, const BxStr *data) {
    int64_t done = 0;
    while (done < data->len) {
        ssize_t n = write((int)fd, data->data + done, (size_t)(data->len - done));
        if (n < 0) {
            if (errno == EINTR) continue;
            return 0;
        }
        done += n;
    }
    return 1;
}

void bx_net_close(int64_t fd) { close((int)fd); }

// ---------------------------------------------------------------- printing

void bx_print_int(int64_t v) { printf("%lld", (long long)v); }

void bx_print_bool(int64_t v) { fputs(v ? "true" : "false", stdout); }

void bx_print_str(const BxStr *s) { fwrite(s->data, 1, (size_t)s->len, stdout); }

void bx_print_newline(void) { putchar('\n'); }

// ---------------------------------------------------------------- errors

// Called by compiled code on overflow, division by zero, bad index, etc.
// Exits with status 101 instead of continuing with a wrong result.
void bx_panic(const BxStr *msg, const BxStr *where) {
    fflush(stdout);
    fprintf(stderr, "panic: %.*s (at %.*s)\n", (int)msg->len, msg->data, (int)where->len, where->data);
    exit(101);
}

void bx_panic_msg(const char *msg) {
    fflush(stdout);
    fprintf(stderr, "panic: %s\n", msg);
    exit(101);
}
