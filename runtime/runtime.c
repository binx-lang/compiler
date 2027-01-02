// BinX runtime: memory management (reference counting with copy-on-write),
// strings, lists, networking, printing and runtime errors.
// Layouts and the meaning of the header are described in bx.h.

#include "bx.h"

#include <arpa/inet.h>
#include <ctype.h>
#include <errno.h>
#include <fcntl.h>
#include <poll.h>
#include <netinet/in.h>
#include <netinet/tcp.h>
#include <signal.h>
#include <stdio.h>
#include <stdlib.h>
#include <time.h>
#include <string.h>
#include <pthread.h>
#ifdef __APPLE__
#include <malloc/malloc.h>
#else
#include <malloc.h>
#endif
#include <sys/mman.h>
#include <sys/socket.h>
#include <unistd.h>

static const BxDesc STR_DESC = {K_STR, 0, 0};
static const BxDesc BOX_DESC = {K_BOX, 0, 0};
static const BxDesc LIST_DESCS[3] = {{K_LIST, 0, LIST_VALS}, {K_LIST, 0, LIST_REFS}, {K_LIST, 0, LIST_BYTES}};

// ---------------------------------------------------------------- memory
//
// Small blocks (up to 1,024 bytes: strings, decimals, structs, boxes, list
// headers, item buffers, new process stacks) come from 64 KB spans carved
// out of one reserved address range. Each span holds blocks of one size
// class (16, 32, ... 256 bytes, then 320, 384, 448, 512, 640, 768, 896 and
// 1,024: at most a fifth is wasted), and each worker thread keeps a free
// list per class, so allocating and freeing are a few instructions with no
// lock. A block freed on another thread joins that thread's list. Bigger
// blocks use malloc. Freed small blocks are reused, not given back to the
// operating system.
//
// BINX_SYSTEM_MALLOC=1 sends every block to malloc, for tools that watch
// malloc (macOS's `leaks`).

#define SMALL_MAX 1024
#define STEPS_MAX 256 // up to here, a class every 16 bytes
#define PROC_CLASS (STEPS_MAX / 16 + 8) // the class of processes' records: see bx_each_proc
#define NCLASS (PROC_CLASS + 1)
#define SPAN_SHIFT 16
#define SPAN ((size_t)1 << SPAN_SHIFT)
#ifdef BX_TSAN
#define ARENA_SIZE ((size_t)4 << 30) // the thread sanitizer keeps most addresses for itself
#else
#define ARENA_SIZE ((size_t)64 << 30) // address space only: pages are used as touched
#endif

static char *arena_lo, *arena_hi; // NULL, NULL: small blocks use malloc
static _Atomic size_t arena_used;
static uint8_t span_class[ARENA_SIZE >> SPAN_SHIFT]; // class + 1 per span
static _Atomic int arena_state;                      // 0 not set up, 1 on, 2 off
static pthread_once_t arena_once = PTHREAD_ONCE_INIT;

typedef struct {
    void *free[NCLASS];
    uint32_t nfree[NCLASS]; // how many blocks each free list holds
    char *bump[NCLASS], *end[NCLASS];
    // Memory per process: bytes this thread allocated minus what it freed,
    // that count when the running process's turn began, and how much it may
    // grow by in this turn (INT64_MAX: no limit). The limit is checked only
    // when this thread takes new memory (small_refill, big blocks).
    int64_t bytes, start, budget;
} SmallCache;

// Blocks freed by one thread but allocated by another would pile up in the
// freeing thread's lists forever (one process starts many, others finish
// them: the starter keeps carving new memory). So a list that reaches two
// batches hands one to a shared pool, where any thread that runs out takes
// it back. A batch is a free list whose first block keeps
// the next batch in its second word.
//
// A batch is 256 blocks, or 64 KB of them when they're bigger than 256 bytes.
#define PROC_SIZE sizeof(BxProc)
#define EACH_CLASS(X)                                                                              \
    X(16) X(32) X(48) X(64) X(80) X(96) X(112) X(128) X(144) X(160) X(176) X(192) X(208) X(224)    \
    X(240) X(256) X(320) X(384) X(448) X(512) X(640) X(768) X(896) X(1024) X(PROC_SIZE)
#define BATCH_OF(size) ((size) <= STEPS_MAX ? 256 : (int)(SPAN / (size)))
#define X(size) {size, 2 * BATCH_OF(size)},
static const struct {
    uint32_t size, full; // of the free list: hand over a batch
} classes[NCLASS] = {EACH_CLASS(X)};
#undef X

// The class of a block of 257 to 1,024 bytes, by steps of 64.
static const uint8_t mid_class[] = {16, 17, 18, 19, 20, 20, 21, 21, 22, 22, 23, 23};
static inline unsigned class_of(size_t size) {
    return size <= STEPS_MAX ? (unsigned)((size - 1) >> 4) : mid_class[(size - STEPS_MAX - 1) >> 6];
}

static struct {
    bx_lock_t lock; // all zero bits: unlocked
    _Atomic(void *) batches;
} shared_free[NCLASS];

static __attribute__((noinline)) void give_batch(SmallCache *k, unsigned c) {
    void *head = k->free[c], *last = head;
    int batch = (int)classes[c].full / 2;
    for (int i = 1; i < batch; i++) last = *(void **)last;
    k->free[c] = *(void **)last;
    k->nfree[c] -= (uint32_t)batch;
    *(void **)last = NULL;
    bx_lock(&shared_free[c].lock);
    ((void **)head)[1] = atomic_load_explicit(&shared_free[c].batches, memory_order_relaxed);
    atomic_store_explicit(&shared_free[c].batches, head, memory_order_relaxed);
    bx_unlock(&shared_free[c].lock);
}

static int take_batch(SmallCache *k, unsigned c) {
    if (!atomic_load_explicit(&shared_free[c].batches, memory_order_relaxed)) return 0;
    bx_lock(&shared_free[c].lock);
    void *b = atomic_load_explicit(&shared_free[c].batches, memory_order_relaxed);
    if (b) atomic_store_explicit(&shared_free[c].batches, ((void **)b)[1], memory_order_relaxed);
    bx_unlock(&shared_free[c].lock);
    if (!b) return 0;
    k->free[c] = b;
    k->nfree[c] = classes[c].full / 2;
    return 1;
}

// Each thread's cache. On macOS a _Thread_local costs a function call per
// access, so the cache hangs off a pthread key read straight from the
// thread's key array (what pthread_getspecific itself does), checked once
// at start-up. Linux reaches a _Thread_local in one instruction.
#ifdef __APPLE__
static pthread_key_t small_key;
static int small_keyed;  // small_key exists (also with BINX_SYSTEM_MALLOC)
static int small_direct; // the direct read was checked and works
static inline SmallCache *cache_get(void) {
    if (__builtin_expect(small_direct, 1)) {
        uintptr_t tsd;
        __asm__("mrs %0, TPIDRRO_EL0" : "=r"(tsd));
        return ((SmallCache **)(tsd & ~(uintptr_t)7))[small_key];
    }
    return small_keyed ? pthread_getspecific(small_key) : NULL;
}
static void arena_init(void);
static SmallCache *cache_new(void) {
    // The key must exist before a cache is stored under it, even when no
    // small block was allocated yet, or with BINX_SYSTEM_MALLOC (once,
    // every turn made a new cache, stored under a key never created).
    pthread_once(&arena_once, arena_init);
    if (!small_keyed) bx_fatal("cannot set up the allocator's per-thread key");
    SmallCache *k = calloc(1, sizeof(SmallCache));
    if (!k) bx_fatal("out of memory");
    k->budget = INT64_MAX;
    pthread_setspecific(small_key, k);
    return k;
}
#else
static _Thread_local SmallCache small_tls;
static _Thread_local int small_ready;
static inline SmallCache *cache_get(void) { return small_ready ? &small_tls : NULL; }
static SmallCache *cache_new(void) {
    small_ready = 1;
    small_tls.budget = INT64_MAX;
    return &small_tls;
}
#endif

#ifdef BX_ASAN
// The leak checker doesn't know this area: what only a process that still
// works holds (its values, its record) would count as forgotten when the
// program ends. So it's told where to look, just before it does.
static void arena_known(void) {
    size_t used = atomic_load(&arena_used);
    if (used) __lsan_register_root_region(arena_lo, used < ARENA_SIZE ? used : ARENA_SIZE);
}
#endif

static void arena_init(void) {
#ifdef __APPLE__
    // The per-thread key first: the memory counts use it in every mode.
    if (pthread_key_create(&small_key, NULL) != 0) {
        atomic_store(&arena_state, 2);
        return;
    }
    small_keyed = 1;
    static SmallCache probe;
    pthread_setspecific(small_key, &probe);
    small_direct = 1;
    small_direct = cache_get() == &probe;
    pthread_setspecific(small_key, NULL);
#endif
    const char *e = getenv("BINX_SYSTEM_MALLOC");
    int off = e && *e && strcmp(e, "0") != 0;
    void *p = MAP_FAILED;
    if (!off) p = mmap(NULL, ARENA_SIZE + SPAN, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANON | MAP_NORESERVE, -1, 0);
    if (p == MAP_FAILED) {
        atomic_store(&arena_state, 2);
        return;
    }
    arena_lo = (char *)(((uintptr_t)p + SPAN - 1) & ~(uintptr_t)(SPAN - 1));
    arena_hi = arena_lo + ARENA_SIZE;
#ifdef BX_ASAN
    atexit(arena_known);
#endif
    atomic_store(&arena_state, 1);
}

void bx_mem_over(void); // sched.c

// The running process went over its memory limit: stop it (once).
static __attribute__((noinline)) void over_budget(SmallCache *k) {
    k->budget = INT64_MAX;
    bx_mem_over();
}

static inline void grew(SmallCache *k, int64_t n) {
    k->bytes += n;
    if (__builtin_expect(k->bytes - k->start > k->budget, 0)) over_budget(k);
}

#ifdef BX_OWNER
enum { BIG_HEAD = 16 }; // before a big block: its owner (see "owners")
#else
enum { BIG_HEAD = 0 };
#endif

static size_t block_size(void *p) {
#ifdef __APPLE__
    return malloc_size((char *)p - BIG_HEAD);
#else
    return malloc_usable_size((char *)p - BIG_HEAD);
#endif
}

static void *big_alloc(size_t size) {
    char *p = malloc(size + BIG_HEAD);
    if (!p) bx_fatal("out of memory");
    p += BIG_HEAD;
    SmallCache *k = cache_get();
    if (k) grew(k, (int64_t)block_size(p));
    return p;
}

void bx_turn_begin(int64_t budget) {
    SmallCache *k = cache_get();
    if (!k) k = cache_new();
    k->start = k->bytes;
    k->budget = budget;
}

int64_t bx_turn_end(void) {
    SmallCache *k = cache_get();
    if (!k) return 0;
    k->budget = INT64_MAX;
    return k->bytes - k->start;
}

int64_t bx_turn_used(void) {
    SmallCache *k = cache_get();
    return k ? k->bytes - k->start : 0;
}

void bx_turn_move(int64_t n) {
    SmallCache *k = cache_get();
    if (k) k->start += n;
}

// `n` bytes that came in a message count from now on, and may be too many: only
// new memory is looked at as it's made (grew). No lock may be held.
void bx_turn_take(int64_t n) {
    SmallCache *k = cache_get();
    if (!k) return;
    k->start -= n;
    if (__builtin_expect(k->bytes - k->start > k->budget, 0)) over_budget(k);
}

// The slow path: set up the arena, or give this thread a new span.
static void *refill(unsigned c, size_t size) {
    if (atomic_load_explicit(&arena_state, memory_order_acquire) == 0) pthread_once(&arena_once, arena_init);
    if (atomic_load_explicit(&arena_state, memory_order_acquire) != 1) return big_alloc(size);
    size_t sz = classes[c].size;
    SmallCache *k = cache_get();
    if (!k) k = cache_new();
    grew(k, (int64_t)sz);
    if (k->free[c] || take_batch(k, c)) {
        void *p = k->free[c];
        k->free[c] = *(void **)p;
        k->nfree[c]--;
        return p;
    }
    if (k->bump[c] && k->bump[c] < k->end[c]) {
        void *p = k->bump[c];
        k->bump[c] += sz;
        return p;
    }
    size_t off = atomic_fetch_add(&arena_used, SPAN);
    if (off + SPAN > ARENA_SIZE) return big_alloc(size); // reserved range used up
    char *span = arena_lo + off;
    __atomic_store_n(&span_class[off >> SPAN_SHIFT], (uint8_t)(c + 1), __ATOMIC_RELEASE); // bx_each_proc looks
    k->bump[c] = span + sz;
    k->end[c] = span + (SPAN / sz) * sz;
    return span;
}

static __attribute__((noinline)) void *small_refill(size_t size) { return refill(class_of(size), size); }

#ifdef BX_PROFILING
// binx profile: one sample every 64 KB allocated, standing for those bytes.
enum { PROF_EVERY = 64 << 10 };
static _Thread_local int64_t prof_left = PROF_EVERY;
#endif

#ifdef BX_OWNER
static void *alloc_block(size_t size);
static void own_new(void *p);
static void own_freed(void *p);

void *bx_alloc(size_t size) {
    void *p = alloc_block(size);
    own_new(p);
    return p;
}

