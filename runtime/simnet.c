// A simulated network, for seeded runs (BINX_SEED, `binx test --seeds`).
//
// Under a seed, a program's connections to itself (net.listen on a port,
// then net.connect to localhost on that port) don't touch the system: each
// connection is two queues in memory, and every decision about it comes
// from the seed. A run with the same seed delivers the same bytes, in the
// same pieces, at the same virtual times, and breaks the same connections
// at the same moments: a network bug found once is replayed exactly.
//
// Faults (BINX_FAULTS, `binx test --faults`) make the simulated network as
// unkind as a real one, by the seed:
//   delay   a write arrives 1 to 100 ms later (the order is kept, as in TCP)
//   split   a read gets only part of what has arrived
//   reset   a connection breaks: both ends see it closed with an error
//   refuse  a connection is refused, as if nothing were listening
//   stall   the network pauses: a write arrives 1 to 30 seconds later, long
//           enough for time limits (read_within, connect_within) to run out
// Each is a percentage, `name:percent` (BINX_FAULTS=reset:10,delay), with a
// default: delay 50, split 50, reset 2, refuse 5, stall 2.
//
// What stays real: connections to other hosts, and to a local port the
// program doesn't listen on itself (a database in Docker, say). Those go
// through the system as usual, and real time passes while they wait.
//
// The scheduler runs a seeded program on one thread, so nothing here needs
// a lock.

#include "bx.h"

#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#define SIM_FD_BASE ((int64_t)1 << 24) // above every real descriptor (nfds <= 1 << 20)

// From sched.c.
int bx_sim_on(void);
uint64_t bx_sim_rand(void);
int64_t bx_sim_ms(void);
void bx_sim_park(BxProc **slot, int64_t fd, int64_t dir);
int bx_sim_unpark(BxProc **slot);
void bx_sim_yield(void);

typedef struct Seg {
    struct Seg *next;
    int64_t at; // virtual ms when it arrives
    int64_t len, off;
    char data[];
} Seg;

// CLOSED: a listener that was closed. Its port stays the program's: a
// connection there is refused inside the simulation, never sent to the
// real network, whose timing would end the replay.
enum { FREE, LISTENER, CONN, CLOSED };

typedef struct {
    int kind;
    int64_t port;
    // A listener: connections waiting to be accepted, stopped or closed.
    int64_t *pending;
    int64_t npend, cap, head;
    int stopped;
    // A connection: what has arrived for this end, the other end.
    int64_t peer; // -1 once the other end closed
    Seg *in, *in_tail;
    int64_t last_at; // when this end's last write arrives at the peer
    int peer_closed; // no more data will come
    int broken; // reset
    int late_write; // wrote once after the other end closed (lost)
    // Processes waiting: [0] to accept or read. (Writes never wait: the
    // simulated network takes everything written.)
    BxProc *waiter[2];
} SimSock;

static SimSock *socks;
static int64_t nsocks, capsocks;

// Network mode and faults, read once from the environment.
static int net_mode = -1; // 1 simulated, 0 real
enum { F_DELAY, F_SPLIT, F_RESET, F_REFUSE, F_STALL, NFAULTS };
static const char *fault_names[NFAULTS] = {"delay", "split", "reset", "refuse", "stall"};
static const int fault_default[NFAULTS] = {50, 50, 2, 5, 2};
static int fault_pct[NFAULTS]; // 0: off

static int roll(int f) { return fault_pct[f] && (int)(bx_sim_rand() % 100) < fault_pct[f]; }

