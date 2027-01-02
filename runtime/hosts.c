// binx.json's "strict_network": the only servers a program may connect to.
//
// Every connection starts in bx_net_connect (net, tls, http, and packages
// through them), which asks here first, before the name is even looked up:
// a DNS question can carry data out too. http also asks about the whole URL.
//
// The compiler writes the list into bx_opt_hosts (src/pkg.rs, strict_network):
// empty when the mode is off, else "strict" and a line for each entry,
//
//   <scheme> <host> <port> <path>
//
// scheme: "http", "https" or "any"; port: 0 for any; path: "-" for any.
// A Unix socket is "unix - 0 <path>", and no other entry allows one.
#include <arpa/inet.h>
#include <net/if.h>
#include <netinet/in.h>
#include <string.h>
#include <strings.h>
#include <sys/socket.h>

#include "bx.h"

extern const char bx_opt_hosts[];

// Does all of s match p? A `*` stands for any text, but never crosses a
// `stop` character (0: it crosses everything).
static int glob(const char *p, const char *pe, const char *s, const char *se, char stop) {
    const char *star = NULL, *mark = NULL;
    while (s < se) {
        if (p < pe && *p == '*') {
            star = p++;
            mark = s;
        } else if (p < pe && *p == *s) {
            p++;
            s++;
        } else if (star && !(stop && *mark == stop)) {
            p = star + 1;
            s = ++mark;
        } else {
            return 0;
        }
    }
    while (p < pe && *p == '*') p++;
    return p == pe;
}

// `*` alone is every host, `*.` at the start any subdomain (a.b.example.com
// too, but not example.com), and another `*` part of one name.
int bx_host_matches(const char *p, const char *pe, const char *h, const char *he);
int bx_host_matches(const char *p, const char *pe, const char *h, const char *he) {
    if (pe - p == 1 && *p == '*') return 1;
    if (pe - p < 2 || p[0] != '*' || p[1] != '.') return glob(p, pe, h, he, '.');
    for (const char *d = h + 1; d < he; d++)
        if (*d == '.' && glob(p + 2, pe, d + 1, he, '.')) return 1;
    return 0;
}

// `/v1/../admin` and its disguises could pass for something under /v1/.
static int tricky(const char *s, const char *se) {
    for (; s < se; s++) {
        if (*s == '\\') return 1;
        if (se - s >= 2 && s[0] == '.' && s[1] == '.') return 1;
        if (se - s >= 3 && (strncasecmp(s, "%2e", 3) == 0 || strncasecmp(s, "%2f", 3) == 0 || strncasecmp(s, "%5c", 3) == 0)) return 1;
    }
    return 0;
}

// `scheme` and `path` NULL: only the connection is asked about.
static int allowed(const char *scheme, const char *host, int64_t port, const char *path, const char *pathe) {
    const char *l = strchr(bx_opt_hosts, '\n');
    if (!l) return 1; // not strict
    char low[256];
    size_t n = strlen(host);
    if (n >= sizeof low) return 0;
    for (size_t i = 0; i <= n; i++) low[i] = host[i] >= 'A' && host[i] <= 'Z' ? (char)(host[i] + 32) : host[i];
    if (n > 1 && low[n - 1] == '.') n--; // "example.com." is example.com
    for (l++; *l;) {
        const char *e = strchr(l, '\n'), *sc = l, *h = strchr(sc, ' ') + 1, *he = strchr(h, ' '), *pt = he + 1;
        const char *pa = strchr(pt, ' ') + 1;
        int64_t want = strtoll(pt, NULL, 10);
        l = e + 1;
        if (strncmp(sc, "unix ", 5) == 0) continue;
        if (want && want != port) continue;
        if (!bx_host_matches(h, he, low, low + n)) continue;
        if (!scheme) return 1;
        if (strncmp(sc, "any ", 4) != 0 && ((size_t)(h - 1 - sc) != strlen(scheme) || strncmp(sc, scheme, strlen(scheme)) != 0)) continue;
        if (*pa == '-') return 1;
        if (!tricky(path, pathe) && glob(pa, e, path, pathe, 0)) return 1;
    }
    return 0;
}

// A Unix socket, by its whole path. A `*` stays within one folder.
int bx_unix_allowed(const char *path);
int bx_unix_allowed(const char *path) {
    const char *l = strchr(bx_opt_hosts, '\n');
    if (!l) return 1; // not strict
    for (l++; *l;) {
        const char *e = strchr(l, '\n');
        if (strncmp(l, "unix - 0 ", 9) == 0 && glob(l + 9, e, path, path + strlen(path), '/')) return 1;
        l = e + 1;
    }
    return 0;
}

int bx_host_allowed(const char *host, int64_t port) { return allowed(NULL, host, port, NULL, NULL); }

