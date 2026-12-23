// Looking up host names (net.connect, tls.connect).
//
// macOS: the system's getaddrinfo, which knows its VPN and .local setups.
//
// Linux: BinX's own resolver, as Go has, because BinX programs are linked
// statically and glibc's getaddrinfo then needs glibc's shared libraries
// where the program runs (absent on Alpine and in `scratch` containers).
// It reads /etc/hosts, then asks the nameservers in /etc/resolv.conf over
// UDP (A and AAAA records), with its `search` domains and `ndots`, so
// Kubernetes service names work. The lookup waits on the thread (at most
// resolv.conf's timeout × attempts per nameserver).

#include "bx.h"

#include <arpa/inet.h>
#include <errno.h>
#include <netdb.h>
#include <netinet/in.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <strings.h>
#include <sys/socket.h>
#include <unistd.h>

// Up to `max` addresses of `host` (port already set) in `out`. Returns how
// many, or 0 with a reason in `why`.
int bx_dns_lookup(const char *host, int port, struct sockaddr_storage *out, socklen_t *lens, int max,
                  const char **why);

static int add_numeric(const char *host, int port, struct sockaddr_storage *out, socklen_t *len) {
    struct sockaddr_in *a4 = (struct sockaddr_in *)out;
    struct sockaddr_in6 *a6 = (struct sockaddr_in6 *)out;
    memset(out, 0, sizeof *out);
    if (inet_pton(AF_INET, host, &a4->sin_addr) == 1) {
        a4->sin_family = AF_INET;
        a4->sin_port = htons((uint16_t)port);
        *len = sizeof *a4;
        return 1;
    }
    if (inet_pton(AF_INET6, host, &a6->sin6_addr) == 1) {
        a6->sin6_family = AF_INET6;
        a6->sin6_port = htons((uint16_t)port);
        *len = sizeof *a6;
        return 1;
    }
    return 0;
}

#if defined(__APPLE__)

int bx_dns_lookup(const char *host, int port, struct sockaddr_storage *out, socklen_t *lens, int max,
                  const char **why) {
    char ps[8];
    snprintf(ps, sizeof ps, "%d", port);
    struct addrinfo hints, *res = NULL;
    memset(&hints, 0, sizeof hints);
    hints.ai_family = AF_UNSPEC;
    hints.ai_socktype = SOCK_STREAM;
    int g = getaddrinfo(host, ps, &hints, &res);
    if (g != 0 || !res) {
        *why = g == EAI_NONAME ? "no such host" : gai_strerror(g);
        return 0;
    }
    int n = 0;
    for (struct addrinfo *a = res; a && n < max; a = a->ai_next) {
        memcpy(&out[n], a->ai_addr, a->ai_addrlen);
        lens[n++] = a->ai_addrlen;
    }
    freeaddrinfo(res);
    return n;
}

#else

#include <poll.h>
#include <time.h>

// ---------------------------------------------------------------- /etc/hosts

static int hosts_file(const char *path, const char *host, int port, struct sockaddr_storage *out,
                      socklen_t *lens, int max) {
    FILE *f = fopen(path, "r");
    if (!f) return 0;
    char line[1024];
    int n = 0;
    while (n < max && fgets(line, sizeof line, f)) {
        char *hash = strchr(line, '#');
        if (hash) *hash = 0;
        char *save = NULL;
        char *addr = strtok_r(line, " \t\r\n", &save);
        if (!addr) continue;
        for (char *name; (name = strtok_r(NULL, " \t\r\n", &save));) {
            if (strcasecmp(name, host) == 0) {
                if (add_numeric(addr, port, &out[n], &lens[n])) n++;
                break;
            }
        }
    }
    fclose(f);
    return n;
}

// ---------------------------------------------------------------- resolv.conf

typedef struct {
    char servers[3][64];
    int nservers;
    char search[6][256];
    int nsearch;
    int ndots, timeout, attempts;
} Conf;