static void *alloc_block(size_t size) {
#else
void *bx_alloc(size_t size) {
#endif
#ifdef BX_PROFILING
    if (bx_prof_on && (prof_left -= (int64_t)size) < 0) {
        int64_t bytes = PROF_EVERY - prof_left;
        prof_left = PROF_EVERY;
        bx_profile_alloc(bytes);
    }
#endif
    if (__builtin_expect(size - 1 < STEPS_MAX, 1)) {
        unsigned c = (unsigned)((size - 1) >> 4);
        SmallCache *k = arena_lo ? cache_get() : NULL;
        void *p;
        if (__builtin_expect(k && (p = k->free[c]) != NULL, 1)) {
            k->free[c] = *(void **)p;
            k->nfree[c]--;
            k->bytes += (int64_t)(c + 1) << 4;
            return p;
        }
        return small_refill(size);
    }
    if (size - 1 < SMALL_MAX) {
        unsigned c = class_of(size);
        SmallCache *k = arena_lo ? cache_get() : NULL;
        void *p;
        if (__builtin_expect(k && (p = k->free[c]) != NULL && k->budget == INT64_MAX, 1)) {
            k->free[c] = *(void **)p;
            k->nfree[c]--;
            k->bytes += classes[c].size;
            return p;
        }
        return small_refill(size);
    }
    return big_alloc(size);
}

// ---------------------------------------------------------------- processes
//
// The records of processes have spans of their own, so binx top finds every
// process by looking through those: starting one costs nothing more, and no
// list has to be kept. A record without a `serial` is free (stack_free).

static __attribute__((noinline)) void *proc_refill(void) { return refill(PROC_CLASS, PROC_SIZE); }

void *bx_alloc_proc(void) {
    SmallCache *k = arena_lo ? cache_get() : NULL;
    void *p;
    if (__builtin_expect(k && (p = k->free[PROC_CLASS]) != NULL, 1)) {
        k->free[PROC_CLASS] = *(void **)p;
        k->nfree[PROC_CLASS]--;
        k->bytes += PROC_SIZE;
    } else {
        p = proc_refill();
    }
#ifdef BX_OWNER
    own_new(p);
#endif
    return p;
}

// Every record that is or was in use. The memory stays there for good, so
// reading it is always safe, but what it says may change meanwhile.
void bx_each_proc(void (*f)(BxProc *p, void *with), void *with) {
    if (!arena_lo) return;
    size_t used = atomic_load(&arena_used);
    if (used > ARENA_SIZE) used = ARENA_SIZE;
    for (size_t off = 0; off < used; off += SPAN) {
        if (__atomic_load_n(&span_class[off >> SPAN_SHIFT], __ATOMIC_ACQUIRE) != PROC_CLASS + 1) continue;
        BxProc *p = (BxProc *)(arena_lo + off);
        for (size_t i = 0; i < SPAN / PROC_SIZE; i++)
            if (__atomic_load_n(&p[i].serial, __ATOMIC_ACQUIRE)) f(&p[i], with);
    }
}

static inline int is_small(const void *p) { return (const char *)p >= arena_lo && (const char *)p < arena_hi; }
int bx_is_small(const void *p) { return is_small(p); }

void bx_free(void *p) {
#ifdef BX_OWNER
    own_freed(p);
#endif
    if (is_small(p)) {
        unsigned c = span_class[((const char *)p - arena_lo) >> SPAN_SHIFT] - 1u;
        SmallCache *k = cache_get();
        if (__builtin_expect(!k, 0)) k = cache_new();
        *(void **)p = k->free[c];
        k->free[c] = p;
        k->bytes -= classes[c].size;
        if (__builtin_expect(++k->nfree[c] >= classes[c].full, 0)) give_batch(k, c);
        return;
    }
    if (p) {
        SmallCache *k = cache_get();
        if (k) k->bytes -= (int64_t)block_size(p);
        p = (char *)p - BIG_HEAD;
    }
    free(p);
}

void *bx_realloc(void *p, size_t size) {
    if (!p) return bx_alloc(size);
    if (is_small(p)) {
        size_t have = classes[span_class[((const char *)p - arena_lo) >> SPAN_SHIFT] - 1].size;
        if (size <= have) return p;
        void *n = bx_alloc(size);
        memcpy(n, p, have);
        bx_free(p);
        return n;
    }
    SmallCache *k = cache_get();
    int64_t had = k ? (int64_t)block_size(p) : 0;
    char *n = realloc((char *)p - BIG_HEAD, size + BIG_HEAD);
    if (!n) bx_fatal("out of memory");
    n += BIG_HEAD;
    if (k) grew(k, (int64_t)block_size(n) - had);
    return n;
}

// ---------------------------------------------------------------- owners
//
// `--sanitize owner`, for tests. The counts of a process's values are plain
// numbers, so only one core at a time may touch them: the one running the
// process, or one freeing what it let go of. When that goes wrong, a count is
// one off, and the program crashes much later, somewhere else, sometimes.
//
// Here every value knows whose it is, and every process whose hands it's in,
// so the first wrong touch stops the program, also when no other core was
// there at that very moment. A value in a message is nobody's, until the
// first process that touches it. It's checked where values are used, apart
// from the locks that should make it so (sched.c, `held`): it must notice
// when those are wrong.
//
// Not seen: what compiled code writes into a list or a type it holds alone.
//
// Compiled code calls these functions only for some values, so when it leaves
// something in a register that they may use, it works by luck. Here they are
// called every time, and leave nothing in those registers (`rough`).
#ifdef BX_OWNER
#if __has_include(<execinfo.h>)
#include <execinfo.h>
#endif

enum { NOBODYS = 0 };
#define FREED UINT32_MAX
#define PROCS ((size_t)1 << 30) // address space: pages are used as touched
static _Atomic uint32_t *own_small; // whose, for every 16 bytes of the arena
static _Atomic uint32_t *own_hands; // the thread that has each process's values
static pthread_once_t own_once = PTHREAD_ONCE_INIT;
static _Atomic uint32_t own_threads;
static _Thread_local uint32_t own_now, own_me;
static void own_prove(uint32_t who);

static void *own_table(size_t n) {
    void *p = mmap(NULL, n * sizeof(uint32_t), PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANON | MAP_NORESERVE, -1, 0);
    if (p == MAP_FAILED) bx_fatal("no address space for `--sanitize owner`");
    return p;
}

static void own_init(void) {
    own_small = own_table(ARENA_SIZE >> 4);
    own_hands = own_table(PROCS);
}

static _Atomic uint32_t *own_slot(void *p) {
    pthread_once(&own_once, own_init);
    if (is_small(p)) return &own_small[((char *)p - arena_lo) >> 4];
    return (_Atomic uint32_t *)((char *)p - BIG_HEAD);
}

static void own_new(void *p) { atomic_store_explicit(own_slot(p), own_now, memory_order_relaxed); }

static void own_freed(void *p) {
    if (!p) return;
    if (atomic_exchange_explicit(own_slot(p), FREED, memory_order_relaxed) == FREED)
        bx_fatal("BinX's runtime freed a value twice (found by --sanitize owner)");
}

static _Noreturn void own_stop(const char *what) {
    fflush(stdout);
    fprintf(stderr,
            "owner: %s\n"
            "  This is a mistake in BinX's runtime, not in your program. Please report it:\n"
            "  https://github.com/binx-lang/compiler/issues\n",
            what);
#if __has_include(<execinfo.h>)
    void *at[32];
    backtrace_symbols_fd(at, backtrace(at, 32), 2);
#endif
    bx_exit_panic();
}

// This thread has the values of the process with this number in its hands from
// here on. The answer is for bx_own_leave.
uint32_t bx_own_enter(uint64_t serial) {
    pthread_once(&own_once, own_init);
    if (!own_me) own_me = atomic_fetch_add(&own_threads, 1) + 1;
    uint32_t before = own_now, who = (uint32_t)((serial & BX_SERIAL_COUNT) % (PROCS - 1)) + 1, none = 0;
    if (who == before) return before;
    if (!atomic_compare_exchange_strong(&own_hands[who], &none, own_me)) {
        char m[160];
        snprintf(m, sizeof m, "two cores have the values of process %u in their hands (threads %u and %u)", who, none, own_me);
        own_stop(m);
    }
    own_now = who;
    static _Atomic int proved;
    if (!atomic_exchange(&proved, 1)) own_prove(who);
    return before;
}

void bx_own_leave(uint32_t before) {
    if (own_now == before) return;
    if (own_now) atomic_store(&own_hands[own_now], 0);
    own_now = before;
}

static inline void rough(void) {
#ifdef __aarch64__
    // Large, as an address is: small numbers can be right by chance.
    __asm__ volatile("mov x1, #0x7fff0000\n mov x2, x1\n mov x3, x1\n mov x4, x1\n mov x5, x1\n mov x6, x1\n mov x7, x1\n"
                     "mov x9, x1\n mov x10, x1\n mov x11, x1\n mov x12, x1\n mov x13, x1\n mov x14, x1\n mov x15, x1"
                     ::: "x1", "x2", "x3", "x4", "x5", "x6", "x7", "x9", "x10", "x11", "x12", "x13", "x14", "x15");
#endif
}

// BINX_OWNER_PROVE: makes one of the mistakes, for the test that they're seen.
static void own_prove(uint32_t who) {
    const char *how = getenv("BINX_OWNER_PROVE");
    if (!how) return;
    BxStr *s = bx_str_from("latte", 5);
    if (!strcmp(how, "touch")) own_now = who + 1;
    if (!strcmp(how, "used")) bx_free(s);
    if (!strcmp(how, "hands")) {
        atomic_store(&own_hands[who + 1], own_me + 1);
        bx_own_enter(who); // the next process's number
    }
    bx_retain(s);
    bx_free(s);
    bx_free(s);
}

// `o`'s count is about to be read or changed: may this thread do that?
void bx_own(void *o) {
    BxHdr *h = o;
    if (!h || ((uintptr_t)o & 1)) return;
    int small = is_small(o);
    if (!small && h->rc <= 0) return; // a literal, or shared: anybody's
    _Atomic uint32_t *slot = own_slot(o);
    uint32_t whose = atomic_load_explicit(slot, memory_order_relaxed);
    if (whose != FREED && (h->rc <= 0 || whose == own_now)) return;
    if (whose == NOBODYS && (!own_now || atomic_compare_exchange_strong(slot, &whose, own_now))) return;
    char m[200];
    if (whose == FREED) {
        snprintf(m, sizeof m, "process %u used a value that was freed", own_now);
    } else {
        static const char *const KINDS[] = {[K_STR] = "text", [K_BOX] = "number", [K_DEC] = "Decimal", [K_MAP] = "Map", [K_STRUCT] = "type", [K_LIST] = "list"};
        unsigned k = (unsigned)h->desc->kind;
        const char *kind = k < sizeof KINDS / sizeof *KINDS && KINDS[k] ? KINDS[k] : "value";
        snprintf(m, sizeof m, "process %u touched a %s that belongs to process %u", own_now, kind, whose);
    }
    own_stop(m);
}
#endif

// ---------------------------------------------------------------- refcounts

void *bx_retain(void *o) {
    BxHdr *h = o;
    if (!h || ((uintptr_t)o & 1)) return o; // none, or an inline Decimal
    bx_own(o);
    if (h->rc > 0) h->rc++;
    else if (h->rc == RC_SHARED) atomic_fetch_add(&((BxShared *)h)->refs, 1);
#ifdef BX_OWNER
    rough();
#endif
    return o;
}

// Values may link to one another without end (a list made of `next: Node?`),
// but this C stack ends. So freeing and copying go down NEST values and
// leave what's deeper for later, on a list of its own.
enum { NEST = 64 };

static void bx_drop(BxHdr *h, int depth, BxDying *later);

static inline void free_after(BxHdr *h, BxDying *d) {
    h->rc = (int64_t)d->list;
    d->list = h;
}

// Frees what `d` holds until it's empty, or `d->left` values are freed.
void bx_free_some(BxDying *d) {
    BxHdr *h;
    while (d->left > 0 && (h = d->list) != NULL) {
        d->list = (BxHdr *)h->rc;
        bx_drop(h, 0, d);
    }
}

// Frees a value nothing refers to any more. A value that holds a million
// others would keep this core for 20 ms: after bx_opt_free_at_once of them,
// the rest is freed between the turns of the processes (bx_free_later).
void bx_drop_all(void *o) {
    BxDying d = {NULL, bx_opt_free_at_once};
    bx_drop(o, 0, &d);
    while (__builtin_expect(d.list != NULL, 0)) {
        if (d.left <= 0) {
            if (bx_free_later(d.list)) return;
            d.left = INT64_MAX; // no process runs here: nobody waits for it
        }
        bx_free_some(&d);
    }
}

// The last reference, or a shared value's: kept out of bx_release, which
// then needs no stack frame to lower a count.
__attribute__((noinline)) static void release_last(BxHdr *h) {
    if (h->rc == RC_SHARED) {
        if (((BxShared *)h)->loops ? !bx_loop_let_go(h) : atomic_fetch_sub(&((BxShared *)h)->refs, 1) != 1) return;
    } else {
        h->rc = 0;
    }
    bx_drop_all(h);
}

void bx_release(void *o) {
    BxHdr *h = o;
    if (!h || ((uintptr_t)o & 1)) return; // none, or an inline Decimal
    bx_own(o);
    int64_t rc = h->rc;
    if (__builtin_expect(rc > 1, 1)) h->rc = rc - 1;
    else if (rc == 1 || rc == RC_SHARED) release_last(h);
#ifdef BX_OWNER
    rough();
#endif
}

// bx_release, for what a value being freed `depth` deep holds.
void bx_release_in(void *o, int depth, BxDying *later) {
    BxHdr *h = o;
    if (!h || ((uintptr_t)o & 1)) return;
    bx_own(o);
    if (h->rc > 0) {
        if (--h->rc) return;
    } else if (h->rc != RC_SHARED) {
        return;
    } else if (((BxShared *)h)->loops ? !bx_loop_let_go(h) : atomic_fetch_sub(&((BxShared *)h)->refs, 1) != 1) {
        return;
    }
    if (__builtin_expect(depth < NEST && later->left > 0, 1)) bx_drop(h, depth + 1, later);
    else free_after(h, later);
}

// Places in the copy that still hold the original's value, to be copied.
struct BxLater {
    void ***at;
    int64_t n, cap;
    int inside;    // the copy goes into a message (BxShared)
    int64_t links; // then: how many channels with `loops` it holds
};

static void *copy_value(void *o, int depth, struct BxLater *later);

// Copies the value in `*at` (the original's) in place, or notes it for later.
void bx_copy_in(void **at, int depth, struct BxLater *later) {
    if (__builtin_expect(depth < NEST, 1)) {
        *at = copy_value(*at, depth + 1, later);
        return;
    }
    if (later->n == later->cap) {
        later->cap = later->cap ? later->cap * 2 : 64;
        later->at = realloc(later->at, sizeof *later->at * (size_t)later->cap);
        if (!later->at) bx_fatal("out of memory");
    }
    later->at[later->n++] = at;
}

// A copy of `o` sharing nothing with it, for another process (spawn, send).
// Literals are immutable and channels are shared on purpose: both are reused.
static void *copy_all(void *o, struct BxLater *later) {
    void *c = copy_value(o, 0, later);
    while (__builtin_expect(later->n > 0, 0)) {
        void **at = later->at[--later->n];
        *at = copy_value(*at, 0, later);
    }
    free(later->at);
    return c;
}

void *bx_deep_copy(void *o) {
    struct BxLater later = {0};
    return copy_all(o, &later);
}

// The same, for a copy a channel or a Process handle will hold: the channels
// in it that could be part of a loop are counted, and know they're inside.
void *bx_deep_copy_inside(void *o, int64_t *links) {
    struct BxLater later = {.inside = 1};
    void *c = copy_all(o, &later);
    *links = later.links;
    return c;
}

// What the memory block `p` counts for (the counts of bx_turn_used).
int64_t bx_block_bytes(void *p) {
    if (is_small(p)) return classes[span_class[((const char *)p - arena_lo) >> SPAN_SHIFT] - 1].size;
    return p ? (int64_t)block_size(p) : 0;
}

// Makes the value `o` fit to leave its process, using it itself where
// nothing else holds it: only the parts somebody still has are copied (and
// let go of). `size` grows by the memory it all counts for. The answer is
// `o` when its count is 1.
void *bx_give(void *o, int depth, int64_t *size) {
    BxHdr *h = o;
    if (!h || ((uintptr_t)o & 1) || h->rc < 0) return o; // a literal, or a channel: its reference goes along
    if (h->rc > 1 || depth > NEST) {
        int64_t before = bx_turn_used();
        void *c = bx_deep_copy(o);
        *size += bx_turn_used() - before;
        bx_release(o);
        return c;
    }
    *size += bx_block_bytes(o);
    switch (h->desc->kind) {
    case K_STRUCT: {
        BxStruct *s = o;
        for (int64_t i = 0; i < h->desc->nfields; i++)
            if (bx_field_ref(h->desc, i)) s->f[i] = bx_give(s->f[i], depth + 1, size);
        break;
    }
    case K_LIST: {
        BxList *l = o;
        *size += bx_block_bytes(l->items);
        if (h->desc->refmask == LIST_REFS)
            for (int64_t i = 0; i < l->len; i++) l->items[i] = bx_give(l->items[i], depth + 1, size);
        break;
    }
    case K_MAP:
        bx_map_give(o, depth, size);
        break;
    }
    return o;
}

// Values made permanent: the ones still to look into.
typedef struct {
    BxHdr **at;
    int64_t n, cap;
} Keeping;

static void keep_later(BxHdr *h, Keeping *k) {
    if (k->n == k->cap) {
        k->cap = k->cap ? k->cap * 2 : 64;
        k->at = realloc(k->at, sizeof *k->at * (size_t)k->cap);
        if (!k->at) bx_fatal("out of memory");
    }
    k->at[k->n++] = h;
}

static void keep_value(int64_t v, Keeping *k) {
    BxHdr *h = (BxHdr *)v;
    // None, an inline Decimal, a literal, a channel, or one seen already.
    if (!h || (v & 1) || h->rc < 0) return;
    h->rc = RC_IMMORTAL;
    keep_later(h, k);
}

// `each` for every value that one of these holds.
static void keep_inside(Keeping *k, void (*each)(int64_t, Keeping *)) {
    while (k->n > 0) {
        BxHdr *h = k->at[--k->n];
        switch (h->desc->kind) {
        case K_STRUCT:
            for (int64_t i = 0; i < h->desc->nfields; i++)
                if (bx_field_ref(h->desc, i)) each((int64_t)((BxStruct *)h)->f[i], k);
            break;
        case K_LIST: {
            BxList *l = (BxList *)h;
            for (int64_t i = 0; h->desc->refmask == LIST_REFS && i < l->len; i++) each((int64_t)l->items[i], k);
            break;
        }
        case K_MAP: {
            int64_t pos = 0, key, val;
            while (bx_map_next(h, &pos, &key, &val)) {
                if (h->desc->refmask & 1) each(key, k);
                if (h->desc->refmask & 2) each(val, k);
            }
            break;
        }
        }
    }
    free(k->at);
}

#ifdef BX_OWNER
static void own_nobodys(int64_t v, Keeping *k) {
    BxHdr *h = (BxHdr *)v;
    if (!h || (v & 1) || h->rc <= 0) return;
    atomic_store(own_slot(h), NOBODYS);
    keep_later(h, k);
}

// `o`, which nothing else refers to, leaves its process.
void bx_own_give(void *o) {
    Keeping k = {0};
    own_nobodys((int64_t)o, &k);
    keep_inside(&k, own_nobodys);
}
#endif

// Makes `c`, which nobody else holds, a value that is never freed, so every
// process can use the same one with no copy and no count, like a literal's.
// Changing it changes a copy, as for any value that isn't one's own.
static void *keep_all(void *c) {
    Keeping k = {0};
    keep_value((int64_t)c, &k);
    keep_inside(&k, keep_value);
    return c;
}

// A copy of `o`, kept: what a server's processes all use.
void *bx_http_keep(void *o) { return keep_all(bx_deep_copy(o)); }

// The first use of a constant that is a list, a map or a text with parts
// (`let DAYS = ["mon", "tue"]`) made its value `v`: it goes in its place in
// the program, and every later use reads it there (src/codegen.rs, constant).
// Two processes may be first at once: the second takes the first one's.
void *bx_const_keep(void *v, _Atomic(void *) *place) {
    static pthread_mutex_t one = PTHREAD_MUTEX_INITIALIZER;
    pthread_mutex_lock(&one);
    void *was = atomic_load(place);
    if (!was) atomic_store(place, keep_all(v));
    pthread_mutex_unlock(&one);
    if (!was) return v;
    bx_release(v);
    return was;
}

static void *copy_value(void *o, int depth, struct BxLater *later) {
    BxHdr *h = o;
    if (!h || ((uintptr_t)o & 1)) return o; // none, or an inline Decimal
    if (h->rc < 0) {
        if (h->rc == RC_SHARED && later->inside && ((BxShared *)h)->loops) {
            later->links++;
            atomic_fetch_add(&((BxShared *)h)->refs, 1 + BX_INSIDE);
            return o;
        }
        return bx_retain(o);
    }
    switch (h->desc->kind) {
    case K_STR: {
        BxStr *s = o;
        BxStr *c = bx_alloc(sizeof(BxStr) + (size_t)s->len);
        memcpy(c, s, sizeof(BxStr) + (size_t)s->len);
        c->h.rc = 1;
        return c;
    }
    case K_BOX:
        return bx_box(((BxBox *)o)->v);
    case K_DEC:
        return bx_dec_copy(o);
    case K_MAP:
        return bx_map_copy_deep(o, depth, later);
    case K_STRUCT: {
        int64_t n = h->desc->nfields;
        BxStruct *s = o;
        BxStruct *c = bx_alloc(sizeof(BxHdr) + 8 * (size_t)n);
        c->h.rc = 1;
        c->h.desc = h->desc;
        for (int64_t i = 0; i < n; i++) {
            c->f[i] = s->f[i];
            if (bx_field_ref(h->desc, i)) bx_copy_in(&c->f[i], depth, later);
        }
        return c;
    }
    case K_LIST: {
        BxList *l = o;
        BxList *c = bx_alloc(sizeof(BxList));
        c->h.rc = 1;
        c->h.desc = h->desc;
        c->len = l->len;
        // An empty `[]` may not know yet whether its items are references:
        // the first push records it (bx_list_push). So a copy of one gets no
        // room, and that push goes through bx_list_push; with room, compiled
        // code stored references in a list that never released them.
        c->cap = l->len == 0 ? 0 : l->len < 4 ? 4 : l->len;
        c->items = c->cap ? bx_alloc(bx_item_size(l) * (size_t)c->cap) : NULL;
        if (l->len) memcpy(c->items, l->items, bx_item_size(l) * (size_t)l->len);
        if (h->desc->refmask == LIST_REFS)
            for (int64_t i = 0; i < l->len; i++) bx_copy_in(&c->items[i], depth, later);
        return c;
    }
    }
    return o;
}

static void bx_drop(BxHdr *h, int depth, BxDying *later) {
    later->left--;
    switch (h->desc->kind) {
    case K_STRUCT: {
        BxStruct *s = (BxStruct *)h;
        for (int64_t i = 0; i < h->desc->nfields; i++)
            if (bx_field_ref(h->desc, i)) bx_release_in(s->f[i], depth, later);
        break;
    }
    case K_LIST: {
        BxList *l = (BxList *)h;
        // From the end: a list that stops halfway is then a shorter list.
        if (h->desc->refmask == LIST_REFS)
            while (l->len > 0) {
                if ((l->len & 15) == 0) later->left--; // items others still hold cost a little too
                bx_release_in(l->items[--l->len], depth, later);
                // After an item, not before: each time it's a shorter list.
                if (__builtin_expect(later->left <= 0 && l->len > 0, 0)) {
                    free_after(h, later);
                    return;
                }
            }
        bx_free(l->items);
        break;
    }
    case K_MAP:
        if (!bx_map_drop(h, depth, later)) {
            free_after(h, later);
            return;
        }
        break;
    case K_CHAN:
        bx_chan_free(h, depth, later);
        return;
    default:
        break;
    }
    bx_free(h);
}

// Before modifying a struct or list in place: if it is shared, give the
// caller its own copy (copy-on-write). Returns the object to modify.
void *bx_make_unique(void *o) {
    BxHdr *h = o;
    bx_own(o);
    if (h->rc == 1) return o;
    void *copy;
    if (h->desc->kind == K_MAP) {
        copy = bx_map_copy(o);
    } else if (h->desc->kind == K_STRUCT) {
        int64_t n = h->desc->nfields;
        BxStruct *s = (BxStruct *)h;
        BxStruct *c = bx_alloc(sizeof(BxHdr) + 8 * (size_t)n);
        c->h.desc = h->desc;
        for (int64_t i = 0; i < n; i++) {
            c->f[i] = s->f[i];
            if (bx_field_ref(h->desc, i)) bx_retain(c->f[i]);
        }
        copy = c;
    } else {
        BxList *l = (BxList *)h;
        BxList *c = bx_alloc(sizeof(BxList));
        c->h.desc = h->desc;
        c->len = l->len;
        // An empty `[]` may not know yet whether its items are references:
        // the first push records it (bx_list_push). So a copy of one gets no
        // room, and that push goes through bx_list_push; with room, compiled
        // code stored references in a list that never released them.
        c->cap = l->len == 0 ? 0 : l->len < 4 ? 4 : l->len;
        c->items = c->cap ? bx_alloc(bx_item_size(l) * (size_t)c->cap) : NULL;
        if (l->len) memcpy(c->items, l->items, bx_item_size(l) * (size_t)l->len);
        if (h->desc->refmask == LIST_REFS)
            for (int64_t i = 0; i < l->len; i++) bx_retain(c->items[i]);
        copy = c;
    }
    ((BxHdr *)copy)->rc = 1;
    bx_release(o);
    return copy;
}

// ---------------------------------------------------------------- structs, boxes

void *bx_struct_new(const BxDesc *desc) {
    BxStruct *s = bx_alloc(sizeof(BxHdr) + 8 * (size_t)desc->nfields);
    s->h.rc = 1;
    s->h.desc = desc;
    return s;
}

// The value in an `ok` (its only field) of a result the caller owns, now
// owned by the caller; the result goes. When the caller holds the only
// reference, as it almost always does (a result is used once, by `?`, `??`
// or a `match`), the value is moved out and the struct freed: no counting.
void *bx_take_ok(void *o, int64_t is_ref) {
    BxStruct *s = o;
    void *v = s->f[0];
    bx_own(o);
    if (s->h.rc == 1) {
        bx_free(s);
        return v;
    }
    if (is_ref) bx_retain(v);
    bx_release(o);
    return v;
}

void *bx_box(int64_t v) {
    BxBox *b = bx_alloc(sizeof(BxBox));
    b->h.rc = 1;
    b->h.desc = &BOX_DESC;
    b->v = v;
    return b;
}

// ---------------------------------------------------------------- lists

// A list of `n` items (filled in by the caller). `kind`: LIST_VALS,
// LIST_REFS or LIST_BYTES.
void *bx_list_new(int64_t kind, int64_t n) {
    BxList *l = bx_alloc(sizeof(BxList));
    l->h.rc = 1;
    l->h.desc = &LIST_DESCS[kind];
    l->len = n;
    l->cap = n;
    l->items = n ? bx_alloc(bx_item_size(l) * (size_t)n) : NULL; // `[]` allocates nothing more
    return l;
}

/*
  A size that the program was asked for (`"-".repeat(n)`, `List.filled(n, 0)`),
  before the memory is: with more than this computer has, only the process that
  asked stops. Out of memory in the allocator ends the whole program, and one
  number from a visitor mustn't.
*/
void bx_size_fits(int64_t bytes, const char *what) {
    if (bytes < 1 << 26) return;
    int64_t has = bx_machine_memory();
    if (has <= 0 || bytes <= has) return;
    char msg[200];
    snprintf(msg, sizeof msg, "%s would take %lld MB, more than all the memory of this computer (%lld MB)", what, (long long)(bytes >> 20), (long long)(has >> 20));
    bx_panic_msg(msg);
}

// `List.filled(n, v)`: `n` copies of `v` in one allocation, filled in one
// go (memset for Bools and Bytes). Takes the caller's reference to `v`; a list of
// references holds one per item.
void *bx_list_filled(int64_t n, int64_t v, int64_t kind) {
    if (n < 0) {
        if (kind == LIST_REFS) bx_release((void *)v);
        char msg[160];
        snprintf(msg, sizeof msg, "List.filled needs 0 or more items, but the count is %lld", (long long)n);
        bx_panic_msg(msg);
    }
    if (n > INT64_MAX / 16) { // its size in bytes wouldn't fit in an Int
        if (kind == LIST_REFS) bx_release((void *)v);
        char msg[160];
        snprintf(msg, sizeof msg, "List.filled can't make a list of %lld items: no computer has that much memory", (long long)n);
        bx_panic_msg(msg);
    }
    int64_t each = kind == LIST_BYTES ? 1 : 8;
    if (n * each > 1 << 26 && bx_machine_memory() > 0 && n * each > bx_machine_memory()) {
        if (kind == LIST_REFS) bx_release((void *)v);
        bx_size_fits(n * each, "this list");
    }
    BxList *l = bx_list_new(kind, n);
    if (kind == LIST_BYTES) {
        memset(l->items, (int)(v & 255), (size_t)n);
    } else if (kind == LIST_REFS) {
        BxHdr *h = (BxHdr *)v;
        if (n == 0) bx_release((void *)v);
        else if (h && !((uintptr_t)v & 1) && h->rc > 0) h->rc += n - 1; // owned by this process
        else
            for (int64_t i = 1; i < n; i++) bx_retain((void *)v);
        for (int64_t i = 0; i < n; i++) l->items[i] = (void *)v;
    } else {
        for (int64_t i = 0; i < n; i++) l->items[i] = (void *)v;
    }
    return l;
}

// Makes room for `extra` more items in one allocation, before a loop that
// will push them one by one: one block of the right size instead of a
// buffer that doubles (and moves) as it grows, which also lands better in
// the CPU's caches. Only for a list nothing else holds; otherwise, and when
// there is room already, it does nothing.
// `kind` is the item kind, as for bx_list_push: an empty list learns it
// here, because the pushes that follow may all take the compiled fast path.
// The loop may end long before its range does (`for i in 0..10^15` with a
// `break`), so it reserves RESERVE_MAX items at most; past that the list
// doubles as usual.
#define RESERVE_MAX ((int64_t)1 << 24)
void bx_list_reserve(BxList *l, int64_t extra, int64_t kind) {
    if (extra <= 0 || l->h.rc != 1) return;
    int64_t want = l->len + (extra < RESERVE_MAX ? extra : RESERVE_MAX);
    if (want <= l->cap) return;
    // Room that may never be used doesn't stop a process with a memory limit: at most an
    // eighth of what it has left.
    SmallCache *k = cache_get();
    if (k && k->budget != INT64_MAX) {
        int64_t left = k->budget - (k->bytes - k->start);
        int64_t each = (int64_t)(kind == LIST_BYTES ? 1 : sizeof(void *));
        if ((want - l->cap) * each > left / 8) return;
    }
    if (l->len == 0) l->h.desc = &LIST_DESCS[kind];
    l->items = bx_realloc(l->items, bx_item_size(l) * (size_t)want);
    l->cap = want;
}

// Appends `item` (ownership moves into the list). `l` must be unique.
// `kind` is the item kind: an empty literal `[]` may not know it when
// created, but every push site does (and an empty list has no items to
// reinterpret).
// Returns the new length (compiled loops may keep it in a register).
int64_t bx_list_push(BxList *l, void *item, int64_t kind) {
    if (l->len == 0) l->h.desc = &LIST_DESCS[kind];
    if (l->len == l->cap) {
        // Bytes start with room for a short message.
        l->cap = l->cap ? l->cap * 2 : kind == LIST_BYTES ? 64 : 4;
        l->items = bx_realloc(l->items, bx_item_size(l) * (size_t)l->cap);
    }
    if (kind == LIST_BYTES) ((uint8_t *)l->items)[l->len++] = (uint8_t)(int64_t)item;
    else l->items[l->len++] = item;
    return l->len;
}

// xs.append(b), of a List[Byte] (unique): the bytes at the end, in one copy.
// Only looks at `b`.
void bx_list_append_from(BxList *l, const BxStr *b) {
    if (b->len == 0) return;
    if (l->len == 0) l->h.desc = &LIST_DESCS[LIST_BYTES]; // as bx_list_push
    int64_t need = l->len + b->len;
    if (need > l->cap) {
        int64_t cap = l->cap ? l->cap : 64;
        while (cap < need) cap *= 2;
        l->items = bx_realloc(l->items, (size_t)cap);
        l->cap = cap;
    }
    memcpy((uint8_t *)l->items + l->len, b->data, (size_t)b->len);
    l->len = need;
}

// The same. Takes the caller's reference to `b`.
void bx_list_append(BxList *l, BxStr *b) {
    bx_list_append_from(l, b);
    bx_release(b);
}

// ---------------------------------------------------------------- whole numbers as bytes

// out.push_int32_le(n) and the others, of a List[Byte] (unique): a number as 2, 4 or 8
// bytes. Signed or not: -1 and 4294967295 are the same four bytes, and what fits in
// neither way stops the program.
static __attribute__((noinline, cold)) void too_big(int64_t n, int width) {
    char buf[100];
    snprintf(buf, sizeof buf, "%lld doesn't fit in %d bytes", (long long)n, width);
    bx_panic_msg(buf);
}

static __attribute__((noinline, cold)) void write_outside(int64_t at, int width, int64_t len) {
    char buf[200];
    if (len == 0) {
        snprintf(buf, sizeof buf, "byte index out of bounds: writing %d bytes from index %lld, but the list is empty", width, (long long)at);
    } else if (len == 1) {
        snprintf(buf, sizeof buf, "byte index out of bounds: writing %d bytes from index %lld, but the list has 1 byte (index 0)", width,
                 (long long)at);
    } else {
        snprintf(buf, sizeof buf, "byte index out of bounds: writing %d bytes from index %lld, but the list has %lld bytes (indexes 0 to %lld)",
                 width, (long long)at, (long long)len, (long long)len - 1);
    }
    bx_panic_msg(buf);
}

static __attribute__((noinline)) void more_room(BxList *l) {
    l->cap = l->cap ? l->cap * 2 : 64;
    l->items = bx_realloc(l->items, (size_t)l->cap);
}

static inline __attribute__((always_inline)) void store_wide(uint8_t *to, int64_t n, int width, int big) {
    if (width < 8 && __builtin_expect(n < -((int64_t)1 << (8 * width - 1)) || n >= (int64_t)1 << (8 * width), 0)) too_big(n, width);
    if (width == 2) {
        uint16_t v = big ? __builtin_bswap16((uint16_t)n) : (uint16_t)n;
        memcpy(to, &v, 2);
    } else if (width == 4) {
        uint32_t v = big ? __builtin_bswap32((uint32_t)n) : (uint32_t)n;
        memcpy(to, &v, 4);
    } else {
        uint64_t v = big ? __builtin_bswap64((uint64_t)n) : (uint64_t)n;
        memcpy(to, &v, 8);
    }
}

static inline __attribute__((always_inline)) void push_wide(BxList *l, int64_t n, int width, int big) {
    if (l->len == 0) l->h.desc = &LIST_DESCS[LIST_BYTES]; // as bx_list_push
    // (A room of 1 to 7 bytes doubles more than once.)
    while (__builtin_expect(l->cap - l->len < width, 0)) more_room(l);
    store_wide((uint8_t *)l->items + l->len, n, width, big);
    l->len += width;
}

static inline __attribute__((always_inline)) void set_wide(BxList *l, int64_t at, int64_t n, int width, int big) {
    if (__builtin_expect(at < 0 || at > l->len - width, 0)) write_outside(at, width, l->len);
    store_wide((uint8_t *)l->items + at, n, width, big);
}

void bx_list_push_int16_be(BxList *l, int64_t n) { push_wide(l, n, 2, 1); }
void bx_list_push_int16_le(BxList *l, int64_t n) { push_wide(l, n, 2, 0); }
void bx_list_push_int32_be(BxList *l, int64_t n) { push_wide(l, n, 4, 1); }
void bx_list_push_int32_le(BxList *l, int64_t n) { push_wide(l, n, 4, 0); }
void bx_list_push_int64_be(BxList *l, int64_t n) { push_wide(l, n, 8, 1); }
void bx_list_push_int64_le(BxList *l, int64_t n) { push_wide(l, n, 8, 0); }
void bx_list_set_int16_be(BxList *l, int64_t at, int64_t n) { set_wide(l, at, n, 2, 1); }
void bx_list_set_int16_le(BxList *l, int64_t at, int64_t n) { set_wide(l, at, n, 2, 0); }
void bx_list_set_int32_be(BxList *l, int64_t at, int64_t n) { set_wide(l, at, n, 4, 1); }
void bx_list_set_int32_le(BxList *l, int64_t at, int64_t n) { set_wide(l, at, n, 4, 0); }
void bx_list_set_int64_be(BxList *l, int64_t at, int64_t n) { set_wide(l, at, n, 8, 1); }
void bx_list_set_int64_le(BxList *l, int64_t at, int64_t n) { set_wide(l, at, n, 8, 0); }

// xs.append(more) (xs unique): the items of another list of the same type at
// the end. Takes the caller's reference to `more`; when nobody else has it,
// its items move over instead of being counted one by one.
void bx_list_add_all(BxList *l, BxList *more, int64_t kind) {
    int64_t n = more->len;
    if (n) {
        if (l->len == 0) l->h.desc = &LIST_DESCS[kind]; // as bx_list_push
        size_t size = bx_item_size(l);
        int64_t need = l->len + n;
        if (need > l->cap) {
            l->cap = l->cap * 2 > need ? l->cap * 2 : need;
            l->items = bx_realloc(l->items, size * (size_t)l->cap);
        }
        memcpy((char *)l->items + size * (size_t)l->len, more->items, size * (size_t)n);
        if (kind == LIST_REFS) {
            if (more->h.rc == 1) more->len = 0; // moved
            else
                for (int64_t i = 0; i < n; i++) bx_retain(more->items[i]);
        }
        l->len = need;
    }
    bx_release(more);
}

// ---------------------------------------------------------------- strings

BxStr *bx_str_alloc(int64_t len) {
    BxStr *s = bx_alloc(sizeof(BxStr) + (size_t)len);
    s->h.rc = 1;
    s->h.desc = &STR_DESC;
    s->len = len;
    return s;
}

int64_t bx_str_eq(const BxStr *a, const BxStr *b) {
    return a->len == b->len && bx_same(a->data, b->data, a->len);
}

// The number of the arm that has the text `s` in a big `match`, or how many
// there are when none has it. `t` is the table src/casetable.rs wrote: a shift,
// a count, and places of three words. The hash here is `hash` there.
int64_t bx_find_text(const BxStr *s, const uint64_t *t) {
    const char *p = s->data;
    uint64_t n = (uint64_t)s->len, a = 0, b = 0;
    if (n >= 8) {
        memcpy(&a, p, 8);
        memcpy(&b, p + n - 8, 8);
        if (n > 16) {
            uint64_t c;
            memcpy(&c, p + n / 2 - 4, 8);
            a ^= c << 23 | c >> 41;
        }
    } else if (n >= 4) {
        uint32_t x, y;
        memcpy(&x, p, 4);
        memcpy(&y, p + n - 4, 4);
        a = x;
        b = y;
    } else if (n > 0) {
        a = (uint64_t)(uint8_t)p[0] | (uint64_t)(uint8_t)p[n / 2] << 8 | (uint64_t)(uint8_t)p[n - 1] << 16;
    }
    uint64_t h = (a ^ n) * 0x9E3779B97F4A7C15u;
    h = ((h << 31 | h >> 33) ^ b) * 0xD6E8FEB86659FD93u;
    h ^= h >> 32;

    uint64_t last = ((uint64_t)1 << (64 - t[0])) - 1; // half of the places are empty: it ends
    for (uint64_t at = h >> t[0];; at = (at + 1) & last) {
        const uint64_t *place = t + 2 + 3 * at;
        if (!place[0]) return (int64_t)t[1];
        if (place[1] == h && bx_str_eq(s, (const BxStr *)place[0])) return (int64_t)place[2];
    }
}

// Most pieces of a text are a few bytes long, "," or "234", for which calling
// the library's memcpy costs more than the copy. Two copies of one size cover
// every length up to twice that size: they may overlap.
static inline void copy_piece(char *to, const char *from, int64_t n) {
    if (n > 16) {
        memcpy(to, from, (size_t)n);
    } else if (n >= 8) {
        uint64_t a, b;
        memcpy(&a, from, 8);
        memcpy(&b, from + n - 8, 8);
        memcpy(to, &a, 8);
        memcpy(to + n - 8, &b, 8);
    } else if (n >= 4) {
        uint32_t a, b;
        memcpy(&a, from, 4);
        memcpy(&b, from + n - 4, 4);
        memcpy(to, &a, 4);
        memcpy(to + n - 4, &b, 4);
    } else if (n > 0) {
        // 1, 2 or 3 bytes: the first, the middle one, the last.
        char a = from[0], b = from[n / 2], c = from[n - 1];
        to[0] = a;
        to[n / 2] = b;
        to[n - 1] = c;
    }
}

BxStr *bx_str_concat(const BxStr *a, const BxStr *b) {
    // Strings never change, so "" + b can simply be b.
    if (a->len == 0) return bx_retain((void *)b);
    if (b->len == 0) return bx_retain((void *)a);
    BxStr *s = bx_str_alloc(a->len + b->len);
    copy_piece(s->data, a->data, a->len);
    copy_piece(s->data + a->len, b->data, b->len);
    return s;
}

static const char PAIRS[201] = "0001020304050607080910111213141516171819"
                              "2021222324252627282930313233343536373839"
                              "4041424344454647484950515253545556575859"
                              "6061626364656667686970717273747576777879"
                              "8081828384858687888990919293949596979899";

int bx_fmt_int(char out[24], int64_t v) {
    char tmp[24];
    int i = 24;
    uint64_t u = v < 0 ? 0 - (uint64_t)v : (uint64_t)v;
    // Two digits at a time: half the divisions.
    while (u >= 100) {
        uint64_t next = u / 100;
        i -= 2;
        memcpy(tmp + i, PAIRS + 2 * (u - next * 100), 2);
        u = next;
    }
    if (u >= 10) i -= 2, memcpy(tmp + i, PAIRS + 2 * u, 2);
    else tmp[--i] = (char)('0' + u);
    if (v < 0) tmp[--i] = '-';
    memcpy(out, tmp + i, (size_t)(24 - i));
    return 24 - i;
}

BxStr *bx_int_to_str(int64_t v) {
    char buf[24];
    int n = bx_fmt_int(buf, v);
    return bx_str_from(buf, n);
}

BxStr *bx_bool_to_str(int64_t v) {
    const char *t = v ? "true" : "false";
    int64_t n = (int64_t)strlen(t);
    BxStr *s = bx_str_alloc(n);
    memcpy(s->data, t, (size_t)n);
    return s;
}

// Joins `n` strings pushed on the stack (16 bytes apart, first pushed is
// deepest) and releases them. Used for "text {interpolation}".
BxStr *bx_str_join(BxStr **stack, int64_t n) {
    int64_t total = 0;
    for (int64_t i = 0; i < n; i++) total += stack[(n - 1 - i) * 2]->len;
    BxStr *s = bx_str_alloc(total);
    char *p = s->data;
    for (int64_t i = 0; i < n; i++) {
        BxStr *part = stack[(n - 1 - i) * 2];
        copy_piece(p, part->data, part->len);
        p += part->len;
        bx_release(part);
    }
    return s;
}

// The empty string, shared (immortal: never counted or freed).
static struct {
    BxHdr h;
    int64_t len;
} EMPTY_STR = {{RC_IMMORTAL, NULL}, 0};

BxStr *bx_str_from(const char *p, int64_t n) {
    if (n == 0) return (BxStr *)&EMPTY_STR;
    BxStr *s = bx_str_alloc(n);
    memcpy(s->data, p, (size_t)n);
    return s;
}

// Position of `needle` in `s`, or -1.
static int64_t str_index(const BxStr *s, const BxStr *needle, int64_t from) {
    int64_t i = bx_find(s->data + from, s->len - from, needle->data, needle->len);
    return i < 0 ? -1 : from + i;
}

int64_t bx_str_starts_with(const BxStr *s, const BxStr *p) {
    return p->len <= s->len && bx_same(s->data, p->data, p->len);
}

int64_t bx_str_ends_with(const BxStr *s, const BxStr *p) {
    return p->len <= s->len && bx_same(s->data + s->len - p->len, p->data, p->len);
}

int64_t bx_str_contains(const BxStr *s, const BxStr *p) { return str_index(s, p, 0) >= 0; }

// Byte position of the first `p` in `s` (an Int?).
void *bx_str_find(const BxStr *s, const BxStr *p) {
    int64_t i = str_index(s, p, 0);
    return i < 0 ? NULL : bx_box(i);
}

// The same from byte `from` on: a place after what was found before.
static void begin_inside(const BxStr *s, int64_t from, const char *who) {
    if (from >= 0 && from <= s->len) return;
    char buf[128];
    snprintf(buf, sizeof buf, "`%s` can't begin at byte %lld: there %s %lld byte%s", who, (long long)from,
             s->len == 1 ? "is" : "are", (long long)s->len, s->len == 1 ? "" : "s");
    bx_panic_msg(buf);
}

void *bx_str_find_from(const BxStr *s, const BxStr *p, int64_t from) {
    begin_inside(s, from, "find");
    int64_t i = str_index(s, p, from);
    return i < 0 ? NULL : bx_box(i);
}

// And of the last one.
void *bx_str_find_last(const BxStr *s, const BxStr *p) {
    int64_t i = bx_find_last(s->data, s->len, p->data, p->len);
    return i < 0 ? NULL : bx_box(i);
}

// Of the first place where one of several words begins.
static void *find_any(const BxStr *s, const BxList *words, int64_t from, int any_case) {
    BxFindWord few[16], *w = words->len <= 16 ? few : malloc((size_t)words->len * sizeof *w);
    if (!w) bx_panic_msg("out of memory");
    BxStr **items = (BxStr **)words->items;
    for (int64_t i = 0; i < words->len; i++) w[i] = (BxFindWord){(const uint8_t *)items[i]->data, items[i]->len};
    int64_t at = bx_find_any(s->data, s->len, w, words->len, from, any_case);
    if (w != few) free(w);
    return at < 0 ? NULL : bx_box(at);
}

void *bx_str_find_any(const BxStr *s, const BxList *words) { return find_any(s, words, 0, 0); }
void *bx_str_find_any_from(const BxStr *s, const BxList *words, int64_t from) {
    begin_inside(s, from, "find_any");
    return find_any(s, words, from, 0);
}
void *bx_str_find_any_ignoring_case(const BxStr *s, const BxList *words) { return find_any(s, words, 0, 1); }
void *bx_str_find_any_ignoring_case_from(const BxStr *s, const BxList *words, int64_t from) {
    begin_inside(s, from, "find_any_ignoring_case");
    return find_any(s, words, from, 1);
}

// Bytes [start, end). Panics if out of range or if it would cut a UTF-8
// character in half (a String is always valid UTF-8).
// A bad `s.byte(i)` on a String or Bytes (the same text as the interpreter, src/interp.rs).
static int byte_message(char *buf, size_t cap, int64_t i, int64_t len) {
    if (len == 0)
        return snprintf(buf, cap, "byte index out of bounds: the index is %lld, but there are no bytes", (long long)i);
    if (len == 1)
        return snprintf(buf, cap, "byte index out of bounds: the index is %lld, but there is 1 byte (index 0)",
                        (long long)i);
    return snprintf(buf, cap,
                    "byte index out of bounds: the index is %lld, but there are %lld bytes (indexes 0 to %lld)",
                    (long long)i, (long long)len, (long long)len - 1);
}

// s.byte(i): the byte at `i`, 0 to 255. (Compiled code reads it inline;
// this is for code that calls it.)
int64_t bx_str_byte(const BxStr *s, int64_t i) {
    if ((uint64_t)i < (uint64_t)s->len) return (uint8_t)s->data[i];
    char buf[160];
    byte_message(buf, sizeof buf, i, s->len);
    bx_panic_msg(buf);
    return 0;
}

BxStr *bx_str_slice(const BxStr *s, int64_t start, int64_t end) {
    if (start < 0 || end < start || end > s->len) bx_panic_msg("string slice out of range");
    // (Nothing comes before the first byte, whatever it is: a visitor's text may not be UTF-8.)
    if ((start && start < s->len && (s->data[start] & 0xC0) == 0x80) || (end && end < s->len && (s->data[end] & 0xC0) == 0x80))
        bx_panic_msg("string slice would cut a character in half");
    if (end - start == s->len) return bx_retain((void *)s);
    return bx_str_from(s->data + start, end - start);
}

void *bx_list_new(int64_t refs, int64_t n);

// Splits on every `sep`. An empty separator gives the whole string as one item.
void *bx_str_split(const BxStr *s, const BxStr *sep) {
    BxList *l = bx_list_new(1, 0);
    if (sep->len == 0) {
        bx_list_push(l, bx_str_from(s->data, s->len), 1);
        return l;
    }
    int64_t from = 0;
    for (;;) {
        int64_t i = str_index(s, sep, from);
        if (i < 0) break;
        bx_list_push(l, bx_str_from(s->data + from, i - from), 1);
        from = i + sep->len;
    }
    bx_list_push(l, bx_str_from(s->data + from, s->len - from), 1);
    return l;
}

static BxStr *trimmed(const BxStr *s, int start, int end) {
    int64_t a = 0, b = s->len;
    while (start && a < b && isspace((unsigned char)s->data[a])) a++;
    while (end && b > a && isspace((unsigned char)s->data[b - 1])) b--;
    if (b - a == s->len) return bx_retain((void *)s); // nothing to take off
    return bx_str_from(s->data + a, b - a);
}

BxStr *bx_str_trim(const BxStr *s) { return trimmed(s, 1, 1); }

BxStr *bx_str_trim_start(const BxStr *s) { return trimmed(s, 1, 0); }

BxStr *bx_str_trim_end(const BxStr *s) { return trimmed(s, 0, 1); }

// The text with the letters from `first` on (26 of them) in the other case;
// itself when it has none.
static BxStr *other_case(const BxStr *s, char first) {
    int64_t i = 0;
    while (i < s->len && (unsigned char)(s->data[i] - first) >= 26) i++;
    if (i >= s->len) return bx_retain((void *)s);
    BxStr *r = bx_str_from(s->data, s->len);
    for (; i < r->len; i++) r->data[i] ^= (unsigned char)(r->data[i] - first) < 26 ? 32 : 0;
    return r;
}

BxStr *bx_str_lower(const BxStr *s) {
    return other_case(s, 'A');
}

BxStr *bx_str_upper(const BxStr *s) {
    return other_case(s, 'a');
}

BxStr *bx_str_replace(const BxStr *s, const BxStr *from, const BxStr *to) {
    if (from->len == 0) return bx_retain((void *)s);
    int64_t count = 0;
    for (int64_t i = str_index(s, from, 0); i >= 0; i = str_index(s, from, i + from->len)) count++;
    if (count == 0) return bx_retain((void *)s);
    int64_t total;
    if (__builtin_mul_overflow(count, to->len - from->len, &total) || __builtin_add_overflow(total, s->len, &total))
        bx_panic_msg("this text would be too long");
    bx_size_fits(total, "this text");
    BxStr *r = bx_str_alloc(total);
    char *p = r->data;
    int64_t pos = 0;
    for (int64_t i = str_index(s, from, 0); i >= 0; i = str_index(s, from, pos)) {
        memcpy(p, s->data + pos, (size_t)(i - pos));
        p += i - pos;
        memcpy(p, to->data, (size_t)to->len);
        p += to->len;
        pos = i + from->len;
    }
    memcpy(p, s->data + pos, (size_t)(s->len - pos));
    return r;
}

// The text `n` times; empty for 0 or less.
BxStr *bx_str_repeat(const BxStr *s, int64_t n) {
    int64_t total = 0;
    if (n > 0 && s->len && __builtin_mul_overflow(s->len, n, &total)) bx_panic_msg("this text would be too long");
    bx_size_fits(total, "this text");
    BxStr *r = bx_str_alloc(total);
    if (s->len == 1) memset(r->data, s->data[0], (size_t)total);
    else for (int64_t at = 0; at < total; at += s->len) memcpy(r->data + at, s->data, (size_t)s->len);
    return r;
}

// `s` made `width` characters long with `fill`, before it (`left`) or
// after. A `fill` of several characters is repeated, and cut between two.
static BxStr *pad(const BxStr *s, int64_t width, const BxStr *fill, int left) {
    int64_t has = 0, fills = 0;
    for (int64_t i = 0; i < s->len; i++) has += (s->data[i] & 0xC0) != 0x80;
    for (int64_t i = 0; i < fill->len; i++) fills += (fill->data[i] & 0xC0) != 0x80;
    if (width <= has || fills == 0) return bx_str_from(s->data, s->len);
    int64_t missing = width - has, whole = missing / fills, part = 0, bytes, total = INT64_MAX;
    for (int64_t k = missing % fills; part < fill->len; part++) {
        if ((fill->data[part] & 0xC0) != 0x80 && k-- == 0) break;
    }
    if (__builtin_mul_overflow(whole, fill->len, &bytes) || __builtin_add_overflow(bytes, part + s->len, &total))
        bx_panic_msg("this text would be too long");
    bx_size_fits(total, "this text");
    BxStr *r = bx_str_alloc(total);
    char *p = r->data + (left ? 0 : s->len);
    memcpy(left ? r->data + total - s->len : r->data, s->data, (size_t)s->len);
    for (int64_t i = 0; i < whole; i++, p += fill->len) memcpy(p, fill->data, (size_t)fill->len);
    memcpy(p, fill->data, (size_t)part);
    return r;
}

BxStr *bx_str_pad_left(const BxStr *s, int64_t width, const BxStr *fill) { return pad(s, width, fill, 1); }
BxStr *bx_str_pad_right(const BxStr *s, int64_t width, const BxStr *fill) { return pad(s, width, fill, 0); }

// Parses an optional sign and digits (surrounding spaces allowed). none if
// it is not a whole number or does not fit in an Int.
void *bx_str_to_int(const BxStr *s) {
    int64_t i = 0, n = s->len;
    while (i < n && isspace((unsigned char)s->data[i])) i++;
    while (n > i && isspace((unsigned char)s->data[n - 1])) n--;
    int neg = 0;
    if (i < n && (s->data[i] == '-' || s->data[i] == '+')) neg = s->data[i++] == '-';
    if (i == n) return NULL;
    uint64_t v = 0;
    for (; i < n; i++) {
        if (s->data[i] < '0' || s->data[i] > '9') return NULL;
        uint64_t digit = (uint64_t)(s->data[i] - '0');
        if (v > ((uint64_t)INT64_MAX + 1 - digit) / 10) return NULL; // before multiplying, which could wrap
        v = v * 10 + digit;
    }
    if (!neg && v > (uint64_t)INT64_MAX) return NULL;
    return bx_box(neg ? (int64_t)(0 - v) : (int64_t)v);
}

// ---------------------------------------------------------------- networking
// Sockets are non-blocking. When an operation would block, the function
// registers the current process with the poller and reports it through
// bx_io_wait_needed(); the std library then parks and retries. The thread
// meanwhile runs other processes.

// A new TCP socket. Programs started later (`command`) don't get it: on Linux
// it's made that way, with no call more; on macOS, command.c starts them with
// nothing but their three standard files.
static int tcp_socket(int family) {
#if defined(__linux__)
    return socket(family, SOCK_STREAM | SOCK_CLOEXEC, 0);
#else
    return socket(family, SOCK_STREAM, 0);
#endif
}

static void set_nonblocking(int fd) { fcntl(fd, F_SETFL, fcntl(fd, F_GETFL) | O_NONBLOCK); }

// The simulated network of seeded runs (simnet.c): its sockets have
// numbers no real one has, so each function below checks first.
int bx_simnet_active(void);
int bx_simnet_is(int64_t fd);
int64_t bx_simnet_listen(int64_t port, int local);
int64_t bx_simnet_port(int64_t fd);
int64_t bx_simnet_peer(int64_t fd);
int64_t bx_simnet_accept(int64_t fd);
int64_t bx_simnet_connect(const BxStr *host, int64_t port);
int64_t bx_simnet_connected(int64_t fd, const BxStr *host, int64_t port);
int64_t bx_simnet_recv(int64_t fd, char *buf, int64_t max);
int64_t bx_simnet_send(int64_t fd, const char *data, int64_t len);
void bx_simnet_close(int64_t fd);

// Why a port can't be listened on, for net.listen_at.
enum { PORT_IN_USE = -1, PORT_NOT_ALLOWED = -2, PORT_INVALID = -3, PORT_FAILED = -4, PORT_REFUSED = -5, NOT_AN_ADDRESS = -6 };

int64_t bx_socket_failed(int e) {
    if (e == EADDRINUSE) return PORT_IN_USE;
    if (e == EACCES || e == EPERM) return PORT_NOT_ALLOWED;
    BxProc *p = bx_tls_worker ? bx_tls_worker->current : NULL;
    const char *why = strerror(e);
    if (p) bx_err_say(p, why, (int64_t)strlen(why));
    return PORT_FAILED;
}

#ifdef __APPLE__
// macOS lets a socket listen on every address of a port that another program
// already uses on one of them (127.0.0.1, or IPv4 only), or the other way
// round: both would "work", and clients would reach either one. Taking the
// addresses that overlap with `a` first, for a moment, finds that out; Linux
// refuses by itself. `ours`: this program has the port on `a` already.
static int port_used_elsewhere(const struct sockaddr_storage *a, int64_t port, int ours) {
    int is4 = a->ss_family == AF_INET, every;
    if (is4) every = ((const struct sockaddr_in *)a)->sin_addr.s_addr == htonl(INADDR_ANY);
    else every = IN6_IS_ADDR_UNSPECIFIED(&((const struct sockaddr_in6 *)a)->sin6_addr);
    struct sockaddr_in v4 = {.sin_family = AF_INET, .sin_port = htons((uint16_t)port)};
    struct sockaddr_in6 v6 = {.sin6_family = AF_INET6, .sin6_port = htons((uint16_t)port)};
    for (int i = 0; i < 4; i++) { // every IPv4 address, 127.0.0.1, every IPv6 address, ::1
        int four = i < 2, loopback = i % 2;
        // An IPv6 "every address" is every IPv4 one too.
        if (four != is4 && !(four && every)) continue;
        // One address overlaps with "every address", not with 127.0.0.1.
        if (loopback && !every) continue;
        if (ours && every && !loopback) continue;
        v4.sin_addr.s_addr = htonl(loopback ? INADDR_LOOPBACK : INADDR_ANY);
        v6.sin6_addr = loopback ? in6addr_loopback : in6addr_any;
        int fd = tcp_socket(four ? AF_INET : AF_INET6), on = 1;
        if (fd < 0) continue;
        setsockopt(fd, SOL_SOCKET, SO_REUSEADDR, &on, sizeof on);
        if (!four) setsockopt(fd, IPPROTO_IPV6, IPV6_V6ONLY, &on, sizeof on);
        int bad = four ? bind(fd, (struct sockaddr *)&v4, sizeof v4) : bind(fd, (struct sockaddr *)&v6, sizeof v6);
        int used = bad < 0 && errno == EADDRINUSE;
        close(fd);
        if (used) return 1;
    }
    return 0;
}
#endif

// `address` as a socket address: "" is every one of the computer's (IPv4 and
// IPv6), "localhost" 127.0.0.1. Its length, or 0 when it isn't one.
int bx_ipv6(const char *text, struct in6_addr *out, uint32_t *card); // dns.c
void bx_ipv6_text(const struct in6_addr *a, uint32_t card, char *out, size_t cap); // hosts.c
#define ADDRESS_TEXT (INET6_ADDRSTRLEN + 20) // with a network card's name
socklen_t bx_socket_address(const BxStr *address, int64_t port, struct sockaddr_storage *out) {
    struct sockaddr_in *v4 = (struct sockaddr_in *)out;
    struct sockaddr_in6 *v6 = (struct sockaddr_in6 *)out;
    memset(out, 0, sizeof *out);
    char text[ADDRESS_TEXT];
    if (address->len >= (int64_t)sizeof text || memchr(address->data, 0, (size_t)address->len)) return 0;
    memcpy(text, address->data, (size_t)address->len);
    text[address->len] = 0;
    if (!strcmp(text, "localhost")) strcpy(text, "127.0.0.1");
    if (inet_pton(AF_INET, text, &v4->sin_addr) == 1) {
        v4->sin_family = AF_INET;
        v4->sin_port = htons((uint16_t)port);
        return sizeof *v4;
    }
    v6->sin6_addr = in6addr_any;
    uint32_t card = 0;
    if (*text && !bx_ipv6(text, &v6->sin6_addr, &card)) return 0;
    v6->sin6_scope_id = card;
    v6->sin6_family = AF_INET6;
    v6->sin6_port = htons((uint16_t)port);
    return sizeof *v6;
}

// Only this computer can reach it: 127.x.x.x, ::1.
static int is_loopback(const struct sockaddr_storage *a) {
    if (a->ss_family == AF_INET) return ntohl(((const struct sockaddr_in *)a)->sin_addr.s_addr) >> 24 == 127;
    return IN6_IS_ADDR_LOOPBACK(&((const struct sockaddr_in6 *)a)->sin6_addr);
}

static int64_t raw_listen(const BxStr *address, int64_t port) {
    if (port < 0 || port > 65535) return PORT_INVALID;
    struct sockaddr_storage addr;
    socklen_t len = bx_socket_address(address, port, &addr);
    if (!len) return NOT_AN_ADDRESS;
    if (bx_simnet_active()) return bx_simnet_listen(port, is_loopback(&addr));
    signal(SIGPIPE, SIG_IGN); // a client hanging up must not kill the server
#ifdef __APPLE__
    if (port != 0 && port_used_elsewhere(&addr, port, 0)) return PORT_IN_USE;
#endif
    int on = 1, off = 0;
    for (int tries = 0;; tries++) {
        int fd = tcp_socket(addr.ss_family);
        if (fd < 0) return bx_socket_failed(errno);
        setsockopt(fd, SOL_SOCKET, SO_REUSEADDR, &on, sizeof on);
        if (addr.ss_family == AF_INET6) setsockopt(fd, IPPROTO_IPV6, IPV6_V6ONLY, &off, sizeof off); // IPv4 too
        if (bind(fd, (struct sockaddr *)&addr, len) < 0) {
            int64_t why = bx_socket_failed(errno);
            close(fd);
            return why;
        }
#ifdef __APPLE__
        // Any free port: macOS gives them one after another, those too that
        // another program has on 127.0.0.1 only. Then the next one.
        struct sockaddr_storage got;
        socklen_t n = sizeof got;
        if (port == 0 && tries < 20000 && !getsockname(fd, (struct sockaddr *)&got, &n) &&
            port_used_elsewhere(&addr, ntohs(((struct sockaddr_in *)&got)->sin_port), 1)) {
            close(fd);
            continue;
        }
#else
        (void)tries;
#endif
        if (listen(fd, 4096) < 0) {
            int64_t why = bx_socket_failed(errno);
            close(fd);
            return why;
        }
        set_nonblocking(fd);
        bx_fd_register(fd);
        return fd;
    }
}

// A listening socket's handle, or why there is none (PORT_IN_USE...).
int64_t bx_net_listen(const BxStr *address, int64_t port) {
    if (!bx_act_listen(port)) { // acts.c
        BxProc *p = bx_tls_worker ? bx_tls_worker->current : NULL;
        if (p) bx_err_say(p, bx_act_why(), (int64_t)strlen(bx_act_why()));
        return PORT_REFUSED;
    }
    return bx_fd_opened(bx_fd_handle(raw_listen(address, port)));
}

// The port a listener has: the one it asked for, or got when it asked for 0.
int64_t bx_net_port(int64_t h) {
    int64_t fd = bx_fd_hold(h);
    if (fd >= 0 && bx_simnet_is(fd)) return bx_simnet_port(fd);
    struct sockaddr_storage addr;
    socklen_t n = sizeof addr;
    int known = fd >= 0 && getsockname((int)fd, (struct sockaddr *)&addr, &n) == 0;
    bx_fd_let();
    if (!known || addr.ss_family == AF_UNIX) return 0;
    if (addr.ss_family == AF_INET) return ntohs(((struct sockaddr_in *)&addr)->sin_port);
    return ntohs(((struct sockaddr_in6 *)&addr)->sin6_port);
}

// The IP address at the other end of a connection, "" when it's gone.
BxStr *bx_net_peer(int64_t h) {
    int64_t fd = bx_fd_hold(h);
    char text[ADDRESS_TEXT] = "";
    if (fd >= 0 && bx_simnet_is(fd)) {
        // Node 0 is 10.0.0.1, and so on.
        int64_t node = bx_simnet_peer(fd);
        if (node < 0) return bx_str_from("", 0);
        snprintf(text, sizeof text, "10.0.%d.%d", (int)(node / 250), (int)(node % 250) + 1);
        return bx_str_from(text, (int64_t)strlen(text));
    }
    struct sockaddr_storage a;
    socklen_t n = sizeof a;
    int known = fd >= 0 && getpeername((int)fd, (struct sockaddr *)&a, &n) == 0;
    bx_fd_let();
    if (!known) return bx_str_from("", 0);
    if (a.ss_family == AF_INET) {
        inet_ntop(AF_INET, &((struct sockaddr_in *)&a)->sin_addr, text, sizeof text);
    } else if (a.ss_family == AF_INET6) {
        // A server listens for both kinds at once: IPv4 comes as ::ffff:1.2.3.4.
        const struct in6_addr *v6 = &((struct sockaddr_in6 *)&a)->sin6_addr;
        if (IN6_IS_ADDR_V4MAPPED(v6)) inet_ntop(AF_INET, v6->s6_addr + 12, text, sizeof text);
        else bx_ipv6_text(v6, ((struct sockaddr_in6 *)&a)->sin6_scope_id, text, sizeof text);
    }
    return bx_str_from(text, (int64_t)strlen(text));
}

// A connected socket; -1 when nobody can come in any more, because the
// listener is closed; -2 if the caller must park and retry; -3 to try again
// in a moment. Whatever isn't the listener's end passes: no file numbers or
// memory left, or (on Linux) a network's failure on the connection that was
// about to come out. A server that took that for the end would be ended for
// everybody by a stranger who opens many connections.
int64_t bx_fd_stopped(int64_t fd);

static int64_t raw_accept(int64_t fd) {
    if (bx_simnet_is(fd)) return bx_simnet_accept(fd);
    for (;;) {
        if (bx_fd_stopped(fd)) return -1;
#if defined(__linux__)
        int c = accept4((int)fd, NULL, NULL, SOCK_NONBLOCK | SOCK_CLOEXEC); // one call instead of three
#else
        int c = accept((int)fd, NULL, NULL);
#endif
        if (c >= 0) {
            int on = 1;
#ifdef SO_NOSIGPIPE
            setsockopt(c, SOL_SOCKET, SO_NOSIGPIPE, &on, sizeof on);
#endif
            setsockopt(c, IPPROTO_TCP, TCP_NODELAY, &on, sizeof on);
#if !defined(__linux__)
            set_nonblocking(c);
#endif
            bx_fd_register(c);
            bx_fd_more(fd); // more may be queued: see bx_fd_more
            return c;
        }
        if (errno == EINTR || errno == ECONNABORTED) continue;
        if (errno == EAGAIN) {
            if (!bx_fd_wait(fd, 0)) continue;
            return -2;
        }
        return errno == EBADF || errno == EINVAL || errno == ENOTSOCK ? -1 : -3;
    }
}

// Up to `max` bytes as a String?; none on end of stream, error, or when the
// caller must park and retry (bx_io_wait_needed() tells which).
static _Thread_local char read_buf[65536]; // per worker thread, reused
char *bx_socket_buffer(void) { return read_buf; } // for udp.c

// Sockets come in and go out as handles (sched.c, "handles"): a closed
// one finds nothing, so reads and writes on it fail as on a closed socket.
int64_t bx_net_accept(int64_t h) {
    int64_t fd = bx_fd_hold(h);
    if (fd < 0) return -1;
    int64_t c = raw_accept(fd);
    bx_fd_let();
    // Waiting, but closed meanwhile by another process: see bx_fd_kick.
    if (c == -2 && bx_fd_of(h) < 0) bx_fd_kick(fd);
    return c >= 0 ? bx_fd_opened(bx_fd_handle(c)) : c;
}

// What a read gives when it has nothing, and why (bx_io_broken).
static void *read_nothing(int broken) {
    bx_current()->io_broken = (uint8_t)broken;
    return NULL;
}

static void *read_held(int64_t fd, int64_t max) {
    if (max <= 0) max = 1;
    if (max > (int64_t)sizeof read_buf) max = sizeof read_buf;
    if (bx_simnet_is(fd)) {
        int64_t n = bx_simnet_recv(fd, read_buf, max);
        return n > 0 ? bx_str_from(read_buf, n) : read_nothing(n < 0);
    }
    int broken = 0;
    for (;;) {
        if (bx_fd_late(fd)) return NULL; // http.serve's time limits
        if (bx_fd_before_read(fd)) break; // known empty: wait for data
        // recv/send, not read/write: Linux's socket calls skip the generic file layer.
        uint64_t began = bx_sys_began();
        ssize_t n = recv((int)fd, read_buf, (size_t)max, 0);
        bx_sys_ended(began);
        if (n > 0) {
            bx_fd_after_read(fd, n < max);
            bx_fd_moved(fd);
            return bx_str_from(read_buf, n); // exactly the bytes received
        }
        if (n < 0 && errno == EINTR) continue;
        broken = n < 0 && errno != EAGAIN;
        if (n < 0 && !broken && !bx_fd_wait(fd, 0)) continue;
        break;
    }
    return read_nothing(broken);
}

void *bx_net_read(int64_t h, int64_t max) {
    int64_t fd = bx_fd_hold(h);
    if (fd < 0) return read_nothing(1);
    void *got = read_held(fd, max);
    bx_fd_let();
    // Waiting, but closed meanwhile by another process: see bx_fd_kick.
    if (!got && bx_io_waiting() && bx_fd_of(h) < 0) bx_fd_kick(fd);
    return got;
}

// The same, for net's read_bytes and write_bytes: binary data (Bytes and
// String are the same object; only the BinX types differ).
void *bx_net_read_bytes(int64_t fd, int64_t max) { return bx_net_read(fd, max); }
int64_t bx_net_write(int64_t fd, const BxStr *data, int64_t from);
int64_t bx_net_write_bytes(int64_t fd, const BxStr *data, int64_t from) { return bx_net_write(fd, data, from); }

// Writes `data` from byte `from` on. Returns how far it got (the caller parks
// and retries when bx_io_wait_needed()), or -1 if the connection is broken.
static int64_t write_held(int64_t fd, const BxStr *data, int64_t from) {
    if (bx_simnet_is(fd)) {
        if (from >= data->len) return data->len;
        int64_t n = bx_simnet_send(fd, data->data + from, data->len - from);
        return n < 0 ? -1 : from + n;
    }
    bx_fd_own(fd);
    int64_t done = from;
    while (done < data->len) {
        uint64_t began = bx_sys_began();
        ssize_t n = send((int)fd, data->data + done, (size_t)(data->len - done), 0);
        bx_sys_ended(began);
        if (n < 0) {
            if (errno == EINTR) continue;
            if (errno == EAGAIN) {
                if (bx_fd_given_up(fd)) return -1;
                if (!bx_fd_wait(fd, 1)) continue;
                return done;
            }
            return -1;
        }
        bx_fd_moved(fd);
        bx_fd_took(fd, n);
        done += n;
    }
    bx_fd_took_all(fd);
    return done;
}

int64_t bx_net_write(int64_t h, const BxStr *data, int64_t from) {
    int64_t fd = bx_fd_hold(h);
    if (fd < 0) return -1;
    int64_t done = write_held(fd, data, from);
    bx_fd_let();
    return done;
}

#ifdef POLLRDHUP
#define PEER_CLOSED POLLRDHUP
#else
#define PEER_CLOSED POLLHUP // macOS says it only when asked
#endif
int bx_simnet_gone(int64_t fd);
// Whether the other side of socket `fd` has gone: it closed the connection
// (a read would find its end) or reset it, also behind bytes that nobody read
// yet. Looks without taking anything, and without waiting. For long answers (Server-Sent Events) to stop when the client
// leaves, as Go's request context does.
int64_t bx_net_peer_gone_fd(int64_t fd) {
    if (fd < 0) return 1;
    if (bx_simnet_is(fd)) return bx_simnet_gone(fd);
    char c;
    for (;;) {
        ssize_t n = recv((int)fd, &c, 1, MSG_PEEK | MSG_DONTWAIT);
        // Behind bytes that nobody read, the end isn't seen: the system knows it.
        if (n > 0) {
            struct pollfd p = {.fd = (int)fd, .events = PEER_CLOSED};
            return poll(&p, 1, 0) > 0 && (p.revents & (PEER_CLOSED | POLLHUP | POLLERR | POLLNVAL));
        }
        if (n == 0) return 1;
        if (errno == EINTR) continue;
        return errno != EAGAIN && errno != EWOULDBLOCK;
    }
}

int64_t bx_net_open(int64_t h) { return bx_fd_of(h) >= 0; }
int64_t bx_net_gone(int64_t h) {
    int64_t gone = bx_net_peer_gone_fd(bx_fd_hold(h));
    bx_fd_let();
    return gone;
}

void bx_net_close(int64_t fd);
int bx_dns_lookup(const char *host, int port, struct sockaddr_storage *out, socklen_t *lens, int max,
                  const char **why);

// Connecting to a server: bx_net_connect starts it (the host's name is
// looked up first, in dns.c; that part waits on the thread), bx_net_connected finishes
// it. Failures record a reason in the process, for bx_os_take_error().
static void net_err(const char *host, int64_t port, const char *why) {
    BxProc *p = bx_tls_worker ? bx_tls_worker->current : NULL;
    if (!p) return;
    char buf[600];
    int n = snprintf(buf, sizeof buf, "could not connect to %s:%lld: %s", host, (long long)port, why);
    if (n < 0) n = 0;
    if (n >= (int)sizeof buf) n = (int)sizeof buf - 1;
    bx_err_say(p, buf, n);
}

static const char *connect_reason(int e) {
    switch (e) {
    case ECONNREFUSED: return "connection refused (nothing is listening on that port)";
    case ETIMEDOUT: return "it timed out";
    case EHOSTUNREACH:
    case ENETUNREACH: return "the network can't reach it";
    default: return strerror(e);
    }
}

/*
  The addresses a connection hasn't tried yet. A name often has several
  (localhost: ::1 and 127.0.0.1); a non-blocking connect learns only later
  that the first one refused, and then the next one is tried, on the same
  descriptor number, as Go and Rust try each in turn.
*/
typedef struct Pending {
    int64_t fd;
    int next, n;
    struct sockaddr_storage addrs[16];
    socklen_t lens[16];
    struct Pending *link;
} Pending;

static Pending *pending;
static pthread_mutex_t pending_lock = PTHREAD_MUTEX_INITIALIZER;

static void pending_put(int64_t fd, struct sockaddr_storage *addrs, socklen_t *lens, int from, int n) {
    Pending *p = calloc(1, sizeof *p);
    if (!p) bx_fatal("out of memory");
    p->fd = fd;
    p->next = 0;
    p->n = n - from;
    memcpy(p->addrs, addrs + from, sizeof *addrs * (size_t)p->n);
    memcpy(p->lens, lens + from, sizeof *lens * (size_t)p->n);
    pthread_mutex_lock(&pending_lock);
    p->link = pending;
    pending = p;
    pthread_mutex_unlock(&pending_lock);
}

// Takes the addresses left for `fd` (NULL if none): the caller frees them.
static Pending *pending_take(int64_t fd) {
    pthread_mutex_lock(&pending_lock);
    Pending **at = &pending;
    while (*at && (*at)->fd != fd) at = &(*at)->link;
    Pending *p = *at;
    if (p) *at = p->link;
    pthread_mutex_unlock(&pending_lock);
    return p;
}

// A socket for one address, its connect started. -1 (errno set) if it
// failed at once.
static int start_connect(struct sockaddr_storage *addr, socklen_t len) {
    int fd = tcp_socket(addr->ss_family);
    if (fd < 0) return -1;
    set_nonblocking(fd);
    int on = 1;
#ifdef SO_NOSIGPIPE
    setsockopt(fd, SOL_SOCKET, SO_NOSIGPIPE, &on, sizeof on);
#endif
    setsockopt(fd, IPPROTO_TCP, TCP_NODELAY, &on, sizeof on);
    if (connect(fd, (struct sockaddr *)addr, len) == 0 || errno == EINPROGRESS) return fd;
    int e = errno;
    close(fd);
    errno = e;
    return -1;
}

int bx_host_allowed(const char *host, int64_t port); // hosts.c
int bx_addr_public(const struct sockaddr *a);        // hosts.c
int64_t bx_net_public(const BxStr *text);            // hosts.c

// "localhost", by any of its names: no lookup is needed to know it's here.
static int is_localhost(const char *h) {
    size_t n = strlen(h);
    if (n > 0 && h[n - 1] == '.') n--;
    return n >= 9 && strncasecmp(h + n - 9, "localhost", 9) == 0 && (n == 9 || h[n - 10] == '.');
}

/*
  A socket connecting to host:port: -1 on failure, -5 when it isn't allowed
  (binx.json's "strict_network", or `only_public` and an address that isn't).
  bx_net_connected says when it's done. The check for public addresses is
  made on the very addresses the connection then uses: a name asked twice
  can answer something else the second time.
*/
static int64_t connect_to(const BxStr *host, int64_t port, int only_public) {
    char h[256];
    size_t n = (size_t)host->len < sizeof h - 1 ? (size_t)host->len : sizeof h - 1;
    memcpy(h, host->data, n);
    h[n] = 0;
    // Never the beginning of a name: who asked may have looked at its end.
    int whole = strlen(h) == (size_t)host->len;
    if (port < 1 || port > 65535) {
        net_err(h, port, "the port must be between 1 and 65535");
        return -1;
    }
    if (!bx_host_allowed(h, port)) {
        net_err(h, port, "binx.json's \"strict_network\" doesn't list it");
        return -5;
    }
    if (!bx_act_connect(h, port)) {
        net_err(h, port, bx_act_why());
        return -5;
    }
    if (!whole) { // (after the lists: what they don't allow is refused as that)
        net_err(h, port, "no such host");
        return -1;
    }
    static const char *const private = "it isn't a public address";
    if (only_public && is_localhost(h)) {
        net_err(h, port, private);
        return -5;
    }
    int64_t sim = bx_simnet_connect(host, port);
    if (sim != -3) return bx_fd_opened(sim);
    signal(SIGPIPE, SIG_IGN);
    struct sockaddr_storage addrs[16];
    socklen_t lens[16];
    const char *why = "no such host";
    int naddrs = bx_dns_lookup(h, (int)port, addrs, lens, 16, &why);
    if (naddrs == 0) {
        net_err(h, port, why);
        return -1;
    }
    if (only_public) {
        int kept = 0;
        for (int k = 0; k < naddrs; k++) {
            if (!bx_addr_public((const struct sockaddr *)&addrs[k])) continue;
            addrs[kept] = addrs[k];
            lens[kept++] = lens[k];
        }
        naddrs = kept;
        if (naddrs == 0) {
            net_err(h, port, private);
            return -5;
        }
    }
    int fd = -1, err = 0, i = 0;
    for (; i < naddrs; i++) {
        fd = start_connect(&addrs[i], lens[i]);
        if (fd >= 0) break;
        err = errno;
    }
    if (fd < 0) {
        net_err(h, port, connect_reason(err));
        return -1;
    }
    bx_fd_register(fd);
    bx_fd_outside(fd, h, port);
    if (i + 1 < naddrs) pending_put(fd, addrs, lens, i + 1, naddrs);
    return bx_fd_opened(bx_fd_handle(fd));
}

int64_t bx_net_connect(const BxStr *host, int64_t port) { return connect_to(host, port, 0); }

int64_t bx_net_connect_public(const BxStr *host, int64_t port) { return connect_to(host, port, 1); }

/*
  The connection on `fd` failed: starts the next address it has, on the
  same descriptor number. 1 if one started; 0 if none is left (or all of
  them failed at once), with `*e` the last reason.
*/
static int next_address(int64_t fd, int *e) {
    Pending *p = pending_take(fd);
    if (!p) return 0;
    while (p->next < p->n) {
        int other = start_connect(&p->addrs[p->next], p->lens[p->next]);
        p->next++;
        if (other < 0) {
            *e = errno;
            continue;
        }
        // The new socket takes the old one's number: BinX code holds it.
        bx_fd_forget(fd);
#if defined(__linux__)
        dup3(other, (int)fd, O_CLOEXEC); // dup2's copy would reach started programs
#else
        dup2(other, (int)fd);
#endif
        close(other);
        bx_fd_register(fd);
        if (p->next < p->n) {
            pthread_mutex_lock(&pending_lock);
            p->link = pending;
            pending = p;
            pthread_mutex_unlock(&pending_lock);
        } else {
            free(p);
        }
        return 1;
    }
    free(p);
    return 0;
}

// 0 once `fd` is connected, -2 when the caller must park and ask again,
// -1 if connecting failed (the socket is then closed).
static int64_t raw_connected(int64_t fd, const BxStr *host, int64_t port) {
    if (bx_simnet_is(fd)) return bx_simnet_connected(fd, host, port); // at once, unless a cut link holds it
    int e = 0;
    socklen_t len = sizeof e;
    if (getsockopt((int)fd, SOL_SOCKET, SO_ERROR, &e, &len) < 0) e = errno;
    if (e == 0) {
        // Writable means connected; not writable yet means still trying.
        struct sockaddr_storage peer;
        socklen_t pl = sizeof peer;
        if (getpeername((int)fd, (struct sockaddr *)&peer, &pl) == 0) {
            free(pending_take(fd));
            return 0;
        }
        if (errno != ENOTCONN) {
            // A connection that has just failed: macOS answers EINVAL here,
            // under load, instead of the reason. Reading one byte gives the
            // real one (connection refused...), as D. J. Bernstein describes
            // for non-blocking connects.
            e = errno;
            char c;
            if (read((int)fd, &c, 1) < 0 && errno != EAGAIN && errno != EWOULDBLOCK) e = errno;
        }
    }
    if (e == 0 || e == EINPROGRESS || e == EALREADY) {
        if (!bx_fd_wait(fd, 1)) return raw_connected(fd, host, port);
        // -2 says "park" already: a flag left set would make the next
        // write park with nothing to wake it.
        bx_current()->io_wait = 0;
        return -2;
    }
    // This address refused or can't be reached: the next one, if any.
    char h[256];
    size_t n = (size_t)host->len < sizeof h - 1 ? (size_t)host->len : sizeof h - 1;
    memcpy(h, host->data, n);
    h[n] = 0;
    if (next_address(fd, &e)) {
        bx_fd_outside(fd, h, port); // a new socket, to the same server
        return raw_connected(fd, host, port);
    }
    net_err(h, port, connect_reason(e));
    return -1;
}

// 0 once the socket is connected, -2 when the caller must park and ask
// again, -1 if connecting failed (the socket is then closed).
int64_t bx_net_connected(int64_t h, const BxStr *host, int64_t port) {
    int64_t fd = bx_fd_hold(h);
    if (fd < 0) return -1;
    int64_t r = raw_connected(fd, host, port);
    bx_fd_let();
    if (r == -1) bx_net_close(h);
    return r;
}

void bx_unix_closed(int64_t fd); // unix.c

// Closing twice, or a copy of a closed socket, does nothing.
void bx_net_close(int64_t h) {
    int64_t fd = bx_fd_take(h);
    if (fd < 0) return;
    if (bx_simnet_is(fd)) return bx_simnet_close(fd);
    bx_unix_closed(fd);
    bx_fd_unused(fd);
    free(pending_take(fd));
    bx_fd_forget(fd);
    close((int)fd);
}

// ---------------------------------------------------------------- printing

/*
  Writes to the output (1) or the error output (2).

  Nobody reads the output any more (`program | head -1`): the program ends, as any
  other does. (The signal for that is off, see main: it would also end a program for
  a file or a socket that closed.) The disk is full: it's said once, the program goes
  on, since a server shouldn't end because of its log, and its exit status isn't 0.
*/
_Atomic int bx_out_lost;

static void out_lost(int why) {
    if (why == EPIPE) {
        bx_io_restore();
        bx_cov_flush();
        signal(SIGPIPE, SIG_DFL);
        sigset_t it;
        sigemptyset(&it);
        sigaddset(&it, SIGPIPE);
        pthread_sigmask(SIG_UNBLOCK, &it, NULL);
        raise(SIGPIPE);
        _exit(128 + SIGPIPE);
    }
    // Started without an output, or its terminal is gone: nobody misses it.
    if (why == EBADF || (why == EIO && isatty(1))) return;
    if (!atomic_exchange(&bx_out_lost, 1)) fprintf(stderr, "binx: can't print: %s. What the program prints is lost\n", strerror(why));
}

void bx_out(int to, const char *p, size_t n) {
    static pthread_mutex_t lock = PTHREAD_MUTEX_INITIALIZER; // a line stays whole
    pthread_mutex_lock(&lock);
    fflush(stdout); // what a package's C printed before
    int why = 0;
    while (n && !why) {
        ssize_t w = write(to, p, n);
        if (w >= 0) {
            p += w;
            n -= (size_t)w;
        } else if (errno == EAGAIN) { // somebody who shares it made it not wait
            struct pollfd room = {to, POLLOUT, 0};
            poll(&room, 1, -1);
        } else if (errno != EINTR) {
            why = errno;
        }
    }
    pthread_mutex_unlock(&lock);
    if (why && to == 1) out_lost(why);
}

// A print statement builds its line in a per-thread buffer and writes it
// with one call at the end, so lines from different processes never mix.
// (Compiled code evaluates every argument before printing any of them, so
// nothing can switch processes in the middle of a line.)
static _Thread_local char *line_buf;
static _Thread_local size_t line_len, line_cap;

static void line_add(const char *p, size_t n) {
    if (n == 0) return; // the buffer may not be there yet
    if (line_len + n > line_cap) {
        size_t cap = line_cap ? line_cap : 256;
        while (cap < line_len + n) cap *= 2;
        char *b = realloc(line_buf, cap);
        if (!b) bx_fatal("out of memory");
        line_buf = b;
        line_cap = cap;
    }
    memcpy(line_buf + line_len, p, n);
    line_len += n;
}

void bx_print_int(int64_t v) {
    char buf[24];
    line_add(buf, (size_t)bx_fmt_int(buf, v));
}

void bx_print_float(int64_t v) {
    double x;
    memcpy(&x, &v, 8);
    char buf[32];
    line_add(buf, (size_t)bx_fmt_float(buf, x));
}

void bx_print_dec(const void *d) {
    char buf[48];
    line_add(buf, (size_t)bx_dec_fmt(buf, d));
}

void bx_print_bool(int64_t v) { v ? line_add("true", 4) : line_add("false", 5); }

void bx_print_str(const BxStr *s) { line_add(s->data, (size_t)s->len); }

void bx_print_newline(void) {
    line_add("\n", 1);
    bx_out(1, line_buf, line_len);
    line_len = 0;
    if (line_cap > 65536) { // don't keep a huge buffer around
        free(line_buf);
        line_buf = NULL;
        line_cap = 0;
    }
}

// ---------------------------------------------------------------- errors

// Called by compiled code on overflow, division by zero, bad index, etc.
// Exits with status 101 instead of continuing with a wrong result.
// `panic(message)`: compiled code hands over the message (owned), which
// bx_crash releases once it has used it.
void bx_panic(const BxStr *msg, const BxStr *where) {
    bx_crash_own((void *)msg, NULL);
    bx_crash_words = msg->h.rc < 0 ? WORDS_WRITTEN : WORDS_MADE;
    bx_crash(msg->data, (size_t)msg->len, where);
}

void bx_panic_msg(const char *msg) { bx_crash(msg, strlen(msg), NULL); }

// A bad list index, with the index and the list's length in the message
// (the same text as the playground's interpreter, src/diag.rs).
static int bounds_message(char *buf, size_t cap, int64_t idx, int64_t len) {
    if (len == 0)
        return snprintf(buf, cap, "list index out of bounds: the index is %lld, but the list is empty", (long long)idx);
    if (len == 1)
        return snprintf(buf, cap, "list index out of bounds: the index is %lld, but the list has 1 item (index 0)",
                        (long long)idx);
    return snprintf(buf, cap, "list index out of bounds: the index is %lld, but the list has %lld items (indexes 0 to %lld)",
                    (long long)idx, (long long)len, (long long)(len - 1));
}

void bx_panic_bounds(const BxStr *msg, const BxStr *where, int64_t idx, int64_t len) {
    (void)msg;
    char buf[160];
    int n = bounds_message(buf, sizeof buf, idx, len);
    bx_crash(buf, (size_t)n, where);
}

void bx_panic_record_size(const BxStr *msg, const BxStr *where, int64_t size) {
    (void)msg;
    char buf[96];
    int n = snprintf(buf, sizeof buf, "record size must be at least 1, but it is %lld", (long long)size);
    bx_crash(buf, (size_t)n, where);
}

void bx_panic_byte_bounds(const BxStr *msg, const BxStr *where, int64_t idx, int64_t len) {
    (void)msg;
    char buf[160];
    int n = byte_message(buf, sizeof buf, idx, len);
    bx_crash(buf, (size_t)n, where);
}

static int not_a_byte_message(char *buf, size_t cap, int64_t v) {
    return snprintf(buf, cap, "%lld doesn't fit in a byte (0 to 255)", (long long)v);
}

// A number stored in a List[Byte] that isn't one.
void bx_panic_not_a_byte(const BxStr *msg, const BxStr *where, int64_t v) {
    (void)msg;
    char buf[96];
    int n = not_a_byte_message(buf, sizeof buf, v);
    bx_crash(buf, (size_t)n, where);
}

/* `xs.join(sep)`: the strings of `xs` with `sep` between them. Both are
 * borrowed; one allocation for the result. */
BxStr *bx_list_join(const BxList *xs, const BxStr *sep) {
    int64_t n = xs->len, total = 0;
    BxStr **items = (BxStr **)xs->items;
    int64_t seps = 0;
    int over = n > 1 && __builtin_mul_overflow(sep->len, n - 1, &seps);
    for (int64_t i = 0; i < n; i++) over |= __builtin_add_overflow(total, items[i]->len, &total);
    if (over || __builtin_add_overflow(total, seps, &total)) bx_panic_msg("this text would be too long");
    bx_size_fits(total, "this text");
    BxStr *s = bx_str_alloc(total);
    char *p = s->data;
    for (int64_t i = 0; i < n; i++) {
        if (i > 0) {
            memcpy(p, sep->data, (size_t)sep->len);
            p += sep->len;
        }
        memcpy(p, items[i]->data, (size_t)items[i]->len);
        p += items[i]->len;
    }
    return s;
}

/* Whether p[0..n) is valid UTF-8: no overlong forms, no surrogates
 * (U+D800..U+DFFF), nothing above U+10FFFF. */
static int utf8_valid_plain(const unsigned char *p, int64_t n) {
    int64_t i = 0;
    while (i < n) {
        uint64_t w; // plain letters, eight at a time
        while (i + 8 <= n && (memcpy(&w, p + i, 8), (w & 0x8080808080808080ULL) == 0)) i += 8;
        if (i >= n) break;
        unsigned c = p[i];
        if (c < 0x80) {
            i++;
            continue;
        }
        int len;
        unsigned lo = 0x80, hi = 0xBF;
        if (c >= 0xC2 && c <= 0xDF) len = 2;
        else if (c >= 0xE0 && c <= 0xEF) {
            len = 3;
            if (c == 0xE0) lo = 0xA0;      /* overlong */
            if (c == 0xED) hi = 0x9F;      /* surrogates */
        } else if (c >= 0xF0 && c <= 0xF4) {
            len = 4;
            if (c == 0xF0) lo = 0x90;      /* overlong */
            if (c == 0xF4) hi = 0x8F;      /* above U+10FFFF */
        } else return 0;
        if (i + len > n) return 0;
        if (p[i + 1] < lo || p[i + 1] > hi) return 0;
        for (int k = 2; k < len; k++)
            if (p[i + k] < 0x80 || p[i + k] > 0xBF) return 0;
        i += len;
    }
    return 1;
}

/*
 * The same, 16 bytes at a time (Keiser and Lemire, "Validating UTF-8 In Less
 * Than One Instruction Per Byte"). Each byte is judged with the one before
 * it: three small tables, read by the halves of both, give the mistakes each
 * half allows, and what all three agree on is a mistake. Then the third and
 * fourth bytes of a letter must be where its first one asks for them.
 */
enum {
    SHORT = 1 << 0,      // a letter that needs more bytes than came
    LONG = 1 << 1,       // a byte inside a letter, after a plain one
    OVER3 = 1 << 2,      // 3 bytes for what fits in 2
    BIG = 1 << 3,        // above U+10FFFF
    SURROGATE = 1 << 4,  // U+D800 to U+DFFF
    OVER2 = 1 << 5,      // 2 bytes for what fits in 1
    BIGGER = 1 << 6,     // above U+10FFFF too, and 4 bytes for what fits in 3
    TWO = 1 << 7,        // two bytes inside a letter: right only in long ones
    ANY = SHORT | LONG | TWO,
    HIGH = BIG | BIGGER,
};

static const uint8_t U_FIRST_HIGH[16] = {LONG, LONG, LONG, LONG, LONG, LONG, LONG, LONG, TWO, TWO, TWO, TWO,
    SHORT | OVER2, SHORT, SHORT | OVER3 | SURROGATE, SHORT | BIG | BIGGER};
static const uint8_t U_FIRST_LOW[16] = {ANY | OVER3 | OVER2 | BIGGER, ANY | OVER2, ANY, ANY, ANY | BIG, ANY | HIGH,
    ANY | HIGH, ANY | HIGH, ANY | HIGH, ANY | HIGH, ANY | HIGH, ANY | HIGH, ANY | HIGH, ANY | HIGH | SURROGATE,
    ANY | HIGH, ANY | HIGH};
static const uint8_t U_SECOND_HIGH[16] = {SHORT, SHORT, SHORT, SHORT, SHORT, SHORT, SHORT, SHORT,
    LONG | OVER2 | TWO | OVER3 | BIGGER, LONG | OVER2 | TWO | OVER3 | BIG, LONG | OVER2 | TWO | SURROGATE | BIG,
    LONG | OVER2 | TWO | SURROGATE | BIG, SHORT, SHORT, SHORT, SHORT};

#if defined(__aarch64__)
#include <arm_neon.h>
static uint8x16_t utf8_wrong(uint8x16_t now, uint8x16_t before) {
    uint8x16_t one = vextq_u8(before, now, 15), low = vdupq_n_u8(15);
    uint8x16_t mistakes = vandq_u8(vandq_u8(vqtbl1q_u8(vld1q_u8(U_FIRST_HIGH), vshrq_n_u8(one, 4)),
                                       vqtbl1q_u8(vld1q_u8(U_FIRST_LOW), vandq_u8(one, low))),
        vqtbl1q_u8(vld1q_u8(U_SECOND_HIGH), vshrq_n_u8(now, 4)));
    uint8x16_t third = vcgeq_u8(vextq_u8(before, now, 14), vdupq_n_u8(0xE0));
    uint8x16_t fourth = vcgeq_u8(vextq_u8(before, now, 13), vdupq_n_u8(0xF0));
    return veorq_u8(vandq_u8(vorrq_u8(third, fourth), vdupq_n_u8(0x80)), mistakes);
}

static int utf8_valid_wide(const unsigned char *p, int64_t n) {
    uint8x16_t before = vdupq_n_u8(0), wrong = before;
    int64_t i = 0;
    while (i + 64 <= n) {
        uint8x16_t a = vld1q_u8(p + i), b = vld1q_u8(p + i + 16), c = vld1q_u8(p + i + 32), d = vld1q_u8(p + i + 48);
        wrong = vorrq_u8(wrong, utf8_wrong(a, before));
        if (vmaxvq_u8(vorrq_u8(vorrq_u8(a, b), vorrq_u8(c, d))) >= 0x80) {
            wrong = vorrq_u8(wrong, utf8_wrong(b, a));
            wrong = vorrq_u8(wrong, utf8_wrong(c, b));
            wrong = vorrq_u8(wrong, utf8_wrong(d, c));
            if (vmaxvq_u8(wrong)) return 0;
        }
        before = d;
        i += 64;
    }
    // The rest, with zeros after it: they show a letter that was cut.
    unsigned char rest[80] = {0};
    memcpy(rest, p + i, (size_t)(n - i));
    for (int k = 0; k <= n - i; k += 16) {
        uint8x16_t now = vld1q_u8(rest + k);
        wrong = vorrq_u8(wrong, utf8_wrong(now, before));
        before = now;
    }
    return vmaxvq_u8(wrong) == 0;
}
#define UTF8_WIDE 1
#elif defined(__x86_64__)
#include <tmmintrin.h>
#define SSSE3 __attribute__((target("ssse3")))
SSSE3 static inline __m128i utf8_wrong(__m128i now, __m128i before) {
    __m128i one = _mm_alignr_epi8(now, before, 15), low = _mm_set1_epi8(15);
#define HALF(v) _mm_and_si128(_mm_srli_epi16(v, 4), low)
#define TABLE(t) _mm_loadu_si128((const __m128i *)(t))
    __m128i mistakes = _mm_and_si128(_mm_and_si128(_mm_shuffle_epi8(TABLE(U_FIRST_HIGH), HALF(one)),
                                         _mm_shuffle_epi8(TABLE(U_FIRST_LOW), _mm_and_si128(one, low))),
        _mm_shuffle_epi8(TABLE(U_SECOND_HIGH), HALF(now)));
    // Above 0x7F only for a byte of 0xE0 or more, two back, or 0xF0, three back.
    __m128i third = _mm_subs_epu8(_mm_alignr_epi8(now, before, 14), _mm_set1_epi8(0xE0 - 0x80));
    __m128i fourth = _mm_subs_epu8(_mm_alignr_epi8(now, before, 13), _mm_set1_epi8(0xF0 - 0x80));
    return _mm_xor_si128(_mm_and_si128(_mm_or_si128(third, fourth), _mm_set1_epi8((char)0x80)), mistakes);
}

SSSE3 static int utf8_valid_wide(const unsigned char *p, int64_t n) {
#define NONE(v) (_mm_movemask_epi8(_mm_cmpeq_epi8(v, _mm_setzero_si128())) == 0xFFFF)
    __m128i before = _mm_setzero_si128(), wrong = before;
    int64_t i = 0;
    while (i + 64 <= n) {
        __m128i a = TABLE(p + i), b = TABLE(p + i + 16), c = TABLE(p + i + 32), d = TABLE(p + i + 48);
        wrong = _mm_or_si128(wrong, utf8_wrong(a, before));
        if (_mm_movemask_epi8(_mm_or_si128(_mm_or_si128(a, b), _mm_or_si128(c, d)))) {
            wrong = _mm_or_si128(wrong, utf8_wrong(b, a));
            wrong = _mm_or_si128(wrong, utf8_wrong(c, b));
            wrong = _mm_or_si128(wrong, utf8_wrong(d, c));
            if (!NONE(wrong)) return 0;
        }
        before = d;
        i += 64;
    }
    // The rest, with zeros after it: they show a letter that was cut.
    unsigned char rest[80] = {0};
    memcpy(rest, p + i, (size_t)(n - i));
    for (int k = 0; k <= n - i; k += 16) {
        __m128i now = TABLE(rest + k);
        wrong = _mm_or_si128(wrong, utf8_wrong(now, before));
        before = now;
    }
    return NONE(wrong);
}
#define UTF8_WIDE __builtin_cpu_supports("ssse3")
#endif

int bx_utf8_valid(const unsigned char *p, int64_t n);
int bx_utf8_valid(const unsigned char *p, int64_t n) {
    // Most lines and names are short and plain: those need nothing more.
    int64_t i = 0;
    uint64_t w;
    while (i + 8 <= n && i < 256 && (memcpy(&w, p + i, 8), (w & 0x8080808080808080ULL) == 0)) i += 8;
    if (n - i >= 32 && UTF8_WIDE) return utf8_valid_wide(p + i, n - i);
    return utf8_valid_plain(p + i, n - i);
}

/* `String.from_bytes(xs)`: a new string, or NULL (`none`) if an item
 * isn't 0 to 255 or the bytes aren't valid UTF-8. `xs` is borrowed. */
BxStr *bx_str_from_bytes(const BxList *xs) {
    int64_t n = xs->len;
    const int64_t *v = (const int64_t *)xs->items;
    BxStr *s = bx_str_alloc(n);
    for (int64_t i = 0; i < n; i++) {
        if ((uint64_t)v[i] > 255) {
            bx_release(s);
            return NULL;
        }
        s->data[i] = (char)v[i];
    }
    if (!bx_utf8_valid((const unsigned char *)s->data, n)) {
        bx_release(s);
        return NULL;
    }
    return s;
}

// ---------------------------------------------------------------- Bytes
// Bytes are the same object as a String (BxStr); only the checker keeps
// them apart, so these never require valid UTF-8.

// s.to_bytes(): the same bytes. Neither ever changes, so it is shared.
BxStr *bx_str_to_bytes(const BxStr *s) { return bx_retain((void *)s); }

// Bytes.from_list(list): NULL (none) if an item isn't 0 to 255.
BxStr *bx_bytes_from_list(const BxList *xs) {
    int64_t n = xs->len;
    const int64_t *v = (const int64_t *)xs->items;
    BxStr *s = bx_str_alloc(n);
    for (int64_t i = 0; i < n; i++) {
        if ((uint64_t)v[i] > 255) {
            bx_release(s);
            return NULL;
        }
        s->data[i] = (char)v[i];
    }
    return s;
}

// b.to_list(): the bytes as a List[Byte].
void *bx_bytes_to_list(const BxStr *s) {
    BxList *l = bx_list_new(LIST_BYTES, s->len);
    if (s->len) memcpy(l->items, s->data, (size_t)s->len);
    return l;
}

// b.slice(start, end): bytes [start, end), any position.
BxStr *bx_bytes_slice(const BxStr *s, int64_t start, int64_t end) {
    if (start < 0 || end < start || end > s->len) {
        char buf[160];
        int n = snprintf(buf, sizeof buf, "bytes slice out of range: %lld to %lld, but there are %lld bytes",
                         (long long)start, (long long)end, (long long)s->len);
        (void)n;
        bx_panic_msg(buf);
    }
    if (start == 0 && end == s->len) return bx_retain((void *)s);
    return bx_str_from(s->data + start, end - start);
}

// b.records(size): the whole records of `size` bytes, in order; a partial
// record at the end is left out (b.len() % size bytes).
void *bx_bytes_records(const BxStr *s, int64_t size) {
    if (size < 1) {
        char buf[96];
        snprintf(buf, sizeof buf, "record size must be at least 1, but it is %lld", (long long)size);
        bx_panic_msg(buf);
    }
    BxList *l = bx_list_new(1, 0);
    for (int64_t at = 0; at + size <= s->len; at += size) bx_list_push(l, bx_str_from(s->data + at, size), 1);
    return l;
}

// Reading `width` bytes from `at` when they aren't all inside: the
// message, as for one byte, with how many were being read.
static int read_message(char *buf, size_t cap, int64_t at, int64_t width, int64_t len) {
    if (len == 0)
        return snprintf(buf, cap, "byte index out of bounds: reading %lld bytes from index %lld, but there are no bytes",
                        (long long)width, (long long)at);
    if (len == 1)
        return snprintf(buf, cap,
                        "byte index out of bounds: reading %lld bytes from index %lld, but there is 1 byte (index 0)",
                        (long long)width, (long long)at);
    return snprintf(buf, cap,
                    "byte index out of bounds: reading %lld bytes from index %lld, but there are %lld bytes (indexes 0 to %lld)",
                    (long long)width, (long long)at, (long long)len, (long long)len - 1);
}

void bx_panic_read_bounds(const BxStr *msg, const BxStr *where, int64_t at, int64_t len, int64_t width) {
    (void)msg;
    char buf[200];
    int n = read_message(buf, sizeof buf, at, width, len);
    bx_crash(buf, (size_t)n, where);
}

void bx_compute_panic_read_bounds(const char *where, int64_t at, int64_t width, int64_t len) {
    char buf[200];
    int n = read_message(buf, sizeof buf, at, width, len);
    BxStr *w = bx_str_from(where, (int64_t)strlen(where));
    bx_crash_own(w, NULL);
    bx_crash(buf, (size_t)n, w);
}

// A read outside a record that records.rs reads in place: the error a copy
// of the record (`size` bytes) would give.
int64_t bx_bytes_oob_byte(const BxStr *s, int64_t i, int64_t size) {
    (void)s;
    char buf[160];
    byte_message(buf, sizeof buf, i, size);
    bx_panic_msg(buf);
    return 0;
}

int64_t bx_bytes_oob_read(const BxStr *s, int64_t at, int64_t width, int64_t size) {
    (void)s;
    char buf[200];
    read_message(buf, sizeof buf, at, width, size);
    bx_panic_msg(buf);
    return 0;
}

// b.int32_be(at) and the others: a fixed-width number stored in `width`
// bytes from `at`, big-endian (most significant byte first, as on
// mainframes and in network protocols) or little-endian, signed or not.
static __attribute__((noinline, cold)) void read_outside(const BxStr *s, int64_t at, int width) {
    char buf[200];
    read_message(buf, sizeof buf, at, width, s->len);
    bx_panic_msg(buf);
}
// (Inline in each function below, where the width is known: one load, and
// the bytes turned around in one instruction. Every processor BinX runs on
// is little-endian.)
static inline __attribute__((always_inline)) uint64_t read_raw(const BxStr *s, int64_t at, int width, int big) {
    if (__builtin_expect(at < 0 || at > s->len - width, 0)) read_outside(s, at, width);
    const char *p = s->data + at;
    if (width == 2) {
        uint16_t v;
        memcpy(&v, p, 2);
        return big ? __builtin_bswap16(v) : v;
    }
    if (width == 4) {
        uint32_t v;
        memcpy(&v, p, 4);
        return big ? __builtin_bswap32(v) : v;
    }
    uint64_t v;
    memcpy(&v, p, 8);
    return big ? __builtin_bswap64(v) : v;
}
int64_t bx_bytes_int16_be(const BxStr *s, int64_t at) { return (int16_t)read_raw(s, at, 2, 1); }
int64_t bx_bytes_int32_be(const BxStr *s, int64_t at) { return (int32_t)read_raw(s, at, 4, 1); }
int64_t bx_bytes_int64_be(const BxStr *s, int64_t at) { return (int64_t)read_raw(s, at, 8, 1); }
int64_t bx_bytes_uint16_be(const BxStr *s, int64_t at) { return (uint16_t)read_raw(s, at, 2, 1); }
int64_t bx_bytes_uint32_be(const BxStr *s, int64_t at) { return (uint32_t)read_raw(s, at, 4, 1); }
int64_t bx_bytes_int16_le(const BxStr *s, int64_t at) { return (int16_t)read_raw(s, at, 2, 0); }
int64_t bx_bytes_int32_le(const BxStr *s, int64_t at) { return (int32_t)read_raw(s, at, 4, 0); }
int64_t bx_bytes_int64_le(const BxStr *s, int64_t at) { return (int64_t)read_raw(s, at, 8, 0); }
int64_t bx_bytes_uint16_le(const BxStr *s, int64_t at) { return (uint16_t)read_raw(s, at, 2, 0); }
int64_t bx_bytes_uint32_le(const BxStr *s, int64_t at) { return (uint32_t)read_raw(s, at, 4, 0); }

// b.to_string(): NULL (none) unless the bytes are valid UTF-8 text.
BxStr *bx_bytes_to_string(const BxStr *s) {
    if (!bx_utf8_valid((const unsigned char *)s->data, s->len)) return NULL;
    return bx_retain((void *)s);
}

// b.to_string_lossy(): what isn't UTF-8 becomes the replacement character.
BxStr *bx_text_from(const char *p, int64_t n); // url.c
BxStr *bx_bytes_to_string_lossy(const BxStr *s) {
    if (bx_utf8_valid((const unsigned char *)s->data, s->len)) return bx_retain((void *)s);
    return bx_text_from(s->data, s->len);
}

// b.hex(): two lowercase hex digits per byte.
BxStr *bx_bytes_hex(const BxStr *s) {
    static const char digits[] = "0123456789abcdef";
    BxStr *r = bx_str_alloc(s->len * 2);
    for (int64_t i = 0; i < s->len; i++) {
        unsigned char c = (unsigned char)s->data[i];
        r->data[2 * i] = digits[c >> 4];
        r->data[2 * i + 1] = digits[c & 15];
    }
    return r;
}

void bx_compute_panic_byte_bounds(const char *where, int64_t idx, int64_t len) {
    char buf[160];
    int n = byte_message(buf, sizeof buf, idx, len);
    BxStr *w = bx_str_from(where, (int64_t)strlen(where));
    bx_crash_own(w, NULL);
    bx_crash(buf, (size_t)n, w);
}

void bx_compute_panic_bounds(const char *where, int64_t idx, int64_t len) {
    char buf[160];
    int n = bounds_message(buf, sizeof buf, idx, len);
    BxStr *w = bx_str_from(where, (int64_t)strlen(where));
    bx_crash_own(w, NULL);
    bx_crash(buf, (size_t)n, w);
}

void bx_compute_panic_not_a_byte(const char *where, int64_t v) {
    char buf[96];
    int n = not_a_byte_message(buf, sizeof buf, v);
    BxStr *w = bx_str_from(where, (int64_t)strlen(where));
    bx_crash_own(w, NULL);
    bx_crash(buf, (size_t)n, w);
}

/* `binx test --coverage`: byte k is set when counted statement k runs
   (src/codegen.rs). With BINX_COVERAGE set, the bytes are written to that
   file when the program exits, however it exits. */
extern unsigned char bx_cov[];
extern const int64_t bx_cov_len;
static const char *cov_path;

static void cov_dump(void) {
    FILE *f = fopen(cov_path, "wb");
    if (!f) return;
    fwrite(bx_cov, 1, (size_t)bx_cov_len, f);
    fclose(f);
}

/* BINX_STD_COVERAGE (ci/std-coverage.sh): the counters are the pages of a file
   that every run of the program shares, so they're there however it ends.
   "" in any other program. */
extern const char bx_cov_into[];

static void cov_share(void) {
    size_t size = ((size_t)bx_cov_len + 16383) & ~(size_t)16383;
    int fd = open(bx_cov_into, O_RDWR | O_CREAT | O_CLOEXEC, 0644);
    if (fd < 0) return;
    if (ftruncate(fd, (off_t)size) == 0) mmap(bx_cov, size, PROT_READ | PROT_WRITE, MAP_SHARED | MAP_FIXED, fd, 0);
    close(fd);
}

// `_exit` (os.exit) runs nothing of what atexit was given.
void bx_cov_save(void) {
    if (cov_path && *cov_path && bx_cov_len > 0) cov_dump();
}

void bx_cov_init(void) {
    if (*bx_cov_into && bx_cov_len > 0) cov_share();
    cov_path = getenv("BINX_COVERAGE");
    if (cov_path && *cov_path && bx_cov_len > 0) atexit(cov_dump);
}

/* `binx test`: which test function this run is for (BINX_TEST), or -1.
   Only the `main` that `binx test` writes asks. */
int bx_in_test;
int64_t bx_test_selected(void) {
    const char *e = getenv("BINX_TEST");
    if (!e || !*e) return -1;
    bx_in_test = 1;
    return strtoll(e, NULL, 10);
}

/* `binx bench`: a clock that only goes forward, in nanoseconds. */
int64_t bx_bench_now_ns(void) {
    struct timespec ts;
    clock_gettime(CLOCK_MONOTONIC, &ts);
    return (int64_t)ts.tv_sec * 1000000000 + ts.tv_nsec;
}

/* `binx bench`: a result the compiler must assume is used, so the work
   that made it can't be skipped. */
volatile int64_t bx_bench_sink;
void bx_bench_keep(int64_t x) { bx_bench_sink = x; }

void bx_fatal(const char *msg) {
    fflush(stdout);
    fprintf(stderr, "panic: %s\n", msg);
    bx_exit_panic();
}
