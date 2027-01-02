// The doors of servers: how many connections are inside one at once, how many
// of them come from the same visitor, and how long one may say nothing
// (net.Limits, http.Limits). And how much memory the bodies of their requests
// take, and the answers they haven't taken yet, all together.
//
// Without this, one stranger with one computer can take every place a server
// has, say nothing, and keep everybody else out. A connection counts from the
// moment it's let in until its socket closes, whoever closes it: the runtime
// too, when its process crashes (bx_fd_forget calls bx_door_left).

#include "bx.h"
#include <netinet/in.h>
#include <pthread.h>
#include <stdatomic.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/resource.h>
#include <sys/socket.h>
#ifdef __APPLE__
#include <sys/sysctl.h>
#else
#include <unistd.h>
#endif

int64_t bx_fd_hold(int64_t h);
void bx_fd_let(void);
int bx_simnet_is(int64_t fd);
int bx_fd_inside(int64_t fd, void *door, void *visitor, void *network, int64_t patience, int64_t slowest); // sched.c
void bx_door_left(void *door, void *visitor);
int bx_sim_on(void);
uint64_t bx_hash_key(int refs, int64_t key); // map.c: with a seed of this run, that nobody outside can know

// One address with connections inside.
typedef struct Visitor {
    uint64_t who[2];
    int64_t inside;
    int64_t kept[2]; // bytes in memory: bodies of requests, and answers
    struct Visitor *network; // the bigger network it's a part of, counted too
    struct Visitor *next;
} Visitor;

typedef struct Door {
    pthread_mutex_t lock;
    // The server, the process that looks at the time, and each connection.
    int64_t refs;
    int64_t inside;
    int64_t most, each, patience; // 0: any number, or for ever
    int64_t network;              // as `each`, for a whole IPv6 site (/48)
    int64_t slowest;              // bytes a second
    int64_t streams, most_streams; // WebSockets and streamed answers
    int own_too;                  // count addresses of private networks too
    int shut;
    Visitor **by_who;
    size_t buckets, visitors;
    // For binx top: a web server's or another's, the port that people come in
    // by, the most that were ever inside, and how many were turned away
    // because their visitor had enough.
    int web, port;
    int64_t highest, refused;
    struct Door *next, *prev;
} Door;

// Whether a server has ended since the program began: until then nobody needs to ask.
_Atomic int bx_doors_shut;

// All doors that are open. Whoever holds this may take a door's lock, never
// the other way round.
static pthread_mutex_t all_doors_lock = PTHREAD_MUTEX_INITIALIZER;
static Door *all_doors;

// A quarter of the files that a program may have open stay free: for its own
// files, its database, and the answers it asks elsewhere.
static int64_t places(void) {
    struct rlimit r;
    if (getrlimit(RLIMIT_NOFILE, &r) != 0 || r.rlim_cur == RLIM_INFINITY || r.rlim_cur > (1 << 20)) return 3 << 18;
    int64_t n = (int64_t)r.rlim_cur / 4 * 3;
    return n > 0 ? n : 1;
}

// `most`, `each` and `patience` (in milliseconds): 0 is no limit, but there are
// never more connections than places. `each` -1: a quarter of the places.
// `patience` -1: nobody looks at the time here (http.serve has its own limits).
int64_t bx_door_new(int64_t most, int64_t each, int64_t patience, int64_t own_too, int64_t slowest) {
    Door *d = calloc(1, sizeof *d);
    if (!d || !(d->by_who = calloc(64, sizeof *d->by_who))) bx_fatal("out of memory");
    pthread_mutex_init(&d->lock, NULL);
    d->buckets = 64;
    d->refs = patience < 0 ? 1 : 2;
    d->most = places();
    if (most > 0 && most < d->most) d->most = most;
    d->each = each >= 0 ? each : d->most < 4 ? 1 : d->most / 4;
    // A provider gives some customers 256 or 65,536 of the networks that count
    // as one visitor: together, those have four visitors' places, and never
    // more than half of all.
    d->network = d->each > d->most / 8 ? d->most / 2 : d->each * 4;
    if (d->network < d->each) d->network = d->each;
    d->slowest = slowest < 0 ? 0 : slowest;
    d->most_streams = d->most - d->most / 4;
    d->patience = patience < 0 ? 0 : patience;
    d->own_too = own_too != 0;
    d->web = patience < 0;
    pthread_mutex_lock(&all_doors_lock);
    if ((d->next = all_doors)) all_doors->prev = d;
    all_doors = d;
    pthread_mutex_unlock(&all_doors_lock);
    return (int64_t)(uintptr_t)d;
}

