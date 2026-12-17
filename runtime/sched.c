// BinX runtime: lightweight processes, the M:N scheduler, channels and the
// I/O poller.
//
// - Each process has its own small stack (256 bytes to start) that grows by being
//   copied (bx_morestack_c), so millions of processes fit in memory.
// - One worker thread per CPU core runs processes from its run queue and
//   steals from the others when it runs out.
// - Processes never share heap values: spawn arguments and channel messages
//   are deep-copied. So reference counts need no atomics; only channels,
//   which are shared on purpose, are synchronized.
// - A process waits (I/O, timer, channel) by registering where it waits and
//   then parking; exactly that event wakes it. A wake that arrives before the
//   park completes is remembered (ST_NOTIFIED) and cancels the park.
// - There is no separate I/O thread: workers collect I/O events themselves
//   (as in Go and tokio). A worker that runs out of work first polls kqueue
//   without blocking, so the woken processes run right there with no thread
//   handoff. Only when every worker is out of work does one of them block in
//   kqueue (the "poller"); the others sleep until there is work again.

#include "bx.h"

#include <errno.h>
#include <stdio.h>
#include <sys/mman.h>
#include <stdlib.h>
#include <string.h>
#if defined(__APPLE__)
#include <sys/event.h>
#else
#include <sys/epoll.h>
#include <sys/eventfd.h>
#include <sys/timerfd.h>
#endif
#include <sys/resource.h>
#include <time.h>
#include <unistd.h>
#include <signal.h>

#define INITIAL_STACK 256
#define RED_ZONE 128 // below every frame: room for the registers a parking process saves
#define MAX_STACK ((size_t)1 << 30)
#define TIME_SLICE_MS 10 // a process running longer yields at its next call or loop turn
#define YIELD_ROOM 160    // what bx_morestack pushes to yield (96) + the park (64)

enum { ACT_PARK = 1, ACT_YIELD = 2, ACT_FINISH = 3, ACT_CRASH = 4 };
_Noreturn void bx_proc_crash(BxWorker *w);

void bx_run_proc(BxWorker *w, BxProc *p);
void bx_proc_entry(void);
extern void bx_main(void);

_Thread_local BxWorker *bx_tls_worker;
static BxWorker *workers;
static int nworkers;
static _Atomic unsigned rr;

static _Atomic int spinning; // workers actively looking for work
// A queue this long is worth waking another worker for. Shorter bursts of
// work stay on one worker: handing work over costs more than it saves
// (the monitor still gets help for a queue that stays non-empty).
static const int share_at = 8;

// ---------------------------------------------------------------- the poller
//
// The same few operations over kqueue (macOS) and epoll (Linux):
//   q_new          a queue, with the event that wakes a thread blocked on it
//   q_wake         wake the thread blocked on a queue
//   q_sleep        block on a worker's own queue (it only ever holds its wake-up)
//   q_watch        report a socket's readiness, edge-triggered, from now on
//   q_once         wake one process when a descriptor is ready, once
//   q_timer        wake one process after `ms` milliseconds
//   q_wait         wait for ready events on the shared queue
//   q_handle       act on them (only one worker waits at a time, but any
//                  number may handle what they got)
// A socket event lands in socket_ready(); a one-shot wait or timer wakes
// its process directly.

static int socket_ready(int64_t fd, int dir);
static int fd_bits(int fd);
static void add_io(int64_t d);
static int64_t nfds; // size of the socket table (sched.c, "sockets")

#if defined(__APPLE__)

#define WAKE_IDENT 1 // EVFILT_USER event that wakes a worker sleeping in kevent()

static int q_new(int *wakefd) {
    *wakefd = -1;
    int q = kqueue();
    if (q < 0) bx_fatal("cannot create kqueue");
    struct kevent ev;
    EV_SET(&ev, WAKE_IDENT, EVFILT_USER, EV_ADD | EV_CLEAR, 0, 0, NULL);
    if (kevent(q, &ev, 1, NULL, 0, NULL) < 0) bx_fatal("cannot set up kqueue");
    return q;
}

static void q_wake(int q, int wakefd) {
    (void)wakefd;
    struct kevent ev;
    EV_SET(&ev, WAKE_IDENT, EVFILT_USER, 0, NOTE_TRIGGER, 0, NULL);
    kevent(q, &ev, 1, NULL, 0, NULL);
}

static void q_sleep(int q, const struct timespec *t) {
    struct kevent ev;
    kevent(q, NULL, 0, &ev, 1, t);
}

// `bits`: the directions to report (bit 0 read, bit 1 write); `dir` was just added.
static void q_watch(int q, int fd, int dir, int bits) {
    (void)bits;
    struct kevent ev;
    EV_SET(&ev, fd, dir ? EVFILT_WRITE : EVFILT_READ, EV_ADD | EV_CLEAR, 0, 0, NULL);
    if (kevent(q, &ev, 1, NULL, 0, NULL) < 0) bx_fatal("cannot wait for I/O (kevent failed)");
}

static void q_once(int q, int fd, int dir, BxProc *p) {
    struct kevent ev;
    EV_SET(&ev, fd, dir ? EVFILT_WRITE : EVFILT_READ, EV_ADD | EV_ONESHOT, 0, 0, p);
    if (kevent(q, &ev, 1, NULL, 0, NULL) < 0) bx_fatal("cannot wait for I/O (kevent failed)");
}

static void q_timer(int q, int64_t ms, BxProc *p) {
    struct kevent ev;
    EV_SET(&ev, (uintptr_t)p, EVFILT_TIMER, EV_ADD | EV_ONESHOT, 0, ms < 0 ? 0 : ms, p);
    if (kevent(q, &ev, 1, NULL, 0, NULL) < 0) bx_fatal("cannot start a timer (kevent failed)");
}

typedef struct kevent QEvent;

static int q_wait(int q, QEvent *evs, int cap, const struct timespec *timeout) {
    return kevent(q, NULL, 0, evs, cap, timeout);
}

// Returns how many processes it woke.
static void socket_closed(int64_t fd);
static int q_handle(int q, QEvent *evs, int n) {
    (void)q;
    int woke = 0;
    for (int i = 0; i < n; i++) {
        if (evs[i].filter == EVFILT_USER) continue;
        if (evs[i].udata == NULL) { // a registered socket
            int write = evs[i].filter == EVFILT_WRITE;
            if (!write && (evs[i].flags & (EV_EOF | EV_ERROR))) socket_closed((int64_t)evs[i].ident);
            woke += socket_ready((int64_t)evs[i].ident, write);
            continue;
        }
        add_io(-1); // one-shot wait or timer
        bx_wake(evs[i].udata);
        woke++;
    }
    return woke;
}

#else // Linux: epoll

// An event's data: a socket's descriptor (below nfds), WAKE_TAG for a
// queue's eventfd, or a OneShot (a one-shot wait or a timer).
#define WAKE_TAG UINT64_MAX
typedef struct {
    int fd;    // the descriptor waited on, or the timerfd
    int timer; // 1: `fd` is a timerfd of our own, closed when it fires
    BxProc *p;
} OneShot;

static int q_new(int *wakefd) {
    int q = epoll_create1(EPOLL_CLOEXEC);
    if (q < 0) bx_fatal("cannot create epoll");
    // Edge-triggered and never read: each write is a new event (as mio does).
    *wakefd = eventfd(0, EFD_NONBLOCK | EFD_CLOEXEC);
    if (*wakefd < 0) bx_fatal("cannot create eventfd");
    struct epoll_event ev = {.events = EPOLLIN | EPOLLET, .data.u64 = WAKE_TAG};
    if (epoll_ctl(q, EPOLL_CTL_ADD, *wakefd, &ev) < 0) bx_fatal("cannot set up epoll");
    return q;
}

