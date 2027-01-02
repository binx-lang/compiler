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
// With simulated nodes (the sim module: several programs' worth of
// processes in one test, each reached by its name), three more, on messages
// between two nodes:
//   crash      one of the two nodes crashes (every process on it stops, its
//              connections break) and starts again 1 to 5 seconds later
//   partition  the link between them is cut, one way or both, for 100 ms
//              to 10 seconds: messages wait, connects hang
//   skew       (when a node starts) its wall clock is off by up to a second
// Two on messages without a connection (net.udp), whose `delay` also changes
// their order, since each one takes its own time:
//   lose    a message never arrives
//   twice   a message arrives two times
// And one on files:
//   disk    the disk stands still: a sync takes 1 to 30 seconds
// Each is a percentage, `name:percent` (BINX_FAULTS=reset:10,delay), with a
// default: delay 50, split 50, reset 2, refuse 5, stall 2, crash 1,
// partition 2, skew 50, disk 2, lose 5, twice 2.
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
#include <strings.h>

#define SIM_FD_BASE ((int64_t)1 << 24) // above every real descriptor (nfds <= 1 << 20)

// From sched.c.
int bx_sim_on(void);
uint64_t bx_sim_rand(void);
int64_t bx_sim_ms(void);
void bx_sim_park(int64_t fd, int64_t dir);
void bx_sim_unpark(BxProc *p);
void bx_sim_yield(void);
int32_t bx_sim_node_current(void);
void bx_sim_names_gone(int32_t node);
void bx_sim_node_set(int32_t node);
void bx_sim_check_stop(void);
int bx_sim_node_stop(int32_t node);
void bx_sim_node_spawn(void *fn, void *start, void *ready, int64_t id);
void *bx_retain(void *o);

void *bx_http_keep(void *o); // runtime.c

typedef struct Seg {
    struct Seg *next;
    int64_t at; // virtual ms when it arrives
    int64_t len, off;
    int32_t node; // a message's sender (net.udp): its node and port
    int32_t port;
    char data[];
} Seg;

// CLOSED: a listener that was closed. Its port stays the program's: a
// connection there is refused inside the simulation, never sent to the
// real network, whose timing would end the replay.
// UDP: a socket for messages. What came waits in `in`, the soonest first.
enum { FREE, LISTENER, CONN, CLOSED, UDP };

// A segment held by a partition: it arrives when the link heals.
#define HELD INT64_MAX

// The processes waiting on a socket in one direction, in the order they
// began: several may (acceptors on one listener, readers of one connection).
typedef struct {
    BxProc **procs;
    int n, cap;
} Waiters;

typedef struct {
    int kind;
    int64_t port;
    // Which process it closes with, as a real socket's (FdSlot.owner).
    uint64_t owner;
    uint64_t opener; // as FdSlot.opener
    int pinned;      // as FdSlot.pinned
    // The node this end belongs to, and the node of the other end.
    int32_t node, from;
    // A connect waiting for a partition to heal: the node and port it goes
    // to, and when it gives up, as TCP does after its retries.
    int connecting;
    int32_t to;
    int64_t give_up_at;
    // What a partition holds back for this end: the other end's close or
    // reset (bytes held are segments with `at` HELD).
    int fin_held, rst_held;
    // A listener: connections waiting to be accepted, stopped or closed.
    int64_t *pending;
    int64_t npend, cap, head;
    int stopped;
    int local; // listens on 127.0.0.1 or ::1: other nodes are refused
    // A connection: what has arrived for this end, the other end.
    int64_t peer; // -1 once the other end closed
    Seg *in, *in_tail;
    int64_t last_at; // when this end's last write arrives at the peer
    int peer_closed; // no more data will come
    int broken; // reset
    int late_write; // wrote once after the other end closed (lost)
    // UDP: the node (`to`) and port it only exchanges messages with (0: any).
    int64_t to_port;
    // Processes waiting: [0] to accept or read, [1] for a connect to go
    // through. (Writes never wait: the network takes everything written.)
    Waiters waiters[2];
} SimSock;

static SimSock *socks;
static int64_t nsocks, capsocks;

// Network mode and faults, read once from the environment.
static int net_mode = -1; // 1 simulated, 0 real
enum { F_DELAY, F_SPLIT, F_RESET, F_REFUSE, F_STALL, F_CRASH, F_PARTITION, F_SKEW, F_DISK, F_LOSE, F_TWICE, NFAULTS };
static const char *fault_names[NFAULTS] = {"delay", "split", "reset", "refuse", "stall", "crash", "partition", "skew", "disk", "lose", "twice"};
static const int fault_default[NFAULTS] = {50, 50, 2, 5, 2, 1, 2, 50, 2, 5, 2};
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
                     "BINX_FAULTS: unknown fault \"%.*s\": the faults are delay, split, reset, refuse, stall, crash, partition, skew, disk, lose and twice (or all)",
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
    s->owner = bx_proc_now_serial() | OWNER_UNUSED;
    s->node = s->from = bx_sim_node_current();
    return SIM_FD_BASE + nsocks++;
}