// Called once at start, by sched.c, after BINX_SEED is read: the network
// mode (BINX_NET) and the faults (BINX_FAULTS), or a clear stop.
void bx_simnet_init(int seeded) {
    const char *net = getenv("BINX_NET");
    const char *faults = getenv("BINX_FAULTS");
    if (net && *net && strcmp(net, "sim") && strcmp(net, "real"))
        bx_fatal("BINX_NET must be sim or real, like BINX_NET=real");
    int real = net && !strcmp(net, "real");
    if (!seeded) {
        if (net && !strcmp(net, "sim"))
            bx_fatal("BINX_NET=sim needs BINX_SEED: the network is simulated only in seeded runs");
        if (faults && *faults && strcmp(faults, "none"))
            bx_fatal("BINX_FAULTS needs BINX_SEED: faults are injected only in seeded runs, like BINX_SEED=1 BINX_FAULTS=all");
        net_mode = 0;
        return;
    }
    net_mode = real ? 0 : 1;
    if (!faults || !*faults || !strcmp(faults, "none")) return;
    if (real) bx_fatal("BINX_FAULTS needs the simulated network: leave BINX_NET unset, or set it to sim");
    const char *s = faults;
    while (*s) {
        const char *e = s;
        while (*e && *e != ',') e++;
        const char *colon = memchr(s, ':', (size_t)(e - s));
        size_t nlen = (size_t)((colon ? colon : e) - s);
        int pct = -1;
        if (colon) {
            char *end;
            long v = strtol(colon + 1, &end, 10);
            if (end != e || colon + 1 == e || v < 0 || v > 100)
                bx_fatal("BINX_FAULTS: a fault's percentage is a whole number from 0 to 100, like reset:10");
            pct = (int)v;
        }
        int found = 0;
        if (nlen == 3 && !memcmp(s, "all", 3)) {
            for (int f = 0; f < NFAULTS; f++) fault_pct[f] = pct >= 0 ? pct : fault_default[f];
            found = 1;
        }
        for (int f = 0; f < NFAULTS && !found; f++) {
            if (strlen(fault_names[f]) == nlen && !memcmp(s, fault_names[f], nlen)) {
                fault_pct[f] = pct >= 0 ? pct : fault_default[f];
                found = 1;
            }
        }
        if (!found) {
            char msg[300];
            snprintf(msg, sizeof msg,
                     "BINX_FAULTS: unknown fault \"%.*s\": the faults are delay, split, reset, refuse and stall (or all)",
                     (int)nlen, s);
            bx_fatal(msg);
        }
        s = *e ? e + 1 : e;
    }
}

int bx_simnet_active(void) { return net_mode == 1; }

static int is_sim(int64_t fd) { return fd >= SIM_FD_BASE && fd - SIM_FD_BASE < nsocks; }
int bx_simnet_is(int64_t fd) { return fd >= SIM_FD_BASE; }
static SimSock *sock(int64_t fd) { return &socks[fd - SIM_FD_BASE]; }

static int64_t new_sock(int kind) {
    if (nsocks == capsocks) {
        capsocks = capsocks ? capsocks * 2 : 64;
        socks = realloc(socks, sizeof(SimSock) * (size_t)capsocks);
        if (!socks) bx_fatal("out of memory");
    }
    SimSock *s = &socks[nsocks];
    memset(s, 0, sizeof *s);
    s->kind = kind;
    s->peer = -1;
    return SIM_FD_BASE + nsocks++;
}

// ------------------------------------------------------------ listening

// A simulated listener on `port`, or -1 if the program already listens there.
int64_t bx_simnet_listen(int64_t port) {
    for (int64_t i = 0; i < nsocks; i++)
        if (socks[i].kind == LISTENER && socks[i].port == port) return -1;
    int64_t fd = new_sock(LISTENER);
    sock(fd)->port = port;
    return fd;
}

// The next connection, -1 if the listener was stopped or closed, -2 to park.
int64_t bx_simnet_accept(int64_t fd) {
    if (!is_sim(fd)) return -1;
    SimSock *l = sock(fd);
    if (l->kind != LISTENER || l->stopped) return -1;
    if (l->head < l->npend) {
        int64_t c = l->pending[l->head++];
        bx_sim_yield();
        return c;
    }
    bx_sim_park(&l->waiter[0], fd, 0);
    return -2;
}

void bx_simnet_stop(int64_t fd) {
    if (!is_sim(fd) || sock(fd)->kind != LISTENER) return;
    sock(fd)->stopped = 1;
    bx_sim_unpark(&sock(fd)->waiter[0]);
}

int64_t bx_simnet_stopped(int64_t fd) { return is_sim(fd) && sock(fd)->kind == LISTENER && sock(fd)->stopped; }

// ------------------------------------------------------------ connecting