static void read_conf(const char *path, Conf *c) {
    memset(c, 0, sizeof *c);
    c->ndots = 1;
    c->timeout = 5;
    c->attempts = 2;
    FILE *f = fopen(path, "r");
    if (f) {
        char line[1024];
        while (fgets(line, sizeof line, f)) {
            char *save = NULL;
            char *key = strtok_r(line, " \t\r\n", &save);
            if (!key || key[0] == '#' || key[0] == ';') continue;
            if (strcmp(key, "nameserver") == 0) {
                char *v = strtok_r(NULL, " \t\r\n", &save);
                if (v && c->nservers < 3) snprintf(c->servers[c->nservers++], 64, "%s", v);
            } else if (strcmp(key, "search") == 0 || strcmp(key, "domain") == 0) {
                c->nsearch = 0;
                for (char *v; (v = strtok_r(NULL, " \t\r\n", &save)) && c->nsearch < 6;)
                    snprintf(c->search[c->nsearch++], 256, "%s", v);
            } else if (strcmp(key, "options") == 0) {
                for (char *v; (v = strtok_r(NULL, " \t\r\n", &save));) {
                    if (strncmp(v, "ndots:", 6) == 0) c->ndots = atoi(v + 6);
                    if (strncmp(v, "timeout:", 8) == 0) c->timeout = atoi(v + 8);
                    if (strncmp(v, "attempts:", 9) == 0) c->attempts = atoi(v + 9);
                }
            }
        }
        fclose(f);
    }
    if (c->nservers == 0) { // as glibc and Go: the local one
        snprintf(c->servers[0], 64, "127.0.0.1");
        snprintf(c->servers[1], 64, "::1");
        c->nservers = 2;
    }
    if (c->timeout < 1) c->timeout = 1;
    if (c->timeout > 30) c->timeout = 30;
    if (c->attempts < 1) c->attempts = 1;
    if (c->attempts > 5) c->attempts = 5;
}

// ---------------------------------------------------------------- DNS messages

// A query for `name`, type `qtype`, in `buf`. Its length, or 0 if the name
// can't be encoded.
static int make_query(unsigned char *buf, int cap, uint16_t id, const char *name, uint16_t qtype) {
    if (cap < 12 + 256 + 4) return 0;
    memset(buf, 0, 12);
    buf[0] = id >> 8, buf[1] = id & 0xff;
    buf[2] = 0x01; // recursion desired
    buf[5] = 1;    // one question
    int p = 12;
    const char *s = name;
    while (*s) {
        const char *dot = strchr(s, '.');
        size_t len = dot ? (size_t)(dot - s) : strlen(s);
        if (len == 0 || len > 63 || p + (int)len + 1 > 12 + 255) return 0;
        buf[p++] = (unsigned char)len;
        memcpy(buf + p, s, len);
        p += (int)len;
        s += len;
        if (*s == '.') s++;
    }
    buf[p++] = 0;
    buf[p++] = qtype >> 8, buf[p++] = qtype & 0xff;
    buf[p++] = 0, buf[p++] = 1; // class IN
    return p;
}

// Skips a (possibly compressed) name at `p`. The position after it, or -1.
static int skip_name(const unsigned char *m, int n, int p) {
    for (int hops = 0; p < n && hops < 128; hops++) {
        unsigned char len = m[p];
        if (len == 0) return p + 1;
        if ((len & 0xc0) == 0xc0) return p + 2 <= n ? p + 2 : -1;
        p += 1 + len;
    }
    return -1;
}

// The addresses in an answer. -1: the name doesn't exist (NXDOMAIN), -2: a
// bad or failed answer, else how many were added.
static int parse_answer(const unsigned char *m, int n, uint16_t id, uint16_t qtype, int port,
                        struct sockaddr_storage *out, socklen_t *lens, int max) {
    if (n < 12 || ((m[0] << 8) | m[1]) != id || !(m[2] & 0x80)) return -2;
    int rcode = m[3] & 0x0f;
    if (rcode == 3) return -1;
    if (rcode != 0) return -2;
    int qd = (m[4] << 8) | m[5], an = (m[6] << 8) | m[7];
    int p = 12;
    for (int i = 0; i < qd; i++) {
        p = skip_name(m, n, p);
        if (p < 0 || p + 4 > n) return -2;
        p += 4;
    }
    int count = 0;
    for (int i = 0; i < an && count < max; i++) {
        p = skip_name(m, n, p);
        if (p < 0 || p + 10 > n) return -2;
        uint16_t type = (uint16_t)((m[p] << 8) | m[p + 1]);
        uint16_t rdlen = (uint16_t)((m[p + 8] << 8) | m[p + 9]);
        p += 10;
        if (p + rdlen > n) return -2;
        if (type == qtype && type == 1 && rdlen == 4) {
            struct sockaddr_in *a = (struct sockaddr_in *)&out[count];
            memset(a, 0, sizeof *out);
            a->sin_family = AF_INET;
            a->sin_port = htons((uint16_t)port);
            memcpy(&a->sin_addr, m + p, 4);
            lens[count++] = sizeof *a;
        } else if (type == qtype && type == 28 && rdlen == 16) {
            struct sockaddr_in6 *a = (struct sockaddr_in6 *)&out[count];
            memset(a, 0, sizeof *out);
            a->sin6_family = AF_INET6;
            a->sin6_port = htons((uint16_t)port);
            memcpy(&a->sin6_addr, m + p, 16);
            lens[count++] = sizeof *a;
        }
        p += rdlen;
    }
    return count;
}