static void q_wake(int q, int wakefd) {
    (void)q;
    uint64_t one = 1;
    ssize_t r = write(wakefd, &one, sizeof one);
    (void)r; // EAGAIN only if 2^64 wake-ups were never read: still awake
}

static int ms_of(const struct timespec *t) {
    return t ? (int)(t->tv_sec * 1000 + (t->tv_nsec + 999999) / 1000000) : -1;
}

static void q_sleep(int q, const struct timespec *t) {
    struct epoll_event ev;
    epoll_wait(q, &ev, 1, ms_of(t));
}

// epoll keeps one registration per descriptor with both directions in it,
// where kqueue has one per direction. Two processes (a reader and a writer)
// may register the same socket at once, so on a clash the other operation is
// tried, with the directions read again. Adding or changing a registration
// reports the socket at once if it is already ready, as kqueue does.
static void q_watch(int q, int fd, int dir, int bits) {
    int op = bits == (1 << dir) ? EPOLL_CTL_ADD : EPOLL_CTL_MOD;
    for (int tries = 0; tries < 4; tries++) {
        struct epoll_event ev = {
            .events = EPOLLET | (bits & 1 ? EPOLLIN | EPOLLRDHUP : 0) | (bits & 2 ? EPOLLOUT : 0),
            .data.u64 = (uint64_t)fd,
        };
        if (epoll_ctl(q, op, fd, &ev) == 0) return;
        if (errno == ENOENT) op = EPOLL_CTL_ADD;
        else if (errno == EEXIST) op = EPOLL_CTL_MOD;
        else break;
        bits = fd_bits(fd); // the other process may have added its direction
    }
    bx_fatal("cannot wait for I/O (epoll_ctl failed)");
}

static void q_once(int q, int fd, int dir, BxProc *p) {
    OneShot *o = malloc(sizeof *o);
    if (!o) bx_fatal("out of memory");
    *o = (OneShot){fd, 0, p};
    struct epoll_event ev = {.events = EPOLLONESHOT | (dir ? EPOLLOUT : EPOLLIN), .data.ptr = o};
    if (epoll_ctl(q, EPOLL_CTL_ADD, fd, &ev) < 0 && (errno != EEXIST || epoll_ctl(q, EPOLL_CTL_MOD, fd, &ev) < 0))
        bx_fatal("cannot wait for I/O (epoll_ctl failed)");
}

static void q_timer(int q, int64_t ms, BxProc *p) {
    int t = timerfd_create(CLOCK_MONOTONIC, TFD_NONBLOCK | TFD_CLOEXEC);
    if (t < 0) bx_fatal("cannot start a timer (timerfd_create failed)");
    if (ms < 0) ms = 0;
    // An all-zero time disarms a timerfd: wait at least a nanosecond.
    struct itimerspec its = {.it_value = {ms / 1000, ms % 1000 * 1000000 + (ms == 0)}};
    timerfd_settime(t, 0, &its, NULL);
    OneShot *o = malloc(sizeof *o);
    if (!o) bx_fatal("out of memory");
    *o = (OneShot){t, 1, p};
    // One-shot: several workers wait on this epoll set, and a level-triggered
    // event could reach two of them before the first closes the timerfd;
    // both would then free `o` and wake the process.
    struct epoll_event ev = {.events = EPOLLIN | EPOLLONESHOT, .data.ptr = o};
    if (epoll_ctl(q, EPOLL_CTL_ADD, t, &ev) < 0) bx_fatal("cannot start a timer (epoll_ctl failed)");
}

typedef struct epoll_event QEvent;

static int q_wait(int q, QEvent *evs, int cap, const struct timespec *timeout) {
    return epoll_wait(q, evs, cap, ms_of(timeout));
}

static void socket_closed(int64_t fd);
static int q_handle(int q, QEvent *evs, int n) {
    int woke = 0;
    for (int i = 0; i < n; i++) {
        uint64_t d = evs[i].data.u64;
        uint32_t e = evs[i].events;
        if (d == WAKE_TAG) continue;
        if (d < (uint64_t)nfds) { // a registered socket; an error or hang-up wakes both sides
            if (e & (EPOLLERR | EPOLLHUP | EPOLLRDHUP)) socket_closed((int64_t)d);
            if (e & (EPOLLIN | EPOLLERR | EPOLLHUP | EPOLLRDHUP)) woke += socket_ready((int64_t)d, 0);
            if (e & (EPOLLOUT | EPOLLERR | EPOLLHUP)) woke += socket_ready((int64_t)d, 1);
            continue;
        }
        OneShot *o = evs[i].data.ptr;
        if (o->timer) close(o->fd); // also leaves the epoll set
        else epoll_ctl(q, EPOLL_CTL_DEL, o->fd, NULL);
        BxProc *p = o->p;
        free(o);
        add_io(-1);
        bx_wake(p);
        woke++;
    }
    return woke;
}

#endif

// All sockets, one-shot waits and timers are registered with one kqueue,
// polled by one worker at a time (the "poller"), as in Go and tokio. A busy
// worker collects events in batches; idle workers sleep in their own kqueue
// (which only ever holds their wake-up event) instead of each waking up for
// every event on "its" sockets.
static int gkq, gwake;
static _Atomic int poll_role; // 1 = a worker is polling gkq
enum { AWAKE = 0, SLEEPING = 1, POLLING = 2 }; // BxWorker.sleeping

// Deadlock detection counts processes that are running or queued (`active`)
// and processes waiting on I/O or timers (`io`), which something outside can
// still wake. Each worker keeps its own share, so the hot path touches no
// shared cache line; the totals are only added up when a worker is idle.
static inline void add_active(int64_t d) {
    atomic_fetch_add_explicit(&bx_tls_worker->n_active, d, memory_order_relaxed);
}
static void add_io(int64_t d) {
    atomic_fetch_add_explicit(&bx_tls_worker->n_io, d, memory_order_relaxed);
}

BxProc *bx_current(void) { return bx_tls_worker->current; }

// os.cores(): how many processes can run at the same time, one per worker
// thread (the CPU's cores, or BINX_WORKERS).
int64_t bx_os_cores(void) { return nworkers; }

static void deadlock(void) {
    fflush(stdout);
    fprintf(stderr, "panic: deadlock: every process is waiting on a channel, and nothing can wake them\n");
    exit(101);
}

// ---------------------------------------------------------------- run queues

static void notify(BxWorker *w) {
    int was = atomic_exchange(&w->sleeping, AWAKE);
    if (was == AWAKE) return;
    // The poller blocks in the shared queue, the others in their own.
    if (was == POLLING) q_wake(gkq, gwake);
    else q_wake(w->kq, w->wakefd);
}

// Wakes one sleeping worker, if any, so it can steal work.
static void wake_idle(void) {
    unsigned start = atomic_fetch_add_explicit(&rr, 1, memory_order_relaxed);
    for (int i = 0; i < nworkers; i++) {
        BxWorker *w = &workers[(start + (unsigned)i) % (unsigned)nworkers];
        if (atomic_load(&w->sleeping)) {
            notify(w);
            return;
        }
    }
}

