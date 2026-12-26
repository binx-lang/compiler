/*
  url.c: the values in an address, a form or a Cookie header (std/url.bx),
  and the parts of a path (std/http.bx).

  All of it comes from strangers, so every read stays inside the text's
  length and nothing here can fail: a `%` that isn't part of a code stays as
  it is, and bytes that aren't UTF-8 become the replacement character.
*/
#include "bx.h"

#include <string.h>

int bx_utf8_valid(const unsigned char *p, int64_t n);

// ---------------------------------------------------------------- text

// How many bytes the UTF-8 letter at `p` takes; 0 when there isn't one.
static int64_t letter(const char *p, int64_t left) {
    unsigned char c = (unsigned char)*p;
    int64_t n = c < 128 ? 1 : c >= 194 && c < 224 ? 2 : c >= 224 && c < 240 ? 3 : c >= 240 && c < 245 ? 4 : 0;
    return n && n <= left && bx_utf8_valid((const unsigned char *)p, n) ? n : 0;
}

// p[0..n] as text, which wasn't UTF-8 as it is.
static BxStr *repaired(const char *p, int64_t n) {
    int64_t len = 0;
    for (int64_t i = 0, l; i < n; i += l ? l : 1) {
        l = letter(p + i, n - i);
        len += l ? l : 3;
    }
    BxStr *r = bx_str_alloc(len);
    char *out = r->data;
    for (int64_t i = 0, l; i < n; i += l ? l : 1) {
        l = letter(p + i, n - i);
        memcpy(out, l ? p + i : "\xef\xbf\xbd", (size_t)(l ? l : 3));
        out += l ? l : 3;
    }
    return r;
}

static BxStr *readable(const char *p, int64_t n) {
    return bx_utf8_valid((const unsigned char *)p, n) ? bx_str_from(p, n) : repaired(p, n);
}

static int digit(char c) {
    return c >= '0' && c <= '9' ? c - '0' : c >= 'A' && c <= 'F' ? c - 'A' + 10 : c >= 'a' && c <= 'f' ? c - 'a' + 10 : -1;
}

static int coded(const char *p, int64_t n, int plus) {
    for (int64_t i = 0; i < n; i++)
        if (p[i] == '%' || (plus && p[i] == '+')) return 1;
    return 0;
}

// Reads the `%` codes of p[0..n] into `out`, which has room for n bytes, and
// `+` as a space when `plus`. Gives how many bytes it wrote.
static int64_t decode_into(char *out, const char *p, int64_t n, int plus) {
    int64_t o = 0;
    for (int64_t i = 0; i < n; i++) {
        int high, low;
        if (p[i] == '%' && i + 2 < n && (high = digit(p[i + 1])) >= 0 && (low = digit(p[i + 2])) >= 0) {
            out[o++] = (char)(high * 16 + low);
            i += 2;
        } else {
            out[o++] = plus && p[i] == '+' ? ' ' : p[i];
        }
    }
    return o;
}

static BxStr *decoded(const char *p, int64_t n, int plus) {
    if (!coded(p, n, plus)) return readable(p, n);
    char small[512];
    char *to = n <= (int64_t)sizeof small ? small : bx_alloc((size_t)n);
    BxStr *r = readable(to, decode_into(to, p, n, plus));
    if (to != small) bx_free(to);
    return r;
}

// The bytes as text.
BxStr *bx_url_text(const BxStr *s) {
    if (bx_utf8_valid((const unsigned char *)s->data, s->len)) return bx_retain((void *)s);
    return repaired(s->data, s->len);
}

BxStr *bx_url_decode(const BxStr *s) {
    if (!coded(s->data, s->len, 0)) return bx_retain((void *)s);
    return decoded(s->data, s->len, 0);
}

// ---------------------------------------------------------------- values

static const char *until(const char *p, const char *end, char c) {
    const char *f = p < end ? memchr(p, c, (size_t)(end - p)) : NULL;
    return f ? f : end;
}

