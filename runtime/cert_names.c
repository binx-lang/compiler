/*
  cert_names.c: which names a certificate authority may sign for (RFC 5280, 4.2.1.10).

  An authority's certificate can say "only good.test and what's under it", or "not
  bank.test". Companies get authorities like that, and a limited one that signs for
  somebody else's name must not be believed. Mbed TLS finds the chain and checks its
  signatures, but doesn't read these limits; this does, for each certificate of the chain,
  when Mbed TLS shows them one by one, the root first (`bx_names_look`).

  What can't be told (a limit written wrongly, a kind of name that isn't compared here)
  refuses the certificate. The package x509 follows the same rules.
*/
#include "cert_names.h"
#include <arpa/inet.h>
#include <ctype.h>
#include <string.h>

// The most comparisons for one chain: thousands of names with thousands of limits
// would keep a core busy for somebody who isn't even signed in.
#define MOST_WORK 250000

enum { EMAIL = 0x81, DNS = 0x82, DIRECTORY = 0xA4, URI = 0x86, IP = 0x87 };

typedef struct {
    const unsigned char *p;
    size_t n;
} Part;

// The next element in `from`: its tag, with what it holds in `in`. 0 at the end, -1 when
// it isn't DER.
static int next(Part *from, Part *in) {
    if (from->n == 0) return 0;
    if (from->n < 2) return -1;
    int tag = from->p[0];
    size_t len = from->p[1], head = 2;
    if (len >= 0x80) {
        size_t bytes = len & 0x7F;
        if (bytes < 1 || bytes > 3 || from->n < 2 + bytes) return -1;
        len = 0;
        for (size_t i = 0; i < bytes; i++) len = len << 8 | from->p[2 + i];
        head += bytes;
    }
    if (len > from->n - head) return -1;
    *in = (Part){from->p + head, len};
    from->p += head + len;
    from->n -= head + len;
    return tag;
}

// What the extension 2.5.29.`last` of a certificate holds. 1 when it's there, 0 when it
// isn't, -1 when it's there twice or can't be read.
static int extension(const mbedtls_x509_crt *crt, int last, Part *value) {
    Part all = {crt->v3_ext.p, crt->v3_ext.len}, list, one, id, rest;
    if (!all.p || all.n == 0) return 0;
    if (next(&all, &list) != 0x30) return -1;
    int found = 0, tag;
    while ((tag = next(&list, &one)) != 0) {
        if (tag != 0x30 || next(&one, &id) != 0x06) return -1;
        if (id.n != 3 || id.p[0] != 0x55 || id.p[1] != 0x1D || id.p[2] != last) continue;
        tag = next(&one, &rest);
        if (tag == 0x01) tag = next(&one, &rest); // critical or not: the same for us
        if (tag != 0x04 || found) return -1;
        *value = rest;
        found = 1;
    }
    return found;
}

static int same_text(Part a, Part b) {
    if (a.n != b.n) return 0;
    for (size_t i = 0; i < a.n; i++)
        if (tolower(a.p[i]) != tolower(b.p[i])) return 0;
    return 1;
}

// The same for what a directory name holds: several spaces are one, and those around it
// don't count (RFC 5280, 7.1).
static int same_value(Part a, Part b) {
    while (a.n && a.p[0] == ' ') a.p++, a.n--;
    while (b.n && b.p[0] == ' ') b.p++, b.n--;
    while (a.n && b.n) {
        if (tolower(a.p[0]) != tolower(b.p[0])) break;
        int space = a.p[0] == ' ';
        do a.p++, a.n--;
        while (space && a.n && a.p[0] == ' ');
        do b.p++, b.n--;
        while (space && b.n && b.p[0] == ' ');
    }
    while (a.n && a.p[0] == ' ') a.p++, a.n--;
    while (b.n && b.p[0] == ' ') b.p++, b.n--;
    return a.n == 0 && b.n == 0;
}

static int ends_with(Part a, Part end) {
    return a.n >= end.n && same_text((Part){a.p + a.n - end.n, end.n}, end);
}

static Part cut(Part a, size_t from) { return (Part){a.p + from, a.n - from}; }

// Whether `name` is `base` or under it, by whole labels.
static int under(Part name, Part base) {
    if (same_text(name, base)) return 1;
    return name.n > base.n && ends_with(name, base) && name.p[name.n - base.n - 1] == '.';
}

