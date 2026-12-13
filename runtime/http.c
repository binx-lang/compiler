// BinX runtime: the byte-level parts of HTTP/1.1, used by std/http.bx.
//
// A request keeps its raw head (request line + headers); headers are looked
// up in it on demand instead of being copied into a list for every request.

#include "bx.h"
#include <string.h>

// Immortal strings for the common methods and versions, so parsing them
// allocates nothing.
#define CONST_STR(name, text)                                                                     \
    static struct {                                                                               \
        BxHdr h;                                                                                  \
        int64_t len;                                                                              \
        char data[sizeof(text)];                                                                  \
    } name = {{RC_IMMORTAL, NULL}, sizeof(text) - 1, text}
CONST_STR(S_GET, "GET");
CONST_STR(S_POST, "POST");
CONST_STR(S_PUT, "PUT");
CONST_STR(S_DELETE, "DELETE");
CONST_STR(S_HEAD, "HEAD");
CONST_STR(S_PATCH, "PATCH");
CONST_STR(S_OPTIONS, "OPTIONS");
CONST_STR(S_HTTP11, "HTTP/1.1");
CONST_STR(S_HTTP10, "HTTP/1.0");

static BxStr *intern(const char *p, int64_t n) {
#define TRY(s)                                                                                    \
    if (n == s.len && memcmp(p, s.data, (size_t)n) == 0) return (BxStr *)&s;
    TRY(S_GET) TRY(S_POST) TRY(S_PUT) TRY(S_DELETE) TRY(S_HEAD) TRY(S_PATCH) TRY(S_OPTIONS)
    TRY(S_HTTP11) TRY(S_HTTP10)
#undef TRY
    return bx_str_from(p, n);
}

// Index just past the "\r\n\r\n" that ends a request head, or -1.
int64_t bx_http_head_end(const BxStr *buf) {
    const char *p = memmem(buf->data, (size_t)buf->len, "\r\n\r\n", 4);
    return p ? (int64_t)(p - buf->data) + 4 : -1;
}

static int is_token(unsigned char c) {
    return c > 0x20 && c < 0x7f && !strchr("()<>@,;:\\\"/[]?={}", c);
}

static inline unsigned char lower(unsigned char c) { return c >= 'A' && c <= 'Z' ? c + 32 : c; }

// Walks the header lines of a head: calls `f` with each name and trimmed
// value until it returns nonzero. Returns -1 if a line is malformed, else
// what `f` last returned (0 if every line was visited).
typedef int (*HeaderFn)(const char *name, int64_t nlen, const char *val, int64_t vlen, void *ctx);

static int each_header(const char *p, const char *e, HeaderFn f, void *ctx) {
    const char *h = memmem(p, (size_t)(e - p), "\r\n", 2); // skip the request line
    if (!h) return 0;
    h += 2;
    while (h < e) {
        const char *le = memmem(h, (size_t)(e - h), "\r\n", 2);
        if (!le) le = e;
        if (le == h) break; // the blank line that ends the head
        const char *colon = memchr(h, ':', (size_t)(le - h));
        if (!colon || colon == h) return -1;
        for (const char *c = h; c < colon; c++)
            if (!is_token((unsigned char)*c)) return -1;
        const char *v = colon + 1, *ve = le;
        while (v < ve && (*v == ' ' || *v == '\t')) v++;
        while (ve > v && (ve[-1] == ' ' || ve[-1] == '\t')) ve--;
        int r = f(h, colon - h, v, ve - v, ctx);
        if (r) return r;
        h = le + 2;
    }
    return 0;
}

static int no_op(const char *n, int64_t nl, const char *v, int64_t vl, void *ctx) {
    (void)n, (void)nl, (void)v, (void)vl, (void)ctx;
    return 0;
}

// Parses the request line of the head buf[0..end] into
//   [method, path, query, version]
// and checks every header line. NULL (none) if malformed.
void *bx_http_parse_head(const BxStr *buf, int64_t end) {
    const char *p = buf->data, *e = buf->data + end;
    const char *line_end = memmem(p, (size_t)(e - p), "\r\n", 2);
    if (!line_end) return NULL;

    // METHOD SP target SP version
    const char *sp1 = memchr(p, ' ', (size_t)(line_end - p));
    if (!sp1 || sp1 == p) return NULL;
    const char *t = sp1 + 1;
    const char *sp2 = memchr(t, ' ', (size_t)(line_end - t));
    if (!sp2 || sp2 == t) return NULL;
    const char *ver = sp2 + 1;
    if (line_end - ver != 8 || memcmp(ver, "HTTP/1.", 7) != 0) return NULL;
    for (const char *c = p; c < sp1; c++)
        if (!is_token((unsigned char)*c)) return NULL;
    if (each_header(p, e, no_op, NULL) < 0) return NULL;

    BxList *l = bx_list_new(1, 4);
    l->items[0] = intern(p, sp1 - p);
    const char *q = memchr(t, '?', (size_t)(sp2 - t));
    if (q) {
        l->items[1] = bx_str_from(t, q - t);
        l->items[2] = bx_str_from(q + 1, sp2 - q - 1);
    } else {
        l->items[1] = bx_str_from(t, sp2 - t);
        l->items[2] = bx_str_from("", 0);
    }
    l->items[3] = intern(ver, 8);
    return l;
}

