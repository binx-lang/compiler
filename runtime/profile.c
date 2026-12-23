// `binx profile` (src/profile.rs): where a program spends its time and where
// it allocates memory.
//
// Started only when BINX_PROFILE names a file. Then a timer interrupts the
// program 1000 times per second of CPU time it uses (SIGPROF), and each
// interruption records the call stack it found, by following frame pointers
// (every BinX, LLVM and runtime function keeps one). Allocations that reach
// the allocator's slow paths (a new batch of small blocks, or a large block)
// record theirs too, with how many bytes they stand for. At exit everything
// is written to the file, and binx turns the addresses back into names.
//
// A frame pointer is only followed while it points into a stack this thread
// is known to be using (its own, or the running process's, or that process's
// compute stack), so a function that doesn't keep one (in the C library) can
// end a stack early but never make the walk read memory it shouldn't.

#include "bx.h"

#include <errno.h>
#include <fcntl.h>
#include <pthread.h>
#include <signal.h>
#include <stdatomic.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <sys/time.h>
#include <time.h>
#include <unistd.h>
#if defined(__APPLE__)
#include <mach/mach.h>
#include <sys/ucontext.h>
#else
#include <ucontext.h>
#endif

extern _Thread_local BxWorker *bx_tls_worker;

enum { DEPTH = 64 };
// Records: [kind, weight, depth, pcs...]. Address space is reserved; memory
// is used only as it fills. 2^24 words: about 250,000 deep samples.
#define BUF_WORDS ((size_t)1 << 24)

int bx_prof_on;
static uint64_t *buf;
static _Atomic size_t used;
static _Atomic int64_t dropped;
static const char *out_path;

static void record(uint64_t kind, uint64_t weight, const uint64_t *pcs, int n);

// This thread's own stack, set when it starts (bx_profile_thread).
static _Thread_local uintptr_t thr_lo, thr_hi;

static void thread_bounds(void) {
#if defined(__APPLE__)
    pthread_t self = pthread_self();
    uintptr_t hi = (uintptr_t)pthread_get_stackaddr_np(self);
    thr_hi = hi;
    thr_lo = hi - pthread_get_stacksize_np(self);
#else
    pthread_attr_t a;
    if (pthread_getattr_np(pthread_self(), &a) == 0) {
        void *lo;
        size_t size;
        if (pthread_attr_getstack(&a, &lo, &size) == 0) {
            thr_lo = (uintptr_t)lo;
            thr_hi = (uintptr_t)lo + size;
        }
        pthread_attr_destroy(&a);
    }
#endif
}

// Every thread that runs processes handles signals on a stack of its own
// (sched.c, worker_loop): a process's stack starts at 256 bytes (it grows
// when a function needs more), and the frame the kernel writes for a signal
// takes about 1 KB on macOS and up to several on Linux, so a signal taken
// on it would overwrite the memory below it.
//
// Each stays for the thread's life, which is the program's. They're listed
// here so they stay reachable: leak checkers (macOS's `leaks`, run with
// BINX_SYSTEM_MALLOC=1 by tests/leaks.rs) then report nothing.
static void *alt_stacks[1024];
static _Atomic int n_alt_stacks;

void bx_alt_stack(void) {
    stack_t now;
    if (sigaltstack(NULL, &now) == 0 && !(now.ss_flags & SS_DISABLE)) return; // one is set
    stack_t ss = {.ss_sp = malloc(64 << 10), .ss_size = 64 << 10, .ss_flags = 0};
    if (!ss.ss_sp) return;
    sigaltstack(&ss, NULL);
    int i = atomic_fetch_add(&n_alt_stacks, 1);
    if (i < 1024) alt_stacks[i] = ss.ss_sp;
}