// The running process waits on socket `fd` (it parks next).
static void wait_on(int64_t fd, int dir) {
    bx_sim_park(fd, dir); // first: a process asked to stop ends here
    Waiters *w = &sock(fd)->waiters[dir];
    if (w->n == w->cap) {
        w->cap = w->cap ? w->cap * 2 : 1;
        w->procs = realloc(w->procs, sizeof *w->procs * (size_t)w->cap);
        if (!w->procs) bx_fatal("out of memory");
    }
    w->procs[w->n++] = bx_current();
}

// Something happened on socket `s`: wakes every process waiting in `dir`, as
// a real socket does. Each tries again, and those that find nothing wait
// again. How many woke.
static int wake(SimSock *s, int dir) {
    Waiters w = s->waiters[dir];
    s->waiters[dir] = (Waiters){0};
    for (int i = 0; i < w.n; i++) bx_sim_unpark(w.procs[i]);
    free(w.procs);
    return w.n;
}

// ------------------------------------------------------------ nodes

typedef struct {
    char name[64];
    int alive;
    // What starts it again: sim's node_main, its start function and its
    // ready channel (kept from its first start), and when (0: not due).
    void *fn, *start, *ready;
    int64_t restart_at;
    int64_t skew_ms; // its wall clock's error
    int64_t disk_ms; // how much longer each sync takes
} SimNode;

static SimNode *nodes; // [0] is the test itself, always up
static int64_t nnodes, capnodes;

// A one-way cut between two nodes, until a virtual time (HELD: until healed).
typedef struct {
    int32_t from, to;
    int64_t until;
} Cut;
static Cut *cuts;
static int64_t ncuts, capcuts;

static void nodes_ready(void) {
    if (nnodes) return;
    capnodes = 8;
    nodes = calloc((size_t)capnodes, sizeof(SimNode));
    if (!nodes) bx_fatal("out of memory");
    nodes[0].alive = 1;
    nnodes = 1;
}

// Is `id` the number of a node? Sets the test itself up too (0), which is there before
// any other. A number that sim never gave stops the process, saying so.
static void must_be_node(int64_t id) {
    if (net_mode != 1) bx_panic_msg("sim: this needs a seeded run: `binx test --seed 1` or `--seeds 100` (nodes, crashes and partitions exist only in the simulation)");
    nodes_ready();
    if (id >= 0 && id < nnodes) return;
    char msg[120];
    snprintf(msg, sizeof msg, "sim: there is no node with the number %lld: sim.node, sim.named and sim.test give one", (long long)id);
    bx_panic_msg(msg);
}

// (Capitals don't count in a host's name: an address is written small by `http`.)
static int64_t node_named(const BxStr *h) {
    nodes_ready();
    for (int64_t i = 1; i < nnodes; i++)
        if ((int64_t)strlen(nodes[i].name) == h->len && !strncasecmp(nodes[i].name, h->data, (size_t)h->len)) return i;
    return -1;
}

// Is the link from -> to cut now?
static int cut(int32_t from, int32_t to) {
    if (from == to) return 0;
    int64_t now = bx_sim_ms();
    for (int64_t i = 0; i < ncuts; i++)
        if (cuts[i].from == from && cuts[i].to == to && cuts[i].until > now) return 1;
    return 0;
}

static int64_t link_heals(void); // below: the cuts whose time is over end now

// ------------------------------------------------------------ listening

// A simulated listener on `port`, or -1 if the program already listens there.
int64_t bx_simnet_listen(int64_t port, int local) {
    bx_sim_check_stop();
    int32_t me = bx_sim_node_current();
    // Port 0 asks for a free one: the first above 49151.
    int any = port == 0;
    if (any) port = 49152;
    for (int64_t i = 0; i < nsocks; i++)
        if (socks[i].kind == LISTENER && socks[i].port == port && socks[i].node == me) {
            if (!any) return -1;
            port++;
            i = -1; // look again from the start
        }
    int64_t fd = new_sock(LISTENER);
    sock(fd)->port = port;
    sock(fd)->local = local;
    return fd;
}

// The node at the other end of a connection, -1 once it's closed.
int64_t bx_simnet_peer(int64_t fd) { return is_sim(fd) && (sock(fd)->kind == CONN || sock(fd)->kind == UDP) ? sock(fd)->from : -1; }

