/*
  What a TLS client said first, for the server (its ClientHello, RFC 8446
  4.1.2): the name of the site it asked for, and its JA4 fingerprint.

  Every TLS program lists what it can do in its own way: ciphers,
  extensions, signatures. JA4 is a short text made of those lists, so the
  same browser gives the same one, and a bot that only says it's a browser
  gives another. It's FoxIO's (BSD 3-Clause, and no patent on this one:
  github.com/FoxIO-LLC/ja4, technical_details/JA4.md); this is our own
  implementation of that description.

    t13d1516h2_8daaf6152771_e5627efa2ab1
    t            over TCP
     13          TLS 1.3, the newest it offered
       d         it named the site (i: it didn't)
        1516     15 ciphers, 16 extensions
            h2   the first protocol it asked for
    the ciphers, sorted, then the extensions, sorted, with the signatures as
    they came: the first 12 digits of the SHA-256 of each list.

  Everything here comes from a stranger: every length is checked, and a
  message that makes no sense gives nothing.
*/
#include "bx.h"
#include "ja4.h"
#include <mbedtls/sha256.h>
#include <stdlib.h>
#include <string.h>

// The most a first message may take, records and all: browsers send about
// 1,800 bytes, and mbedTLS refuses more than 16 KB.
enum { MOST = 20000 };

// A part of the message still to be read.
typedef struct {
    const uint8_t *p;
    size_t n;
    int bad; // asked for more than there was
} Part;

static unsigned number(Part *a, size_t bytes) {
    if (a->n < bytes) {
        a->bad = 1;
        a->n = 0;
        return 0;
    }
    unsigned v = 0;
    for (size_t i = 0; i < bytes; i++) v = v << 8 | a->p[i];
    a->p += bytes;
    a->n -= bytes;
    return v;
}

static Part take(Part *a, size_t bytes) {
    Part out = {a->p, bytes, 0};
    if (a->n < bytes) {
        a->bad = 1;
        a->n = 0;
        return (Part){a->p, 0, 1};
    }
    a->p += bytes;
    a->n -= bytes;
    return out;
}

// Values some programs add only so that servers don't choke on what they
// don't know (RFC 8701): 0x0a0a, 0x1a1a... JA4 leaves them out.
static int is_grease(unsigned v) { return (v & 0x0f0f) == 0x0a0a && v >> 8 == (v & 0xff); }

typedef struct {
    uint16_t *at;
    int n;
} Codes;

// The two-byte codes in `a`, without GREASE. No more than its bytes / 2.
static Codes codes(Part a, uint16_t *room) {
    Codes c = {room, 0};
    while (a.n >= 2) {
        unsigned v = number(&a, 2);
        if (!is_grease(v)) c.at[c.n++] = (uint16_t)v;
    }
    return c;
}

static int by_value(const void *a, const void *b) { return *(const uint16_t *)a - *(const uint16_t *)b; }

// "1301,1302" into `out`; its length.
static size_t listed(Codes c, char *out) {
    size_t n = 0;
    for (int i = 0; i < c.n; i++) n += (size_t)sprintf(out + n, i ? ",%04x" : "%04x", c.at[i]);
    return n;
}

static void hashed(const char *text, size_t n, char *out) {
    uint8_t h[32];
    mbedtls_sha256((const uint8_t *)text, n, h, 0);
    for (int i = 0; i < 6; i++) sprintf(out + 2 * i, "%02x", h[i]);
}

static int is_plain(uint8_t c) { return (c >= '0' && c <= '9') || (c >= 'A' && c <= 'Z') || (c >= 'a' && c <= 'z'); }

// The first and last characters of a protocol's name, "h2" or "h1" for
// http/1.1; of its bytes in hexadecimal when either isn't a letter or digit.
static void ends_of(Part name, char *out) {
    static const char HEX[] = "0123456789abcdef";
    uint8_t first = name.p[0], last = name.p[name.n - 1];
    int plain = is_plain(first) && is_plain(last);
    out[0] = plain ? (char)first : HEX[first >> 4];
    out[1] = plain ? (char)last : HEX[last & 15];
}

static const char *version_of(unsigned v) {
    switch (v) {
    case 0x0304: return "13";
    case 0x0303: return "12";
    case 0x0302: return "11";
    case 0x0301: return "10";
    case 0x0300: return "s3";
    }
    return "00";
}