// What http.set_limits says of the doors of the web servers that start later.
static _Atomic int64_t web_most, web_each = -1, web_own;

static _Atomic int64_t web_streams = -1;
void bx_http_set_streams(int64_t most) { atomic_store(&web_streams, most < 0 ? -1 : most); }

// One more of them, or one less: false when there's no place for it.
int bx_door_streams(void *door, int on) {
    Door *d = door;
    pthread_mutex_lock(&d->lock);
    int ok = !on || d->streams < d->most_streams;
    if (ok) d->streams += on ? 1 : -1;
    pthread_mutex_unlock(&d->lock);
    return ok;
}

void bx_http_set_door(int64_t most, int64_t each, int64_t own_too) {
    if (most >= 0) atomic_store(&web_most, most);
    atomic_store(&web_each, each >= 0 ? each : -1);
    atomic_store(&web_own, own_too);
}

int64_t bx_http_door(void) {
    int64_t door = bx_door_new(atomic_load(&web_most), atomic_load(&web_each), -1, atomic_load(&web_own), 0);
    Door *d = (Door *)(uintptr_t)door;
    int64_t n = atomic_load(&web_streams);
    if (n >= 0) d->most_streams = n && n < d->most ? n : d->most;
    return door;
}

// ---- requests and answers in memory

// How much memory this machine has, or the container that the program is in.
// In a sandbox the file can't be read any more, so it's asked before (sandbox.c).
int64_t bx_machine_memory(void) {
    static _Atomic int64_t known;
    int64_t n = atomic_load(&known);
    if (n) return n;
#ifdef __APPLE__
    size_t size = sizeof n;
    if (sysctlbyname("hw.memsize", &n, &size, NULL, 0) != 0) n = 0;
#else
    n = (int64_t)sysconf(_SC_PHYS_PAGES) * sysconf(_SC_PAGESIZE);
    // Today's cgroups, then the old ones; "max" is no limit.
    const char *files[] = {"/sys/fs/cgroup/memory.max", "/sys/fs/cgroup/memory/memory.limit_in_bytes"};
    for (int i = 0; i < 2; i++) {
        FILE *f = fopen(files[i], "re");
        long long held;
        if (!f) continue;
        if (fscanf(f, "%lld", &held) == 1 && held > 0 && held < n) n = held;
        fclose(f);
    }
#endif
    if (n <= 0) n = (int64_t)1 << 30; // the system doesn't say
    atomic_store(&known, n);
    return n;
}

// What a web server holds in memory for strangers, each kind with a limit of its
// own, so that one can't use up the other's room: 0 the bodies of requests
// (http.Limits.kept), 1 answers that their clients haven't taken yet (unread).
// -1 is a quarter of the memory, 0 any number.
static _Atomic int64_t kept_most[2] = {-1, -1}, kept_now[2];
static _Atomic int64_t kept_said[2]; // when it was last written down that there's no room

void bx_http_set_kept(int64_t which, int64_t bytes) { atomic_store(&kept_most[which], bytes < 0 ? -1 : bytes); }

// There's no room for anybody: said at most once a minute, for whoever runs
// the server and wonders about the 503s.
static void no_room(int64_t which, int64_t most) {
    int64_t now = bx_time_now_ms(), said = atomic_load(&kept_said[which]);
    if (said && now - said < 60000) return;
    if (!atomic_compare_exchange_strong(&kept_said[which], &said, now)) return;
    fprintf(stderr, "http: no room for more %s: they may take %lld bytes together (http.Limits.%s), and some clients get a 503\n",
            which ? "answers" : "uploads", (long long)most, which ? "unread" : "kept");
}