static void push(BxWorker *w, BxProc *p) {
    p->next = NULL;
    bx_lock(&w->lock);
    int64_t n = ++w->qlen;
    if (w->tail) w->tail->next = p;
    else w->head = p;
    w->tail = p;
    bx_unlock(&w->lock);
    if (w != bx_tls_worker) notify(w); // another worker's queue: make sure it runs
    else if (n >= share_at && atomic_load(&spinning) == 0) wake_idle(); // a backlog here: get help
}

// Runnable again: stays on this worker (its cache, its sockets' kqueue).
static void enqueue(BxProc *p) { push(bx_tls_worker, p); }

static BxProc *dequeue(BxWorker *w) {
    if (!w->head) return NULL; // racy peek; checked again under the lock
    bx_lock(&w->lock);
    BxProc *p = w->head;
    if (p) {
        w->head = p->next;
        if (!w->head) w->tail = NULL;
        w->qlen--;
    }
    bx_unlock(&w->lock);
    return p;
}

// Most processes one steal takes: the walk to the cut happens under the
// victim's lock, so it must stay short even when its queue holds millions.
#define STEAL_MAX 64

// Steals half of `v`'s queue (at least one process, at most STEAL_MAX) onto
// `w`; returns one to run.
static BxProc *steal(BxWorker *w, BxWorker *v) {
    if (!v->head) return NULL;
    bx_lock(&v->lock);
    BxProc *first = v->head;
    if (!first) {
        bx_unlock(&v->lock);
        return NULL;
    }
    int64_t n = (v->qlen + 1) / 2;
    if (n > STEAL_MAX) n = STEAL_MAX;
    if (n < 1) n = 1;
    BxProc *last = first;
    int64_t took = 1;
    for (; took < n && last->next; took++) last = last->next;
    n = took;
    v->head = last->next;
    if (!v->head) v->tail = NULL;
    v->qlen -= n;
    bx_unlock(&v->lock);
    last->next = NULL;
    BxProc *rest = first->next;
    if (rest) { // the others go on our own queue
        BxProc *tail = rest;
        while (tail->next) tail = tail->next;
        bx_lock(&w->lock);
        if (w->tail) w->tail->next = rest;
        else w->head = rest;
        w->tail = tail;
        w->qlen += n - 1;
        bx_unlock(&w->lock);
    }
    first->next = NULL;
    return first;
}

static int any_queued(void) {
    for (int i = 0; i < nworkers; i++)
        if (workers[i].head) return 1;
    return 0;
}

// Is some worker's queue long enough to be worth sharing?
static int backlog(void) {
    for (int i = 0; i < nworkers; i++)
        if (workers[i].qlen >= share_at) return 1;
    return 0;
}

// ---------------------------------------------------------------- sockets
//
// A socket is registered with the shared kqueue, edge-triggered, for each
// direction the first time a process waits on it: reading on its first read
// wait, writing only if a write ever has to wait (a full send buffer). A
// write filter registered up front would fire after nearly every reply: one
// more kernel event per request for nothing (C servers don't do it either).
// Adding a filter reports the socket at once if it is already ready, so a
// late registration loses no wake-up.
// Waiting needs no system call after that: the process puts itself in its
// socket's slot and parks (bx_fd_wait). An event takes the waiter out of the
// slot and wakes it; if nobody is waiting it leaves a `ready` mark instead,
// so an event that lands between "no data yet" and "parked" is never lost.

typedef struct {
    BxProc *_Atomic waiter[2]; // 0 = reader, 1 = writer
    _Atomic int ready[2];
    _Atomic int reg; // directions registered with gkq: bit 0 read, bit 1 write
    int drained; // the last read emptied it (only its owner reads this)
    BxProc *owner; // the process that last read or wrote it (closed if that one crashes)
    _Atomic int stopped; // a listener told to stop accepting (bx_fd_stop)
    // The other side closed (or the connection failed). Its event may come
    // with the last data, and be used up by the read that takes that data:
    // so a read never waits for another event after this, it reads (and
    // gets the end).
    _Atomic int closed;
} FdSlot;

static FdSlot *fds;

// The directions registered for `fd` (epoll needs both in one call).
__attribute__((unused)) static int fd_bits(int fd) { return atomic_load(&fds[fd].reg); }
static _Atomic int64_t fd_hi; // highest descriptor ever registered

void bx_fd_own(int64_t fd) {
    if (fd >= 0 && fd < nfds) fds[fd].owner = bx_tls_worker ? bx_tls_worker->current : NULL;
}

// A new socket (or a reused descriptor number): clear its slot.
int64_t bx_fd_register(int64_t fd) {
    if (fd < 0 || fd >= nfds) return 0;
    FdSlot *s = &fds[fd];
    atomic_store(&s->waiter[0], NULL);
    atomic_store(&s->waiter[1], NULL);
    atomic_store(&s->ready[0], 0);
    atomic_store(&s->ready[1], 0);
    atomic_store(&s->reg, 0);
    atomic_store(&s->stopped, 0);
    atomic_store(&s->closed, 0);
    s->drained = 0;
    s->owner = bx_tls_worker ? bx_tls_worker->current : NULL;
    int64_t hi = atomic_load(&fd_hi);
    while (fd > hi && !atomic_compare_exchange_weak(&fd_hi, &hi, fd)) {
    }
    return 1;
}

// Before closing a socket: wake nothing later by mistake.
void bx_fd_forget(int64_t fd) {
    if (fd < 0 || fd >= nfds) return;
    for (int d = 0; d < 2; d++) {
        if (atomic_exchange(&fds[fd].waiter[d], NULL)) add_io(-1);
        atomic_store(&fds[fd].ready[d], 0);
    }
    atomic_store(&fds[fd].reg, 0);
    atomic_store(&fds[fd].closed, 0);
    fds[fd].drained = 0;
    fds[fd].owner = NULL;
}

// Reading a socket without a wasted read() call (as tokio does). A read that
// returns less than it asked for emptied the socket, so the next read waits
// for a readiness event first instead of trying and getting EAGAIN.
// Returns 1 if the caller must park (bx_fd_wait registered it) instead.
int64_t bx_fd_before_read(int64_t fd) {
    if (fd < 0 || fd >= nfds) return 0;
    FdSlot *s = &fds[fd];
    s->owner = bx_tls_worker->current;
    if (s->drained) {
        s->drained = 0;
        if (!atomic_load(&s->closed) && bx_fd_wait(fd, 0)) return 1;
    }
    // Events from now on mean data that this read may not see.
    atomic_store(&s->ready[0], 0);
    return 0;
}

void bx_fd_after_read(int64_t fd, int64_t drained) {
    if (fd >= 0 && fd < nfds) fds[fd].drained = (int)drained;
}

// The current process found `fd` not ready (`dir` 0 = read, 1 = write).
// Returns 1 if it must park (bx_io_wait_needed() then says so), 0 if the
// socket became ready meanwhile and it should simply try again.
int64_t bx_fd_wait(int64_t fd, int64_t dir) {
    if (fd < 0 || fd >= nfds) { // not in the table: one-shot wait
        bx_io_register((int)fd, (int)dir);
        return 1;
    }
    FdSlot *s = &fds[fd];
    int bit = 1 << dir;
    int old = atomic_fetch_or(&s->reg, bit);
    if (!(old & bit)) q_watch(gkq, (int)fd, (int)dir, old | bit);
    BxProc *p = bx_current();
    add_io(1);
    atomic_store(&s->waiter[dir], p);
    if (atomic_exchange(&s->ready[dir], 0)) {
        if (atomic_exchange(&s->waiter[dir], NULL)) { // took it back: retry now
            add_io(-1);
            return 0;
        }
        // An event already took it out and is waking it: park as normal.
    }
    p->io_wait = 1;
    return 1;
}