#if defined(__APPLE__)
// macOS: its profiling timer fires every few ms, mostly as the kernel
// returns, which skews where samples land. So a thread of our own samples
// instead, as macOS's profilers do: every millisecond it pauses each
// thread that is running (not waiting), reads its registers, follows its
// frame pointers with reads the kernel checks (a bad address is an error,
// not a crash), and lets it go.
enum { MAX_THREADS = 256 };
static thread_act_t threads[MAX_THREADS];
static _Atomic int nthreads;
// Each thread's CPU time (microseconds) at its last sample.
static uint64_t last_cpu[MAX_THREADS];

static int safe_read(uintptr_t at, uintptr_t out[2]) {
    vm_size_t got = 0;
    return vm_read_overwrite(mach_task_self(), (vm_address_t)at, 16, (vm_address_t)out, &got) == KERN_SUCCESS && got == 16;
}

// A sample counts for the CPU time the thread used since its last one, as
// macOS measures it: not the clock time since the last round, which on a
// busy computer (the sampler itself waiting for a core) would give one
// sample a long stretch of time the thread didn't spend there.
static void sample_thread(int i) {
    thread_act_t t = threads[i];
    thread_basic_info_data_t info;
    mach_msg_type_number_t n = THREAD_BASIC_INFO_COUNT;
    if (thread_info(t, THREAD_BASIC_INFO, (thread_info_t)&info, &n) != KERN_SUCCESS) return;
    uint64_t cpu = (uint64_t)(info.user_time.seconds + info.system_time.seconds) * 1000000 +
                   (uint64_t)(info.user_time.microseconds + info.system_time.microseconds);
    if (info.run_state != TH_STATE_RUNNING) {
        last_cpu[i] = cpu; // what it used before waiting belongs to no sample
        return;
    }
    uint64_t us = cpu > last_cpu[i] ? cpu - last_cpu[i] : 0;
    last_cpu[i] = cpu;
    if (!us) return;
    if (thread_suspend(t) != KERN_SUCCESS) return;
    uintptr_t pc = 0, fp = 0;
#if defined(__aarch64__)
    arm_thread_state64_t st;
    mach_msg_type_number_t cnt = ARM_THREAD_STATE64_COUNT;
    if (thread_get_state(t, ARM_THREAD_STATE64, (thread_state_t)&st, &cnt) == KERN_SUCCESS) {
        pc = (uintptr_t)arm_thread_state64_get_pc(st);
        fp = (uintptr_t)arm_thread_state64_get_fp(st);
    }
#else
    x86_thread_state64_t st;
    mach_msg_type_number_t cnt = x86_THREAD_STATE64_COUNT;
    if (thread_get_state(t, x86_THREAD_STATE64, (thread_state_t)&st, &cnt) == KERN_SUCCESS) {
        pc = st.__rip;
        fp = st.__rbp;
    }
#endif
    uint64_t pcs[DEPTH];
    int depth = 0;
    if (pc) {
        pcs[depth++] = pc;
        uintptr_t frame[2];
        while (depth < DEPTH && fp && (fp & 7) == 0 && safe_read(fp, frame)) {
            if (!frame[1]) break;
            pcs[depth++] = (frame[1] & 0x0000ffffffffffffULL) - 1; // without a pointer signature
            if (frame[0] == fp) break;
            fp = frame[0];
        }
    }
    thread_resume(t);
    if (depth) record(1, us, pcs, depth);
}

static void *sampler(void *arg) {
    (void)arg;
    struct timespec ms = {0, 1000000};
    for (;;) {
        nanosleep(&ms, NULL);
        int n = atomic_load(&nthreads);
        for (int i = 0; i < n; i++) sample_thread(i);
    }
    return NULL;
}
#endif

void bx_profile_thread(void) {
    if (!bx_prof_on) return;
    thread_bounds();
#if defined(__APPLE__)
    int i = atomic_fetch_add(&nthreads, 1);
    if (i < MAX_THREADS) threads[i] = pthread_mach_thread_np(pthread_self());
    else atomic_store(&nthreads, MAX_THREADS);
#endif
}

typedef struct {
    uintptr_t lo[3], hi[3];
    int n;
} Ranges;

