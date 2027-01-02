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

BxStr *bx_text_from(const char *p, int64_t n); // url.c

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

/*
  The lines after the last chunk of a body: where what comes after them begins; -1, they
  aren't all here; -2, they're no header lines. A line feed alone is the end of a line for
  some proxies: they'd see the next request where this server sees one more of these lines.
*/
static inline int is_token(unsigned char c);
int64_t bx_http_trailer(const BxStr *buf, int64_t from) {
    const char *p = buf->data + from, *e = buf->data + buf->len;
    for (;;) {
        if (p == e || (e - p == 1 && *p == '\r')) return -1;
        if (e - p >= 2 && p[0] == '\r' && p[1] == '\n') return (int64_t)(p - buf->data) + 2;
        const char *c = p;
        while (c < e && is_token((unsigned char)*c)) c++;
        if (c == e) return -1;
        if (c == p || *c != ':') return -2;
        while (c < e && *c != '\r' && *c != '\n' && *c) c++;
        if (c == e || (*c == '\r' && c + 1 == e)) return -1;
        if (*c != '\r' || c[1] != '\n') return -2;
        p = c + 2;
    }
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

static inline __attribute__((always_inline)) int each_header(const char *p, const char *e, HeaderFn f, void *ctx) {
    const char *h = find_crlf(p, e); // skip the request line
    if (!h) return 0;
    h += 2;
    while (h < e) {
        const char *colon = h;
        while (colon < e && is_token((unsigned char)*colon)) colon++;
        if (colon == h && e - h >= 2 && h[0] == '\r' && h[1] == '\n') break; // the blank line that ends the head
        if (colon == h || colon == e || *colon != ':') return -1;
        const char *le = find_crlf(colon, e);
        if (!le) le = e;
        const char *v = colon + 1, *ve = le;
        while (v < ve && (*v == ' ' || *v == '\t')) v++;
        while (ve > v && (ve[-1] == ' ' || ve[-1] == '\t')) ve--;
        // A line feed alone, a carriage return alone or a NUL: another
        // server on the way may read it as the end of the line, and so see
        // other headers than this one does.
        unsigned bad = 0;
        for (const char *c = v; c < ve; c++) bad |= *c == '\n' || *c == '\r' || *c == 0;
        if (bad) return -1;
        int r = f(h, colon - h, v, ve - v, ctx);
        if (r) return r;
        h = le + 2;
    }
    return 0;
}

static int begins(const char *s, const char *word) {
    for (; *word; s++, word++)
        if (lower((unsigned char)*s) != (unsigned char)*word) return 0;
    return 1;
}

typedef struct {
    const char *name;
    int64_t len;
    const char *val;
    int64_t vlen;
} Find;

static int find_fn(const char *n, int64_t nl, const char *v, int64_t vl, void *ctx);

// Whether `a` is the host that the head p..e says in its Host line. When they aren't the
// same, a proxy may believe one and the program the other, so nothing is guessed.
static int same_host(const char *p, const char *e, const char *a, int64_t n, const char *port) {
    Find f = {"host", 4, NULL, 0};
    if (n == 0 || memchr(a, '@', (size_t)n)) return 0;
    if (each_header(p, e, find_fn, &f) != 1) return 1; // without one: bx_http_meta decides
    int64_t pl = (int64_t)strlen(port), m = f.vlen;
    if (n > pl && begins(a + n - pl, port)) n -= pl;
    if (m > pl && begins(f.val + m - pl, port)) m -= pl;
    if (m != n) return 0;
    for (int64_t i = 0; i < n; i++)
        if (lower((unsigned char)a[i]) != lower((unsigned char)f.val[i])) return 0;
    return 1;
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
    if (line_end - ver != 8 || memcmp(ver, "HTTP/1.", 7) != 0 || ver[7] < '0' || ver[7] > '9')
        return NULL;
    for (const char *c = p; c < sp1; c++)
        if (!is_token((unsigned char)*c)) return NULL;
    // They'd reach the program's logs and terminals as they are.
    for (const char *c = t; c < sp2; c++)
        if ((unsigned char)*c < 0x20 || *c == 0x7f) return NULL;
    // "GET http://shop.test/menu HTTP/1.1", as proxies write it: the same as
    // "GET /menu" with that Host (RFC 9112, 3.2.2).
    int64_t scheme = sp2 - t >= 7 && begins(t, "http://") ? 7 : sp2 - t >= 8 && begins(t, "https://") ? 8 : 0;
    int whole = scheme > 0, rooted = 1;
    if (whole) {
        const char *a = t + scheme, *ae = a;
        while (ae < sp2 && *ae != '/' && *ae != '?') ae++;
        if (!same_host(p, e, a, ae - a, scheme == 7 ? ":80" : ":443")) return NULL;
        t = ae;
        rooted = t < sp2 && *t == '/';
    }

    BxList *l = bx_list_new(1, 4);
    l->items[0] = intern(p, sp1 - p);
    const char *q = memchr(t, '?', (size_t)(sp2 - t));
    if (q) {
        l->items[1] = rooted ? bx_text_from(t, q - t) : bx_str_from("/", 1);
        l->items[2] = bx_text_from(q + 1, sp2 - q - 1);
    } else {
        l->items[1] = rooted ? bx_text_from(t, sp2 - t) : bx_str_from("/", 1);
        l->items[2] = bx_str_from("", 0);
    }
    l->items[3] = intern(ver, 8);
    return l;
}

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
    // each_header stops at the blank line that ends the head.
    return each_header(head->data, head->data + head->len, find_fn, f) == 1;
}