static int local_host(const BxStr *h) {
    static const char *names[] = {"localhost", "127.0.0.1", "::1", "[::1]", "0.0.0.0", ""};
    for (size_t i = 0; i < sizeof names / sizeof *names; i++)
        if ((int64_t)strlen(names[i]) == h->len && !memcmp(h->data, names[i], (size_t)h->len)) return 1;
    return 0;
}

static void conn_err(const BxStr *host, int64_t port, const char *why) {
    BxProc *p = bx_current();
    char buf[400];
    int n = snprintf(buf, sizeof buf, "could not connect to %.*s:%lld: %s", (int)(host->len > 200 ? 200 : host->len),
                     host->data, (long long)port, why);
    if (n < 0) n = 0;
    if (n >= (int)sizeof buf) n = (int)sizeof buf - 1;
    bx_err_put(p, bx_str_from(buf, n));
}

// A connection to the program's own listener: its fd; -1 refused (the
// reason recorded); -3 not simulated (no such listener here: connect for real).
int64_t bx_simnet_connect(const BxStr *host, int64_t port) {
    if (net_mode != 1 || !local_host(host)) return -3;
    int64_t lfd = -1;
    int closed = 0;
    for (int64_t i = 0; i < nsocks; i++) {
        if (socks[i].kind == LISTENER && socks[i].port == port) lfd = SIM_FD_BASE + i;
        if (socks[i].kind == CLOSED && socks[i].port == port) closed = 1;
    }
    if (lfd < 0 && !closed) return -3;
    if (lfd < 0 || sock(lfd)->stopped) {
        conn_err(host, port, "connection refused (nothing is listening on that port)");
        return -1;
    }
    if (roll(F_REFUSE)) {
        conn_err(host, port, "connection refused (a simulated fault: --faults refuse)");
        return -1;
    }
    int64_t c = new_sock(CONN), s = new_sock(CONN);
    SimSock *l = sock(lfd); // after new_sock, which may move the table
    sock(c)->peer = s;
    sock(s)->peer = c;
    sock(c)->port = sock(s)->port = port;
    if (l->npend == l->cap) {
        l->cap = l->cap ? l->cap * 2 : 16;
        l->pending = realloc(l->pending, sizeof(int64_t) * (size_t)l->cap);
        if (!l->pending) bx_fatal("out of memory");
    }
    l->pending[l->npend++] = s;
    bx_sim_unpark(&l->waiter[0]);
    bx_sim_yield();
    return c;
}

// ------------------------------------------------------------ reading and writing

static void free_segs(SimSock *s) {
    while (s->in) {
        Seg *n = s->in->next;
        free(s->in);
        s->in = n;
    }
    s->in_tail = NULL;
}

static void break_conn(int64_t fd) {
    SimSock *s = sock(fd);
    s->broken = 1;
    free_segs(s);
    bx_sim_unpark(&s->waiter[0]);
}

// Up to `max` bytes into `buf`: how many; 0 at the end of the stream; -1
// if the connection broke; -2 when the caller must park.
int64_t bx_simnet_recv(int64_t fd, char *buf, int64_t max) {
    if (!is_sim(fd) || sock(fd)->kind != CONN) return -1;
    SimSock *s = sock(fd);
    if (s->broken) return -1;
    int64_t now = bx_sim_ms(), avail = 0;
    for (Seg *g = s->in; g && g->at <= now; g = g->next) avail += g->len - g->off;
    if (avail == 0) {
        if (!s->in && s->peer_closed) return 0;
        bx_sim_park(&s->waiter[0], fd, 0);
        return -2;
    }
    int64_t want = avail < max ? avail : max;
    if (want > 1 && roll(F_SPLIT)) want = 1 + (int64_t)(bx_sim_rand() % (uint64_t)want);
    int64_t got = 0;
    while (got < want) {
        Seg *g = s->in;
        int64_t k = g->len - g->off;
        if (k > want - got) k = want - got;
        memcpy(buf + got, g->data + g->off, (size_t)k);
        g->off += k;
        got += k;
        if (g->off == g->len) {
            s->in = g->next;
            if (!s->in) s->in_tail = NULL;
            free(g);
        }
    }
    bx_sim_yield();
    return got;
}