int64_t bx_simnet_port(int64_t fd) { return is_sim(fd) ? sock(fd)->port : 0; }

// The next connection, -1 if the listener was stopped or closed, -2 to park.
int64_t bx_simnet_accept(int64_t fd) {
    bx_sim_check_stop();
    if (!is_sim(fd)) return -1;
    SimSock *l = sock(fd);
    if (l->kind != LISTENER || l->stopped) return -1;
    if (l->head < l->npend) {
        int64_t c = l->pending[l->head++];
        sock(c)->owner = bx_proc_now_serial() | OWNER_UNUSED;
        bx_sim_yield();
        return c;
    }
    wait_on(fd, 0);
    return -2;
}

void bx_simnet_stop(int64_t fd) {
    if (!is_sim(fd) || sock(fd)->kind != LISTENER) return;
    sock(fd)->stopped = 1;
    wake(sock(fd), 0);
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
    bx_err_say(p, buf, n);
}

// Makes the connection from client socket `c` to `node`'s listener on
// `port`: 1, or 0 refused (the reason recorded).
static int link_up(int64_t c, int32_t node, const BxStr *host, int64_t port) {
    int64_t lfd = -1;
    for (int64_t i = 0; i < nsocks; i++)
        if (socks[i].kind == LISTENER && socks[i].port == port && socks[i].node == node) lfd = SIM_FD_BASE + i;
    if (lfd < 0 || sock(lfd)->stopped) {
        conn_err(host, port, node && !nodes[node].alive ? "connection refused (the node is down)"
                                                        : "connection refused (nothing is listening on that port)");
        return 0;
    }
    if (sock(lfd)->local && sock(c)->node != node) {
        conn_err(host, port, "connection refused (the server listens only for its own computer, on 127.0.0.1 or ::1)");
        return 0;
    }
    int64_t s = new_sock(CONN);
    SimSock *l = sock(lfd); // after new_sock, which may move the table
    sock(c)->peer = s;
    sock(s)->peer = c;
    sock(s)->owner = 0; // nobody's until it's accepted
    sock(c)->port = sock(s)->port = port;
    sock(s)->node = node;
    sock(s)->from = sock(c)->node;
    sock(c)->from = node;
    if (l->npend == l->cap) {
        l->cap = l->cap ? l->cap * 2 : 16;
        l->pending = realloc(l->pending, sizeof(int64_t) * (size_t)l->cap);
        if (!l->pending) bx_fatal("out of memory");
    }
    l->pending[l->npend++] = s;
    wake(l, 0);
    return 1;
}

// How long a connect across a cut link keeps trying, as TCP does (macOS
// gives up after 75 seconds; Linux after about two minutes).
#define CONNECT_GIVES_UP_MS 75000

// A connection to the program's own listener, or to a simulated node's: its
// fd (connecting, if a cut link holds it back); -1 refused (the reason
// recorded); -3 not simulated (no such listener here: connect for real).
int64_t bx_simnet_connect(const BxStr *host, int64_t port) {
    if (net_mode != 1) return -3;
    bx_sim_check_stop();
    nodes_ready();
    int32_t me = bx_sim_node_current();
    int64_t to;
    if (local_host(host)) {
        to = me;
    } else if (host->len == 4 && !memcmp(host->data, "test", 4)) {
        to = 0;
    } else {
        to = node_named(host);
        if (to < 0) return -3;
    }
    if (to == me) {
        // The node's own port: simulated if it listens or listened there.
        int known = 0;
        for (int64_t i = 0; i < nsocks; i++)
            if ((socks[i].kind == LISTENER || socks[i].kind == CLOSED) && socks[i].port == port &&
                socks[i].node == me)
                known = 1;
        if (!known) return -3;
    }
    if (roll(F_REFUSE)) {
        conn_err(host, port, "connection refused (a simulated fault: --faults refuse)");
        return -1;
    }
    link_heals();
    int64_t c = new_sock(CONN);
    sock(c)->port = port;
    if (cut(me, (int32_t)to) || cut((int32_t)to, me)) {
        sock(c)->connecting = 1;
        sock(c)->to = (int32_t)to;
        sock(c)->give_up_at = bx_sim_ms() + CONNECT_GIVES_UP_MS;
        return c;
    }
    if (!link_up(c, (int32_t)to, host, port)) {
        sock(c)->kind = FREE;
        return -1;
    }
    bx_sim_yield();
    return c;
}