// `n` more bytes for a visitor who's inside: 0 when its own share is full, -1 when
// there's no room for anybody (then somebody else may give way: bx_http_hold).
// Those of a body count when they're here, not when they're announced: else
// somebody could take all the room by announcing. One visitor gets a quarter of
// it, a whole IPv6 site half, and both at least one body of the largest size
// (twice, as it's counted while it comes in), or one answer of any size.
int bx_door_keep(void *visitor, void *door, int64_t which, int64_t n) {
    int64_t one = which ? n : 2 * bx_http_most(0, -1), most = atomic_load(&kept_most[which]);
    // (Counted also without a limit: bx_door_drop takes off what ends, and a limit may come.)
    int any = most == 0;
    if (any) most = INT64_MAX;
    if (most < 0) most = bx_machine_memory() / 4 > one ? bx_machine_memory() / 4 : one;
    if (atomic_fetch_add(&kept_now[which], n) + n > most && !any) {
        atomic_fetch_sub(&kept_now[which], n);
        no_room(which, most);
        return -1;
    }
    if (!visitor) return 1;
    Door *d = door;
    Visitor *v = visitor, *net = v->network;
    int64_t each = most / 4 > one ? most / 4 : one, site = most / 2 > one ? most / 2 : one;
    pthread_mutex_lock(&d->lock);
    int ok = any || (v->kept[which] + n <= each && (!net || net->kept[which] + n <= site));
    if (ok) {
        v->kept[which] += n;
        if (net) net->kept[which] += n;
    }
    pthread_mutex_unlock(&d->lock);
    if (!ok) atomic_fetch_sub(&kept_now[which], n);
    return ok;
}

void bx_door_drop(void *visitor, void *door, int64_t which, int64_t n) {
    if (visitor) {
        Door *d = door;
        pthread_mutex_lock(&d->lock);
        for (Visitor *v = visitor; v; v = v->network) v->kept[which] -= n;
        pthread_mutex_unlock(&d->lock);
    }
    atomic_fetch_sub(&kept_now[which], n);
}

// Who holds the most of all here, when that's over `times` what `visitor` would have
// with `need` bytes more: an address, or a whole IPv6 site. NULL when it's nobody. Only
// to compare with: it may be gone a moment later.
void *bx_door_greedy(void *door, void *visitor, int which, int64_t need, int64_t times) {
    Door *d = door;
    Visitor *me = visitor, *net = me ? me->network : NULL, *most = NULL;
    pthread_mutex_lock(&d->lock);
    for (size_t i = 0; i < d->buckets; i++) {
        for (Visitor *v = d->by_who[i]; v; v = v->next) {
            if (v == me || v == net) continue;
            // An address before the site it's in, when it holds as much by itself.
            if (!most || v->kept[which] > most->kept[which] || (v->kept[which] == most->kept[which] && v->network == most)) most = v;
        }
    }
    int64_t has = me ? me->kept[which] : 0;
    if (most && most->kept[which] / times <= has + need) most = NULL;
    pthread_mutex_unlock(&d->lock);
    return most;
}

static void let_go(Door *d) { // with the lock, which it gives back
    int last = --d->refs == 0;
    pthread_mutex_unlock(&d->lock);
    if (!last) return;
    pthread_mutex_lock(&all_doors_lock);
    if (d->next) d->next->prev = d->prev;
    if (d->prev) d->prev->next = d->next;
    else all_doors = d->next;
    pthread_mutex_unlock(&all_doors_lock);
    pthread_mutex_destroy(&d->lock);
    free(d->by_who);
    free(d);
}

// The places of each server, for binx top.
void bx_doors_tell(void (*tell)(void *with, const char *what, const int64_t n[5]), void *with) {
    int web = 0;
    pthread_mutex_lock(&all_doors_lock);
    for (Door *d = all_doors; d; d = d->next) {
        pthread_mutex_lock(&d->lock);
        int64_t n[] = {d->port, d->inside, d->most, d->highest, d->refused};
        int open = !d->shut || d->inside;
        pthread_mutex_unlock(&d->lock);
        web |= open && d->web;
        if (open) tell(with, d->web ? "web" : "net", n);
    }
    pthread_mutex_unlock(&all_doors_lock);
    for (int i = 0; web && i < 2; i++) {
        int64_t most = atomic_load(&kept_most[i]);
        int64_t n[] = {0, atomic_load(&kept_now[i]), most < 0 ? bx_machine_memory() / 4 : most, 0, 0};
        tell(with, i ? "answers" : "uploads", n);
    }
}