// Writes all `len` bytes: len, or -1 if the connection is closed or broke.
int64_t bx_simnet_send(int64_t fd, const char *data, int64_t len) {
    if (!is_sim(fd) || sock(fd)->kind != CONN) return -1;
    SimSock *s = sock(fd);
    if (s->broken) return -1;
    if (s->peer < 0) {
        // As in TCP, the first write after the other end closed may still
        // be taken (the bytes are lost; the reset comes back later): by
        // the seed. A program can't take a write for a delivery.
        if (!s->late_write && bx_sim_rand() % 2) {
            s->late_write = 1;
            return len;
        }
        return -1;
    }
    int64_t peer = s->peer;
    if (roll(F_RESET)) {
        break_conn(fd);
        break_conn(peer);
        return -1;
    }
    if (len == 0) return 0;
    int64_t now = bx_sim_ms(), at = now;
    if (roll(F_DELAY)) at += 1 + (int64_t)(bx_sim_rand() % 100);
    if (roll(F_STALL)) at += 1000 + (int64_t)(bx_sim_rand() % 29001);
    if (at < s->last_at) at = s->last_at; // bytes arrive in the order sent
    s->last_at = at;
    Seg *g = malloc(sizeof(Seg) + (size_t)len);
    if (!g) bx_fatal("out of memory");
    g->next = NULL;
    g->at = at;
    g->len = len;
    g->off = 0;
    memcpy(g->data, data, (size_t)len);
    SimSock *p = sock(peer);
    if (p->in_tail) p->in_tail->next = g;
    else p->in = g;
    p->in_tail = g;
    if (at <= now) bx_sim_unpark(&p->waiter[0]);
    bx_sim_yield();
    return len;
}

void bx_simnet_close(int64_t fd) {
    if (!is_sim(fd)) return;
    SimSock *s = sock(fd);
    if (s->kind == LISTENER) {
        // Connections nobody accepted: their clients see them closed.
        for (int64_t i = s->head; i < s->npend; i++) {
            SimSock *c = sock(s->pending[i]);
            if (c->peer >= 0) {
                sock(c->peer)->peer_closed = 1;
                sock(c->peer)->peer = -1;
                bx_sim_unpark(&sock(c->peer)->waiter[0]);
            }
            free_segs(c);
            c->kind = FREE;
        }
        free(s->pending);
        s->pending = NULL;
        s->stopped = 1;
        bx_sim_unpark(&s->waiter[0]);
        s->kind = CLOSED;
        return;
    }
    if (s->kind != CONN) return;
    if (s->peer >= 0) {
        SimSock *p = sock(s->peer);
        p->peer_closed = 1;
        p->peer = -1;
        bx_sim_unpark(&p->waiter[0]);
    }
    free_segs(s);
    s->kind = FREE;
}

// ------------------------------------------------------------ the scheduler's side

// The earliest virtual time a waiting reader's data arrives (INT64_MAX: none).
int64_t bx_simnet_next(void) {
    int64_t next = INT64_MAX;
    for (int64_t i = 0; i < nsocks; i++) {
        SimSock *s = &socks[i];
        if (s->kind == CONN && s->waiter[0] && s->in && s->in->at < next) next = s->in->at;
    }
    return next;
}

// Wakes the readers whose data has arrived by `upto`. How many woke.
int bx_simnet_fire(int64_t upto) {
    int woke = 0;
    for (int64_t i = 0; i < nsocks; i++) {
        SimSock *s = &socks[i];
        if (s->kind == CONN && s->waiter[0] && s->in && s->in->at <= upto) woke += bx_sim_unpark(&s->waiter[0]);
    }
    return woke;
}

// A time limit ran out on `p`, waiting on simulated socket `fd`: 1 if it
// was still waiting there (now taken out), 0 if the network is waking it.
int bx_simnet_take(int64_t fd, int64_t dir, BxProc *p) {
    if (!is_sim(fd) || dir < 0 || dir > 1) return 0;
    BxProc **slot = &sock(fd)->waiter[dir];
    if (*slot != p) return 0;
    *slot = NULL;
    return 1;
}