// "example.com" covers itself and everything under it, ".example.com" only what's under it.
static int dns_within(Part name, Part limit, int excluded) {
    if (limit.n == 0) return 1;
    Part base = limit.p[0] == '.' ? cut(limit, 1) : limit;
    if (name.n && name.p[name.n - 1] == '.') name.n--;
    if (name.n > 2 && name.p[0] == '*' && name.p[1] == '.') {
        // A star can become any label: excluded when one of the names it stands for is,
        // permitted when all of them are.
        Part parent = cut(name, 2);
        if (under(parent, base)) return 1;
        if (!excluded || base.n <= parent.n || !under(base, parent)) return 0;
        return !memchr(base.p, '.', base.n - parent.n - 1);
    }
    if (same_text(name, base)) return limit.p[0] != '.';
    return under(name, base);
}

// For emails and addresses "example.com" is that host only, ".example.com" those under it.
static int host_within(Part host, Part limit) {
    if (limit.n == 0) return 1;
    if (limit.p[0] == '.') return host.n > limit.n && ends_with(host, limit);
    return same_text(host, limit);
}

static int ip_within(Part ip, Part limit) {
    if (limit.n != 2 * ip.n) return 0;
    for (size_t i = 0; i < ip.n; i++) {
        int mask = limit.p[ip.n + i];
        if ((ip.p[i] & mask) != (limit.p[i] & mask)) return 0;
    }
    return 1;
}

// The place of the last `c` in `a`, or -1.
static long last_of(Part a, char c) {
    for (size_t i = a.n; i > 0; i--)
        if (a.p[i - 1] == c) return (long)i - 1;
    return -1;
}

static int email_within(Part name, Part limit, int excluded) {
    long at = last_of(name, '@'), to = last_of(limit, '@');
    if (at < 1) return excluded; // not an address: the answer that refuses
    Part host = cut(name, (size_t)at + 1);
    if (to < 0) return host_within(host, limit);
    return at == to && memcmp(name.p, limit.p, (size_t)at) == 0 && same_text(host, cut(limit, (size_t)to + 1));
}

// "shop.example" in "https://user@shop.example:8443/orders".
static int uri_within(Part name, Part limit, int excluded) {
    size_t i = 0;
    while (i + 3 <= name.n && memcmp(name.p + i, "://", 3) != 0) i++;
    if (i + 3 > name.n) return excluded;
    Part host = cut(name, i + 3);
    for (size_t k = 0; k < host.n; k++) {
        if (host.p[k] == '\\') return excluded; // programs don't agree about what follows
        if (host.p[k] == '/' || host.p[k] == '?' || host.p[k] == '#') host.n = k;
    }
    long at = last_of(host, '@');
    if (at >= 0) host = cut(host, (size_t)at + 1);
    const unsigned char *port = host.n ? memchr(host.p, ':', host.n) : NULL;
    if (port) host.n = (size_t)(port - host.p);
    if (host.n == 0 || host.p[0] == '[') return excluded;
    return host_within(host, limit);
}

// Whether the directory name `name` begins with all the sets of `limit`. Letters are
// compared without their case, and the kind of text they're kept as doesn't count.
static int directory_within(Part name, Part limit, int excluded) {
    Part set, want;
    int tag;
    while ((tag = next(&limit, &want)) != 0) {
        if (tag != 0x31) return excluded;
        tag = next(&name, &set);
        if (tag == 0) return 0;
        if (tag != 0x31) return excluded;
        for (;;) {
            Part a, b, ai, bi, av, bv;
            int ta = next(&set, &a), tb = next(&want, &b);
            if (ta == 0 && tb == 0) break;
            if (ta == 0 || tb == 0) return 0;
            if (ta != 0x30 || tb != 0x30 || next(&a, &ai) != 0x06 || next(&b, &bi) != 0x06) return excluded;
            if (next(&a, &av) <= 0 || next(&b, &bv) <= 0) return excluded;
            if (ai.n != bi.n || memcmp(ai.p, bi.p, ai.n) != 0 || !same_value(av, bv)) return 0;
        }
    }
    return 1;
}

static int within(int kind, Part name, Part limit, int excluded) {
    switch (kind) {
    case DNS: return dns_within(name, limit, excluded);
    case IP: return ip_within(name, limit);
    case EMAIL: return email_within(name, limit, excluded);
    case URI: return uri_within(name, limit, excluded);
    case DIRECTORY: return directory_within(name, limit, excluded);
    default: return excluded; // not compared here: the answer that refuses
    }
}

