// dd and dump: any value as readable text, for debugging.
//
//   dump at app.bx:12
//     user = User { name: "Ana", city: "Montreal", age: 30 }
//     cities = ["Montreal", "Quebec City"]
//
// Values are shaped by descriptors the compiler writes once per type (see
// dump_desc in src/codegen.rs). A struct, list or map that fits in 80
// columns stays on one line; a longer one gets one line per item, indented.
// The interpreter (src/interp.rs, dump_fmt) gives exactly the same text.
// Past `depth` values inside one another, `...` stands for the rest: a list
// of a million `next: Node?` can't be read, nor its indentation written.
// The whole dump is built first and written to stderr at once, so dumps
// from different processes never mix.

#include "bx.h"

#include <stdio.h>
#include <stdlib.h>
#include <string.h>

enum { WIDTH = 80 };

typedef struct {
    char *p;
    size_t len, cap;
} DBuf;

enum { DEPTH = 100, MAX_DEPTH = 1000 };

static _Thread_local DBuf out; // the dump being built
static _Thread_local int depth = DEPTH; // values shown inside one another

// `BINX_DUMP_DEPTH`, 1 to 1000. The interpreter reads it the same way.
static int depth_wanted(void) {
    const char *e = getenv("BINX_DUMP_DEPTH");
    if (!e || !*e) return DEPTH;
    char *end;
    long n = strtol(e, &end, 10);
    if (*end || n < 1 || n > MAX_DEPTH) bx_fatal("BINX_DUMP_DEPTH must be a whole number from 1 to 1000, like BINX_DUMP_DEPTH=5");
    return (int)n;
}

static void dput(DBuf *b, const char *s, size_t n) {
    if (b->len + n > b->cap) {
        size_t cap = b->cap ? b->cap : 256;
        while (cap < b->len + n) cap *= 2;
        char *p = realloc(b->p, cap);
        if (!p) bx_fatal("out of memory");
        b->p = p;
        b->cap = cap;
    }
    memcpy(b->p + b->len, s, n);
    b->len += n;
}

static void dputs(DBuf *b, const char *s) { dput(b, s, strlen(s)); }

static void dpad(DBuf *b, int n) {
    for (int i = 0; i < n; i++) dput(b, " ", 1);
}

static void dint(DBuf *b, int64_t v) {
    char buf[24];
    dput(b, buf, (size_t)bx_fmt_int(buf, v));
}

static void dquote(DBuf *b, const char *s, int64_t n) {
    dput(b, "\"", 1);
    for (int64_t i = 0; i < n; i++) {
        unsigned char c = (unsigned char)s[i];
        switch (c) {
        case '"': dputs(b, "\\\""); break;
        case '\\': dputs(b, "\\\\"); break;
        case '\n': dputs(b, "\\n"); break;
        case '\t': dputs(b, "\\t"); break;
        case '\r': dputs(b, "\\r"); break;
        default:
            if (c < 0x20 || c == 0x7f) {
                char e[12];
                int k = snprintf(e, sizeof e, "\\u{%x}", c);
                dput(b, e, (size_t)k);
            } else {
                dput(b, (const char *)&c, 1);
            }
        }
    }
    dput(b, "\"", 1);
}

static void dstr(DBuf *b, const BxStr *s) { dput(b, s->data, (size_t)s->len); }

static void dfloat(DBuf *b, int64_t v) {
    double x;
    memcpy(&x, &v, 8);
    char buf[32];
    dput(b, buf, (size_t)bx_fmt_float(buf, x));
}

static void ddec(DBuf *b, int64_t v) {
    char buf[48];
    dput(b, buf, (size_t)bx_dec_fmt(buf, (const void *)v));
}

// Bytes: <3 bytes: 48 69 21>, the first 32 (as src/interp.rs).
static void dbytes(DBuf *b, const uint8_t *s, int64_t len) {
    char buf[64];
    dput(b, buf, (size_t)snprintf(buf, sizeof buf, "<%lld byte%s", (long long)len, len == 1 ? "" : "s"));
    for (int64_t i = 0; i < len && i < 32; i++)
        dput(b, buf, (size_t)snprintf(buf, sizeof buf, "%s%02x", i ? " " : ": ", s[i]));
    if (len > 32) dput(b, buf, (size_t)snprintf(buf, sizeof buf, " \u2026 %lld more", (long long)(len - 32)));
    dputs(b, ">");
}

static int composite(const int64_t *d) { return d[0] == 3 || d[0] == 4 || d[0] == 10; }

static void fmt(DBuf *b, int64_t v, const int64_t *d, int indent, int compact);

static void key(DBuf *b, int64_t k, const int64_t *kd) {
    if (kd[0] == 2) dquote(b, ((const BxStr *)k)->data, ((const BxStr *)k)->len);
    else dint(b, k);
}

