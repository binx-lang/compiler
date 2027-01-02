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

// How many bytes the UTF-8 letter at `p` takes, with `whole` set to 1. When
// it isn't one, `whole` is 0 and the bytes are those that began a letter: one
// broken letter becomes one replacement character, as in browsers, PHP and
// Rust (Unicode 16, section 3.9, "maximal subparts").
static int64_t letter(const char *p, int64_t left, int *whole) {
    unsigned char c = (unsigned char)*p, low = 0x80, high = 0xBF;
    int64_t n = c < 0x80 ? 1 : c >= 0xC2 && c < 0xE0 ? 2 : c >= 0xE0 && c < 0xF0 ? 3 : c >= 0xF0 && c < 0xF5 ? 4 : 0;
    *whole = n > 0;
    if (n < 2) return 1;
    // What the second byte can't be: a letter written too long, half of a
    // pair of UTF-16, or one past the last letter.
    if (c == 0xE0) low = 0xA0;
    if (c == 0xED) high = 0x9F;
    if (c == 0xF0) low = 0x90;
    if (c == 0xF4) high = 0x8F;
    for (int64_t i = 1; i < n; i++, low = 0x80, high = 0xBF) {
        if (i < left && (unsigned char)p[i] >= low && (unsigned char)p[i] <= high) continue;
        *whole = 0;
        return i;
    }
    return n;
}

// p[0..n] as text, which wasn't UTF-8 as it is.
static BxStr *repaired(const char *p, int64_t n) {
    int64_t len = 0;
    int whole;
    for (int64_t i = 0; i < n;) {
        int64_t l = letter(p + i, n - i, &whole);
        len += whole ? l : 3;
        i += l;
    }
    BxStr *r = bx_str_alloc(len);
    char *out = r->data;
    for (int64_t i = 0; i < n;) {
        int64_t l = letter(p + i, n - i, &whole);
        memcpy(out, whole ? p + i : "\xef\xbf\xbd", (size_t)(whole ? l : 3));
        out += whole ? l : 3;
        i += l;
    }
    return r;
}

static BxStr *readable(const char *p, int64_t n) {
    return bx_utf8_valid((const unsigned char *)p, n) ? bx_str_from(p, n) : repaired(p, n);
}

// The same, for the bytes the system gives: arguments, variables, names.
BxStr *bx_text_from(const char *p, int64_t n) { return readable(p, n); }