// Whether the authority with the limits `limits` may sign for this name.
static int allowed(Part limits, int kind, Part name, int *work) {
    Part lists = limits, list;
    int tag, limited = 0, found = 0;
    while ((tag = next(&lists, &list)) != 0) {
        if (tag != 0xA0 && tag != 0xA1) return 0;
        Part one, base;
        int t;
        while ((t = next(&list, &one)) != 0) {
            if (t != 0x30) return 0;
            int k = next(&one, &base);
            // (A minimum or a maximum distance, never used, would change the meaning.)
            if (k <= 0 || one.n != 0) return 0;
            *work += 1 + (int)((name.n < base.n ? name.n : base.n) / 64);
            if (*work > MOST_WORK) return 0;
            if (k != kind) continue;
            if (kind == DIRECTORY) {
                Part inner;
                if (next(&base, &inner) != 0x30) return 0;
                base = inner;
            }
            int in = within(kind, name, base, tag == 0xA1);
            if (tag == 0xA1 && in) return 0;
            if (tag == 0xA0) {
                limited = 1;
                found |= in;
            }
        }
    }
    return !limited || found;
}

// A common name that is used as a host's, as Mbed TLS does for a certificate without
// other names.
static int common_name(Part limits, Part name, const char *host, int *work) {
    Part wanted = {(const unsigned char *)host, host ? strlen(host) : 0};
    char text[64];
    unsigned char ip[16];
    if (name.n == 0) return 1;
    if (name.n < sizeof text) {
        memcpy(text, name.p, name.n);
        text[name.n] = 0;
        for (int v6 = 0; v6 < 2; v6++)
            if (inet_pton(v6 ? AF_INET6 : AF_INET, text, ip) == 1)
                return allowed(limits, IP, (Part){ip, v6 ? 16 : 4}, work);
    }
    // ("Boulangerie de Laval", a person's name: not a host.)
    int looks = same_text(name, wanted) || memchr(name.p, '.', name.n);
    for (size_t i = 0; i < name.n; i++)
        if (!isalnum(name.p[i]) && !strchr("-._*", name.p[i])) looks = 0;
    return !looks || allowed(limits, DNS, name, work);
}

// Whether all the names of `crt` are among those that `limits` lets sign. `server`: it's
// the one that was shown, whose common name may stand for a host, also when it says of
// itself that it's an authority.
static int names_allowed(const mbedtls_x509_crt *crt, int server, Part limits, const char *host, int *work) {
    Part subject = {crt->subject_raw.p, crt->subject_raw.len}, sets, value, list, name;
    if (next(&subject, &sets) != 0x30) return 0;
    if (sets.n && !allowed(limits, DIRECTORY, sets, work)) return 0;

    int others = extension(crt, 17, &value), tag;
    if (others < 0) return 0;
    if (others) {
        if (next(&value, &list) != 0x30) return 0;
        while ((tag = next(&list, &name)) != 0) {
            if (tag < 0) return 0;
            if (tag == DIRECTORY) {
                Part inner;
                if (next(&name, &inner) != 0x30) return 0;
                name = inner;
            }
            if (!allowed(limits, tag, name, work)) return 0;
        }
    }
    for (const mbedtls_x509_name *n = &crt->subject; n; n = n->next) {
        Part v = {n->val.p, n->val.len};
        int cn = n->oid.len == 3 && memcmp(n->oid.p, "\x55\x04\x03", 3) == 0;
        int mail = n->oid.len == 9 && memcmp(n->oid.p, "\x2A\x86\x48\x86\xF7\x0D\x01\x09\x01", 9) == 0;
        if (mail && !allowed(limits, EMAIL, v, work)) return 0;
        if (cn && !others && (server || mbedtls_x509_crt_get_ca_istrue(crt) != 1) && !common_name(limits, v, host, work)) return 0;
    }
    return 1;
}

int bx_names_look(void *chain, mbedtls_x509_crt *crt, int depth, uint32_t *flags) {
    BxNames *c = chain;
    if (depth < 0 || depth >= BX_MOST_CHAIN) {
        *flags |= MBEDTLS_X509_BADCERT_OTHER;
        return 0;
    }
    if (depth + 1 != c->next) { // the first of a chain: its root
        c->top = depth;
        c->work = 0;
        c->refused = 0;
    }
    c->next = depth;
    c->chain[depth] = crt;

    // One that an authority gave itself, for a new key, isn't held to its limits.
    int itself = crt->subject_raw.len == crt->issuer_raw.len && memcmp(crt->subject_raw.p, crt->issuer_raw.p, crt->subject_raw.len) == 0;
    for (int i = depth + 1; i <= c->top && !(itself && depth > 0); i++) {
        Part value, limits;
        int there = extension(c->chain[i], 30, &value);
        if (there == 0) continue;
        if (there < 0 || next(&value, &limits) != 0x30 || limits.n == 0 || !names_allowed(crt, depth == 0, limits, c->host, &c->work)) {
            c->refused = 1;
            *flags |= MBEDTLS_X509_BADCERT_OTHER;
            break;
        }
    }
    return 0;
}
