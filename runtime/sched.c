// BinX runtime: lightweight processes, the M:N scheduler, channels and the
// I/O poller.
//
// - Each process has its own small stack (2 KB to start) that grows by being
//   copied (bx_morestack_c), so millions of processes fit in memory.
// - One worker thread per CPU core runs processes from its run queue and
//   steals from the others when it runs out.
// - Processes never share heap values: spawn arguments and channel messages
//   are deep-copied. So reference counts need no atomics; only channels,
//   which are shared on purpose, are synchronized.
// - A process waits (I/O, timer, channel) by registering where it waits and
//   then parking; exactly that event wakes it. A wake that arrives before the
//   park completes is remembered (ST_NOTIFIED) and cancels the park.

#include "bx.h"

#include <errno.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/event.h>
#include <time.h>
#include <unistd.h>

#define INITIAL_STACK 2048
#define RED_ZONE 64
#define MAX_STACK ((size_t)1 << 30)
#define REDUCTIONS 2000

enum { ACT_PARK = 1, ACT_YIELD = 2, ACT_FINISH = 3 };

void bx_run_proc(BxWorker *w, BxProc *p);
void bx_proc_entry(void);
extern void bx_main(void);

_Thread_local BxWorker *bx_tls_worker;
static BxWorker *workers;
static int nworkers;
static _Atomic unsigned rr;

static pthread_mutex_t idle_lock = PTHREAD_MUTEX_INITIALIZER;
static pthread_cond_t idle_cond = PTHREAD_COND_INITIALIZER;
static _Atomic int idle;
static _Atomic int spinning; // workers actively looking for work

// For deadlock detection: processes running or queued, and processes
// waiting on I/O or timers (which something outside can still wake).
static _Atomic int64_t active;
static _Atomic int64_t io_waiters;

static int kq = -1;

BxProc *bx_current(void) { return bx_tls_worker->current; }

static void deadlock(void) {
    fflush(stdout);
    fprintf(stderr, "panic: deadlock: every process is waiting on a channel, and nothing can wake them\n");
    exit(101);
}

static void dec_active(void) {
    if (atomic_fetch_sub(&active, 1) == 1 && atomic_load(&io_waiters) == 0) deadlock();
}

// ---------------------------------------------------------------- run queues

static void enqueue(BxProc *p) {
    BxWorker *w = bx_tls_worker ? bx_tls_worker : &workers[atomic_fetch_add(&rr, 1) % (unsigned)nworkers];
    p->next = NULL;
    os_unfair_lock_lock(&w->lock);
    if (w->tail) w->tail->next = p;
    else w->head = p;
    w->tail = p;
    os_unfair_lock_unlock(&w->lock);
    // A spinning worker will find it; otherwise wake a sleeping one.
    if (atomic_load(&spinning) == 0 && atomic_load(&idle) > 0) {
        pthread_mutex_lock(&idle_lock);
        pthread_cond_signal(&idle_cond);
        pthread_mutex_unlock(&idle_lock);
    }
}

static BxProc *dequeue(BxWorker *w) {
    if (!w->head) return NULL; // racy peek; checked again under the lock
    os_unfair_lock_lock(&w->lock);
    BxProc *p = w->head;
    if (p) {
        w->head = p->next;
        if (!w->head) w->tail = NULL;
    }
    os_unfair_lock_unlock(&w->lock);
    return p;
}

static BxProc *find_work(BxWorker *w) {
    BxProc *p = dequeue(w);
    if (p) return p;
    atomic_fetch_add(&spinning, 1);
    for (int spins = 0;; spins++) {
        p = dequeue(w);
        for (int i = 1; i < nworkers && !p; i++) p = dequeue(&workers[(w->id + i) % nworkers]); // steal
        if (p) {
            atomic_fetch_sub(&spinning, 1);
            return p;
        }
        // Spin a little before sleeping: while a worker spins, enqueue()
        // needs no system call to wake anyone.
        if (spins < 200) {
            for (int k = 0; k < 64; k++) __asm__ volatile("yield");
            continue;
        }
        spins = 0;
        atomic_fetch_sub(&spinning, 1);
        pthread_mutex_lock(&idle_lock);
        atomic_fetch_add(&idle, 1);
        int any = 0;
        for (int i = 0; i < nworkers && !any; i++) any = workers[i].head != NULL;
        if (!any) {
            struct timespec ts;
            clock_gettime(CLOCK_REALTIME, &ts);
            ts.tv_nsec += 20 * 1000000;
            if (ts.tv_nsec >= 1000000000) {
                ts.tv_sec++;
                ts.tv_nsec -= 1000000000;
            }
            pthread_cond_timedwait(&idle_cond, &idle_lock, &ts);
        }
        atomic_fetch_sub(&idle, 1);
        pthread_mutex_unlock(&idle_lock);
        atomic_fetch_add(&spinning, 1);
    }
}

// ---------------------------------------------------------------- park / wake