typedef struct {
    const char *name;
    int64_t len;
    const char *val;
    int64_t vlen;
} Find;

static int find_fn(const char *n, int64_t nl, const char *v, int64_t vl, void *ctx) {
    Find *f = ctx;
    if (nl != f->len) return 0;
    for (int64_t i = 0; i < nl; i++)
        if (lower((unsigned char)n[i]) != lower((unsigned char)f->name[i])) return 0;
    f->val = v;
    f->vlen = vl;
    return 1;
}

static const char *head_end_of(const BxStr *head) {
    const char *e = memmem(head->data, (size_t)head->len, "\r\n\r\n", 4);
    return e ? e + 2 : head->data + head->len;
}

static int find_header(const BxStr *head, const char *name, int64_t len, Find *f) {
    f->name = name;
    f->len = len;
    return each_header(head->data, head_end_of(head), find_fn, f) == 1;
}

// The value of header `name` (any case) in `head`, or none.
void *bx_http_header(const BxStr *head, const BxStr *name) {
    Find f;
    if (!find_header(head, name->data, name->len, &f)) return NULL;
    return bx_str_from(f.val, f.vlen);
}

// Content-Length: 0 if absent, -1 if invalid.
int64_t bx_http_content_length(const BxStr *head) {
    Find f;
    if (!find_header(head, "content-length", 14, &f)) return 0;
    if (f.vlen == 0 || f.vlen > 15) return -1;
    int64_t n = 0;
    for (int64_t i = 0; i < f.vlen; i++) {
        if (f.val[i] < '0' || f.val[i] > '9') return -1;
        n = n * 10 + (f.val[i] - '0');
    }
    return n;
}

static int eq_nocase(const char *a, int64_t n, const char *b) {
    if ((int64_t)strlen(b) != n) return 0;
    for (int64_t i = 0; i < n; i++)
        if (lower((unsigned char)a[i]) != (unsigned char)b[i]) return 0;
    return 1;
}

// Should the connection stay open after this request?
int64_t bx_http_keep_alive(const BxStr *head, const BxStr *version) {
    Find f;
    int has = find_header(head, "connection", 10, &f);
    if (version->len == 8 && memcmp(version->data, "HTTP/1.0", 8) == 0) return has && eq_nocase(f.val, f.vlen, "keep-alive");
    return !(has && eq_nocase(f.val, f.vlen, "close"));
}

static int collect_fn(const char *n, int64_t nl, const char *v, int64_t vl, void *ctx) {
    BxStr *name = bx_str_alloc(nl);
    for (int64_t i = 0; i < nl; i++) name->data[i] = (char)lower((unsigned char)n[i]);
    bx_list_push(ctx, name, 1);
    bx_list_push(ctx, bx_str_from(v, vl), 1);
    return 0;
}

// Every header as [name1, value1, name2, value2, ...], names lowercased.
void *bx_http_header_pairs(const BxStr *head) {
    BxList *l = bx_list_new(1, 0);
    each_header(head->data, head_end_of(head), collect_fn, l);
    return l;
}

// The whole response in one allocation.
BxStr *bx_http_response(int64_t code, const BxStr *reason, const BxStr *ctype, const BxStr *body,
                        const BxStr *extra, int64_t keep_alive) {
    char codes[24], lens[24];
    int cn = bx_fmt_int(codes, code), ln = bx_fmt_int(lens, body->len);
    static const char close_hdr[] = "Connection: close\r\n";
    int64_t closen = keep_alive ? 0 : (int64_t)sizeof close_hdr - 1;
    int64_t total = 9 + cn + 1 + reason->len + 16 + ctype->len + 18 + ln + 2 + extra->len + closen + 2 + body->len;
    BxStr *s = bx_str_alloc(total);
    char *o = s->data;
#define PUT(p, n)                                                                                 \
    do {                                                                                          \
        memcpy(o, p, (size_t)(n));                                                                \
        o += (n);                                                                                 \
    } while (0)
    PUT("HTTP/1.1 ", 9);
    PUT(codes, cn);
    PUT(" ", 1);
    PUT(reason->data, reason->len);
    PUT("\r\nContent-Type: ", 16);
    PUT(ctype->data, ctype->len);
    PUT("\r\nContent-Length: ", 18);
    PUT(lens, ln);
    PUT("\r\n", 2);
    PUT(extra->data, extra->len);
    PUT(close_hdr, closen);
    PUT("\r\n", 2);
    PUT(body->data, body->len);
#undef PUT
    return s;
}

// Bytes from..to of s (clamped), without the UTF-8 boundary check of
// String.slice: request bodies are raw bytes from the network.
BxStr *bx_http_bytes(const BxStr *s, int64_t from, int64_t to) {
    if (from < 0) from = 0;
    if (to > s->len) to = s->len;
    if (to < from) to = from;
    if (from == 0 && to == s->len) return bx_retain((void *)s);
    return bx_str_from(s->data + from, to - from);
}
