// BinX runtime: the byte-level parts of HTTP/1.1 parsing, used by std/http.bx.

#include "bx.h"
#include <string.h>

// Index just past the "\r\n\r\n" that ends a request head, or -1.
int64_t bx_http_head_end(const BxStr *buf) {
    const char *p = memmem(buf->data, (size_t)buf->len, "\r\n\r\n", 4);
    return p ? (int64_t)(p - buf->data) + 4 : -1;
}

static int is_token(unsigned char c) {
    return c > 0x20 && c < 0x7f && !strchr("()<>@,;:\\\"/[]?={}", c);
}

// Parses a request head (bytes 0..end of buf) into
//   [method, path, query, version, name1, value1, name2, value2, ...]
// with header names lowercased and values trimmed. NULL (none) if malformed.
void *bx_http_parse_head(const BxStr *buf, int64_t end) {
    const char *p = buf->data, *e = buf->data + end - 2; // up to the final CRLF
    const char *line_end = memmem(p, (size_t)(e - p), "\r\n", 2);
    if (!line_end) line_end = e;

    // Request line: METHOD SP target SP version
    const char *sp1 = memchr(p, ' ', (size_t)(line_end - p));
    if (!sp1 || sp1 == p) return NULL;
    const char *t = sp1 + 1;
    const char *sp2 = memchr(t, ' ', (size_t)(line_end - t));
    if (!sp2 || sp2 == t) return NULL;
    const char *ver = sp2 + 1;
    if (line_end - ver < 8 || memcmp(ver, "HTTP/1.", 7) != 0) return NULL;
    for (const char *c = p; c < sp1; c++)
        if (!is_token((unsigned char)*c)) return NULL;

    BxList *l = bx_list_new(1, 0);
    bx_list_push(l, bx_str_from(p, sp1 - p), 1);
    const char *q = memchr(t, '?', (size_t)(sp2 - t));
    if (q) {
        bx_list_push(l, bx_str_from(t, q - t), 1);
        bx_list_push(l, bx_str_from(q + 1, sp2 - q - 1), 1);
    } else {
        bx_list_push(l, bx_str_from(t, sp2 - t), 1);
        bx_list_push(l, bx_str_from("", 0), 1);
    }
    bx_list_push(l, bx_str_from(ver, line_end - ver), 1);

    // Headers: Name ":" OWS value OWS CRLF
    const char *h = line_end + 2;
    while (h < e) {
        const char *le = memmem(h, (size_t)(e - h), "\r\n", 2);
        if (!le) le = e;
        const char *colon = memchr(h, ':', (size_t)(le - h));
        if (!colon || colon == h) goto bad;
        BxStr *name = bx_str_alloc(colon - h);
        for (int64_t i = 0; i < colon - h; i++) {
            unsigned char c = (unsigned char)h[i];
            if (!is_token(c)) {
                bx_release(name);
                goto bad;
            }
            name->data[i] = (char)(c >= 'A' && c <= 'Z' ? c + 32 : c);
        }
        const char *v = colon + 1, *ve = le;
        while (v < ve && (*v == ' ' || *v == '\t')) v++;
        while (ve > v && (ve[-1] == ' ' || ve[-1] == '\t')) ve--;
        bx_list_push(l, name, 1);
        bx_list_push(l, bx_str_from(v, ve - v), 1);
        h = le + 2;
    }
    return l;
bad:
    bx_release(l);
    return NULL;
}

// Bytes from..to of s (clamped), without the UTF-8 boundary check of
// String.slice: request bodies are raw bytes from the network.
BxStr *bx_http_bytes(const BxStr *s, int64_t from, int64_t to) {
    if (from < 0) from = 0;
    if (to > s->len) to = s->len;
    if (to < from) to = from;
    return bx_str_from(s->data + from, to - from);
}