// The port that a connection came in by, 0 for a Unix socket.
static int port_of(int64_t fd) {
    struct sockaddr_storage a;
    socklen_t n = sizeof a;
    if (getsockname((int)fd, (struct sockaddr *)&a, &n) != 0) return 0;
    if (a.ss_family == AF_INET) return ntohs(((struct sockaddr_in *)&a)->sin_port);
    return a.ss_family == AF_INET6 ? ntohs(((struct sockaddr_in6 *)&a)->sin6_port) : 0;
}

int64_t bx_door_full(int64_t door) {
    Door *d = (Door *)(uintptr_t)door;
    pthread_mutex_lock(&d->lock);
    int full = d->inside >= d->most;
    pthread_mutex_unlock(&d->lock);
    return full;
}

// The address behind a socket, as one visitor: 0 for one that isn't counted. An
// IPv6 customer gets 2^64 addresses or more, so those count as one.
static int who_is(int64_t fd, int own_too, uint64_t who[2]) {
    struct sockaddr_storage a;
    socklen_t n = sizeof a;
    if (getpeername((int)fd, (struct sockaddr *)&a, &n) != 0) return 0;
    uint32_t v4;
    if (a.ss_family == AF_INET) {
        v4 = ntohl(((struct sockaddr_in *)&a)->sin_addr.s_addr);
    } else if (a.ss_family == AF_INET6) {
        const struct in6_addr *v6 = &((struct sockaddr_in6 *)&a)->sin6_addr;
        if (!IN6_IS_ADDR_V4MAPPED(v6)) {
            int own = IN6_IS_ADDR_LOOPBACK(v6) || IN6_IS_ADDR_LINKLOCAL(v6) || (v6->s6_addr[0] & 0xfe) == 0xfc;
            memcpy(&who[0], v6->s6_addr, 8);
            who[1] = 6;
            return own_too || !own;
        }
        memcpy(&v4, v6->s6_addr + 12, 4);
        v4 = ntohl(v4);
    } else {
        return 0; // a Unix socket: its file says who may come
    }
    int own = v4 >> 24 == 127 || v4 >> 24 == 10 || v4 >> 20 == 0xac1 || v4 >> 16 == 0xc0a8 || v4 >> 16 == 0xa9fe ||
              v4 >> 22 == 0x6440 >> 6;
    who[0] = v4;
    who[1] = 4;
    return own_too || !own;
}

static Visitor **place_of(Door *d, const uint64_t who[2]) {
    Visitor **v = &d->by_who[bx_hash_key(0, (int64_t)(who[0] ^ who[1] << 61)) & (d->buckets - 1)];
    while (*v && ((*v)->who[0] != who[0] || (*v)->who[1] != who[1])) v = &(*v)->next;
    return v;
}

#define SITE 5 // in who[1], where an address has 4 or 6

static void more_buckets(Door *d) {
    size_t was = d->buckets;
    Visitor **old = d->by_who, **all = calloc(was * 4, sizeof *all);
    if (!all) return; // slower, and still right
    d->by_who = all;
    d->buckets = was * 4;
    for (size_t i = 0; i < was; i++) {
        for (Visitor *v = old[i], *next; v; v = next) {
            next = v->next;
            Visitor **to = place_of(d, v->who);
            v->next = NULL;
            *to = v;
        }
    }
    free(old);
}

static Visitor *new_visitor(Door *d, const uint64_t who[2]) {
    Visitor *v = calloc(1, sizeof *v);
    if (!v) bx_fatal("out of memory");
    memcpy(v->who, who, sizeof v->who);
    *place_of(d, who) = v;
    if (++d->visitors > d->buckets * 2) more_buckets(d);
    return v;
}

