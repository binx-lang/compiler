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

// The next "\r\n" in p..e, or NULL. memchr is vectorized; memmem with a
// two-byte needle is far slower (it was most of the time spent per request).
static inline const char *find_crlf(const char *p, const char *e) {
    while (p < e) {
        const char *r = memchr(p, '\r', (size_t)(e - p));
        if (!r || r + 1 >= e) return NULL;
        if (r[1] == '\n') return r;
        p = r + 1;
    }
    return NULL;
}

// Index just past the "\r\n\r\n" that ends a request head, or -1.
int64_t bx_http_head_end(const BxStr *buf) {
    const char *p = buf->data, *e = buf->data + buf->len;
    while ((p = find_crlf(p, e)) != NULL) {
        if (e - p >= 4 && p[2] == '\r' && p[3] == '\n') return (int64_t)(p - buf->data) + 4;
        p += 2;
    }
    return -1;
}

// HTTP token characters (RFC 9110): visible ASCII except separators.
static const unsigned char TOKEN[256] = {
    ['!'] = 1, ['#'] = 1, ['$'] = 1, ['%'] = 1, ['&'] = 1, ['\''] = 1, ['*'] = 1, ['+'] = 1,
    ['-'] = 1, ['.'] = 1, ['^'] = 1, ['_'] = 1, ['`'] = 1, ['|'] = 1, ['~'] = 1,
    ['0'] = 1, ['1'] = 1, ['2'] = 1, ['3'] = 1, ['4'] = 1, ['5'] = 1, ['6'] = 1, ['7'] = 1, ['8'] = 1, ['9'] = 1,
    ['A'] = 1, ['B'] = 1, ['C'] = 1, ['D'] = 1, ['E'] = 1, ['F'] = 1, ['G'] = 1, ['H'] = 1, ['I'] = 1,
    ['J'] = 1, ['K'] = 1, ['L'] = 1, ['M'] = 1, ['N'] = 1, ['O'] = 1, ['P'] = 1, ['Q'] = 1, ['R'] = 1,
    ['S'] = 1, ['T'] = 1, ['U'] = 1, ['V'] = 1, ['W'] = 1, ['X'] = 1, ['Y'] = 1, ['Z'] = 1,
    ['a'] = 1, ['b'] = 1, ['c'] = 1, ['d'] = 1, ['e'] = 1, ['f'] = 1, ['g'] = 1, ['h'] = 1, ['i'] = 1,
    ['j'] = 1, ['k'] = 1, ['l'] = 1, ['m'] = 1, ['n'] = 1, ['o'] = 1, ['p'] = 1, ['q'] = 1, ['r'] = 1,
    ['s'] = 1, ['t'] = 1, ['u'] = 1, ['v'] = 1, ['w'] = 1, ['x'] = 1, ['y'] = 1, ['z'] = 1,
};

static inline int is_token(unsigned char c) { return TOKEN[c]; }

static inline unsigned char lower(unsigned char c) { return c >= 'A' && c <= 'Z' ? c + 32 : c; }

// Walks the header lines of a head: calls `f` with each name and trimmed
// value until it returns nonzero. Returns -1 if a line is malformed, else
// what `f` last returned (0 if every line was visited).
typedef int (*HeaderFn)(const char *name, int64_t nlen, const char *val, int64_t vlen, void *ctx);

static int each_header(const char *p, const char *e, HeaderFn f, void *ctx) {
    const char *h = find_crlf(p, e); // skip the request line
    if (!h) return 0;
    h += 2;
    while (h < e) {
        const char *le = find_crlf(h, e);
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

// Parses the request line of the head buf[0..end] into
//   [method, path, query, version]
// NULL (none) if malformed. The header lines are checked by bx_http_meta.
void *bx_http_parse_head(const BxStr *buf, int64_t end) {
    const char *p = buf->data, *e = buf->data + end;
    const char *line_end = find_crlf(p, e);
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
    (void)e;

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

typedef struct {
    int has_len, has_conn;
    const char *len, *conn;
    int64_t lenn, connn;
} Meta;

static int meta_fn(const char *n, int64_t nl, const char *v, int64_t vl, void *ctx) {
    Meta *m = ctx;
    if (nl == 14 && !m->has_len) {
        static const char cl[] = "content-length";
        int same = 1;
        for (int i = 0; i < 14 && same; i++) same = lower((unsigned char)n[i]) == (unsigned char)cl[i];
        if (same) {
            m->has_len = 1, m->len = v, m->lenn = vl;
            return 0;
        }
    }
    if (nl == 10 && !m->has_conn) {
        static const char cn[] = "connection";
        int same = 1;
        for (int i = 0; i < 10 && same; i++) same = lower((unsigned char)n[i]) == (unsigned char)cn[i];
        if (same) m->has_conn = 1, m->conn = v, m->connn = vl;
    }
    return 0;
}

static int eq_nocase(const char *a, int64_t n, const char *b);

// One pass over the header lines of head buf[0..end]: checks every line
// and finds Content-Length and Connection (the first of each, as `header`
// does). Returns -1 if a line is malformed or Content-Length is invalid,
// else length * 2 + (1 if the connection stays open). Replaces three
// separate scans (checking, bx_http_content_length, bx_http_keep_alive).
int64_t bx_http_meta(const BxStr *buf, int64_t end, const BxStr *version) {
    Meta m = {0};
    if (each_header(buf->data, buf->data + end, meta_fn, &m) < 0) return -1;
    int64_t n = 0;
    if (m.has_len) {
        if (m.lenn == 0 || m.lenn > 15) return -1;
        for (int64_t i = 0; i < m.lenn; i++) {
            if (m.len[i] < '0' || m.len[i] > '9') return -1;
            n = n * 10 + (m.len[i] - '0');
        }
    }
    int keep;
    if (version->len == 8 && memcmp(version->data, "HTTP/1.0", 8) == 0) keep = m.has_conn && eq_nocase(m.conn, m.connn, "keep-alive");
    else keep = !(m.has_conn && eq_nocase(m.conn, m.connn, "close"));
    return n * 2 + keep;
}

static int eq_nocase(const char *a, int64_t n, const char *b) {
    if ((int64_t)strlen(b) != n) return 0;
    for (int64_t i = 0; i < n; i++)
        if (lower((unsigned char)a[i]) != (unsigned char)b[i]) return 0;
    return 1;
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

// http.bytes: binary data as a response body, as it is (a body is only
// ever written out, never read as text). Shared, not copied.
BxStr *bx_http_raw(const BxStr *data) { return bx_retain((void *)data); }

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