// Is a connect done? 0 connected; -1 failed (the reason recorded, the
// socket closed); -2 when the caller must park (a cut link holds it).
int64_t bx_simnet_connected(int64_t fd, const BxStr *host, int64_t port) {
    bx_sim_check_stop();
    if (!is_sim(fd) || sock(fd)->kind != CONN) return -1;
    SimSock *s = sock(fd);
    if (!s->connecting) return 0;
    link_heals();
    s = sock(fd);
    if (s->broken) {
        conn_err(host, port, "connection reset (its node crashed)");
        s->kind = FREE;
        return -1;
    }
    if (!cut(s->node, s->to) && !cut(s->to, s->node)) {
        s->connecting = 0;
        if (!link_up(fd, s->to, host, port)) {
            sock(fd)->kind = FREE;
            return -1;
        }
        return 0;
    }
    if (bx_sim_ms() >= s->give_up_at) {
        conn_err(host, port, "connection timed out (a simulated partition: the network between the nodes is cut)");
        s->kind = FREE;
        return -1;
    }
    wait_on(fd, 1);
    return -2;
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
    wake(s, 0);
}

// Up to `max` bytes into `buf`: how many; 0 at the end of the stream; -1
// if the connection broke; -2 when the caller must park.
int64_t bx_simnet_recv(int64_t fd, char *buf, int64_t max) {
    bx_sim_check_stop();
    link_heals();
    if (!is_sim(fd) || sock(fd)->kind != CONN) return -1;
    SimSock *s = sock(fd);
    s->owner = bx_proc_now_serial();
    if (s->broken) return -1;
    int64_t now = bx_sim_ms(), avail = 0;
    for (Seg *g = s->in; g && g->at <= now; g = g->next) avail += g->len - g->off;
    if (avail == 0) {
        if (!s->in && s->peer_closed) return 0;
        wait_on(fd, 0);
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

// Whether the other end of simulated connection `fd` has closed (and all it sent has
// arrived, read or not) or the connection broke.
int bx_simnet_gone(int64_t fd) {
    if (!is_sim(fd) || sock(fd)->kind != CONN) return 1;
    SimSock *s = sock(fd);
    return s->broken || (s->peer_closed && (!s->in || s->in_tail->at <= bx_sim_ms()));
}

// Whether bx_simnet_recv on connection `fd` would return at once (data,
// the end, or a failure) instead of parking: for bx_tls_gone.
int bx_simnet_ready(int64_t fd) {
    SimSock *s = sock(fd);
    return s->broken || (!s->in && s->peer_closed) || (s->in && s->in->at <= bx_sim_ms());
}

static void node_crash(int64_t id, int64_t restart_in);

// Faults between two nodes, by the seed, as `me` sends to `them`. 1: one of
// the two crashed (never the test itself), and the message went with it.
static int node_faults(int32_t me, int32_t them) {
    if (me == them) return 0;
    if (roll(F_CRASH) && (me || them)) {
        int64_t victim = !me ? them : !them ? me : (bx_sim_rand() % 2 ? me : them);
        node_crash(victim, 1000 + (int64_t)(bx_sim_rand() % 4001));
        bx_sim_check_stop(); // the sender's own node: it stops here
        return 1;
    }
    if (roll(F_PARTITION)) {
        int64_t until = bx_sim_ms() + 100 + (int64_t)(bx_sim_rand() % 9901);
        int both = (int)(bx_sim_rand() % 2);
        if (ncuts + 2 > capcuts) {
            capcuts = capcuts ? capcuts * 2 : 16;
            cuts = realloc(cuts, sizeof(Cut) * (size_t)capcuts);
            if (!cuts) bx_fatal("out of memory");
        }
        cuts[ncuts++] = (Cut){me, them, until};
        if (both) cuts[ncuts++] = (Cut){them, me, until};
    }
    return 0;
}

// Writes all `len` bytes: len, or -1 if the connection is closed or broke.

int64_t bx_simnet_send(int64_t fd, const char *data, int64_t len) {
    bx_sim_check_stop();
    link_heals();
    if (!is_sim(fd) || sock(fd)->kind != CONN) return -1;
    SimSock *s = sock(fd);
    if (!s->pinned) s->owner = bx_proc_now_serial();
    if (s->broken || s->connecting) return -1;
    if (s->peer < 0) {
        // As in TCP, the first write after the other end closed may still
        // be taken (the bytes are lost; the reset comes back later): by
        // the seed. A program can't take a write for a delivery.
        if (!s->late_write && bx_sim_rand() % 2) {
            s->late_write = 1;
            return len;
        }
        s->late_write = 1; // one that failed is never followed by one that's taken
        return -1;
    }
    int64_t peer = s->peer;
    int32_t me = s->node, them = sock(peer)->node;
    if (node_faults(me, them)) return -1;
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
    int held = cut(me, them);
    if (held) at = HELD; // a cut link: it arrives when the link heals
    else s->last_at = at;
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
    if (!held && at <= now) wake(p, 0);
    bx_sim_yield();
    return len;
}

// ------------------------------------------------------------ messages (net.udp)

static int64_t udp_at(int32_t node, int64_t port) {
    for (int64_t i = 0; i < nsocks; i++)
        if (socks[i].kind == UDP && socks[i].node == node && socks[i].port == port) return SIM_FD_BASE + i;
    return -1;
}

// A socket for messages on `port` (0: any free one), or -1 when this node
// has one there.
int64_t bx_simnet_udp(int64_t port, int local) {
    bx_sim_check_stop();
    int32_t me = bx_sim_node_current();
    if (port && udp_at(me, port) >= 0) return -1;
    if (!port)
        for (port = 49152; udp_at(me, port) >= 0;) port++;
    int64_t fd = new_sock(UDP);
    sock(fd)->port = port;
    sock(fd)->local = local;
    return fd;
}

// The simulated node that `host` is, -1 when it's a real computer. To
// connect, this node's own port counts only if a socket is there: else it's
// another program's (a name server in Docker, say).
int64_t bx_simnet_udp_node(const char *host, int64_t port, int for_connect) {
    if (net_mode != 1) return -1;
    nodes_ready();
    int32_t me = bx_sim_node_current();
    BxStr *h = bx_str_from(host, (int64_t)strlen(host));
    int64_t to = local_host(h) ? me : !strcmp(host, "test") ? 0 : node_named(h);
    bx_release(h);
    int a, b;
    char end;
    if (to < 0 && sscanf(host, "10.0.%3d.%3d%c", &a, &b, &end) == 2 && b >= 1 && b <= 250 && a * 250 + b - 1 < nnodes) to = a * 250 + b - 1;
    return for_connect && to == me && udp_at(me, port) < 0 ? -1 : to;
}

// Is it a socket for messages, still open? (A closed one keeps its number.)
int bx_simnet_udp_is(int64_t fd) { return is_sim(fd) && sock(fd)->kind == UDP; }

// A socket that only exchanges messages with `node`'s `port`.
int64_t bx_simnet_udp_connect(int64_t node, int64_t port) {
    int64_t fd = bx_simnet_udp(0, 0);
    sock(fd)->to = sock(fd)->from = (int32_t)node;
    sock(fd)->to_port = port;
    return fd;
}

static void message(int64_t to, int32_t node, int64_t port, const char *data, int64_t len) {
    int64_t now = bx_sim_ms(), at = now;
    if (roll(F_DELAY)) at += 1 + (int64_t)(bx_sim_rand() % 100);
    if (roll(F_STALL)) at += 1000 + (int64_t)(bx_sim_rand() % 29001);
    Seg *g = malloc(sizeof(Seg) + (size_t)len);
    if (!g) bx_fatal("out of memory");
    *g = (Seg){.at = at, .len = len, .node = node, .port = (int32_t)port};
    memcpy(g->data, data, (size_t)len);
    Seg **p = &sock(to)->in;
    while (*p && (*p)->at <= at) p = &(*p)->next;
    g->next = *p;
    *p = g;
    if (at <= now) wake(sock(to), 0);
}

// Sends one message to `node`'s `port` (-1: the one it's connected to). 0,
// also when it gets lost, as on a real network; -1 when a connected one's
// other side isn't there.
int64_t bx_simnet_udp_send(int64_t fd, int64_t node, int64_t port, const char *data, int64_t len) {
    bx_sim_check_stop();
    link_heals();
    if (!is_sim(fd) || sock(fd)->kind != UDP) return -1;
    int connected = node < 0;
    if (connected) {
        node = sock(fd)->to;
        port = sock(fd)->to_port;
    }
    int32_t me = sock(fd)->node, them = (int32_t)node;
    int64_t my_port = sock(fd)->port;
    if (node_faults(me, them)) return 0;
    int64_t to = udp_at(them, port);
    if (to >= 0 && sock(to)->local && me != them) to = -1;
    // A connected one hears from the other computer that nobody is there.
    if (to < 0) return connected && nodes[them].alive && !cut(me, them) && !cut(them, me) ? -1 : 0;
    // One that is connected takes only its own server's messages.
    if (sock(to)->to_port && (sock(to)->to != me || sock(to)->to_port != my_port)) return 0;
    if (cut(me, them) || roll(F_LOSE)) return 0;
    int times = roll(F_TWICE) ? 2 : 1;
    while (times--) message(to, me, my_port, data, len);
    bx_sim_yield();
    return 0;
}

// The next message into `buf`: its length and who sent it; -1 closed, -2
// when the caller must park.
int64_t bx_simnet_udp_recv(int64_t fd, char *buf, int64_t *node, int64_t *port) {
    bx_sim_check_stop();
    link_heals();
    if (!is_sim(fd) || sock(fd)->kind != UDP) return -1;
    SimSock *s = sock(fd);
    Seg *g = s->in;
    if (!g || g->at > bx_sim_ms()) {
        wait_on(fd, 0);
        return -2;
    }
    int64_t len = g->len;
    memcpy(buf, g->data, (size_t)len);
    *node = g->node;
    *port = g->port;
    s->in = g->next;
    free(g);
    bx_sim_yield();
    return len;
}

static void close_sock(int64_t fd);

void bx_ws_forget(int64_t fd); // websocket.c

void bx_simnet_close(int64_t fd) {
    if (!is_sim(fd)) return;
    bx_ws_forget(fd);
    close_sock(fd);
}

// The other end of `fd` learns it closed: at once, or when a cut link heals.
static void tell_closed(int64_t fd) {
    SimSock *s = sock(fd);
    if (s->peer < 0) return;
    SimSock *p = sock(s->peer);
    if (cut(s->node, p->node)) {
        p->fin_held = 1;
    } else {
        p->peer_closed = 1;
        p->peer = -1;
        wake(p, 0);
    }
}

static void close_sock(int64_t fd) {
    SimSock *s = sock(fd);
    if (s->kind == LISTENER) {
        // Connections nobody accepted: their clients see them closed.
        for (int64_t i = s->head; i < s->npend; i++) {
            tell_closed(s->pending[i]);
            SimSock *c = sock(s->pending[i]);
            free_segs(c);
            c->kind = FREE;
        }
        free(s->pending);
        s->pending = NULL;
        s->stopped = 1;
        wake(s, 0);
        s->kind = CLOSED;
        return;
    }
    if (s->kind == UDP) {
        free_segs(s);
        wake(s, 0);
        s->kind = FREE;
        return;
    }
    if (s->kind != CONN) return;
    tell_closed(fd);
    s = sock(fd);
    free_segs(s);
    // Closed by one process while others wait on it: they find it closed.
    wake(s, 0);
    wake(s, 1);
    s->kind = FREE;
}

// Where the owner of socket `fd` is written, or NULL once it's closed.
uint64_t *bx_simnet_owner(int64_t fd) {
    return is_sim(fd) && (sock(fd)->kind == CONN || sock(fd)->kind == LISTENER || sock(fd)->kind == UDP) ? &sock(fd)->owner : NULL;
}

void bx_simnet_pin(int64_t fd) { sock(fd)->pinned = 1; }

// Where its opener is written, or NULL.
uint64_t *bx_simnet_opener(int64_t fd) { return is_sim(fd) ? &sock(fd)->opener : NULL; }

// Process `p` ended: its sockets close, as real ones do (all that it used
// last if it crashed or was stopped, else what it forgot: bx_fd_forgotten).
void bx_simnet_crashed(uint64_t p) {
    for (int64_t i = 0; i < nsocks; i++)
        if ((socks[i].owner & ~OWNER_UNUSED) == p && bx_fd_forgotten(SIM_FD_BASE + i, p)) close_sock(SIM_FD_BASE + i);
}

// ------------------------------------------------------------ cuts that heal

// What cut links held back for `fd`, now that its link is open: the bytes
// (in the order sent), and the other end's close or reset. How many
// processes woke.
static int release(int64_t fd) {
    SimSock *s = sock(fd);
    if (s->kind != CONN) return 0;
    int woke = 0;
    if (s->connecting && !cut(s->node, s->to) && !cut(s->to, s->node)) woke += wake(s, 1);
    if (s->connecting || cut(s->from, s->node)) return woke;
    int any = 0;
    int64_t now = bx_sim_ms();
    for (Seg *g = s->in; g; g = g->next)
        if (g->at == HELD) {
            g->at = now;
            any = 1;
        }
    if (s->fin_held) {
        s->fin_held = 0;
        s->peer_closed = 1;
        s->peer = -1;
        any = 1;
    }
    if (s->rst_held) {
        s->rst_held = 0;
        s->broken = 1;
        free_segs(s);
        any = 1;
    }
    if (any) woke += wake(s, 0);
    return woke;
}

static int release_all(void) {
    int woke = 0;
    for (int64_t i = 0; i < nsocks; i++) woke += release(SIM_FD_BASE + i);
    return woke;
}

// The cuts whose time is over end now, and what they held goes on its way.
// How many processes woke.
static int64_t link_heals(void) {
    if (!ncuts) return 0;
    int64_t now = bx_sim_ms(), kept = 0;
    for (int64_t i = 0; i < ncuts; i++)
        if (cuts[i].until > now) cuts[kept++] = cuts[i];
    if (kept == ncuts) return 0;
    ncuts = kept;
    return release_all();
}

// ------------------------------------------------------------ crashes

// Node `id` crashes: its listeners close (connects are refused), its
// connections break (the other end sees a reset, when its link lets it
// through), and every process on it stops. It starts again `restart_in`
// ms later (0: when sim.restart says so).
static void node_crash(int64_t id, int64_t restart_in) {
    SimNode *n = &nodes[id];
    if (!n->alive) return;
    n->alive = 0;
    n->restart_at = restart_in > 0 ? bx_sim_ms() + restart_in : 0;
    for (int64_t i = 0; i < nsocks; i++) {
        int64_t fd = SIM_FD_BASE + i;
        SimSock *s = sock(fd);
        if (s->node != id) continue;
        if (s->kind == LISTENER || s->kind == UDP) {
            close_sock(fd);
        } else if (s->kind == CONN) {
            if (s->peer >= 0) {
                SimSock *p = sock(s->peer);
                if (cut((int32_t)id, p->node)) p->rst_held = 1;
                else break_conn(s->peer);
            }
            s = sock(fd);
            s->peer = -1;
            break_conn(fd);
            wake(s, 1);
        }
    }
    bx_sim_names_gone((int32_t)id);
    bx_sim_node_stop((int32_t)id);
}

// Node `id` starts: its start function, in a new process on it.
static void node_start(int64_t id) {
    SimNode *n = &nodes[id];
    n->restart_at = 0;
    // (Named, and not booted yet: sim.node is starting it just now.)
    if (!n->fn) return;
    n->alive = 1;
    bx_retain(n->start);
    bx_retain(n->ready);
    bx_sim_node_spawn(n->fn, n->start, n->ready, id);
}

// ------------------------------------------------------------ the sim module

void *bx_sim_proc_fn(void);

// A new node named `name`: its id; -1 if a node has that name; -2 when the
// network isn't simulated (no seed, or BINX_NET=real).
int64_t bx_simnet_node_new(const BxStr *name) {
    if (net_mode != 1) return -2;
    if (node_named(name) >= 0) return -1;
    if (nnodes == capnodes) {
        capnodes *= 2;
        nodes = realloc(nodes, sizeof(SimNode) * (size_t)capnodes);
        if (!nodes) bx_fatal("out of memory");
    }
    SimNode *n = &nodes[nnodes];
    memset(n, 0, sizeof *n);
    size_t len = (size_t)name->len < sizeof n->name - 1 ? (size_t)name->len : sizeof n->name - 1;
    memcpy(n->name, name->data, len);
    return nnodes++;
}

// The running process moves to node `id` (sim.node, so what it spawns
// starts there); the node it was on.
int64_t bx_simnet_node_as(int64_t id) {
    int64_t was = bx_sim_node_current();
    bx_sim_node_set((int32_t)id);
    return was;
}

// Called first thing by a node's first process (sim's node_main): keeps
// what starts the node again, and sets its clock's error by the seed. 1 the
// first time.
int64_t bx_simnet_node_boot(int64_t id, void *start, void *ready) {
    SimNode *n = &nodes[id];
    if (n->fn) return 0;
    n->fn = bx_sim_proc_fn();
    // Each process of the node uses them, one after another: nobody's, and never freed.
    n->start = bx_http_keep(start);
    n->ready = bx_http_keep(ready);
    n->alive = 1;
    if (roll(F_SKEW)) {
        int64_t ms = 1 + (int64_t)(bx_sim_rand() % 1000);
        n->skew_ms = bx_sim_rand() % 2 ? ms : -ms;
    }
    return 1;
}

int64_t bx_simnet_node_id(const BxStr *name) {
    return node_named(name);
}

void *bx_simnet_node_name(void) {
    nodes_ready();
    const char *name = nodes[bx_sim_node_current()].name;
    return bx_str_from(name, (int64_t)strlen(name));
}

int64_t bx_simnet_node_alive(int64_t id) {
    must_be_node(id);
    return nodes[id].alive;
}

void bx_simnet_node_crash(int64_t id) {
    must_be_node(id);
    node_crash(id, 0);
    nodes[id].restart_at = 0; // also when the seed had taken it down for a while
    bx_sim_check_stop();
}

void bx_simnet_node_restart(int64_t id) {
    must_be_node(id);
    node_crash(id, 0);
    node_start(id);
    bx_sim_check_stop();
}

// One way: from `from` to `to`, until healed.
void bx_simnet_cut(int64_t from, int64_t to) {
    must_be_node(from);
    must_be_node(to);
    if (ncuts == capcuts) {
        capcuts = capcuts ? capcuts * 2 : 16;
        cuts = realloc(cuts, sizeof(Cut) * (size_t)capcuts);
        if (!cuts) bx_fatal("out of memory");
    }
    cuts[ncuts++] = (Cut){(int32_t)from, (int32_t)to, HELD};
}

// Heals the link from `from` to `to` (-1 and -1: every link).
void bx_simnet_heal(int64_t from, int64_t to) {
    int every = from == -1 && to == -1;
    if (!every) {
        must_be_node(from);
        must_be_node(to);
    }
    int64_t kept = 0;
    for (int64_t i = 0; i < ncuts; i++)
        if (!(every || (cuts[i].from == from && cuts[i].to == to))) cuts[kept++] = cuts[i];
    ncuts = kept;
    release_all();
    bx_sim_yield();
}

// Does node `id` listen on `port` now, for connections or for messages?
// (sim's Node.wait_for)
int64_t bx_simnet_listening(int64_t id, int64_t port) {
    must_be_node(id);
    if (udp_at((int32_t)id, port) >= 0) return 1;
    for (int64_t i = 0; i < nsocks; i++)
        if (socks[i].kind == LISTENER && socks[i].node == id && socks[i].port == port && !socks[i].stopped) return 1;
    return 0;
}

void bx_simnet_skew(int64_t id, int64_t ms) {
    must_be_node(id);
    nodes[id].skew_ms = ms;
}

void bx_simnet_slow_disk(int64_t id, int64_t ms) {
    must_be_node(id);
    nodes[id].disk_ms = ms < 0 ? 0 : ms;
}

// How long a sync takes on the running process's node, in ms, in a seeded
// run; 0: ask the real disk.
int64_t bx_simnet_sync_ms(void) {
    if (!bx_sim_on()) return 0;
    int64_t ms = 1 + (nnodes ? nodes[bx_sim_node_current()].disk_ms : 0);
    if (roll(F_DISK)) ms += 1000 + (int64_t)(bx_sim_rand() % 29001);
    return ms;
}

// The running process's node's clock error, for time.now().
int64_t bx_simnet_skew_ns(void) {
    if (!nnodes) return 0;
    return nodes[bx_sim_node_current()].skew_ms * 1000000;
}

// ------------------------------------------------------------ the scheduler's side

// The earliest virtual time something happens on the network (INT64_MAX:
// nothing will): a waiting reader's data arrives, a cut heals, a connect
// gives up, a crashed node starts again.
int64_t bx_simnet_next(void) {
    int64_t next = INT64_MAX;
    for (int64_t i = 0; i < nsocks; i++) {
        SimSock *s = &socks[i];
        if ((s->kind == CONN || s->kind == UDP) && s->waiters[0].n && s->in && s->in->at < next) next = s->in->at;
        if (s->kind == CONN && s->waiters[1].n && s->connecting && s->give_up_at < next) next = s->give_up_at;
    }
    for (int64_t i = 0; i < ncuts; i++)
        if (cuts[i].until < next) next = cuts[i].until;
    for (int64_t i = 1; i < nnodes; i++)
        if (nodes[i].restart_at && nodes[i].restart_at < next) next = nodes[i].restart_at;
    return next;
}

// Wakes the readers whose data has arrived by `upto`. How many woke.
int bx_simnet_fire(int64_t upto) {
    int woke = (int)link_heals();
    for (int64_t i = 1; i < nnodes; i++)
        if (nodes[i].restart_at && nodes[i].restart_at <= upto) {
            node_start(i);
            woke++;
        }
    for (int64_t i = 0; i < nsocks; i++) {
        SimSock *s = &socks[i];
        if ((s->kind == CONN || s->kind == UDP) && s->waiters[0].n && s->in && s->in->at <= upto) woke += wake(s, 0);
        s = &socks[i];
        if (s->kind == CONN && s->waiters[1].n && s->connecting && s->give_up_at <= upto)
            woke += wake(s, 1);
    }
    return woke;
}

// A time limit ran out on `p`, waiting on simulated socket `fd`: 1 if it
// was still waiting there (now taken out), 0 if the network is waking it.
int bx_simnet_take(int64_t fd, int64_t dir, BxProc *p) {
    if (!is_sim(fd) || dir < 0 || dir > 1) return 0;
    Waiters *w = &sock(fd)->waiters[dir];
    for (int i = 0; i < w->n; i++) {
        if (w->procs[i] != p) continue;
        w->n--;
        memmove(&w->procs[i], &w->procs[i + 1], sizeof *w->procs * (size_t)(w->n - i));
        return 1;
    }
    return 0;
}