void bx_wake(BxProc *p) {
    for (;;) {
        int s = atomic_load(&p->state);
        if (s == ST_WAITING) {
            if (atomic_compare_exchange_weak(&p->state, &s, ST_RUNNING)) {
                atomic_fetch_add(&active, 1);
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
    int s = ST_RUNNING;
    if (atomic_compare_exchange_strong(&p->state, &s, ST_WAITING)) {
        dec_active();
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
    free(p->stack_lo);
    p->stack_lo = lo;
    p->stack_hi = hi;
    w->limit = (int64_t)(lo + RED_ZONE);
    return delta;
}

// ---------------------------------------------------------------- processes

static BxProc *new_proc(void *fn) {
    BxProc *p = calloc(1, sizeof(BxProc));
    if (!p) bx_panic_msg("out of memory");
    p->stack_lo = bx_alloc(INITIAL_STACK);
    p->stack_hi = p->stack_lo + INITIAL_STACK;
    p->fn = fn;
    p->ctx.x[0] = (uint64_t)p->args;   // x19
    p->ctx.x[1] = (uint64_t)fn;        // x20
    p->ctx.lr = (uint64_t)bx_proc_entry;
    p->ctx.sp = (uint64_t)p->stack_hi;
    atomic_store(&p->state, ST_RUNNING);
    return p;
}

// `spawn f(args)`. `stack` points at the arguments pushed by compiled code
// (16 bytes apart, last one at the lowest address); `refmask` says which are
// references. They are deep-copied for the new process, then released.
void bx_spawn(void *fn, int64_t n, int64_t refmask, int64_t *stack, int64_t ret_ref) {
    BxProc *p = new_proc(fn);
    p->ret_ref = (int)ret_ref;
    for (int64_t i = 0; i < n; i++) {
        int64_t v = stack[(n - 1 - i) * 2];
        if (refmask >> i & 1) {
            p->args[i] = (int64_t)bx_deep_copy((void *)v);
            bx_release((void *)v);
        } else {
            p->args[i] = v;
        }
    }
    atomic_fetch_add(&active, 1);
    enqueue(p);
}

static void *worker_loop(void *arg) {
    BxWorker *w = arg;
    bx_tls_worker = w;
    for (;;) {
        BxProc *p = find_work(w);
        w->current = p;
        w->limit = (int64_t)(p->stack_lo + RED_ZONE);
        w->reds = REDUCTIONS;
        bx_run_proc(w, p);
        switch (w->action) {
        case ACT_PARK:
            commit_park(p);
            break;
        case ACT_YIELD:
            enqueue(p);
            break;
        case ACT_FINISH:
            if (p->is_main) {
                fflush(stdout);
                exit(0);
            }
            if (p->ret_ref) bx_release((void *)w->scratch[0]);
            free(p->stack_lo);
            free(p);
            dec_active();
            break;
        }
        w->current = NULL;
    }
    return NULL;
}

// ---------------------------------------------------------------- I/O and timers

// Wake the current process when `fd` is ready. It must park right after.
void bx_io_register(int fd, int16_t filter) {
    BxProc *p = bx_current();
    atomic_fetch_add(&io_waiters, 1);
    p->io_wait = 1;
    struct kevent ev;
    EV_SET(&ev, fd, filter, EV_ADD | EV_ONESHOT, 0, 0, p);
    if (kevent(kq, &ev, 1, NULL, 0, NULL) < 0) bx_panic_msg("cannot wait for I/O (kevent failed)");
}

void bx_timer_register(int64_t ms) {
    BxProc *p = bx_current();
    atomic_fetch_add(&io_waiters, 1);
    p->io_wait = 1;
    struct kevent ev;
    EV_SET(&ev, (uintptr_t)p, EVFILT_TIMER, EV_ADD | EV_ONESHOT, 0, ms < 0 ? 0 : ms, p);
    if (kevent(kq, &ev, 1, NULL, 0, NULL) < 0) bx_panic_msg("cannot start a timer (kevent failed)");
}

static void *poller_loop(void *arg) {
    (void)arg;
    struct kevent evs[128];
    for (;;) {
        int n = kevent(kq, NULL, 0, evs, 128, NULL);
        for (int i = 0; i < n; i++) {
            bx_wake(evs[i].udata);
            if (atomic_fetch_sub(&io_waiters, 1) == 1 && atomic_load(&active) == 0) deadlock();
        }
    }
    return NULL;
}

// time module
int64_t bx_time_now_ms(void) {
    struct timespec ts;
    clock_gettime(CLOCK_MONOTONIC, &ts);
    return (int64_t)ts.tv_sec * 1000 + ts.tv_nsec / 1000000;
}

void bx_time_sleep_register(int64_t ms) { bx_timer_register(ms); }

// ---------------------------------------------------------------- channels

typedef struct {
    BxHdr h; // rc = RC_SHARED
    _Atomic int64_t refs;
    os_unfair_lock lock;
    int64_t *buf;
    int64_t cap, head, len;
    int item_refs;
    int closed;
    BxProc **waiters;
    int64_t nwait, wcap;
} BxChan;

static const BxDesc CHAN_DESC = {K_CHAN, 0, 0};

void *bx_chan_new(void) {
    BxChan *c = calloc(1, sizeof(BxChan));
    if (!c) bx_panic_msg("out of memory");
    c->h.rc = RC_SHARED;
    c->h.desc = &CHAN_DESC;
    atomic_store(&c->refs, 1);
    c->lock = OS_UNFAIR_LOCK_INIT;
    return c;
}

void bx_chan_free(void *o) {
    BxChan *c = o;
    for (int64_t i = 0; i < c->len; i++)
        if (c->item_refs) bx_release((void *)c->buf[(c->head + i) % c->cap]);
    free(c->buf);
    free(c->waiters);
    free(c);
}

// Sends a deep copy of `v`. Never blocks.
void bx_chan_send(BxChan *c, int64_t v, int64_t refs) {
    int64_t copy = refs ? (int64_t)bx_deep_copy((void *)v) : v;
    os_unfair_lock_lock(&c->lock);
    if (c->closed) {
        os_unfair_lock_unlock(&c->lock);
        bx_panic_msg("send on a closed channel");
    }
    c->item_refs = (int)refs;
    if (c->len == c->cap) {
        int64_t ncap = c->cap ? c->cap * 2 : 8;
        int64_t *nb = bx_alloc(8 * (size_t)ncap);
        for (int64_t i = 0; i < c->len; i++) nb[i] = c->buf[(c->head + i) % c->cap];
        free(c->buf);
        c->buf = nb;
        c->cap = ncap;
        c->head = 0;
    }
    c->buf[(c->head + c->len) % c->cap] = copy;
    c->len++;
    BxProc *w = NULL;
    if (c->nwait > 0) {
        w = c->waiters[0];
        memmove(c->waiters, c->waiters + 1, sizeof(BxProc *) * (size_t)--c->nwait);
    }
    os_unfair_lock_unlock(&c->lock);
    if (w) bx_wake(w);
}

typedef struct {
    int64_t status; // 0 = got a value, 1 = must park and retry, 2 = closed and empty
    int64_t value;
} BxRecv;

// Takes the next message. `box`: wrap an Int/Bool value as an optional.
BxRecv bx_chan_recv(BxChan *c, int64_t box) {
    BxRecv r = {0, 0};
    os_unfair_lock_lock(&c->lock);
    if (c->len > 0) {
        r.value = c->buf[c->head];
        c->head = (c->head + 1) % c->cap;
        c->len--;
        os_unfair_lock_unlock(&c->lock);
        if (box) r.value = (int64_t)bx_box(r.value);
        return r;
    }
    if (c->closed) {
        os_unfair_lock_unlock(&c->lock);
        r.status = 2;
        return r;
    }
    if (c->nwait == c->wcap) {
        c->wcap = c->wcap ? c->wcap * 2 : 4;
        c->waiters = realloc(c->waiters, sizeof(BxProc *) * (size_t)c->wcap);
        if (!c->waiters) bx_panic_msg("out of memory");
    }
    c->waiters[c->nwait++] = bx_current();
    os_unfair_lock_unlock(&c->lock);
    r.status = 1;
    return r;
}

void bx_chan_close(BxChan *c) {
    os_unfair_lock_lock(&c->lock);
    c->closed = 1;
    BxProc **ws = c->waiters;
    int64_t n = c->nwait;
    c->waiters = NULL;
    c->nwait = c->wcap = 0;
    os_unfair_lock_unlock(&c->lock);
    for (int64_t i = 0; i < n; i++) bx_wake(ws[i]);
    free(ws);
}

// ---------------------------------------------------------------- startup

int main(void) {
    // Line-buffered: each printed line appears at once, even in a log file
    // of a long-running server.
    setvbuf(stdout, NULL, _IOLBF, 1 << 16);
    kq = kqueue();
    if (kq < 0) bx_panic_msg("cannot create kqueue");

    long cpus = sysconf(_SC_NPROCESSORS_ONLN);
    const char *env = getenv("BINX_WORKERS");
    nworkers = env ? atoi(env) : (int)cpus;
    if (nworkers < 1) nworkers = 1;
    if (nworkers > 256) nworkers = 256;
    workers = calloc((size_t)nworkers, sizeof(BxWorker));
    for (int i = 0; i < nworkers; i++) {
        workers[i].id = i;
        workers[i].lock = OS_UNFAIR_LOCK_INIT;
    }

    BxProc *m = new_proc((void *)bx_main);
    m->is_main = 1;
    atomic_store(&active, 1);
    workers[0].head = workers[0].tail = m;

    pthread_attr_t attr;
    pthread_attr_init(&attr);
    pthread_attr_setstacksize(&attr, 8 << 20); // C code (and deep frees) run here
    pthread_t t;
    pthread_create(&t, &attr, poller_loop, NULL);
    for (int i = 1; i < nworkers; i++) pthread_create(&t, &attr, worker_loop, &workers[i]);
    worker_loop(&workers[0]);
    return 0;
}