static void socket_closed(int64_t fd) {
    if (fd >= 0 && fd < nfds) atomic_store(&fds[fd].closed, 1);
}

static int socket_ready(int64_t fd, int dir) {
    if (fd < 0 || fd >= nfds) return 0;
    FdSlot *s = &fds[fd];
    atomic_store(&s->ready[dir], 1); // first: a waiter arriving now sees it
    BxProc *q = atomic_exchange(&s->waiter[dir], NULL);
    if (!q) return 0;
    add_io(-1);
    bx_wake(q);
    return 1;
}

// Tells a listening socket to stop: accept() now gives -1, and a process
// waiting in it wakes up to see that.
void bx_fd_stop(int64_t fd) {
    if (fd < 0 || fd >= nfds) return;
    atomic_store(&fds[fd].stopped, 1);
    socket_ready(fd, 0);
}

int64_t bx_fd_stopped(int64_t fd) {
    return fd >= 0 && fd < nfds && atomic_load(&fds[fd].stopped);
}

// Collects ready I/O and timer events from the shared kqueue and wakes
// their processes onto this worker's queue. Only one worker polls at a time;
// returns -1 if another one is polling. `timeout` NULL blocks.
static int poll_io(BxWorker *w, const struct timespec *timeout) {
    int expect = 0;
    if (!atomic_compare_exchange_strong(&poll_role, &expect, 1)) return -1;
    int blocking = timeout == NULL || timeout->tv_sec || timeout->tv_nsec;
    if (blocking) atomic_store(&w->sleeping, POLLING);
    QEvent evs[1024];
    int n = q_wait(gkq, evs, 1024, timeout);
    if (blocking) atomic_store(&w->sleeping, AWAKE);
    atomic_store(&poll_role, 0); // another worker can poll while these are handled
    return q_handle(gkq, evs, n);
}

// Called by an idle worker: is every process stuck on a channel for good?
static void check_deadlock(void) {
    for (int round = 0; round < 2; round++) {
        int64_t act = 0, io = 0;
        for (int i = 0; i < nworkers; i++) {
            if (atomic_load(&workers[i].sleeping) == AWAKE && &workers[i] != bx_tls_worker) return;
            act += atomic_load(&workers[i].n_active);
            io += atomic_load(&workers[i].n_io);
        }
        if (act != 0 || io != 0 || any_queued()) return;
        // Looks stuck: confirm once more a moment later (counts may be mid-update).
        struct timespec ts = {0, 2000000};
        nanosleep(&ts, NULL);
    }
    deadlock();
}

static const struct timespec NO_WAIT = {0, 0};
static const struct timespec IDLE_WAIT = {0, 10000000}; // 10 ms: recheck for stealable work

// Found work after searching: if this was the last searching worker and more
// work is waiting, wake another one to search (as Go does).
static BxProc *found(BxProc *p) {
    if (atomic_fetch_sub(&spinning, 1) == 1 && backlog()) wake_idle();
    return p;
}

// Searching for work: one pass over the queues and this worker's events,
// then sleep. Spinning longer only burned CPU that busy threads needed.
static const int spin_rounds = 0, max_spinners = -1;

static BxProc *find_work(BxWorker *w) {
    BxProc *p = dequeue(w);
    if (p) return p;
    // At most half the workers search at once; the rest go to sleep at once.
    int max_spin = max_spinners >= 0 ? max_spinners : (nworkers / 2 > 0 ? nworkers / 2 : 1);
    int spins = 0;
    if (atomic_fetch_add(&spinning, 1) >= max_spin) spins = 1 << 30;
    for (;; spins++) {
        // Ready I/O first: its processes run right here.
        if (poll_io(w, &NO_WAIT) > 0) p = dequeue(w);
        if (!p) p = dequeue(w);
        for (int i = 1; i < nworkers && !p; i++) p = steal(w, &workers[(w->id + i) % nworkers]);
        if (p) return found(p);
        if (spins < spin_rounds) {
            for (int k = 0; k < 64; k++) bx_cpu_relax();
            continue;
        }
        spins = 0;
        atomic_fetch_sub(&spinning, 1);

        // Out of work: become the poller and block in the shared kqueue, or,
        // if another worker is the poller, sleep in this worker's own
        // kqueue, until an event, a wake-up from another worker, or the
        // idle timeout.
        int woke = 0;
        if (!any_queued()) {
            woke = poll_io(w, &IDLE_WAIT);
            if (woke < 0) {
                atomic_store(&w->sleeping, SLEEPING);
                if (!any_queued()) q_sleep(w->kq, &IDLE_WAIT);
                atomic_store(&w->sleeping, AWAKE);
                woke = 0;
            }
            if (woke == 0 && !w->head) {
                atomic_store(&w->sleeping, SLEEPING);
                check_deadlock();
                atomic_store(&w->sleeping, AWAKE);
            }
        }
        if (woke >= share_at) wake_idle(); // several processes woke: share them
        atomic_fetch_add(&spinning, 1);
    }
}

// ---------------------------------------------------------------- park / wake

void bx_wake(BxProc *p) {
    for (;;) {
        int s = atomic_load(&p->state);
        if (s == ST_WAITING) {
            if (atomic_compare_exchange_weak(&p->state, &s, ST_RUNNING)) {
                add_active(1);
                enqueue(p);
                return;
            }
        } else if (s == ST_RUNNING) {
            if (atomic_compare_exchange_weak(&p->state, &s, ST_NOTIFIED)) return;
        } else {
            return;
        }
    }
}

static void commit_park(BxProc *p) {
    // The process has parked: any wait it registered was for this park. A
    // flag left set (a runtime call returned "wait", and its caller parked
    // without asking bx_io_wait_needed()) would make its next read or
    // write park again with nothing to wake it. p isn't running here, and
    // nothing can resume it before the state below changes.
    p->io_wait = 0;
    int s = ST_RUNNING;
    if (atomic_compare_exchange_strong(&p->state, &s, ST_WAITING)) {
        add_active(-1);
    } else { // woken before it finished parking: keep running
        atomic_store(&p->state, ST_RUNNING);
        enqueue(p);
    }
}

// Did the last runtime call register a wait? Clears the flag. (std library)
int64_t bx_io_wait_needed(void) {
    BxProc *p = bx_current();
    int64_t w = p->io_wait;
    p->io_wait = 0;
    return w;
}

// ---------------------------------------------------------------- stacks

// Moves the running process to a bigger stack. Returns how far it moved.
int64_t bx_morestack_c(BxWorker *w, char *sp, uint64_t fp, int64_t need) {
    BxProc *p = w->current;
    // Is this a preemption (the monitor's "yield soon")? Then yield after.
    int yield = atomic_exchange_explicit(&w->preempt, 0, memory_order_relaxed) != 0;
    w->scratch[11] = yield;
    if (sp - need - (yield ? YIELD_ROOM : 0) >= p->stack_lo + RED_ZONE) {
        // The stack is big enough: only the limit was moved.
        __atomic_store_n(&w->limit, (int64_t)(p->stack_lo + RED_ZONE), __ATOMIC_RELAXED);
        return 0;
    }
    need += YIELD_ROOM;
    size_t used = (size_t)(p->stack_hi - sp);
    size_t size = (size_t)(p->stack_hi - p->stack_lo) * 2;
    while (size < used + (size_t)need + RED_ZONE + 256) size *= 2;
    if (size > MAX_STACK) bx_panic_msg("stack overflow (is there a function that calls itself forever?)");
    char *lo = bx_alloc(size);
    char *hi = lo + size;
    memcpy(hi - used, sp, used);
    int64_t delta = hi - p->stack_hi;
    // Frame records hold the caller's frame pointer: move every one.
    for (uint64_t f = fp; f;) {
        uint64_t *rec = (uint64_t *)(f + (uint64_t)delta);
        uint64_t saved = rec[0];
        if (saved) rec[0] = saved + (uint64_t)delta;
        f = saved;
    }
    bx_free(p->stack_lo);
    p->stack_lo = lo;
    p->stack_hi = hi;
    __atomic_store_n(&w->limit, (int64_t)(lo + RED_ZONE), __ATOMIC_RELAXED);
    return delta;
}

