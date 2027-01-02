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
#include "native_glue.h"

#ifdef __APPLE__
#include <mach/mach_init.h>
#include <mach/mach_time.h>
#include <mach/thread_act.h>
#include <mach/thread_policy.h>
#endif
#include <errno.h>
#include <stdio.h>
#include <sys/mman.h>
#include <stdlib.h>
#include <string.h>
#if defined(__APPLE__)
#include <sys/event.h>
#else
#include <link.h> // dl_iterate_phdr
#include <sys/epoll.h>
#include <sys/eventfd.h>
#include <sys/timerfd.h>
#include <sys/syscall.h> // epoll_pwait2
#include <sys/random.h> // getrandom (math.random's start)
#endif
#include <sys/resource.h>
#include <time.h>
#include <unistd.h>
#include <dirent.h>
#include <poll.h>
#include <signal.h>
#include <stdarg.h>
#include <fcntl.h>
#include <sys/ioctl.h> // TIOCOUTQ
#include <sys/socket.h>
#include <sys/stat.h>
#include <sys/un.h>
#ifdef __APPLE__
#include <mach/mach.h>
#include <mach/mach_vm.h>
#endif

#define INITIAL_STACK 256
#define RED_ZONE 128 // below every frame: room for the registers a parking process saves
#define MAX_STACK ((size_t)1 << 30)
#define TIME_SLICE_MS 10 // a process running longer yields at its next call or loop turn
#define YIELD_ROOM 160    // what bx_morestack pushes to yield (96; 88 on x86-64) + the park (64)

enum { ACT_PARK = 1, ACT_YIELD = 2, ACT_FINISH = 3, ACT_CRASH = 4 };
_Noreturn void bx_proc_crash(BxWorker *w);

void bx_run_proc(BxWorker *w, BxProc *p);
void bx_proc_entry(void);
extern void bx_main(void);

_Thread_local BxWorker *bx_tls_worker;
// Where the process's newest frame really is, when a crash starts in a C
// function the process reached through bx_morestack: the walk from C would
// otherwise see an address in the assembly helper and skip that frame.
static _Thread_local uintptr_t crash_pc;
// Called with the serial of a process that ended (close_what_it_used).
void (*bx_fs_cleanup)(uint64_t serial);
void (*bx_tls_cleanup)(uint64_t serial);
int64_t (*bx_tls_socket)(int64_t session);
void (*bx_db_handed_on)(BxStruct *s);
static BxWorker *workers;
static int nworkers;
static _Atomic unsigned rr;

static _Atomic int spinning; // workers actively looking for work

// A queue whose last process would wait this long is worth waking another
// worker for: as many processes as are there, times how long this worker's
// turns take lately. (Counting processes alone called for help at 8 requests
// of a few microseconds each: the workers then spent more on handing them
// over, and on being in each other's way in the system, than on the work.)
#define SHARE_US 200
static uint64_t share_ticks; // SHARE_US in ticks()
static int worth_sharing(const BxWorker *w, int64_t n) {
    return n > 1 && (uint64_t)n * (uint64_t)__atomic_load_n(&w->turn_len, __ATOMIC_RELAXED) > share_ticks;
}

// A shorter queue is worth it too once it has waited: the process that made
// it wait computes on. A process that did so the last time gets help at
// once (BxProc.runs_on); for the others, an idle worker looks every
// WATCH_US whether something waits behind a long turn (watch).
#define LONG_US 20
#define STALL_US 100
#define WATCH_US 100
#define WATCH_MAX_US 500
#define WATCH_CALM 10       // looks with nothing waiting and only short turns, and then
#define WATCH_CALM_US 4000  // it looks this seldom at most
#define WATCH_ON_US 5000
static uint64_t long_ticks, stall_ticks; // LONG_US and STALL_US in ticks()

// Does a turn that has taken `t` so far keep the others waiting? One longer
// than LONG_US does on a worker whose turns usually are. Where they're short,
// the system may have held it up a little: only STALL_US counts.
static int runs_long(const BxWorker *w, uint64_t t) {
    return t > stall_ticks || (t > long_ticks && (uint64_t)w->turn_len > long_ticks);
}

static _Atomic int watching; // a worker is looking
static uint64_t *watch_seen; // each worker's turns at the last look (the watching worker's)
static _Thread_local int roused; // this worker's last sleep ended because another one woke it

// A clock that costs a few cycles to read.
static inline uint64_t ticks(void) {
#if defined(__aarch64__)
    uint64_t t;
    __asm__ volatile("mrs %0, cntvct_el0" : "=r"(t));
    return t;
#else
    return __builtin_ia32_rdtsc();
#endif
}

#if defined(__APPLE__)
uint64_t bx_sys_began(void) { return ticks(); }
void bx_sys_ended(uint64_t began) {
    if (bx_tls_worker) bx_tls_worker->in_system += ticks() - began;
}
#endif

static uint64_t ticks_of_us(uint64_t us) {
#if defined(__aarch64__)
    uint64_t hz;
    __asm__ volatile("mrs %0, cntfrq_el0" : "=r"(hz));
    return us * hz / 1000000;
#else
    return us * 2500; // about: from 1.5 to 5 GHz it's 10 to 33 microseconds for 20
#endif
}

// ---------------------------------------------------------------- seeded runs
//
// BINX_SEED=N (set by `binx test --seed N`): the program runs the same way
// every time for the same seed, so a race between processes, once seen,
// can be replayed exactly; different seeds try different orders. It runs
// on one worker thread, and:
//   - the next process to run is picked by the seed, among those waiting;
//   - a process yields, by the seed, after a send, a receive or a spawn;
//   - the clock is virtual: it starts at 2027-01-01 00:00 UTC, moves 1
//     microsecond at each turn and each time it's read, and jumps to the
//     next timer when every process is waiting, so a 10-minute timeout
//     takes no time at all.
// The program's connections to itself are simulated (simnet.c): in memory,
// by the seed, with faults if asked. Time slices are counted in work
// (sim_tick): a process computing without sending or receiving is
// interrupted after the same number of calls and loop turns every time,
// and the virtual clock moves 10 ms per slice. One thing stays real, so it
// isn't replayed: connections to other machines (a program talking to the
// outside is only as repeatable as the network; while a process waits on
// one, real time passes). Not for production: a seeded program is slower, on one thread.
static int sim_on;

extern const int64_t bx_opt_top;
extern const char bx_opt_sandbox[];

// What only seeded runs need to know about a process. It sits right behind
// the record, and only in seeded runs (new_proc): the others don't pay for it.
typedef struct {
    void *fn;            // the function it started in
    BxProc *prev, *next; // its place in a worker's list of live processes
    int32_t list;        // which worker's
    // Seeded runs with simulated nodes (simnet.c, the sim module): the node
    // it runs on. 0 is the test itself; a new process runs on its spawner's.
    int32_t node;
} BxProcMore;

static inline BxProcMore *more(BxProc *p) { return (BxProcMore *)(p + 1); }
static uint64_t sim_rng;
static uint64_t sim_seed; // BINX_SEED itself (math.random starts from it)
static int64_t sim_ns; // virtual nanoseconds since the start
// Time slices are counted in work, not measured: every function call and
// loop turn traps into the runtime (the limit stays at -1), which counts
// them and ends the slice after SIM_SLICE of them. Where a process is
// interrupted then depends on what it did, never on how loaded the
// machine is, and each slice moves the virtual clock by TIME_SLICE_MS.
static int64_t sim_budget;
#define SIM_SLICE 100000
#define sim_now (sim_ns / 1000000)
#define SIM_EPOCH_NS ((int64_t)1798761600 * 1000000000) // 2027-01-01T00:00:00Z

typedef struct {
    int64_t at;
    BxProc *p;
} SimTimer;
static SimTimer *sim_timers; // in the order they were set
static int64_t sim_ntimers, sim_cap;

static uint64_t sim_next(void) { // splitmix64
    uint64_t z = (sim_rng += 0x9e3779b97f4a7c15ull);
    z = (z ^ (z >> 30)) * 0xbf58476d1ce4e5b9ull;
    z = (z ^ (z >> 27)) * 0x94d049bb133111ebull;
    return z ^ (z >> 31);
}

static void sim_timer(int64_t ms, BxProc *p) {
    if (sim_ntimers == sim_cap) {
        sim_cap = sim_cap ? sim_cap * 2 : 64;
        sim_timers = realloc(sim_timers, sizeof(SimTimer) * (size_t)sim_cap);
        if (!sim_timers) bx_fatal("out of memory");
    }
    sim_timers[sim_ntimers++] = (SimTimer){sim_now + (ms < 0 ? 0 : ms), p};
}

// After a send, a receive or a spawn: yield, by the seed (one time in 3),
// at the process's next function call or loop turn.
static void sim_maybe_yield(void) {
    if (!sim_on || sim_next() % 3) return;
    BxWorker *w = bx_tls_worker;
    if (!w) return;
    atomic_store_explicit(&w->preempt, 1, memory_order_relaxed);
    __atomic_store_n(&w->limit, (int64_t)-1, __ATOMIC_RELAXED);
}

// Seeded runs: count `weight` checks against the slice; 1 when it's over
// (the process yields, and the virtual clock moves by a slice).
#define LLVM_CHUNK 4096 // loop turns between two checks in LLVM code (src/llvm.rs CHUNK)
extern const int64_t bx_opt_no_preempt;
static inline int sim_tick(int64_t weight) {
    if (!sim_on || bx_opt_no_preempt) return 0;
    sim_budget -= weight;
    if (sim_budget > 0) return 0;
    sim_budget = SIM_SLICE;
    sim_ns += (int64_t)TIME_SLICE_MS * 1000000;
    return 1;
}

static int sim_fire(int64_t upto);
static int64_t sim_deadlines(void);
static void io_limit_arm(BxProc *p, int64_t fd, int64_t dir);

// The simulated network (simnet.c) and its waiting processes.
static int64_t sim_net_waits;
void bx_simnet_init(int seeded);
void bx_sandbox_apply(void);
void bx_traps_init(void); // runtime/traps.c
int64_t bx_simnet_next(void);
int bx_simnet_fire(int64_t upto);
int bx_simnet_take(int64_t fd, int64_t dir, BxProc *p);
int bx_simnet_is(int64_t fd);
void bx_simnet_stop(int64_t fd);
int64_t bx_simnet_stopped(int64_t fd);
int64_t bx_simnet_skew_ns(void);
uint64_t *bx_simnet_owner(int64_t fd);
void bx_simnet_pin(int64_t fd);
uint64_t *bx_simnet_opener(int64_t fd);
void bx_simnet_crashed(uint64_t p);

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
static int fd_bits(int q, int fd);
// What urgent processes wait for has a queue of its own, once there are any,
// and a thread that does nothing but wait for it ("the lookout"). -1: none.
static int uq = -1, uwake;
static void add_io(int64_t d);
static int64_t nfds; // size of the socket table (sched.c, "sockets")

// The longest the operating system is asked to wait for a deadline: a day.
// macOS refuses a timer too far away. When it fires early, deadlines_fire
// finds nothing due and sets it again.
#define LONGEST_TIMER_NS ((int64_t)86400 * 1000000000)

/*
  The system wouldn't watch `fd`. Another process closed it between the caller's
  try and this, and then the number is nobody's (EBADF), or somebody else's by now: of
  a file, say, which can't be watched at all. The caller tries again and finds
  its own closed. What is open and can't be watched would be tried for ever, though:
  after a thousand times in a row it's a mistake, and the program says so.
*/
static _Thread_local int lost_fd = -1, lost_times;
static void watch_lost(int fd, const char *call) {
    int why = errno;
    lost_times = lost_fd == fd ? lost_times + 1 : 1;
    lost_fd = fd;
    if (lost_times < 1000) return;
    char text[160];
    snprintf(text, sizeof text, "cannot wait for I/O (%s: %s)", call, strerror(why));
    bx_fatal(text);
}

// tests/stop_sockets.rs builds the runtime with this: one of three waits is refused.
#ifdef BX_REFUSE_WAITS
static int watch_refused(void) {
    static _Atomic int n;
    if (atomic_fetch_add(&n, 1) % 3) return 0;
    errno = EPERM;
    return 1;
}
#else
#define watch_refused() 0
#endif

#if defined(__APPLE__)

#define WAKE_IDENT 1 // EVFILT_USER event that wakes a worker sleeping in kevent()

static int q_new(int *wakefd) {
    *wakefd = -1;
    int q = kqueue();
    struct kevent ev;
    EV_SET(&ev, WAKE_IDENT, EVFILT_USER, EV_ADD | EV_CLEAR, 0, 0, NULL);
    if (q < 0 || kevent(q, &ev, 1, NULL, 0, NULL) == 0) return q;
    close(q);
    return -1;
}

static int q_clock(int q, int urgent) { // a kqueue has timers of its own
    (void)q, (void)urgent;
    return 0;
}

static void q_wake(int q, int wakefd) {
    (void)wakefd;
    struct kevent ev;
    EV_SET(&ev, WAKE_IDENT, EVFILT_USER, 0, NOTE_TRIGGER, 0, NULL);
    kevent(q, &ev, 1, NULL, 0, NULL);
}

// kevent gets its own copy of the time limit: the callers pass shared
// constants, and some sanitizer versions treat kevent's time limit as
// written, which would make every worker's call look like a data race.
static void q_sleep(int q, const struct timespec *t) {
    struct kevent ev;
    struct timespec own, *tp = NULL;
    if (t) {
        own = *t;
        tp = &own;
    }
    kevent(q, NULL, 0, &ev, 1, tp);
}

// `bits`: the directions to report (bit 0 read, bit 1 write); `dir` was just added.
// 0, or -1 if `fd` was closed meanwhile (by another process, between the
// caller's try and this): the caller retries and finds that.
static int q_watch(int q, int fd, int dir, int bits) {
    (void)bits;
    struct kevent ev;
    EV_SET(&ev, fd, dir ? EVFILT_WRITE : EVFILT_READ, EV_ADD | EV_CLEAR, 0, 0, NULL);
    if (!watch_refused() && kevent(q, &ev, 1, NULL, 0, NULL) == 0) {
        lost_fd = -1;
        return 0;
    }
    watch_lost(fd, "kevent");
    return -1;
}

static void q_once(int q, int fd, int dir, BxProc *p) {
    struct kevent ev;
    EV_SET(&ev, fd, dir ? EVFILT_WRITE : EVFILT_READ, EV_ADD | EV_ONESHOT, 0, 0, p);
    if (kevent(q, &ev, 1, NULL, 0, NULL) < 0) bx_fatal("cannot wait for I/O (kevent failed)");
}

static void q_timer(int q, int64_t ms, BxProc *p) {
    if (sim_on) return sim_timer(ms, p);
    struct kevent ev;
    EV_SET(&ev, (uintptr_t)p, EVFILT_TIMER, EV_ADD | EV_ONESHOT, 0, ms < 0 ? 0 : ms, p);
    if (kevent(q, &ev, 1, NULL, 0, NULL) < 0) bx_fatal("cannot start a timer (kevent failed)");
}

typedef struct kevent QEvent;

// The one timer behind every time-limited wait (bx_chan_recv_within):
// set to the earliest deadline.
#define DEADLINE_IDENT ((uintptr_t)-2)
static void q_deadline(int q, int64_t ns) {
    if (sim_on) return; // sim_fire reads the deadline heap itself
    struct kevent ev;
    if (ns > LONGEST_TIMER_NS) ns = LONGEST_TIMER_NS;
    // macOS lets timers go off together, a little late, to save power. Not
    // in a program with urgent work.
    EV_SET(&ev, DEADLINE_IDENT, EVFILT_TIMER, EV_ADD | EV_ONESHOT, NOTE_NSECONDS | (uq >= 0 ? NOTE_CRITICAL : 0),
           ns < 0 ? 0 : ns, (void *)DEADLINE_IDENT);
    if (kevent(q, &ev, 1, NULL, 0, NULL) < 0) bx_fatal("cannot start a timer (kevent failed)");
}

static int q_wait(int q, QEvent *evs, int cap, const struct timespec *timeout) {
    struct timespec own, *tp = NULL; // its own copy, as in q_sleep
    if (timeout) {
        own = *timeout;
        tp = &own;
    }
    return kevent(q, NULL, 0, evs, cap, tp);
}

// Returns how many processes it woke.
static void socket_closed(int64_t fd);
static int deadlines_fire(void);
static int q_handle(int q, QEvent *evs, int n) {
    (void)q;
    int woke = 0;
    for (int i = 0; i < n; i++) {
        if (evs[i].filter == EVFILT_USER) continue;
        if (evs[i].filter == EVFILT_TIMER && evs[i].ident == DEADLINE_IDENT) {
            woke += deadlines_fire();
            continue;
        }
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
#define DEADLINE_TAG (UINT64_MAX - 1)
static int deadline_fds[2] = {-1, -1}; // for the shared queue, and for the urgent one
static int deadlines_fire(void);

// Makes the one timer behind every time-limited wait (bx_chan_recv_within),
// for the queue `q`: a timerfd, which q_deadline sets to the earliest
// deadline. Before it's needed: when a process sleeps, the program may have
// taken every file number there is. -1 when there is none.
static int q_clock(int q, int urgent) {
    int fd = timerfd_create(CLOCK_MONOTONIC, TFD_NONBLOCK | TFD_CLOEXEC);
    if (fd < 0) return -1;
    struct epoll_event ev = {.events = EPOLLIN, .data.u64 = DEADLINE_TAG};
    if (epoll_ctl(q, EPOLL_CTL_ADD, fd, &ev) < 0) {
        close(fd);
        return -1;
    }
    deadline_fds[urgent] = fd;
    return 0;
}

static void q_deadline(int q, int64_t ns) {
    if (sim_on) return; // sim_fire reads the deadline heap itself
    int *fd = &deadline_fds[q == uq];
    if (ns < 0) ns = 0;
    if (ns > LONGEST_TIMER_NS) ns = LONGEST_TIMER_NS;
    struct itimerspec its = {.it_value = {ns / 1000000000, ns % 1000000000 + (ns == 0)}};
    timerfd_settime(*fd, 0, &its, NULL);
}
typedef struct {
    int fd;    // the descriptor waited on, or the timerfd
    int timer; // 1: `fd` is a timerfd of our own, closed when it fires
    BxProc *p;
} OneShot;

static int q_new(int *wakefd) {
    int q = epoll_create1(EPOLL_CLOEXEC);
    if (q < 0) return -1;
    // Edge-triggered and never read: each write is a new event (as mio does).
    *wakefd = eventfd(0, EFD_NONBLOCK | EFD_CLOEXEC);
    struct epoll_event ev = {.events = EPOLLIN | EPOLLET, .data.u64 = WAKE_TAG};
    if (*wakefd >= 0 && epoll_ctl(q, EPOLL_CTL_ADD, *wakefd, &ev) == 0) return q;
    if (*wakefd >= 0) close(*wakefd);
    close(q);
    return -1;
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

// epoll_wait counts in milliseconds, epoll_pwait2 (Linux 5.11) in
// nanoseconds: for a wait shorter than one, where the system has it.
static int wait_ns(int q, struct epoll_event *evs, int cap, const struct timespec *t) {
#ifdef SYS_epoll_pwait2
    static _Atomic int missing;
    if (t && t->tv_sec == 0 && t->tv_nsec % 1000000 && !atomic_load_explicit(&missing, memory_order_relaxed)) {
        struct timespec own = *t;
        int n = (int)syscall(SYS_epoll_pwait2, q, evs, cap, &own, NULL, 0);
        if (n >= 0 || (errno != ENOSYS && errno != EPERM)) return n;
        atomic_store_explicit(&missing, 1, memory_order_relaxed);
    }
#endif
    return epoll_wait(q, evs, cap, ms_of(t));
}

static void q_sleep(int q, const struct timespec *t) {
    struct epoll_event ev;
    wait_ns(q, &ev, 1, t);
}

// epoll keeps one registration per descriptor with both directions in it,
// where kqueue has one per direction. Two processes (a reader and a writer)
// may register the same socket at once, so on a clash the other operation is
// tried, with the directions read again. Adding or changing a registration
// reports the socket at once if it is already ready, as kqueue does.
// 0, or -1 if `fd` was closed meanwhile (see the macOS one).
static int q_watch(int q, int fd, int dir, int bits) {
    int op = bits == (1 << dir) ? EPOLL_CTL_ADD : EPOLL_CTL_MOD;
    for (int tries = 0; tries < 4; tries++) {
        struct epoll_event ev = {
            .events = EPOLLET | (bits & 1 ? EPOLLIN | EPOLLRDHUP : 0) | (bits & 2 ? EPOLLOUT : 0),
            .data.u64 = (uint64_t)fd,
        };
        if (!watch_refused() && epoll_ctl(q, op, fd, &ev) == 0) {
            lost_fd = -1;
            return 0;
        }
        if (errno == ENOENT) op = EPOLL_CTL_ADD;
        else if (errno == EEXIST) op = EPOLL_CTL_MOD;
        else break;
        bits = fd_bits(q, fd); // the other process may have added its direction
    }
    watch_lost(fd, "epoll_ctl");
    return -1;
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
    if (sim_on) return sim_timer(ms, p);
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
    return wait_ns(q, evs, cap, timeout);
}

static void socket_closed(int64_t fd);
static int q_handle(int q, QEvent *evs, int n) {
    int woke = 0;
    for (int i = 0; i < n; i++) {
        uint64_t d = evs[i].data.u64;
        uint32_t e = evs[i].events;
        if (d == WAKE_TAG) continue;
        if (d == DEADLINE_TAG) {
            uint64_t x;
            ssize_t r = read(deadline_fds[q == uq], &x, sizeof x); // clears it (level-triggered)
            (void)r;
            woke += deadlines_fire();
            continue;
        }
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
static _Atomic int has_lookout;
static inline int lookout_on(void) { return atomic_load_explicit(&has_lookout, memory_order_acquire); }
static _Atomic uint64_t looked_at; // when a worker last looked at gkq (kept only for the lookout)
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

static void deadlock(void) {
    // Several idle workers can see it at the same moment: one reports it.
    static _Atomic int reported;
    if (atomic_exchange(&reported, 1)) {
        for (;;) pause(); // the program is ending
    }
    fflush(stdout);
    fprintf(stderr, "panic: deadlock: every process is waiting on a channel, and nothing can wake them\n");
    bx_exit_panic();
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

// ---------------------------------------------------------------- priorities
//
// Each worker has three queues. High-priority processes always run first;
// normal ones next; a low one runs when nothing else waits, and also after
// every LOW_EVERY normal turns, so it is slowed but never stopped. A
// high-priority process that becomes runnable while a lower one runs on
// its worker asks it to yield, which it does at its next function call or
// loop turn (the same mechanism as the time slice), not 10 ms later.
#define LOW_EVERY 8

static BxProc **queue_head(BxWorker *w, int prio) {
    return prio == PRIO_HIGH ? &w->hi_head : prio == PRIO_LOW ? &w->lo_head : &w->head;
}
static BxProc **queue_tail(BxWorker *w, int prio) {
    return prio == PRIO_HIGH ? &w->hi_tail : prio == PRIO_LOW ? &w->lo_tail : &w->tail;
}

// A worker's queue heads, its queue length and its current process are
// changed under its lock (or by the worker itself) but also glanced at by
// other workers without it: is there anything to steal, is a queue backed
// up, is a process running there. A stale answer is harmless (the decision
// is checked again under the lock), but C calls an unsynchronized read
// racing a write undefined, so both sides go through relaxed atomics. On
// ARM64 and x86-64 they are the same plain loads and stores: no cost, and
// ThreadSanitizer (`binx test --sanitize thread`) sees no race.
#define PEEK(x) __atomic_load_n(&(x), __ATOMIC_RELAXED)
#define SET(x, v) __atomic_store_n(&(x), (v), __ATOMIC_RELAXED)

// Anything waiting in `w`'s queues (a racy peek).
static int has_queued(BxWorker *w) { return PEEK(w->head) || PEEK(w->hi_head) || PEEK(w->lo_head); }

// Takes the first process of one of `w`'s queues (under its lock).
static BxProc *take_first(BxWorker *w, int prio) {
    BxProc **h = queue_head(w, prio);
    BxProc *p = *h;
    if (p) {
        SET(*h, p->next);
        if (!*h) *queue_tail(w, prio) = NULL;
        SET(w->qlen, w->qlen - 1);
        p->next = NULL;
    }
    return p;
}

// The worker's own queue got `n` processes long: does another worker help?
static void call_help(BxWorker *w, int64_t n);

static void push(BxWorker *w, BxProc *p) {
    p->next = NULL;
    // Once p is queued and the lock is released, another worker can take
    // it, run it to the end and free it: read what's needed now.
    int high = p->prio == PRIO_HIGH;
    bx_lock(&w->lock);
    int64_t n = w->qlen + 1;
    SET(w->qlen, n);
    BxProc **t = queue_tail(w, p->prio);
    if (*t) (*t)->next = p;
    else SET(*queue_head(w, p->prio), p);
    *t = p;
    bx_unlock(&w->lock);
    // Urgent work behind a less urgent process: ask that one to yield.
    if (high) {
        atomic_thread_fence(memory_order_seq_cst); // see worker_loop
        BxProc *cur = PEEK(w->current);
        if (cur && cur != p && PEEK(w->current_prio) != PRIO_HIGH) {
            atomic_store_explicit(&w->preempt, 1, memory_order_relaxed);
            __atomic_store_n(&w->limit, (int64_t)-1, __ATOMIC_RELAXED);
        }
    }
    if (w != bx_tls_worker) notify(w); // another worker's queue: make sure it runs
    else call_help(w, n);
}

static void call_help(BxWorker *w, int64_t n) {
    int help = worth_sharing(w, n); // a backlog here
    if (w->in_turn) {
        uint64_t now = ticks() - w->in_system;
        if (!w->gave_at) w->gave_at = now;
        // At most one wake-up every LONG_US: each costs a system call.
        // Without a watching worker (the program was quiet), one is
        // woken to be it.
        if ((w->current->runs_on || runs_long(w, now - w->gave_at) || !atomic_load(&watching)) &&
            now - w->helped_at > long_ticks) {
            w->helped_at = now;
            help = 1;
        }
    }
    if (help && atomic_load(&spinning) == 0) wake_idle();
}

// `n` processes of normal priority, linked from `first` to `last`: the same
// as pushing each onto this worker's queue, with one turn at its lock.
static void push_many(BxProc *first, BxProc *last, int64_t n) {
    BxWorker *w = bx_tls_worker;
    last->next = NULL;
    bx_lock(&w->lock);
    int64_t len = w->qlen + n;
    SET(w->qlen, len);
    if (w->tail) w->tail->next = first;
    else SET(w->head, first);
    w->tail = last;
    bx_unlock(&w->lock);
    call_help(w, len);
}
static void enqueue(BxProc *p) { push(bx_tls_worker, p); }

// Seeded runs: take a process chosen by the seed from one of the queues.
static BxProc *take_seeded(BxWorker *w, int prio) {
    int64_t n = 0;
    for (BxProc *q = *queue_head(w, prio); q; q = q->next) n++;
    if (n == 0) return NULL;
    int64_t k = (int64_t)(sim_next() % (uint64_t)n);
    BxProc **link = queue_head(w, prio), *prev = NULL;
    while (k--) {
        prev = *link;
        link = &(*link)->next;
    }
    BxProc *p = *link;
    SET(*link, p->next);
    if (*queue_tail(w, prio) == p) *queue_tail(w, prio) = prev;
    SET(w->qlen, w->qlen - 1);
    p->next = NULL;
    return p;
}

static BxProc *dequeue(BxWorker *w) {
    if (!has_queued(w)) return NULL; // racy peek; checked again under the lock
    bx_lock(&w->lock);
    if (sim_on) {
        BxProc *p = take_seeded(w, PRIO_HIGH);
        if (!p && w->lo_head && (!w->head || w->lo_wait >= LOW_EVERY)) {
            p = take_seeded(w, PRIO_LOW);
            w->lo_wait = 0;
        }
        if (!p) {
            p = take_seeded(w, PRIO_NORMAL);
            if (p && w->lo_head) w->lo_wait++;
        }
        bx_unlock(&w->lock);
        return p;
    }
    BxProc *p = take_first(w, PRIO_HIGH);
    if (!p && w->lo_head && (!w->head || w->lo_wait >= LOW_EVERY)) {
        p = take_first(w, PRIO_LOW);
        w->lo_wait = 0;
    }
    if (!p) {
        p = take_first(w, PRIO_NORMAL);
        if (p && w->lo_head) w->lo_wait++;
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
    if (!has_queued(v)) return NULL;
    bx_lock(&v->lock);
    // High-priority work first, one process: it runs here at once. Low
    // priority is taken only when the victim has nothing else.
    BxProc *urgent = take_first(v, PRIO_HIGH);
    if (!urgent && !v->head) urgent = take_first(v, PRIO_LOW);
    if (urgent) {
        bx_unlock(&v->lock);
        return urgent;
    }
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
    SET(v->head, last->next);
    if (!v->head) v->tail = NULL;
    SET(v->qlen, v->qlen - n);
    bx_unlock(&v->lock);
    last->next = NULL;
    BxProc *rest = first->next;
    if (rest) { // the others go on our own queue
        BxProc *tail = rest;
        while (tail->next) tail = tail->next;
        bx_lock(&w->lock);
        if (w->tail) w->tail->next = rest;
        else SET(w->head, rest);
        w->tail = tail;
        SET(w->qlen, w->qlen + n - 1);
        bx_unlock(&w->lock);
    }
    first->next = NULL;
    return first;
}

static int any_queued(void) {
    for (int i = 0; i < nworkers; i++)
        if (has_queued(&workers[i])) return 1;
    return 0;
}

// Is some worker's queue long enough to be worth sharing?
static int backlog(void) {
    for (int i = 0; i < nworkers; i++)
        if (worth_sharing(&workers[i], PEEK(workers[i].qlen))) return 1;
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

// More processes waiting on one socket in one direction (several
// acceptors on a listener): the first is in the slot, the others here.
typedef struct {
    BxProc **procs;
    _Atomic int n; // read without the lock by socket_ready's quick check
    int cap;
} FdExtra;

typedef struct {
    BxProc *_Atomic waiter[2]; // 0 = reader, 1 = writer
    // The others waiting, under `lock` (taken only when two processes wait
    // on one socket at once: never on the usual path).
    FdExtra extra[2];
    _Atomic int lock;
    _Atomic int ready[2];
    _Atomic int reg; // directions registered with gkq: bit 0 read, bit 1 write
    int drained; // the last read emptied it (only its owner reads this)
    // Messages (udp.c): who received last, whether several do, and whether
    // it's an IPv4 socket.
    _Atomic uint64_t receiver;
    _Atomic int several;
    int ipv4;
    // Serial of the process that last read or wrote it (closed if that one
    // crashes). With OWNER_UNUSED, nobody has yet: the one it was given to.
    uint64_t owner;
    // Serial of the process that opened it (a file too), as long as it's
    // that one's alone: 0 once it's closed or handed on (handed_on).
    uint64_t opener;
    // The owner serves it, or is the one that reads it (bx_fd_pin): writing
    // doesn't make it another's. And who else used it last, meanwhile.
    int pinned;
    uint64_t also;
    _Atomic int stopped; // a listener told to stop accepting (bx_fd_stop)
    // The other side closed (or the connection failed). Its event may come
    // with the last data, and be used up by the read that takes that data:
    // so a read never waits for another event after this, it reads (and
    // gets the end).
    _Atomic int closed;
    // Waits for the outside world without being network traffic: the pipe
    // signals arrive on (os.signals, http.serve's shutdown). Under a seed,
    // a process waiting on it doesn't make real time pass (sim_idle).
    int quiet;
    // A copy of a descriptor that a package's C has (descriptor.c). Closing it
    // doesn't close the file, and epoll would go on reporting it.
    int borrowed;
    // http.serve's time limit on the current wait for data: when it ends
    // (http_clock), 0 without one, LATE_NOW while it's being enforced,
    // LATE once it was.
    _Atomic int64_t until;
    // How many milliseconds a wait for the other side may take, on a
    // connection of net.serve; 0 for ever. And the server it's inside, with
    // its visitor there (doors.c).
    _Atomic int64_t patience;
    void *visitor, *network; // who it is (doors.c), and the IPv6 site around it
    void *_Atomic door;
    // Moving a little now and then isn't enough there. The fewest bytes a
    // second that the client may take while something waits to be sent, by
    // when it must have taken its part, and how much it had when that began...
    int64_t slowest;
    _Atomic int64_t take_by, taken;
    // ...out of everything that the system was given to send...
    _Atomic int64_t given;
    // ...and by when the whole TLS handshake must be over. 0: not counting.
    _Atomic int64_t greet_by;
    // Bytes that http.serve has in memory for it: a request's body, an answer.
    _Atomic int64_t kept[2];
    // While there are some: how many bytes a second its client moves lately, plus
    // one (0: not known yet), out of what it sent of bodies or took of answers, as it
    // was at the last look (pace_look). And whether it must give its room to another.
    _Atomic int64_t pace, came, seen, seen_at;
    _Atomic int gives;
    _Atomic int still; // new, and took nothing of its answer for a quarter of a second
    _Atomic int64_t had, had_at; // how much of it the client had when it last took some, and when
    // A connection of http.serve that waits for a request: 1, between two; 2, for
    // its first one, or with a part of one here. Nobody's answer is lost with it.
    _Atomic int rests;
    _Atomic int64_t rests_at; // since when
    // While the server waits for its client, to take more of an answer or to send more
    // of a body: what moved until `spot_at`, when it last moved, and how many bytes a
    // second in the ten seconds before, plus one (0: not known yet). See make_room.
    _Atomic int64_t spot_at, spot, moved, moved_at, lately;
    _Atomic int streams; // a WebSocket or a streamed answer, counted in its door
    // A connection that this program made: which server it leads to (`outside`; 0
    // for a visitor's), and since when somebody waits for it. For binx top.
    _Atomic uint32_t leads_to;
    _Atomic int64_t asked;
} FdSlot;
#define LATE_NOW ((int64_t)-1)
#define LATE ((int64_t)-2)

static FdSlot *fds;
static _Atomic int64_t quiet_waits; // processes waiting on a quiet descriptor

// The directions registered for `fd` (epoll needs both in one call), in the
// shared queue (bits 0 and 1) or in the urgent one (2 and 3).
#define URGENT_BITS 2
__attribute__((unused)) static int fd_bits(int q, int fd) {
    return atomic_load(&fds[fd].reg) >> (q == uq ? URGENT_BITS : 0) & 3;
}
static _Atomic int64_t fd_hi; // highest descriptor ever registered

// Whether `p` is still the process with that serial. What a process leaves in memory is
// used again for processes only, so it can be asked about one that has ended.
int bx_proc_is(const BxProc *p, uint64_t serial) {
    return p && serial && __atomic_load_n(&p->serial, __ATOMIC_ACQUIRE) == serial;
}

uint64_t bx_proc_now_serial(void) {
    return bx_tls_worker && bx_tls_worker->current ? bx_tls_worker->current->serial : 0;
}

// Where the owner of `fd` is written: its slot, or the simulated network's
// table. NULL when it has none.
static uint64_t *owner_of(int64_t fd) {
    if (fd >= 0 && fd < nfds) return &fds[fd].owner;
    return bx_simnet_is(fd) ? bx_simnet_owner(fd) : NULL;
}

void bx_fd_own(int64_t fd) {
    uint64_t *owner = owner_of(fd), me = bx_proc_now_serial();
    if (!owner) return;
    if (fd < nfds && PEEK(fds[fd].pinned) && PEEK(*owner) != me) SET(fds[fd].also, me);
    else SET(*owner, me);
}

/*
  What a process opened and forgot to close.

  One that crashed or was stopped has everything closed that it used last.
  One that ends normally may have left a connection to others on purpose, so
  only what is certainly its own closes: what it opened itself (`opener`),
  used last (`owner`), and never handed on, by a `spawn` or a channel, alone
  or inside another value (handed_on).
*/
static uint64_t *opener_of(int64_t fd) {
    if (fd >= 0 && fd < nfds) return &fds[fd].opener;
    return bx_simnet_is(fd) ? bx_simnet_opener(fd) : NULL;
}

int64_t bx_fd_of(int64_t h);
// The handle `h` was just opened by this process. Gives `h`.
int64_t bx_fd_opened(int64_t h) {
    BxProc *p = bx_tls_worker ? bx_tls_worker->current : NULL;
    uint64_t *opener = p ? opener_of(bx_fd_of(h)) : NULL;
    if (!opener) return h;
    SET(*opener, p->serial);
    if (p->opened < 255) p->opened++;
    return h;
}

// `fd` closes, or others have it from now on: nobody's alone any more.
static void not_alone(int64_t fd) {
    uint64_t *opener = opener_of(fd);
    if (!opener || !PEEK(*opener)) return;
    BxProc *p = bx_tls_worker ? bx_tls_worker->current : NULL;
    // (At 255 it stopped counting: then the end looks through them all.)
    if (p && p->serial == PEEK(*opener) && p->opened < 255) p->opened--;
    SET(*opener, 0);
}

// The connection `h` waits for whoever needs it next (idle.c), so it doesn't end
// with the process that used it; then somebody took it.
void bx_fd_nobodys(int64_t h) {
    int64_t fd = bx_fd_of(h);
    uint64_t *owner = owner_of(fd);
    if (!owner) return;
    SET(*owner, 0);
    not_alone(fd);
}

void bx_fd_mine(int64_t h) { bx_fd_own(bx_fd_of(h)); }

// Set while the process that runs ends normally.
static _Thread_local int ends_well;

// May the runtime close `fd` for the process `p`, which ends and used it last?
int bx_fd_forgotten(int64_t fd, uint64_t p) {
    if (!ends_well) return 1; // it crashed or was stopped
    uint64_t *opener = opener_of(fd);
    return opener && PEEK(*opener) == p;
}

// The owner of a socket the runtime is closing, since its owner crashed or
// was stopped: nobody can keep it any more. (Serials count from 1 up.)
#define OWNER_CLOSING UINT64_MAX

// Takes `fd` from the process `p`, which ended (see bx_fd_forgotten), to close
// it: 1 if it was still that process's, so of closing it and another
// process keeping it (bx_net_keep), one happens.
int bx_fd_claim(int64_t fd, uint64_t p) {
    uint64_t *owner = owner_of(fd);
    if (!owner) return 0;
    uint64_t was = PEEK(*owner);
    if ((was & ~OWNER_UNUSED) != p || !bx_fd_forgotten(fd, p)) return 0;
    return __atomic_compare_exchange_n(owner, &was, OWNER_CLOSING, 0, __ATOMIC_ACQ_REL, __ATOMIC_RELAXED);
}

// Would bx_fd_claim take `fd` from the process `p`, which ended? -1 when it's closed
// already. (For what goes with a socket: a server's certificate, tls.c.)
int bx_fd_goes_with(int64_t fd, uint64_t p) {
    uint64_t *owner = owner_of(fd);
    if (!owner) return -1;
    return (PEEK(*owner) & ~OWNER_UNUSED) == p && bx_fd_forgotten(fd, p);
}

// conn.keep(): the connection is the calling process's from now on, though
// another read or wrote it last. 0 if it's closed, or being closed.
int64_t bx_net_keep(int64_t h) {
    int64_t fd = bx_fd_of(h);
    if (fd < 0) return 0;
    uint64_t *owner = owner_of(fd);
    if (!owner) return !bx_simnet_is(fd); // 0: a simulated one, closed
    uint64_t was = PEEK(*owner), me = bx_proc_now_serial();
    do {
        if (was == OWNER_CLOSING) return 0;
    } while (!__atomic_compare_exchange_n(owner, &was, me, 0, __ATOMIC_ACQ_REL, __ATOMIC_RELAXED));
    if (fd < nfds) SET(fds[fd].pinned, 0);
    return bx_fd_of(h) == fd;
}

/*
  A process got `v`, by `spawn` or from a channel, and `v` may hold
  connections: those nobody has read or written yet are its own from now on.
  Otherwise one that crashed before its first read would leave the
  connection open for ever, since it still counted as the acceptor's.

  Only called for the types that can hold one (holds_conn, src/check.rs), so
  every other spawn and message pays nothing.
*/
static __attribute__((noinline)) void conns_given(void *v, uint64_t to, int depth) {
    BxHdr *h = v;
    if (!h || ((uintptr_t)v & 1) || h->rc < 0 || depth > 16) return;
    if (h->desc->kind == K_LIST && h->desc->refmask == LIST_REFS) {
        BxList *l = v;
        for (int64_t i = 0; i < l->len; i++) conns_given(l->items[i], to, depth + 1);
    }
    if (h->desc->kind == K_MAP && h->desc->refmask & 2) {
        int64_t pos = 0, key, val;
        while (bx_map_next(h, &pos, &key, &val)) conns_given((void *)val, to, depth + 1);
    }
    if (h->desc->kind != K_STRUCT) return;
    BxStruct *s = v;
    if (h->desc->nfields > 2 || !(h->desc->refmask & (CONN_NET | CONN_TLS))) {
        for (int64_t i = 0; i < h->desc->nfields; i++)
            if (bx_field_ref(h->desc, i)) conns_given(s->f[i], to, depth + 1);
        return;
    }
    int64_t sock = (int64_t)s->f[0];
    if (h->desc->refmask & CONN_TLS) sock = bx_tls_socket ? bx_tls_socket(sock) : -1;
    uint64_t *owner = owner_of(bx_fd_of(sock));
    if (!owner) return;
    uint64_t was = PEEK(*owner);
    if (was == OWNER_CLOSING || !(was & OWNER_UNUSED)) return;
    __atomic_compare_exchange_n(owner, &was, to | OWNER_UNUSED, 0, __ATOMIC_ACQ_REL, __ATOMIC_RELAXED);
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
    // Relaxed atomics: a slot is used by one descriptor at a time, but by
    // different threads over its life (one closes a socket, another gets
    // its number back from the kernel), an order the kernel guarantees and
    // ThreadSanitizer can't see.
    SET(s->drained, 0);
    SET(s->quiet, 0);
    SET(s->borrowed, 0);
    atomic_store_explicit(&s->until, 0, memory_order_relaxed);
    SET(s->owner, bx_proc_now_serial() | OWNER_UNUSED);
    SET(s->pinned, 0);
    SET(s->also, 0);
    int64_t hi = atomic_load(&fd_hi);
    while (fd > hi && !atomic_compare_exchange_weak(&fd_hi, &hi, fd)) {
    }
    return 1;
}

// The same for the program's own input (io.c): it's nobody's, so it doesn't
// close with the first process that reads it.
void bx_fd_register_for_all(int64_t fd) {
    if (bx_fd_register(fd)) SET(fds[fd].owner, 0);
}

static void extra_lock(FdSlot *s) {
    int exp = 0;
    while (!atomic_compare_exchange_weak(&s->lock, &exp, 1)) exp = 0;
}

static void extra_unlock(FdSlot *s) { atomic_store(&s->lock, 0); }

// Takes `p` off the extra list; 1 if it was there.
static int extra_remove(FdSlot *s, int dir, BxProc *p) {
    extra_lock(s);
    FdExtra *e = &s->extra[dir];
    int found = 0;
    for (int i = 0; i < e->n; i++) {
        if (e->procs[i] == p) {
            e->procs[i] = e->procs[--e->n];
            found = 1;
            break;
        }
    }
    extra_unlock(s);
    return found;
}

// Takes every process off the extra list: the count, and them in `out`
// (a list the caller frees).
static int extra_take(FdSlot *s, int dir, BxProc ***out) {
    *out = NULL;
    if (!s->extra[dir].n) return 0; // racy peek: a waiter adding itself checks `ready` after
    extra_lock(s);
    FdExtra *e = &s->extra[dir];
    int n = e->n;
    *out = e->procs;
    e->procs = NULL;
    e->n = 0;
    e->cap = 0;
    extra_unlock(s);
    return n;
}

void bx_fd_borrowed(int64_t fd) {
    if (fd >= 0 && fd < nfds) SET(fds[fd].borrowed, 1);
}

// Marks a registered descriptor quiet (see FdSlot.quiet).
void bx_fd_quiet(int64_t fd) {
    if (fd >= 0 && fd < nfds) SET(fds[fd].quiet, 1);
}

// ---------------------------------------------------------------- http.serve's time limits
//
// A server's connections wait for data all the time, nearly always for a
// moment, so their limits cost no timer: the wait's end is noted in the
// socket's slot (two plain writes, no lock, no system call), and one
// process looks at all of them now and then (`http.watch_limits`). A socket
// whose time is up is marked, and its reader woken: it gets the end of the
// stream, with TLS too, and can still answer. (Not shutdown(SHUT_RD): macOS
// then resets the connection when more data comes, and the answer is lost.)

// In milliseconds, 0 for none: for a request's head, for the next part of
// its body, for the next request, for hearing out a refused client, and for
// the client to take the next part of its answer.
static _Atomic int64_t http_limits[5] = {60000, 60000, 75000, 2000, 60000};
// bx_time_now_ms at the last look; 0 until http.serve watches (never in a
// seeded run, whose network has no slow clients).
static _Atomic int64_t http_clock;
static _Atomic int64_t http_tick;
#define RELAXED(x) atomic_load_explicit(&(x), memory_order_relaxed)
int64_t bx_time_now_ms(void);

// The fewest bytes a second a client of http.serve may send of a body, or take
// of an answer, while the server waits for it.
static _Atomic int64_t http_slowest = 500;

// `each` bytes a second for `ms` milliseconds.
static int64_t at_least(int64_t each, int64_t ms) {
    int64_t n;
    return __builtin_mul_overflow(each, ms, &n) ? INT64_MAX : n / 1000;
}

void bx_http_set_slowest(int64_t each) {
    if (each >= 0) atomic_store(&http_slowest, each);
}

// How much must move within one limit of this kind, for the time to start again.
int64_t bx_http_least(int64_t which) { return at_least(RELAXED(http_slowest), RELAXED(http_limits[which])); }

// 0 is no limit. One below 0 is a mistake, and a mistake never takes a limit away.
void bx_http_set_limit(int64_t which, int64_t ms) {
    if (ms >= 0) atomic_store(&http_limits[which], ms);
}

// The most a request may hold: 0, bytes in its body; 1, fields in its form.
// `set` changes it, 0 too: a server that takes no bodies. Below 0 only asks.
int64_t bx_http_most(int64_t what, int64_t set) {
    static _Atomic int64_t most[2] = {16 << 20, 1000};
    if (set >= 0) atomic_store(&most[what], set);
    return RELAXED(most[what]);
}

// Starts the clock: how often to look, in milliseconds, or 0 for never.
int64_t bx_http_watch(void) {
    if (sim_on) return 0;
    int64_t tick = 0;
    for (int i = 0; i < 5; i++) {
        if (i == 3) continue; // its wait has a timer of its own
        int64_t part = atomic_load(&http_limits[i]) / 10;
        if (atomic_load(&http_limits[i]) && (!tick || part < tick)) tick = part ? part : 1;
    }
    if (tick > 1000) tick = 1000;
    if (tick) {
        atomic_store(&http_tick, tick);
        atomic_store(&http_clock, bx_time_now_ms());
    }
    return tick;
}

// When a wait of this kind that begins now must end; 0: no limit. The clock
// may be one look behind, so one is added: never too early.
int64_t bx_http_limit(int64_t which) {
    int64_t now = RELAXED(http_clock), ms = RELAXED(http_limits[which]);
    return now && ms ? now + RELAXED(http_tick) + ms : 0;
}

// Around a wait on socket `h`, for a request or for room to answer: it must
// bring something by `until`...
void bx_http_wait(int64_t h, int64_t until) {
    int64_t fd = bx_fd_of(h);
    if (until > 0 && fd >= 0 && fd < nfds) atomic_store_explicit(&fds[fd].until, until, memory_order_relaxed);
}

static int64_t limit_end(FdSlot *s) {
    int64_t v = atomic_load(&s->until);
    while (v) {
        if (v == LATE_NOW) { // being shut this moment
            bx_cpu_relax();
            v = atomic_load(&s->until);
        } else if (atomic_compare_exchange_weak(&s->until, &v, 0)) {
            return v == LATE;
        }
    }
    return 0;
}

// Before and after waiting for the next request on socket `h`: see `rests`. 3: as 2, for
// more of a head that was waited for already. Its time goes on: a letter now and then would
// keep the place.
void bx_http_rest(int64_t h, int64_t how) {
    int64_t fd = bx_fd_of(h);
    if (fd < 0 || fd >= nfds) return;
    if (how == 1 || how == 2) atomic_store(&fds[fd].rests_at, RELAXED(http_clock));
    atomic_store(&fds[fd].rests, how == 3 ? 2 : (int)how);
}

// The server of `door` is shutting down: the connections that wait for their next
// request close now, as if their time was up. `all`: at its very end, so do those
// whose request isn't whole yet, as the code after `serve` may close what answering
// one needs.
void bx_http_end_rests(int64_t door, int64_t all) {
    int64_t hi = atomic_load(&fd_hi);
    for (int64_t fd = 0; fd <= hi; fd++) {
        FdSlot *s = &fds[fd];
        int rests = atomic_load(&s->rests);
        if (!rests || (rests == 2 && !all) || atomic_load(&s->door) != (void *)(uintptr_t)door) continue;
        int64_t v = atomic_load(&s->until);
        // As in bx_http_enforce: while it's LATE_NOW, it can't be closed.
        if (v == LATE || v == LATE_NOW || !atomic_compare_exchange_strong(&s->until, &v, LATE_NOW)) continue;
        atomic_store(&s->until, LATE);
        socket_ready(fd, 0);
        socket_ready(fd, 1);
    }
}

// Whether the connection `h` was let in by a server that has ended since.
int bx_door_over(void *door); // doors.c
extern _Atomic int bx_doors_shut;
int64_t bx_http_over(int64_t h) {
    if (!atomic_load_explicit(&bx_doors_shut, memory_order_relaxed)) return 0; // at every answer
    int64_t fd = bx_fd_hold(h);
    void *door = fd >= 0 && fd < nfds ? atomic_load(&fds[fd].door) : NULL;
    int over = door && bx_door_over(door);
    bx_fd_let();
    return over;
}

// ...and whether the time was up.
int64_t bx_http_waited(int64_t h) {
    int64_t fd = bx_fd_of(h);
    return fd >= 0 && fd < nfds ? limit_end(&fds[fd]) : 0;
}

// The server has said its last word on socket `h`, a refusal, while the
// client may still be sending. Tells it nothing more will come, and gives how
// long to keep listening before closing, in milliseconds: closed at once, the
// system answers what still arrives with a reset, and the client may lose
// the refusal before reading it.
int64_t bx_http_closing(int64_t h) {
    int64_t fd = bx_fd_of(h);
    if (fd < 0 || bx_simnet_is(fd)) return 0;
    int64_t ms = RELAXED(http_limits[3]);
    if (ms) shutdown((int)fd, SHUT_WR);
    return ms;
}

// Is the time up for reading `fd`? Then a read gives the end of the stream.
int bx_fd_late(int64_t fd) { return fd >= 0 && fd < nfds && RELAXED(fds[fd].until) == LATE; }

// The connections of net.serve and tls.serve (doors.c) have the same limit on
// every wait, without a call around each: bx_fd_wait sets it.
int bx_fd_inside(int64_t fd, void *door, void *visitor, void *network, int64_t patience, int64_t slowest) {
    if (fd < 0 || fd >= nfds) return 0;
    fds[fd].visitor = visitor;
    fds[fd].network = network;
    fds[fd].slowest = slowest;
    atomic_store(&fds[fd].patience, patience);
    atomic_store(&fds[fd].spot_at, 0);
    atomic_store(&fds[fd].streams, 0);
    atomic_store(&fds[fd].door, door);
    return 1;
}

// How long this connection may be silent from now on. false when it's not one
// of a server's: nobody would look at its time.
int64_t bx_net_patience(int64_t h, int64_t ms) {
    int64_t fd = bx_fd_hold(h);
    int ok = fd >= 0 && fd < nfds && atomic_load(&fds[fd].door);
    if (ok) atomic_store(&fds[fd].patience, ms);
    bx_fd_let();
    return ok;
}

// A new limit: never over one that's being enforced, or was.
static void limit_put(FdSlot *s, int64_t until, int only_later) {
    int64_t v = atomic_load(&s->until);
    while (v >= 0 && !(only_later && (v == 0 || v >= until)))
        if (atomic_compare_exchange_weak(&s->until, &v, until)) return;
}

static int64_t io_limit_left(BxProc *p);

// How much of what was given to `fd` its client doesn't have yet.
static int64_t unsent(int64_t fd) {
    if (bx_simnet_is(fd)) return 0;
    int left = 0;
#ifdef __linux__
    if (ioctl((int)fd, TIOCOUTQ, &left)) return 0;
#else
    socklen_t size = sizeof left;
    if (getsockopt((int)fd, SOL_SOCKET, SO_NWRITE, &left, &size)) return 0;
#endif
    return left;
}

// How many bytes the client has. What the system took from us says little: it
// keeps megabytes, and Linux speaks of room again only after a third of them
// left, which takes an honest client on a slow line minutes.
static int64_t client_has(int64_t fd) { return RELAXED(fds[fd].given) - unsent(fd); }

// The same for http.serve.
int64_t bx_http_has(int64_t h) {
    int64_t fd = bx_fd_of(h);
    return fd >= 0 && fd < nfds ? client_has(fd) : 0;
}

// What was sent and isn't with the client yet.
int64_t bx_http_unread(int64_t h) {
    int64_t fd = bx_fd_of(h);
    return fd >= 0 && fd < nfds ? unsent(fd) : 0;
}

// The process `p` is about to wait on `s`. A time limit of its own
// (read_within) that ends later counts instead.
static void patience_begin(FdSlot *s, BxProc *p, int64_t dir) {
    int64_t now = bx_time_now_ms(), ms = RELAXED(s->patience), own = io_limit_left(p);
    if (own > ms) ms = own;
    int others = atomic_load(&s->waiter[0]) || atomic_load(&s->waiter[1]);
    int64_t until = ms > INT64_MAX - now ? INT64_MAX : now + ms;
    limit_put(s, until, others);
    // Waiting to send: a stretch of time begins, and at its end the client
    // must have taken its part (goes_on).
    if (dir == 1 && !RELAXED(s->take_by)) {
        atomic_store(&s->taken, client_has(s - fds));
        atomic_store(&s->take_by, until);
    }
}

static void pace_look(FdSlot *s, int64_t now);

// The system took `n` bytes for the client...
void bx_fd_took(int64_t fd, int64_t n) {
    if (fd < 0 || fd >= nfds) return;
    atomic_fetch_add_explicit(&fds[fd].given, n, memory_order_relaxed);
    if (RELAXED(fds[fd].kept[1]) && !RELAXED(fds[fd].pace)) pace_look(&fds[fd], bx_time_now_ms());
}

// ...and all there was: the next thing to send has a time of its own.
void bx_fd_took_all(int64_t fd) {
    if (fd >= 0 && fd < nfds && RELAXED(fds[fd].take_by)) atomic_store(&fds[fd].take_by, 0);
}

// Before a wait on a server's TLS connection: the whole handshake has the time
// of one silence, counted from its first wait. `over`: it's done.
void bx_fd_greets(int64_t fd, int over) {
    if (fd < 0 || fd >= nfds || !RELAXED(fds[fd].patience)) return;
    FdSlot *s = &fds[fd];
    if (over) {
        if (RELAXED(s->greet_by)) atomic_store(&s->greet_by, 0);
    } else if (!RELAXED(s->greet_by)) {
        int64_t now = bx_time_now_ms(), ms = RELAXED(s->patience);
        atomic_store(&s->greet_by, ms > INT64_MAX - now ? INT64_MAX : now + ms);
    }
}

// Is the time of a whole handshake over, or that of a stretch of sending?
static int greeted_late(FdSlot *s, int64_t now) {
    int64_t greet = RELAXED(s->greet_by);
    return greet && greet <= now;
}
static int take_over(FdSlot *s, int64_t now) {
    int64_t take = RELAXED(s->take_by);
    return take && take <= now && atomic_load(&s->waiter[1]);
}

// The time of a net.serve connection is up: gives until when it goes on, or 0.
// Its client must have taken `slowest` bytes for each second, or all there
// was. A byte now and then would hold the place, and the answer in memory, for
// ever. The caller has it marked LATE_NOW.
static int64_t goes_on(FdSlot *s, int64_t now) {
    int64_t ms = RELAXED(s->patience), take = RELAXED(s->take_by);
    if (!ms || greeted_late(s, now)) return 0;
    if (take > now) return take; // a stretch with a longer time of its own
    int64_t left = unsent(s - fds), has = RELAXED(s->given) - left;
    if (take) {
        int64_t part = has - RELAXED(s->taken);
        if (part <= 0 || (left && part < at_least(s->slowest, ms))) return 0;
    } else if (!left) {
        return 0; // silence
    }
    // Without `take` nobody waits to send, but the last answer is still on its way.
    int64_t until = ms > INT64_MAX - now ? INT64_MAX : now + ms;
    atomic_store(&s->taken, has);
    atomic_store(&s->take_by, left ? until : 0);
    return until;
}

// Something came or went: whoever waits on the other direction has all the
// time again. A long answer that is being taken isn't silence.
void bx_fd_moved(int64_t fd) {
    if (fd < 0 || fd >= nfds || !RELAXED(fds[fd].patience)) return;
    limit_put(&fds[fd], bx_time_now_ms() + RELAXED(fds[fd].patience), 1);
}

// Is there no use in waiting to write to `fd`? Its time was up. (http.serve
// looks after its own answers: `taken` in std/http.bx.)
int bx_fd_given_up(int64_t fd) { return bx_fd_late(fd) && RELAXED(fds[fd].patience); }

// Marks the sockets whose time is up, and wakes who waits on them: again at each
// look, in case one was just about to wait. While one is LATE_NOW its owner
// can't go on to close it, so the number can't be another connection's by then.
static int socket_ready(int64_t fd, int dir);
static void place_look(FdSlot *s, int64_t now);
void bx_http_enforce(void) {
    int64_t now = bx_time_now_ms(), hi = atomic_load(&fd_hi);
    atomic_store(&http_clock, now);
    for (int64_t fd = 0; fd <= hi; fd++) {
        pace_look(&fds[fd], now);
        if (RELAXED(fds[fd].door)) place_look(&fds[fd], now);
        int64_t v = RELAXED(fds[fd].until);
        if (v != LATE && (v <= 0 || v > now) && !(v >= 0 && (greeted_late(&fds[fd], now) || take_over(&fds[fd], now)))) continue;
        // Nobody waits for the other side: the server itself takes this long.
        if (RELAXED(fds[fd].patience) && !atomic_load(&fds[fd].waiter[0]) && !atomic_load(&fds[fd].waiter[1])) continue;
        if (!atomic_compare_exchange_strong(&fds[fd].until, &v, LATE_NOW)) continue;
        int64_t longer = v == LATE ? 0 : goes_on(&fds[fd], now);
        atomic_store(&fds[fd].until, longer ? longer : LATE);
        if (longer) continue;
        socket_ready(fd, 0);
        socket_ready(fd, 1);
    }
}

// The servers this program connected to, by name, for binx top. Only added to, so
// that it can be read without a lock. From the last place on, they share a name: a
// program that calls addresses from outside would never stop adding.
enum { OUTSIDE = 255 };
static char *_Atomic outside[OUTSIDE + 1];
static bx_lock_t outside_lock;

// The connection on descriptor `fd` leads to `name`; `port` 0 when there's none.
void bx_fd_outside(int64_t fd, const char *name, int64_t port) {
    if (fd < 0 || fd >= nfds) return;
    char full[300];
    if (port) snprintf(full, sizeof full, "%.250s:%lld", name, (long long)port);
    else snprintf(full, sizeof full, "%s", name);
    bx_lock(&outside_lock);
    uint32_t i = 1;
    for (char *had; i < OUTSIDE && (had = atomic_load(&outside[i])) && strcmp(had, full); i++) {}
    if (!atomic_load(&outside[i])) atomic_store(&outside[i], strdup(i < OUTSIDE ? full : "other servers"));
    bx_unlock(&outside_lock);
    if (!atomic_load(&outside[i])) bx_fatal("out of memory");
    atomic_store(&fds[fd].leads_to, i);
}

// Before closing a socket: wake every process waiting on it now (its
// handle is already closed, so it retries, finds that, and gives up: a
// process waiting in accept() on a listener another closed gets none),
// and nothing later by mistake.
extern _Atomic int bx_ws_any; // websocket.c
void bx_door_left(void *door, void *visitor); // doors.c
int bx_door_keep(void *visitor, void *door, int64_t which, int64_t n);
void bx_door_drop(void *visitor, void *door, int64_t which, int64_t n);
void *bx_door_greedy(void *door, void *visitor, int which, int64_t need, int64_t times);
void bx_ws_forget(int64_t fd);

// Who gives way when there's no room (http.Limits.kept and unread).
//
// Whoever wants to keep the others out has to hold much and move little: an
// honest client on a slow line holds little, as it's slow, and a big upload
// that moves is over soon. So what counts isn't how slow a client is, but how
// long it would need to move again what it holds. The one that would need
// longest gives way: only when somebody finds no room, and one at a time.

// How fast its client is lately, for a socket with something in memory.
static void pace_look(FdSlot *s, int64_t now) {
    int64_t body = RELAXED(s->kept[0]), answer = RELAXED(s->kept[1]), at = RELAXED(s->seen_at);
    if (!body && !answer) return;
    // An answer that nobody takes shows at once. The client's own system takes the first
    // part of it, often hundreds of kilobytes, whether anybody reads it or not: so what
    // counts is how long ago it last took some, and a speed is measured from there on.
    if (answer && at && !RELAXED(s->pace)) {
        int64_t has = client_has(s - fds);
        if (has > RELAXED(s->had)) {
            atomic_store(&s->had, has);
            atomic_store(&s->had_at, now);
            atomic_store(&s->still, 0);
        } else if (!RELAXED(s->still) && now - RELAXED(s->had_at) >= 250) {
            atomic_store(&s->still, 1);
            atomic_store(&s->seen, has);
            atomic_store(&s->seen_at, now);
            return;
        }
    }
    if (at && now - at < 500) {
        return; // too early for a speed
    }
    int64_t total = answer ? client_has(s - fds) : RELAXED(s->came), moved = total - RELAXED(s->seen);
    atomic_store(&s->seen, total);
    atomic_store(&s->seen_at, now);
    if (!at) { // the first look
        atomic_store(&s->had, total);
        atomic_store(&s->had_at, now);
        return;
    }
    moved = moved > 0 ? moved * 1000 / (now - at) : 0;
    int64_t before = RELAXED(s->pace) - 1;
    atomic_store(&s->pace, 1 + (before < 0 ? moved : (before * 3 + moved) / 4)); // a line may pause for a second
}

static void pace_forget(FdSlot *s) {
    if (!RELAXED(s->seen_at)) return;
    atomic_store(&s->seen_at, 0);
    atomic_store(&s->pace, 0);
    atomic_store(&s->still, 0);
}

// How long its client would need, in milliseconds, for what it holds. A body
// counts twice while it comes in. 0: not known yet.
static int64_t to_move_again(FdSlot *s, int which) {
    int64_t pace = RELAXED(s->pace), kept = RELAXED(s->kept[which]);
    if (!pace || !kept) return 0;
    if (!which) kept /= 2;
    return kept > INT64_MAX / 1000 ? INT64_MAX : kept * 1000 / pace;
}

static int64_t take_kept(FdSlot *s, int which, int64_t parts) {
    int64_t n = atomic_load(&s->kept[which]);
    while (n && !atomic_compare_exchange_weak(&s->kept[which], &n, n - n / parts)) {}
    if (n / parts) bx_door_drop(s->visitor, atomic_load(&s->door), which, n / parts);
    if (n && parts == 1) pace_forget(s); // what comes next has a speed of its own
    return n / parts;
}

// Would this one, with `kept` bytes, give way to somebody who needs `whole`? One that
// hardly moves (16 times `slowest`: 8 KB a second): to anybody. One on a slow line:
// only to somebody who needs no more than it holds, or a big upload would push out
// every phone. And one that is fast enough (64 times: 32 KB a second): only to
// somebody who needs a quarter of that. Else big uploads would end each other for
// ever, and none would arrive.
static int may_give(FdSlot *s, int64_t kept, int64_t whole) {
    int64_t pace = RELAXED(s->pace) - 1, least = RELAXED(http_slowest);
    if (pace < at_least(least, 16000)) return 1;
    return (pace < at_least(least, 64000) ? kept : kept / 4) >= whole;
}

// Somebody (`mine`), who needs `whole` bytes in all, finds no room: the client that
// would need longest for what it holds, and over ten seconds, gives its room. Only
// one that waits for its client now, not one whose request is being answered.
//
// Who came a moment ago has no speed yet (pace_look). It gives way when none of the
// others does, and like a fast one: only to somebody who needs a quarter of what it
// holds, or as much as it holds when it took nothing of its answer so far. Else
// whoever hangs up and comes back all the time would keep the room.
// Somebody who doesn't say how much will come (`whole` below 0: so much so far)
// doesn't end those: each looks small while it begins.
//
// And when there's none of those either, the visitor who holds most of all gives some
// back, when that's over four times what this one would have: many connections that
// each hold a little are still one visitor's. What only just began goes when it's more
// at all. Nobody who holds one thing loses it so.
// false: nobody gives way.
static int give_way(int64_t mine, int which, int64_t whole) {
    int64_t hi = atomic_load(&fd_hi), longest = 10000, until = 0, who = -1, now = bx_time_now_ms();
    int says = whole >= 0;
    if (!says) whole = -whole;
    int64_t newest = -1, most = 0, its = 0;
    for (int64_t fd = 0; fd <= hi; fd++) {
        FdSlot *s = &fds[fd];
        int64_t kept = RELAXED(s->kept[which]), v = RELAXED(s->until), ms;
        if (!kept || v <= 0 || fd == mine) continue;
        if (which) pace_look(s, now); // the last look may be a second old
        if (says && !RELAXED(s->pace) && kept > most && (RELAXED(s->still) ? kept : kept / 4) >= whole) {
            newest = fd;
            most = kept;
            its = v;
        }
        if ((ms = to_move_again(s, which)) <= longest) continue;
        if (!may_give(s, kept, whole)) continue;
        longest = ms;
        until = v;
        who = fd;
    }
    if (who < 0 || to_move_again(&fds[mine], which) > longest) {
        who = newest;
        until = its;
    }
    for (int times = 4; who < 0 && times > 0; times -= 3) {
        FdSlot *m = &fds[mine];
        void *greedy = bx_door_greedy(atomic_load(&m->door), m->visitor, which, whole, times);
        for (int64_t fd = 0; greedy && fd <= hi; fd++) {
            FdSlot *s = &fds[fd];
            int64_t kept = RELAXED(s->kept[which]), v = RELAXED(s->until);
            if (kept <= most || v <= 0 || fd == mine || (s->visitor != greedy && s->network != greedy)) continue;
            if (times == 1 && RELAXED(s->pace)) continue;
            who = fd;
            most = kept;
            until = v;
        }
    }
    if (who < 0) return 0;
    FdSlot *s = &fds[who];
    // As in bx_http_enforce: while it's LATE_NOW, it can't be closed.
    if (!atomic_compare_exchange_strong(&s->until, &until, LATE_NOW)) return 1; // it just went on: look again
    if (atomic_load(&s->kept[which])) {
        atomic_store(&s->gives, 1);
        take_kept(s, which, 1); // now, so that nobody else takes it for this one
    }
    atomic_store(&s->until, LATE);
    socket_ready(who, 0);
    socket_ready(who, 1);
    return 1;
}

/*
  Who gives way when all places are taken.

  A download that goes on for days holds a place and hardly any memory, and somebody with
  a few addresses could take every place like that. So when they're all taken, and somebody
  waits at the door, one of these leaves:

    1. A connection that waits for its next request: the one that has for longest. It
       loses nothing. (One that hasn't asked anything yet: after five seconds.)
    2. The slowest that the server waits for: below 16 times `slowest` (8 KB a second) in
       ten seconds. The last ten, not all of them: else a fast beginning would pay for
       hours of standing still.
    3. One that began a moment ago, and moved less than that for five seconds. Else whoever hangs
       up every nine seconds and comes back would never be slow. (Not less: a client's
       system may speak of room again only after half a megabyte has left it, which is two
       or three seconds for an honest program that reads 200 KB in each.)

  Nobody leaves while there are places, or while nobody waits. A WebSocket or a live event
  that has nothing to say isn't slow: those have a share of the places (bx_http_streams).
*/
enum { LATELY = 10000, STILL = 5000 };

// 16 times what `slowest` asks for in a second: 8 KB. With `slowest` 0 it's nothing, so
// nobody is ever slow.
static int64_t place_least(FdSlot *s) { return at_least(RELAXED(s->patience) ? s->slowest : RELAXED(http_slowest), 16000); }

// Does the server wait for a request's body? Also before its first byte: nothing counts as
// kept by then. (Somebody who reads a WebSocket, or net.serve's own code, isn't that.)
static int body_waits(FdSlot *s) {
    return atomic_load(&s->waiter[0]) && (RELAXED(s->kept[0]) || !(RELAXED(s->patience) || RELAXED(s->rests) || RELAXED(s->streams)));
}

static void place_look(FdSlot *s, int64_t now) {
    int out = atomic_load(&s->waiter[1]) != NULL;
    if (!out && !body_waits(s)) { // it waits for us, or for nobody
        if (RELAXED(s->spot_at)) atomic_store(&s->spot_at, 0);
        return;
    }
    int64_t at = RELAXED(s->spot_at), has = RELAXED(s->came) + client_has(s - fds);
    // (Some KB aren't moving: macOS takes them now and then for a client that reads nothing.)
    if (!at || has - RELAXED(s->moved) >= place_least(s) * (STILL / 1000)) {
        atomic_store(&s->moved, has);
        atomic_store(&s->moved_at, now);
    }
    if (!at) {
        atomic_store(&s->lately, 0);
        atomic_store(&s->spot, has);
        atomic_store(&s->spot_at, now);
    } else if (now - at >= LATELY) {
        int64_t moved = has - RELAXED(s->spot);
        atomic_store(&s->lately, 1 + (moved > 0 ? moved * 1000 / (now - at) : 0));
        atomic_store(&s->spot, has);
        atomic_store(&s->spot_at, now);
    }
}

// The server of `door` has no place left: somebody gives way, when one waits at `listener`.
void bx_door_make_room(int64_t door, int64_t listener) {
    int64_t at_door = bx_fd_hold(listener);
    struct pollfd p = {.fd = (int)at_door, .events = POLLIN};
    int waits = at_door >= 0 && !bx_simnet_is(at_door) && poll(&p, 1, 0) > 0;
    bx_fd_let();
    if (!waits) return;
    int64_t hi = atomic_load(&fd_hi), now = bx_time_now_ms(), who = -1, until = 0, best = 0;
    int kind = 4;
    for (int64_t fd = 0; fd <= hi; fd++) {
        FdSlot *s = &fds[fd];
        int64_t v = RELAXED(s->until), key;
        if (v < 0 || RELAXED(s->door) != (void *)(uintptr_t)door) continue; // 0: its wait has no limit
        int k, rests = RELAXED(s->rests);
        if (rests) {
            key = now - RELAXED(s->rests_at);
            if (rests == 2 && key < 5000) continue;
            k = 1;
        } else if (!RELAXED(s->spot_at)) {
            continue;
        } else if (RELAXED(s->lately)) {
            if (RELAXED(s->lately) - 1 >= place_least(s)) continue;
            key = -RELAXED(s->lately);
            k = 2;
        } else {
            key = now - RELAXED(s->moved_at);
            if (key < STILL) continue;
            k = 3;
        }
        if (k > kind || (k == kind && key <= best)) continue;
        kind = k;
        best = key;
        who = fd;
        until = v;
    }
    if (who < 0) return;
    if (kind == 3) {
        // The looks are a second apart: it may have moved since the last one.
        place_look(&fds[who], now);
        if (!RELAXED(fds[who].spot_at) || now - RELAXED(fds[who].moved_at) < STILL) return;
    }
    // As in bx_http_enforce: while it's LATE_NOW, it can't be closed.
    if (!atomic_compare_exchange_strong(&fds[who].until, &until, LATE_NOW)) return; // it just went on
    // Without a limit, 0 also says that nobody waits: who went on meanwhile isn't late.
    if (!until && !atomic_load(&fds[who].rests) && !atomic_load(&fds[who].waiter[0]) && !atomic_load(&fds[who].waiter[1])) {
        atomic_store(&fds[who].until, 0);
        return;
    }
    if (kind > 1) atomic_store(&fds[who].gives, 1);
    atomic_store(&fds[who].until, LATE);
    socket_ready(who, 0);
    socket_ready(who, 1);
}

// The connection `h` becomes a WebSocket, or begins a streamed answer (`on` 1), or that
// answer is over (0). false: those have all the places they may (http.Limits.streams).
int bx_door_streams(void *door, int on); // doors.c
int64_t bx_http_streams(int64_t h, int64_t on) {
    int64_t fd = bx_fd_hold(h);
    void *door = fd >= 0 && fd < nfds ? atomic_load(&fds[fd].door) : NULL;
    int ok = 1;
    if (door && atomic_load(&fds[fd].streams) != (int)on && (ok = bx_door_streams(door, (int)on))) atomic_store(&fds[fd].streams, (int)on);
    bx_fd_let();
    return ok;
}

// A part of a streamed answer didn't go out, or only its beginning did. Nothing may come
// after it: the client would put the next part in its place, and have a file with a hole
// in it. false, for who asks whether it was sent.
int64_t bx_http_cut(int64_t h) {
    int64_t fd = bx_fd_hold(h);
    if (fd >= 0 && !bx_simnet_is(fd)) shutdown((int)fd, SHUT_RDWR);
    bx_fd_let();
    return 0;
}

// Did it have to give its room to somebody? Then there's no room for the rest.
int64_t bx_http_gives(int64_t h) {
    int64_t fd = bx_fd_of(h);
    return fd >= 0 && fd < nfds && atomic_load(&fds[fd].gives);
}

// `n` more bytes of a request's body came in on socket `h` (`which` 0), or an
// answer of `n` bytes waits for it (1); `whole` is what it will need in all, or
// below 0 what it needs so far, when nobody knows.
// false when there's no room for them (http.Limits.kept and unread, doors.c).
int64_t bx_http_hold(int64_t h, int64_t which, int64_t n, int64_t whole) {
    int64_t fd = bx_fd_of(h);
    void *door = fd >= 0 && fd < nfds ? atomic_load(&fds[fd].door) : NULL;
    if (!door) return 1; // a seeded test: its network has no strangers
    FdSlot *s = &fds[fd];
    if (atomic_load(&s->gives)) return 0;
    int ok = bx_door_keep(s->visitor, door, which, n);
    for (int i = 0; ok < 0 && i < 16 && give_way(fd, (int)which, whole); i++) ok = bx_door_keep(s->visitor, door, which, n);
    if (ok <= 0) return 0;
    if (!atomic_fetch_add(&s->kept[which], n) && which) pace_look(s, bx_time_now_ms()); // its time begins now
    if (!which) atomic_fetch_add_explicit(&s->came, n / 2, memory_order_relaxed);
    return 1;
}

// `n` of those bytes are used up, and the rest waits on.
void bx_http_hold_less(int64_t h, int64_t which, int64_t n) {
    int64_t fd = bx_fd_of(h);
    if (fd < 0 || fd >= nfds) return;
    FdSlot *s = &fds[fd];
    int64_t has = atomic_load(&s->kept[which]), part;
    do part = n < has ? n : has; // it may just have given its room away
    while (part && !atomic_compare_exchange_weak(&s->kept[which], &has, has - part));
    if (part) bx_door_drop(s->visitor, atomic_load(&s->door), which, part);
}

// Does `h` take `n` more bytes at once, without waiting for its client? (Linux counts
// what it needs around them as well, so only half of its room is sure.)
int64_t bx_net_takes(int64_t h, int64_t n) {
    int64_t fd = bx_fd_hold(h);
    int room = 0;
    socklen_t size = sizeof room;
    int64_t yes = fd < 0 || bx_simnet_is(fd) // closed: the write says so. In a seeded test nobody is slow
                  || (!getsockopt((int)fd, SOL_SOCKET, SO_SNDBUF, &room, &size) && unsent(fd) + n + n / 16 + 64 <= room / 2);
    bx_fd_let();
    return yes;
}

// The same for the body of an answer. One that the program keeps anyway, such
// as a page in a constant that every client gets, takes no memory of its own.
int64_t bx_http_hold_answer(int64_t h, const BxStr *body) {
    return body->h.rc == -1 || bx_http_hold(h, 1, body->len, body->len);
}

// That request, or that answer, is over: its share of `parts` goes (1: all).
void bx_http_drop(int64_t h, int64_t which, int64_t parts) {
    int64_t fd = bx_fd_of(h);
    if (fd >= 0 && fd < nfds) take_kept(&fds[fd], (int)which, parts);
}

void bx_fd_forget(int64_t fd) {
    if (fd < 0 || fd >= nfds) return;
    if (RELAXED(fds[fd].leads_to)) atomic_store(&fds[fd].leads_to, 0);
    if (atomic_load_explicit(&bx_ws_any, memory_order_relaxed)) bx_ws_forget(fd);
    atomic_store(&fds[fd].patience, 0);
    limit_end(&fds[fd]); // first: goes_on may be setting the others
    atomic_store(&fds[fd].take_by, 0);
    atomic_store(&fds[fd].greet_by, 0);
    for (int k = 0; k < 2; k++) take_kept(&fds[fd], k, 1);
    if (atomic_load(&fds[fd].gives)) atomic_store(&fds[fd].gives, 0);
    if (atomic_load(&fds[fd].rests)) atomic_store(&fds[fd].rests, 0);
    void *door = atomic_exchange(&fds[fd].door, NULL);
    if (door && atomic_exchange(&fds[fd].streams, 0)) bx_door_streams(door, 0);
    if (door) bx_door_left(door, fds[fd].visitor);
#ifdef __linux__
    if (PEEK(fds[fd].borrowed)) {
        epoll_ctl(gkq, EPOLL_CTL_DEL, (int)fd, NULL);
        epoll_ctl(uq, EPOLL_CTL_DEL, (int)fd, NULL);
    }
#endif
    for (int d = 0; d < 2; d++) {
        BxProc *q = atomic_exchange(&fds[fd].waiter[d], NULL);
        if (q) {
            add_io(-1);
            if (PEEK(fds[fd].quiet)) atomic_fetch_sub(&quiet_waits, 1);
            bx_wake(q);
        }
        BxProc **others;
        int n = extra_take(&fds[fd], d, &others);
        for (int i = 0; i < n; i++) {
            add_io(-1);
            if (PEEK(fds[fd].quiet)) atomic_fetch_sub(&quiet_waits, 1);
            bx_wake(others[i]);
        }
        free(others);
        atomic_store(&fds[fd].ready[d], 0);
    }
    atomic_store(&fds[fd].reg, 0);
    atomic_store(&fds[fd].closed, 0);
    SET(fds[fd].drained, 0);
    SET(fds[fd].pinned, 0);
    SET(fds[fd].owner, 0);
}

// ---------------------------------------------------------------- handles
//
// BinX code never holds a descriptor's number: it holds a handle, the
// number with a generation that changes each time the descriptor is opened
// and closed (as tls.c does for TLS sessions). So closing twice, or using a
// copy of a closed socket or file, finds nothing and fails cleanly, even
// after the system gave the same number to another socket or file. A
// number made up in BinX code (net.Conn(0)) finds nothing either.
// Simulated sockets (simnet.c, from 1 << 24) keep their numbers: they are
// never reused.

#define SIM_FD_FIRST ((int64_t)1 << 24)
#define HANDLE_FIRST ((int64_t)1 << 32)
static _Atomic uint32_t *fd_gens;
static int64_t ngens;
static pthread_once_t gens_once = PTHREAD_ONCE_INIT;

static void gens_init(void) {
    struct rlimit rl;
    ngens = getrlimit(RLIMIT_NOFILE, &rl) == 0 && rl.rlim_cur != RLIM_INFINITY ? (int64_t)rl.rlim_cur : 65536;
    if (ngens > (1 << 20)) ngens = 1 << 20;
    fd_gens = calloc((size_t)ngens, sizeof *fd_gens);
    if (!fd_gens) bx_fatal("out of memory");
}

// A new handle for `fd`, just opened. Negative numbers (errors) pass
// through; -1 (and `fd` closed) if it is beyond what the table holds.
int64_t bx_fd_handle(int64_t fd) {
    if (fd < 0 || fd >= SIM_FD_FIRST) return fd;
    pthread_once(&gens_once, gens_init);
    if (fd >= ngens) {
        bx_fd_forget(fd);
        close((int)fd);
        errno = EMFILE;
        return -1;
    }
    uint32_t g;
    do g = (atomic_fetch_add(&fd_gens[fd], 1) + 1) & 0x7fffffff;
    while (g == 0);
    return ((int64_t)g << 32) | fd;
}

// The descriptor behind `h`, or -1 if it was closed (or never was one).
int64_t bx_fd_of(int64_t h) {
    if (h < HANDLE_FIRST) return h >= SIM_FD_FIRST ? h : -1;
    int64_t fd = h & 0xffffffff;
    uint32_t g = (uint32_t)(h >> 32) & 0x7fffffff;
    pthread_once(&gens_once, gens_init);
    if (fd >= ngens) return -1;
    return (atomic_load(&fd_gens[fd]) & 0x7fffffff) == g ? fd : -1;
}

/*
  Between "is it open?" and the system call that uses it, another process may
  close the socket, and the system may give its number to a new one: the call
  would read what was meant for somebody else. So a worker first says which one
  it's about to use, and then looks whether it's open. Who closes makes the
  handle find nothing, and then waits until no worker uses the number: one of
  the two always sees the other. These calls never wait for the network, so
  that takes a moment.
*/

// The descriptor behind `h`, which stays this one until bx_fd_let; -1 when it's
// closed. One at a time, and without switching to another process.
int64_t bx_fd_hold(int64_t h) {
    int64_t fd = bx_fd_of(h);
    BxWorker *w = bx_tls_worker;
    if (fd < 0 || fd >= SIM_FD_FIRST || !w) return fd;
    atomic_store(&w->holds, fd + 1);
    if (bx_fd_of(h) == fd) return fd;
    bx_fd_let();
    return -1;
}

void bx_fd_let(void) {
    if (bx_tls_worker) atomic_store_explicit(&bx_tls_worker->holds, 0, memory_order_release);
}

// Whose handle finds nothing any more: comes back when no other worker uses it.
void bx_fd_unused(int64_t fd) {
    for (int i = 0; i < nworkers; i++) {
        BxWorker *w = &workers[i];
        for (int turns = 0; w != bx_tls_worker && atomic_load(&w->holds) == fd + 1; turns++) {
            if (turns < 100) bx_cpu_relax();
            else sched_yield();
        }
    }
}

// For closing: the descriptor behind `h`, and `h` no longer finds it; -1
// if it was closed already. Of two closing at once, one gets it.
int64_t bx_fd_take(int64_t h) {
    not_alone(bx_fd_of(h));
    if (h < HANDLE_FIRST) return h >= SIM_FD_FIRST ? h : -1;
    int64_t fd = h & 0xffffffff;
    uint32_t g = (uint32_t)(h >> 32) & 0x7fffffff;
    pthread_once(&gens_once, gens_init);
    if (fd >= ngens) return -1;
    uint32_t cur = atomic_load(&fd_gens[fd]);
    while ((cur & 0x7fffffff) == g)
        if (atomic_compare_exchange_weak(&fd_gens[fd], &cur, cur + 1)) return fd;
    return -1;
}

// The runtime closes `fd` itself (a crashed process's sockets and files):
// every handle to it stops finding it.
void bx_fd_retire(int64_t fd) {
    if (fd < 0 || fd >= SIM_FD_FIRST) return;
    not_alone(fd);
    pthread_once(&gens_once, gens_init);
    if (fd < ngens) atomic_fetch_add(&fd_gens[fd], 1);
}

// Reading a socket without a wasted read() call (as tokio does). A read that
// returns less than it asked for emptied the socket, so the next read waits
// for a readiness event first instead of trying and getting EAGAIN.
// Returns 1 if the caller must park (bx_fd_wait registered it) instead.
int64_t bx_fd_before_read(int64_t fd) {
    if (fd < 0 || fd >= nfds) return 0;
    FdSlot *s = &fds[fd];
    SET(s->owner, bx_proc_now_serial());
    if (PEEK(s->drained)) {
        SET(s->drained, 0);
        if (!atomic_load(&s->closed) && bx_fd_wait(fd, 0)) return 1;
    }
    // Events from now on mean data that this read may not see.
    atomic_store(&s->ready[0], 0);
    return 0;
}

void bx_fd_after_read(int64_t fd, int64_t drained) {
    if (fd >= 0 && fd < nfds) SET(fds[fd].drained, (int)drained);
}

// The current process found `fd` not ready (`dir` 0 = read, 1 = write).
// Returns 1 if it must park (bx_io_wait_needed() then says so), 0 if the
// socket became ready meanwhile and it should simply try again.
static void io_limit_arm(BxProc *p, int64_t fd, int64_t dir);

// `bit` of `reg`: the queue and the direction. 0: the socket was closed
// meanwhile, and there's nothing to wait for: try again now, and find that.
static inline int watch_in(int q, FdSlot *s, int64_t fd, int bit) {
    int old = atomic_fetch_or(&s->reg, bit);
    if (old & bit) return 1;
    int dir = (bit & 10) != 0, shift = bit > 3 ? URGENT_BITS : 0;
    if (q_watch(q, (int)fd, dir, (old | bit) >> shift & 3) == 0) return 1;
    atomic_fetch_and(&s->reg, ~bit);
    return 0;
}

// tests/udp.rs builds the runtime with this, to make a moment that is almost
// never hit last long enough to be hit every time. Nothing in a real build.
#ifdef BX_STRETCH_WAITS
static void stretch(int64_t ns) { // busy, not asleep: a sleep gives the core away, and changes who comes when
    struct timespec t;
    clock_gettime(CLOCK_MONOTONIC, &t);
    int64_t until = t.tv_sec * 1000000000LL + t.tv_nsec + ns, now = 0;
    while (now < until) {
        clock_gettime(CLOCK_MONOTONIC, &t);
        now = t.tv_sec * 1000000000LL + t.tv_nsec;
    }
}
#else
#define stretch(ns) ((void)0)
#endif

static void remember_wait(BxProc *p, int64_t fd, int64_t dir);
int64_t bx_fd_wait(int64_t fd, int64_t dir) {
    if (fd < 0 || fd >= nfds) { // not in the table: one-shot wait
        bx_io_register((int)fd, (int)dir);
        return 1;
    }
    FdSlot *s = &fds[fd];
    BxProc *p = bx_current();
    int bit = 1 << dir;
    if (__builtin_expect(RELAXED(s->patience) != 0, 0)) patience_begin(s, p, dir); // before anybody can see it waiting
    if (RELAXED(s->leads_to)) atomic_store_explicit(&s->asked, bx_time_now_ms(), memory_order_relaxed);
    if (__builtin_expect(p->prio == PRIO_HIGH, 0) && lookout_on() && !watch_in(uq, s, fd, bit << URGENT_BITS)) return 0;
    if (!watch_in(gkq, s, fd, bit)) return 0;
    add_io(1);
    if (PEEK(s->quiet)) atomic_fetch_add(&quiet_waits, 1);
    BxProc *none = NULL;
    if (atomic_compare_exchange_strong(&s->waiter[dir], &none, p)) {
        stretch(500); // something comes in just now...
        if (atomic_exchange(&s->ready[dir], 0)) {
            stretch(200000); // ...and somebody else begins to wait
            // Only itself: an event may have taken it out, and another process
            // may stand here by now, whom nobody would wake again.
            BxProc *me = p;
            if (atomic_compare_exchange_strong(&s->waiter[dir], &me, NULL)) { // took it back: retry now
                add_io(-1);
                if (PEEK(s->quiet)) atomic_fetch_sub(&quiet_waits, 1);
                return 0;
            }
            // An event already took it out and is waking it: park as normal.
        }
    } else if (none != p) {
        // Another process waits already (several acceptors on a
        // listener): join the extra list, which an event empties too.
        extra_lock(s);
        FdExtra *e = &s->extra[dir];
        if (e->n == e->cap) {
            e->cap = e->cap ? e->cap * 2 : 4;
            e->procs = realloc(e->procs, (size_t)e->cap * sizeof *e->procs);
        }
        e->procs[e->n++] = p;
        extra_unlock(s);
        if (atomic_exchange(&s->ready[dir], 0) && extra_remove(s, dir, p)) {
            add_io(-1);
            if (PEEK(s->quiet)) atomic_fetch_sub(&quiet_waits, 1);
            return 0;
        }
    }
    p->io_wait = 1;
    SET(p->waiting_on, 2);
    if (p->crefs) {
        io_limit_arm(p, fd, dir);
        remember_wait(p, fd, dir);
    }
    return 1;
}

static void socket_closed(int64_t fd) {
    if (fd >= 0 && fd < nfds) atomic_store(&fds[fd].closed, 1);
}

static int socket_ready(int64_t fd, int dir) {
    if (fd < 0 || fd >= nfds) return 0;
    FdSlot *s = &fds[fd];
    atomic_store(&s->ready[dir], 1); // first: a waiter arriving now sees it
    int woke = 0;
    BxProc *q = atomic_exchange(&s->waiter[dir], NULL);
    if (q) {
        add_io(-1);
        if (PEEK(s->quiet)) atomic_fetch_sub(&quiet_waits, 1);
        bx_wake(q);
        woke++;
    }
    // The others too: each tries again, and those that find nothing wait
    // again.
    BxProc **others;
    int n = extra_take(s, dir, &others);
    for (int i = 0; i < n; i++) {
        add_io(-1);
        if (PEEK(s->quiet)) atomic_fetch_sub(&quiet_waits, 1);
        bx_wake(others[i]);
        woke++;
    }
    free(others);
    return woke;
}

/*
  Messages (udp.c). Several processes may receive from one socket, and then
  whoever takes a message must say that more may be there, as bx_fd_more
  explains. A lone receiver needn't: it comes back by itself, and saying so
  would cost it one more try after every message.
*/
void bx_fd_messages(int64_t fd, int ipv4) {
    if (fd < 0 || fd >= nfds) return;
    atomic_store(&fds[fd].receiver, 0);
    atomic_store(&fds[fd].several, 0);
    SET(fds[fd].ipv4, ipv4);
}

int bx_fd_ipv4(int64_t fd) { return fd >= 0 && fd < nfds && PEEK(fds[fd].ipv4); }

// The running process is about to receive from `fd`. (Before it tries: so
// one that takes a message after this one found none knows about it.)
void bx_fd_receiving(int64_t fd) {
    if (fd < 0 || fd >= nfds) return;
    atomic_store(&fds[fd].ready[0], 0); // events from now on: see bx_fd_before_read
    uint64_t me = bx_proc_now_serial();
    if (atomic_load_explicit(&fds[fd].receiver, memory_order_relaxed) == me) return;
    uint64_t was = atomic_exchange(&fds[fd].receiver, me);
    if (was) atomic_store(&fds[fd].several, 1);
}

// It took a message.
void bx_fd_received(int64_t fd) {
    if (fd < 0 || fd >= nfds || atomic_load(&fds[fd].several)) bx_fd_more(fd);
}

// A process registered to wait on `fd`, then found its handle closed
// meanwhile (by another process, between its try and its wait): the close
// woke whoever waited then, but not it. Waking everyone waiting on `fd` now
// covers it; each retries and finds what it needs (its handle closed, or,
// if the number was reused, no data yet: it waits again).
void bx_fd_kick(int64_t fd) {
    socket_ready(fd, 0);
    socket_ready(fd, 1);
}

/*
  A process took one connection from listener `fd`: there may be more.
  Linux reports a listener ready once for connections that arrive
  together (epoll's edge mode), and that report is one flag here: if two
  acceptors were both between "nothing to accept" and parking, the first
  took the flag and one connection, and the second parked with the other
  still queued, forever. So, as epoll's rule says (after a report, accept
  until there's nothing left), each success marks the listener ready again
  and wakes whoever waits: they try, and those that find nothing wait
  again. A lone acceptor pays one empty accept() at the end of a burst.
*/
void bx_fd_more(int64_t fd) {
    socket_ready(fd, 0);
}

// Tells a listening socket to stop: accept() now gives -1, and a process
// waiting in it wakes up to see that.
void bx_fd_stop(int64_t fd) {
    if (bx_simnet_is(fd)) return bx_simnet_stop(fd);
    if (fd < 0 || fd >= nfds) return;
    atomic_store(&fds[fd].stopped, 1);
    socket_ready(fd, 0);
}

int64_t bx_fd_stopped(int64_t fd) {
    if (bx_simnet_is(fd)) return bx_simnet_stopped(fd);
    return fd >= 0 && fd < nfds && atomic_load(&fds[fd].stopped);
}

/*
  A program that stands still: no process had a turn for STILL_AFTER_MS, and
  every worker sleeps. Then the naps, which are only there
  to look again, get far longer, and so does the monitor's: eight workers
  that nap as usual wake 150 times a second, 0.4% of a core for a program
  that does nothing, and a laptop or a small device feels it.

  Events, timers and other workers wake a sleeper as ever. The worker that
  finds something to run first ends it (`stir`): the monitor wakes, and
  wakes the others, which go back to their usual naps. Unless all sleep
  again a moment later: a timer that rings once a second needs one worker for
  a moment, and not all of them for half the time.

  Nothing may fall between the two. The monitor says `still` and then looks
  at the workers once more; a worker is awake first and then looks at
  `still`. One that goes to sleep says so, and then looks at `still` and at
  the queues.
*/
static const struct timespec NO_WAIT = {0, 0};
static const struct timespec IDLE_WAIT = {0, 10000000}; // 10 ms: recheck for stealable work
static _Atomic int still; // 0: no. 1: yes. 2: for a while already
static int monitor_q, monitor_wake;
#define STILL_AFTER_MS 250 // the third look, usually
// In step they would see each other awake, and take it for work.
// And once nothing happened for a whole look of the monitor, minutes long: a
// program that waits all day then costs nothing that can be measured.
static const struct timespec STILL_WAIT[] = {{2, 0}, {120, 0}};         // the poller's
static const struct timespec STILL_NAP[] = {{5, 300000000}, {290, 0}};  // the other workers'
static const struct timespec STILL_LOOK[] = {{7, 700000000}, {410, 0}}; // the monitor's

static void stir(void) {
    if (__builtin_expect(atomic_load(&still), 0) && atomic_exchange(&still, 0)) q_wake(monitor_q, monitor_wake);
}

// Said to sleep already: for how long? `naps` for a program that stands still, or `usual`.
static const struct timespec *nap_of(const struct timespec naps[2], const struct timespec *usual) {
    int s = atomic_load(&still);
    if (!s) return usual;
    atomic_thread_fence(memory_order_seq_cst);
    return any_queued() ? usual : &naps[s - 1];
}

// Collects ready I/O and timer events from the shared kqueue and wakes
// their processes onto this worker's queue. Only one worker polls at a time;
// returns -1 if another one is polling. `timeout` NULL blocks.
static int poll_io(BxWorker *w, const struct timespec *timeout) {
    int expect = 0;
    if (!atomic_compare_exchange_strong(&poll_role, &expect, 1)) return -1;
    int blocking = timeout == NULL || timeout->tv_sec || timeout->tv_nsec;
    if (blocking) atomic_store(&w->sleeping, POLLING);
    if (timeout == &IDLE_WAIT) timeout = nap_of(STILL_WAIT, timeout);
    QEvent evs[1024];
    int n = q_wait(gkq, evs, 1024, timeout);
    if (blocking) roused = atomic_exchange(&w->sleeping, AWAKE) == AWAKE;
    atomic_store(&poll_role, 0); // another worker can poll while these are handled
    if (__builtin_expect(lookout_on(), 0)) atomic_store_explicit(&looked_at, ticks(), memory_order_relaxed);
    return q_handle(gkq, evs, n);
}

// Called by an idle worker: is every process stuck on a channel for good?
static void loops_when_idle(void); // below, with channels

// Every worker sleeps, nothing is queued, no socket or timer is waited for,
// and yet `ready` processes should be running: the scheduler lost them. It
// must never happen, and if it does it's BinX's fault, so the program says so
// (once) instead of only standing still. Two seconds without a single turn:
// the counts can be off for a moment, while a process is on its way.
static void lost_processes(int64_t ready) {
    static _Atomic uint64_t seen;
    static _Atomic int64_t since;
    static _Atomic int told;
    uint64_t turns = 1;
    for (int i = 0; i < nworkers; i++) turns += atomic_load_explicit(&workers[i].turns, memory_order_relaxed);
    int64_t now = bx_time_now_ms();
    if (atomic_exchange(&seen, turns) != turns) {
        atomic_store(&since, now);
        return;
    }
    if (now - atomic_load(&since) < 2000 || atomic_exchange(&told, 1)) return;
    fflush(stdout);
    fprintf(stderr,
            "warning: this program stands still: %lld process%s ready to run, but BinX doesn't run %s. That's a bug in "
            "BinX, not in your program: please report it (`binx report`)\n",
            (long long)ready, ready == 1 ? " is" : "es are", ready == 1 ? "it" : "them");
}

static void check_deadlock(void) {
    for (int round = 0; round < 2; round++) {
        int64_t act = 0, io = 0;
        for (int i = 0; i < nworkers; i++) {
            if (atomic_load(&workers[i].sleeping) == AWAKE && &workers[i] != bx_tls_worker) return;
            act += atomic_load(&workers[i].n_active);
            io += atomic_load(&workers[i].n_io);
        }
        if (io != 0 || any_queued()) return;
        if (act != 0) return lost_processes(act);
        // Looks stuck: confirm once more a moment later (counts may be mid-update).
        struct timespec ts = {0, 2000000};
        nanosleep(&ts, NULL);
    }
    deadlock();
}

// One idle worker rechecks that often: the one that listens to the network.
// The others, asleep until they're woken, do it less and less: 20, 40, 80,
// then 160 ms. (Eight that wake a hundred times a second each disturb the
// one that works, and cost a small server time while it does nothing.)
#define IDLE_DOUBLES 4
static __thread int idle_naps;
static struct timespec idle_nap(void) {
    if (idle_naps < IDLE_DOUBLES) idle_naps++;
    struct timespec t = {0, IDLE_WAIT.tv_nsec << idle_naps};
    return t;
}

// Found work after searching: if this was the last searching worker and more
// work is waiting, wake another one to search (as Go does).
static BxProc *found(BxProc *p) {
    if (atomic_fetch_sub(&spinning, 1) == 1 && backlog()) wake_idle();
    return p;
}

// Searching for work: one pass over the queues and this worker's events,
// then sleep. Spinning longer only burned CPU that busy threads needed.
//
// Except when every other worker sleeps: then no one needs it, and what
// comes next is often the answer to what was just sent, a few microseconds
// away: sooner than a thread falls asleep and wakes.
//
// It has to pay off, though: when what comes takes longer than that, looking
// for it is time lost, and a thread that sleeps at once leaves its core to
// whoever makes the answer. So each worker counts how often it found
// something, and when it rarely does, it sleeps at once, and tries again now
// and then.
static const int spin_rounds = 10;
#define SPIN_LUCK 16    // the most it counts
#define SPIN_RETRY 256  // sleeps without looking, before it tries again
static __thread int spin_luck = SPIN_LUCK / 2, spin_skipped;

static int spin_pays(void) {
    if (spin_luck > 0) return 1;
    if (++spin_skipped < SPIN_RETRY) return 0;
    spin_skipped = 0;
    return 1;
}
static const int max_spinners = -1;

static int all_others_sleep(const BxWorker *w) {
    for (int i = 0; i < nworkers; i++)
        if (&workers[i] != w && atomic_load_explicit(&workers[i].sleeping, memory_order_relaxed) == AWAKE) return 0;
    return 1;
}

// While others work, one idle worker looks now and then for processes that
// wait behind a long turn, and takes them. A queue that moves is left alone:
// its worker keeps up, and taking from it would only move work around.
// Returns a process to run, or NULL when there's nothing to watch (every
// other worker has slept for WATCH_ON_US, or one watches already) or this
// worker has something else to do (`roused`, or its own queue). It stays
// that long after the others stop so that a server between two requests
// keeps its watcher, instead of waking one for each.
//
// It listens to the network only while a worker is in a long turn. One that
// takes short turns listens by itself, and what comes in is mostly for the
// process it just ran (a database's answer): were the watcher to get it
// first, that process would move to another core, asleep, at every query.
static BxProc *watch(BxWorker *w) {
    roused = 0;
    if (all_others_sleep(w)) return NULL;
    int expect = 0;
    if (!atomic_compare_exchange_strong(&watching, &expect, 1)) return NULL;
    BxProc *p = NULL;
    int64_t us = WATCH_US, quiet = 0;
    int long_turn = 0, calm = 0;
    do {
        int waits = 0;
        for (int i = 0; i < nworkers; i++) {
            watch_seen[i] = atomic_load_explicit(&workers[i].turns, memory_order_relaxed);
            waits |= has_queued(&workers[i]);
        }
        // Nothing waits anywhere: look less often.
        int64_t most = calm > WATCH_CALM ? WATCH_CALM_US : WATCH_MAX_US;
        us = waits || long_turn ? WATCH_US : us * 2 < most ? us * 2 : most;
        calm = waits || long_turn ? 0 : calm + 1;
        struct timespec nap = {0, us * 1000};
        if (!long_turn || poll_io(w, &nap) < 0) {
            atomic_store(&w->sleeping, SLEEPING);
            if (!has_queued(w)) q_sleep(w->kq, &nap);
            roused = atomic_exchange(&w->sleeping, AWAKE) == AWAKE;
        }
        if (roused || has_queued(w)) break;
        long_turn = 0;
        for (int i = 0; i < nworkers; i++) {
            const BxWorker *v = &workers[i];
            long_turn |= v != w && atomic_load_explicit(&v->sleeping, memory_order_relaxed) == AWAKE &&
                         atomic_load_explicit(&v->turns, memory_order_relaxed) == watch_seen[i];
        }
        for (int i = 0; i < nworkers && !p; i++) {
            BxWorker *v = &workers[i];
            if (v != w && has_queued(v) && atomic_load_explicit(&v->turns, memory_order_relaxed) == watch_seen[i])
                p = steal(w, v);
        }
        quiet = all_others_sleep(w) ? quiet + us : 0;
    } while (!p && quiet < WATCH_ON_US);
    atomic_store(&watching, 0);
    if (p && any_queued()) wake_idle(); // more waits: another one watches, or takes it
    return p;
}

// Seeded runs, every process waiting: returns 1 if some woke. With a
// process waiting on a real socket, real time passes (the virtual clock
// moving with it), so a time limit can't run out before the network had
// its chance; otherwise the clock jumps to the next timer or deadline.
// Waiting for a signal (a quiet descriptor) isn't waiting on the network:
// http.serve's shutdown watcher waits for one all the time, and a seeded
// test of a web server must still jump over a 30-second stall at once.
static int sim_idle(BxWorker *w) {
    if (poll_io(w, &NO_WAIT) > 0) return 1;
    int64_t sockets = atomic_load(&w->n_io) - sim_ntimers - sim_deadlines() - sim_net_waits -
                      atomic_load(&quiet_waits);
    if (sockets <= 0) {
        if (sim_fire(-1) > 0) return 1;
        if (sim_net_waits && !sim_ntimers && !sim_deadlines() && sockets == 0) {
            fflush(stdout);
            fprintf(stderr, "panic: deadlock: every process is waiting on a simulated connection, and nothing can "
                            "wake them\n");
            bx_exit_panic();
        }
        return 0;
    }
    struct timespec t0, t1;
    clock_gettime(CLOCK_MONOTONIC, &t0);
    int woke = poll_io(w, &IDLE_WAIT);
    clock_gettime(CLOCK_MONOTONIC, &t1);
    sim_ns += (t1.tv_sec - t0.tv_sec) * 1000000000 + (t1.tv_nsec - t0.tv_nsec);
    return woke > 0 || sim_fire(sim_now) > 0 || 1;
}

// A worker whose turns are mostly spent in line for a channel's lock only
// makes that line longer: a crowd on one channel is served faster by two or
// three cores than by eight. So once its own queue is empty it rests a
// moment, instead of taking more of the same work. (A million processes that
// answer on one channel: 0.33 s instead of 0.48, on 8 cores. From 100 us to
// 1 ms, and from a third to a fifth of the time, it's all about the same.)
#define REST_US 500
#define REST_PART 3 // in line for a third of its time, or more
static BxProc *rest(BxWorker *w) {
    if (w->line_len * REST_PART < w->turn_len || w->line_len < 1 || sim_on) return NULL;
    w->line_len /= 2; // forgotten in a few rests
    struct timespec nap = {0, REST_US * 1000};
    atomic_store(&w->sleeping, SLEEPING);
    if (!has_queued(w)) q_sleep(w->kq, &nap);
    atomic_store(&w->sleeping, AWAKE);
    return dequeue(w);
}

#ifdef __linux__
static int64_t now_us(void) {
    struct timespec t;
    clock_gettime(CLOCK_MONOTONIC, &t);
    return (int64_t)t.tv_sec * 1000000 + t.tv_nsec / 1000;
}

// Waits for the network when there's nothing else to do anywhere: sleeps at
// once, because what comes next is often the answer of a program on this
// machine (a database), which Linux likes to run on this very core.
//
// Sometimes it runs it on another one. Then both cores sleep in every
// question, and waking them costs more than the answer: a row from MySQL
// took 50 us instead of 17, for as long as the two stayed apart. It shows:
// the sleep takes longer than a core needs to change programs, and still
// ends soon. From then on this thread offers its core to whoever wants it,
// and looks, for a moment, before it sleeps: a neighbour's program runs at
// once, and an answer from elsewhere finds it awake. Now and then it sleeps
// at once again, to see whether that's still needed.
#define APART_US 20   // a sleep this long was on two cores
#define SOON_US 100   // and one longer than this isn't worth staying awake for
#define TIMED 32      // one sleep of so many is measured (the clock isn't free)
#define OFFER_US 70   // how long it looks before it sleeps
#define OFFER_WAITS 100 // how many times, before it sleeps at once again
static int wait_alone(BxWorker *w) {
    static __thread int offers, sleeps;
    if (offers > 0) {
        if (--offers == 0) sleeps = 0; // measure the next one
        int64_t start = now_us();
        do {
            for (int i = 0; i < 16; i++) {
                sched_yield();
                int woke = poll_io(w, &NO_WAIT);
                if (woke != 0 || any_queued()) return woke;
            }
        } while (now_us() - start < OFFER_US);
        offers = 0; // the answers take longer now
        return poll_io(w, &IDLE_WAIT);
    }
    if (sleeps++ % TIMED != 0) return poll_io(w, &IDLE_WAIT);
    int64_t start = now_us();
    int woke = poll_io(w, &IDLE_WAIT);
    int64_t us = now_us() - start;
    if (woke > 0 && us >= APART_US && us < SOON_US) offers = OFFER_WAITS;
    return woke;
}
#endif

static _Atomic int64_t dead_waiting; // how many processes have big values to free
static int dead_slice(void);

// Nothing to run anywhere: frees what waits, a slice at a time.
static inline void dead_help(BxWorker *w) {
    while (__builtin_expect(atomic_load_explicit(&dead_waiting, memory_order_relaxed) != 0, 0) && !any_queued()) {
        if (!dead_slice()) return;
        poll_io(w, &NO_WAIT);
    }
}

static BxProc *look_for_work(BxWorker *w);
static BxProc *find_work(BxWorker *w) {
    if (sim_on) {
        // What's due is looked for each time the clock shows another
        // millisecond, whoever moved it: this turn, or a process that
        // computed for a whole slice (sim_tick).
        static int64_t looked;
        sim_ns += 1000;
        if (sim_now != looked) {
            looked = sim_now;
            sim_fire(sim_now);
        }
    }
    BxProc *p = dequeue(w);
    if (p) return p;
    p = look_for_work(w);
    stir();
    return p;
}

// Its own queue is empty: takes from the others, listens, sleeps.
static BxProc *look_for_work(BxWorker *w) {
    BxProc *p = rest(w);
    if (p) return p;
#ifdef __linux__
    // Nothing to run anywhere, and what comes next comes from outside: sleep
    // at once. Often it's an answer from a program on this computer (a
    // database), which Linux likes to run on this very core: every look
    // around first is time it waits for it, or has to go to a core that
    // sleeps. A database's row takes 12.4 us instead of 12.8. (macOS places
    // it elsewhere, and there looking around first is what pays: a web
    // server with one visitor gives 7% more answers.)
    if (!sim_on && !any_queued() && all_others_sleep(w)) {
        int woke = wait_alone(w);
        if (woke > 0 && (p = dequeue(w))) {
            idle_naps = 0;
            if (worth_sharing(w, woke)) wake_idle();
            return p;
        }
    }
#endif
    // At most half the workers search at once; the rest go to sleep at once.
    int max_spin = max_spinners >= 0 ? max_spinners : (nworkers / 2 > 0 ? nworkers / 2 : 1);
    int spins = 0;
    if (atomic_fetch_add(&spinning, 1) >= max_spin) spins = 1 << 30;
    int looks = -1; // not known yet: is it worth looking again and again?
    for (;; spins++) {
        dead_help(w);
        // Ready I/O first: its processes run right here.
        if (poll_io(w, &NO_WAIT) > 0) p = dequeue(w);
        if (!p) p = dequeue(w);
        for (int i = 1; i < nworkers && !p; i++) p = steal(w, &workers[(w->id + i) % nworkers]);
        if (p) {
            idle_naps = 0;
            if (looks == 1 && spin_luck < SPIN_LUCK) spin_luck++;
            return found(p);
        }
        if (spins < spin_rounds && !sim_on && looks != 0 && all_others_sleep(w)) {
            if (looks < 0) looks = spin_pays();
            if (looks) {
                for (int k = 0; k < 64; k++) bx_cpu_relax();
                continue;
            }
        }
        if (looks == 1 && spin_luck > 0) spin_luck--;
        looks = -1;
        spins = 0;
        atomic_fetch_sub(&spinning, 1);

        // Out of work: become the poller and block in the shared kqueue, or,
        // if another worker is the poller, sleep in this worker's own
        // kqueue, until an event, a wake-up from another worker, or the
        // idle timeout.
        int woke = 0;
        if (!sim_on && nworkers > 1) {
            p = watch(w);
            if (p) return p;
            if (roused || has_queued(w)) {
                atomic_fetch_add(&spinning, 1);
                continue;
            }
        }
        if (sim_on && !any_queued() && sim_idle(w)) {
            atomic_fetch_add(&spinning, 1);
            continue;
        }
        if (!any_queued()) {
            woke = poll_io(w, &IDLE_WAIT);
            if (woke < 0) {
                atomic_store(&w->sleeping, SLEEPING);
                struct timespec nap = idle_nap();
                if (!any_queued()) q_sleep(w->kq, nap_of(STILL_NAP, &nap));
                atomic_store(&w->sleeping, AWAKE);
                woke = 0;
            }
            if (woke == 0 && !has_queued(w)) {
                if (!sim_on) loops_when_idle();
                atomic_store(&w->sleeping, SLEEPING);
                check_deadlock();
                atomic_store(&w->sleeping, AWAKE);
            }
        }
        if (worth_sharing(w, woke)) wake_idle(); // several processes woke: share them
        atomic_fetch_add(&spinning, 1);
    }
}

// Guards a Process handle's `proc` (process.stop against the process ending).
static bx_lock_t stop_lock;

typedef struct BxCRefs {
    void **v;
    int64_t n, cap;
    // `let p = spawn f()`: the channel closed when this process ends (its
    // Process handle, which also gets why it crashed), or NULL. Kept here,
    // not in BxProc, so processes without a handle stay as small as before.
    void *done;
    // process.stop: asked to stop (read by the process itself at its next
    // function call, loop turn or wait), and why (a BxStr, or NULL).
    _Atomic int stop;
    void *stop_reason;
    // A wait with a time limit (bx_chan_recv_within). t_armed: 0 = none,
    // 1 = waiting, 2 = the time ran out (the timer woke it). Whoever moves
    // it from 1 wakes the process, so it's woken once. t_index: its place in
    // the deadline heap, or -1.
    _Atomic int t_armed;
    int t_active;
    int selecting; // it's among the waiters of a `select`'s channels (bx_select)
    int64_t t_index, t_at;
    // A socket wait with a time limit: its descriptor and direction (the
    // timer takes the process out of its slot, so only one side wakes it),
    // or -1.
    int64_t t_fd, t_dir;
    // The last socket wait: descriptor * 2 + direction, or -1. process.stop
    // takes the process off that socket (stop_wait).
    _Atomic int64_t s_wait;
    // Why the last file or system call failed (runtime/fs.c), or NULL.
    void *err;
    int64_t err_kind; // see bx_err_kind // a BxStr
    // process.limit_memory: at most this many bytes (0: no limit), and
    // whether it went over (it's being stopped).
    int64_t mem_limit;
    int64_t leaves;       // what it held when its group asked it to stop (under the group's lock)
    _Atomic int mem_over; // 1: over its own limit; 2: stopped for its group's
    // process.share_memory: the group whose shared limit it counts toward
    // (NULL: binx.json's, if any; see group_of).
    struct BxMemGroup *group;
    // process.share_cores: the group it runs in, and the one it was started
    // in, which it can't leave (NULL: none).
    struct BxCores *cores, *cores_from;
    // process.put: its values (a List[String]: key, value, key, value...),
    // copied to every process it starts. NULL: none.
    void *locals;
    // What it let go of that isn't freed yet (bx_free_later). NULL: never any.
    struct BxDead *dead;
    // The connections that are its own while it lives (bx_fd_pin).
    int64_t *pins, npins, pincap;
} BxCRefs;

static inline void *proc_done(BxProc *p) { return p->crefs ? p->crefs->done : NULL; }
static inline int stop_asked(const BxProc *p) {
    return p->crefs && atomic_load_explicit(&p->crefs->stop, memory_order_relaxed);
}
// Whether the process that runs here was asked to stop. For C that works for long on its
// behalf (a SQLite query), and would otherwise hear of it only at its end.
int bx_stop_asked(void) {
    BxProc *p = bx_current();
    return p && stop_asked(p);
}
// Stops the current process (asked by process.stop): a crash that bx_crash
// reports quietly, as "stopped".
static _Noreturn void stop_now(void) {
    bx_panic_msg("stopped");
    __builtin_unreachable();
}

// ---------------------------------------------------------------- park / wake

void bx_wake(BxProc *p) {
    for (;;) {
        uint8_t s = atomic_load(&p->state);
        if (s == ST_WAITING || s == ST_CHAN_WAIT) {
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

// Processes to wake together (a channel closed under a crowd): they are
// queued in batches. wake_later() each, then wake_rest().
#define WAKE_BATCH 256
typedef struct {
    BxProc *first, *last;
    int64_t n;
} WakeBatch;

static void wake_rest(WakeBatch *b) {
    if (!b->n) return;
    add_active(b->n);
    push_many(b->first, b->last, b->n);
    b->n = 0;
}

static void wake_later(WakeBatch *b, BxProc *p) {
    uint8_t s = ST_CHAN_WAIT;
    if (p->prio != PRIO_NORMAL || !atomic_compare_exchange_strong(&p->state, &s, ST_RUNNING)) {
        bx_wake(p); // urgent, or still on its way to parking
        return;
    }
    // From here on it's ours alone, until it's queued.
    if (b->n) b->last->next = p;
    else b->first = p;
    b->last = p;
    if (++b->n == WAKE_BATCH) wake_rest(b);
}

static void commit_park(BxProc *p) {
    // The process has parked: any wait it registered was for this park. A
    // flag left set (a runtime call returned "wait", and its caller parked
    // without asking bx_io_wait_needed()) would make its next read or
    // write park again with nothing to wake it. p isn't running here, and
    // nothing can resume it before the state below changes.
    p->io_wait = 0;
    // Once the exchange below succeeds, the process can be woken, run on
    // another worker, end and be freed: nothing of it is read after.
    //
    // process.stop and parking on a channel race; one of them always sees
    // the other (all sequentially consistent): this side writes chan_wait
    // (before switching here), then reads the stop flag; stop_locked
    // writes the flag, then reads the state and chan_wait. So either the
    // stop is seen here (and the process doesn't park), or stop_locked
    // sees the process parked or about to park, and wakes it.
    int on_chan = __atomic_load_n(&p->chan_wait, __ATOMIC_SEQ_CST);
    int stopped = on_chan && p->crefs && atomic_load(&p->crefs->stop);
    uint8_t s = ST_RUNNING;
    if (!stopped && atomic_compare_exchange_strong(&p->state, &s, on_chan ? ST_CHAN_WAIT : ST_WAITING)) {
        add_active(-1);
    } else { // woken before it finished parking, or asked to stop: keep running
        atomic_store(&p->state, ST_RUNNING);
        enqueue(p);
    }
}

// For simnet.c: the seed's random numbers, the virtual clock, waiting on a
// simulated socket and waking from one.
int bx_sim_on(void) { return sim_on; }
uint64_t bx_sim_rand(void) { return sim_next(); }
uint64_t bx_sim_seed(void) { return sim_seed; }

// ---------------------------------------------------------------- math.random

// math.random's generator: splitmix64, one per worker thread, so drawing a
// number takes no lock. It starts from the operating system's random bytes,
// or, under a seed, from the seed (one worker then runs every process, so
// the numbers come in the same order in every run). Fast, not secret: for
// keys and tokens there's crypto.random_bytes.
static _Thread_local uint64_t rnd_state;
static _Thread_local int rnd_ready;

int64_t bx_math_random(void) {
    if (!rnd_ready) {
        if (sim_on) {
            rnd_state = sim_seed ^ 0x6a09e667f3bcc909ull; // its own stream: not the faults'
        } else {
#if defined(__APPLE__)
            arc4random_buf(&rnd_state, sizeof rnd_state);
#else
            if (getrandom(&rnd_state, sizeof rnd_state, 0) != (ssize_t)sizeof rnd_state) {
                struct timespec t;
                clock_gettime(CLOCK_REALTIME, &t);
                rnd_state = (uint64_t)t.tv_nsec ^ ((uint64_t)t.tv_sec << 32) ^ (uint64_t)getpid();
            }
#endif
        }
        rnd_ready = 1;
    }
    uint64_t z = (rnd_state += 0x9e3779b97f4a7c15ull);
    z = (z ^ (z >> 30)) * 0xbf58476d1ce4e5b9ull;
    z = (z ^ (z >> 27)) * 0x94d049bb133111ebull;
    return (int64_t)(z ^ (z >> 31));
}
int64_t bx_sim_ms(void) { return sim_now; }
void bx_sim_yield(void) { sim_maybe_yield(); }

// The running process waits on simulated socket `fd`, whose list of waiting
// processes simnet.c keeps.
void bx_sim_park(int64_t fd, int64_t dir) {
    BxProc *p = bx_current();
    if (stop_asked(p)) stop_now();
    add_io(1);
    sim_net_waits++;
    p->io_wait = 1;
    SET(p->waiting_on, 2);
    if (p->crefs) {
        io_limit_arm(p, fd, dir);
        atomic_store(&p->crefs->s_wait, fd * 2 + dir);
    }
}

void bx_sim_unpark(BxProc *p) {
    add_io(-1);
    sim_net_waits--;
    bx_wake(p);
}

// ---------------------------------------------------------------- simulated nodes (simnet.c)

// The node the running process is on (0: the test itself), and changing it
// (sim.node, so the process it spawns starts on the new node).
int32_t bx_sim_node_current(void) {
    BxProc *p = bx_current();
    return p && sim_on ? more(p)->node : 0;
}

void bx_sim_node_set(int32_t node) {
    if (sim_on) more(bx_current())->node = node;
}

// The function the running process started in (sim's node_main, kept to
// start its node again).
void *bx_sim_proc_fn(void) {
    return sim_on ? more(bx_current())->fn : NULL;
}

// A runtime call by a process whose node crashed: it stops here, before
// it touches the network again. Not while `bx_sim_held`: then it holds a TLS session's
// lock, which its own cleanup would wait for. tls.c looks again once it let that go.
int bx_sim_held;
void bx_sim_check_stop(void) {
    BxProc *p = bx_current();
    if (p && !bx_sim_held && stop_asked(p)) stop_now();
}
int bx_sim_stopping(void) {
    BxProc *p = bx_current();
    return sim_on && p && stop_asked(p);
}

static int stop_locked(BxProc *p, BxStr *reason);
static BxCRefs *crefs_of(BxProc *p);
static BxProc *new_proc(void *fn);
static void spawn_proc(BxProc *p, int64_t n, int64_t refmask, int64_t *stack, int64_t ret_ref);
static int32_t spawn_node;

// A node crashed: every process on it stops, quietly ("stopped"), as when a
// machine's program is killed. Those waiting on a channel stop at once,
// those sleeping now (their sleep is cut short), those on a simulated
// socket when the network breaks it (simnet.c does). 1 if the running
// process is one of them: the caller stops it once its own work is done.
int bx_sim_node_stop(int32_t node) {
    BxProc *cur = bx_current();
    int self = 0;
    bx_lock(&stop_lock);
    for (BxProc *p = workers[0].top_all; p; p = more(p)->next) {
        if (more(p)->node != node || p->is_main) continue;
        crefs_of(p);
        stop_locked(p, NULL);
        if (p == cur) self = 1;
    }
    bx_unlock(&stop_lock);
    int64_t kept = 0;
    for (int64_t i = 0; i < sim_ntimers; i++) {
        SimTimer t = sim_timers[i];
        if (more(t.p)->node == node) {
            add_io(-1);
            bx_wake(t.p);
        } else {
            sim_timers[kept++] = t;
        }
    }
    sim_ntimers = kept;
    return self;
}

// Starts a node again: `fn` (sim's node_main) with its id, start function
// and ready channel, as a new process on that node. Called by the network
// at the restart's virtual time, between processes.
void bx_sim_node_spawn(void *fn, void *start, void *ready, int64_t id) {
    BxProc *p = new_proc(fn);
    int64_t st[6] = {(int64_t)ready, 0, (int64_t)start, 0, id, 0};
    spawn_node = (int32_t)id;
    spawn_proc(p, 3, 0, st, 0);
    spawn_node = -1;
}

// The same, without clearing it: for the runtime's own checks.
int64_t bx_io_waiting(void) {
    return bx_current()->io_wait;
}

// Did the last runtime call register a wait? Clears the flag. (std library)
int64_t bx_io_wait_needed(void) {
    BxProc *p = bx_current();
    int64_t w = p->io_wait;
    p->io_wait = 0;
    return w;
}

// After a read that gave none: whether the connection broke (reset, or a TLS
// one that ended without the goodbye TLS asks for) rather than ended as it
// should. What was read before may then be only a part. (std library)
int64_t bx_io_broken(void) {
    return bx_current()->io_broken;
}

// ---------------------------------------------------------------- stacks

// Moves the running process to a bigger stack. Returns how far it moved.
// `need`: how many bytes (0: a loop's back edge), and from bit 48 on, which
// arguments the function that begins has to let go of (bit i: argument i).
int64_t bx_morestack_c(BxWorker *w, char *sp, uint64_t fp, int64_t need) {
    BxProc *p = w->current;
    unsigned owned = (unsigned)((uint64_t)need >> 48);
    need &= ((int64_t)1 << 48) - 1;
    // Asked to stop (process.stop, a memory limit): at a loop's back edge
    // (need 0) every owned value is in the frame, where the crash path
    // releases it. A function that begins has its arguments in registers, and
    // no frame yet: they're let go of here, and the newest frame is its caller's.
    int stopping = stop_asked(p);
    if (stopping && need == 0) {
#if defined(__x86_64__)
        crash_pc = *(uint64_t *)w->scratch[10]; // the return address, at the saved sp
#else
        crash_pc = (uintptr_t)w->scratch[9]; // x30, saved by bx_morestack
#endif
        stop_now();
    }
    if (stopping) {
        for (int i = 0; i < 8; i++) {
            if (!(owned >> i & 1)) continue;
#if defined(__x86_64__)
            bx_release((void *)(i < 6 ? w->scratch[i] : w->xregs[i - 6]));
#else
            bx_release((void *)w->scratch[i]);
#endif
        }
#if defined(__x86_64__)
        crash_pc = (uintptr_t)w->xregs[3]; // x10: where the function returns to
#else
        crash_pc = (uintptr_t)w->scratch[8];
#endif
        stop_now();
    }
    // Is this a preemption (the monitor's "yield soon")? Then yield after.
    int yield = atomic_exchange_explicit(&w->preempt, 0, memory_order_relaxed) != 0;
    if (sim_tick(1)) yield = 1;
    w->scratch[11] = yield;
    if (sp - need - (yield ? YIELD_ROOM : 0) >= p->stack_lo + RED_ZONE) {
        // The stack is big enough: only the limit was moved.
        __atomic_store_n(&w->limit, sim_on ? (int64_t)-1 : (int64_t)(p->stack_lo + RED_ZONE), __ATOMIC_RELAXED);
        return 0;
    }
    need += YIELD_ROOM;
    size_t used = (size_t)(p->stack_hi - sp);
    size_t size = (size_t)(p->stack_hi - p->stack_lo) * 2;
    while (size < used + (size_t)need + RED_ZONE) size *= 2;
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
    bx_asan_unpoison(p->stack_lo, (size_t)(p->stack_hi - p->stack_lo));
    bx_free(p->stack_lo);
    p->stack_lo = lo;
    p->stack_hi = hi;
    __atomic_store_n(&w->limit, sim_on ? (int64_t)-1 : (int64_t)(lo + RED_ZONE), __ATOMIC_RELAXED);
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
    bx_asan_unpoison(top - CSTACK_SIZE, CSTACK_SIZE);
    bx_lock(&cs_lock);
    *(char **)(top - 16) = cs_free;
    cs_free = top;
    bx_unlock(&cs_lock);
}

static int64_t cstack_limit(const BxProc *p) { return (int64_t)(p->cstack - CSTACK_SIZE + CSTACK_MARGIN); }

static int64_t proc_limit(const BxProc *p) {
    // Asked to stop: fail the next stack check, which then stops it.
    // Seeded runs: every check, to count them (sim_tick).
    if (stop_asked(p) || sim_on) return -1;
    return p->cstack ? cstack_limit(p) : (int64_t)(p->stack_lo + RED_ZONE);
}

// Compute code found its stack check failing (bx_compute_slow): either the
// time slice is over (returns 1: yield) or the stack is really exhausted.
int64_t bx_compute_check(BxWorker *w, char *sp) {
    BxProc *p = w->current;
    if (stop_asked(p)) stop_now();
    int yield = atomic_exchange_explicit(&w->preempt, 0, memory_order_relaxed) != 0;
    if (sim_tick(LLVM_CHUNK)) yield = 1; // a compute check stands for its loop's turns
    __atomic_store_n(&w->limit, sim_on ? -1 : cstack_limit(p), __ATOMIC_RELAXED);
    if ((int64_t)sp < cstack_limit(p)) bx_panic_msg("stack overflow (is there a function that calls itself forever?)");
    return yield;
}

// Lists that compute functions create are owned by the function until it
// returns. They are registered here meanwhile, so a crash releases them.
// A function notes the depth on entry and drops back to it when it returns
// (keeping the list it returns, if any).

int64_t bx_cref_mark(void) {
    BxCRefs *c = bx_current()->crefs;
    return c ? c->n : 0;
}

static BxCRefs *crefs_of(BxProc *p) {
    BxCRefs *c = p->crefs;
    if (!c) {
        c = calloc(1, sizeof(BxCRefs));
        if (!c) bx_fatal("out of memory");
        c->t_index = -1;
        c->t_fd = -1;
        atomic_store(&c->s_wait, -1);
        __atomic_store_n(&p->crefs, c, __ATOMIC_RELEASE);
    }
    return c;
}

void bx_cref_keep(void *o) {
    BxProc *p = bx_current();
    BxCRefs *c = crefs_of(p);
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

static void deadline_clear(BxProc *p);
// ---------------------------------------------------------------- shared cores
//
// process.share_cores(4): the process that calls it and the ones it starts
// from now on, at most 4 of them running at the same moment. One counts from
// the start of its turn to the end, so a process that waits (for a message, a
// socket, a timer) leaves its place to another. One that finds no place goes
// on the group's list, and each turn that ends sends the first of the list
// back to a worker's queue, to try again: a place is never kept for a process
// that isn't about to run.

typedef struct BxCores {
    bx_lock_t lock;
    int limit;
    int running;          // under lock
    BxProc *head, *tail;  // under lock: ready, but without a place
    _Atomic int64_t refs; // processes in it, and groups inside it
    struct BxCores *outer; // the group it's inside of: its places count there too
} BxCores;

static BxCores *cores_keep(BxCores *g) {
    if (g) atomic_fetch_add(&g->refs, 1);
    return g;
}

static void cores_drop(BxCores *g) {
    while (g && atomic_fetch_sub(&g->refs, 1) == 1) {
        BxCores *outer = g->outer;
        free(g);
        g = outer;
    }
}

// Gives back a place in `g` and in each group around it, up to `end` (not
// included; NULL: all).
static void cores_give(BxCores *g, BxCores *end) {
    for (; g != end; g = g->outer) {
        bx_lock(&g->lock);
        g->running--;
        BxProc *next = g->head;
        if (next) {
            g->head = next->next;
            if (!g->head) g->tail = NULL;
        }
        bx_unlock(&g->lock);
        if (next) enqueue(next);
    }
}

// A place for `p` in `g` and in each group around it. 0 if one is full: `p`
// is then on its list, and may already run on another worker.
static int cores_take(BxCores *g, BxProc *p) {
    for (BxCores *at = g; at; at = at->outer) {
        bx_lock(&at->lock);
        int full = at->running >= at->limit;
        if (!full) {
            at->running++;
        } else {
            cores_keep(g); // `p` may end, and its group with it, before this does
            if (p->prio == PRIO_HIGH || !at->head) {
                p->next = at->head;
                at->head = p;
                if (!at->tail) at->tail = p;
            } else {
                p->next = NULL;
                at->tail->next = p;
                at->tail = p;
            }
        }
        bx_unlock(&at->lock);
        if (full) {
            cores_give(g, at);
            cores_drop(g);
            return 0;
        }
    }
    return 1;
}

// process.share_cores(n). Called again, it replaces the limit this process
// set before; the one it was started with stays around it.
void bx_proc_share_cores(int64_t n) {
    BxProc *p = bx_current();
    BxCRefs *c = crefs_of(p);
    BxCores *old = c->cores, *from = c->cores_from, *g = from;
    if (n < nworkers) { // else it can never be reached
        g = calloc(1, sizeof *g);
        if (!g) bx_fatal("out of memory");
        g->lock = BX_LOCK_INIT;
        g->limit = (int)n;
        g->running = 1; // this process
        g->refs = 1;
        g->outer = cores_keep(from);
    } else {
        cores_keep(g);
    }
    c->cores = bx_tls_worker->cores = g;
    if (old != from) cores_give(old, from);
    cores_drop(old);
}

// The watcher of a landmark runs outside every limit: a group whose places
// are all taken is one of the things it must be able to tell.
void bx_proc_leave_cores(void) {
    BxCRefs *c = bx_current()->crefs;
    if (!c || !c->cores) return;
    cores_give(c->cores, NULL);
    cores_drop(c->cores);
    cores_drop(c->cores_from);
    c->cores = c->cores_from = bx_tls_worker->cores = NULL;
}

// os.cores(): how many processes can run at once, here.
int64_t bx_os_cores(void) {
    int64_t n = nworkers;
    BxProc *p = bx_tls_worker ? bx_tls_worker->current : NULL;
    for (BxCores *g = p && p->crefs ? p->crefs->cores : NULL; g; g = g->outer)
        if (g->limit < n) n = g->limit;
    return n;
}

static void dead_leave(struct BxDead *d);

static void cref_free(BxProc *p) {
    BxCRefs *c = p->crefs;
    if (!c) return;
    if (c->t_active) deadline_clear(p);
    for (int64_t i = 0; i < c->n; i++) bx_release(c->v[i]);
    if (c->stop_reason) bx_release(c->stop_reason);
    if (c->err) bx_release(c->err);
    if (c->locals) bx_release(c->locals);
    cores_drop(c->cores);
    cores_drop(c->cores_from);
    free(c->v);
    free(c->pins);
    if (c->dead) dead_leave(c->dead);
    free(c);
    SET(p->crefs, NULL);
}

void *bx_err_get(BxProc *p) { return p->crefs ? p->crefs->err : NULL; }

void bx_err_put(BxProc *p, void *s) {
    BxCRefs *c = s ? crefs_of(p) : p->crefs;
    if (!c) return;
    if (c->err) bx_release(c->err);
    c->err = s;
}

// What went wrong, as the process's error. Always text: a message made in a buffer that
// was full may end in the middle of a letter, and a file's name needn't be text at all.
void bx_err_say(BxProc *p, const char *why, int64_t n) {
    bx_err_put(p, bx_utf8_valid((const unsigned char *)why, n) ? bx_str_from(why, n) : bx_text_from(why, n));
}

// What kind of failure it was, where the code that asks needs more than the text.
void bx_err_kind_put(BxProc *p, int64_t kind) { crefs_of(p)->err_kind = kind; }
int64_t bx_err_kind(const BxProc *p) { return p && p->crefs ? p->crefs->err_kind : 0; }

// ---------------------------------------------------------------- memory limits

// "64 MB", "512 KB", "2 GB", "100 B" (the largest unit that divides it).
static int size_text(char *out, size_t cap, int64_t n) {
    static const char *units[] = {"B", "KB", "MB", "GB"};
    int u = 0;
    while (u < 3 && n >= 1024 && n % 1024 == 0) {
        n /= 1024;
        u++;
    }
    return snprintf(out, cap, "%lld %s", (long long)n, units[u]);
}

// The allocator found the running process over its memory limit (it was
// taking new memory). It stops at its next function call or loop turn, as
// process.stop does, with the reason saying so.
static inline int64_t mem_limit_of(BxProc *p);
static int dead_finish(BxProc *p);
static void count_so_far(BxProc *p);
static int64_t run_budget(BxProc *p);

void bx_mem_over(void) {
    BxWorker *w = bx_tls_worker;
    BxProc *p = w ? w->current : NULL;
    if (!p) return;
    int64_t own = mem_limit_of(p);
    // What it let go of counts until it's freed: free it all, now.
    if (own && p->mem + bx_turn_used() > own && dead_finish(p) && p->mem + bx_turn_used() <= own) {
        count_so_far(p);
        bx_turn_begin(run_budget(p));
        return;
    }
    if (!own || p->mem + bx_turn_used() <= own) {
        // Its group's room ran out, not its own: end this run now, so the
        // worker counts it and stops the group's biggest (group_after_run).
        atomic_store_explicit(&w->preempt, 1, memory_order_relaxed);
        __atomic_store_n(&w->limit, (int64_t)-1, __ATOMIC_RELAXED);
        return;
    }
    // Already stopping: for its group, or because process.stop asked (then
    // that reason stays, and a supervisor doesn't restart it).
    BxCRefs *c = crefs_of(p); // it has none yet when only binx.json limits it
    if (c->mem_over || atomic_exchange(&c->stop, 1)) return;
    c->mem_over = 1;
    atomic_store_explicit(&w->preempt, 1, memory_order_relaxed);
    __atomic_store_n(&w->limit, (int64_t)-1, __ATOMIC_RELAXED);
}

// Why a process over its memory limit was stopped (a new BxStr).
extern const int64_t bx_opt_proc_memory;
extern const int64_t bx_opt_main_limited; // "critical": true: main has the limits too

// A process's memory limit (0: none): its own, from process.limit_memory or
// the process that started it, else binx.json's "processes": {"memory": ...}
// for every process but main (main too in a critical program). Read here rather than copied into each new
// process, so the project's limit costs no memory per process.
static inline int64_t mem_limit_of(BxProc *p) {
    BxCRefs *cr = p->crefs;
    int64_t own = cr ? cr->mem_limit : 0;
    return own ? own : p->is_main && !bx_opt_main_limited ? 0 : bx_opt_proc_memory;
}

static BxStr *mem_over_reason(BxProc *p) {
    char lim[40], m[160];
    size_text(lim, sizeof lim, mem_limit_of(p));
    int n = snprintf(m, sizeof m, "it used more than %s, its memory limit", lim);
    return bx_str_from(m, n);
}

// process.limit_memory("64 MB"): the running process (and those it starts
// from now on) may hold at most this much memory.
// A memory size: "64 MB", "64mb", "64M", "512 KB", "2GB", "1048576" (bytes).
// Anything else stops the program, saying what to write.
static int64_t parse_size(BxStr *text, const char *fn) {
    const char *s = text->data, *e = s + text->len;
    while (s < e && *s == ' ') s++;
    int64_t n = 0;
    int digits = 0;
    while (s < e && *s >= '0' && *s <= '9' && n < ((int64_t)1 << 50)) {
        n = n * 10 + (*s++ - '0');
        digits++;
    }
    while (s < e && *s == ' ') s++;
    char unit[4] = {0};
    int k = 0;
    while (s < e && k < 3 && *s != ' ') {
        char ch = *s++;
        unit[k++] = (char)(ch >= 'a' && ch <= 'z' ? ch - 32 : ch);
    }
    while (s < e && *s == ' ') s++;
    int64_t mul = 0;
    if (!strcmp(unit, "B")) mul = 1;
    else if (!strcmp(unit, "K") || !strcmp(unit, "KB")) mul = 1024;
    else if (!strcmp(unit, "M") || !strcmp(unit, "MB")) mul = 1024 * 1024;
    else if (!strcmp(unit, "G") || !strcmp(unit, "GB")) mul = 1024 * 1024 * 1024;
    if (!digits || s != e || !mul || n == 0 || n > INT64_MAX / mul) {
        char m[300];
        snprintf(m, sizeof m,
                 "process.%s: \"%.*s\" is not a memory size: write a number and B, KB, MB or GB, e.g. \"64 MB\"", fn,
                 (int)(text->len > 60 ? 60 : text->len), text->data);
        bx_panic_msg(m);
    }
    return n * mul;
}

// process.limit_memory("64 MB"): the running process (and those it starts
// from now on) may hold at most this much memory.
static int64_t run_budget(BxProc *p);
static void count_so_far(BxProc *p);

void bx_proc_limit_memory(BxStr *text) {
    int64_t limit = parse_size(text, "limit_memory");
    BxProc *p = bx_current();
    BxCRefs *c = crefs_of(p);
    c->mem_limit = limit;
    // Takes effect now, for the rest of this turn too.
    count_so_far(p);
    bx_turn_begin(run_budget(p));
}

// ---------------------------------------------------------------- shared memory limits
//
// process.share_memory("2 GB"), or binx.json's "processes": {"memory":
// {"together": "2 GB"}}: processes whose memory counts toward one limit,
// together. Each adds what its run changed at the end of the run; when the
// total goes over, the member holding the most is stopped (usually the one
// that leaks), one at a time. So the group can go over by what its running
// processes take during one run, a few milliseconds.

enum { GROUP_TOPS = 8 };
typedef struct BxMemGroup {
    bx_lock_t lock;
    int64_t limit;
    _Atomic int64_t total;
    _Atomic int64_t refs; // members with it in crefs (binx.json's: never freed)
    // What the members that are stopping hold: it leaves soon, so the others are
    // measured without it. They still have a limit meanwhile, since one that stops
    // may have to wait for a core first.
    _Atomic int64_t leaving;
    // Under lock: the members with the most memory as last measured. Several, since the
    // biggest may end: with that one alone, a small one that ran next counted
    // as the biggest, and was stopped while a big one slept.
    BxProc *tops[GROUP_TOPS]; // NULL: a free place
    int64_t mems[GROUP_TOPS], least; // and the least that gets a place
} BxMemGroup;

extern const int64_t bx_opt_proc_together, bx_opt_proc_cores;
static BxMemGroup *project_group; // binx.json's, made at startup

static BxMemGroup *group_new(int64_t limit) {
    BxMemGroup *g = calloc(1, sizeof *g);
    if (!g) bx_fatal("out of memory"); // zeroed: an unlocked lock
    g->limit = limit;
    g->refs = 1;
    return g;
}

// Which of the biggest `p` is (NULL: a free place among them), or -1.
static inline int top_place(BxMemGroup *g, BxProc *p) {
    for (int i = 0; i < GROUP_TOPS; i++)
        if (PEEK(g->tops[i]) == p) return i;
    return -1;
}

static inline BxMemGroup *group_of(BxProc *p) {
    BxCRefs *cr = p->crefs;
    if (cr && cr->group) return cr->group;
    return p->is_main && !bx_opt_main_limited ? NULL : project_group;
}

// "1.4 GB", "312.5 MB", "96 KB": what a process holds, for a message.
static int approx_text(char *out, size_t cap, int64_t n) {
    if (n >= ((int64_t)1 << 30)) return snprintf(out, cap, "%.1f GB", (double)n / (1 << 30));
    if (n >= ((int64_t)1 << 20)) return snprintf(out, cap, "%.1f MB", (double)n / (1 << 20));
    if (n >= 1024) return snprintf(out, cap, "%lld KB", (long long)(n / 1024));
    return snprintf(out, cap, "%lld B", (long long)n);
}

static int stop_locked(BxProc *p, BxStr *reason);

// ---------------------------------------------------------------- big values, little by little
//
// Freeing a value takes as long as it holds values: 20 ms for a million. A
// process that lets go of a big one frees the first bx_opt_free_at_once
// itself; the rest waits in one line for the whole program. Each worker frees
// a slice of that many between two turns, so a quick process waits for one
// slice; for more when more waits in the line, so that what processes leave
// behind never piles up. Processes that compute wait for as long as the last
// turn took, like behind one more of them. With nothing to run, the worker
// goes on until the line is empty. (Under the simulator, all at once: nobody waits there, and a
// seed gives the same run.)
//
// What's let go of can still hold values that its process uses: a list of the
// names in another list. Their counts are plain numbers, so only one core at
// a time touches a process's values (`held`): the one running it, for its
// whole turn, or the one freeing a slice, and a turn waits for that slice.
//
// The memory counts for its process until it's freed: its limit (and its
// group's) says what it really holds. Whoever goes over a limit frees
// everything that waits first, and is stopped only if that wasn't enough.

typedef struct BxDead {
    bx_lock_t lock;
    // Under lock:
    BxHdr *list;       // linked through their counts
    int64_t freed;     // bytes freed for the process, not taken off its `mem` yet
    BxMemGroup *group; // that has them in its total (NULL: none, or the process ended)
    BxProc *p;         // only compared, never followed: it may have ended
    int lined;         // it's in the line
    _Atomic int owes;  // its next turns go to freeing: it lets go of big values faster than they're freed, or its group needs the room
    _Atomic int held;  // a worker has the process's values in its hands
    _Atomic int refs;
    struct BxDead *next, *prev; // the line, under dead_lock
    uint64_t of;                // the process's number, for bx_own_enter
} BxDead;

static bx_lock_t dead_lock = BX_LOCK_INIT;
static BxDead *dead_first, *dead_last;

static BxDead *dead_new(BxProc *p, BxMemGroup *g) {
    BxDead *d = calloc(1, sizeof *d);
    if (!d) bx_fatal("out of memory"); // zeroed: an unlocked lock
    d->p = p;
    d->of = p->serial;
    d->group = g;
    return d;
}

// Another worker is freeing a slice: soon done, unless the system took its
// core away. (It never waits for us: nothing that allocates, and so could be
// here, holds a lock that freeing takes.)
static void dead_wait(int tries) {
    if (tries < 1000) bx_cpu_relax();
    else sched_yield();
}

static inline int dead_try(BxDead *d) {
    return !atomic_load_explicit(&d->held, memory_order_relaxed) && !atomic_exchange_explicit(&d->held, 1, memory_order_acquire);
}

static inline void dead_take(BxDead *d) {
    for (int tries = 0; __builtin_expect(!dead_try(d), 0); tries++) dead_wait(tries);
}

static inline void dead_let_go(BxDead *d) { atomic_store_explicit(&d->held, 0, memory_order_release); }

static void dead_unref(BxDead *d) {
    if (atomic_fetch_sub(&d->refs, 1) == 1) free(d);
}

// At the end of the line, and out of it. Under dead_lock.
static void dead_push(BxDead *d) {
    d->next = NULL;
    d->prev = dead_last;
    *(dead_last ? &dead_last->next : &dead_first) = d;
    dead_last = d;
}

static void dead_pull(BxDead *d) {
    *(d->prev ? &d->prev->next : &dead_first) = d->next;
    *(d->next ? &d->next->prev : &dead_last) = d->prev;
}

// Puts `list` in front of what `d` holds. Under its lock.
static void dead_put(BxDead *d, BxHdr *list) {
    if (!list) return;
    if (d->list) {
        BxHdr *last = list;
        while (last->rc) last = (BxHdr *)last->rc;
        last->rc = (int64_t)d->list;
    }
    d->list = list;
}

// Keeps `list` for later. 0: there's no worker here to free it.
int bx_free_later(BxHdr *list) {
    BxWorker *w = bx_tls_worker;
    // The running process's, or one's that just ended: this worker has its
    // values in its hands.
    if (!w || !(w->in_turn || w->ending) || sim_on) return 0;
    BxProc *p = w->current;
    BxCRefs *c = crefs_of(p);
    BxDead *d = c->dead;
    if (!d) {
        d = dead_new(p, group_of(p));
        d->refs = 1;
        d->held = 1;
        __atomic_store_n(&c->dead, d, __ATOMIC_RELEASE); // process.top reads it
    }
    bx_lock(&d->lock);
    if (d->list) {
        // Letting go of them faster than they're freed: its next turns go to
        // that, or the memory would grow without end.
        d->owes = 1;
        atomic_store_explicit(&w->preempt, 1, memory_order_relaxed);
        __atomic_store_n(&w->limit, (int64_t)-1, __ATOMIC_RELAXED);
    }
    dead_put(d, list);
    int line = !d->lined;
    if (line) {
        d->lined = 1;
        atomic_fetch_add(&d->refs, 1);
        bx_lock(&dead_lock);
        dead_push(d);
        atomic_fetch_add_explicit(&dead_waiting, 1, memory_order_relaxed);
        bx_unlock(&dead_lock);
    }
    bx_unlock(&d->lock);
    if (line && w->ending) wake_idle(); // a core with nothing to do can do this
    return 1;
}

// Frees up to `n` of the values `d` holds, which this worker has in its hands
// (`held`). 0: there are none.
static int dead_free(BxDead *d, int64_t n) {
    bx_lock(&d->lock);
    BxDying now = {d->list, n};
    if (!now.list) {
        bx_unlock(&d->lock);
        return 0;
    }
    d->list = NULL;
    BxMemGroup *its = d->group; // it may leave the group meanwhile
    if (its) atomic_fetch_add(&its->refs, 1);
    bx_unlock(&d->lock);
    int64_t before = bx_turn_used();
    uint32_t mine = bx_own_enter(d->of);
    bx_free_some(&now);
    bx_own_leave(mine);
    int64_t freed = before - bx_turn_used();
    bx_turn_move(-freed); // not the doing of whoever's turn this is
    bx_lock(&d->lock);
    dead_put(d, now.list);
    SET(d->freed, d->freed + freed);
    BxMemGroup *g = d->group;
    if (g) {
        atomic_fetch_sub_explicit(&g->total, freed, memory_order_relaxed);
        bx_lock(&g->lock);
        int at = top_place(g, d->p);
        if (at >= 0) g->mems[at] -= freed;
        bx_unlock(&g->lock);
    }
    bx_unlock(&d->lock);
    if (its && atomic_fetch_sub(&its->refs, 1) == 1) free(its);
    return 1;
}

// The first in the line that nobody has in their hands, now in this worker's.
// It goes to the end of the line: the next caller gets another. It stays there
// while it's freed, so that who looks for what a group still holds finds it.
// The caller gives its reference back, and lets it go.
static BxDead *dead_next(void) {
    bx_lock(&dead_lock);
    BxDead *d = dead_first;
    while (d && !dead_try(d)) d = d->next;
    if (d) {
        atomic_fetch_add(&d->refs, 1);
        dead_pull(d);
        dead_push(d);
    }
    bx_unlock(&dead_lock);
    return d;
}

// One slice. 0: what waits is in other workers' hands.
static int dead_slice(void) {
    BxDead *d = dead_next();
    if (!d) return 0;
    dead_free(d, bx_opt_free_at_once);
    bx_lock(&d->lock);
    int empty = d->lined && !d->list;
    if (empty) {
        d->lined = 0;
        bx_lock(&dead_lock);
        dead_pull(d);
        atomic_fetch_sub_explicit(&dead_waiting, 1, memory_order_relaxed);
        bx_unlock(&dead_lock);
    }
    bx_unlock(&d->lock);
    dead_let_go(d);
    if (empty) dead_unref(d);
    dead_unref(d);
    return 1;
}

static inline BxDead *dead_of(BxProc *p) { return p->crefs ? p->crefs->dead : NULL; }

// What was freed for p since its last turn comes off its memory (off its
// group's, it came at once).
static void dead_count(BxProc *p) {
    BxDead *d = dead_of(p);
    if (!d) return;
    bx_lock(&d->lock);
    int64_t freed = d->freed;
    SET(d->freed, 0);
    bx_unlock(&d->lock);
    SET(p->mem, p->mem - freed);
}

// What dead_count would take off, for binx top. p may run on another core, or
// end: both blocks are small ones, whose memory stays.
static int64_t dead_freed(BxProc *p) {
    BxCRefs *c = __atomic_load_n(&p->crefs, __ATOMIC_ACQUIRE);
    if (!c || !bx_is_small(c)) return 0;
    BxDead *d = __atomic_load_n(&c->dead, __ATOMIC_ACQUIRE);
    return d && bx_is_small(d) ? PEEK(d->freed) : 0;
}

// p, whose turn this is, is over its limit: frees everything it let go of.
// 0: there was nothing.
static int dead_finish(BxProc *p) {
    int64_t had = p->mem;
    BxDead *d = dead_of(p);
    if (d) dead_free(d, INT64_MAX);
    dead_count(p);
    return p->mem != had;
}

// One of the group's in the line, now in this worker's hands. Those that are
// in other hands are counted in `others`: they'll free theirs before they run
// again.
static BxDead *dead_of_group(BxMemGroup *g, int *others) {
    bx_lock(&dead_lock);
    BxDead *d = dead_first;
    for (; d; d = d->next) {
        if (__atomic_load_n(&d->group, __ATOMIC_RELAXED) != g) continue;
        if (!dead_try(d)) {
            atomic_store(&d->owes, 1);
            ++*others;
        } else if (d->list) {
            break;
        } else {
            dead_let_go(d);
        }
    }
    if (d) atomic_fetch_add(&d->refs, 1);
    bx_unlock(&dead_lock);
    return d;
}

// The group is over its limit: the same, for all its processes. Those running
// now end their turn first, within a few milliseconds (unless they're in a
// long call to the system: a second at most, then).
static void dead_finish_group(BxMemGroup *g) {
    uint64_t start = ticks(), most = ticks_of_us(1000 * 1000);
    for (int tries = 0; atomic_load(&g->total) > g->limit; tries++) {
        int others = 0;
        for (BxDead *d; (d = dead_of_group(g, &others)) != NULL; dead_unref(d)) {
            dead_free(d, INT64_MAX);
            dead_let_go(d);
        }
        if (!others || ticks() - start > most) return;
        dead_wait(tries);
    }
}

// p leaves its group, or ends: what's freed from now on isn't the group's.
static void dead_group(BxProc *p, BxMemGroup *g) {
    BxDead *d = dead_of(p);
    if (!d) return;
    bx_lock(&d->lock);
    d->group = g;
    bx_unlock(&d->lock);
}

static void dead_leave(BxDead *d) {
    bx_lock(&d->lock);
    d->p = NULL;
    d->group = NULL;
    bx_unlock(&d->lock);
    bx_own_leave(0);
    dead_let_go(d);
    dead_unref(d);
}

// Is the next process here one that needs the core only for a moment, or an
// urgent one? (Under the queue's lock: another worker may take it.)
static int quick_next(BxWorker *w) {
    if (!PEEK(w->qlen)) return 0;
    bx_lock(&w->lock);
    int quick = w->hi_head || (w->head && !w->head->runs_on);
    bx_unlock(&w->lock);
    return quick;
}

// Between two turns: frees for as long as the last turn took (`took`, in
// ticks). If that keeps a quick process waiting, only one slice; 4 when two
// big values wait, 9 when three do: they must not pile up.
static void dead_share(BxWorker *w, uint64_t took) {
    uint64_t start = ticks();
    for (int64_t slices = 1;; slices++) {
        if (!dead_slice()) return;
        int64_t n = atomic_load_explicit(&dead_waiting, memory_order_relaxed);
        if (!n || (int64_t)(ticks() - start) >= (int64_t)took) return;
        poll_io(w, &NO_WAIT);
        if (slices >= n * n && quick_next(w)) return;
    }
}

// p's turn, but it let go of big values faster than they're freed: this turn
// goes to that. 0: it may run.
static int dead_first_pay(BxProc *p) {
    BxDead *d = dead_of(p);
    if (!d || !atomic_load_explicit(&d->owes, memory_order_relaxed)) return 0;
    uint64_t start = ticks(), turn = ticks_of_us(TIME_SLICE_MS * 1000);
    int owes;
    do {
        dead_free(d, bx_opt_free_at_once);
        bx_lock(&d->lock);
        owes = d->list != NULL;
        atomic_store_explicit(&d->owes, owes, memory_order_relaxed);
        bx_unlock(&d->lock);
    } while (owes && ticks() - start < turn);
    return owes && !stop_asked(p);
}

// What the group holds, without what is about to leave it.
static int64_t group_stays(BxMemGroup *g) {
    return atomic_load_explicit(&g->total, memory_order_relaxed) - atomic_load_explicit(&g->leaving, memory_order_relaxed);
}

// p holds `p->mem` now. (Under the group's lock.)
static void top_note(BxMemGroup *g, BxProc *p) {
    if (p->crefs && p->crefs->leaves) return; // it's stopping
    int at = top_place(g, p);
    if (at < 0) at = top_place(g, NULL);
    if (at < 0) {
        at = 0;
        for (int i = 1; i < GROUP_TOPS; i++)
            if (g->mems[i] < g->mems[at]) at = i;
        if (p->mem <= g->mems[at]) return;
    }
    SET(g->tops[at], p);
    g->mems[at] = p->mem;
    int64_t least = INT64_MAX;
    for (int i = 0; i < GROUP_TOPS; i++) {
        int64_t its = g->tops[i] ? g->mems[i] : 0;
        if (its < least) least = its;
    }
    SET(g->least, least);
}

// After a run of p (not running now, and owned by this worker): count what
// it changed, and stop the group's biggest member if the group is over.
static void group_after_run(BxMemGroup *g, BxProc *p, int64_t delta) {
    atomic_fetch_add_explicit(&g->total, delta, memory_order_relaxed);
    if (p->mem > PEEK(g->least) || top_place(g, p) >= 0) {
        crefs_of(p); // safe here: p isn't running; a victim needs one
        bx_lock(&g->lock);
        top_note(g, p);
        bx_unlock(&g->lock);
    }
    if (group_stays(g) <= g->limit) return;
    dead_finish_group(g);
    if (group_stays(g) <= g->limit) return;
    crefs_of(p);
    bx_lock(&g->lock);
    int most = -1;
    for (int i = 0; i < GROUP_TOPS; i++)
        if (g->tops[i] && (most < 0 || g->mems[i] > g->mems[most])) most = i;
    BxProc *v = most >= 0 ? g->tops[most] : p;
    if (group_stays(g) > g->limit && !v->crefs->leaves) {
        int64_t its = most >= 0 ? g->mems[most] : v->mem;
        char lim[40], held[40], m[200];
        size_text(lim, sizeof lim, g->limit);
        approx_text(held, sizeof held, its);
        int n = snprintf(m, sizeof m, "its group went over %s, the memory limit its processes share, and it held the most (%s)",
                         lim, held);
        BxStr *why = bx_str_from(m, n);
        bx_own_give(why);
        // It counts as leaving from here on, also when something else stops it already.
        v->crefs->leaves = its > 0 ? its : 1;
        atomic_fetch_add(&g->leaving, v->crefs->leaves);
        if (most >= 0) {
            SET(g->tops[most], (BxProc *)NULL);
            SET(g->least, (int64_t)0);
        }
        bx_lock(&stop_lock);
        // Why, before asking: it may stop on another thread at once.
        int asked = !atomic_load(&v->crefs->stop);
        if (asked) {
            v->crefs->mem_over = 2;
            asked = stop_locked(v, why);
        }
        bx_unlock(&stop_lock);
        if (!asked) bx_release(why);
    }
    bx_unlock(&g->lock);
}

// How much a run of p may take before the allocator calls bx_mem_over: its
// own room, and its group's.
static int64_t run_budget(BxProc *p) {
    int64_t own = mem_limit_of(p);
    int64_t b = own ? own - p->mem : INT64_MAX;
    BxMemGroup *g = group_of(p);
    if (g) {
        int64_t room = g->limit - group_stays(g);
        if (room < b) b = room;
    }
    return b;
}

// In the middle of p's run, before a new count starts (bx_turn_begin): what
// it took so far is counted now, for its group too. The group's total is
// always the sum of its members' `mem`, so that a member that leaves takes
// away exactly what it had added.
static void count_so_far(BxProc *p) {
    int64_t used = bx_turn_used();
    SET(p->mem, p->mem + used);
    BxMemGroup *g = group_of(p);
    if (g) atomic_fetch_add_explicit(&g->total, used, memory_order_relaxed);
}

// A member ends: its memory leaves the group.
static void group_leave(BxProc *p) {
    BxMemGroup *g = group_of(p);
    dead_group(p, NULL);
    dead_count(p);
    if (!g) return;
    atomic_fetch_sub_explicit(&g->total, p->mem, memory_order_relaxed);
    bx_lock(&g->lock);
    int at = top_place(g, p);
    if (at >= 0) {
        SET(g->tops[at], (BxProc *)NULL);
        SET(g->least, (int64_t)0);
    }
    if (p->crefs && p->crefs->leaves) {
        atomic_fetch_sub(&g->leaving, p->crefs->leaves);
        p->crefs->leaves = 0;
    }
    bx_unlock(&g->lock);
    if (p->crefs && p->crefs->group) {
        p->crefs->group = NULL;
        if (atomic_fetch_sub(&g->refs, 1) == 1) free(g);
    }
}

// process.share_memory("2 GB"): the running process and the ones it starts
// from now on may hold at most this much memory, together.
void bx_proc_share_memory(BxStr *text) {
    int64_t limit = parse_size(text, "share_memory");
    BxProc *p = bx_current();
    count_so_far(p);
    group_leave(p);
    BxMemGroup *g = group_new(limit);
    crefs_of(p)->group = g;
    atomic_store(&g->total, p->mem);
    dead_group(p, g);
    bx_turn_begin(run_budget(p));
}

// process.set_priority / process.priority: 0 normal, 1 high, 2 low (the
// order of `enum Priority` in std/process.bx is Low, Normal, High; the
// BinX side translates).
static void lookout_start(void);
void bx_proc_set_priority(int64_t prio) {
    BxProc *p = bx_current();
    p->prio = (uint8_t)(prio == PRIO_HIGH || prio == PRIO_LOW ? prio : PRIO_NORMAL);
    if (prio == PRIO_HIGH) lookout_start();
}
int64_t bx_proc_priority(void) { return bx_current()->prio; }

// process.memory(): bytes the running process holds now.
int64_t bx_proc_memory(void) {
    BxProc *p = bx_current();
    dead_count(p);
    return p->mem + bx_turn_used();
}

// A failed check in compute code: `where` is "file.bx:line".
_Noreturn void bx_compute_panic(const char *msg, const char *where) {
    BxStr *w = bx_str_from(where, (int64_t)strlen(where));
    bx_crash_own(w, NULL);
    bx_crash(msg, strlen(msg), w);
}

// ---------------------------------------------------------------- processes

// `--like-c`: every process gets one fixed stack, like a C thread, so
// compiled code doesn't check it. Pages are only used as they're touched,
// and a guard page below it turns running out into a crash, never into
// silently overwriting other memory.
extern const int64_t bx_opt_like_c;
extern const int64_t bx_opt_no_bounds; // some code doesn't check its indexes
#define FIXED_STACK ((size_t)8 << 20)
#define GUARD ((size_t)16 << 10)

static void stack_new(BxProc *p) {
    if (bx_opt_like_c) {
        char *base = mmap(NULL, GUARD + FIXED_STACK, PROT_READ | PROT_WRITE,
                          MAP_PRIVATE | MAP_ANON, -1, 0);
        if (base == MAP_FAILED) bx_fatal("out of memory for a process stack");
        mprotect(base, GUARD, PROT_NONE);
        p->stack_lo = base + GUARD;
        p->stack_hi = p->stack_lo + FIXED_STACK;
        return;
    }
    p->stack_lo = bx_alloc(INITIAL_STACK);
    p->stack_hi = p->stack_lo + INITIAL_STACK;
}

// A memory error the checks didn't catch first: say what it means instead
// of dying with a bare "segmentation fault". Async-signal-safe (write and
// _exit only), on the worker's own signal stack (bx_alt_stack), since the
// stack that ran out may be the cause.
//
// In a normal build, BinX code can't cause one: indexes, overflow, missing
// values and stack depth are all checked first. So it comes from C code:
// the runtime, a C library built in (mbedTLS), or the system. In a
// `--like-c` build, it's most likely what that build stops checking.
static void put(const char *s) {
    size_t n = 0;
    while (s[n]) n++;
    ssize_t w = write(2, s, n);
    (void)w;
}

static void put_hex(uintptr_t v) {
    char b[19] = "0x";
    int n = 2;
    for (int shift = (int)(sizeof v * 8) - 4; shift >= 0; shift -= 4) {
        int d = (int)((v >> shift) & 15);
        if (n == 2 && d == 0 && shift > 0) continue; // no leading zeros
        b[n++] = (char)(d < 10 ? '0' + d : 'a' + d - 10);
    }
    b[n] = 0;
    put(b);
}

static void on_crash(int sig, siginfo_t *info, void *ctx) {
    (void)ctx;
    if (bx_opt_like_c) {
        put("crash: the program touched memory it doesn't own (built with --like-c)\n"
            "  likely: a process ran out of its fixed 8 MB stack (very deep recursion),\n"
            "  or a list index outside the list (--like-c doesn't check indexes)\n"
            "  help: run it without --like-c to get the exact line\n");
        bx_io_restore();
        bx_cov_flush();
        _exit(1);
    }
    if (bx_in_c) {
        put("crash: a memory error inside the C code of ");
        put(bx_in_c);
        put("\n"
            "  BinX code can't cause this, and can't catch it: it may have damaged any\n"
            "  of the program's memory, so the program stops here.\n"
            "  help: `binx test --sanitize address` finds the line in the C code;\n"
            "  tell the package's author if it isn't yours\n");
        bx_io_restore();
        bx_cov_flush();
        _exit(1);
    }
    if (bx_opt_no_bounds) {
        put("crash: the program touched memory it doesn't own (some of its code is unchecked)\n"
            "  likely: an index outside a list, a String or Bytes, in code built with\n"
            "  --unchecked or marked `@unchecked`: nothing checks it there\n"
            "  help: build it without --unchecked (and take `@unchecked` out) to get the\n"
            "  exact line; if it still crashes then, `binx report` opens an issue\n");
        bx_io_restore();
        bx_cov_flush();
        _exit(1);
    }
    put("crash: a memory error inside C code (");
    put(sig == SIGBUS ? "SIGBUS" : "SIGSEGV");
    put(" at ");
    put_hex((uintptr_t)(info ? info->si_addr : 0));
    put(")\n"
        "  BinX code can't cause this: its checks stop bad indexes, overflow and\n"
        "  missing values first. It comes from BinX's runtime, a C library built\n"
        "  in (Mbed TLS), or the system.\n"
        "  help: please report it with `binx report`, which opens an issue with\n"
        "  your system's details; a program that shows it is the best help\n");
    bx_io_restore();
    bx_cov_flush();
    _exit(1);
}

static void crash_signals(void) {
    struct sigaction sa;
    memset(&sa, 0, sizeof sa);
    sa.sa_sigaction = on_crash;
    sa.sa_flags = SA_ONSTACK | SA_SIGINFO;
    sigaction(SIGSEGV, &sa, NULL);
    sigaction(SIGBUS, &sa, NULL);
}

static void stack_free(BxProc *p) {
    bx_asan_unpoison(p->stack_lo, (size_t)(p->stack_hi - p->stack_lo));
    if (bx_opt_like_c) munmap(p->stack_lo - GUARD, GUARD + FIXED_STACK);
    else bx_free(p->stack_lo);
}

static void proc_free(BxProc *p) {
    SET(p->serial, 0); // binx top doesn't see it any more
    bx_free(p);
}

// Process serials: each thread takes them 1024 at a time, so spawning
// touches the shared counter once in 1024 spawns.
static _Atomic uint64_t serial_block = 1;
static _Thread_local uint64_t serial_next, serial_end;

static uint64_t new_serial(void) {
    if (serial_next == serial_end) {
        serial_next = atomic_fetch_add_explicit(&serial_block, 1024, memory_order_relaxed);
        serial_end = serial_next + 1024;
    }
    uint64_t n = serial_next++ & BX_SERIAL_COUNT;
    return n ? n : new_serial();
}

// The function a process starts in, for the bits above its number: how far its
// code is from the first BinX function's, in steps of 4 bytes, plus one. 0 for
// one that's more than 16 MB away.
#define FN_BITS (63 - BX_SERIAL_BITS) // the highest bit is OWNER_UNUSED
static uintptr_t code_start;

static uint64_t fn_to_bits(void *fn) {
    uint64_t far = ((uintptr_t)fn - code_start) >> 2;
    return far + 1 < (uint64_t)1 << FN_BITS ? (far + 1) << BX_SERIAL_BITS : 0;
}

static uintptr_t fn_of_bits(uint64_t serial) {
    uint64_t far = serial >> BX_SERIAL_BITS;
    return far ? code_start + ((far - 1) << 2) : 0;
}

// An empty record. binx top may be looking at it this moment (bx_each_proc): what it
// sees then counts for nothing, as its `serial` is 0 or changes meanwhile. memset
// can't be marked, so the thread sanitizer gets words that are.
static inline void proc_wipe(BxProc *p, size_t bytes) {
#ifdef BX_TSAN
    for (size_t i = 0; i < bytes / 8; i++) SET(((uint64_t *)p)[i], 0);
#else
    memset(p, 0, bytes);
#endif
}

static BxProc *main_proc; // for binx top: `is_main` shares a byte with what its worker writes

static BxProc *new_proc(void *fn) {
    size_t bytes = sizeof(BxProc) + (sim_on ? sizeof(BxProcMore) : 0);
    // The new process's record and stack are not the spawner's memory: the
    // spawner's count would otherwise grow by both per spawn and never come
    // down (they are freed after the process ends, in no turn), so a process
    // that starts one per connection would reach its limit.
    int64_t before = bx_turn_used();
    BxProc *p = sim_on ? bx_alloc(bytes) : bx_alloc_proc();
    bx_turn_move(bx_turn_used() - before);
    proc_wipe(p, bytes);
    p->stack_hi = fn; // until it starts: see proc_start
    if (sim_on) more(p)->fn = fn;
    atomic_store(&p->state, ST_RUNNING);
    __atomic_store_n(&p->serial, new_serial() | fn_to_bits(fn), __ATOMIC_RELEASE); // from here on binx top sees it
    return p;
}

// A process gets its stack when it first runs, not when it's spawned: a
// program that spawns a million at once has most of them waiting for their
// turn, and by then a finished one has left its stack to use again. Until
// then stack_lo is NULL, stack_hi is the function, and up to EARLY_ARGS
// arguments wait in fields that mean nothing yet.
#define EARLY_ARGS 4

static void args_keep(BxProc *p, const int64_t *a) {
    p->fp = (uint64_t)a[0];
    p->lr = (uint64_t)a[1];
    p->sp = (uint64_t)a[2];
    p->cstack = (char *)a[3];
}

// Gives `p` its stack, with its `n` arguments on it. The memory counts as
// the process's own, not as that of whoever is running now.
static void proc_start(BxProc *p, const int64_t *a, int64_t n) {
    void *fn = p->stack_hi;
    int64_t before = bx_turn_used();
    stack_new(p);
    int64_t size = bx_turn_used() - before;
    bx_turn_move(size);
    SET(p->mem, p->mem + size);
    p->cstack = NULL;
    p->fp = 0;
    // Top of the new stack: 64 bytes of arguments, and below them what
    // resuming pops (see switch.s / switch_x86_64.s).
    uint64_t *args = (uint64_t *)(p->stack_hi - 64);
    for (int64_t i = 0; i < n; i++) args[i] = (uint64_t)a[i];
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
}

static void close_what_it_used(BxProc *p);

/*
  The connection `h` is this process's for as long as it lives, whoever writes
  on it: http.serve's process for it, or the one that receives from a WebSocket.
  In a chat, the process of the room writes to everybody: when a visitor's own
  process crashed, the connection counted as the room's, and stayed open for ever
  with nobody reading it.

  `noted`: it may end and leave the connection to others, who then have it
  (pin_ends). (http.serve's process always closes it: nothing to note.)
*/
static int is_pinned(const BxProc *p, int64_t h) {
    int64_t fd = bx_fd_of(h);
    return fd >= 0 && fd < nfds && PEEK(fds[fd].pinned) && PEEK(fds[fd].owner) == p->serial;
}

// Full: those that closed, or went to others, make room first. So a process that opens
// one after the other keeps a few.
static void pin_note(BxProc *p, int64_t h) {
    BxCRefs *c = crefs_of(p);
    if (c->npins == c->pincap) {
        int64_t n = 0;
        for (int64_t i = 0; i < c->npins; i++)
            if (is_pinned(p, c->pins[i])) c->pins[n++] = c->pins[i];
        c->npins = n;
        if (n * 2 >= c->pincap) {
            c->pincap = c->pincap ? c->pincap * 2 : 4;
            c->pins = realloc(c->pins, sizeof *c->pins * (size_t)c->pincap);
            if (!c->pins) bx_fatal("out of memory");
        }
    }
    c->pins[c->npins++] = h;
}

void bx_fd_pin(int64_t h, int64_t noted) {
    BxProc *p = bx_current();
    int64_t fd = bx_fd_of(h);
    uint64_t *owner = owner_of(fd);
    if (!owner) return;
    if (fd >= nfds) { // a seeded run's
        bx_simnet_pin(fd);
        SET(*owner, p->serial);
        return;
    }
    if (PEEK(fds[fd].pinned) && PEEK(*owner) == p->serial) return;
    SET(*owner, p->serial);
    SET(fds[fd].pinned, 1);
    if (noted) pin_note(p, h);
}

// The process that had them ends normally, and didn't close them.
static void pin_ends(BxProc *p) {
    for (int64_t i = 0; i < p->crefs->npins; i++) {
        if (!is_pinned(p, p->crefs->pins[i])) continue;
        int64_t fd = bx_fd_of(p->crefs->pins[i]);
        SET(fds[fd].pinned, 0);
        if (PEEK(fds[fd].also)) SET(fds[fd].owner, PEEK(fds[fd].also));
    }
}

// A spawned function returned (r: its value). If it returned a failure
// (ret_ref 2: its type is a result) that nothing handled, the process
// crashes with its message: a failure is never lost. Called on the
// worker's C stack by bx_proc_entry (switch.s).
extern void *const bx_err_desc_p;

void *bx_proc_returned(void *r) {
    BxProc *p = bx_tls_worker->current;
    if (p->ret_ref != 2 || !r || ((void **)r)[1] != bx_err_desc_p) {
        if (__builtin_expect(p->opened != 0, 0)) {
            ends_well = 1;
            close_what_it_used(p);
            ends_well = 0;
        }
        if (__builtin_expect(p->crefs && p->crefs->npins, 0)) pin_ends(p);
        return r;
    }
    BxStr *m = ((BxStr **)((void **)r)[2])[2]; // err(error: Error), Error.message
    char buf[700];
    int64_t most = m->len;
    if (most > 600) // never in the middle of a letter
        for (most = 600; most > 596 && ((unsigned char)m->data[most] & 0xC0) == 0x80;) most--;
    size_t n = sizeof "a failure nothing handled: " - 1;
    memcpy(buf, "a failure nothing handled: ", n);
    memcpy(buf + n, m->data, (size_t)most);
    n += (size_t)most;
    bx_crash_own(r, NULL);
    bx_crash(buf, n, NULL);
}

// `spawn f(args)`. `stack` points at the arguments pushed by compiled code
// (16 bytes apart, last one at the lowest address); `refmask` says which are
// references (bits 0 to 7), and which of those may hold a connection (bits 8
// to 15); bit 16: a function of the standard library; bits 24 to 31: which may
// hold a connection or a file (handed_on). They are deep-copied for the new
// process, then released.
static void handed_on(void *v);
static int open_ones(void *v, int hand);
static void spawn_proc(BxProc *p, int64_t n, int64_t refmask, int64_t *stack, int64_t ret_ref);

void bx_spawn(void *fn, int64_t n, int64_t refmask, int64_t *stack, int64_t ret_ref) {
    spawn_proc(new_proc(fn), n, refmask, stack, ret_ref);
}

static void *proc_handle_new(BxProc *p, void *fn, int64_t n, int64_t refmask, int64_t *stack, int64_t ret_ref);
static void top_add(BxProc *p, BxWorker *w);
static void top_remove(BxProc *p);

// `let p = spawn f(args)`: the same, and gives the Process handle: a channel
// that nobody sends on, closed when the process ends (see proc_ended).
void *bx_spawn_h(void *fn, int64_t n, int64_t refmask, int64_t *stack, int64_t ret_ref) {
    BxProc *p = new_proc(fn);
    void *h = proc_handle_new(p, fn, n, refmask, stack, ret_ref);
    crefs_of(p)->done = h;
    spawn_proc(p, n, refmask, stack, ret_ref); // p may be gone once this returns
    return h;
}

// Seeded runs: while the simulated network restarts a node, the node its
// new process runs on (it has no parent to take it from); else -1.
static int32_t spawn_node = -1;

static void spawn_proc(BxProc *p, int64_t n, int64_t refmask, int64_t *stack, int64_t ret_ref) {
    sim_maybe_yield();
    p->ret_ref = (int)ret_ref;
    int64_t args[8] = {0};
    for (int64_t i = 0; i < n; i++) {
        int64_t v = stack[(n - 1 - i) * 2];
        if (refmask >> i & 1) {
            // The copy is the new process's memory, not the spawner's.
            int64_t before = bx_turn_used();
            args[i] = (int64_t)bx_deep_copy((void *)v);
            bx_own_give((void *)args[i]);
            int64_t size = bx_turn_used() - before;
            bx_turn_move(size);
            SET(p->mem, p->mem + size);
            bx_release((void *)v);
        } else {
            args[i] = v;
        }
    }
    if (__builtin_expect((refmask >> 24 & 0xff) != 0, 0))
        for (int64_t i = 0; i < n; i++)
            if (refmask >> (24 + i) & 1) handed_on((void *)args[i]);
    if (__builtin_expect((refmask >> 8 & 0xff) != 0, 0))
        for (int64_t i = 0; i < n; i++)
            if (refmask >> (8 + i) & 1) conns_given((void *)args[i], p->serial, 0);
    if (n > EARLY_ARGS) proc_start(p, args, n);
    else args_keep(p, args);
    // A new process has the memory limit the one that started it set with
    // process.limit_memory. Without one, binx.json's applies (mem_limit_of).
    BxProc *parent = bx_tls_worker ? bx_tls_worker->current : NULL;
    if (spawn_node >= 0) parent = NULL;
    if (sim_on) more(p)->node = spawn_node >= 0 ? spawn_node : parent ? more(parent)->node : 0;
    // A process acts for whoever started it (acts.c) until a function that isn't
    // the standard library's does: `spawn http.get(url)`, and `spawn f(url)` where
    // `f` is http.get, which only the running program knows.
    if (__builtin_expect(bx_acts_on, 0)) {
        int64_t owner, through;
        bx_acting(&owner, &through);
        p->owner = (uint16_t)owner;
    }
    if (parent && parent->crefs && parent->crefs->mem_limit) crefs_of(p)->mem_limit = parent->crefs->mem_limit;
    // And its shared limit (process.share_memory), else binx.json's.
    if (parent && parent->crefs && parent->crefs->group) {
        atomic_fetch_add(&parent->crefs->group->refs, 1);
        crefs_of(p)->group = parent->crefs->group;
    }
    // And the cores it may use (process.share_cores).
    if (parent && parent->crefs && parent->crefs->cores) {
        BxCRefs *c = crefs_of(p);
        c->cores = cores_keep(parent->crefs->cores);
        c->cores_from = cores_keep(parent->crefs->cores);
    }
    // And a copy of its process values (process.put): a trace or request
    // id follows the work into every process it starts.
    if (parent && parent->crefs && parent->crefs->locals) {
        int64_t before = bx_turn_used();
        void *copy = bx_deep_copy(parent->crefs->locals);
        bx_own_give(copy);
        int64_t size = bx_turn_used() - before;
        bx_turn_move(size);
        SET(p->mem, p->mem + size);
        crefs_of(p)->locals = copy;
    }
    BxMemGroup *g = group_of(p);
    if (g && p->mem) atomic_fetch_add_explicit(&g->total, p->mem, memory_order_relaxed);
    add_active(1);
    atomic_fetch_add_explicit(&bx_tls_worker->n_started, 1, memory_order_relaxed);
    top_add(p, bx_tls_worker ? bx_tls_worker : &workers[0]);
    // A new process starts on this worker. Others take work only when a
    // backlog builds up (see push), so a light load stays on few threads
    // instead of waking every core for every request.
    enqueue(p);
}

static void proc_ended(BxProc *p);

static void run_at_once(pthread_t t, int yes);
static void *worker_loop(void *arg) {
    BxWorker *w = arg;
    bx_tls_worker = w;
    w->thread = pthread_self();
    bx_alt_stack();
    bx_profile_thread();
    // Its memory counts exist from the start: it may free what others let go
    // of before its first turn, and what isn't counted stays on their account.
    bx_turn_begin(INT64_MAX);
    for (;;) {
        // A busy worker still collects I/O and timer events now and then, so
        // a full run queue can't starve the processes waiting on them.
        if (w->turns % 61 == 0) poll_io(w, &NO_WAIT);
        dead_help(w);
        BxProc *p = find_work(w);
        BxDead *dead = dead_of(p);
        if (__builtin_expect(dead != NULL, 0)) {
            dead_take(dead);
            int pays = dead_first_pay(p);
            dead_let_go(dead);
            if (pays) {
                enqueue(p);
                continue;
            }
            dead_count(p);
        }
        // process.share_cores: a place first. One being stopped needs one too:
        // it was sent here to use the place that came free, and only the end
        // of a turn that has one sends the next.
        BxCRefs *c = __atomic_load_n(&p->crefs, __ATOMIC_ACQUIRE);
        if (__builtin_expect(c && c->cores, 0)) {
            BxCores *g = c->cores;
            if (!cores_take(g, p)) continue;
            w->cores = g;
        }
        if (!p->stack_lo) {
            int64_t a[EARLY_ARGS] = {(int64_t)p->fp, (int64_t)p->lr, (int64_t)p->sp, (int64_t)p->cstack};
            int64_t had = p->mem;
            proc_start(p, a, EARLY_ARGS);
            BxMemGroup *g = group_of(p);
            if (g) atomic_fetch_add_explicit(&g->total, p->mem - had, memory_order_relaxed);
        }
        SET(w->current_prio, (int64_t)p->prio);
        SET(w->current, p);
        atomic_store_explicit(&w->turns, w->turns + 1, memory_order_relaxed);
        atomic_store_explicit(&w->preempt, 0, memory_order_relaxed);
        __atomic_store_n(&w->limit, proc_limit(p), __ATOMIC_RELAXED);
        // Something urgent came since this one was taken from the queue: its
        // turn ends at its first check.
        if (__builtin_expect(lookout_on(), 0) && p->prio != PRIO_HIGH) {
            atomic_thread_fence(memory_order_seq_cst); // `current` is seen, or `hi_head` is
            if (PEEK(w->hi_head)) __atomic_store_n(&w->limit, (int64_t)-1, __ATOMIC_RELAXED);
        }
        SET(p->chan_wait, 0);
        SET(p->waiting_on, 0);
        bx_turn_begin(run_budget(p));
        // What waits already waits for this turn: as if it had just been
        // given its work (see push).
        w->turn_at = ticks();
        w->in_system = 0;
        if (PEEK(w->qlen)) {
            w->gave_at = w->turn_at;
            if (p->runs_on && w->gave_at - w->helped_at > long_ticks && atomic_load(&spinning) == 0) {
                w->helped_at = w->gave_at;
                wake_idle();
            }
        }
        if (__builtin_expect(dead != NULL, 0)) dead_take(dead);
        w->in_turn = 1;
        bx_own_enter(p->serial);
        bx_run_proc(w, p);
        w->in_turn = 0;
        if (__builtin_expect(atomic_load_explicit(&w->on_time, memory_order_relaxed), 0) && !PEEK(w->hi_head) &&
            atomic_exchange(&w->on_time, 0)) {
            run_at_once(w->thread, 0);
        }
        uint64_t now = ticks() - w->in_system;
        int64_t len = w->turn_len + ((int64_t)(now - w->turn_at) - w->turn_len) / 8;
        if (len < 0) len = 0; // Intel: another core's clock can be a little behind
        __atomic_store_n(&w->turn_len, len, __ATOMIC_RELAXED);
        w->line_len += ((int64_t)w->in_line - w->line_len) / 8;
        w->in_line = 0;
        if (w->gave_at) {
            p->runs_on = runs_long(w, now - w->gave_at);
            w->gave_at = 0;
        }
        if (w->cores) {
            cores_give(w->cores, NULL);
            w->cores = NULL;
        }
        bx_ws_let_go(w); // WebSocket answers it kept
        int64_t delta = bx_turn_end();
        SET(p->mem, p->mem + delta);
        bx_own_leave(0);
        // Its values are anybody's to free until its next turn.
        if (__builtin_expect((dead = dead_of(p)) != NULL, 0)) {
            int some = dead->list && PEEK(w->qlen); // and this core has more to do
            dead_let_go(dead);
            if (some) wake_idle();
        }
        if (delta) {
            BxMemGroup *g = group_of(p);
            if (g) group_after_run(g, p, delta);
        }
        switch (w->action) {
        case ACT_PARK:
            commit_park(p);
            break;
        case ACT_YIELD: // its turn was over: what woke meanwhile runs first
            // (A seeded run yields at one message in three, and its network is
            // simulated: a look every 61 turns, above, is enough.)
            if (!sim_on) poll_io(w, &NO_WAIT);
            enqueue(p);
            break;
        case ACT_CRASH: { // bx_crash already released what it held
            atomic_fetch_add_explicit(stop_asked(p) ? &w->n_stopped : &w->n_crashed, 1, memory_order_relaxed);
            atomic_fetch_add_explicit(&w->n_ended, 1, memory_order_relaxed);
            if (dead) dead_take(dead);
            bx_own_enter(p->serial);
            w->ending = 1;
            group_leave(p);
            if (p->http_busy) bx_http_busy_lost();
            void (*put_right)(uint64_t, int) = atomic_load_explicit(&bx_on_crash, memory_order_acquire);
            if (put_right) put_right(p->serial, 0);
            proc_ended(p);
            top_remove(p);
            if (p->cstack) bx_cstack_put(p->cstack);
            cref_free(p);
            bx_own_leave(0);
            w->ending = 0;
            stack_free(p);
            proc_free(p);
            add_active(-1);
            break;
        }
        case ACT_FINISH:
            if (p->is_main) {
                fflush(stdout);
#ifdef BX_ASAN
                // The system takes everything back at once. But the leak
                // checker would call what waits to be freed forgotten: its
                // blocks are only known to values in our own memory. (Not
                // without end: other processes may still let go of more.)
                for (int tries = 0; atomic_load(&dead_waiting) && tries < 100000; tries++)
                    if (!dead_slice()) sched_yield();
                if (dead) dead_take(dead);
                bx_own_enter(p->serial);
                cref_free(p);
                // Its stack too: usually the worker's stack limit points into it, but
                // not while the monitor is asking for the end of this turn.
                stack_free(p);
#endif
                exit(atomic_load(&bx_out_lost) != 0);
            }
            if (dead) dead_take(dead);
            bx_own_enter(p->serial);
            w->ending = 1;
            if (p->ret_ref) bx_release((void *)w->scratch[0]);
            atomic_fetch_add_explicit(&w->n_ended, 1, memory_order_relaxed);
            group_leave(p);
            if (p->undoes) atomic_load_explicit(&bx_on_crash, memory_order_acquire)(p->serial, 1);
            proc_ended(p);
            top_remove(p);
            cref_free(p);
            bx_own_leave(0);
            w->ending = 0;
            stack_free(p);
            proc_free(p);
            add_active(-1);
            break;
        }
        SET(w->current, (BxProc *)NULL);
        if (__builtin_expect(atomic_load_explicit(&dead_waiting, memory_order_relaxed) != 0, 0))
            dead_share(w, now - w->turn_at);
    }
    return NULL;
}

// ---------------------------------------------------------------- I/O and timers

// The process that last read or wrote socket `fd` (tls.c's crash cleanup).

// Wake the current process when `fd` is ready. It must park right after.
void bx_io_register(int fd, int dir) {
    BxProc *p = bx_current();
    if (stop_asked(p)) stop_now();
    add_io(1);
    p->io_wait = 1;
    SET(p->waiting_on, 2);
    q_once(gkq, fd, dir, p);
}

// The caller (time.sleep) always parks right after. It doesn't set io_wait:
// nothing reads that flag after a sleep, and a stale flag would make the
// next socket write park forever after sending.
void bx_timer_register(int64_t ms) {
    BxProc *p = bx_current();
    if (stop_asked(p)) stop_now();
    add_io(1);
    q_timer(gkq, ms, p);
}

// time module
// Nanoseconds from a fixed point, never going back, and counting while the
// computer sleeps. On macOS straight from the processor's counter: 6 ns, where
// clock_gettime takes 22.
static inline int64_t steady_ns(void) {
#ifdef __APPLE__
    static _Atomic uint64_t ratio; // numer << 32 | denom, 0 until the first call
    uint64_t r = atomic_load_explicit(&ratio, memory_order_relaxed);
    if (!r) {
        mach_timebase_info_data_t b;
        mach_timebase_info(&b);
        r = (uint64_t)b.numer << 32 | b.denom;
        atomic_store_explicit(&ratio, r, memory_order_relaxed);
    }
    return (int64_t)(mach_continuous_time() * (r >> 32) / (uint32_t)r);
#else
    struct timespec ts;
    clock_gettime(CLOCK_MONOTONIC, &ts);
    return (int64_t)ts.tv_sec * 1000000000 + ts.tv_nsec;
#endif
}

int64_t bx_time_now_ms(void) { return (sim_on ? (sim_ns += 1000) : steady_ns()) / 1000000; }

// The same clock, in nanoseconds.
int64_t bx_time_now_ns(void) { return sim_on ? (sim_ns += 1000) : steady_ns(); }

// ---------------------------------------------------------------- landmarks
//
// process.landmark: when each piece of watched work last moved. `reached`
// only stores the time in its slot; the process that watches it reads that
// (std/process.bx, keep_watch). An id is the slot and how many times the
// slot was used before, so an old id never touches a newer landmark.

#define MARKS_PER_CHUNK 1024
#define MARK_CHUNKS 16384

typedef struct {
    _Atomic uint32_t used; // how many landmarks ended here
    _Atomic int late;      // told as stuck: the next `reached` says it moved
    _Atomic int64_t last;  // when it last moved, in ms
    int64_t next;          // the next free slot, or -1
} BxMark;

static _Atomic(BxMark *) mark_chunks[MARK_CHUNKS];
static bx_lock_t mark_lock = BX_LOCK_INIT;
static int64_t mark_free = -1; // under mark_lock
static _Atomic int64_t mark_count; // written under it

// The slot of the landmark `id`, also of one that ended. A number that no landmark ever
// had stops the process, saying so.
static BxMark *mark_slot(int64_t id) {
    int64_t slot = id & 0xffffffff;
    if (__builtin_expect(slot < atomic_load_explicit(&mark_count, memory_order_acquire), 1)) {
        BxMark *m = &atomic_load_explicit(&mark_chunks[slot / MARKS_PER_CHUNK], memory_order_acquire)[slot % MARKS_PER_CHUNK];
        if (__builtin_expect((uint32_t)(id >> 32) <= atomic_load(&m->used), 1)) return m;
    }
    char msg[120];
    snprintf(msg, sizeof msg, "process: there is no landmark with the number %lld: process.landmark gives one", (long long)id);
    bx_panic_msg(msg);
    __builtin_unreachable();
}

// The landmark `id`, or NULL if it ended.
static BxMark *mark_of(int64_t id) {
    BxMark *m = mark_slot(id);
    return atomic_load(&m->used) == (uint32_t)(id >> 32) ? m : NULL;
}

int64_t bx_proc_mark_new(void) {
    bx_lock(&mark_lock);
    int64_t slot = mark_free;
    if (slot >= 0) {
        mark_free = mark_slot(slot)->next;
    } else {
        slot = mark_count;
        if (slot % MARKS_PER_CHUNK == 0) {
            BxMark *c = slot / MARKS_PER_CHUNK < MARK_CHUNKS ? calloc(MARKS_PER_CHUNK, sizeof(BxMark)) : NULL;
            if (!c) bx_fatal("out of memory");
            atomic_store_explicit(&mark_chunks[slot / MARKS_PER_CHUNK], c, memory_order_release);
        }
        atomic_store_explicit(&mark_count, slot + 1, memory_order_release);
    }
    bx_unlock(&mark_lock);
    BxMark *m = mark_slot(slot);
    atomic_store(&m->late, 0);
    atomic_store(&m->last, bx_time_now_ms());
    return (int64_t)((uint64_t)atomic_load(&m->used) << 32 | (uint64_t)slot);
}

// It moved. 1 if it had been told as stuck: then its watcher must hear it.
int64_t bx_proc_mark_reach(int64_t id) {
    BxMark *m = mark_of(id);
    if (!m) return 0;
    atomic_store(&m->last, bx_time_now_ms());
    return atomic_load(&m->late) && atomic_exchange(&m->late, 0);
}

int64_t bx_proc_mark_last(int64_t id) {
    return atomic_load(&mark_slot(id)->last);
}

// Marks it late (1), unless it moved in the meantime (0) or `done` was called
// (2). When `reached` or `done` comes between the two steps, it has seen
// `late` and will say so: 1.
int64_t bx_proc_mark_late(int64_t id, int64_t ms) {
    BxMark *m = mark_of(id);
    if (!m) return 2;
    atomic_store(&m->late, 1);
    if (mark_of(id) && bx_time_now_ms() - atomic_load(&m->last) >= ms) return 1;
    if (!atomic_exchange(&m->late, 0)) return 1;
    return mark_of(id) ? 0 : 2;
}

// `done`: from here on the id means nothing. 1 if it had been told as stuck.
int64_t bx_proc_mark_end(int64_t id) {
    BxMark *m = mark_slot(id);
    uint32_t used = (uint32_t)(id >> 32);
    if (!atomic_compare_exchange_strong(&m->used, &used, used + 1)) return 0;
    atomic_store(&m->last, bx_time_now_ms());
    return atomic_exchange(&m->late, 0);
}

// Its watcher has finished: the slot can be used again.
void bx_proc_mark_free(int64_t id) {
    bx_proc_mark_end(id); // when `done` never came
    bx_lock(&mark_lock);
    mark_slot(id)->next = mark_free;
    mark_free = id & 0xffffffff;
    bx_unlock(&mark_lock);
}

// `binx guard` (src/guard.rs) starts a program with the write end of a pipe
// and its number in BINX_GUARD. The program says "+" when it starts and "."
// every second while its scheduler moves (guard_beat, in the monitor), and
// passes on its landmarks' warnings: "!<text>\n". -1: nobody watches.
static int guard_fd = -1;

// Never waits, and a guard that has gone away does no harm: the calling
// thread has SIGPIPE blocked, or gets it blocked for this one write. (macOS
// sends it to the whole program instead: guard_init turns it off.)
static void guard_say(const char *s, size_t len) {
    if (guard_fd < 0) return;
    sigset_t pipe_only, old;
    sigemptyset(&pipe_only);
    sigaddset(&pipe_only, SIGPIPE);
    pthread_sigmask(SIG_BLOCK, &pipe_only, &old);
    if (write(guard_fd, s, len) < 0 && errno == EPIPE) {
        sigset_t waiting;
        int got;
        sigpending(&waiting); // the write's own SIGPIPE, unless it's ignored
        if (sigismember(&waiting, SIGPIPE)) sigwait(&pipe_only, &got);
        guard_fd = -1;
    }
    pthread_sigmask(SIG_SETMASK, &old, NULL);
}

static void guard_init(void) {
    const char *v = getenv("BINX_GUARD");
    if (!v || !*v) return;
    int fd = atoi(v);
    unsetenv("BINX_GUARD"); // programs this one starts aren't the watched one
    if (fd < 3 || fcntl(fd, F_SETFD, FD_CLOEXEC) != 0) return;
    fcntl(fd, F_SETFL, fcntl(fd, F_GETFL) | O_NONBLOCK);
#ifdef F_SETNOSIGPIPE
    fcntl(fd, F_SETNOSIGPIPE, 1);
#endif
    guard_fd = fd;
    guard_say("+", 1);
}

// Once a second, from the monitor: is the program moving? One worker that's
// idle with nothing queued, or that changed process since the last look, is
// enough: a process in a long C call holds only its own worker.
static void guard_beat(void) {
    static int64_t next;
    static uint64_t seen[256];
    int64_t now = bx_time_now_ms();
    if (now < next) return;
    next = now + 1000;
    int moves = 0;
    for (int i = 0; i < nworkers; i++) {
        BxWorker *w = &workers[i];
        uint64_t t = atomic_load_explicit(&w->turns, memory_order_relaxed);
        if (t != seen[i] || (atomic_load_explicit(&w->sleeping, memory_order_relaxed) && PEEK(w->qlen) == 0)) moves = 1;
        seen[i] = t;
    }
    if (moves) guard_say(".", 1);
}

// A landmark's warning: one line on the standard error output, and to the
// guard if there's one.
void bx_proc_mark_say(const BxStr *text) {
    fprintf(stderr, "%.*s\n", (int)text->len, text->data);
    char line[512]; // one write under PIPE_BUF: never mixed with a beat
    int n = snprintf(line, sizeof line, "!%.*s", (int)(text->len < 500 ? text->len : 500), text->data);
    for (int i = 0; i < n; i++) {
        if (line[i] == '\n') line[i] = ' ';
    }
    line[n] = '\n';
    guard_say(line, (size_t)n + 1);
}

// time.zone() reads the system's time zone files (the playground can't).
int64_t bx_time_zone_files(void) {
    return 1;
}

// The wall clock: nanoseconds since 1970-01-01 UTC (time.now()).
int64_t bx_time_wall_ns(void) {
    if (sim_on) return SIM_EPOCH_NS + (sim_ns += 1000) + bx_simnet_skew_ns();
    struct timespec ts;
    clock_gettime(CLOCK_REALTIME, &ts);
    return (int64_t)ts.tv_sec * 1000000000 + ts.tv_nsec;
}



// ---------------------------------------------------------------- channels

// Cache lines are 128 bytes on Apple chips. The reference count, which
// every spawn and every finished process changes, gets a line of its own,
// away from the lock and queue that senders and receivers use.
#define CACHE_LINE 128

typedef struct {
    BxHdr h; // rc = RC_SHARED; these three are a BxShared (bx.h)
    _Atomic int64_t refs;
    int64_t loops;
    _Atomic int64_t number; // a shared.Number: this line is all it has
    char pad[CACHE_LINE - sizeof(BxShared) - sizeof(int64_t)];
    bx_lock_t lock;
    uint32_t swait_next; // the swait_no of the next sender that waits for room
    int64_t *buf;
    // Messages with references: each one's size in bytes (memory per
    // process: the sender stops counting it, the receiver starts), times 2,
    // plus 1 if it holds a channel that could be part of a loop.
    int64_t *sizes;
    int64_t seen;  // the search for loops: its place in the search, or 0,
    int64_t later; // and its place among those to search later, plus 1, or 0
    int64_t cap, head, len; // len: written under the lock, read without it
    int item_refs;
    int forgives; // a send that comes after it closed is lost (bx_chan_forgives)
    _Atomic int closed;
    BxProc **waiters; // a ring: nwait of them from whead
    int64_t whead, nwait, wcap;
    // channel(n): at most `max` messages (0: no limit), and the senders
    // waiting for room, each in the slot of its number (see swait_slot).
    int64_t max;
    BxProc **swait;
    int64_t shead, nswait, swcap;
    void *reason; // a Process handle: why its process crashed (a BxStr), or NULL
    // A Process handle also keeps how to start its process again, in programs
    // that call process.restart: the function, and its own copy of the
    // arguments (rsize bytes, which count for no process: the last one to let
    // go of the handle is often not the one that made it).
    void *rfn;
    int64_t rn, rmask, rret, rsize;
    int64_t rargs[8];
    BxProc *proc;  // the process, until it ends (under stop_lock)
    int stopped;   // it ended because it was stopped: 1 process.stop, 2 a memory limit
    int named;     // registered under a name (process.register)
    void *table;   // a shared table hangs on it (table.c), or NULL
} BxChan;

// A channel's lock. How long the worker stood in line for it is counted: see
// rest().
static inline void chan_lock(BxChan *c) {
    if (__builtin_expect(bx_trylock(&c->lock), 1)) return;
    uint64_t t = ticks();
    bx_lock(&c->lock);
    if (bx_tls_worker) bx_tls_worker->in_line += ticks() - t;
}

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

// channel(n): a channel that holds at most n messages. A sender waits
// while it's full, so a slow reader can't pile up messages without end.
void *bx_chan_new_max(int64_t n) {
    if (n < 1) {
        char m[120];
        int k = snprintf(m, sizeof m, "a channel's size must be at least 1, not %lld (`channel()` has no limit)", (long long)n);
        (void)k;
        bx_panic_msg(m);
    }
    BxChan *c = bx_chan_new();
    c->max = n;
    return c;
}

// ---------------------------------------------------------------- loops
//
// A channel in one of its own messages, or two channels in each other's,
// keep each other alive with nobody left who could read them. When the last
// reference outside messages goes (bx.h, BxShared), this follows the messages
// from that channel. What it finds is a dead loop if every reference to every
// channel in it is in a message of another one of them; then their messages
// are freed, and counting frees the rest.
//
// The channels found stay locked meanwhile, so no message moves. Only this
// search locks more than one channel, and only one search runs at a time.
//
// Following many messages every time would be slow (a chain of channels, each
// in the next one's message, would be followed from the start for every one
// added). So a search stops after LOOP_BUDGET steps and its channel waits in
// `later`; all of those are searched together once the steps they used up add
// up to what the last such search spent on channels that were alive, or once
// the program has nothing else to do.

void **bx_chan_table(void *chan) { return &((BxChan *)chan)->table; }

// ---------------------------------------------------------------- shared.Number
//
// An Int that every process reads and changes in one step, without a lock.
// To the rest it's a channel, which is counted and shared in the same way,
// but only the first line of one: 128 bytes and not 640. Nothing sends to it
// or waits for it, as shared.bx keeps it in a private field.

static const BxDesc NUMBER_DESC = {K_CHAN, 0, 0};

// The first line of a BxChan.
typedef struct {
    BxHdr h;
    _Atomic int64_t refs;
    int64_t loops;
    _Atomic int64_t number;
} BxNumber;
_Static_assert(offsetof(BxNumber, number) == offsetof(BxChan, number) && sizeof(BxNumber) <= CACHE_LINE, "a Number begins as a channel does");

void *bx_number_new(int64_t first) {
    BxNumber *c = aligned_alloc(CACHE_LINE, CACHE_LINE);
    if (!c) bx_fatal("out of memory");
    memset(c, 0, CACHE_LINE);
    c->h.rc = RC_SHARED;
    c->h.desc = &NUMBER_DESC;
    atomic_store(&c->refs, 1);
    atomic_init(&c->number, first);
    return c;
}

int64_t bx_number_get(void *chan) {
    bx_sim_yield();
    return atomic_load(&((BxNumber *)chan)->number);
}

int64_t bx_number_swap(void *chan, int64_t was, int64_t now) {
    bx_sim_yield();
    return atomic_compare_exchange_strong(&((BxNumber *)chan)->number, &was, now);
}

int64_t bx_number_set(void *chan, int64_t n) {
    bx_sim_yield();
    return atomic_exchange(&((BxNumber *)chan)->number, n);
}

int64_t bx_number_add(void *chan, int64_t n) {
    bx_sim_yield();
    _Atomic int64_t *at = &((BxNumber *)chan)->number;
    int64_t was = atomic_load_explicit(at, memory_order_relaxed), sum;
    // Far from the ends, however many add at once: one instruction.
    const int64_t far = INT64_MAX / 4;
    if (was < far && was > -far && n < far / 1000000 && n > -far / 1000000) return atomic_fetch_add(at, n) + n;
    do
        if (__builtin_add_overflow(was, n, &sum)) bx_panic_msg("integer overflow");
    while (!atomic_compare_exchange_weak(at, &was, sum));
    return sum;
}

// A channel for messages whose type can lead back to the channel.
void *bx_chan_loops(void *o) {
    ((BxChan *)o)->loops = 1;
    return o;
}

typedef struct {
    void **v;
    int64_t n, cap;
    int borrowed; // v isn't from malloc
} Pile;

static void pile_add(Pile *p, void *v) {
    if (p->n == p->cap) {
        p->cap = p->cap ? p->cap * 2 : 32;
        void **v = realloc(p->borrowed ? NULL : p->v, sizeof(void *) * (size_t)p->cap);
        if (!v) bx_fatal("out of memory");
        if (p->borrowed) memcpy(v, p->v, sizeof(void *) * (size_t)p->n);
        p->borrowed = 0;
        p->v = v;
    }
    p->v[p->n++] = v;
}

typedef struct {
    BxChan *c;
    int64_t found; // references to it seen in the others' messages
    int live;
} LoopNode;

typedef struct {
    LoopNode *v;
    int64_t n, cap;
    int64_t steps, budget; // how much it followed, and may follow
} Loop;

enum { LOOP_BUDGET = 64 };
static bx_lock_t loop_lock;
// Channels to search later, under loop_lock. They hold no reference: one that
// is freed takes itself out.
static BxChan **later;
static _Atomic int64_t nlater; // idle workers read it without the lock
static int64_t later_cap;
static int64_t later_steps;  // used up by the searches that stopped
static int64_t later_at;     // search them once later_steps gets here

enum { LINK_OUTSIDE, LINK_COUNT, LINK_LIVE };

static void loop_add(Loop *l, BxChan *c, int64_t found) {
    if (l->n == l->cap) {
        l->cap = l->cap ? l->cap * 2 : 16;
        l->v = realloc(l->v, sizeof(LoopNode) * (size_t)l->cap);
        if (!l->v) bx_fatal("out of memory");
    }
    l->v[l->n++] = (LoopNode){c, found, 0};
    __atomic_store_n(&c->seen, l->n, __ATOMIC_RELAXED);
}

static inline int64_t all_refs(int64_t w) { return w & (BX_INSIDE - 1); }
static inline int64_t inside_refs(int64_t w) { return w >> 32; }

static void one_link(BxChan *c, int what, Loop *l, Pile *live) {
    if (!c->loops) return;
    if (what == LINK_OUTSIDE) {
        atomic_fetch_sub(&c->refs, BX_INSIDE);
    } else if (what == LINK_COUNT) {
        int64_t w = atomic_load(&c->refs);
        if (c->seen) l->v[c->seen - 1].found++;
        else if (all_refs(w) == inside_refs(w)) loop_add(l, c, 1);
        // else a process holds it: it's alive, and so is what it holds,
        // which will be found fewer times than it's referred to.
    } else if (c->seen && !l->v[c->seen - 1].live) {
        l->v[c->seen - 1].live = 1;
        pile_add(live, c);
    }
}

// Every channel in the value `v` (a message, or an argument).
static void each_link(void *v, int what, Loop *l, Pile *live) {
    void *few[32]; // most messages are small: no allocation
    Pile todo = {few, 0, 32, 1};
    for (;;) {
        BxHdr *h = v;
        if (what == LINK_COUNT && ++l->steps > l->budget) break;
        if (h && !((uintptr_t)v & 1) && h->rc != RC_IMMORTAL) {
            if (h->rc == RC_SHARED) {
                one_link(v, what, l, live);
            } else if (h->desc->kind == K_STRUCT) {
                for (int64_t i = 0; i < h->desc->nfields; i++)
                    if (bx_field_ref(h->desc, i)) pile_add(&todo, ((BxStruct *)h)->f[i]);
            } else if (h->desc->kind == K_LIST && h->desc->refmask == LIST_REFS) {
                for (int64_t i = 0; i < ((BxList *)h)->len; i++) pile_add(&todo, ((BxList *)h)->items[i]);
            } else if (h->desc->kind == K_MAP && h->desc->refmask & 2) {
                int64_t pos = 0, key, val;
                while (bx_map_next(h, &pos, &key, &val)) pile_add(&todo, (void *)val);
            }
        }
        if (!todo.n) break;
        v = todo.v[--todo.n];
    }
    if (!todo.borrowed) free(todo.v);
}

// `v` goes to another process, by `spawn` or a channel: the connections and
// files in it aren't this process's alone any more (bx_fd_forgotten).
static void handed_on(void *v) { (void)open_ones(v, 1); }

// Is there a connection or an open file anywhere in `v`?
int bx_holds_open(void *v) { return open_ones(v, 0); }

// How many connections and files `v` holds; `hand`: they are handed on.
static int open_ones(void *v, int hand) {
    void *few[32];
    Pile todo = {few, 0, 32, 1};
    int n = 0;
    for (;;) {
        BxHdr *h = v;
        if (h && !((uintptr_t)v & 1) && h->rc != RC_IMMORTAL && h->rc != RC_SHARED) {
            BxStruct *s = v;
            if (h->desc->kind == K_STRUCT) {
                if (h->desc->nfields <= 2 && h->desc->refmask & (CONN_NET | OPEN_OTHER)) {
                    n++;
                    if (hand) not_alone(bx_fd_of((int64_t)s->f[0]));
                } else if (h->desc->nfields <= 2 && h->desc->refmask & CONN_TLS && bx_tls_socket) {
                    n++;
                    if (hand) not_alone(bx_fd_of(bx_tls_socket((int64_t)s->f[0])));
                } else if (h->desc->nfields < 60 && h->desc->refmask & OPEN_DB) {
                    // (Not counted: any number of processes may share one, also in a table.)
                    if (bx_db_handed_on) bx_db_handed_on(s);
                } else
                    for (int64_t i = 0; i < h->desc->nfields; i++)
                        if (bx_field_ref(h->desc, i)) pile_add(&todo, s->f[i]);
            } else if (h->desc->kind == K_LIST && h->desc->refmask == LIST_REFS) {
                for (int64_t i = 0; i < ((BxList *)h)->len; i++) pile_add(&todo, ((BxList *)h)->items[i]);
            } else if (h->desc->kind == K_MAP && h->desc->refmask & 2) {
                int64_t pos = 0, key, val;
                while (bx_map_next(h, &pos, &key, &val)) pile_add(&todo, (void *)val);
            }
        }
        if (!todo.n) break;
        v = todo.v[--todo.n];
    }
    if (!todo.borrowed) free(todo.v);
    return n;
}

// Every channel that `c` holds: in its messages, and in the arguments a
// Process handle keeps.
static void links_of(BxChan *c, int what, Loop *l, Pile *live) {
    if (c->item_refs)
        for (int64_t i = 0; i < c->len; i++) {
            int64_t k = (c->head + i) % c->cap;
            if (what == LINK_COUNT && ++l->steps > l->budget) return;
            if (c->sizes[k] & 1) each_link((void *)c->buf[k], what, l, live);
        }
    if (c->loops)
        for (int64_t i = 0; i < c->rn; i++)
            if (c->rmask >> i & 1) each_link((void *)c->rargs[i], what, l, live);
}

// With loop_lock held: moves what the dead loops among `l` hold to `out`. The
// channels to start from are in `l`, with `found` at 1 for one the caller
// still holds. -1 if the budget ran out (then nothing changed), else how many
// steps went to channels that are alive.
static int64_t loop_search(Loop *l, Pile *out) {
    Pile live = {0};
    int64_t locked = 0, alive = 0;
    for (; locked < l->n && l->steps <= l->budget; locked++) {
        BxChan *at = l->v[locked].c;
        bx_lock(&at->lock);
        l->steps++;
        links_of(at, LINK_COUNT, l, NULL);
    }
    int done = l->steps <= l->budget;
    if (done) {
        for (int64_t i = 0; i < l->n; i++)
            if (all_refs(atomic_load(&l->v[i].c->refs)) != l->v[i].found) {
                l->v[i].live = 1;
                pile_add(&live, l->v[i].c);
            }
        while (live.n) {
            BxChan *at = live.v[--live.n];
            alive += 1 + at->len;
            links_of(at, LINK_LIVE, l, &live);
        }
    }
    for (int64_t i = 0; i < l->n; i++) {
        BxChan *at = l->v[i].c;
        if (done && !l->v[i].live) {
            links_of(at, LINK_OUTSIDE, NULL, NULL);
            if (at->item_refs)
                for (int64_t k = 0; k < at->len; k++) {
                    int64_t m = (at->head + k) % at->cap;
                    bx_turn_move(-(at->sizes[m] >> 1)); // as in bx_chan_free
                    pile_add(out, (void *)at->buf[m]);
                }
            __atomic_store_n(&at->len, 0, __ATOMIC_RELAXED);
            for (int64_t k = 0; k < at->rn; k++)
                if (at->rmask >> k & 1) pile_add(out, (void *)at->rargs[k]);
            bx_turn_move(-at->rsize);
            at->rn = at->rsize = 0;
        }
        if (i < locked) bx_unlock(&at->lock);
        // Last of all: once the channels before this one are unlocked, another process
        // may take the message with this one and let go of it. It isn't freed while the
        // search still has its place in it (bx_chan_free waits).
        __atomic_store_n(&at->seen, 0, __ATOMIC_RELEASE);
    }
    free(live.v);
    return done ? alive : -1;
}

// With loop_lock held: `c` is searched later, or not any more.
static void later_add(BxChan *c) {
    if (c->later) return;
    if (nlater == later_cap) {
        later_cap = later_cap ? later_cap * 2 : 64;
        later = realloc(later, sizeof(BxChan *) * (size_t)later_cap);
        if (!later) bx_fatal("out of memory");
    }
    later[nlater] = c;
    __atomic_store_n(&c->later, ++nlater, __ATOMIC_RELAXED);
}

static void later_remove(BxChan *c) {
    if (!c->later) return;
    BxChan *last = later[--nlater];
    later[c->later - 1] = last;
    last->later = c->later;
    c->later = 0;
}

// With loop_lock held: searches all of `later`. A channel that turns out to
// be alive needs no more searching: whoever lets go of what keeps it alive
// searches again.
static void later_search(Pile *out) {
    Loop l = {.budget = INT64_MAX};
    for (int64_t i = 0; i < nlater; i++) {
        int64_t w = atomic_load(&later[i]->refs);
        // Held by a process, or being freed right now: not a dead loop.
        if (all_refs(w) && all_refs(w) == inside_refs(w)) loop_add(&l, later[i], 0);
    }
    later_at = loop_search(&l, out);
    // Only now: a channel among these isn't freed before (bx_chan_free waits).
    for (int64_t i = 0; i < nlater; i++) __atomic_store_n(&later[i]->later, 0, __ATOMIC_RELEASE);
    nlater = 0;
    later_steps = 0;
    free(l.v);
}

static void drop_pile(Pile *p) {
    for (int64_t i = 0; i < p->n; i++) bx_release(p->v[i]);
    free(p->v);
}

// From a worker with nothing to do: the searches that were left for later.
static void loops_when_idle(void) {
    if (!atomic_load_explicit(&nlater, memory_order_relaxed) || !bx_trylock(&loop_lock)) return;
    Pile out = {0};
    later_search(&out);
    bx_unlock(&loop_lock);
    drop_pile(&out);
}

// Gives up one reference to a channel with `loops`: 1 if it was the last one,
// and the caller must free it.
int bx_loop_let_go(void *o) {
    BxChan *c = o;
    int locked = 0;
    int64_t w = atomic_load(&c->refs);
    for (;;) {
        // The exchange fails if anything changed since: a message with this
        // channel was sent or taken, or another process let go of it too.
        int maybe = inside_refs(w) > 0 && all_refs(w) - 1 == inside_refs(w);
        if (!maybe) {
            if (!atomic_compare_exchange_weak(&c->refs, &w, w - 1)) continue;
            break;
        }
        if (!locked) {
            bx_lock(&loop_lock);
            locked = 1;
            w = atomic_load(&c->refs);
            continue;
        }
        Pile out = {0};
        Loop l = {.budget = LOOP_BUDGET};
        loop_add(&l, c, 1); // 1: the caller's
        int64_t alive = loop_search(&l, &out);
        free(l.v);
        if (out.n) { // a dead loop
            bx_unlock(&loop_lock);
            locked = 0;
            drop_pile(&out);
            w = atomic_load(&c->refs);
            continue;
        }
        if (alive < 0) later_add(c);
        if (!atomic_compare_exchange_strong(&c->refs, &w, w - 1)) continue;
        if (alive < 0) {
            later_steps += LOOP_BUDGET;
            if (later_steps >= later_at) later_search(&out);
            bx_unlock(&loop_lock);
            drop_pile(&out);
            return 0; // others referred to it, in messages
        }
        break;
    }
    if (locked) bx_unlock(&loop_lock);
    return all_refs(w) == 1;
}

// From bx_drop (runtime.c): nothing refers to the channel any more.
void bx_chan_free(void *o, int depth, BxDying *later) {
    if (((BxHdr *)o)->desc == &NUMBER_DESC) {
        free(o);
        return;
    }
    BxChan *c = o;
    if (c->loops) {
        // In `later`, or a search is at it right now.
        if (__atomic_load_n(&c->later, __ATOMIC_ACQUIRE) || __atomic_load_n(&c->seen, __ATOMIC_ACQUIRE)) {
            bx_lock(&loop_lock);
            later_remove(c);
            bx_unlock(&loop_lock);
        }
        links_of(c, LINK_OUTSIDE, NULL, NULL);
    }
    if (c->table) bx_table_free(c->table);
    free(c->swait);
    for (int64_t i = 0; i < c->len; i++)
        if (c->item_refs) {
            int64_t k = (c->head + i) % c->cap;
            bx_turn_move(-(c->sizes[k] >> 1)); // whoever frees the channel isn't charged
            bx_release_in((void *)c->buf[k], depth, later);
        }
    free(c->buf);
    free(c->sizes);
    free(c->waiters);
    if (c->reason) {
        // It's nobody's (proc_reason): whoever frees it isn't the one it counted for.
        int64_t before = bx_turn_used();
        bx_release(c->reason);
        bx_turn_move(bx_turn_used() - before);
    }
    bx_turn_move(-c->rsize);
    for (int64_t i = 0; i < c->rn; i++)
        if (c->rmask >> i & 1) bx_release_in((void *)c->rargs[i], depth, later);
    free(c);
}

// Sends a deep copy of `v`. Never blocks.
// ---------------------------------------------------------------- time limits
//
// Every wait with a time limit is in one heap, earliest deadline first, and
// one OS timer is set to the earliest (as Go does): no timer or descriptor
// per wait, and a wait that ends early just leaves the heap.

typedef struct {
    int64_t at; // in ns, on the clock of wait_now
    BxProc *p;
} Deadline;
static Deadline *dheap;
static int64_t dlen, dcap;
static bx_lock_t dlock;

// Seeded runs: how many time-limited waits there are.
static int64_t sim_deadlines(void) {
    bx_lock(&dlock);
    int64_t n = dlen;
    bx_unlock(&dlock);
    return n;
}

static void dput(int64_t i, Deadline d) {
    dheap[i] = d;
    d.p->crefs->t_index = i;
}

static void dup_(int64_t i) {
    Deadline d = dheap[i];
    while (i > 0) {
        int64_t up = (i - 1) / 2;
        if (dheap[up].at <= d.at) break;
        dput(i, dheap[up]);
        i = up;
    }
    dput(i, d);
}

static void ddown(int64_t i) {
    Deadline d = dheap[i];
    for (;;) {
        int64_t l = 2 * i + 1, m = i;
        int64_t at = d.at;
        if (l < dlen && dheap[l].at < at) m = l, at = dheap[l].at;
        if (l + 1 < dlen && dheap[l + 1].at < at) m = l + 1;
        if (m == i) break;
        dput(i, dheap[m]);
        i = m;
    }
    dput(i, d);
}

static void dremove(int64_t i) {
    dheap[i].p->crefs->t_index = -1;
    dlen--;
    if (i == dlen) return;
    dput(i, dheap[dlen]);
    dup_(i);
    ddown(dheap[i].p->crefs->t_index);
}

// With dlock held: set the OS timer to the earliest deadline.
//
// Setting it is a system call, and on a quiet server each message's time
// limit is the earliest. So a timer already set for earlier stays: it goes
// off once with nobody's time run out, and is set again then.
static int64_t armed_at = INT64_MAX; // under dlock; INT64_MAX: not set
static void deadline_arm(int64_t now) {
    if (!dlen || armed_at <= dheap[0].at) return;
    armed_at = dheap[0].at;
    q_deadline(gkq, armed_at - now);
    if (__builtin_expect(lookout_on(), 0)) q_deadline(uq, armed_at - now);
}

// The clock of the deadlines, in nanoseconds: counted in milliseconds, a wait
// began at the start of the present one, and ended up to 1 ms early. (The
// clock of seeded runs goes in milliseconds.)
static int64_t wait_now(void) { return sim_on ? bx_time_now_ms() * 1000000 : steady_ns(); }

// The time `ms` from now: at once for 0. Beyond what an Int holds it's the
// last one there is: a wait of 292 years, which nobody will see end.
static int64_t ms_from_now(int64_t ms) {
    int64_t now = wait_now();
    return ms <= 0 ? now : ms > (INT64_MAX - now) / 1000000 ? INT64_MAX : now + ms * 1000000;
}

static void deadline_set(BxProc *p, int64_t at, int64_t fd, int64_t dir) {
    BxCRefs *c = p->crefs;
    bx_lock(&dlock);
    c->t_fd = fd;
    c->t_dir = dir;
    if (dlen == dcap) {
        dcap = dcap ? dcap * 2 : 64;
        dheap = realloc(dheap, sizeof(Deadline) * (size_t)dcap);
        if (!dheap) bx_fatal("out of memory");
    }
    atomic_store(&c->t_armed, 1);
    dput(dlen, (Deadline){at, p});
    dlen++;
    dup_(dlen - 1);
    add_io(1);
    if (c->t_index == 0) deadline_arm(wait_now());
    bx_unlock(&dlock);
}

// Ends the current timed wait: 1 if its time ran out. Under dlock, so once
// it returns the timer can't wake p any more.
static int deadline_end(BxProc *p) {
    BxCRefs *c = p->crefs;
    bx_lock(&dlock);
    if (c->t_index >= 0) {
        dremove(c->t_index);
        add_io(-1);
    }
    int a = atomic_exchange(&c->t_armed, 0);
    bx_unlock(&dlock);
    return a == 2;
}

// The running process has what it waited for, or gave up: it's on no list any more, so
// nobody can wake it. A second wake-up that came meanwhile (the time ran out just as the
// message came, before it parked) would end its next wait at once; and a wait that ends so
// stands twice in its channel's line, where a later message wakes the one that is gone.
// (process.stop's wake-up goes too, but that is seen by its flag, which was there before.)
static void woken_once(BxProc *cur) {
    uint8_t twice = ST_NOTIFIED;
    atomic_compare_exchange_strong(&cur->state, &twice, ST_RUNNING);
}

static void deadline_clear(BxProc *p) {
    deadline_end(p);
    p->crefs->t_active = 0;
}

static int deadlines_fire(void) {
    int woke = 0;
    int64_t now = wait_now();
    bx_lock(&dlock);
    while (dlen && dheap[0].at <= now) {
        BxProc *p = dheap[0].p;
        BxCRefs *c = p->crefs;
        dremove(0);
        add_io(-1);
        if (c->t_fd >= 0 && bx_simnet_is(c->t_fd)) { // a simulated socket's wait
            if (bx_simnet_take(c->t_fd, c->t_dir, p)) {
                sim_net_waits--;
                atomic_store(&c->t_armed, 2);
                add_io(-1);
                bx_wake(p);
                woke++;
            }
            continue;
        }
        if (c->t_fd >= 0) {
            // A socket wait: wake it only if it's still in the socket's
            // slot (taking it out); else the socket is waking it already.
            BxProc *exp = p;
            if (atomic_compare_exchange_strong(&fds[c->t_fd].waiter[c->t_dir], &exp, NULL) || extra_remove(&fds[c->t_fd], (int)c->t_dir, p)) {
                atomic_store(&c->t_armed, 2);
                add_io(-1); // the socket wait's
                bx_wake(p);
                woke++;
            }
            continue;
        }
        int one = 1;
        if (atomic_compare_exchange_strong(&c->t_armed, &one, 2)) {
            bx_wake(p);
            woke++;
        }
    }
    armed_at = INT64_MAX; // it went off
    deadline_arm(now);
    bx_unlock(&dlock);
    return woke;
}

// Seeded runs: wake the processes whose virtual timers or deadlines are
// due by `upto`; with -1, first move the clock to the earliest one (every
// process is waiting). Returns how many processes woke.
static int sim_fire(int64_t upto) {
    if (upto < 0) {
        int64_t next = INT64_MAX;
        for (int64_t i = 0; i < sim_ntimers; i++)
            if (sim_timers[i].at < next) next = sim_timers[i].at;
        bx_lock(&dlock);
        if (dlen && dheap[0].at < INT64_MAX && dheap[0].at / 1000000 < next) next = dheap[0].at / 1000000;
        bx_unlock(&dlock);
        int64_t net = bx_simnet_next();
        if (net < next) next = net;
        // Nothing, or a wait of centuries, past what the clock's nanoseconds hold.
        if (next > INT64_MAX / 1000000) return 0;
        if (next > sim_now) sim_ns = next * 1000000;
        upto = sim_now;
    }
    int woke = 0;
    int64_t kept = 0;
    for (int64_t i = 0; i < sim_ntimers; i++) {
        SimTimer t = sim_timers[i];
        if (t.at <= upto) {
            add_io(-1);
            bx_wake(t.p);
            woke++;
        } else {
            sim_timers[kept++] = t;
        }
    }
    sim_ntimers = kept;
    return woke + bx_simnet_fire(upto) + deadlines_fire();
}

// May a channel wake waiter `p`? No if its time ran out: the timer woke it.
static inline int claim_wake(BxProc *p) {
    BxCRefs *c = __atomic_load_n(&p->crefs, __ATOMIC_ACQUIRE);
    if (!c) return 1;
    int one = 1;
    if (atomic_compare_exchange_strong(&c->t_armed, &one, 0)) return 1;
    return atomic_load(&c->t_armed) != 2;
}

// A sender woken for a room may find it taken by one that didn't wait: it then
// waits again, in the place it had. (Keeping the room for it instead would
// make a running sender stop at every room: with 1,000 senders on one channel
// it took up to 1.7 times as long.)
//
// So each sender that begins to wait gets a number, the channel's next, and
// waits in the slot of that number (modulo the ring's size, a power of two).
// Coming back to its place, or leaving it, touches that slot only, however
// many wait. The waiting ones are between numbers `shead` and `swait_next`,
// with NULL where one has left.
enum { SWAIT_IN = 1, SWAIT_WOKEN = 2 }; // BxProc.in_swait

static inline BxProc **swait_slot(BxChan *c, uint32_t no) { return &c->swait[no & (uint32_t)(c->swcap - 1)]; }

// With c locked: the first waiting sender, taken out. There is one.
static BxProc *swait_first(BxChan *c) {
    uint32_t no = (uint32_t)c->shead;
    while (!*swait_slot(c, no)) no++;
    BxProc *p = *swait_slot(c, no);
    *swait_slot(c, no) = NULL;
    c->shead = (uint32_t)(no + 1);
    c->nswait--;
    p->in_swait = 0;
    return p;
}

// With c locked: the few that wait, with `p` in its place among them, get new
// numbers, one after the other. The ring spans every number since the one that
// waits longest, and a `send_within` that gives up takes one each time: beside a
// sender that waits for hours, the ring would grow for ever.
static void swait_again(BxChan *c, BxProc *p) {
    BxProc **nw = calloc((size_t)c->swcap, sizeof(BxProc *)), *all[2] = {p, NULL};
    if (!nw) bx_fatal("out of memory");
    uint32_t from = (uint32_t)c->shead, no = c->swait_next, mask = (uint32_t)(c->swcap - 1);
    c->shead = no;
    for (int64_t i = 0; i <= c->swcap; i++) {
        BxProc *q = i < c->swcap ? *swait_slot(c, from + (uint32_t)i) : NULL;
        if (!q && i < c->swcap) continue;
        // `p` goes before the first one with a higher number, or last.
        all[0] = p && (!q || (int32_t)(p->swait_no - q->swait_no) < 0) ? p : NULL;
        if (all[0]) p = NULL, all[0]->in_swait = SWAIT_IN;
        all[1] = q;
        for (int k = 0; k < 2; k++)
            if (all[k]) nw[(all[k]->swait_no = no++) & mask] = all[k];
    }
    free(c->swait);
    c->swait = nw;
    c->swait_next = no;
    c->nswait++;
}

// With c locked: `p` waits in the slot of its number.
static void swait_put(BxChan *c, BxProc *p) {
    uint32_t first = (uint32_t)c->shead, end = c->swait_next;
    if (!c->nswait || (int32_t)(p->swait_no - first) < 0) first = p->swait_no;
    else if (end - first > c->swcap)
        while (!*swait_slot(c, first)) first++; // those that left the front
    if (end - first > c->swcap && (c->nswait + 1) * 4 <= c->swcap) {
        swait_again(c, p);
        return;
    }
    if (end - first > c->swcap) {
        int64_t ncap = c->swcap ? c->swcap : 4;
        while (ncap < end - first) ncap *= 2;
        BxProc **old = c->swait, **nw = calloc((size_t)ncap, sizeof(BxProc *));
        if (!nw) bx_fatal("out of memory");
        for (int64_t i = 0; i < c->swcap; i++)
            if (old[i]) nw[old[i]->swait_no & (uint32_t)(ncap - 1)] = old[i];
        free(old);
        c->swait = nw;
        c->swcap = ncap;
    }
    c->shead = first;
    *swait_slot(c, p->swait_no) = p;
    c->nswait++;
    p->in_swait = SWAIT_IN;
}

// With c locked: take `p` out of c's waiting senders.
static void unwait_sender(BxChan *c, BxProc *p) {
    if (p->in_swait == SWAIT_IN) {
        *swait_slot(c, p->swait_no) = NULL;
        c->nswait--;
    }
    p->in_swait = 0;
}

// With c locked: the running process waits for room in c (it parks next).
static void wait_for_room(BxChan *c) {
    BxProc *cur = bx_current();
    if (!cur->in_swait) cur->swait_no = c->swait_next++;
    if (cur->in_swait != SWAIT_IN) swait_put(c, cur);
    __atomic_store_n(&cur->chan_wait, 1, __ATOMIC_SEQ_CST);
}

// With c locked, a message just taken: wake a sender waiting for room.
// One asked to stop is skipped (it takes itself out when it runs).
static void room_made(BxChan *c) {
    while (c->nswait > 0) {
        BxProc *w = swait_first(c);
        if (!stop_asked(w)) {
            w->in_swait = SWAIT_WOKEN;
            // (Not one whose time just ran out: that woke it, and it tries
            // once more before it leaves.)
            if (claim_wake(w)) bx_wake(w);
            return;
        }
    }
}

// A sender on a full channel(n): 1 if it must park (it's among the
// waiting senders now), 0 if it can send, 2 if it can and had waited: it keeps
// its place until the message is in. Stops it if it was asked to.
static __attribute__((noinline)) int64_t send_must_wait(BxChan *c) {
    BxProc *cur = bx_current();
    chan_lock(c);
    if (stop_asked(cur)) {
        unwait_sender(c, cur);
        // It may have been woken to fill the room there is: the next
        // sender's turn.
        if (!c->closed && c->len < c->max) room_made(c);
        bx_unlock(&c->lock);
        stop_now();
    }
    if (c->closed || c->len < c->max) {
        int64_t waited = cur->in_swait;
        if (waited == SWAIT_IN) {
            unwait_sender(c, cur);
            cur->in_swait = SWAIT_WOKEN;
        }
        bx_unlock(&c->lock);
        return waited ? 2 : 0;
    }
    wait_for_room(c);
    bx_unlock(&c->lock);
    return 1;
}

// With c locked, and a message in it: wake a process waiting for one.
static void message_ready(BxChan *c) {
    while (c->nwait > 0) {
        BxProc *w = c->waiters[c->whead];
        c->whead = (c->whead + 1) % c->wcap;
        c->nwait--;
        SET(w->in_rwait, 0); // one in a `select` is in several channels' lists
        // Woken before unlocking: a waiter that process.stop woke early must
        // take this lock before it can end, so it's never gone by now.
        // One whose time ran out is already awake: wake the next one.
        if (claim_wake(w)) {
            bx_wake(w);
            break;
        }
    }
}

// Sends a deep copy of `v`: 0. On a full channel(n), 1: the sender parks,
// then calls again (it is woken when a message is taken). With 2 in `refs`
// the sender won't use `v` again: 2 when the message took `v` itself, so the
// sender has nothing left to release.
int64_t bx_chan_send(BxChan *c, int64_t v, int64_t refs) {
    sim_maybe_yield();
    // 4: it may hold a connection or a file, the receiver's too from now on.
    if (__builtin_expect((refs & 4) != 0, 0)) {
        handed_on((void *)v);
        refs &= 3;
    }
    int64_t turn = __builtin_expect(c->max != 0, 0) ? send_must_wait(c) : 0;
    if (turn == 1) return 1;
    int64_t copy = v, size = 0, links = 0;
    int taken = 0;
    if (refs & 2) {
        // The sender is done with it: the message takes the value itself.
        // Not when it holds channels that count their messages (`loops`).
        BxHdr *h = (BxHdr *)v;
        taken = h && !(v & 1) && h->rc == 1 && !c->loops;
        refs = 1;
    }
    if (taken) {
        bx_give((void *)v, 0, &size);
        bx_turn_move(size);
    } else if (refs) {
        // The copy belongs to the message, not to the sender's memory.
        int64_t before = bx_turn_used();
        copy = (int64_t)(c->loops ? bx_deep_copy_inside((void *)v, &links) : bx_deep_copy((void *)v));
        size = bx_turn_used() - before;
        bx_turn_move(size);
    }
    if (refs) bx_own_give((void *)copy);
    chan_lock(c);
    if (c->closed) {
        int late_is_fine = c->forgives;
        bx_unlock(&c->lock);
        if (refs) {
            if (links) each_link((void *)copy, LINK_OUTSIDE, NULL, NULL);
            bx_turn_move(-size);
            if (!taken) bx_release((void *)copy); // else still the sender's
        }
        if (late_is_fine) return 0;
        bx_panic_msg("send on a closed channel");
    }
    if (__builtin_expect(c->max != 0, 0) && c->len >= c->max) { // filled meanwhile
        wait_for_room(c);
        bx_unlock(&c->lock);
        if (refs) {
            if (links) each_link((void *)copy, LINK_OUTSIDE, NULL, NULL);
            bx_turn_move(-size);
            if (!taken) bx_release((void *)copy); // else still the sender's
        }
        return 1;
    }
    if (__builtin_expect(turn != 0, 0)) bx_current()->in_swait = 0; // it had waited, and goes now
    c->item_refs = (int)refs;
    if (c->len == c->cap) {
        int64_t ncap = c->cap ? c->cap * 2 : 8;
        int64_t *nb = malloc(8 * (size_t)ncap);
        int64_t *ns = refs ? malloc(8 * (size_t)ncap) : NULL;
        if (!nb || (refs && !ns)) bx_fatal("out of memory");
        for (int64_t i = 0; i < c->len; i++) {
            nb[i] = c->buf[(c->head + i) % c->cap];
            if (ns) ns[i] = c->sizes[(c->head + i) % c->cap];
        }
        free(c->buf);
        free(c->sizes);
        c->buf = nb;
        c->sizes = ns;
        c->cap = ncap;
        c->head = 0;
    }
    if (refs) c->sizes[(c->head + c->len) % c->cap] = size * 2 + (links > 0);
    c->buf[(c->head + c->len) % c->cap] = copy;
    __atomic_store_n(&c->len, c->len + 1, __ATOMIC_RELAXED);
    message_ready(c);
    bx_unlock(&c->lock);
    return taken ? 2 : 0;
}

// From now on, what is sent on `c` once it's closed is lost in silence: the
// standard library's own, such as a pool's, whose process ends while others
// may still ask. They see that it's closed (bx_chan_over).
void bx_chan_forgives(BxChan *c) {
    chan_lock(c);
    c->forgives = 1;
    bx_unlock(&c->lock);
}

// Whether only the caller holds `c`: nobody will ever receive from it.
int64_t bx_chan_alone(BxChan *c) { return atomic_load(&c->refs) == 1; }

int64_t bx_chan_over(BxChan *c) {
    chan_lock(c);
    int over = c->closed;
    bx_unlock(&c->lock);
    return over;
}

typedef struct {
    int64_t status; // 0 = got a value, 1 = must park and retry, 2 = closed and empty
    int64_t value;
} BxRecv;

// With c locked: if the current process was asked to stop, it may still be
// among c's waiters (woken early by process.stop). Take it out, so nothing
// wakes it after it's gone.
static __attribute__((noinline)) void unwait_if_stopping(BxChan *c) {
    BxProc *cur = bx_current();
    if (!stop_asked(cur) || !cur->in_rwait) return;
    cur->in_rwait = 0;
    int64_t k = 0;
    for (int64_t i = 0; i < c->nwait; i++) {
        BxProc *w = c->waiters[(c->whead + i) % c->wcap];
        if (w != cur) c->waiters[(c->whead + k++) % c->wcap] = w;
    }
    c->nwait = k;
}

// With c locked: room for one more waiter.
static __attribute__((noinline)) void more_waiters(BxChan *c) {
    int64_t ncap = c->wcap ? c->wcap * 2 : 4;
    BxProc **nw = malloc(sizeof(BxProc *) * (size_t)ncap);
    if (!nw) bx_fatal("out of memory");
    for (int64_t i = 0; i < c->nwait; i++) nw[i] = c->waiters[(c->whead + i) % c->wcap];
    free(c->waiters);
    c->waiters = nw;
    c->wcap = ncap;
    c->whead = 0;
}

// With c locked and a message in it: takes it, and unlocks c.
static inline __attribute__((always_inline)) int64_t take_message(BxChan *c, int64_t box) {
    int64_t value = c->buf[c->head];
    int64_t links = 0, size = 0;
    if (c->item_refs) {
        size = c->sizes[c->head] >> 1;
        links = c->sizes[c->head] & 1;
    }
    c->head = (c->head + 1) % c->cap;
    __atomic_store_n(&c->len, c->len - 1, __ATOMIC_RELAXED);
    if (__builtin_expect(c->nswait > 0, 0)) room_made(c);
    bx_unlock(&c->lock);
    if (size) bx_turn_take(size); // now the receiver's
    if (links) each_link((void *)value, LINK_OUTSIDE, NULL, NULL);
    if (box) {
        if (box & 1) value = (int64_t)bx_box(value);
        else conns_given((void *)value, bx_current()->serial, 0);
    }
    return value;
}

// Takes the next message. `box`: 1, wrap an Int/Bool value as an optional; 2,
// the message may hold a connection (conns_given).
BxRecv bx_chan_recv(BxChan *c, int64_t box) {
    sim_maybe_yield();
    BxRecv r = {0, 0};
    // Closed and empty stays that way (nothing can send any more): no lock.
    if (atomic_load_explicit(&c->closed, memory_order_acquire) && __atomic_load_n(&c->len, __ATOMIC_RELAXED) == 0) {
        // A process being stopped may have been woken early, while close
        // was still waking the others: wait until close is done with it.
        if (__builtin_expect(stop_asked(bx_current()), 0)) {
            chan_lock(c);
            bx_unlock(&c->lock);
        }
        r.status = 2;
        return r;
    }
    chan_lock(c);
    // A process asked to stop may still be in the waiters: take it out.
    if (__builtin_expect(c->nwait > 0, 0)) unwait_if_stopping(c);
    if (c->len > 0) {
        if (__builtin_expect(stop_asked(bx_current()), 0)) {
            // It would take the message with it: that's for the next one.
            message_ready(c);
            bx_unlock(&c->lock);
            stop_now();
        }
        r.value = take_message(c, box);
        return r;
    }
    if (c->closed) {
        bx_unlock(&c->lock);
        r.status = 2;
        return r;
    }
    if (c->nwait == c->wcap) more_waiters(c);
    BxProc *cur = bx_current();
    if (stop_asked(cur)) {
        bx_unlock(&c->lock);
        stop_now();
    }
    c->waiters[(c->whead + c->nwait) % c->wcap] = cur;
    c->nwait++;
    cur->in_rwait = 1;
    __atomic_store_n(&cur->chan_wait, 1, __ATOMIC_SEQ_CST);
    bx_unlock(&c->lock);
    r.status = 1;
    return r;
}

// With c locked: take `p` out of c's waiters.
static void unwait(BxChan *c, BxProc *p) {
    if (!p->in_rwait) return;
    p->in_rwait = 0;
    int64_t k = 0;
    for (int64_t i = 0; i < c->nwait; i++) {
        BxProc *w = c->waiters[(c->whead + i) % c->wcap];
        if (w != p) c->waiters[(c->whead + k++) % c->wcap] = w;
    }
    c->nwait = k;
}

// ch.receive_within(ms): as bx_chan_recv, but status 3 (and none) if no
// message came within `ms` milliseconds. Called again after each park,
// like bx_chan_recv; the process's crefs remember the deadline meanwhile.
BxRecv bx_chan_recv_within(BxChan *c, int64_t box, int64_t ms) {
    BxProc *cur = bx_current();
    int first = 0, parked = 0;
    BxCRefs *cr = crefs_of(cur);
    if (cr->t_active) { // back from parking
        parked = 1;
        deadline_end(cur);
        chan_lock(c);
        unwait(c, cur);
        bx_unlock(&c->lock);
    } else {
        cr->t_active = 1;
        // Often a message is there already, and nobody needs to know what
        // time it is: the clock is read below, only if this has to wait.
        // (In seeded runs reading it is what makes time pass.)
        if (sim_on) cr->t_at = ms_from_now(ms);
        else first = 1;
    }
    BxRecv r = bx_chan_recv(c, box);
    if (r.status != 1) {
        cr->t_active = 0;
        if (parked) woken_once(cur);
        return r;
    }
    if (first) cr->t_at = ms_from_now(ms);
    if (wait_now() >= cr->t_at) {
        chan_lock(c);
        if (!cur->in_rwait) {
            // Woken in this very moment, by a message (or by close). Leaving
            // now would let that message lie there, with another process
            // still waiting for it, and the wake-up would end this process's
            // next wait at once. So: the park returns at once, and it looks
            // again.
            bx_unlock(&c->lock);
            return r;
        }
        unwait(c, cur);
        bx_unlock(&c->lock);
        SET(cur->chan_wait, 0);
        cr->t_active = 0;
        woken_once(cur);
        r.status = 3;
        r.value = 0;
        return r;
    }
    deadline_set(cur, cr->t_at, -1, 0);
    return r;
}

// ---------------------------------------------------------------- select
//
// `select { job = jobs.receive() -> ...  stop.receive() -> ... }` waits for the
// first of several channels, and takes that one's message.
//
// While it waits, the process is among the waiters of all of them. The first
// one that has something wakes it, and a second one may do so too, before it
// left: that wake-up is then for nothing, and the message would lie there with
// others still waiting for it. So, whenever it runs again, it first leaves every
// channel. Where it's no longer in the list, that channel had chosen it: if it
// takes no message there, the next one waiting gets the wake-up (message_ready).
//
// The channels are on the process's stack, two words each, the last one first
// (as bx_spawn's arguments): a channel's address, plus 1 or 2 for how its
// message is handed over (`box` of bx_chan_recv). At most 64 (the parser's
// limit): `chosen` has a bit for each.

static inline BxChan *select_chan(const int64_t *of, int64_t n, int64_t i) {
    return (BxChan *)(of[(n - 1 - i) * 2] & ~(int64_t)3);
}

// Out of the waiters of the first `in` channels: those that had chosen it.
static uint64_t select_leave(BxProc *cur, const int64_t *of, int64_t n, int64_t in) {
    uint64_t chosen = 0;
    for (int64_t i = 0; i < in; i++) {
        BxChan *c = select_chan(of, n, i);
        int64_t k = 0;
        chan_lock(c);
        for (int64_t j = 0; j < c->nwait; j++) {
            BxProc *w = c->waiters[(c->whead + j) % c->wcap];
            if (w != cur) c->waiters[(c->whead + k++) % c->wcap] = w;
        }
        if (k == c->nwait) chosen |= 1ull << i;
        c->nwait = k;
        bx_unlock(&c->lock);
    }
    SET(cur->chan_wait, 0);
    woken_once(cur);
    return chosen;
}

// The channels that chose it wake another one, if there's a message.
static __attribute__((noinline)) void select_pass_on(const int64_t *of, int64_t n, uint64_t chosen) {
    for (int64_t i = 0; i < n; i++) {
        if (!(chosen >> i & 1)) continue;
        BxChan *c = select_chan(of, n, i);
        chan_lock(c);
        if (c->len > 0) message_ready(c);
        bx_unlock(&c->lock);
    }
}

// Whether one of the first `upto` channels has something by now.
static inline int select_upper(const int64_t *of, int64_t n, int64_t upto) {
    for (int64_t i = 0; i < upto; i++) {
        BxChan *c = select_chan(of, n, i);
        if (__atomic_load_n(&c->len, __ATOMIC_RELAXED) > 0 || atomic_load_explicit(&c->closed, memory_order_acquire)) return 1;
    }
    return 0;
}

// The first of the `n` channels that has a message or is closed: `status` is
// its number + 2, `value` the message (0: closed and empty). Status 1: it must
// park, and call again. When `ms` have passed (-1: no limit), n + 2.
BxRecv bx_select(const int64_t *of, int64_t n, int64_t ms) {
    sim_maybe_yield();
    BxProc *cur = bx_current();
    BxCRefs *cr = cur->crefs;
    uint64_t chosen = 0;
    int late = 0;
    if (cr && cr->selecting) { // back from parking
        cr->selecting = 0;
        if (cr->t_active) deadline_end(cur);
        chosen = select_leave(cur, of, n, n);
    }
    for (;;) {
        if (__builtin_expect(stop_asked(cur), 0)) {
            if (chosen) select_pass_on(of, n, chosen);
            cr->t_active = 0;
            stop_now();
        }
        for (int64_t i = 0; i < n; i++) {
            BxChan *c = select_chan(of, n, i);
            // Nothing in it: no lock. (Whoever sends later finds this process
            // among the waiters, or it finds the message there, below.)
            int closed = atomic_load_explicit(&c->closed, memory_order_acquire);
            if (!closed && __atomic_load_n(&c->len, __ATOMIC_RELAXED) == 0) continue;
            BxRecv r = {i + 2, 0};
            int64_t box = 0;
            chan_lock(c);
            // An upper line that got something meanwhile goes first: whoever
            // sent there and then here must not see this one win. (What it did
            // before is visible now, by this lock.)
            if (i > 0 && (c->len > 0 || c->closed) && select_upper(of, n, i)) {
                bx_unlock(&c->lock);
                i = -1;
                continue;
            }
            if (c->len > 0) {
                box = of[(n - 1 - i) * 2] & 3;
                r.value = take_message(c, 0);
            } else {
                closed = c->closed;
                bx_unlock(&c->lock);
                if (!closed) continue; // another one was quicker
            }
            // Before the box: making one can end the process, at its memory limit.
            if (__builtin_expect(chosen != 0, 0)) select_pass_on(of, n, chosen);
            if (box & 1) r.value = (int64_t)bx_box(r.value);
            else if (box) conns_given((void *)r.value, cur->serial, 0);
            if (cr) cr->t_active = 0;
            return r;
        }
        if (chosen) select_pass_on(of, n, chosen);
        chosen = 0;
        if (!cr) cr = crefs_of(cur);
        // The clock is read only if it has to wait, as for a receiver.
        if (ms >= 0 && !cr->t_active) {
            cr->t_active = 1;
            cr->t_at = ms_from_now(ms);
        }
        if (late) {
            cr->t_active = 0;
            return (BxRecv){n + 2, 0};
        }
        if (cr->t_active && wait_now() >= cr->t_at) {
            // Once more, now that the time is up: a message that was there
            // in time is taken.
            late = 1;
            continue;
        }
        int64_t in = 0;
        while (in < n) {
            BxChan *c = select_chan(of, n, in);
            chan_lock(c);
            if (c->len > 0 || c->closed) break; // it came just now
            if (c->nwait == c->wcap) more_waiters(c);
            c->waiters[(c->whead + c->nwait) % c->wcap] = cur;
            c->nwait++;
            bx_unlock(&c->lock);
            in++;
        }
        if (in < n) {
            bx_unlock(&select_chan(of, n, in)->lock);
            chosen = select_leave(cur, of, n, in);
            continue;
        }
        __atomic_store_n(&cur->chan_wait, 1, __ATOMIC_SEQ_CST);
        cr->selecting = 1;
        if (cr->t_active) deadline_set(cur, cr->t_at, -1, 0);
        return (BxRecv){1, 0};
    }
}

// ch.send_within(v, ms): as bx_chan_send, but 3 if the channel stayed full
// for `ms` milliseconds: then nothing was sent, and `v` is still the
// sender's. Called again after each park; its place among those waiting
// stays.
int64_t bx_chan_send_within(BxChan *c, int64_t v, int64_t refs, int64_t ms) {
    BxProc *cur = bx_current();
    int first = 0, parked = 0;
    BxCRefs *cr = crefs_of(cur);
    if (cr->t_active) { // back from parking
        parked = 1;
        deadline_end(cur);
    } else {
        cr->t_active = 1;
        // The clock is read only if it has to wait, as for a receiver.
        if (sim_on) cr->t_at = ms_from_now(ms);
        else first = 1;
    }
    int64_t r = bx_chan_send(c, v, refs);
    if (r != 1) {
        cr->t_active = 0;
        if (parked) woken_once(cur);
        return r;
    }
    if (first) cr->t_at = ms_from_now(ms);
    if (wait_now() >= cr->t_at) {
        chan_lock(c);
        if (cur->in_swait != SWAIT_IN) { // woken in this very moment, as above
            bx_unlock(&c->lock);
            return r;
        }
        unwait_sender(c, cur);
        bx_unlock(&c->lock);
        SET(cur->chan_wait, 0);
        cr->t_active = 0;
        woken_once(cur);
        return 3;
    }
    deadline_set(cur, cr->t_at, -1, 0);
    return r;
}

// time.sleep: wait in the deadline heap, as a channel waiter does, so
// process.stop can wake it early (nothing else holds on to it meanwhile).
void bx_time_sleep_register(int64_t ms) {
    BxProc *p = bx_current();
    if (stop_asked(p)) stop_now();
    BxCRefs *c = crefs_of(p);
    c->t_active = 1;
    deadline_set(p, ms_from_now(ms), -1, 0);
    __atomic_store_n(&p->chan_wait, 1, __ATOMIC_SEQ_CST);
    SET(p->waiting_on, 1);
}

// After the park: out of the heap; stop now if that's why it woke.
void bx_time_sleep_done(void) {
    BxProc *p = bx_current();
    deadline_clear(p);
    if (stop_asked(p)) stop_now();
}

// A time limit on a socket read or write (net.read_within): the socket
// waits of this operation, until bx_io_unlimit, end by `ms` from now.
void bx_io_limit(int64_t ms) {
    BxCRefs *c = crefs_of(bx_current());
    c->t_active = 2;
    c->t_at = ms_from_now(ms);
}

// From bx_fd_wait, about to park on a socket: arm the limit, if any.
static void io_limit_arm(BxProc *p, int64_t fd, int64_t dir) {
    if (p->crefs->t_active == 2) deadline_set(p, p->crefs->t_at, fd, dir);
}

// How many milliseconds are left of the limit; 0 without one.
static int64_t io_limit_left(BxProc *p) {
    return p->crefs && p->crefs->t_active == 2 ? (p->crefs->t_at - wait_now()) / 1000000 + 1 : 0;
}

// After parking in a limited operation: 1 if its time ran out (the
// operation is over; the caller gives none), 0 to retry.
int64_t bx_io_timed_out(void) {
    BxProc *p = bx_current();
    BxCRefs *c = p->crefs;
    if (!c || c->t_active != 2) return 0;
    if (!deadline_end(p)) return 0;
    c->t_active = 0;
    return 1;
}

void bx_io_unlimit(void) {
    BxProc *p = bx_current();
    BxCRefs *c = p->crefs;
    if (!c || c->t_active != 2) return;
    deadline_end(p);
    c->t_active = 0;
}

void bx_chan_close(BxChan *c) {
    chan_lock(c);
    BxProc **ws = c->waiters;
    int64_t n = c->nwait, h = c->whead, cap = c->wcap;
    c->waiters = NULL;
    c->nwait = c->wcap = c->whead = 0;
    atomic_store_explicit(&c->closed, 1, memory_order_release);
    // Senders waiting for room: they find it closed (and panic, as any
    // send on a closed channel does).
    while (c->nswait > 0) {
        BxProc *w = swait_first(c);
        if (!stop_asked(w) && claim_wake(w)) bx_wake(w);
    }
    // Woken before the lock is let go: a waiter that process.stop woke early
    // takes this lock before it can end (bx_chan_recv), so it's still there.
    WakeBatch batch = {0};
    for (int64_t i = 0; i < n; i++) {
        BxProc *w = ws[(h + i) % cap];
        SET(w->in_rwait, 0);
        if (claim_wake(w)) wake_later(&batch, w);
    }
    wake_rest(&batch);
    bx_unlock(&c->lock);
    free(ws);
}

// A new Process handle: one reference for the handle, one for the process.
// It keeps its own copy of the arguments (laid out as for bx_spawn), if
// anything in the program can start a process again.
static void *proc_handle_new(BxProc *p, void *fn, int64_t n, int64_t refmask, int64_t *stack, int64_t ret_ref) {
    BxChan *c = bx_chan_new();
    atomic_store(&c->refs, 2);
    c->proc = p; // not started yet: nothing else can see it
    if (!bx_opt_restarts) return c;
    int64_t before = bx_turn_used();
    c->rfn = fn;
    c->rn = n;
    c->rmask = refmask;
    c->rret = ret_ref;
    for (int64_t i = 0; i < n; i++) {
        int64_t v = stack[(n - 1 - i) * 2];
        int64_t links = 0;
        c->rargs[i] = refmask >> i & 1 ? (int64_t)bx_deep_copy_inside((void *)v, &links) : v;
        if (refmask >> i & 1) bx_own_give((void *)c->rargs[i]);
        // Its process may send this handle to a channel it was given.
        if (links) c->loops = 1;
    }
    c->rsize = bx_turn_used() - before;
    bx_turn_move(c->rsize);
    return c;
}

// process.restart: the same function, with the arguments it first had.
void *bx_proc_restart(void *p) {
    BxChan *c = p;
    if (!c->rfn) bx_panic_msg("this Process can't be restarted: it comes from process.current(), not from `spawn`");
    int64_t stack[16];
    for (int64_t i = 0; i < c->rn; i++) {
        int64_t v = c->rargs[i];
        // A copy: any number of processes may hold this handle, and only its
        // owner may count a value's references. bx_spawn_h releases it.
        if (c->rmask >> i & 1) v = (int64_t)bx_deep_copy((void *)v);
        stack[(c->rn - 1 - i) * 2] = v;
    }
    return bx_spawn_h(c->rfn, c->rn, c->rmask, stack, c->rret);
}

// A process ended: tell whoever holds its Process handle, and why.
static void names_forget(BxChan *h, int32_t node);
static bx_lock_t names_lock; // see "names" below

// What else has to be put right when a process crashes, or ends with `undoes`
// (sqlite.c), or NULL. `well`: it ended normally.
void (*_Atomic bx_on_crash)(uint64_t serial, int well);

static void proc_ended(BxProc *p) {
    BxChan *c = proc_done(p);
    if (!c) return;
    bx_lock(&stop_lock);
    SET(c->proc, NULL); // binx top looks at it
    bx_unlock(&stop_lock);
    bx_chan_close(c);
    // Read under the lock (see bx_proc_register): it was closed just above,
    // so a register that comes later sees it closed.
    bx_lock(&names_lock);
    int named = c->named;
    bx_unlock(&names_lock);
    if (named) names_forget(c, 0); // after bx_crash set c->reason: whoever sees it closed reads it
    bx_release(c);
}

// ---------------------------------------------------------------- names
//
// channel_named("mailer") and process.register: a small table from names to
// channels and to Process handles, shared by all processes. A named channel
// lives as long as the program (so messages sent while its process restarts
// wait in it); a process's name goes when the process ends.

typedef struct Name {
    struct Name *next;
    BxChan *c;
    int64_t type; // a channel's item type (check::type_id); -1 for a process
    int32_t node; // in a seeded run: each simulated machine has its own names
    size_t len;
    char name[];
} Name;

#define NAME_BUCKETS 256
static Name *names[NAME_BUCKETS];

// The machine whose names these are. The standard library's own ("binx.") are everybody's:
// http.fake answers on every node.
static int32_t name_node(const BxStr *n, int64_t type) {
    return type != -1 && n->len > 5 && memcmp(n->data, "binx.", 5) == 0 ? 0 : bx_sim_node_current();
}

static Name **name_slot(const BxStr *n, int64_t type) {
    int32_t node = name_node(n, type);
    uint64_t h = 0xcbf29ce484222325;
    for (int64_t i = 0; i < n->len; i++) h = (h ^ (uint8_t)n->data[i]) * 0x100000001b3;
    if (type == -1) h = ~h; // processes and channels have names of their own
    Name **at = &names[h % NAME_BUCKETS];
    while (*at && !((*at)->len == (size_t)n->len && (*at)->node == node && ((*at)->type == -1) == (type == -1) &&
                    memcmp((*at)->name, n->data, (size_t)n->len) == 0))
        at = &(*at)->next;
    return at;
}

static Name *name_new(const BxStr *n, BxChan *c, int64_t type) {
    Name *e = malloc(sizeof(Name) + (size_t)n->len);
    if (!e) bx_fatal("out of memory");
    e->next = NULL;
    e->c = c;
    e->type = type;
    e->node = name_node(n, type);
    e->len = (size_t)n->len;
    memcpy(e->name, n->data, (size_t)n->len);
    return e;
}

void *bx_chan_named(const BxStr *name, int64_t refs, int64_t type) {
    (void)refs;
    bx_lock(&names_lock);
    Name **at = name_slot(name, type);
    if (*at) {
        BxChan *c = (*at)->c;
        if ((*at)->type != type) {
            bx_unlock(&names_lock);
            char msg[300];
            snprintf(msg, sizeof msg, "the channel named \"%.*s\" carries another type of message",
                     (int)(name->len > 200 ? 200 : name->len), name->data);
            bx_panic_msg(msg);
        }
        atomic_fetch_add(&c->refs, 1);
        bx_unlock(&names_lock);
        return c;
    }
    BxChan *c = bx_chan_new();
    atomic_store(&c->refs, 2); // the table's, and the caller's
    *at = name_new(name, c, type);
    bx_unlock(&names_lock);
    return c;
}

// process.register: false if a running process already has the name.
int64_t bx_proc_register(void *h, const BxStr *name) {
    BxChan *c = h;
    bx_lock(&names_lock);
    // Under the lock, as names_forget reads `named` and proc_ended closes
    // the handle first: either this sees it closed, or the end sees `named`.
    if (atomic_load(&c->closed)) {
        bx_unlock(&names_lock);
        return 0; // it has ended: nothing to find
    }
    Name **at = name_slot(name, -1);
    BxChan *past = NULL;
    if (*at) {
        int mine = (*at)->c == c;
        if (mine || !atomic_load(&(*at)->c->closed)) {
            bx_unlock(&names_lock);
            return mine;
        }
        // Its process has ended, and hasn't taken its names out yet (names_forget).
        past = (*at)->c;
        (*at)->c = c;
    }
    atomic_fetch_add(&c->refs, 1);
    c->named = 1;
    if (!past) *at = name_new(name, c, -1);
    bx_unlock(&names_lock);
    if (past) bx_release(past);
    return 1;
}

void *bx_proc_named(const BxStr *name) {
    bx_lock(&names_lock);
    Name *e = *name_slot(name, -1);
    BxChan *c = e ? e->c : NULL;
    // Ended, but its name not yet removed (proc_ended closes, then
    // forgets): the name already went.
    if (c && atomic_load_explicit(&c->closed, memory_order_acquire)) c = NULL;
    if (c) atomic_fetch_add(&c->refs, 1);
    bx_unlock(&names_lock);
    return c;
}

void bx_proc_unregister(const BxStr *name) {
    bx_lock(&names_lock);
    Name **at = name_slot(name, -1);
    Name *e = *at;
    if (e) *at = e->next;
    bx_unlock(&names_lock);
    if (e) {
        bx_release(e->c);
        free(e);
    }
}

// A named process ended: its names go. Or, with no process, all those of `node`, which
// crashed: what waited in its channels was in its memory.
static void names_forget(BxChan *h, int32_t node) {
    Name *gone = NULL;
    bx_lock(&names_lock);
    for (int b = 0; b < NAME_BUCKETS; b++) {
        Name **at = &names[b];
        while (*at) {
            if (h ? (*at)->c == h && (*at)->type == -1 : (*at)->node == node) {
                Name *e = *at;
                *at = e->next;
                e->next = gone;
                gone = e;
            } else {
                at = &(*at)->next;
            }
        }
    }
    bx_unlock(&names_lock);
    while (gone) {
        Name *e = gone;
        gone = e->next;
        bx_release(e->c);
        free(e);
    }
}

void bx_sim_names_gone(int32_t node) { names_forget(NULL, node); }

// Takes `p` off the socket it waits on, if it still does, and wakes it: as
// if something had happened there. Whoever takes it out wakes it, so it's
// woken once: an event, its time limit, or this.
static void stop_wait(BxProc *p) {
    int64_t at = atomic_load(&p->crefs->s_wait);
    if (at < 0) return;
    int64_t fd = at >> 1;
    int dir = (int)(at & 1);
    if (bx_simnet_is(fd)) {
        if (!bx_simnet_take(fd, dir, p)) return;
        sim_net_waits--;
    } else {
        FdSlot *s = &fds[fd];
        BxProc *exp = p;
        if (!atomic_compare_exchange_strong(&s->waiter[dir], &exp, NULL) && !extra_remove(s, dir, p)) return;
        if (PEEK(s->quiet)) atomic_fetch_sub(&quiet_waits, 1);
    }
    add_io(-1);
    bx_wake(p);
}

// `p`, running, is about to wait on a socket. Asked to stop meanwhile, by one
// that didn't see this yet: then its wait is over already.
static void remember_wait(BxProc *p, int64_t fd, int64_t dir) {
    atomic_store(&p->crefs->s_wait, fd * 2 + dir);
    if (atomic_load(&p->crefs->stop)) stop_wait(p);
}

// process.stop: ask the process to stop, with `reason` (a String, or none).
// It stops at its next function call or loop turn, at once if it's waiting
// on a channel or a socket, or sleeping. Stopping a process that has ended
// does nothing.
// Asks p to stop with `reason`, which becomes p's: the caller gives a copy
// nobody else holds, made before taking stop_lock (allocating can stop the
// caller itself). Under stop_lock; p has crefs. 0 if it was already asked
// (`reason` is still the caller's). Stopping the running process itself is the
// caller's job (stop_now, after unlocking).
static int stop_locked(BxProc *p, BxStr *reason) {
    if (atomic_load(&p->crefs->stop)) return 0;
    p->crefs->stop_reason = reason;
    atomic_store(&p->crefs->stop, 1);
    if (p == bx_current()) return 1;
    // See commit_park: parked on a channel, it's woken; on its way to
    // parking on one, it's notified, so its park is cancelled.
    for (;;) {
        uint8_t s = atomic_load(&p->state);
        if (s == ST_CHAN_WAIT) {
            if (atomic_compare_exchange_strong(&p->state, &s, ST_RUNNING)) {
                add_active(1);
                enqueue(p);
                return 1;
            }
        } else if (s == ST_RUNNING && __atomic_load_n(&p->chan_wait, __ATOMIC_SEQ_CST)) {
            if (atomic_compare_exchange_strong(&p->state, &s, ST_NOTIFIED)) return 1;
        } else {
            break;
        }
    }
    stop_wait(p);
    {
        for (int i = 0; i < nworkers; i++) {
            BxWorker *w = &workers[i];
            if (PEEK(w->current) == p) { // running: make its next check fail
                atomic_store_explicit(&w->preempt, 1, memory_order_relaxed);
                __atomic_store_n(&w->limit, (int64_t)-1, __ATOMIC_RELAXED);
            }
        }
    }
    return 1;
}

void bx_proc_stop(void *h, void *reason) {
    BxChan *c = h;
    int64_t before = bx_turn_used();
    void *own = bx_deep_copy(reason); // see stop_locked
    int64_t size = bx_turn_used() - before;
    bx_own_give(own);
    bx_lock(&stop_lock);
    BxProc *p = c->proc;
    int asked = p && p->crefs && stop_locked(p, own);
    int self = asked && p == bx_current();
    bx_unlock(&stop_lock);
    if (!asked) bx_release(own);
    else bx_turn_move(size); // the other's now
    if (self) stop_now(); // stopping itself: now
}

// ---------------------------------------------------------------- process.stats

static struct timespec stats_started_at;
static int64_t top_rss(void);

// process.stats(): what the scheduler already counts, read without locks
// (each number is exact, together they're a snapshot taken over a few
// nanoseconds). The order matches `Stats` in std/process.bx.
typedef struct {
    int64_t started, ended, crashed, stopped, ready, waiting;
} Counts;

static Counts counts_now(void) {
    int64_t started = 0, ended = 0, crashed = 0, stopped = 0, ready = 0, waiting = 0;
    for (int i = 0; i < nworkers; i++) {
        BxWorker *w = &workers[i];
        started += atomic_load_explicit(&w->n_started, memory_order_relaxed);
        ended += atomic_load_explicit(&w->n_ended, memory_order_relaxed);
        crashed += atomic_load_explicit(&w->n_crashed, memory_order_relaxed);
        stopped += atomic_load_explicit(&w->n_stopped, memory_order_relaxed);
        ready += __atomic_load_n(&w->qlen, __ATOMIC_RELAXED);
        waiting += atomic_load_explicit(&w->n_io, memory_order_relaxed);
    }
    return (Counts){started, ended, crashed, stopped, ready, waiting < 0 ? 0 : waiting};
}

void *bx_proc_stats(void) {
    Counts c = counts_now();
    int64_t up;
    if (sim_on) {
        up = sim_ns / 1000000;
    } else {
        struct timespec now;
        clock_gettime(CLOCK_MONOTONIC, &now);
        up = (now.tv_sec - stats_started_at.tv_sec) * 1000 + (now.tv_nsec - stats_started_at.tv_nsec) / 1000000;
    }
    int64_t v[] = {1 + c.started - c.ended, c.started, c.crashed, c.stopped, c.ready, c.waiting, nworkers,
                   top_rss(), up};
    int64_t n = (int64_t)(sizeof v / sizeof v[0]);
    BxList *l = bx_list_new(LIST_VALS, n);
    memcpy(l->items, v, sizeof v);
    return l;
}

// ---------------------------------------------------------------- process values

// process.put / process.get: the running process's values, as a list
// (key, value, key, value...). bx_proc_locals gives a reference to them
// (an empty list when there are none); bx_proc_set_locals replaces them.
void *bx_proc_locals(void) {
    BxProc *p = bx_current();
    if (p->crefs && p->crefs->locals) return bx_retain(p->crefs->locals);
    return bx_list_new(LIST_REFS, 0);
}

void bx_proc_set_locals(void *l) {
    BxProc *p = bx_current();
    BxList *list = l;
    if (!list->len && !p->crefs) return;
    BxCRefs *c = crefs_of(p);
    if (c->locals) bx_release(c->locals);
    c->locals = list->len ? bx_retain(list) : NULL;
}

// process.current: the running process's own handle (made the first time).
void *bx_proc_self(void) {
    BxProc *p = bx_current();
    crefs_of(p);
    if (!p->crefs->done) {
        BxChan *c = bx_chan_new(); // its one reference: let go in proc_ended
        bx_lock(&stop_lock);
        SET(c->proc, p);
        p->crefs->done = c;
        bx_unlock(&stop_lock);
    }
    bx_retain(p->crefs->done);
    return p->crefs->done;
}

// Did the process end because process.stop asked it to? (Once it ended.)
int64_t bx_proc_ended(void *h) {
    return atomic_load_explicit(&((BxChan *)h)->closed, memory_order_acquire);
}

int64_t bx_proc_stopped(void *h) {
    BxChan *c = h;
    return atomic_load_explicit(&c->closed, memory_order_acquire) && c->stopped;
}

// Was it stopped by a memory limit, its own or its group's? That's a fault,
// which a supervisor restarts, and not somebody's decision.
int64_t bx_proc_over_memory(void *h) {
    BxChan *c = h;
    return atomic_load_explicit(&c->closed, memory_order_acquire) && c->stopped == 2;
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
    return bx_deep_copy(c->reason); // many processes may ask: each gets its own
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
    int64_t owner; // whose function it is (acts.c)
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

// The same as frame_info, for what happens often: the functions are in the
// order of their code, so it can halve its way there.
static int frames_sorted; // bx_frames_check: a linker could have moved some

void bx_frames_check(void) {
    frames_sorted = 1;
    for (int64_t i = 1; i < bx_frame_count; i++)
        if (bx_frame_table[i].start < bx_frame_table[i - 1].end) frames_sorted = 0;
}

static const FrameInfo *frame_find(uintptr_t pc) {
    if (!frames_sorted) return frame_info(pc);
    int64_t lo = 0, hi = bx_frame_count;
    while (lo < hi) {
        int64_t mid = (lo + hi) / 2;
        if (pc > bx_frame_table[mid].end) lo = mid + 1;
        else hi = mid;
    }
    if (lo < bx_frame_count && pc > bx_frame_table[lo].start && pc <= bx_frame_table[lo].end) return &bx_frame_table[lo];
    return NULL;
}

// Who is acting (acts.c): the nearest function that isn't the standard
// library's, and the standard module it went through (its owner: below 0;
// 0 when none).
enum { NOBODYS = -1000 }; // a function the compiler made (src/behaviour.rs): no step at all
void bx_acting(int64_t *owner, int64_t *through) {
    BxProc *p = bx_tls_worker ? bx_tls_worker->current : NULL;
    *owner = p ? p->owner : 0;
    *through = 0;
    if (!p) return;
    uint64_t *f = __builtin_frame_address(0);
    uintptr_t pc = 0;
    while (f && !on_stack(p, f)) {
        pc = (uintptr_t)f[1];
        f = (uint64_t *)f[0];
    }
    for (; f && on_stack(p, f); pc = (uintptr_t)f[1], f = (uint64_t *)f[0]) {
        const FrameInfo *fi = frame_find(pc);
        if (!fi) continue;
        if (fi->owner >= 0) {
            *owner = fi->owner;
            return;
        }
        if (fi->owner != NOBODYS) *through = fi->owner;
    }
}


// A panic (overflow, bad index, ...): as in Erlang, it stops only the
// process it happened in. Its frames' references are released and the
// sockets it was using are closed, so a crash leaks nothing much (only
// temporaries of the expression being evaluated). A panic in main ends the
// program, as before.
// Strings a panic owns (bx_panic's message, a compute check's location):
// bx_crash uses them, then releases them before the process is cleaned up.
static _Thread_local void *crash_owned[2];

void bx_crash_own(void *a, void *b) {
    crash_owned[0] = a;
    crash_owned[1] = b;
}

static void bx_crash_release_owned(void) {
    for (int i = 0; i < 2; i++) {
        if (crash_owned[i]) bx_release(crash_owned[i]);
        crash_owned[i] = NULL;
    }
}

void bx_unix_closed(int64_t fd); // unix.c

// The process `p` ends: closes the connections and files it used last, all
// of them or, when it ended normally, those it forgot (bx_fd_forgotten).
static void close_what_it_used(BxProc *p) {
    // TLS sessions first: closing one closes its socket too.
    if (bx_tls_cleanup) bx_tls_cleanup(p->serial);
    int64_t hi = atomic_load(&fd_hi);
    for (int64_t fd = 0; fd <= hi && fd < nfds; fd++) {
        if (!bx_fd_claim(fd, p->serial)) continue;
        bx_fd_retire(fd);
        bx_unix_closed(fd);
        bx_fd_unused(fd);
        bx_fd_forget(fd);
        close((int)fd);
    }
    if (sim_on) bx_simnet_crashed(p->serial);
    if (bx_fs_cleanup) bx_fs_cleanup(p->serial);
}

// ---- the last crashes, for binx top
//
// The kind and the line of each, and how often: never its message, which can
// hold what the program works with.
typedef struct {
    int64_t at, times; // the last one, in ms (steady_ns)
    char where[200];    // "file.bx:7", or "". A copy: the text may be the process's own, and go with it
    const char *in;     // the function, when there's no line
    char what[64];
} TopCrash;
enum { TOP_CRASHES = 16 };
static TopCrash top_crashes[TOP_CRASHES];
static bx_lock_t top_crash_lock = BX_LOCK_INIT;
_Thread_local int bx_crash_words;

// The part of `msg` that says the kind.
static void crash_kind(char *out, size_t cap, const char *msg, size_t len) {
    int words = bx_crash_words;
    bx_crash_words = WORDS_RUNTIME;
    size_t n = 0;
    if (words == WORDS_WRITTEN) {
        while (n < len && n + 1 < cap && msg[n] != '\n') n++;
    } else if (words == WORDS_RUNTIME) {
        // "300 doesn't fit in a byte", "index out of bounds: the index is 7".
        while (len && (*msg == '-' || *msg == ' ' || (*msg >= '0' && *msg <= '9'))) msg++, len--;
        while (n < len && n + 1 < cap && !strchr(":,(\"`'\n0123456789", msg[n])) n++;
        // (An apostrophe inside a word is no quote.)
        while (n && n + 1 < len && n + 1 < cap && msg[n] == '\'' && msg[n + 1] == 't') {
            n++;
            while (n < len && n + 1 < cap && !strchr(":,(\"`'\n0123456789", msg[n])) n++;
        }
        while (n && msg[n - 1] == ' ') n--;
    }
    if (!n) msg = "panic", n = 5;
    memcpy(out, msg, n);
    out[n] = 0;
}

static void top_crash(const char *msg, size_t len, const BxStr *where, const FrameInfo *in) {
    if (!bx_opt_top) return;
    TopCrash c = {steady_ns() / 1000000, 1, "", in ? in->name : NULL, ""};
    size_t n = 0;
    while (where && n < (size_t)where->len && n + 1 < sizeof c.where && where->data[n] != '\n') c.where[n] = where->data[n], n++;
    crash_kind(c.what, sizeof c.what, msg, len);
    bx_lock(&top_crash_lock);
    // The same one again, or in place of the one that's longest ago.
    TopCrash *to = &top_crashes[0];
    for (int i = 0; i < TOP_CRASHES; i++) {
        TopCrash *t = &top_crashes[i];
        if (t->times && !strcmp(t->where, c.where) && t->in == c.in && !strcmp(t->what, c.what)) {
            c.times += t->times;
            to = t;
            break;
        }
        if (t->at < to->at) to = t;
    }
    *to = c;
    bx_unlock(&top_crash_lock);
}

// The most of a panic's message that `wait()` gives: it's all printed.
enum { LONGEST_REASON = 16 * 1024 };

// All of a text to the error output. (`%.*s` would end at a zero byte in it.)
static void err_out(const char *p, int64_t n) { fwrite(p, 1, (size_t)n, stderr); }

// A message in pieces, written at once: processes that crash at the same moment
// wrote theirs into each other, and a line named another one's place.
typedef struct {
    const char *p;
    size_t n;
} Piece;

static void err_whole(const Piece *pieces, int count) {
    char few[2048], *all = few;
    size_t n = 0;
    for (int i = 0; i < count; i++) n += pieces[i].n;
    if (n > sizeof few && !(all = malloc(n))) { // no memory: in pieces, then
        for (int i = 0; i < count; i++) err_out(pieces[i].p, (int64_t)pieces[i].n);
        return;
    }
    n = 0;
    for (int i = 0; i < count; i++) memcpy(all + n, pieces[i].p, pieces[i].n), n += pieces[i].n;
    bx_out(2, all, n);
    if (all != few) free(all);
}
#define PIECE(s) {s, sizeof(s) - 1}

_Noreturn void bx_crash(const char *msg, size_t len, const BxStr *where) {
    BxWorker *w = bx_tls_worker;
    BxProc *p = w ? w->current : NULL;
    if (w) bx_ws_let_go(w); // before what it owned closes
    // From here (C, on the worker's stack) to the process's newest frame:
    // `pc` is where the code of the frame at `f` was when the panic began.
    uint64_t *f = __builtin_frame_address(0);
    uintptr_t pc = 0;
    if (p)
        while (f && !on_stack(p, f)) {
            pc = (uintptr_t)f[1];
            f = (uint64_t *)f[0];
        }
    if (crash_pc) {
        pc = crash_pc;
        crash_pc = 0;
    }
    // The newest frame the table knows (stack growth runs before a frame exists), of a
    // function that somebody wrote.
    const FrameInfo *top = NULL;
    if (p)
        for (uint64_t *g = f, *pg = (uint64_t *)pc; g && on_stack(p, g) && !top; pg = (uint64_t *)g[1], g = (uint64_t *)g[0])
            if ((top = frame_info((uintptr_t)pg)) && !top->name[0]) top = NULL; // the compiler's own: a `filter`
    // Asked to stop (process.stop): not a bug, so no panic report.
    // Acquire: the reason was written before the flag (stop_locked).
    int stopping = p && p->crefs && atomic_load_explicit(&p->crefs->stop, memory_order_acquire);
    if (stopping && p->crefs->mem_over) { // over its memory limit, or its group's
        if (!p->crefs->stop_reason) p->crefs->stop_reason = mem_over_reason(p);
        if (!p->is_main) {
            BxStr *why = p->crefs->stop_reason;
            fflush(stdout);
            err_whole((Piece[]){PIECE("process stopped: "), {why->data, (size_t)why->len}, PIECE("\n")}, 3);
            top_crash("over its memory limit", 21, NULL, top);
        }
    }
    fflush(stdout);
    if (stopping && p->is_main) {
        BxStr *why = p->crefs->stop_reason;
        if (why) fputs("stopped: ", stderr), err_out(why->data, why->len), fputc('\n', stderr);
        else fprintf(stderr, "stopped\n");
        bx_exit_panic();
    }
    if (!stopping) {
        Piece said[8] = {PIECE("panic: "), {msg, len}};
        int n = 2;
        if (where) {
            // "file.bx:line", then (after a newline) the code and how to fix it.
            const char *nl = memchr(where->data, '\n', (size_t)where->len);
            size_t first = nl ? (size_t)(nl - where->data) : (size_t)where->len;
            said[n++] = (Piece)PIECE(" (at ");
            said[n++] = (Piece){where->data, first};
            said[n++] = (Piece)PIECE(")\n");
            if (nl) said[n++] = (Piece){nl + 1, (size_t)where->len - first - 1};
        } else if (top) {
            said[n++] = (Piece)PIECE(" (in `");
            said[n++] = (Piece){top->name, strlen(top->name)};
            said[n++] = (Piece)PIECE("`)\n");
        } else {
            said[n++] = (Piece)PIECE("\n");
        }
        int ends = !p || p->is_main;
        if (!ends) said[n++] = (Piece)PIECE("       this process stopped; the rest of the program goes on\n");
        err_whole(said, n);
        if (ends) bx_exit_panic();
        top_crash(msg, len, where, top);
    }
    if (stopping && proc_done(p)) {
        BxChan *c = proc_done(p);
        c->reason = p->crefs->stop_reason ? p->crefs->stop_reason : bx_str_from("asked to stop", 13);
        p->crefs->stop_reason = NULL;
        bx_own_give(c->reason);
        c->stopped = p->crefs->mem_over ? 2 : 1;
    } else if (proc_done(p)) {
        // The message, as `wait()` gives it: "what (at file.bx:line)". A long one
        // is cut, after a whole letter; never the place, which is at its end.
        const char *before = "", *after = "", *place = "";
        int64_t place_len = 0;
        if (where) {
            const char *nl = memchr(where->data, '\n', (size_t)where->len);
            before = " (at ", after = ")", place = where->data;
            place_len = nl ? nl - where->data : where->len;
        } else if (top) {
            before = " (in `", after = "`)", place = top->name;
            place_len = (int64_t)strlen(place);
        }
        int64_t most = (int64_t)len;
        if (most > LONGEST_REASON) {
            most = LONGEST_REASON;
            while (most > LONGEST_REASON - 4 && ((unsigned char)msg[most] & 0xC0) == 0x80) most--;
            if (!where && !top) after = "...";
            else before = where ? "... (at " : "... (in `";
        }
        size_t b = strlen(before), a = strlen(after), n = 0;
        BxStr *reason = bx_str_alloc(most + place_len + (int64_t)(b + a));
        char *buf = reason->data;
        memcpy(buf, msg, (size_t)most), n = (size_t)most;
        memcpy(buf + n, before, b), n += b;
        memcpy(buf + n, place, (size_t)place_len), n += (size_t)place_len;
        memcpy(buf + n, after, a);
        if (!bx_utf8_valid((const unsigned char *)buf, reason->len)) { // bytes of a visitor's, say
            BxStr *text = bx_text_from(buf, reason->len);
            bx_release(reason);
            reason = text;
        }
        ((BxChan *)proc_done(p))->reason = reason;
        bx_own_give(((BxChan *)proc_done(p))->reason);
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
    close_what_it_used(p);
    if (p->writes_ws) bx_ws_ended(p);
    // What the panic was handed and owns (its message, its location text):
    // used above, so released now (the process never returns to do it).
    bx_crash_release_owned();
    bx_proc_crash(w);
}

// ---------------------------------------------------------------- preemption

// A process that runs for a whole time slice without waiting or yielding is
// asked to yield: its worker's stack limit is set so that the next stack
// check (every function call and loop turn already does one) fails into
// bx_morestack, which yields. Running code pays nothing extra for this.
// Every worker sleeps, with nothing to do.
static int all_asleep(void) {
    for (int i = 0; i < nworkers; i++)
        if (atomic_load(&workers[i].sleeping) == AWAKE) return 0;
    return !any_queued();
}

// No process had a turn since `turns` was counted, and none runs or waits for
// a worker. A worker may be awake for all that: it only looks around, and on a
// slow computer, or one with much to do, that takes a while.
static int nothing_ran(uint64_t *turns) {
    uint64_t sum = 0;
    int runs = 0;
    for (int i = 0; i < nworkers; i++) {
        sum += atomic_load_explicit(&workers[i].turns, memory_order_relaxed);
        if (atomic_load(&workers[i].sleeping) == AWAKE && PEEK(workers[i].current)) runs = 1;
    }
    int same = sum == *turns;
    *turns = sum;
    return same && !runs && !any_queued();
}

// After a stir: was it only for a moment? True once every worker sleeps again,
// and false as soon as there is more to do.
static int soon_asleep(uint64_t *turns) {
    // (Not a whole slice: that's the nap of the one that woke.)
    static const struct timespec moment = {0, TIME_SLICE_MS * 400000L};
    nanosleep(&moment, NULL);
    (void)nothing_ran(turns); // what ran meanwhile is counted
    for (int tries = 0; tries < 10; tries++) {
        if (all_asleep()) return 1;
        nanosleep(&moment, NULL);
        if (!nothing_ran(turns)) return 0;
    }
    return 0;
}

// binx top's door (see top_listen): opened after TOP_AFTER_MS, by the monitor.
enum { TOP_AFTER_MS = 150 };
static int64_t top_at; // when, or 0: it's open, or there is none
static void top_listen(int boxed);
static void top_start(void);

// The web client's kept connections (idle.c): closes those whose time is over,
// and gives the ms until the next one's. NULL until one is kept.
int64_t (*bx_idle_look)(void);

static void *monitor(void *arg) {
    (void)arg;
    uint64_t turns = 0;
    int deep = 0; // nobody stirred for a whole look
    int64_t ran_at = steady_ns() / 1000000; // when something last ran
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
            // A long turn (it computes, or C code works for it): what it kept
            // to send doesn't wait for its end.
            if (t == seen[i]) bx_ws_let_go(w);
            if (t == seen[i] && !bx_opt_no_preempt && !sim_on) { // seeded runs count their slices
                // The same process ran for the whole slice.
                atomic_store_explicit(&w->preempt, 1, memory_order_relaxed);
                __atomic_store_n(&w->limit, (int64_t)-1, __ATOMIC_RELAXED);
            }
            seen[i] = t;
            // Work waited in this queue for a whole slice: this worker can't
            // keep up alone, so wake another to share it (short bursts are
            // cheaper to run on one worker than to hand over).
            int64_t q = PEEK(w->qlen);
            if (q > 0 && queued[i] > 0) wake_idle();
            queued[i] = q;
        }
        if (guard_fd >= 0 && !sim_on) guard_beat();
        // Idle programs: wake up rarely, and hardly ever when they stand still.
        // (By the clock: on a slow computer a nap of 100 ms can take 200.)
        int64_t now = steady_ns() / 1000000;
        if (sim_on || guard_fd >= 0 || !nothing_ran(&turns)) ran_at = now;
        if (top_at && now >= top_at) {
            top_at = 0;
            top_listen(0);
            top_start();
        }
        int64_t (*idle_look)(void) = sim_on ? NULL : __atomic_load_n(&bx_idle_look, __ATOMIC_ACQUIRE);
        int64_t idle_ms = idle_look ? idle_look() : -1;
        if (now - ran_at >= STILL_AFTER_MS && all_asleep()) {
            atomic_store(&still, 1 + deep);
            struct timespec until = STILL_LOOK[deep];
            if (idle_ms >= 0 && idle_ms / 1000 < until.tv_sec) until = (struct timespec){idle_ms / 1000, idle_ms % 1000 * 1000000 + 1};
            if (all_asleep()) q_sleep(monitor_q, &until);
            else atomic_store(&still, 0);
            deep = atomic_load(&still) != 0;
            if (deep) continue; // nobody stirred
            if (soon_asleep(&turns)) continue;
            ran_at = steady_ns() / 1000000;
            for (int i = 0; i < nworkers; i++) notify(&workers[i]);
            continue;
        }
        struct timespec ts = {0, (busy ? TIME_SLICE_MS : 100) * 1000000L};
        nanosleep(&ts, NULL);
    }
    return NULL;
}

// ---------------------------------------------------------------- startup

void bx_os_set_args(int argc, char **argv);

// ---------------------------------------------------------------- binx top
//
// `binx top` shows a running program's processes. A program built with it
// keeps a list of its live processes (one per worker, under that worker's
// own lock, so starting a process takes no shared lock) and listens on a
// socket in /tmp/binx-<user id>/, which only its user can open. A thread
// that sleeps in accept() answers each connection with one snapshot: it
// costs nothing until someone runs `binx top`, which connects about once a
// second.


// Seeded runs keep a list of the processes, to find a node's.
static void top_add(BxProc *p, BxWorker *w) {
    if (__builtin_expect(!sim_on, 1)) return;
    BxProcMore *m = more(p);
    m->list = w->id;
    bx_lock(&w->top_lock);
    m->prev = NULL;
    m->next = w->top_all;
    if (w->top_all) more(w->top_all)->prev = p;
    w->top_all = p;
    bx_unlock(&w->top_lock);
}

static void top_remove(BxProc *p) {
    if (__builtin_expect(!sim_on, 1)) return;
    BxProcMore *m = more(p);
    BxWorker *w = &workers[m->list];
    bx_lock(&w->top_lock);
    if (m->prev) more(m->prev)->next = m->next;
    else w->top_all = m->next;
    if (m->next) more(m->next)->prev = m->prev;
    bx_unlock(&w->top_lock);
}

typedef struct {
    char *s;
    size_t len, cap;
} TopBuf;

static void top_put(TopBuf *b, const char *s, size_t n) {
    if (b->len + n + 1 > b->cap) {
        size_t cap = b->cap ? b->cap : 4096;
        while (b->len + n + 1 > cap) cap *= 2;
        char *t = realloc(b->s, cap);
        if (!t) return;
        b->s = t;
        b->cap = cap;
    }
    memcpy(b->s + b->len, s, n);
    b->len += n;
}

static void top_printf(TopBuf *b, const char *fmt, ...) __attribute__((format(printf, 2, 3)));
static void top_printf(TopBuf *b, const char *fmt, ...) {
    char tmp[256];
    va_list ap;
    va_start(ap, fmt);
    int n = vsnprintf(tmp, sizeof tmp, fmt, ap);
    va_end(ap);
    if (n > 0) top_put(b, tmp, (size_t)n < sizeof tmp ? (size_t)n : sizeof tmp - 1);
}

// A name as one field: no tabs or line breaks.
static void top_field(TopBuf *b, const char *s, size_t n) {
    for (size_t i = 0; i < n; i++) {
        char c = s[i] == '\t' || s[i] == '\n' || s[i] == '\r' ? ' ' : s[i];
        top_put(b, &c, 1);
    }
}

static const FrameInfo *frame_find(uintptr_t pc);
static char top_program[256];
static int64_t top_started_ms;

static int64_t top_rss(void) {
#ifdef __APPLE__
    // Also what macOS has compressed: memory that nobody touches for a while.
    task_vm_info_data_t info;
    mach_msg_type_number_t n = TASK_VM_INFO_COUNT;
    if (task_info(mach_task_self(), TASK_VM_INFO, (task_info_t)&info, &n) == KERN_SUCCESS)
        return (int64_t)info.phys_footprint;
    return 0;
#else
    FILE *f = fopen("/proc/self/status", "r");
    if (!f) return 0;
    char line[256];
    long kb, all = 0; // in memory, and swapped out
    while (fgets(line, sizeof line, f))
        if (sscanf(line, "VmRSS: %ld", &kb) == 1 || sscanf(line, "VmSwap: %ld", &kb) == 1) all += kb;
    fclose(f);
    return (int64_t)all * 1024;
#endif
}

static const char *const TOP_STATES[] = {"running", "ready", "receiving", "sleeping", "network", "waiting"};
enum { TOP_RUNNING, TOP_READY, TOP_RECEIVING, TOP_SLEEPING, TOP_NETWORK, TOP_WAITING, TOP_NSTATES };

// What one look at a process gives. It goes on running meanwhile, or ends.
typedef struct {
    uint64_t serial;
    int64_t mem;
    int state;
    BxProc *p;
} TopProc;

// All that started in one function, by where it is (see fn_to_bits).
typedef struct {
    uint32_t fn;
    int64_t n, mem;
} TopFn;

typedef struct {
    BxProc *p;
    char *name;
    size_t len;
} TopName;

// One look at all of them: the sums, and the biggest, or a line for each.
enum { TOP_FNS = 1024, TOP_BIGGEST = 200 };
typedef struct {
    int64_t n, mem, states[TOP_NSTATES];
    TopFn fns[TOP_FNS]; // each near the place its `fn` gives; n is 0 in a free one
    int nfns;
    TopProc big[TOP_BIGGEST]; // a heap: the smallest of them first
    int nbig;
    TopBuf *all; // a line for each goes here, or NULL
    TopName *named;
    size_t nnamed;
} TopLook;

static const char *top_fn_name(uint32_t fn) {
    const FrameInfo *f = fn ? frame_find(fn_of_bits((uint64_t)fn << BX_SERIAL_BITS) + 1) : NULL;
    return f ? f->name : "?";
}

// The process that waits on this socket, and since when. Its memory is never given
// back to the system, so what has ended meanwhile only gives a serial of 0.
static BxProc *top_waits(FdSlot *s, int64_t now, int64_t *ms) {
    if (!RELAXED(s->leads_to)) return NULL;
    BxProc *p = atomic_load(&s->waiter[0]);
    if (!p) p = atomic_load(&s->waiter[1]);
    int64_t since = now - RELAXED(s->asked);
    *ms = since > 0 ? since : 0;
    return p;
}

// The servers that somebody waits for, with the process that waits longest.
static void top_outside(TopBuf *b, int64_t now) {
    struct {
        int64_t n, ms;
        uint64_t serial;
    } to[OUTSIDE + 1] = {{0, 0, 0}};
    int64_t hi = sim_on ? -1 : atomic_load(&fd_hi), ms;
    for (int64_t fd = 0; fd <= hi; fd++) {
        BxProc *p = top_waits(&fds[fd], now, &ms);
        uint64_t serial = p ? __atomic_load_n(&p->serial, __ATOMIC_ACQUIRE) : 0;
        uint32_t i = RELAXED(fds[fd].leads_to);
        if (!serial || !i) continue;
        if (!to[i].n++ || ms > to[i].ms) {
            to[i].ms = ms;
            to[i].serial = serial;
        }
    }
    for (int i = 1; i <= OUTSIDE; i++) {
        if (!to[i].n) continue;
        const char *name = atomic_load(&outside[i]);
        const char *fn = to[i].serial == PEEK(main_proc->serial) ? "main" : top_fn_name((uint32_t)(to[i].serial >> BX_SERIAL_BITS));
        top_printf(b, "out\t");
        top_field(b, name, strlen(name));
        top_printf(b, "\t%lld\t%lld\t%lld\t", (long long)to[i].n, (long long)to[i].ms,
                   (long long)(to[i].serial & BX_SERIAL_COUNT));
        top_field(b, fn, strlen(fn));
        top_put(b, "\n", 1);
    }
}

static void top_line(TopBuf *b, const TopLook *l, const TopProc *t) {
    const char *fname = t->p == main_proc ? "main" : top_fn_name((uint32_t)(t->serial >> BX_SERIAL_BITS));
    top_printf(b, "proc\t%lld\t%s\t%lld\t", (long long)(t->serial & BX_SERIAL_COUNT), TOP_STATES[t->state],
               (long long)t->mem);
    top_field(b, fname, strlen(fname));
    top_put(b, "\t", 1);
    for (size_t j = 0; j < l->nnamed; j++)
        if (l->named[j].p == t->p) top_field(b, l->named[j].name, l->named[j].len);
    top_put(b, "\n", 1);
}

static void top_sum(TopLook *l, uint32_t fn, int64_t mem) {
    uint32_t at = fn * 2654435761u % TOP_FNS;
    for (int tries = 0; tries < TOP_FNS; tries++, at = (at + 1) % TOP_FNS) {
        TopFn *f = &l->fns[at];
        if (f->n && f->fn != fn) continue;
        if (!f->n) l->nfns++;
        *f = (TopFn){fn, f->n + 1, f->mem + mem};
        return;
    }
}

static void top_keep(TopLook *l, const TopProc *t) {
    TopProc *h = l->big;
    int at;
    if (l->nbig < TOP_BIGGEST) {
        for (at = l->nbig++; at && h[(at - 1) / 2].mem > t->mem; at = (at - 1) / 2) h[at] = h[(at - 1) / 2];
    } else {
        if (t->mem <= h[0].mem) return;
        for (at = 0;;) {
            int k = 2 * at + 1;
            if (k >= TOP_BIGGEST) break;
            if (k + 1 < TOP_BIGGEST && h[k + 1].mem < h[k].mem) k++;
            if (h[k].mem >= t->mem) break;
            h[at] = h[k];
            at = k;
        }
    }
    h[at] = *t;
}

// One look at p: 0 when it ended meanwhile.
static int top_see(BxProc *p, TopProc *to) {
    TopProc t = {__atomic_load_n(&p->serial, __ATOMIC_ACQUIRE), 0, TOP_READY, p};
    uint8_t s = atomic_load_explicit(&p->state, memory_order_relaxed);
    if (s != ST_RUNNING) {
        int on = PEEK(p->waiting_on);
        t.state = on == 1 ? TOP_SLEEPING : on == 2 ? TOP_NETWORK : s == ST_CHAN_WAIT ? TOP_RECEIVING : TOP_WAITING;
    }
    for (int k = 0; k < nworkers; k++)
        if (PEEK(workers[k].current) == p) t.state = TOP_RUNNING;
    t.mem = PEEK(p->mem) - dead_freed(p);
    *to = t;
    return t.serial && __atomic_load_n(&p->serial, __ATOMIC_ACQUIRE) == t.serial;
}

static void top_proc(BxProc *p, void *with) {
    TopLook *l = with;
    TopProc t;
    if (!top_see(p, &t)) return;
    l->n++;
    l->mem += t.mem;
    l->states[t.state]++;
    top_sum(l, (uint32_t)(t.serial >> BX_SERIAL_BITS), t.mem);
    if (l->all) top_line(l->all, l, &t);
    else top_keep(l, &t);
}

static void top_look(TopLook *l) {
    if (!sim_on) {
        bx_each_proc(top_proc, l);
        return;
    }
    for (int i = 0; i < nworkers; i++) {
        bx_lock(&workers[i].top_lock);
        for (BxProc *p = workers[i].top_all; p; p = more(p)->next) top_proc(p, l);
        bx_unlock(&workers[i].top_lock);
    }
}

static int top_more(const void *a, const void *b) {
    const TopFn *x = a, *y = b;
    return x->mem != y->mem ? (x->mem < y->mem ? 1 : -1) : (x->n < y->n) - (x->n > y->n);
}

// The biggest functions first, and nothing after them.
static int top_sort(TopLook *l) {
    int n = 0;
    for (int i = 0; i < TOP_FNS; i++)
        if (l->fns[i].n) l->fns[n++] = l->fns[i];
    qsort(l->fns, (size_t)n, sizeof l->fns[0], top_more);
    return n;
}

// ---- the last half hour: a look every minute, for what grew since

enum { TOP_PAST = 31, TOP_PAST_FNS = 32, TOP_EVERY_MS = 60000 };
typedef struct {
    int64_t at, rss, held, procs, started, crashed, stopped;
    TopFn fns[TOP_PAST_FNS];
    int nfns;
    uint32_t answers[BX_ANSWER_TIMES];
} TopPast;
static void answers_now(uint32_t *n);
static TopPast *top_past; // a ring, used by top_loop's thread alone
static int64_t top_npast;

static void top_remember(TopLook *l) {
    if (!top_past && !(top_past = calloc(TOP_PAST, sizeof *top_past))) return;
    memset(l, 0, sizeof *l);
    top_look(l);
    TopPast *t = &top_past[top_npast++ % TOP_PAST];
    Counts c = counts_now();
    *t = (TopPast){.at = steady_ns() / 1000000, .rss = top_rss(), .held = l->mem, .procs = l->n,
                   .started = c.started, .crashed = c.crashed, .stopped = c.stopped};
    answers_now(t->answers);
    int n = top_sort(l);
    t->nfns = n < TOP_PAST_FNS ? n : TOP_PAST_FNS;
    memcpy(t->fns, l->fns, (size_t)t->nfns * sizeof t->fns[0]);
}

// How long a web server's function took for its answers, for binx top. Each worker
// counts its own, so it costs two looks at a clock and nothing is shared. On ARM
// that's the processor's counter, the same on every core: asking the system for the
// time took most of what this cost.
#ifdef __aarch64__
static int64_t answer_clock(void) { return (int64_t)ticks(); }

static uint64_t answer_ns(int64_t took) {
    uint64_t each_second;
    __asm__("mrs %0, cntfrq_el0" : "=r"(each_second));
    return took < 0 ? 0 : (uint64_t)((double)took * (1e9 / (double)each_second));
}
#else
static int64_t answer_clock(void) { return steady_ns(); }
static uint64_t answer_ns(int64_t ns) { return ns < 0 ? 0 : (uint64_t)ns; }
#endif

// 0: nobody counts.
int64_t bx_http_began(void) { return bx_opt_top && !sim_on ? answer_clock() : 0; }

void bx_http_answered(int64_t began) {
    if (!began) return;
    uint64_t ns = answer_ns(answer_clock() - began);
    if (ns < 128) ns = 128;
    int e = 63 - __builtin_clzll(ns), i = (e - 7) * 8 + (int)(ns >> (e - 3) & 7);
    if (i >= BX_ANSWER_TIMES) i = BX_ANSWER_TIMES - 1;
    _Atomic uint32_t *n = &bx_tls_worker->answers[i];
    atomic_store_explicit(n, RELAXED(*n) + 1, memory_order_relaxed);
}

static void answers_now(uint32_t *n) {
    memset(n, 0, BX_ANSWER_TIMES * sizeof *n);
    for (int k = 0; k < nworkers; k++)
        for (int i = 0; i < BX_ANSWER_TIMES; i++) n[i] += RELAXED(workers[k].answers[i]);
}

// The most that a time counted at `i` can be.
static int64_t answer_time(int i) { return (int64_t)(9 + i % 8) << (i / 8 + 4); }

// One line for the answers since `then` (NULL: since the start), `ms` ago.
static void top_answers(TopBuf *b, const uint32_t *now, const uint32_t *then, int64_t ms) {
    int64_t all = 0, most = 0, upto = 0, at[3] = {0, 0, 0};
    static const int of[3] = {50, 95, 99};
    for (int i = 0; i < BX_ANSWER_TIMES; i++) {
        uint32_t n = now[i] - (then ? then[i] : 0);
        all += n;
        if (n) most = answer_time(i);
    }
    if (!all) return;
    for (int i = 0, k = 0; i < BX_ANSWER_TIMES && k < 3; i++) {
        upto += (uint32_t)(now[i] - (then ? then[i] : 0));
        while (k < 3 && upto * 100 >= all * of[k]) at[k++] = answer_time(i);
    }
    top_printf(b, "answers\t%lld\t%lld\t%lld\t%lld\t%lld\t%lld\n", (long long)ms, (long long)all, (long long)at[0],
               (long long)at[1], (long long)at[2], (long long)most);
}

// Those of the last minute, and of all the time that is remembered.
static void top_tell_answers(TopBuf *b, int64_t now) {
    uint32_t n[BX_ANSWER_TIMES];
    answers_now(n);
    int64_t held = top_npast < TOP_PAST ? top_npast : TOP_PAST;
    const TopPast *minute = NULL, *first = held ? &top_past[(top_npast - held) % TOP_PAST] : NULL;
    for (int64_t i = 0; i < held; i++) {
        const TopPast *t = &top_past[(top_npast - held + i) % TOP_PAST];
        if (now - t->at >= 60000) minute = t;
    }
    if (minute && minute != first) top_answers(b, n, minute->answers, now - minute->at);
    if (first && top_npast > TOP_PAST) top_answers(b, n, first->answers, now - first->at);
    else top_answers(b, n, NULL, now - top_started_ms);
}

static void top_tell_past(TopBuf *b, int64_t now) {
    int64_t n = top_npast < TOP_PAST ? top_npast : TOP_PAST;
    for (int64_t i = 0; i < n; i++) {
        const TopPast *t = &top_past[(top_npast - n + i) % TOP_PAST];
        top_printf(b, "past\t%lld\t%lld\t%lld\t%lld\t%lld\t%lld\t%lld\n", (long long)(now - t->at), (long long)t->rss,
                   (long long)t->held, (long long)t->procs, (long long)t->started, (long long)t->crashed,
                   (long long)t->stopped);
        for (int k = 0; i == 0 && k < t->nfns; k++) {
            const char *name = top_fn_name(t->fns[k].fn);
            top_printf(b, "fnpast\t");
            top_field(b, name, strlen(name));
            top_printf(b, "\t%lld\t%lld\n", (long long)t->fns[k].n, (long long)t->fns[k].mem);
        }
    }
}

static void top_tell_crashes(TopBuf *b, int64_t now) {
    TopCrash c[TOP_CRASHES];
    bx_lock(&top_crash_lock);
    memcpy(c, top_crashes, sizeof c);
    bx_unlock(&top_crash_lock);
    for (int i = 0; i < TOP_CRASHES; i++) {
        if (!c[i].times) continue;
        top_printf(b, "crash\t%lld\t%lld\t", (long long)(now - c[i].at), (long long)c[i].times);
        top_field(b, c[i].what, strlen(c[i].what));
        top_put(b, "\t", 1);
        const char *at = c[i].where[0] ? c[i].where : c[i].in ? c[i].in : "";
        top_field(b, at, strlen(at));
        top_put(b, "\n", 1);
    }
}

void bx_doors_tell(void (*tell)(void *with, const char *what, const int64_t n[5]), void *with); // doors.c

static void top_door(void *b, const char *what, const int64_t n[5]) {
    top_printf(b, "door\t%s\t%lld\t%lld\t%lld\t%lld\t%lld\n", what, (long long)n[0], (long long)n[1], (long long)n[2],
               (long long)n[3], (long long)n[4]);
}

// Names stay put while names_lock is held: the named channels, with what waits
// in them, and a copy of the processes' names, so that nobody waits for the
// lock while a million processes are looked at.
static void top_names(TopBuf *b, TopLook *l) {
    size_t cap = 0;
    bx_lock(&names_lock);
    for (int i = 0; i < NAME_BUCKETS; i++)
        for (Name *e = names[i]; e; e = e->next) {
            BxChan *c = e->c;
            if (e->type != -1) {
                // The standard library's own: nothing the program's writer knows.
                if (e->len > 5 && !memcmp(e->name, "binx.", 5)) continue;
                top_printf(b, "chan\t");
                top_field(b, e->name, e->len);
                // Nobody takes names_lock while holding a channel's lock.
                bx_lock(&c->lock);
                long long len = c->len, max = c->max, waiting = c->nwait;
                bx_unlock(&c->lock);
                top_printf(b, "\t%lld\t%lld\t%lld\n", len, max, waiting);
                continue;
            }
            if (l->nnamed == cap) {
                cap = cap ? cap * 2 : 16;
                TopName *t = realloc(l->named, cap * sizeof *t);
                if (!t) break;
                l->named = t;
            }
            char *name = malloc(e->len + 1);
            if (!name) break;
            memcpy(name, e->name, e->len);
            l->named[l->nnamed++] = (TopName){PEEK(c->proc), name, e->len};
        }
    bx_unlock(&names_lock);
}

// ---- one process: the functions it's in

typedef struct {
    uint64_t id;
    BxProc *p;
} TopOne;

static void top_find(BxProc *p, void *with) {
    TopOne *o = with;
    if ((__atomic_load_n(&p->serial, __ATOMIC_ACQUIRE) & BX_SERIAL_COUNT) == o->id) o->p = p;
}

// Where a process stands: it's looked at twice, and a stack counts only when
// nothing moved in between.
typedef struct {
    uint64_t serial, fp, pc, sp;
    char *lo, *hi;
    int state;
} TopStand;

#if defined(__clang__) || defined(__GNUC__)
#define RACY __attribute__((no_sanitize("thread"), no_sanitize("address"), noinline))
#else
#define RACY
#endif

// 16 bytes of a stack that may be given back to the system at this very moment:
// the system copies them, or says no. (Small stacks lie in memory that stays.)
RACY static int top_peek(const TopStand *s, uint64_t at, uint64_t to[2]) {
    if (bx_is_small(s->lo)) {
        to[0] = ((const volatile uint64_t *)at)[0];
        to[1] = ((const volatile uint64_t *)at)[1];
        return 1;
    }
#ifdef __APPLE__
    mach_vm_size_t n = 0;
    return mach_vm_read_overwrite(mach_task_self(), at, 16, (mach_vm_address_t)to, &n) == KERN_SUCCESS && n == 16;
#else
    int p[2];
    if (pipe2(p, O_CLOEXEC | O_NONBLOCK)) return 0;
    // Not write(): the thread sanitizer would look at the bytes itself.
    int ok = syscall(SYS_write, p[1], at, 16) == 16 && read(p[0], to, 16) == 16;
    close(p[0]);
    close(p[1]);
    return ok;
#endif
}

// Reads what another core may be writing. So nothing read here is believed: a
// pointer is followed only inside of the stack, and read with top_peek.
RACY static void top_stand(const BxProc *p, TopStand *s) {
    const volatile BxProc *v = p;
    *s = (TopStand){v->serial, v->fp, v->lr, v->sp, v->stack_lo, v->stack_hi, v->state};
#if defined(__x86_64__)
    s->pc = 0; // on the stack: see switch_x86_64.s
    uint64_t at[2];
    if (s->lo && s->sp >= (uint64_t)s->lo && s->sp + 72 <= (uint64_t)s->hi && s->sp % 8 == 0 && top_peek(s, s->sp + 56, at))
        s->pc = at[1];
#endif
}

enum { TOP_DEEP = 64 };
RACY static int top_walk(const TopStand *s, const char *names[TOP_DEEP]) {
    int n = 0;
    uint64_t f = s->fp, pc = s->pc;
    while (n < TOP_DEEP) {
        const FrameInfo *in = frame_find(pc);
        if (in) names[n++] = in->name;
        if (f < (uint64_t)s->lo || f + 16 > (uint64_t)s->hi || f % 8) break;
        uint64_t at[2];
        if (!top_peek(s, f, at)) break;
        uint64_t up = at[0];
        pc = at[1];
        if (up && up <= f) break; // frames only go up
        f = up;
    }
    return n;
}

static void top_one(TopBuf *b, TopLook *l, uint64_t id) {
    TopOne one = {id, NULL};
    if (sim_on) return; // the memory of a seeded run's processes can go away
    bx_each_proc(top_find, &one);
    if (!one.p) return;
    TopProc t;
    const char *names[TOP_DEEP];
    for (int tries = 0; tries < 20; tries++) {
        TopStand a, z;
        top_stand(one.p, &a);
        if ((a.serial & BX_SERIAL_COUNT) != id) return; // it ended
        if (!top_see(one.p, &t)) continue;
        int n = 0;
        if (a.state != ST_RUNNING && a.lo) n = top_walk(&a, names);
        top_stand(one.p, &z);
        if (a.serial != z.serial || a.fp != z.fp || a.pc != z.pc || a.sp != z.sp || a.lo != z.lo || a.state != z.state) continue;
        top_printf(b, "one\t");
        top_line(b, l, &t);
        for (int i = 0; i < n; i++) {
            top_printf(b, "in\t");
            top_field(b, names[i], strlen(names[i]));
            top_put(b, "\n", 1);
        }
        int64_t hi = atomic_load(&fd_hi), now = bx_time_now_ms(), ms;
        for (int64_t fd = 0; fd <= hi; fd++) {
            uint32_t to = RELAXED(fds[fd].leads_to);
            if (!to || top_waits(&fds[fd], now, &ms) != one.p) continue;
            const char *name = atomic_load(&outside[to]);
            top_printf(b, "at\t");
            top_field(b, name, strlen(name));
            top_printf(b, "\t%lld\n", (long long)ms);
            break;
        }
        return;
    }
    // Too busy to be seen standing still.
    if (!top_see(one.p, &t) || (t.serial & BX_SERIAL_COUNT) != id) return;
    top_printf(b, "one\t");
    top_line(b, l, &t);
}

static void top_snapshot(TopBuf *b, TopLook *l, int all, uint64_t id) {
    int64_t now = steady_ns() / 1000000;
    memset(l, 0, sizeof *l);
    top_printf(b, "binx-top 2\nprogram\t");
    top_field(b, top_program, strlen(top_program));
    Counts c = counts_now();
    top_printf(b, "\npid\t%d\nuptime_ms\t%lld\nworkers\t%d\nrss\t%lld\n", (int)getpid(), (long long)(now - top_started_ms),
               nworkers, (long long)top_rss());
    top_printf(b, "counts\t%lld\t%lld\t%lld\t%lld\n", (long long)c.started, (long long)c.crashed, (long long)c.stopped,
               (long long)c.ready);
    top_names(b, l);
    if (all) l->all = b;
    top_look(l);
    for (int i = 0; i < l->nbig; i++) top_line(b, l, &l->big[i]);
    top_printf(b, "all\t%lld\t%lld\n", (long long)l->n, (long long)l->mem);
    for (int i = 0; i < TOP_NSTATES; i++)
        if (l->states[i]) top_printf(b, "state\t%s\t%lld\n", TOP_STATES[i], (long long)l->states[i]);
    int n = top_sort(l);
    for (int i = 0; i < n; i++) {
        const char *name = top_fn_name(l->fns[i].fn);
        top_printf(b, "fn\t");
        top_field(b, name, strlen(name));
        top_printf(b, "\t%lld\t%lld\n", (long long)l->fns[i].n, (long long)l->fns[i].mem);
    }
    if (id) top_one(b, l, id);
    bx_doors_tell(top_door, b);
    top_outside(b, bx_time_now_ms());
    top_tell_past(b, now);
    top_tell_answers(b, now);
    top_tell_crashes(b, now);
    top_printf(b, "end\n");
    for (size_t i = 0; i < l->nnamed; i++) free(l->named[i].name);
    free(l->named);
}

static char top_path[108];

static void top_cleanup(void) {
    if (top_path[0]) unlink(top_path);
}

#define TOP_PATIENCE 10 // seconds for a viewer to read an answer

static void *top_loop(void *arg) {
    int s = (int)(intptr_t)arg;
    if (!frames_sorted) bx_frames_check();
    TopLook *l = calloc(1, sizeof *l);
    if (!l) return NULL;
    int64_t next = 0; // the next look to remember
    for (;;) {
        int64_t now = steady_ns() / 1000000;
        if (now >= next) {
            top_remember(l);
            next = now + TOP_EVERY_MS;
        }
        struct pollfd ready = {s, POLLIN, 0};
        if (poll(&ready, 1, (int)(next - now)) <= 0) continue;
#ifdef __linux__
        int c = accept4(s, NULL, NULL, SOCK_CLOEXEC);
#else
        int c = accept(s, NULL, NULL);
#endif
        if (c < 0) {
            if (errno == EINTR || errno == ECONNABORTED) continue;
            if (errno != EMFILE && errno != ENFILE && errno != ENOBUFS && errno != ENOMEM) return NULL;
            // Every file the program may have is open: binx top is how somebody finds out why,
            // so it's tried again.
            usleep(200000);
            continue;
        }
        // One that doesn't read what it asked for is left, after a while: the
        // look every minute goes on, and so do the others who ask. The while is for
        // the whole answer: macOS gives each part that fits its own.
        struct timeval patience = {TOP_PATIENCE, 0};
        int64_t until = bx_time_now_ms() + TOP_PATIENCE * 1000;
        setsockopt(c, SOL_SOCKET, SO_SNDTIMEO, &patience, sizeof patience);
        // What it asks for: "all" of the processes, the biggest ("top"), or
        // these and "one" more, by its number.
        char asked[32] = "";
        struct pollfd says = {c, POLLIN, 0};
        if (poll(&says, 1, 500) > 0 && recv(c, asked, sizeof asked - 1, 0) < 0) asked[0] = 0;
        TopBuf b = {0};
        uint64_t id = strncmp(asked, "one ", 4) ? 0 : strtoull(asked + 4, NULL, 10) & BX_SERIAL_COUNT;
        top_snapshot(&b, l, !strncmp(asked, "all", 3), id);
        for (size_t at = 0; at < b.len;) {
#ifdef __APPLE__
            ssize_t n = send(c, b.s + at, b.len - at, 0);
#else
            ssize_t n = send(c, b.s + at, b.len - at, MSG_NOSIGNAL);
#endif
            if (n <= 0 || bx_time_now_ms() >= until) break;
            at += (size_t)n;
        }
        free(b.s);
        close(c);
    }
}

static int top_socket = -1;

// The sockets that programs left behind when they were killed, or that a
// sandbox didn't let them remove. A few at a time: this isn't what the program
// was started for.
static void top_sweep(const char *dir) {
    DIR *d = opendir(dir);
    if (!d) return;
    int left = 64;
    for (struct dirent *e; left > 0 && (e = readdir(d)); left--) {
        char *end;
        long pid = strtol(e->d_name, &end, 10);
        if (pid <= 0 || pid > INT32_MAX || strcmp(end, ".sock") != 0) continue;
        if (kill((pid_t)pid, 0) != 0 && errno == ESRCH) unlinkat(dirfd(d), e->d_name, 0);
    }
    closedir(d);
}

// Opens binx top's socket. A sandbox allows no sockets that reach other
// programs, so it's done before that starts (`boxed`); in other programs the
// monitor does it, once they've lived for a moment: most tools have ended by
// then, and never pay for it.
static void top_listen(int boxed) {
    char dir[64];
    snprintf(dir, sizeof dir, "/tmp/binx-%u", (unsigned)getuid());
    if (mkdir(dir, 0700) != 0 && errno != EEXIST) return;
    // Only a folder of this user's that nobody else can open: anything else
    // and the program runs without binx top rather than expose its socket.
    struct stat st;
    if (lstat(dir, &st) != 0 || !S_ISDIR(st.st_mode) || st.st_uid != getuid() || (st.st_mode & 077)) return;
    top_sweep(dir);
    struct sockaddr_un a;
    memset(&a, 0, sizeof a);
    a.sun_family = AF_UNIX;
    snprintf(a.sun_path, sizeof a.sun_path, "%s/%d.sock", dir, (int)getpid());
    int s = socket(AF_UNIX, SOCK_STREAM, 0);
    if (s < 0) return;
    fcntl(s, F_SETFD, FD_CLOEXEC);
    // A viewer that hangs up early must not stop the program with SIGPIPE.
    // On macOS that is a socket option, set here: accepted connections
    // inherit it (setting it on one whose viewer already left fails).
    // Linux asks for it on each send (MSG_NOSIGNAL).
#ifdef __APPLE__
    int one = 1;
    setsockopt(s, SOL_SOCKET, SO_NOSIGPIPE, &one, sizeof one);
#endif
    unlink(a.sun_path);
    if (bind(s, (struct sockaddr *)&a, sizeof a) != 0 || listen(s, 128) != 0) {
        close(s);
        return;
    }
    // (In a sandbox it can't be removed at the end: see top_sweep.)
    if (!boxed) {
        snprintf(top_path, sizeof top_path, "%s", a.sun_path);
        atexit(top_cleanup);
    }
    top_socket = s;
}

#ifdef __linux__
static int tls_part(struct dl_phdr_info *info, size_t size, void *sum) {
    (void)size;
    for (int i = 0; i < info->dlpi_phnum; i++)
        if (info->dlpi_phdr[i].p_type == PT_TLS)
            *(size_t *)sum += info->dlpi_phdr[i].p_memsz + info->dlpi_phdr[i].p_align;
    return 0;
}
#endif

// A thread's stack, with `size` for the thread itself. Linux takes the
// thread-local variables of the whole program out of it, those of a package's
// C too, and refuses to start a thread they don't fit in: they come on top.
static void stack_size(pthread_attr_t *attr, size_t size) {
#ifdef __linux__
    size_t locals = 0;
    dl_iterate_phdr(tls_part, &locals);
    size += (locals + 65535) & ~(size_t)65535;
#endif
    pthread_attr_setstacksize(attr, size);
}

static void top_start(void) {
    if (top_socket < 0) return;
    int s = top_socket;
    pthread_attr_t attr;
    pthread_attr_init(&attr);
    stack_size(&attr, 256 << 10);
    pthread_attr_setdetachstate(&attr, PTHREAD_CREATE_DETACHED);
    pthread_t t;
    sigset_t all, old;
    sigfillset(&all);
    pthread_sigmask(SIG_BLOCK, &all, &old); // signals go to the workers, not here
    if (pthread_create(&t, &attr, top_loop, (void *)(intptr_t)s) != 0) {
        close(s);
        top_cleanup();
        top_path[0] = 0;
    }
    pthread_sigmask(SIG_SETMASK, &old, NULL);
    pthread_attr_destroy(&attr);
}

/*
  The lookout: sees to it that urgent processes wake in time.

  A worker looks at the shared queue between two processes. When every worker
  computes, that's once in a time slice, and an urgent process that sleeps
  for a millisecond would wake after eleven. So what urgent processes wait for
  also rings a bell: a queue of its own (uq), on which this thread sleeps.

  When it rings, a worker usually looks at the shared queue at that moment:
  one with nothing to do sleeps on it. Then there's nothing to do here, and
  the lookout rests a little before it listens again: a server with much
  urgent work is served by its workers, as always. When nobody has looked
  for LOOK_US, the lookout does. It gives each process that wakes to a worker
  with nothing to do, or to one whose process is less urgent, which then
  stops at its next check (see push).

  It starts with the first urgent process: a program without any has no such
  thread, and pays nothing.
*/
#define LOOK_US 100   // a worker that looked this short ago will look again
#define REST_BELL_US 200 // how long the bell isn't heard after a worker saw to it
#define TAKEN_US 200 // how long an urgent process waits for the worker it was given to

/*
  A busy system lets a thread that woke wait for its turn: ten milliseconds,
  often. These two ask it to run one at once, as players of music do: the
  lookout always, and a worker while it has urgent work.

  macOS allows it to every program, and takes it back from a thread that
  computes for too long. Linux allows it to those with the right to
  (CAP_SYS_NICE, or an "rtprio" limit); without it nothing changes.
*/
static void run_at_once(pthread_t t, int yes) {
#ifdef __APPLE__
    thread_act_t port = pthread_mach_thread_np(t);
    if (!yes) {
        thread_standard_policy_data_t usual;
        thread_policy_set(port, THREAD_STANDARD_POLICY, (thread_policy_t)&usual, THREAD_STANDARD_POLICY_COUNT);
        return;
    }
    mach_timebase_info_data_t base;
    mach_timebase_info(&base);
    uint32_t ms = (uint32_t)(1000000ull * base.denom / base.numer);
    thread_time_constraint_policy_data_t p = {0, ms / 2, ms, 1}; // half a millisecond of work, done within one
    thread_policy_set(port, THREAD_TIME_CONSTRAINT_POLICY, (thread_policy_t)&p, THREAD_TIME_CONSTRAINT_POLICY_COUNT);
#else
    static _Atomic int refused;
    if (atomic_load_explicit(&refused, memory_order_relaxed)) return;
    struct sched_param one = {.sched_priority = yes ? 1 : 0};
    if (pthread_setschedparam(t, yes ? SCHED_FIFO : SCHED_OTHER, &one) == 0) return;
    atomic_store(&refused, 1);
    // Everyone may ask for short turns (Linux 6.12): a thread that wants
    // little gets it sooner. The lookout is the first to ask.
#ifdef SYS_sched_setattr
    struct {
        uint32_t size, policy;
        uint64_t flags;
        int32_t nice;
        uint32_t priority;
        uint64_t runtime, deadline, period;
    } turns = {.size = 48, .policy = SCHED_OTHER, .runtime = 100000}; // ns, the shortest there is
    syscall(SYS_sched_setattr, 0, &turns, 0);
#endif
#endif
}

// Until the end of a turn that leaves nothing urgent (worker_loop).
static void work_at_once(BxWorker *w) {
    if (!atomic_exchange(&w->on_time, 1)) run_at_once(w->thread, 1);
}

static BxWorker *best_for(int prio, BxWorker *but) {
    static unsigned turn; // the lookout's own
    BxWorker *less = NULL;
    for (int i = 0; i < nworkers; i++) {
        BxWorker *w = &workers[(turn + (unsigned)i) % (unsigned)nworkers];
        if (w == but) continue;
        if (atomic_load(&w->sleeping) && !has_queued(w)) return w;
        if (!less && (prio != PRIO_HIGH || (PEEK(w->current_prio) != PRIO_HIGH && !PEEK(w->hi_head)))) {
            less = w;
        }
    }
    if (!less) less = but ? but : &workers[turn % (unsigned)nworkers];
    turn = (unsigned)less->id + 1; // another one next time
    return less;
}

// An urgent process still waits for the worker it was given to: the system
// gave that one's core to another program, or it's in a long call to C code.
// Another worker gets it, and has until the next pass to begin (or this one
// would take it back, for as long as the call lasts). 1: there's still one
// that waits.
static int still_waiting(int move) {
    static uint32_t pass;
    int waits = 0;
    pass++;
    for (int i = 0; i < nworkers; i++) {
        BxWorker *w = &workers[i];
        if (!PEEK(w->hi_head)) continue;
        waits = 1;
        if (!move || w->given == pass) continue;
        BxWorker *other = best_for(PRIO_HIGH, w);
        if (other == w || PEEK(other->hi_head)) continue;
        bx_lock(&w->lock);
        BxProc *p = take_first(w, PRIO_HIGH);
        bx_unlock(&w->lock);
        if (p) {
            work_at_once(other);
            other->given = pass;
            push(other, p);
        }
    }
    return waits;
}

static void *lookout(void *arg) {
    (void)arg;
    run_at_once(pthread_self(), 1);
    // What's woken here is queued and counted as if this were a worker, one
    // that isn't in the list and never runs anything.
    static BxWorker me;
    me.lock = BX_LOCK_INIT;
    me.id = nworkers;
    bx_tls_worker = &me;
    QEvent evs[256];
    int waits = 0;
    uint64_t look = (uint64_t)long_ticks * LOOK_US / LONG_US;
    for (;;) {
        static const struct timespec taken = {0, TAKEN_US * 1000}, moment = {0, LOOK_US * 1000},
                                     rests = {0, REST_BELL_US * 1000};
        int n = q_wait(uq, evs, 256, waits ? &taken : NULL);
        if (n <= 0) {
            waits = still_waiting(1);
            continue;
        }
#ifndef __APPLE__
        // The timer rings until it's read: once is enough. Before looking at
        // anything else, so that a ring that comes meanwhile isn't lost.
        for (int i = 0; i < n; i++) {
            uint64_t x;
            if (evs[i].data.u64 == DEADLINE_TAG && read(deadline_fds[1], &x, sizeof x) < 0) continue;
        }
#endif
        uint64_t rang = ticks();
        // Does a worker see to it?
        int seen = 0;
        while (!seen && ticks() - atomic_load_explicit(&looked_at, memory_order_relaxed) < look) {
            nanosleep(&moment, NULL);
            seen = (int64_t)(atomic_load_explicit(&looked_at, memory_order_relaxed) - rang) > 0;
        }
        if (seen) {
            nanosleep(&rests, NULL);
            waits = still_waiting(0);
            continue;
        }
        n = q_wait(gkq, evs, 256, &NO_WAIT);
        atomic_store_explicit(&looked_at, ticks(), memory_order_relaxed);
        if (n > 0) q_handle(gkq, evs, n);
        for (int prio = 0; prio < 3; prio++) {
            BxProc *p;
            bx_lock(&me.lock);
            while ((p = take_first(&me, prio))) {
                BxWorker *w = best_for(prio, NULL);
                if (prio == PRIO_HIGH) work_at_once(w);
                push(w, p);
            }
            bx_unlock(&me.lock);
        }
        // The counts move to a worker's: first what runs, so that nobody
        // finds a moment in which nothing does (check_deadlock).
        int64_t active = atomic_exchange(&me.n_active, 0), io = atomic_exchange(&me.n_io, 0);
        atomic_fetch_add(&workers[0].n_active, active);
        atomic_fetch_add(&workers[0].n_io, io);
        waits = nworkers > 1 && still_waiting(0);
    }
    return NULL;
}

static void start_thread(pthread_attr_t *attr, void *(*fn)(void *), void *arg);
// The queues and the timer that no program goes without, made before it runs.
static int first_queue(int *wakefd) {
    int q = q_new(wakefd);
    if (q < 0) bx_fatal("cannot start: the system gives no file number for BinX's own use (see `ulimit -n`)");
    return q;
}

static void lookout_start(void) {
    static _Atomic int asked;
    if (sim_on || atomic_load(&asked) || atomic_exchange(&asked, 1)) return;
    int wake, q = q_new(&wake);
    if (q < 0 || q_clock(q, 1) < 0) {
        // No free file number: without it, for now. The next process that is
        // urgent asks again.
        if (q >= 0) close(q);
        if (q >= 0 && wake >= 0) close(wake);
        atomic_store(&asked, 0);
        return;
    }
    uwake = wake;
    uq = q;
    atomic_store_explicit(&has_lookout, 1, memory_order_release);
    pthread_attr_t attr;
    pthread_attr_init(&attr);
    stack_size(&attr, 1 << 20); // as the monitor's
    pthread_attr_setdetachstate(&attr, PTHREAD_CREATE_DETACHED);
    sigset_t all, old;
    sigfillset(&all);
    pthread_sigmask(SIG_BLOCK, &all, &old); // signals go to the workers, not here
    start_thread(&attr, lookout, NULL);
    pthread_sigmask(SIG_SETMASK, &old, NULL);
    pthread_attr_destroy(&attr);
    // Time limits have one timer: it's the lookout's from now on.
    bx_lock(&dlock);
    armed_at = INT64_MAX;
    deadline_arm(wait_now());
    bx_unlock(&dlock);
}

// A thread the program can't do without: never go on, silently, without it.
static void start_thread(pthread_attr_t *attr, void *(*fn)(void *), void *arg) {
    pthread_t t;
    int err = pthread_create(&t, attr, fn, arg);
    if (!err) return;
    fprintf(stderr, "binx: cannot start a thread: %s\n", strerror(err));
    exit(101);
}

void bx_temp_helper(int argc, char **argv); // temp.c
void bx_parent_watch(void); // signal.c
void bx_first_process(void);

#ifdef BX_RUNTIME_COVERAGE
void bx_cov_file(void) {
    // The runtime's counters go to their own file: they're read with the C
    // compiler's tools, which may not read the Rust compiler's format.
    // A file per run: `%u` becomes the process id and the time in
    // nanoseconds. Different programs can't share a file (their counters
    // don't merge), and a reused process id can't overwrite an older run.
    const char *runtime_profile = getenv("BINX_RUNTIME_PROFILE");
    if (runtime_profile && *runtime_profile) {
        static char unique[1200];
        const char *u = strstr(runtime_profile, "%u");
        if (u) {
            struct timespec ts;
            clock_gettime(CLOCK_REALTIME, &ts);
            snprintf(unique, sizeof unique, "%.*s%ld-%lld-%ld%s", (int)(u - runtime_profile),
                     runtime_profile, (long)getpid(), (long long)ts.tv_sec, (long)ts.tv_nsec, u + 2);
            runtime_profile = unique;
        }
        __llvm_profile_set_filename(runtime_profile);
    }
}
#endif

int main(int argc, char **argv) {
    bx_temp_helper(argc, argv);
    bx_os_set_args(argc, argv);
    // Line-buffered: each printed line appears at once, even in a log file
    // of a long-running server.
    setvbuf(stdout, NULL, _IOLBF, 1 << 16);
    // Writing to who has gone fails, and is told to who wrote: a file (fs), a socket,
    // another program's input. For the output itself: bx_out. (A program that this one
    // starts begins with the usual: command.c.)
    signal(SIGPIPE, SIG_IGN);
    signal(SIGXFSZ, SIG_IGN); // a file over the limit on sizes (ulimit -f): that write fails
    bx_cov_file();
    bx_cov_init();
    bx_profile_init();
    crash_signals();

    long cpus = sysconf(_SC_NPROCESSORS_ONLN);
    const char *env = getenv("BINX_WORKERS");
    if (env && !*env) env = NULL;
    nworkers = (int)cpus;
    if (env) {
        char *end;
        long n = strtol(env, &end, 10);
        if (*end || n < 1 || n > 256) bx_fatal("BINX_WORKERS must be a whole number from 1 to 256, like BINX_WORKERS=4");
        nworkers = (int)n;
    }
    // binx.json's "processes": {"cores": 4}: for the whole program.
    if (!env && bx_opt_proc_cores && bx_opt_proc_cores < nworkers) nworkers = (int)bx_opt_proc_cores;
    const char *seed = getenv("BINX_SEED");
    if (seed && *seed) {
        char *end;
        unsigned long long v = strtoull(seed, &end, 10);
        if (*end) bx_fatal("BINX_SEED must be a whole number, like BINX_SEED=42");
        sim_on = 1;
        sim_rng = v;
        sim_seed = v;
        sim_budget = SIM_SLICE;
        nworkers = 1;
    }
    bx_c_helper_start(); // isolated C (native.c): before threads and the sandbox
    guard_init();
    bx_simnet_init(sim_on);
    if (bx_opt_top) {
        top_started_ms = steady_ns() / 1000000;
        const char *name = argc > 0 ? argv[0] : "", *base = strrchr(name, '/');
        snprintf(top_program, sizeof top_program, "%s", base ? base + 1 : name);
        if (bx_opt_sandbox[0]) top_listen(1);
        else top_at = steady_ns() / 1000000 + TOP_AFTER_MS;
    }
    // binx.json's "sandbox", before any other thread starts, so the
    // system's rules cover them all (runtime/sandbox.c).
    bx_traps_init();
    bx_acts_init();
    bx_sandbox_apply();
    bx_parent_watch();
    bx_first_process();
    if (nworkers < 1) nworkers = 1;
    if (nworkers > 256) nworkers = 256;
    workers = aligned_alloc(_Alignof(BxWorker), sizeof(BxWorker) * (size_t)nworkers);
    watch_seen = calloc((size_t)nworkers, sizeof(uint64_t));
    long_ticks = ticks_of_us(LONG_US);
    share_ticks = ticks_of_us(SHARE_US);
    stall_ticks = ticks_of_us(STALL_US);
    if (!workers || !watch_seen) bx_fatal("out of memory");
    memset(workers, 0, sizeof(BxWorker) * (size_t)nworkers);
    // One slot per possible socket. Untouched pages cost no memory.
    struct rlimit rl;
    nfds = getrlimit(RLIMIT_NOFILE, &rl) == 0 && rl.rlim_cur != RLIM_INFINITY ? (int64_t)rl.rlim_cur : 65536;
    if (nfds > (1 << 20)) nfds = 1 << 20;
    fds = calloc((size_t)nfds, sizeof(FdSlot));
    if (!fds) bx_fatal("out of memory");
    if (bx_opt_proc_together) project_group = group_new(bx_opt_proc_together);
    gkq = first_queue(&gwake);
    if (q_clock(gkq, 0) < 0) bx_fatal("cannot start: the system gives no file number for BinX's own use (see `ulimit -n`)");
    for (int i = 0; i < nworkers; i++) {
        BxWorker *w = &workers[i];
        w->id = i;
        w->lock = BX_LOCK_INIT;
        w->kq = first_queue(&w->wakefd);
    }
    // Before the first thread: from then on the program runs, and it may take
    // every file number there is.
    monitor_q = first_queue(&monitor_wake);

    code_start = bx_frame_count ? bx_frame_table[0].start : 0;
    BxProc *m = new_proc((void *)bx_main);
    m->is_main = 1;
    main_proc = m;
    top_add(m, &workers[0]);
    top_start();
    clock_gettime(CLOCK_MONOTONIC, &stats_started_at);
    workers[0].n_active = 1;
    workers[0].head = workers[0].tail = m;
    workers[0].qlen = 1; // counted like any other queued process

    pthread_attr_t attr;
    pthread_attr_init(&attr);
    stack_size(&attr, 8 << 20); // C code (and deep frees) run here
    for (int i = 1; i < nworkers; i++) start_thread(&attr, worker_loop, &workers[i]);
    pthread_attr_t small;
    pthread_attr_init(&small);
    stack_size(&small, 1 << 20); // only the pages used cost memory
    start_thread(&small, monitor, NULL);
    worker_loop(&workers[0]);
    return 0;
}