// How many of the n bytes at `p` hold whole letters: fewer than n when the
// last letter is cut, and its other bytes may still come.
int64_t bx_text_whole(const char *p, int64_t n) {
    for (int64_t back = 1; back <= 3 && back <= n; back++) {
        unsigned char c = (unsigned char)p[n - back];
        if (c < 0x80) return n;
        if (c < 0xC0) continue; // the inside of a letter
        int64_t size = c >= 0xF0 ? 4 : c >= 0xE0 ? 3 : 2;
        return size > back ? n - back : n;
    }
    return n;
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

/*
  Whether a cookie's name is written with a `%` code for a letter, a digit or one of
  `-_.~`, which needs none. Nobody writes them so by accident: browsers let only a secure
  site of that very name set a cookie that begins with `__Host-` or `__Secure-`, and take
  `__%48ost-` from anybody. So such a name is only what it says.
*/
static int disguised(const char *p, int64_t n) {
    for (int64_t i = 0; i + 2 < n; i++) {
        if (p[i] != '%') continue;
        int a = digit(p[i + 1]), b = digit(p[i + 2]);
        if (a < 0 || b < 0) continue;
        int c = a * 16 + b;
        if ((c >= 'a' && c <= 'z') || (c >= 'A' && c <= 'Z') || (c >= '0' && c <= '9') || c == '-' || c == '_' || c == '.' || c == '~') return 1;
    }
    return 0;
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
        if (eq < stop && is_named(at, eq - at, name, 0) && (eq - at == name->len || !disguised(at, eq - at))) {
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

// ---------------------------------------------------------------- forms

/*
  A form as JSON for a type, the quick way: for a type with plain fields and a
  form with nothing unusual in it. NULL for anything else, a mistake in the
  form included: then std/http.bx's Filler does it, which knows every case and
  says what's wrong. So this never decides that a form is bad, and what it
  does write is what Filler would.
*/
enum { FLAT_PAIRS = 24, FLAT_BYTES = 4096 };

typedef struct {
    const char *name, *value;
    int64_t name_len, value_len;
} Sent;

static int blank(const char *p, int64_t n) {
    for (int64_t i = 0; i < n; i++)
        if (p[i] != ' ' && (p[i] < '\t' || p[i] > '\r')) return 0;
    return 1;
}

// A number written the one way JSON has it too, and short enough to be exact:
// "12", "-3", and with a `point` "19.90".
static int plain_number(const char *p, int64_t n, int point) {
    int64_t i = n > 0 && p[0] == '-', first = i;
    while (i < n && p[i] >= '0' && p[i] <= '9') i++;
    if (i == first || i - first > 15 || (p[first] == '0' && i - first > 1) || (p[0] == '-' && p[1] == '0')) return 0;
    if (i == n) return 1;
    if (!point || p[i] != '.' || n - i < 2 || n > 16) return 0;
    for (i++; i < n; i++)
        if (p[i] < '0' || p[i] > '9') return 0;
    return 1;
}

static int is_word(const char *p, int64_t n, const char *word) {
    return n == (int64_t)strlen(word) && memcmp(p, word, (size_t)n) == 0;
}

// Writes a value of the type `kind` at `out`: where it ends, or NULL. It takes
// at most 6 bytes for each of the value's, and 2.
static char *flat_value(char *out, char kind, const Sent *s) {
    static const char hex[] = "0123456789abcdef";
    const char *p = s->value;
    int64_t n = s->value_len;
    if (kind == 's') {
        *out++ = '"';
        for (int64_t i = 0; i < n; i++) {
            unsigned char c = (unsigned char)p[i];
            if (c >= 0x20 && c != '"' && c != '\\') {
                *out++ = (char)c;
                continue;
            }
            memcpy(out, "\\u00", 4);
            out[4] = hex[c >> 4];
            out[5] = hex[c & 15];
            out += 6;
        }
        *out++ = '"';
        return out;
    }
    if (kind == 'b') {
        int yes = is_word(p, n, "on") || is_word(p, n, "1") || is_word(p, n, "true");
        if (!yes && !is_word(p, n, "0") && !is_word(p, n, "false")) return NULL;
        memcpy(out, yes ? "true" : "false", yes ? 4 : 5);
        return out + (yes ? 4 : 5);
    }
    if (!(kind == 'i' || kind == 'd' || kind == 'f') || !plain_number(p, n, kind != 'i')) return NULL;
    memcpy(out, p, (size_t)n);
    return out + n;
}

// An enum's type is `e32["a","b","must be one of a, b"]`, 32 being the length
// of the list. Is `s` one of its texts, `t` being at the `[`? (One written with
// a code, like \", isn't found: Filler reads those.)
static int is_text_of(const char *t, const Sent *s) {
    if (memchr(s->value, '"', (size_t)s->value_len) || memchr(s->value, '\\', (size_t)s->value_len)) return 0;
    for (;;) {
        const char *text = t + 2;
        for (t = text; *t != '"'; t++) t += *t == '\\';
        // (The last one says what's wrong.)
        if (*++t == ']') return 0;
        if (t - 1 - text == s->value_len && memcmp(text, s->value, (size_t)s->value_len) == 0) return 1;
    }
}

BxStr *bx_url_flat(const BxStr *pairs, const BxStr *shape) {
    if (pairs->len > FLAT_BYTES || shape->len > FLAT_BYTES) return NULL;
    Sent sent[FLAT_PAIRS];
    char read[FLAT_BYTES];
    int64_t used = 0, count = 0, fields = 0;
    const char *at = pairs->data, *end = at + pairs->len;
    for (const char *stop; at < end; at = stop + 1) {
        stop = until(at, end, '&');
        if (stop == at) continue;
        // (Empty ones too: the limit on how many counts every one.)
        if (fields++ == FLAT_PAIRS) return NULL;
        const char *eq = until(at, stop, '='), *from = eq < stop ? eq + 1 : stop;
        Sent *s = &sent[count];
        s->name = read + used;
        s->name_len = decode_into(read + used, at, eq - at, 1);
        used += s->name_len;
        s->value = read + used;
        s->value_len = decode_into(read + used, from, stop - from, 1);
        used += s->value_len;
        if (!bx_utf8_valid((const unsigned char *)s->name, s->name_len) ||
            !bx_utf8_valid((const unsigned char *)s->value, s->value_len))
            return NULL;
        if (memchr(s->name, '[', (size_t)s->name_len)) return NULL;
        count += !blank(s->value, s->value_len); // left empty: not sent
    }

    // Each value is written once at most, in 6 times its length. A field takes
    // 3 bytes and its name in the shape, and 11 and its name in the JSON.
    BxStr *r = bx_str_alloc(6 * used + 4 * shape->len + 2);
    char *out = r->data;
    const char *t = shape->data, *shape_end = t + shape->len;
    int first = 1;
    if (t == shape_end || *t++ != '{') goto other;
    *out++ = '{';
    while (t < shape_end && *t != '}') {
        int has_default = *t++ == '~';
        const char *name = t, *space = until(t, shape_end, ' ');
        int64_t name_len = space - name;
        t = space + 1;
        int optional = t < shape_end && *t == '?';
        t += optional;
        char kind = t < shape_end ? *t++ : 0;
        const char *texts = t;
        if (kind == 'e') {
            int64_t length = 0;
            for (; *t != '['; t++) length = length * 10 + (*t - '0');
            texts = t;
            t += length;
        } else if (kind != 's' && kind != 'b' && kind != 'i' && kind != 'd' && kind != 'f') goto other;
        const Sent *s = NULL;
        for (int64_t i = count - 1; i >= 0 && !s; i--)
            if (sent[i].name_len == name_len && memcmp(sent[i].name, name, (size_t)name_len) == 0) s = &sent[i];
        if (!s && has_default) continue;
        if (!s && !optional && kind != 'b') goto other; // required
        if (!first) *out++ = ',';
        first = 0;
        *out++ = '"';
        memcpy(out, name, (size_t)name_len);
        out += name_len;
        *out++ = '"';
        *out++ = ':';
        if (s) {
            if (kind == 'e' && !is_text_of(texts, s)) goto other;
            if (!(out = flat_value(out, kind == 'e' ? 's' : kind, s))) goto other;
        } else {
            memcpy(out, optional ? "null" : "false", optional ? 4 : 5);
            out += optional ? 4 : 5;
        }
    }
    *out++ = '}';
    r->len = out - r->data;
    return r;
other:
    bx_release(r);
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