static void add(Ranges *r, uintptr_t lo, uintptr_t hi) {
    if (lo && hi > lo) {
        r->lo[r->n] = lo;
        r->hi[r->n] = hi;
        r->n++;
    }
}

static int inside(const Ranges *r, uintptr_t fp) {
    for (int i = 0; i < r->n; i++)
        if (fp >= r->lo[i] && fp + 16 <= r->hi[i]) return 1;
    return 0;
}

// Follows frame pointers from `fp`; pcs[0] is `pc`. Returns the depth.
static int walk(uintptr_t pc, uintptr_t fp, uint64_t *pcs) {
    Ranges r = {.n = 0};
    add(&r, thr_lo, thr_hi);
    BxWorker *w = bx_tls_worker;
    BxProc *p = w ? w->current : NULL;
    if (p) {
        add(&r, (uintptr_t)p->stack_lo, (uintptr_t)p->stack_hi);
        if (p->cstack) add(&r, (uintptr_t)p->cstack - CSTACK_SIZE, (uintptr_t)p->cstack);
    }
    int n = 0;
    pcs[n++] = pc;
    while (n < DEPTH && fp && (fp & 7) == 0 && inside(&r, fp)) {
        uintptr_t next = ((const uintptr_t *)fp)[0];
        uintptr_t ret = ((const uintptr_t *)fp)[1];
        if (!ret) break;
        pcs[n++] = ret - 1; // inside the call, not after it
        if (next == fp) break;
        fp = next;
    }
    return n;
}

static void record(uint64_t kind, uint64_t weight, const uint64_t *pcs, int n) {
    size_t at = atomic_fetch_add_explicit(&used, (size_t)n + 3, memory_order_relaxed);
    if (at + (size_t)n + 3 > BUF_WORDS) {
        atomic_fetch_add_explicit(&dropped, 1, memory_order_relaxed);
        return;
    }
    buf[at] = kind;
    buf[at + 1] = weight;
    buf[at + 2] = (uint64_t)n;
    memcpy(&buf[at + 3], pcs, (size_t)n * 8);
}

#if !defined(__APPLE__)
static void on_tick(int sig, siginfo_t *info, void *ctx) {
    (void)sig;
    (void)info;
    int saved = errno;
    ucontext_t *uc = ctx;
    uintptr_t pc, fp;
#if defined(__APPLE__) && defined(__aarch64__)
    pc = uc->uc_mcontext->__ss.__pc;
    fp = uc->uc_mcontext->__ss.__fp;
#elif defined(__APPLE__) && defined(__x86_64__)
    pc = uc->uc_mcontext->__ss.__rip;
    fp = uc->uc_mcontext->__ss.__rbp;
#elif defined(__aarch64__)
    pc = uc->uc_mcontext.pc;
    fp = uc->uc_mcontext.regs[29];
#else
    pc = (uintptr_t)uc->uc_mcontext.gregs[REG_RIP];
    fp = (uintptr_t)uc->uc_mcontext.gregs[REG_RBP];
#endif
    uint64_t pcs[DEPTH];
    int n = walk(pc, fp, pcs);
    record(1, 1000, pcs, n); // 1 ms, in microseconds
    errno = saved;
}
#endif

// The allocator's slow paths (runtime.c): `bytes` stand for this
// allocation and the ones the batch it made will serve.
__attribute__((noinline)) void bx_profile_alloc(int64_t bytes) {
    uint64_t pcs[DEPTH];
    uintptr_t fp = (uintptr_t)__builtin_frame_address(0);
    if (!thr_hi) thread_bounds();
    int n = walk((uintptr_t)__builtin_return_address(0), fp, pcs);
    // pcs[1] repeats the return address found through our own frame.
    if (n > 1 && pcs[1] == pcs[0] - 1) {
        memmove(&pcs[1], &pcs[2], (size_t)(n - 2) * 8);
        n--;
    }
    record(2, (uint64_t)bytes, pcs, n);
}