// Whether p[0..n] is `name`, written plainly or with codes.
static int is_named(const char *p, int64_t n, const BxStr *name, int plus) {
    if (n < name->len) return 0;
    if (n == name->len && memcmp(p, name->data, (size_t)n) == 0) return 1;
    if (!coded(p, n, plus)) return 0;
    BxStr *read = decoded(p, n, plus);
    int same = read->len == name->len && memcmp(read->data, name->data, (size_t)read->len) == 0;
    bx_release(read);
    return same;
}

// The last value called `name` in "page=2&city=Laval", read; NULL for none.
BxStr *bx_url_pair(const BxStr *pairs, const BxStr *name) {
    const char *at = pairs->data, *end = at + pairs->len, *from = NULL, *to = NULL;
    while (at < end) {
        const char *stop = until(at, end, '&'), *eq = until(at, stop, '=');
        if (stop > at && is_named(at, eq - at, name, 1)) {
            from = eq < stop ? eq + 1 : stop;
            to = stop;
        }
        at = stop + 1;
    }
    return from ? decoded(from, to - from, 1) : NULL;
}

// Every name and value in them, in turn: name, value, name, value...
void *bx_url_pairs(const BxStr *pairs) {
    BxList *l = bx_list_new(1, 0);
    const char *at = pairs->data, *end = at + pairs->len;
    while (at < end) {
        const char *stop = until(at, end, '&'), *eq = until(at, stop, '=');
        if (stop > at) {
            const char *from = eq < stop ? eq + 1 : stop;
            bx_list_push(l, decoded(at, eq - at, 1), 1);
            bx_list_push(l, decoded(from, stop - from, 1), 1);
        }
        at = stop + 1;
    }
    return l;
}

// The first cookie called `name` in "theme=dark; id=7", read: a browser sends
// the closest path's first. NULL for none.
BxStr *bx_url_cookie(const BxStr *header, const BxStr *name) {
    const char *at = header->data, *end = at + header->len;
    while (at < end) {
        if (*at == ' ') {
            at++;
            continue;
        }
        const char *stop = until(at, end, ';'), *eq = until(at, stop, '=');
        if (eq < stop && is_named(at, eq - at, name, 0)) {
            const char *from = eq + 1;
            // Some servers write them in quotes.
            if (stop - from >= 2 && *from == '"' && stop[-1] == '"') {
                from++;
                stop--;
            }
            return decoded(from, stop - from, 0);
        }
        at = stop + 1;
    }
    return NULL;
}

// ---------------------------------------------------------------- paths

// The next part of a path from *at on, past the slashes before it: its
// length, 0 at the end.
static int64_t next_part(const char **at, const char *end) {
    while (*at < end && **at == '/') ++*at;
    return until(*at, end, '/') - *at;
}

// What `path` has where `route` has `{name}`, or `{name...}`, read; NULL when
// the route has neither.
BxStr *bx_url_part(const BxStr *route, const BxStr *path, const BxStr *name) {
    const char *want = route->data, *want_end = want + route->len;
    const char *got = path->data, *got_end = got + path->len;
    for (int64_t n, m; (n = next_part(&want, want_end)) > 0; want += n, got += m) {
        m = next_part(&got, got_end);
        int64_t inside = n - 2 - name->len;
        if (inside < 0 || want[0] != '{' || want[n - 1] != '}' || memcmp(want + 1, name->data, (size_t)name->len) != 0)
            continue;
        if (inside == 0 && m > 0) return decoded(got, m, 0);
        if (inside != 3 || memcmp(want + n - 4, "...", 3) != 0) continue;
        // The rest, with one slash between two parts.
        char *rest = bx_alloc((size_t)(got_end - got) + 1);
        int64_t len = 0;
        for (; m > 0; got += m, m = next_part(&got, got_end)) {
            if (len) rest[len++] = '/';
            memcpy(rest + len, got, (size_t)m);
            len += m;
        }
        BxStr *r = decoded(rest, len, 0);
        bx_free(rest);
        return r;
    }
    return NULL;
}