static uint16_t query_id(void) {
    static _Thread_local uint32_t x;
    if (!x) {
        struct timespec ts;
        clock_gettime(CLOCK_MONOTONIC, &ts);
        x = (uint32_t)ts.tv_nsec ^ (uint32_t)getpid() ^ (uint32_t)(uintptr_t)&ts;
        if (!x) x = 1;
    }
    x ^= x << 13, x ^= x >> 17, x ^= x << 5;
    return (uint16_t)x;
}

// Asks the nameservers about `name` (type 1 = A, 28 = AAAA).
// -1: no such name, -2: no answer, else how many addresses.
static int ask(const Conf *c, const char *name, uint16_t qtype, int port, struct sockaddr_storage *out,
               socklen_t *lens, int max) {
    unsigned char q[512], r[1500];
    int result = -2;
    for (int attempt = 0; attempt < c->attempts; attempt++) {
        for (int s = 0; s < c->nservers; s++) {
            struct sockaddr_storage ns;
            socklen_t nslen;
            if (!add_numeric(c->servers[s], 53, &ns, &nslen)) continue;
            int fd = socket(ns.ss_family, SOCK_DGRAM | SOCK_CLOEXEC, 0);
            if (fd < 0) continue;
            uint16_t id = query_id();
            int qn = make_query(q, sizeof q, id, name, qtype);
            if (qn == 0) {
                close(fd);
                return -1;
            }
            if (connect(fd, (struct sockaddr *)&ns, nslen) < 0 || send(fd, q, (size_t)qn, 0) != qn) {
                close(fd);
                continue;
            }
            struct timespec start, now;
            clock_gettime(CLOCK_MONOTONIC, &start);
            for (;;) {
                clock_gettime(CLOCK_MONOTONIC, &now);
                long left = c->timeout * 1000L - ((now.tv_sec - start.tv_sec) * 1000L + (now.tv_nsec - start.tv_nsec) / 1000000L);
                if (left <= 0) break;
                struct pollfd pf = {fd, POLLIN, 0};
                int pr = poll(&pf, 1, (int)left);
                if (pr < 0 && errno == EINTR) continue;
                if (pr <= 0) break;
                ssize_t rn = recv(fd, r, sizeof r, 0);
                if (rn < 0) break;
                int got = parse_answer(r, (int)rn, id, qtype, port, out, lens, max);
                if (got == -2 && rn >= 2 && ((r[0] << 8) | r[1]) != id) continue; // someone else's
                close(fd);
                if (got >= 0 || got == -1) return got;
                result = -2;
                goto next_server;
            }
            close(fd);
        next_server:;
        }
    }
    return result;
}

int bx_dns_lookup(const char *host, int port, struct sockaddr_storage *out, socklen_t *lens, int max,
                  const char **why) {
    if (add_numeric(host, port, &out[0], &lens[0])) return 1;
    size_t hl = strlen(host);
    if (hl == 0 || hl > 253) {
        *why = "no such host";
        return 0;
    }
    int n = hosts_file("/etc/hosts", host, port, out, lens, max);
    if (n > 0) return n;
    if (strcasecmp(host, "localhost") == 0) { // as Go: even without /etc/hosts
        add_numeric("127.0.0.1", port, &out[0], &lens[0]);
        add_numeric("::1", port, &out[1], &lens[1]);
        return 2;
    }
    Conf c;
    read_conf("/etc/resolv.conf", &c);
    // The names to try, in order (as glibc and Go do).
    char names[8][300];
    int nn = 0;
    int dots = 0;
    for (const char *s = host; *s; s++) dots += *s == '.';
    if (host[hl - 1] == '.') {
        snprintf(names[nn++], 300, "%.*s", (int)hl - 1, host);
    } else {
        if (dots >= c.ndots) snprintf(names[nn++], 300, "%s", host);
        for (int i = 0; i < c.nsearch && nn < 7; i++) snprintf(names[nn++], 300, "%s.%s", host, c.search[i]);
        if (dots < c.ndots) snprintf(names[nn++], 300, "%s", host);
    }
    int failed = 0;
    for (int i = 0; i < nn; i++) {
        // IPv4 first: many container networks have no IPv6 route.
        int a = ask(&c, names[i], 1, port, out, lens, max);
        int got = a > 0 ? a : 0;
        int b = ask(&c, names[i], 28, port, out + got, lens + got, max - got);
        if (b > 0) got += b;
        if (got > 0) return got;
        if (a == -2 && b == -2) failed = 1;
    }
    *why = failed ? "the name servers in /etc/resolv.conf didn't answer" : "no such host";
    return 0;
}

#endif