// http, for a whole URL: `target` is its path and query (the query isn't
// compared). `host` as bx_net_connect reads it: up to a zero byte.
int64_t bx_http_url_allowed(int64_t https, const BxStr *host, int64_t port, const BxStr *target) {
    char h[256];
    if (host->len >= (int64_t)sizeof h || memchr(host->data, 0, (size_t)host->len)) return !bx_opt_hosts[0];
    memcpy(h, host->data, (size_t)host->len);
    h[host->len] = 0;
    const char *q = memchr(target->data, '?', (size_t)target->len);
    return allowed(https ? "https" : "http", h, port, target->data, q ? q : target->data + target->len);
}

// ---------------------------------------------------------------- public addresses

/*
  Is this an address of the internet, that anybody may ask? For a server that
  fetches what a visitor names (a webhook, a picture's address): the visitor
  could name the server's own network, where a database or the cloud's
  169.254.169.254 answers whoever asks. IANA's special-purpose registries, and
  on the careful side of them: an address that carries another one (6to4,
  Teredo) or is for many computers at once isn't public.
*/
static int public_v4(uint32_t a) {
    static const struct {
        uint32_t net;
        int bits;
    } not_public[] = {
        {0x00000000, 8},  // "this network"
        {0x0a000000, 8},  // private
        {0x64400000, 10}, // shared, behind a provider
        {0x7f000000, 8},  // this computer
        {0xa9fe0000, 16}, // this link; the clouds' metadata
        {0xac100000, 12}, // private
        {0xc0000000, 24}, // protocols
        {0xc0000200, 24}, // examples
        {0xc0586300, 24}, // 6to4 relays
        {0xc0a80000, 16}, // private
        {0xc6120000, 15}, // measuring
        {0xc6336400, 24}, // examples
        {0xcb007100, 24}, // examples
        {0xe0000000, 3},  // many at once, reserved, everybody
    };
    for (size_t i = 0; i < sizeof not_public / sizeof *not_public; i++)
        if ((a ^ not_public[i].net) >> (32 - not_public[i].bits) == 0) return 0;
    return 1;
}

static int public_v6(const uint8_t *a) {
    static const uint8_t mapped[12] = {0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0xff, 0xff};
    static const uint8_t nat64[12] = {0, 0x64, 0xff, 0x9b};
    uint32_t last = (uint32_t)a[12] << 24 | (uint32_t)a[13] << 16 | (uint32_t)a[14] << 8 | a[15];
    if (memcmp(a, mapped, 12) == 0 || memcmp(a, nat64, 12) == 0) return public_v4(last);
    if ((a[0] & 0xe0) != 0x20) return 0;                              // the internet is 2000::/3
    if (a[0] == 0x20 && a[1] == 0x01 && (a[2] & 0xfe) == 0) return 0; // 2001::/23: protocols, Teredo
    if (a[0] == 0x20 && a[1] == 0x01 && a[2] == 0x0d && a[3] == 0xb8) return 0; // examples
    if (a[0] == 0x20 && a[1] == 0x02) return 0;                       // 6to4: an IPv4 address inside
    if (a[0] == 0x3f && a[1] == 0xff && (a[2] & 0xf0) == 0) return 0; // examples
    return 1;
}

int bx_addr_public(const struct sockaddr *a) {
    if (a->sa_family == AF_INET) {
        struct sockaddr_in v4;
        memcpy(&v4, a, sizeof v4);
        return public_v4(ntohl(v4.sin_addr.s_addr));
    }
    if (a->sa_family == AF_INET6) {
        struct sockaddr_in6 v6;
        memcpy(&v6, a, sizeof v6);
        return public_v6(v6.sin6_addr.s6_addr);
    }
    return 0;
}

// The text of an IPv6 address, with its card when it needs one.
void bx_ipv6_text(const struct in6_addr *a, uint32_t card, char *out, size_t cap) {
    char name[IF_NAMESIZE];
    inet_ntop(AF_INET6, a, out, (socklen_t)cap);
    size_t n = strlen(out);
    if (!card || !(IN6_IS_ADDR_LINKLOCAL(a) || IN6_IS_ADDR_MC_LINKLOCAL(a))) return;
    if (if_indextoname(card, name)) snprintf(out + n, cap - n, "%%%s", name);
    else snprintf(out + n, cap - n, "%%%u", card);
}

// net.is_public: `text` as an address; false when it isn't one.
int64_t bx_net_public(const BxStr *text) {
    char h[64];
    if (text->len >= (int64_t)sizeof h || memchr(text->data, 0, (size_t)text->len)) return 0;
    memcpy(h, text->data, (size_t)text->len);
    h[text->len] = 0;
    // macOS takes `012.0.0.1` and `02606::1`, which other programs read as other addresses.
    for (const char *p = h; *p;) {
        size_t n = strspn(p, "0123456789abcdefABCDEF");
        int dotted = p[n] == '.' || (p > h && p[-1] == '.');
        if (n > 4 || (dotted && n > 1 && *p == '0')) return 0;
        p += n + (p[n] != 0);
    }
    struct in_addr v4;
    if (inet_pton(AF_INET, h, &v4) == 1) return public_v4(ntohl(v4.s_addr));
    struct in6_addr v6;
    if (inet_pton(AF_INET6, h, &v6) == 1) return public_v6(v6.s6_addr);
    return 0;
}