// Writing the file with write() only, so it can also run from a signal
// handler (a program stopped by Ctrl-C).
static void put(int fd, const char *s, size_t len) {
    while (len > 0) {
        ssize_t k = write(fd, s, len);
        if (k <= 0) return;
        s += k;
        len -= (size_t)k;
    }
}

static size_t hex(char *out, uint64_t v) {
    char tmp[16];
    size_t n = 0;
    do {
        tmp[n++] = "0123456789abcdef"[v & 15];
        v >>= 4;
    } while (v);
    for (size_t i = 0; i < n; i++) out[i] = tmp[n - 1 - i];
    return n;
}

static _Atomic int written;

static void dump(void) {
    if (atomic_exchange(&written, 1)) return;
    bx_prof_on = 0;
#if defined(__APPLE__)
    atomic_store(&nthreads, 0); // the sampler stops sampling
#else
    struct itimerval off = {{0, 0}, {0, 0}};
    setitimer(ITIMER_PROF, &off, NULL);
#endif
    int fd = open(out_path, O_WRONLY | O_CREAT | O_TRUNC, 0644);
    if (fd < 0) return;
    char line[64 * 17 + 64];
    size_t k = 0;
    memcpy(line, "binx-profile 1\nanchor ", 22);
    k = 22;
    k += hex(line + k, (uint64_t)(uintptr_t)&bx_profile_alloc);
    line[k++] = '\n';
    memcpy(line + k, "dropped ", 8);
    k += 8;
    k += hex(line + k, (uint64_t)atomic_load(&dropped));
    line[k++] = '\n';
    put(fd, line, k);
    size_t end = atomic_load(&used);
    if (end > BUF_WORDS) end = BUF_WORDS;
    for (size_t at = 0; at + 3 <= end;) {
        uint64_t kind = buf[at], weight = buf[at + 1], n = buf[at + 2];
        if (at + 3 + n > end || n > DEPTH) break;
        k = 0;
        line[k++] = kind == 1 ? 't' : 'a';
        line[k++] = ' ';
        k += hex(line + k, weight);
        for (uint64_t i = 0; i < n; i++) {
            line[k++] = ' ';
            k += hex(line + k, buf[at + 3 + i]);
        }
        line[k++] = '\n';
        put(fd, line, k);
        at += 3 + n;
    }
    close(fd);
}

// Ctrl-C or SIGTERM in a program that doesn't handle them itself: write
// the profile, then stop as the signal would have.
static void on_stop(int sig) {
    dump();
    signal(sig, SIG_DFL);
    kill(getpid(), sig); // not raise: the sandbox only lets it signal itself by process
}

void bx_profile_init(void) {
    out_path = getenv("BINX_PROFILE");
    if (!out_path || !*out_path) return;
    buf = mmap(NULL, BUF_WORDS * 8, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANON, -1, 0);
    if (buf == MAP_FAILED) return;
    bx_prof_on = 1;
    thread_bounds();
    atexit(dump);
    struct sigaction stop;
    memset(&stop, 0, sizeof stop);
    stop.sa_handler = on_stop;
    stop.sa_flags = SA_ONSTACK;
    sigemptyset(&stop.sa_mask);
    sigaction(SIGINT, &stop, NULL);
    sigaction(SIGTERM, &stop, NULL);
#if defined(__APPLE__)
    pthread_t t;
    pthread_attr_t attr;
    pthread_attr_init(&attr);
    pthread_attr_setdetachstate(&attr, PTHREAD_CREATE_DETACHED);
    pthread_create(&t, &attr, sampler, NULL);
    pthread_attr_destroy(&attr);
#else
    struct sigaction sa;
    memset(&sa, 0, sizeof sa);
    sa.sa_sigaction = on_tick;
    sa.sa_flags = SA_SIGINFO | SA_RESTART | SA_ONSTACK;
    sigemptyset(&sa.sa_mask);
    sigaction(SIGPROF, &sa, NULL);
    struct itimerval every = {{0, 1000}, {0, 1000}};
    setitimer(ITIMER_PROF, &every, NULL);
#endif
}