// The value of header `name` (any case) in `head`, or none.
void *bx_http_header(const BxStr *head, const BxStr *name) {
    Find f;
    if (!find_header(head, name->data, name->len, &f)) return NULL;
    return bx_str_from(f.val, f.vlen);
}

// Whether `head` has that header more than once, with different values: for a length,
// each reader would believe another one (RFC 9112, 6.3).
static int differs_fn(const char *n, int64_t nl, const char *v, int64_t vl, void *ctx) {
    Find *f = ctx, here = {f->name, f->len, NULL, 0};
    if (!find_fn(n, nl, v, vl, &here)) return 0;
    if (f->val && (f->vlen != vl || memcmp(f->val, v, (size_t)vl))) return 1;
    f->val = v;
    f->vlen = vl;
    return 0;
}

int64_t bx_http_header_differs(const BxStr *head, const BxStr *name) {
    Find f = {name->data, name->len, NULL, 0};
    return each_header(head->data, head->data + head->len, differs_fn, &f) == 1;
}

// The same for the head of a request that this server took: bx_http_meta has
// read every line of it already, so here a line that isn't the one is only
// skipped. (With a browser's 15 headers: 126 ns instead of 475.)
void *bx_http_request_header(const BxStr *head, const BxStr *name) {
    const int64_t n = name->len;
    // "Host: a" isn't a name, but it would fit the line "Host: a:80".
    for (int64_t i = 0; i < n; i++)
        if (!is_token((unsigned char)name->data[i])) return NULL;
    if (n == 0) return NULL;
    const unsigned char first = lower((unsigned char)name->data[0]);
    const char *p = head->data, *e = p + head->len;
    while ((p = find_crlf(p, e)) != NULL) {
        p += 2;
        if (e - p <= n || *p == '\r') return NULL; // too short for it, or the blank line at the end
        if (p[n] != ':' || lower((unsigned char)*p) != first) continue;
        int64_t i = 1;
        while (i < n && lower((unsigned char)p[i]) == lower((unsigned char)name->data[i])) i++;
        if (i < n) continue;
        const char *v = p + n + 1, *ve = find_crlf(v, e);
        if (!ve) ve = e;
        while (v < ve && (*v == ' ' || *v == '\t')) v++;
        while (ve > v && (ve[-1] == ' ' || ve[-1] == '\t')) ve--;
        return bx_str_from(v, ve - v);
    }
    return NULL;
}

typedef struct {
    int has_len, has_te;
    int close, stay; // what `Connection` says
    int bad; // two answers to how long the body is
    int hosts;
    const char *len, *te;
    int64_t lenn, ten;
} Meta;

static int eq_nocase(const char *a, int64_t n, const char *b);

static int meta_fn(const char *n, int64_t nl, const char *v, int64_t vl, void *ctx) {
    Meta *m = ctx;
    if (nl == 4 && eq_nocase(n, nl, "host")) {
        m->hosts++;
        return 0;
    }
    if (nl == 14) {
        static const char cl[] = "content-length";
        int same = 1;
        for (int i = 0; i < 14 && same; i++) same = lower((unsigned char)n[i]) == (unsigned char)cl[i];
        if (same) {
            // Twice the same length is harmless (RFC 9110, 8.6).
            if (m->has_len && (m->lenn != vl || memcmp(m->len, v, (size_t)vl) != 0)) m->bad = 1;
            m->has_len = 1, m->len = v, m->lenn = vl;
            return 0;
        }
    }
    if (nl == 17 && eq_nocase(n, nl, "transfer-encoding")) {
        if (m->has_te) m->bad = 1;
        m->has_te = 1, m->te = v, m->ten = vl;
        return 0;
    }
    if (nl == 10) {
        static const char cn[] = "connection";
        int same = 1;
        for (int i = 0; i < 10 && same; i++) same = lower((unsigned char)n[i]) == (unsigned char)cn[i];
        // A list, "TE, close", and there may be several.
        for (const char *e = v + vl; same && v < e;) {
            const char *comma = memchr(v, ',', (size_t)(e - v)), *end = comma ? comma : e, *next = comma ? comma + 1 : e;
            while (v < end && (*v == ' ' || *v == '\t')) v++;
            while (end > v && (end[-1] == ' ' || end[-1] == '\t')) end--;
            if (eq_nocase(v, end - v, "close")) m->close = 1;
            if (eq_nocase(v, end - v, "keep-alive")) m->stay = 1;
            v = next;
        }
    }
    return 0;
}