// ---------------------------------------------------------------- compute stacks

// Compute functions (compiled by LLVM, src/llvm.rs) run on a compute stack:
// large and fixed, since LLVM code may keep pointers into its stack. A
// process holds one only while it runs such a function (switch.s,
// bx_compute_call); each worker keeps one spare, the rest are pooled.

extern const int64_t bx_opt_no_preempt;
static bx_lock_t cs_lock = BX_LOCK_INIT;
static char *cs_free; // free compute stacks, linked through the word at top - 16

char *bx_cstack_get(void) {
    bx_lock(&cs_lock);
    char *top = cs_free;
    if (top) cs_free = *(char **)(top - 16);
    bx_unlock(&cs_lock);
    if (top) return top;
    char *lo = mmap(NULL, CSTACK_SIZE, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANON, -1, 0);
    if (lo == MAP_FAILED) bx_fatal("out of memory (compute stack)");
    // Guard page: even a runaway frame can't write past the bottom.
    if (mprotect(lo, 16384, PROT_NONE) != 0) bx_fatal("cannot protect a compute stack");
    return lo + CSTACK_SIZE;
}

void bx_cstack_put(char *top) {
    bx_lock(&cs_lock);
    *(char **)(top - 16) = cs_free;
    cs_free = top;
    bx_unlock(&cs_lock);
}

static int64_t cstack_limit(const BxProc *p) { return (int64_t)(p->cstack - CSTACK_SIZE + CSTACK_MARGIN); }

static int64_t proc_limit(const BxProc *p) {
    return p->cstack ? cstack_limit(p) : (int64_t)(p->stack_lo + RED_ZONE);
}

// Compute code found its stack check failing (bx_compute_slow): either the
// time slice is over (returns 1: yield) or the stack is really exhausted.
int64_t bx_compute_check(BxWorker *w, char *sp) {
    BxProc *p = w->current;
    int yield = atomic_exchange_explicit(&w->preempt, 0, memory_order_relaxed) != 0;
    __atomic_store_n(&w->limit, cstack_limit(p), __ATOMIC_RELAXED);
    if ((int64_t)sp < cstack_limit(p)) bx_panic_msg("stack overflow (is there a function that calls itself forever?)");
    return yield;
}

// Lists that compute functions create are owned by the function until it
// returns. They are registered here meanwhile, so a crash releases them.
// A function notes the depth on entry and drops back to it when it returns
// (keeping the list it returns, if any).
typedef struct BxCRefs {
    void **v;
    int64_t n, cap;
    // `let p = spawn f()`: the channel closed when this process ends (its
    // Process handle, which also gets why it crashed), or NULL. Kept here,
    // not in BxProc, so processes without a handle stay as small as before.
    void *done;
} BxCRefs;

static inline void *proc_done(BxProc *p) { return p->crefs ? p->crefs->done : NULL; }

int64_t bx_cref_mark(void) {
    BxCRefs *c = bx_current()->crefs;
    return c ? c->n : 0;
}

void bx_cref_keep(void *o) {
    BxProc *p = bx_current();
    BxCRefs *c = p->crefs;
    if (!c) {
        c = p->crefs = calloc(1, sizeof(BxCRefs));
        if (!c) bx_fatal("out of memory");
    }
    if (c->n == c->cap) {
        c->cap = c->cap ? c->cap * 2 : 8;
        c->v = realloc(c->v, sizeof(void *) * (size_t)c->cap);
        if (!c->v) bx_fatal("out of memory");
    }
    c->v[c->n++] = o;
}

void *bx_cref_list(int64_t kind, int64_t n) {
    void *l = bx_list_new(kind, n);
    bx_cref_keep(l);
    return l;
}

// `List.filled(n, v)` in a compute function: registered like a literal.
void *bx_cref_filled(int64_t n, int64_t v, int64_t kind) {
    void *l = bx_list_filled(n, v, kind);
    bx_cref_keep(l);
    return l;
}

void bx_cref_drop(int64_t mark, void *keep) {
    BxCRefs *c = bx_current()->crefs;
    if (!c) return;
    for (int64_t i = c->n - 1; i >= mark; i--)
        if (c->v[i] != keep) bx_release(c->v[i]);
    c->n = mark;
}

static void cref_free(BxProc *p) {
    BxCRefs *c = p->crefs;
    if (!c) return;
    for (int64_t i = 0; i < c->n; i++) bx_release(c->v[i]);
    free(c->v);
    free(c);
    p->crefs = NULL;
}

// A failed check in compute code: `where` is "file.bx:line".
_Noreturn void bx_compute_panic(const char *msg, const char *where) {
    BxStr *w = bx_str_from(where, (int64_t)strlen(where));
    bx_crash(msg, strlen(msg), w);
}

// ---------------------------------------------------------------- processes

// `--bare-metal`: every process gets one fixed stack, like a C thread, so
// compiled code doesn't check it. Pages are only used as they're touched,
// and a guard page below it turns running out into a crash, never into
// silently overwriting other memory.
extern const int64_t bx_opt_bare_metal;
#define BARE_STACK ((size_t)8 << 20)
#define GUARD ((size_t)16 << 10)

static void stack_new(BxProc *p) {
    if (bx_opt_bare_metal) {
        char *base = mmap(NULL, GUARD + BARE_STACK, PROT_READ | PROT_WRITE,
                          MAP_PRIVATE | MAP_ANON, -1, 0);
        if (base == MAP_FAILED) bx_fatal("out of memory for a process stack");
        mprotect(base, GUARD, PROT_NONE);
        p->stack_lo = base + GUARD;
        p->stack_hi = p->stack_lo + BARE_STACK;
        return;
    }
    p->stack_lo = bx_alloc(INITIAL_STACK);
    p->stack_hi = p->stack_lo + INITIAL_STACK;
}

// A crash in a `--bare-metal` build (no checks are left to catch it first):
// say what probably happened instead of dying silently. Runs on a small
// stack of its own, since the process stack may be the thing that ran out.
static void bare_crash(int sig) {
    (void)sig;
    static const char msg[] =
        "crash: the program touched memory it doesn't own (built with --bare-metal)\n"
        "  likely: a process ran out of its fixed 8 MB stack (very deep recursion),\n"
        "  or a list index outside the list (--bare-metal doesn't check indexes)\n"
        "  help: run it without --bare-metal to get the exact line\n";
    ssize_t n = write(2, msg, sizeof msg - 1);
    (void)n;
    _exit(1);
}

static void bare_signal_stack(void) {
    if (!bx_opt_bare_metal) return;
    stack_t ss = {.ss_sp = malloc(64 << 10), .ss_size = 64 << 10, .ss_flags = 0};
    if (ss.ss_sp) sigaltstack(&ss, NULL);
}