// Reads the message `a`, past its type and length, into `h`.
static void read_hello(BxHello *h, Part a) {
    unsigned version = number(&a, 2);
    take(&a, 32); // random
    take(&a, number(&a, 1)); // session
    Part ciphers = take(&a, number(&a, 2));
    take(&a, number(&a, 1)); // compression
    // A very old client has no extensions at all.
    Part all = a.n ? take(&a, number(&a, 2)) : (Part){a.p, 0, 0};
    if (a.bad || all.bad) return;

    // Room for every code there can be, and for the text of them all.
    size_t most = (ciphers.n + all.n) / 2 + 2;
    uint16_t *room = malloc(most * 2 * sizeof *room);
    char *text = malloc(most * 5 * 2 + 2);
    if (!room || !text) bx_fatal("out of memory");

    Codes c = codes(ciphers, room);
    Codes e = {room + c.n, 0}; // the extensions, but the site and protocol
    uint16_t *next = room + most;
    Codes signs = {next, 0};
    int count = 0, named = 0;
    char protocol[2] = {'0', '0'};
    while (all.n >= 4) {
        unsigned kind = number(&all, 2);
        Part x = take(&all, number(&all, 2));
        if (x.bad) break;
        if (is_grease(kind)) continue;
        count++;
        if (kind == 0x0000) {
            named = 1;
            Part names = take(&x, number(&x, 2));
            unsigned type = number(&names, 1);
            Part site = take(&names, number(&names, 2));
            if (!names.bad && type == 0 && site.n < sizeof h->site && !memchr(site.p, 0, site.n)) {
                memcpy(h->site, site.p, site.n);
                h->site[site.n] = 0;
            }
            continue;
        }
        if (kind == 0x0010) {
            Part names = take(&x, number(&x, 2));
            Part first = take(&names, number(&names, 1));
            if (!first.bad && first.n) ends_of(first, protocol);
            continue;
        }
        if (kind == 0x000d && !signs.n) {
            signs = codes(take(&x, number(&x, 2)), next);
        } else if (kind == 0x002b) {
            // The versions it offers now; the first field stays at 1.2.
            Part offered = take(&x, number(&x, 1));
            unsigned newest = 0;
            while (offered.n >= 2) {
                unsigned v = number(&offered, 2);
                if (!is_grease(v) && v > newest) newest = v;
            }
            if (newest) version = newest;
        }
        e.at[e.n++] = (uint16_t)kind;
    }

    char *out = h->ja4;
    out += sprintf(out, "t%s%c%02d%02d%c%c_", version_of(version), named ? 'd' : 'i', c.n > 99 ? 99 : c.n,
                   count > 99 ? 99 : count, protocol[0], protocol[1]);
    memcpy(out, "000000000000_000000000000", 26);
    qsort(c.at, (size_t)c.n, sizeof *c.at, by_value);
    if (c.n) hashed(text, listed(c, text), out);
    out[12] = '_';
    qsort(e.at, (size_t)e.n, sizeof *e.at, by_value);
    if (e.n) {
        size_t n = listed(e, text);
        if (signs.n) {
            text[n++] = '_';
            n += listed(signs, text + n);
        }
        hashed(text, n, out + 13);
    }
    free(room);
    free(text);
}

// Looks at bytes as they come from the client, until its first message is
// whole: records (type 22) that may each hold a piece of it.
void bx_hello_take(BxHello *h, const uint8_t *data, size_t n) {
    if (h->done) return;
    if (h->n + n > MOST) n = MOST - h->n;
    h->raw = realloc(h->raw, h->n + n + 1);
    if (!h->raw) bx_fatal("out of memory");
    memcpy(h->raw + h->n, data, n);
    h->n += n;

    // The pieces next to one another, as long as they're all here.
    uint8_t *whole = malloc(h->n + 1);
    if (!whole) bx_fatal("out of memory");
    Part a = {h->raw, h->n, 0};
    size_t have = 0, want = 4;
    int stop = h->n >= MOST;
    while (have < want && a.n >= 5) {
        unsigned type = number(&a, 1);
        number(&a, 2);
        unsigned len = number(&a, 2);
        if (type != 22) {
            stop = 1;
            break;
        }
        if (a.n < len) break;
        memcpy(whole + have, a.p, len);
        take(&a, len);
        have += len;
        if (have >= 4) {
            if (whole[0] != 1) {
                stop = 1;
                break;
            }
            want = 4 + ((size_t)whole[1] << 16 | (size_t)whole[2] << 8 | whole[3]);
        }
    }
    if (have >= want && !stop) {
        read_hello(h, (Part){whole + 4, want - 4, 0});
        stop = 1;
    }
    free(whole);
    if (stop) bx_hello_end(h);
}

void bx_hello_end(BxHello *h) {
    free(h->raw);
    h->raw = NULL;
    h->n = 0;
    h->done = 1;
}