// One pass over the header lines of head buf[0..end]: checks every line
// and finds how long the body is and whether the connection stays open.
// Returns length * 2 + (1 if it stays open); for a body in chunks, -3 if it
// stays open and -2 if not; -1 if a line is malformed, or if the length is
// invalid or ambiguous. Ambiguous means that a proxy in front of this
// server could see the request end elsewhere, and so take what follows for
// another client's request ("request smuggling"): two different lengths, a
// length and chunks, an encoding other than `chunked`, or chunks in
// HTTP/1.0. Those are refused, never guessed (RFC 9112, 6.3).
int64_t bx_http_meta(const BxStr *buf, int64_t end, const BxStr *version) {
    Meta m = {0};
    if (each_header(buf->data, buf->data + end, meta_fn, &m) < 0 || m.bad) return -1;
    int64_t n = 0;
    if (m.has_len) {
        if (m.lenn == 0 || m.lenn > 15) return -1;
        for (int64_t i = 0; i < m.lenn; i++) {
            if (m.len[i] < '0' || m.len[i] > '9') return -1;
            n = n * 10 + (m.len[i] - '0');
        }
    }
    int old = version->len == 8 && memcmp(version->data, "HTTP/1.0", 8) == 0;
    if (m.has_te && (m.has_len || old || !eq_nocase(m.te, m.ten, "chunked"))) return -1;
    // Which site it's for is said once (RFC 9112, 3.2); HTTP/1.0 may leave it out.
    if (m.hosts > 1 || (m.hosts == 0 && !old)) return -1;
    int keep;
    keep = !m.close && (!old || m.stay);
    return m.has_te ? -2 - keep : n * 2 + keep;
}

// The size line of a body's chunk, at buf[at..]: "1a;name=value\r\n". Its
// size * 2048 + the line's length; -1 if it isn't all there yet; -2 if it's
// malformed. At most 1024 bytes long.
int64_t bx_http_chunk(const BxStr *buf, int64_t at) {
    const char *p = buf->data + at, *e = buf->data + buf->len;
    const char *line_end = find_crlf(p, e);
    if ((line_end ? line_end : e) - p > 1022) return -2;
    int64_t size = 0, digits = 0;
    const char *c = p;
    for (; c < e; c++, digits++) {
        int d = *c >= '0' && *c <= '9' ? *c - '0' : lower((unsigned char)*c) >= 'a' && lower((unsigned char)*c) <= 'f' ? lower((unsigned char)*c) - 'a' + 10 : -1;
        if (d < 0) break;
        if (digits == 10) return -2;
        size = size * 16 + d;
    }
    if (c < e && (digits == 0 || (*c != ';' && *c != '\r' && *c != ' ' && *c != '\t'))) return -2;
    if (!line_end) return -1;
    for (; c < line_end; c++)
        if (*c == '\n' || *c == '\r' || *c == 0) return -2;
    return size * 2048 + (line_end + 2 - p);
}

static int eq_nocase(const char *a, int64_t n, const char *b) {
    if ((int64_t)strlen(b) != n) return 0;
    for (int64_t i = 0; i < n; i++)
        if (lower((unsigned char)a[i]) != (unsigned char)b[i]) return 0;
    return 1;
}