static void bare_signals(void) {
    if (!bx_opt_bare_metal) return;
    struct sigaction sa;
    memset(&sa, 0, sizeof sa);
    sa.sa_handler = bare_crash;
    sa.sa_flags = SA_ONSTACK;
    sigaction(SIGSEGV, &sa, NULL);
    sigaction(SIGBUS, &sa, NULL);
}

static void stack_free(BxProc *p) {
    if (bx_opt_bare_metal) munmap(p->stack_lo - GUARD, GUARD + BARE_STACK);
    else bx_free(p->stack_lo);
}

static BxProc *new_proc(void *fn) {
    BxProc *p = calloc(1, sizeof(BxProc));
    if (!p) bx_fatal("out of memory");
    stack_new(p);
    // Top of the new stack: 64 bytes of arguments, and below them what
    // resuming pops (see switch.s / switch_x86_64.s).
    uint64_t *args = (uint64_t *)(p->stack_hi - 64);
#if defined(__x86_64__)
    // x26..x22, r13, r12 (= the function), rbx (= the arguments), then the
    // address `ret` jumps to.
    uint64_t *regs = args - 9;
    memset(regs, 0, 72);
    regs[7] = (uint64_t)args;
    regs[6] = (uint64_t)fn;
    regs[8] = (uint64_t)bx_proc_entry;
#else
    // x19..x26: x19 = the arguments, x20 = the function.
    uint64_t *regs = args - 8;
    memset(regs, 0, 64);
    regs[0] = (uint64_t)args;
    regs[1] = (uint64_t)fn;
#endif
    p->sp = (uint64_t)regs;
    p->lr = (uint64_t)bx_proc_entry;
    atomic_store(&p->state, ST_RUNNING);
    return p;
}

// `spawn f(args)`. `stack` points at the arguments pushed by compiled code
// (16 bytes apart, last one at the lowest address); `refmask` says which are
// references. They are deep-copied for the new process, then released.
static void spawn_proc(BxProc *p, int64_t n, int64_t refmask, int64_t *stack, int64_t ret_ref);

void bx_spawn(void *fn, int64_t n, int64_t refmask, int64_t *stack, int64_t ret_ref) {
    spawn_proc(new_proc(fn), n, refmask, stack, ret_ref);
}

static void *proc_handle_new(void *fn, int64_t n, int64_t refmask, int64_t *stack, int64_t ret_ref);

// `let p = spawn f(args)`: the same, and gives the Process handle: a channel
// that nobody sends on, closed when the process ends (see proc_ended).
void *bx_spawn_h(void *fn, int64_t n, int64_t refmask, int64_t *stack, int64_t ret_ref) {
    BxProc *p = new_proc(fn);
    void *h = proc_handle_new(fn, n, refmask, stack, ret_ref);
    p->crefs = calloc(1, sizeof(BxCRefs));
    if (!p->crefs) bx_fatal("out of memory");
    p->crefs->done = h;
    spawn_proc(p, n, refmask, stack, ret_ref); // p may be gone once this returns
    return h;
}

static void spawn_proc(BxProc *p, int64_t n, int64_t refmask, int64_t *stack, int64_t ret_ref) {
    p->ret_ref = (int)ret_ref;
    int64_t *args = (int64_t *)(p->stack_hi - 64);
    for (int64_t i = 0; i < n; i++) {
        int64_t v = stack[(n - 1 - i) * 2];
        if (refmask >> i & 1) {
            args[i] = (int64_t)bx_deep_copy((void *)v);
            bx_release((void *)v);
        } else {
            args[i] = v;
        }
    }
    add_active(1);
    // A new process starts on this worker. Others take work only when a
    // backlog builds up (see push), so a light load stays on few threads
    // instead of waking every core for every request.
    enqueue(p);
}

static void proc_ended(BxProc *p);

static void *worker_loop(void *arg) {
    BxWorker *w = arg;
    bx_tls_worker = w;
    bare_signal_stack();
    for (;;) {
        // A busy worker still collects I/O and timer events now and then, so
        // a full run queue can't starve the processes waiting on them.
        if (w->turns % 61 == 0) poll_io(w, &NO_WAIT);
        BxProc *p = find_work(w);
        w->current = p;
        atomic_store_explicit(&w->turns, w->turns + 1, memory_order_relaxed);
        atomic_store_explicit(&w->preempt, 0, memory_order_relaxed);
        __atomic_store_n(&w->limit, proc_limit(p), __ATOMIC_RELAXED);
        bx_run_proc(w, p);
        switch (w->action) {
        case ACT_PARK:
            commit_park(p);
            break;
        case ACT_YIELD: // its turn was over: what woke meanwhile runs first
            poll_io(w, &NO_WAIT);
            enqueue(p);
            break;
        case ACT_CRASH: // bx_crash already released what it held
            proc_ended(p);
            if (p->cstack) bx_cstack_put(p->cstack);
            cref_free(p);
            if (p->err) bx_release(p->err);
            stack_free(p);
            free(p);
            add_active(-1);
            break;
        case ACT_FINISH:
            if (p->is_main) {
                fflush(stdout);
                exit(0);
            }
            if (p->ret_ref) bx_release((void *)w->scratch[0]);
            proc_ended(p);
            cref_free(p);
            if (p->err) bx_release(p->err);
            stack_free(p);
            free(p);
            add_active(-1);
            break;
        }
        w->current = NULL;
    }
    return NULL;
}

// ---------------------------------------------------------------- I/O and timers

// Wake the current process when `fd` is ready. It must park right after.
void bx_io_register(int fd, int dir) {
    BxProc *p = bx_current();
    add_io(1);
    p->io_wait = 1;
    q_once(gkq, fd, dir, p);
}

// The caller (time.sleep) always parks right after. It doesn't set io_wait:
// nothing reads that flag after a sleep, and a stale flag would make the
// next socket write park forever after sending.
void bx_timer_register(int64_t ms) {
    BxProc *p = bx_current();
    add_io(1);
    q_timer(gkq, ms, p);
}

// time module
int64_t bx_time_now_ms(void) {
    struct timespec ts;
    clock_gettime(CLOCK_MONOTONIC, &ts);
    return (int64_t)ts.tv_sec * 1000 + ts.tv_nsec / 1000000;
}

void bx_time_sleep_register(int64_t ms) { bx_timer_register(ms); }

// ---------------------------------------------------------------- channels

// Cache lines are 128 bytes on Apple chips. The reference count, which
// every spawn and every finished process changes, gets a line of its own,
// away from the lock and queue that senders and receivers use.
#define CACHE_LINE 128

typedef struct {
    BxHdr h; // rc = RC_SHARED
    _Atomic int64_t refs;
    char pad[CACHE_LINE - sizeof(BxHdr) - sizeof(int64_t)];
    bx_lock_t lock;
    int64_t *buf;
    int64_t cap, head, len; // len: written under the lock, read without it
    int item_refs;
    _Atomic int closed;
    BxProc **waiters; // a ring: nwait of them from whead
    int64_t whead, nwait, wcap;
    void *reason; // a Process handle: why its process crashed (a BxStr), or NULL
    // A Process handle also keeps how to start its process again
    // (process.restart): the function, and its own copy of the arguments.
    void *rfn;
    int64_t rn, rmask, rret;
    int64_t rargs[8];
} BxChan;

static const BxDesc CHAN_DESC = {K_CHAN, 0, 0};

void *bx_chan_new(void) {
    size_t size = (sizeof(BxChan) + CACHE_LINE - 1) / CACHE_LINE * CACHE_LINE;
    BxChan *c = aligned_alloc(CACHE_LINE, size);
    if (!c) bx_fatal("out of memory");
    memset(c, 0, size);
    c->h.rc = RC_SHARED;
    c->h.desc = &CHAN_DESC;
    atomic_store(&c->refs, 1);
    c->lock = BX_LOCK_INIT;
    return c;
}