// A struct, list or map on one line (compact) or one item per line.
static void fmt_composite(DBuf *b, int64_t v, const int64_t *d, int indent, int multi) {
    const char *sep = multi ? ",\n" : ", ";
    if (d[0] == 3) {
        int64_t n = d[2];
        const int64_t *fields = (const int64_t *)v + 2;
        dstr(b, (const BxStr *)d[1]);
        if (n == 0) {
            dputs(b, " {}");
            return;
        }
        dputs(b, multi ? " {\n" : " { ");
        for (int64_t i = 0; i < n; i++) {
            if (multi) dpad(b, indent + 2);
            dstr(b, (const BxStr *)d[3 + 2 * i]);
            dputs(b, ": ");
            fmt(b, fields[i], (const int64_t *)d[4 + 2 * i], indent + 2, !multi);
            if (multi || i + 1 < n) dputs(b, sep);
        }
        if (multi) dpad(b, indent);
        dputs(b, multi ? "}" : " }");
        return;
    }
    if (d[0] == 4) {
        const BxList *l = (const BxList *)v;
        if (l->len == 0) {
            dputs(b, "[]");
            return;
        }
        dputs(b, multi ? "[\n" : "[");
        for (int64_t i = 0; i < l->len; i++) {
            if (multi) dpad(b, indent + 2);
            fmt(b, bx_list_get(l, i), (const int64_t *)d[1], indent + 2, !multi);
            if (multi || i + 1 < l->len) dputs(b, sep);
        }
        if (multi) dpad(b, indent);
        dputs(b, "]");
        return;
    }
    // a Map
    const int64_t *kd = (const int64_t *)d[1], *vd = (const int64_t *)d[2];
    int64_t pos = 0, k, val, count = 0;
    while (bx_map_next((const void *)v, &pos, &k, &val)) count++;
    if (count == 0) {
        dputs(b, "{}");
        return;
    }
    dputs(b, multi ? "{\n" : "{");
    pos = 0;
    for (int64_t i = 0; bx_map_next((const void *)v, &pos, &k, &val); i++) {
        if (multi) dpad(b, indent + 2);
        key(b, k, kd);
        dputs(b, ": ");
        fmt(b, val, vd, indent + 2, !multi);
        if (multi || i + 1 < count) dputs(b, sep);
    }
    if (multi) dpad(b, indent);
    dputs(b, "}");
}

// A struct, list or map too deep to show: what it is, and whether it's empty.
static void elide(DBuf *b, int64_t v, const int64_t *d) {
    if (d[0] == 3) {
        dstr(b, (const BxStr *)d[1]);
        dputs(b, d[2] ? " { ... }" : " {}");
    } else if (d[0] == 4) {
        dputs(b, ((const BxList *)v)->len ? "[...]" : "[]");
    } else {
        int64_t pos = 0, k, val;
        dputs(b, bx_map_next((const void *)v, &pos, &k, &val) ? "{...}" : "{}");
    }
}

static void fmt(DBuf *b, int64_t v, const int64_t *d, int indent, int compact) {
    switch (d[0]) {
    case 0: dint(b, v); return;
    case 1: dputs(b, v ? "true" : "false"); return;
    case 2: dquote(b, ((const BxStr *)v)->data, ((const BxStr *)v)->len); return;
    case 8: dfloat(b, v); return;
    case 9: ddec(b, v); return;
    case 5:
        if (!v) dputs(b, "none");
        else fmt(b, v, (const int64_t *)d[1], indent, compact);
        return;
    case 6:
        if (!v) dputs(b, "none");
        else fmt(b, ((const BxBox *)v)->v, (const int64_t *)d[1], indent, compact);
        return;
    case 11: dstr(b, (const BxStr *)d[1]); return;
    case 15: dputs(b, "[hidden]"); return; // a `#[Sensitive]` field
    case 13: dbytes(b, (const uint8_t *)((const BxStr *)v)->data, ((const BxStr *)v)->len); return;
    case 14: dbytes(b, (const uint8_t *)((const BxList *)v)->items, ((const BxList *)v)->len); return;
    case 12: // an enum: find the case by the value's own descriptor
        // (it is always one of the enum's cases: the checker sees to that)
        for (int64_t i = 0;; i++) {
            int64_t is = d[2 + 2 * i];
            if (is && ((const int64_t *)v)[1] != is) continue;
            const int64_t *cd = (const int64_t *)d[3 + 2 * i];
            // The `ok` of a value with no box around it: shown with one.
            int64_t ok[3] = {0, 0, v};
            if (!is) v = (int64_t)ok;
            if (cd[2] == 0) dstr(b, (const BxStr *)cd[1]); // a case with no fields
            else fmt(b, v, cd, indent, compact);
            return;
        }
    default: break;
    }
    if (!composite(d)) return;
    // Each level is indented by 2 more, from 2.
    if (indent / 2 > depth) {
        elide(b, v, d);
        return;
    }
    if (compact) {
        fmt_composite(b, v, d, indent, 0);
        return;
    }
    // One line if it fits from this indentation, else one item per line.
    DBuf one = {0};
    fmt_composite(&one, v, d, indent, 0);
    if ((size_t)indent + one.len <= WIDTH) dput(b, one.p, one.len);
    else fmt_composite(b, v, d, indent, 1);
    free(one.p);
}

// `head`: "dump at app.bx:12" or "dd at app.bx:12".
void bx_dump_begin(const BxStr *head) {
    out.len = 0;
    depth = depth_wanted();
    dstr(&out, head);
    dput(&out, "\n", 1);
}

// One value (borrowed), with `text`, the expression as written.
void bx_dump_value(int64_t v, const int64_t *d, const BxStr *text) {
    dputs(&out, "  ");
    dstr(&out, text);
    dputs(&out, " = ");
    fmt(&out, v, d, 2, 0);
    dput(&out, "\n", 1);
}

// One value (borrowed) as text of its own: in the message of an `assert_eq`
// that compares lists, Maps, types or enums.
BxStr *bx_dump_text(int64_t v, const int64_t *d) {
    DBuf b = {0};
    depth = depth_wanted();
    fmt(&b, v, d, 0, 0);
    BxStr *s = bx_str_from(b.p, (int64_t)b.len);
    free(b.p);
    return s;
}

// Writes the dump. `stop` (dd): then ends the program with exit status 1.
void bx_dump_end(int64_t stop) {
    fflush(stdout); // what the program printed before comes first
    fwrite(out.p, 1, out.len, stderr);
    fflush(stderr);
    out.len = 0;
    if (stop) exit(1);
}