static int nothing_fn(const char *n, int64_t nl, const char *v, int64_t vl, void *ctx) {
    (void)n, (void)nl, (void)v, (void)vl, (void)ctx;
    return 0;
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

// 1xx, 204 and 304 end with their head.
int64_t bx_http_no_body(int64_t code) { return code < 200 || code == 204 || code == 304; }

// Whether every line of an answer's head can be read. The client asked for one header
// after the other, and a broken line hid all that came behind it: the length, say.
int64_t bx_http_head_ok(const BxStr *head) {
    return each_header(head->data, head_end_of(head), nothing_fn, NULL) >= 0;
}

// What `flags` of an answer says.
enum {
    STAYS = 1,  // the connection stays open
    DATED = 2,  // with its Date (RFC 9110, 6.6.1)
    OLD = 4,    // an HTTP/1.0 client, which has to be told that it stays open
    LENGTH = 8, // `extra` has its Content-Length: for HEAD
};

// "Date: Fri, 01 Jan 2027 07:15:00 GMT\r\n", made once a second by each thread.
int64_t bx_time_wall_ns(void); // sched.c

static const char *date_line(void) {
    static _Thread_local char line[40];
    static _Thread_local time_t at = -1;
    time_t now = (time_t)(bx_time_wall_ns() / 1000000000); // (a seeded test's own clock)
    if (now != at) {
        static const char days[] = "SunMonTueWedThuFriSat", months[] = "JanFebMarAprMayJunJulAugSepOctNovDec";
        struct tm t;
        gmtime_r(&now, &t);
        snprintf(line, sizeof line, "Date: %.3s, %02d %.3s %04d %02d:%02d:%02d GMT\r\n", days + 3 * t.tm_wday, t.tm_mday,
                 months + 3 * t.tm_mon, (t.tm_year + 1900) % 10000, t.tm_hour, t.tm_min, t.tm_sec);
        at = now;
    }
    return line;
}

#define DATE_LEN 37

BxStr *bx_http_date_line(void) { return bx_str_from(date_line(), DATE_LEN); }

static const char *stay_line(int64_t flags) {
    return !(flags & STAYS) ? "Connection: close\r\n" : flags & OLD ? "Connection: keep-alive\r\n" : "";
}

static BxStr *bare(int64_t code, const BxStr *reason, const BxStr *extra, int64_t flags) {
    const char *close = stay_line(flags);
    int64_t cap = 64 + DATE_LEN + reason->len + extra->len;
    char *b = malloc((size_t)cap);
    if (!b) bx_fatal("out of memory");
    int n = snprintf(b, (size_t)cap, "HTTP/1.1 %lld ", (long long)code);
    memcpy(b + n, reason->data, (size_t)reason->len);
    n += (int)reason->len;
    memcpy(b + n, "\r\n", 2);
    n += 2;
    memcpy(b + n, extra->data, (size_t)extra->len);
    n += (int)extra->len;
    n += snprintf(b + n, (size_t)(cap - n), "%s%s\r\n", flags & DATED ? date_line() : "", close);
    BxStr *s = bx_str_from(b, n);
    free(b);
    return s;
}

// The whole response in one allocation, or (`with_body` 0) only its head.
static BxStr *response(int64_t code, const BxStr *reason, const BxStr *ctype, const BxStr *body,
                       const BxStr *extra, int64_t flags, int with_body) {
    // A client doesn't read a body after these: it would take one for the next
    // answer on the connection (RFC 9112, 6.3). Nor is there a length to tell.
    if (bx_http_no_body(code)) return bare(code, reason, extra, flags);
    char codes[24], lens[24];
    int cn = bx_fmt_int(codes, code), ln = bx_fmt_int(lens, body->len);
    const char *stay = stay_line(flags);
    int64_t stayn = (int64_t)strlen(stay), daten = flags & DATED ? DATE_LEN : 0;
    int64_t lengthn = flags & LENGTH ? 0 : 16 + ln + 2;
    int64_t total = 9 + cn + 1 + reason->len + 16 + ctype->len + 2 + lengthn + daten + extra->len + stayn + 2 + (with_body ? body->len : 0);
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
    PUT("\r\n", 2);
    if (lengthn) {
        PUT("Content-Length: ", 16);
        PUT(lens, ln);
        PUT("\r\n", 2);
    }
    if (daten) PUT(date_line(), DATE_LEN);
    PUT(extra->data, extra->len);
    PUT(stay, stayn);
    PUT("\r\n", 2);
    if (with_body) PUT(body->data, body->len);
#undef PUT
    return s;
}

BxStr *bx_http_response(int64_t code, const BxStr *reason, const BxStr *ctype, const BxStr *body,
                        const BxStr *extra, int64_t flags) {
    return response(code, reason, ctype, body, extra, flags, 1);
}

// The head alone, that says how long `body` is: for HEAD, and for a big body,
// which is sent from where it is instead of being copied behind its head.
BxStr *bx_http_response_head(int64_t code, const BxStr *reason, const BxStr *ctype, const BxStr *body,
                             const BxStr *extra, int64_t flags) {
    return response(code, reason, ctype, body, extra, flags, 0);
}

// Where `what` begins in `data`, from `from` on; -1 when it isn't there.
int64_t bx_http_find(const BxStr *data, const BxStr *what, int64_t from) {
    if (from < 0 || from > data->len) return -1;
    int64_t i = bx_find(data->data + from, data->len - from, what->data, what->len);
    return i < 0 ? -1 : from + i;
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

// The same as text: the head of a request or an answer, where bytes that
// aren't UTF-8 become U+FFFD.
BxStr *bx_http_text(const BxStr *s, int64_t from, int64_t to) {
    if (from < 0) from = 0;
    if (to > s->len) to = s->len;
    return from < to ? bx_text_from(s->data + from, to - from) : bx_str_from("", 0);
}