void bx_chan_free(void *o) {
    BxChan *c = o;
    for (int64_t i = 0; i < c->len; i++)
        if (c->item_refs) bx_release((void *)c->buf[(c->head + i) % c->cap]);
    bx_free(c->buf);
    free(c->waiters);
    if (c->reason) bx_release(c->reason);
    for (int64_t i = 0; i < c->rn; i++)
        if (c->rmask >> i & 1) bx_release((void *)c->rargs[i]);
    free(c);
}

// Sends a deep copy of `v`. Never blocks.
void bx_chan_send(BxChan *c, int64_t v, int64_t refs) {
    int64_t copy = refs ? (int64_t)bx_deep_copy((void *)v) : v;
    bx_lock(&c->lock);
    if (c->closed) {
        bx_unlock(&c->lock);
        if (refs) bx_release((void *)copy);
        bx_panic_msg("send on a closed channel");
    }
    c->item_refs = (int)refs;
    if (c->len == c->cap) {
        int64_t ncap = c->cap ? c->cap * 2 : 8;
        int64_t *nb = bx_alloc(8 * (size_t)ncap);
        for (int64_t i = 0; i < c->len; i++) nb[i] = c->buf[(c->head + i) % c->cap];
        bx_free(c->buf);
        c->buf = nb;
        c->cap = ncap;
        c->head = 0;
    }
    c->buf[(c->head + c->len) % c->cap] = copy;
    __atomic_store_n(&c->len, c->len + 1, __ATOMIC_RELAXED);
    BxProc *w = NULL;
    if (c->nwait > 0) {
        w = c->waiters[c->whead];
        c->whead = (c->whead + 1) % c->wcap;
        c->nwait--;
    }
    bx_unlock(&c->lock);
    if (w) bx_wake(w);
}

typedef struct {
    int64_t status; // 0 = got a value, 1 = must park and retry, 2 = closed and empty
    int64_t value;
} BxRecv;

// Takes the next message. `box`: wrap an Int/Bool value as an optional.
BxRecv bx_chan_recv(BxChan *c, int64_t box) {
    BxRecv r = {0, 0};
    // Closed and empty stays that way (nothing can send any more): no lock.
    if (atomic_load_explicit(&c->closed, memory_order_acquire) && __atomic_load_n(&c->len, __ATOMIC_RELAXED) == 0) {
        r.status = 2;
        return r;
    }
    bx_lock(&c->lock);
    if (c->len > 0) {
        r.value = c->buf[c->head];
        c->head = (c->head + 1) % c->cap;
        __atomic_store_n(&c->len, c->len - 1, __ATOMIC_RELAXED);
        bx_unlock(&c->lock);
        if (box) r.value = (int64_t)bx_box(r.value);
        return r;
    }
    if (c->closed) {
        bx_unlock(&c->lock);
        r.status = 2;
        return r;
    }
    if (c->nwait == c->wcap) {
        int64_t ncap = c->wcap ? c->wcap * 2 : 4;
        BxProc **nw = malloc(sizeof(BxProc *) * (size_t)ncap);
        if (!nw) bx_fatal("out of memory");
        for (int64_t i = 0; i < c->nwait; i++) nw[i] = c->waiters[(c->whead + i) % c->wcap];
        free(c->waiters);
        c->waiters = nw;
        c->wcap = ncap;
        c->whead = 0;
    }
    c->waiters[(c->whead + c->nwait) % c->wcap] = bx_current();
    c->nwait++;
    bx_unlock(&c->lock);
    r.status = 1;
    return r;
}

void bx_chan_close(BxChan *c) {
    bx_lock(&c->lock);
    atomic_store_explicit(&c->closed, 1, memory_order_release);
    BxProc **ws = c->waiters;
    int64_t n = c->nwait, h = c->whead, cap = c->wcap;
    c->waiters = NULL;
    c->nwait = c->wcap = c->whead = 0;
    bx_unlock(&c->lock);
    for (int64_t i = 0; i < n; i++) bx_wake(ws[(h + i) % cap]);
    free(ws);
}

// A new Process handle: one reference for the handle, one for the process.
// It keeps its own copy of the arguments (laid out as for bx_spawn).
static void *proc_handle_new(void *fn, int64_t n, int64_t refmask, int64_t *stack, int64_t ret_ref) {
    BxChan *c = bx_chan_new();
    atomic_store(&c->refs, 2);
    c->rfn = fn;
    c->rn = n;
    c->rmask = refmask;
    c->rret = ret_ref;
    for (int64_t i = 0; i < n; i++) {
        int64_t v = stack[(n - 1 - i) * 2];
        c->rargs[i] = refmask >> i & 1 ? (int64_t)bx_deep_copy((void *)v) : v;
    }
    return c;
}

// process.restart: the same function, with the arguments it first had.
void *bx_proc_restart(void *p) {
    BxChan *c = p;
    int64_t stack[16];
    for (int64_t i = 0; i < c->rn; i++) {
        int64_t v = c->rargs[i];
        if (c->rmask >> i & 1) bx_retain((void *)v); // bx_spawn_h copies, then releases it
        stack[(c->rn - 1 - i) * 2] = v;
    }
    return bx_spawn_h(c->rfn, c->rn, c->rmask, stack, c->rret);
}

// A process ended: tell whoever holds its Process handle, and why.
static void proc_ended(BxProc *p) {
    BxChan *c = proc_done(p);
    if (!c) return;
    bx_chan_close(c); // after bx_crash set c->reason: whoever sees it closed reads it
    if (atomic_fetch_sub(&c->refs, 1) == 1) bx_chan_free(c);
}

// For std/process.bx: the channel a Process is (closed once it ended)...
void *bx_proc_chan(void *p) {
    atomic_fetch_add(&((BxChan *)p)->refs, 1);
    return p;
}

// ...and, once it's closed, why the process crashed, or none.
void *bx_proc_reason(void *p) {
    BxChan *c = p;
    if (!atomic_load_explicit(&c->closed, memory_order_acquire) || !c->reason) return NULL;
    bx_retain(c->reason);
    return c->reason;
}

// ---------------------------------------------------------------- crashes

// The compiler's frame table: for each function, its code and the stack
// slots of its frame (offsets from its frame pointer) that hold references.
typedef struct {
    uintptr_t start, end;
    const int64_t *refs; // count, then offsets
    const char *name;
    // Calls made while owned temporaries were pushed: count, then pairs of
    // (return address, list: count, then offsets from the frame pointer).
    const int64_t *calls;
} FrameInfo;

static void release_at(uint64_t *f, int64_t off) {
    void **slot = (void **)((char *)f + off);
    void *o = *slot;
    *slot = NULL;
    bx_release(o);
}
extern const FrameInfo bx_frame_table[];
extern const int64_t bx_frame_count;

static const FrameInfo *frame_info(uintptr_t pc) {
    for (int64_t i = 0; i < bx_frame_count; i++)
        if (pc > bx_frame_table[i].start && pc <= bx_frame_table[i].end) return &bx_frame_table[i];
    return NULL;
}

static int on_stack(BxProc *p, uint64_t *f) {
    return (char *)f >= p->stack_lo && (char *)f < p->stack_hi;
}