// One more connection of `who`: NULL when it, or the network it's in, has as many
// inside as it may.
static Visitor *one_more(Door *d, const uint64_t who[2]) {
    Visitor *v = *place_of(d, who), *net = NULL;
    if (v && v->inside >= d->each) return NULL;
    if (who[1] == 6) { // the first 6 bytes of its 8
        uint64_t site[2] = {who[0], SITE};
        memset((char *)&site[0] + 6, 0, 2);
        net = *place_of(d, site);
        if (net && net->inside >= d->network) return NULL;
        if (!net) net = new_visitor(d, site);
        net->inside++;
    }
    if (!v) {
        v = new_visitor(d, who);
        v->network = net;
    }
    v->inside++;
    return v;
}

// The port that the server behind this door listens on, for `binx top`: known before
// anybody comes.
void bx_door_at(int64_t door, int64_t h) {
    Door *d = (Door *)(uintptr_t)door;
    int64_t fd = bx_fd_hold(h);
    if (fd >= 0 && !bx_simnet_is(fd)) {
        pthread_mutex_lock(&d->lock);
        d->port = port_of(fd);
        pthread_mutex_unlock(&d->lock);
    }
    bx_fd_let();
}

// Lets the connection `h` in: 0 when its visitor has as many inside as it may.
int64_t bx_door_in(int64_t door, int64_t h) {
    Door *d = (Door *)(uintptr_t)door;
    int64_t fd = bx_fd_hold(h);
    if (fd < 0 || bx_simnet_is(fd)) { // closed, or a seeded test: its network has no strangers
        bx_fd_let();
        return 1;
    }
    uint64_t who[2];
    int counted = d->each > 0 && who_is(fd, d->own_too, who);
    Visitor *v = NULL;
    pthread_mutex_lock(&d->lock);
    if (counted && !(v = one_more(d, who))) {
        d->refused++;
        pthread_mutex_unlock(&d->lock);
        bx_fd_let();
        return 0;
    }
    if (++d->inside > d->highest) d->highest = d->inside;
    d->refs++;
    pthread_mutex_unlock(&d->lock);
    if (!bx_fd_inside(fd, d, v, v ? v->network : NULL, d->patience, d->slowest)) bx_door_left(d, v); // no slot for so high a number
    bx_fd_let();
    return 1;
}

// A connection that was let in has closed.
void bx_door_left(void *door, void *visitor) {
    Door *d = door;
    Visitor *v = visitor;
    pthread_mutex_lock(&d->lock);
    d->inside--;
    while (v) {
        Visitor *net = v->network;
        if (--v->inside == 0) {
            *place_of(d, v->who) = v->next;
            d->visitors--;
            free(v);
        }
        v = net;
    }
    let_go(d);
}

// The process that looks at a web server's times has a part in its door too.
void bx_door_join(int64_t door) {
    Door *d = (Door *)(uintptr_t)door;
    pthread_mutex_lock(&d->lock);
    d->refs++;
    pthread_mutex_unlock(&d->lock);
}

// Nobody else comes in: the server's part of the door ends.
void bx_door_shut(int64_t door) {
    Door *d = (Door *)(uintptr_t)door;
    pthread_mutex_lock(&d->lock);
    d->shut = 1;
    atomic_store(&bx_doors_shut, 1);
    let_go(d);
}

// Whether its server has ended. (Who asks is inside, so the door is there.)
int bx_door_over(void *door) {
    Door *d = door;
    pthread_mutex_lock(&d->lock);
    int over = d->shut;
    pthread_mutex_unlock(&d->lock);
    return over;
}

// For the process that looks at the time: how many milliseconds until its next
// look, or 0 when it's not needed any more, and the door is no longer its. `gone`:
// whether the server's process has ended. One that crashed didn't shut its door.
int64_t bx_door_look(int64_t door, int64_t gone) {
    Door *d = (Door *)(uintptr_t)door;
    pthread_mutex_lock(&d->lock);
    if (gone && !d->shut) {
        d->shut = 1;
        atomic_store(&bx_doors_shut, 1);
        d->refs--;
    }
    if ((d->shut && d->inside == 0) || bx_sim_on()) {
        let_go(d);
        return 0;
    }
    int64_t ms = d->patience / 10;
    pthread_mutex_unlock(&d->lock);
    return ms <= 0 || ms > 1000 ? 1000 : ms;
}