// A panic (overflow, bad index, ...): as in Erlang, it stops only the
// process it happened in. Its frames' references are released and the
// sockets it was using are closed, so a crash leaks nothing much (only
// temporaries of the expression being evaluated). A panic in main ends the
// program, as before.
_Noreturn void bx_crash(const char *msg, size_t len, const BxStr *where) {
    BxWorker *w = bx_tls_worker;
    BxProc *p = w ? w->current : NULL;
    // From here (C, on the worker's stack) to the process's newest frame:
    // `pc` is where the code of the frame at `f` was when the panic began.
    uint64_t *f = __builtin_frame_address(0);
    uintptr_t pc = 0;
    if (p)
        while (f && !on_stack(p, f)) {
            pc = (uintptr_t)f[1];
            f = (uint64_t *)f[0];
        }
    // The newest frame the table knows (stack growth runs before a frame exists).
    const FrameInfo *top = NULL;
    if (p)
        for (uint64_t *g = f, *pg = (uint64_t *)pc; g && on_stack(p, g) && !top; pg = (uint64_t *)g[1], g = (uint64_t *)g[0])
            top = frame_info((uintptr_t)pg);
    fflush(stdout);
    fprintf(stderr, "panic: %.*s", (int)len, msg);
    if (where) {
        // "file.bx:line", then (after a newline) the code and how to fix it.
        const char *nl = memchr(where->data, '\n', (size_t)where->len);
        int first = nl ? (int)(nl - where->data) : (int)where->len;
        fprintf(stderr, " (at %.*s)\n", first, where->data);
        if (nl) fprintf(stderr, "%.*s", (int)(where->len - first - 1), nl + 1);
    } else {
        if (top) fprintf(stderr, " (in `%s`)", top->name);
        fputc('\n', stderr);
    }
    if (!p || p->is_main) exit(101);
    fprintf(stderr, "       this process stopped; the rest of the program goes on\n");
    if (proc_done(p)) {
        // The message, as `wait()` gives it: "what (at file.bx:line)".
        char buf[1024];
        int n;
        if (where) {
            const char *nl = memchr(where->data, '\n', (size_t)where->len);
            int first = nl ? (int)(nl - where->data) : (int)where->len;
            n = snprintf(buf, sizeof buf, "%.*s (at %.*s)", (int)len, msg, first, where->data);
        } else if (top) {
            n = snprintf(buf, sizeof buf, "%.*s (in `%s`)", (int)len, msg, top->name);
        } else {
            n = snprintf(buf, sizeof buf, "%.*s", (int)len, msg);
        }
        if (n < 0) n = 0;
        if (n >= (int)sizeof buf) n = sizeof buf - 1;
        ((BxChan *)proc_done(p))->reason = bx_str_from(buf, n);
    }
    for (; f && on_stack(p, f); pc = (uintptr_t)f[1], f = (uint64_t *)f[0]) {
        const FrameInfo *fi = frame_info(pc);
        if (!fi) continue;
        for (int64_t i = 0; i < fi->refs[0]; i++) release_at(f, fi->refs[1 + i]);
        for (int64_t i = 0; i < fi->calls[0]; i++) {
            if ((uintptr_t)fi->calls[1 + 2 * i] != pc) continue;
            const int64_t *offs = (const int64_t *)fi->calls[2 + 2 * i];
            for (int64_t k = 0; k < offs[0]; k++) release_at(f, offs[1 + k]);
        }
    }
    int64_t hi = atomic_load(&fd_hi);
    for (int64_t fd = 0; fd <= hi && fd < nfds; fd++) {
        if (fds[fd].owner != p) continue;
        bx_fd_forget(fd);
        close((int)fd);
    }
    bx_proc_crash(w);
}

// ---------------------------------------------------------------- preemption

// A process that runs for a whole time slice without waiting or yielding is
// asked to yield: its worker's stack limit is set so that the next stack
// check (every function call and loop turn already does one) fails into
// bx_morestack, which yields. Running code pays nothing extra for this.
static void *monitor(void *arg) {
    (void)arg;
    uint64_t *seen = calloc((size_t)nworkers, sizeof(uint64_t));
    int64_t *queued = calloc((size_t)nworkers, sizeof(int64_t));
    if (!seen || !queued) return NULL;
    for (;;) {
        int busy = 0;
        for (int i = 0; i < nworkers; i++) {
            BxWorker *w = &workers[i];
            if (atomic_load_explicit(&w->sleeping, memory_order_relaxed)) continue;
            busy = 1;
            uint64_t t = atomic_load_explicit(&w->turns, memory_order_relaxed);
            if (t == seen[i] && !bx_opt_no_preempt) {
                // The same process ran for the whole slice.
                atomic_store_explicit(&w->preempt, 1, memory_order_relaxed);
                __atomic_store_n(&w->limit, (int64_t)-1, __ATOMIC_RELAXED);
            }
            seen[i] = t;
            // Work waited in this queue for a whole slice: this worker can't
            // keep up alone, so wake another to share it (short bursts are
            // cheaper to run on one worker than to hand over).
            int64_t q = w->qlen;
            if (q > 0 && queued[i] > 0) wake_idle();
            queued[i] = q;
        }
        // Idle programs: wake up rarely.
        struct timespec ts = {0, (busy ? TIME_SLICE_MS : 100) * 1000000L};
        nanosleep(&ts, NULL);
    }
    return NULL;
}

// ---------------------------------------------------------------- startup

void bx_os_set_args(int argc, char **argv);

int main(int argc, char **argv) {
    bx_os_set_args(argc, argv);
    // Line-buffered: each printed line appears at once, even in a log file
    // of a long-running server.
    setvbuf(stdout, NULL, _IOLBF, 1 << 16);
    bx_cov_init();
    bare_signals();

    long cpus = sysconf(_SC_NPROCESSORS_ONLN);
    const char *env = getenv("BINX_WORKERS");
    nworkers = env ? atoi(env) : (int)cpus;
    if (nworkers < 1) nworkers = 1;
    if (nworkers > 256) nworkers = 256;
    workers = aligned_alloc(_Alignof(BxWorker), sizeof(BxWorker) * (size_t)nworkers);
    if (!workers) bx_fatal("out of memory");
    memset(workers, 0, sizeof(BxWorker) * (size_t)nworkers);
    // One slot per possible socket. Untouched pages cost no memory.
    struct rlimit rl;
    nfds = getrlimit(RLIMIT_NOFILE, &rl) == 0 && rl.rlim_cur != RLIM_INFINITY ? (int64_t)rl.rlim_cur : 65536;
    if (nfds > (1 << 20)) nfds = 1 << 20;
    fds = calloc((size_t)nfds, sizeof(FdSlot));
    if (!fds) bx_fatal("out of memory");
    gkq = q_new(&gwake);
    for (int i = 0; i < nworkers; i++) {
        BxWorker *w = &workers[i];
        w->id = i;
        w->lock = BX_LOCK_INIT;
        w->kq = q_new(&w->wakefd);
    }

    BxProc *m = new_proc((void *)bx_main);
    m->is_main = 1;
    workers[0].n_active = 1;
    workers[0].head = workers[0].tail = m;

    pthread_attr_t attr;
    pthread_attr_init(&attr);
    pthread_attr_setstacksize(&attr, 8 << 20); // C code (and deep frees) run here
    pthread_t t;
    for (int i = 1; i < nworkers; i++) pthread_create(&t, &attr, worker_loop, &workers[i]);
    pthread_attr_t small;
    pthread_attr_init(&small);
    pthread_attr_setstacksize(&small, 64 << 10);
    pthread_create(&t, &small, monitor, NULL);
    worker_loop(&workers[0]);
    return 0;
}
