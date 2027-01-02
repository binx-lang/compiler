// BinX runtime: shared definitions.
#ifndef BX_H
#define BX_H

#include <pthread.h>
#include <stdatomic.h>
#include <stddef.h>
#include <stdint.h>
#include <string.h>

// ---------------------------------------------------------------- the runtime's own coverage
//
// ci/coverage.sh builds the runtime with clang's coverage counters
// (BINX_RUNTIME_COVERAGE=1), to measure which of its lines the tests run.
// The counters are written at exit; _exit skips that, so every _exit
// writes them first. Off in every normal build: these are empty.
#ifdef BX_RUNTIME_COVERAGE
int __llvm_profile_write_file(void);
void __llvm_profile_set_filename(const char *name);
#define bx_cov_flush() ((void)__llvm_profile_write_file())
void bx_cov_file(void); // names this process's own file: at the start, and after a fork
#else
#define bx_cov_flush() ((void)0)
#define bx_cov_file() ((void)0)
#endif

// ---------------------------------------------------------------- locks
//
// A small lock for short critical sections (run queues, channels): 4 bytes,
// so a million channels don't pay for a 40- or 64-byte pthread mutex.
// macOS: the system's os_unfair_lock. Linux: the classic futex lock
// (Drepper, "Futexes Are Tricky"): 0 free, 1 held, 2 held with waiters;
// it spins briefly, then sleeps in the kernel.
// A hint to the processor inside a spin loop.
#if defined(__x86_64__)
#define bx_cpu_relax() __asm__ volatile("pause")
#else
#define bx_cpu_relax() __asm__ volatile("yield")
#endif
// `--sanitize address`: AddressSanitizer marks the redzones around C frames
// as unusable ("poisoned") and clears them when a frame returns. A panic
// leaves C frames without returning, and process stacks are memory that is
// reused, so a stack's marks are cleared when it's given back. Nothing in
// other builds.
#if defined(__SANITIZE_ADDRESS__)
#define BX_ASAN 1
#elif defined(__has_feature)
#if __has_feature(address_sanitizer)
#define BX_ASAN 1
#endif
#endif
#ifdef BX_ASAN
#include <sanitizer/asan_interface.h>
#include <sanitizer/lsan_interface.h>
#include <unistd.h> // _exit
#define bx_asan_unpoison(p, n) __asan_unpoison_memory_region((p), (n))
#else
#define bx_asan_unpoison(p, n) ((void)(p), (void)(n))
#endif

// `--sanitize thread`: ThreadSanitizer wants what two threads touch on purpose
// to be marked on both sides.
#if defined(__SANITIZE_THREAD__)
#define BX_TSAN 1
#elif defined(__has_feature)
#if __has_feature(thread_sanitizer)
#define BX_TSAN 1
#endif
#endif

// The program ends on a panic (status 101). With AddressSanitizer, what
// was live is never freed then, which isn't a leak: the leak check (run
// when the program exits) is only for programs that end normally, so a
// panic leaves without it.
#include <stdio.h>
#include <stdlib.h>
static inline _Noreturn void bx_exit_panic(void) {
#ifdef BX_ASAN
    fflush(NULL);
    _exit(101);
#else
    exit(101);
#endif
}

#if defined(__APPLE__)
#include <os/lock.h>
typedef os_unfair_lock bx_lock_t;
#define BX_LOCK_INIT OS_UNFAIR_LOCK_INIT
static inline void bx_lock(bx_lock_t *l) { os_unfair_lock_lock(l); }
static inline void bx_unlock(bx_lock_t *l) { os_unfair_lock_unlock(l); }
static inline int bx_trylock(bx_lock_t *l) { return os_unfair_lock_trylock(l); }
#elif defined(__linux__)
#include <sys/syscall.h>
// The kernel's futex operations (stable ABI), written here so the runtime
// needs only the C library's headers, not the kernel's.
#ifndef FUTEX_WAIT_PRIVATE
#define FUTEX_WAIT_PRIVATE 128
#define FUTEX_WAKE_PRIVATE 129
#endif
#include <unistd.h>

typedef _Atomic uint32_t bx_lock_t;
#define BX_LOCK_INIT 0
static inline void bx_lock(bx_lock_t *l) {
    uint32_t c = 0;
    if (atomic_compare_exchange_strong_explicit(l, &c, 1, memory_order_acquire, memory_order_relaxed)) return;
    for (int i = 0; i < 100; i++) { // held briefly, usually: spin a little first
        bx_cpu_relax();
        c = 0;
        if (atomic_load_explicit(l, memory_order_relaxed) == 0 &&
            atomic_compare_exchange_weak_explicit(l, &c, 1, memory_order_acquire, memory_order_relaxed))
            return;
    }
    // Mark it contended (2), then sleep until it's handed back.
    while (atomic_exchange_explicit(l, 2, memory_order_acquire) != 0)
        syscall(SYS_futex, l, FUTEX_WAIT_PRIVATE, 2, NULL, NULL, 0);
}
static inline int bx_trylock(bx_lock_t *l) {
    uint32_t c = 0;
    return atomic_compare_exchange_strong_explicit(l, &c, 1, memory_order_acquire, memory_order_relaxed);
}
static inline void bx_unlock(bx_lock_t *l) {
    if (atomic_exchange_explicit(l, 0, memory_order_release) == 2)
        syscall(SYS_futex, l, FUTEX_WAKE_PRIVATE, 1, NULL, NULL, 0);
}
#else
#error "BinX's runtime supports macOS and Linux"
#endif

// ---------------------------------------------------------------- heap values
//
// Every heap value starts with a header { rc, desc }:
//   rc > 0   reference count (only ever touched by the one process that owns it)
//   rc == -1 immortal (string literals in the binary)
//   rc == -2 shared between processes (channels): count kept atomically elsewhere
//
// Layouts (offsets in bytes):
//   String  { rc, desc, len @16, bytes @24 }
//   List    { rc, desc, len @16, cap @24, items @32 }
//   Struct  { rc, desc, fields @16 ... }
//   Box     { rc, desc, value @16 }          (an Int? or Bool? that is present)
//   Decimal { rc, desc, scale @16, coefficient @24 (128 bits) }   (runtime/decimal.c)
//   Map     { rc, desc, len @16, ... }                            (runtime/map.c)
//
// Literals (strings and Decimals in the binary) are immortal and have no
// descriptor (desc NULL): nothing that reads `desc` ever sees them.

enum { K_STR = 0, K_STRUCT = 1, K_LIST = 2, K_BOX = 3, K_CHAN = 4, K_DEC = 5, K_MAP = 6 };

#define RC_IMMORTAL (-1)
#define RC_SHARED (-2)

typedef struct {
    int64_t kind;
    int64_t nfields;  // structs: number of fields
    uint64_t refmask; // structs: bit i = field i is a reference; lists: the item kind
                      // (LIST_VALS, LIST_REFS, or LIST_BYTES: Bools, one byte each)
    uint64_t more[];  // structs with more than 64 fields: the bits of fields 64 and up,
                      // 64 per word, written right after (src/codegen.rs)
} BxDesc;

// In the refmask of the two types that are a connection, whose first field is
// its handle: net.Conn and tls.Conn (conn_bit, src/check.rs).
#define CONN_NET ((uint64_t)1 << 63)
#define CONN_TLS ((uint64_t)1 << 62)
// Another type whose first field is an open handle: fs.File, net.Listener.
#define OPEN_OTHER ((uint64_t)1 << 61)

// A database: sqlite.Conn and sqlite.Statement (sqlite.c, handed_on).
#define OPEN_DB ((uint64_t)1 << 60)

// Is field `i` of a struct with descriptor `d` a reference?
static inline int bx_field_ref(const BxDesc *d, int64_t i) {
    return i < 64 ? (int)(d->refmask >> i & 1) : (int)(d->more[(i - 64) >> 6] >> ((i - 64) & 63) & 1);
}

typedef struct {
    int64_t rc;
    const BxDesc *desc;
} BxHdr;

// How channels and Process handles start (BxChan in sched.c).
//
// Values can't point back at one another, but a channel can hold a message
// that holds the same channel: a loop, which counting alone never frees. So
// a channel whose type allows it (`loops`, known when it's made) also counts
// how many of its references are inside messages: the upper half of `refs`.
// When the last one outside goes, bx_loop_let_go (sched.c) looks for a loop.
// Every other channel only pays for reading `loops`.
typedef struct {
    BxHdr h;
    _Atomic int64_t refs; // all of them, + BX_INSIDE for each one in a message
    int64_t loops;        // never changes
} BxShared;
#define BX_INSIDE ((int64_t)1 << 32)
int bx_loop_let_go(void *o);

typedef struct {
    BxHdr h;
    int64_t len;
    char data[];
} BxStr;

// Are these `n` bytes the same? 8 at a time, here: musl's memcmp (Linux
// programs use it) looks at one byte after the other.
static inline int bx_same(const void *a, const void *b, int64_t n) {
    const char *x = a, *y = b;
    if (x == y) return 1;
    uint64_t p, q;
    if (n >= 8) {
        for (int64_t i = 0; i < n - 8; i += 8) {
            memcpy(&p, x + i, 8);
            memcpy(&q, y + i, 8);
            if (p != q) return 0;
        }
        memcpy(&p, x + n - 8, 8); // the last 8, some of them seen before
        memcpy(&q, y + n - 8, 8);
        return p == q;
    }
    if (n >= 4) {
        uint32_t s, t, u, v;
        memcpy(&s, x, 4);
        memcpy(&t, y, 4);
        memcpy(&u, x + n - 4, 4);
        memcpy(&v, y + n - 4, 4);
        return ((s ^ t) | (u ^ v)) == 0;
    }
    for (int64_t i = 0; i < n; i++)
        if (x[i] != y[i]) return 0;
    return 1;
}

typedef struct {
    BxHdr h;
    int64_t len;
    int64_t cap;
    void **items; // a LIST_BYTES list stores one byte per item here
} BxList;

enum { LIST_VALS = 0, LIST_REFS = 1, LIST_BYTES = 2 };
static inline size_t bx_item_size(const BxList *l) { return l->h.desc->refmask == LIST_BYTES ? 1 : 8; }
static inline int64_t bx_list_get(const BxList *l, int64_t i) {
    return l->h.desc->refmask == LIST_BYTES ? ((const uint8_t *)l->items)[i] : (int64_t)l->items[i];
}

typedef struct {
    BxHdr h;
    void *f[];
} BxStruct;

typedef struct {
    BxHdr h;
    int64_t v;
} BxBox;

void *bx_alloc(size_t size);
void bx_free(void *p);
void *bx_realloc(void *p, size_t size);
void *bx_retain(void *o);
void *bx_list_filled(int64_t n, int64_t v, int64_t kind);
void bx_release(void *o);
void *bx_box(int64_t v);
// The compressor behind gzip.compress (runtime/deflate.c). The caller
// frees what it gives.
unsigned char *bx_deflate(const unsigned char *src, size_t n, int level, size_t before, size_t after, size_t *len);
// src[from..to] of a longer deflate, which goes on unless `last`: copies may
// come from the 32 KB before `from`.
unsigned char *bx_deflate_part(const unsigned char *src, size_t from, size_t to, int level, int last, size_t *len);

// Floats (runtime/float.c).
int bx_fmt_float(char *out, double x);
int64_t bx_find(const char *text, int64_t n, const char *word, int64_t m); // find.c: where, or -1
int64_t bx_find_last(const char *text, int64_t n, const char *word, int64_t m);
typedef struct {
    const uint8_t *data;
    int64_t len;
} BxFindWord;
int64_t bx_find_any(const char *text, int64_t n, const BxFindWord *words, int64_t count, int64_t at, int any_case);
int bx_float_syntax(const char *p, int64_t n);
int bx_float_parse(const char *p, int64_t n, double *out);
void *bx_struct_new(const BxDesc *desc);
void *bx_take_ok(void *o, int64_t is_ref);
// Maps (runtime/map.c).
void *bx_map_new(int64_t kind);
void bx_map_put(void *m, int64_t key, int64_t val);
// Values being freed: those still to free, linked through their counts, and
// how many more to free before letting others run (bx_drop_all).
typedef struct {
    BxHdr *list;
    int64_t left;
} BxDying;
int bx_map_drop(void *m, int depth, BxDying *later);
void bx_free_some(BxDying *d);
int bx_free_later(BxHdr *list);
extern const int64_t bx_opt_free_at_once;
extern const int64_t bx_opt_restarts; // the program can call process.restart
struct BxLater;
void *bx_map_copy(const void *m);
void *bx_map_copy_deep(const void *m, int depth, struct BxLater *later);
int bx_map_next(const void *m, int64_t *pos, int64_t *key, int64_t *val);
// Decimals (runtime/decimal.c).
void *bx_dec_copy(const void *d);
int bx_dec_fmt(char *out, const void *d);         // needs 48 bytes
void *bx_dec_parse(const char *p, int64_t n);    // NULL if it doesn't fit
void *bx_deep_copy(void *o);
void *bx_deep_copy_inside(void *o, int64_t *links);
void bx_chan_free(void *o, int depth, BxDying *later);
void *bx_chan_new(void);
// Shared tables (runtime/table.c): each hangs on a channel.
void **bx_chan_table(void *chan);
void bx_table_free(void *table);
void bx_sim_yield(void); // seeded runs: another process may run now
int64_t bx_time_now_ms(void);
int bx_holds_open(void *v); // a connection or an open file, anywhere in it?
uint64_t bx_hash_key(int refs, int64_t key);
int bx_same_key(int refs, int64_t a, int64_t b);
// `--sanitize owner`: whose is this value? (runtime.c, "owners"). Nothing in
// a normal build.
#ifdef BX_OWNER
uint32_t bx_own_enter(uint64_t serial);
void bx_own_leave(uint32_t before);
void bx_own(void *o);
void bx_own_give(void *o);
#else
static inline uint32_t bx_own_enter(uint64_t serial) { return (void)serial, 0; }
static inline void bx_own_leave(uint32_t before) { (void)before; }
static inline void bx_own(void *o) { (void)o; }
static inline void bx_own_give(void *o) { (void)o; }
#endif
// Freeing and copying what a value holds (runtime.c, NEST).
void bx_drop_all(void *o);
void bx_release_in(void *o, int depth, BxDying *later);
void bx_copy_in(void **at, int depth, struct BxLater *later);
// A panic stops the running process (and releases what it held); the rest
// of the program goes on. In main, or outside any process, it ends the
// program with status 101, as does bx_fatal (for failures of the system
// itself, such as running out of memory).
void bx_panic_msg(const char *msg);
void bx_cov_init(void);
_Noreturn void bx_fatal(const char *msg);
void bx_io_restore(void); // io.c: the terminal as it was, before the program ends
void bx_out(int to, const char *p, size_t n); // runtime.c: to the output, or the error output
extern _Atomic int bx_out_lost; // some of it was lost: the program doesn't end with 0
_Noreturn void bx_crash(const char *msg, size_t len, const BxStr *where);
// Whose words bx_crash's `msg` are, for binx top, which shows no data: the
// runtime's, with values in them; text written in the program; or text the
// program made while it ran.
enum { WORDS_RUNTIME, WORDS_WRITTEN, WORDS_MADE };
extern _Thread_local int bx_crash_words;
// Strings the coming bx_crash owns: released once it has used them.
void bx_crash_own(void *a, void *b);
BxStr *bx_str_alloc(int64_t len);                 // uninitialised bytes, rc 1
BxStr *bx_str_from(const char *p, int64_t n);
int bx_date_iso(char *out, int64_t ns, int64_t off); // at most 40 characters: how many
void *bx_list_new(int64_t refs, int64_t n);
int64_t bx_fd_register(int64_t fd);
void bx_fd_outside(int64_t fd, const char *name, int64_t port);
void bx_fd_register_for_all(int64_t fd);
int64_t bx_fd_wait(int64_t fd, int64_t dir);
void bx_fd_forget(int64_t fd);
void bx_fd_kick(int64_t fd);
void bx_fd_more(int64_t fd);
int64_t bx_io_waiting(void);
int64_t bx_fd_before_read(int64_t fd);
int bx_fd_late(int64_t fd);
int bx_fd_given_up(int64_t fd);
void bx_fd_moved(int64_t fd);
void bx_fd_took(int64_t fd, int64_t n);
int64_t bx_machine_memory(void);                 // doors.c
extern void (*_Atomic bx_on_crash)(uint64_t serial, int well); // sched.c
extern void (*bx_db_handed_on)(BxStruct *s);                  // sched.c
int bx_act_may(void);                            // acts.c
int64_t bx_http_most(int64_t what, int64_t set); // sched.c
void bx_fd_took_all(int64_t fd);
void bx_fd_greets(int64_t fd, int over);
// The environment (fs.c): held while reading or changing it, since setting a
// variable moves or overwrites what getenv and environ point to.
extern bx_lock_t bx_env_lock;
char *bx_env_copy(const char *name); // its value (the caller frees it), or NULL
void bx_fd_own(int64_t fd);
void bx_fd_pin(int64_t h, int64_t noted);
void bx_http_busy_lost(void); // signal.c
int64_t bx_fd_opened(int64_t h);
int bx_fd_forgotten(int64_t fd, uint64_t p);
// Set in the owner of a new connection until a process reads or writes it.
#define OWNER_UNUSED ((uint64_t)1 << 63)
uint64_t bx_proc_now_serial(void);
void bx_fd_after_read(int64_t fd, int64_t drained);
int bx_fmt_int(char out[24], int64_t v); // decimal digits, returns the length
int64_t bx_list_push(BxList *l, void *item, int64_t refs);

// ---------------------------------------------------------------- processes

// Saved registers of a suspended process or scheduler. Offsets are used by switch.s.
typedef struct {
    uint64_t x[10]; // x19..x28   @0
    uint64_t fp;    // x29        @80
    uint64_t lr;    // x30        @88
    uint64_t sp;    //            @96
    uint64_t d[8];  // d8..d15    @104
} BxCtx;

// ST_CHAN_WAIT: parked on a channel (so process.stop may wake it early).
enum { ST_RUNNING = 0, ST_WAITING = 1, ST_NOTIFIED = 2, ST_CHAN_WAIT = 3 };

// A process. Kept small: a million of them should cost little memory.
// It is only ever switched out by its own call to bx_park/bx_yield/finish,
// so only sp, x29 and x30 are kept here; its callee-saved x19..x26 go on its
// own stack (see switch.s). C code never runs on a process stack.
typedef struct BxProc {
    uint64_t fp, lr, sp; // @0 @8 @16  saved when it is switched out
    _Atomic uint8_t state; // ST_...
    uint8_t is_main : 1;
    // The last time it gave others something to do (a message, a new
    // process), it ran on for a while: next time they get a worker at once
    // (see push in sched.c).
    uint8_t runs_on : 1;
    // The function's result, on exit: 0, nothing to do; 1, a reference to
    // release; 2, one that may be a failure (then the process crashed).
    uint8_t ret_ref : 6;
    // It answers a request that http.serve counts (bx_http_busy).
    uint8_t http_busy : 1;
    // It opened a database, or began a transaction (sqlite.c): bx_on_crash is for its end
    // too.
    uint8_t undoes : 1;
    // It writes on a WebSocket or a streamed answer: see bx_ws_ended.
    uint8_t writes_ws : 1;
    // Why its last read from a connection gave nothing: 1 when the
    // connection broke, 0 when the other side ended it (bx_io_broken).
    uint8_t io_broken : 1;
    uint8_t io_wait; // the last runtime call asked this process to wait
    uint8_t chan_wait; // it's in a channel's waiters (bx_chan_recv): parks as ST_CHAN_WAIT
    uint8_t waiting_on; // what it parked for, for binx top: 1 time.sleep, 2 a socket
    uint8_t prio;       // PRIO_NORMAL (0), PRIO_HIGH or PRIO_LOW: process.set_priority
    // It's in a channel's list of senders waiting for room (in_swait) or of
    // receivers waiting for a message (in_rwait, below). Taking itself out of
    // the list scans it, so it's done only then: with a million processes
    // waiting on one channel, scanning on every wait was quadratic. in_swait
    // is SWAIT_WOKEN once it was woken to send, until it has sent.
    uint8_t in_swait;
    char *stack_lo, *stack_hi; // @32 @40
    struct BxProc *next;
    // While the process runs a compute function (LLVM code, see
    // src/llvm.rs): the top of the compute stack it runs on. Else NULL.
    char *cstack; // @56
    // Lists created by compute functions that haven't returned yet: a crash
    // releases them (bx_cref_* in sched.c). Also holds the Process handle of
    // `let p = spawn f()`. NULL until first used.
    struct BxCRefs *crefs;
    // Bytes of memory it holds: what it allocated minus what it freed,
    // added up at the end of each turn (bx_turn_end in runtime.c).
    int64_t mem;
    // Unique for the program's life. What a process owns (a socket, a file)
    // records this, never the process's address: a finished process's memory
    // is reused for a new one, which must not inherit what the old one used.
    //
    // Its lowest BX_SERIAL_BITS bits count (at a million new processes a second,
    // 25 days until a number comes again, and by then nothing refers to the
    // old one). Above them is the function it started in, for binx top.
    uint64_t serial;
    uint32_t swait_no; // its place among a channel's waiting senders: the lowest goes first
    // Whose it is, if it starts in the standard library (acts.c).
    uint16_t owner;
    uint8_t in_rwait;
    // How many connections and files it opened that are still open and its
    // alone (bx_fd_opened): what it forgot is closed when it ends. 255: many.
    uint8_t opened;
} BxProc;
// Every process has one, so a million processes pay for each byte. macOS gives
// memory in steps of 16 or 32 bytes: 136 bytes took 160. What only binx top
// or seeded runs need goes in BxProcMore (sched.c).
_Static_assert(sizeof(BxProc) <= 96, "a process's record grew: does it belong in BxProcMore?");
enum { BX_SERIAL_BITS = 41 };
#define BX_SERIAL_COUNT (((uint64_t)1 << BX_SERIAL_BITS) - 1)
void *bx_alloc_proc(void); // a record, freed with bx_free
void bx_each_proc(void (*f)(BxProc *p, void *with), void *with);
int bx_is_small(const void *p); // memory that is never given back to the system

// What a program does outside itself (acts.c), in the order of KINDS in
// src/behaviour.rs.
enum { ACT_CONNECT, ACT_LISTEN, ACT_READ, ACT_WRITE, ACT_ENV, ACT_RUN };
extern int bx_acts_on;
void bx_acts_init(void);
int bx_act(int kind, const char *value); // 0: refused, and bx_act_why says why
int bx_act_itself(int kind, const char *path); // a link at its end isn't followed
int bx_act_connect(const char *host, int64_t port);
int bx_act_listen(int64_t port);
const char *bx_act_why(void);
void bx_acting(int64_t *owner, int64_t *through); // sched.c
void bx_frames_check(void);

// Priorities (process.set_priority). Normal is 0, what a new process has.
enum { PRIO_NORMAL = 0, PRIO_HIGH = 1, PRIO_LOW = 2 };

// Why the running process's last file or system call failed (a BxStr), or
// NULL; bx_err_put replaces it (releasing the old one).
void *bx_err_get(BxProc *p);
void bx_err_put(BxProc *p, void *s);
// The same with words, which may have been cut anywhere: they become text.
void bx_err_say(BxProc *p, const char *why, int64_t n);
void bx_err_kind_put(BxProc *p, int64_t kind);
int64_t bx_err_kind(const BxProc *p);
int bx_utf8_valid(const unsigned char *p, int64_t n); // runtime.c
BxStr *bx_text_from(const char *p, int64_t n); // url.c: what isn't text becomes U+FFFD

// Memory per process (runtime.c). A worker thread counts the bytes it
// allocates and frees; each turn's difference goes to the process that ran.
// binx profile (profile.c): sampling starts when BINX_PROFILE is set.
extern int bx_prof_on;
void bx_profile_init(void);
void bx_profile_thread(void);
void bx_profile_alloc(int64_t bytes);
// A stack for signal handlers, for this thread (profile.c).
void bx_alt_stack(void);

// Around a network system call. macOS lets one core at a time do most of that
// work, so another worker doesn't make it go faster: its time doesn't count
// when deciding whether to wake one. Linux does it on every core.
#if defined(__APPLE__)
uint64_t bx_sys_began(void);
void bx_sys_ended(uint64_t began);
#else
static inline uint64_t bx_sys_began(void) { return 0; }
static inline void bx_sys_ended(uint64_t began) { (void)began; }
#endif

void bx_turn_begin(int64_t budget); // budget: bytes it may grow by, or INT64_MAX
int64_t bx_turn_end(void);          // bytes the turn added (may be negative)
int64_t bx_block_bytes(void *p);
void *bx_give(void *o, int depth, int64_t *size);
void bx_map_give(void *o, int depth, int64_t *size);
int64_t bx_turn_used(void);         // so far in this turn
void bx_turn_move(int64_t n);       // n bytes stop counting for this turn (a message sent)
void bx_turn_take(int64_t n);       // n bytes begin to (one received), and may be too many
void bx_cov_save(void);             // what `binx test --coverage` counted, to its file

// One per OS thread running processes. Compiled code keeps a pointer to the
// current worker in x28 and reads the first fields at fixed offsets.
// Times from 128 ns to more than a quarter of an hour: eight steps for each
// doubling, so one is right to an eighth.
enum { BX_ANSWER_TIMES = 33 * 8 };

typedef struct BxWorker {
    int64_t limit;       // @0   lowest allowed sp of the running process (all
                         //      ones: "yield soon", set by the monitor thread)
    _Atomic int64_t preempt; // @8 the running process has had its turn
    int64_t sys_sp;      // @16  stack for C calls made by the running process
    int64_t action;      // @24  why the process switched back (park/yield/finish)
    BxProc *current;     // @32
    int64_t scratch[12]; // @40  used by bx_morestack and bx_proc_finish;
                         //      scratch[11] (@128): bx_morestack must yield
    BxCtx sched;         // @136 the scheduler loop's registers
    char *cstack_spare;  // @304 a free compute stack kept for this worker
    int64_t xregs[16];   // @312 x86-64 only: the ARM registers compiled code
                         //      keeps in memory (src/x86.rs, switch_x86_64.s)
    void *changed;       // @440 the `self` that a `var fn` with an answer changed,
                         //      until whoever called puts it back (no switch between)
    int id;
    int kq;                  // this worker's own kqueue/epoll: only its wake-up event
    int wakefd;              // Linux: the eventfd that wakes it (kqueue has a user event)
    // What other workers write (pushing, stealing, waking) has a cache line
    // of its own, away from what this worker writes on every switch.
    _Alignas(128) bx_lock_t lock;
    BxProc *head, *tail; // run queue of normal-priority processes
    BxProc *hi_head, *hi_tail; // high priority: always run first
    BxProc *lo_head, *lo_tail; // low priority: when no other waits, or every LOW_EVERY turns
    int64_t qlen;        // all three queues' length (under `lock`)
    uint32_t lo_wait;    // normal processes run since a low one last did
    _Atomic int sleeping;    // blocked waiting for events; wake it through its queue
    _Alignas(128) _Atomic int64_t n_active; // per-worker parts of the deadlock-detection counts
    _Atomic int64_t n_io;
    // process.stats(): processes this worker started, and ended (of which
    // crashed, and stopped). Each worker counts its own: nothing shared.
    _Atomic int64_t n_started, n_ended, n_crashed, n_stopped;
    // The answers that web servers made on it, by how long they took (sched.c).
    _Atomic uint32_t answers[BX_ANSWER_TIMES];
    _Atomic uint64_t turns;  // processes run so far (the monitor watches it)
    _Atomic int64_t holds;   // the socket a system call of its uses now, plus 1 (bx_fd_hold)
    // binx top: the live processes started on this worker (only when the
    // program is built with it), and how many it has started (numbers them).
    _Alignas(128) bx_lock_t top_lock;
    BxProc *top_all;
    int64_t top_started;
    // The running process's priority, for other workers deciding whether
    // to interrupt it (a process of another worker may end and be freed at
    // any moment, so they never read it through `current`).
    pthread_t thread;
    _Atomic int on_time;       // the system was asked to run this thread at once
    uint32_t given;            // the lookout's last pass that gave it a process (still_waiting)
    int64_t current_prio;
    _Atomic(void *) kept; // the WebSocket whose answers this turn keeps (websocket.c)
    // When the running process first gave others something to do this turn
    // (0: it hasn't), and when a worker was last woken for it.
    uint64_t gave_at, helped_at;
    uint64_t turn_at;     // when this turn began
    int64_t turn_len;     // how long its turns take lately, in ticks (other workers read it)
    uint64_t in_line;     // how much of this turn it waited for a channel's lock
    int64_t line_len;     // and lately, on average
    uint64_t in_system;   // how much of this turn went to the network's system calls (macOS)
    struct BxCores *cores; // whose cores the running process counts in (process.share_cores)
    int in_turn; // a process runs (not the scheduler itself)
    int ending;  // it's taking apart the process that just ended
} __attribute__((aligned(128))) BxWorker; // own cache lines: no false sharing

_Static_assert(offsetof(BxWorker, current) == 32, "switch.s offsets");
_Static_assert(offsetof(BxWorker, scratch) == 40, "switch.s offsets");
_Static_assert(offsetof(BxWorker, sched) == 136, "switch.s offsets");
_Static_assert(offsetof(BxProc, sp) == 16, "switch.s offsets");
_Static_assert(offsetof(BxProc, stack_lo) == 32, "switch.s offsets");
_Static_assert(offsetof(BxProc, cstack) == 56, "switch.s offsets");
_Static_assert(offsetof(BxWorker, cstack_spare) == 304, "switch.s offsets");
_Static_assert(offsetof(BxWorker, xregs) == 312, "switch_x86_64.s offsets");

// Compute stacks: fixed, never moved (LLVM code keeps pointers into its
// stack). Address space is reserved; memory is used only where touched.
#define CSTACK_SIZE ((size_t)16 << 20)
#define CSTACK_MARGIN ((size_t)64 << 10) // below the limit: guard page + room for a panic

extern _Thread_local BxWorker *bx_tls_worker;
void bx_ws_send_kept(BxWorker *w); // websocket.c
static inline void bx_ws_let_go(BxWorker *w) {
    if (atomic_load_explicit(&w->kept, memory_order_relaxed)) bx_ws_send_kept(w);
}
BxProc *bx_current(void);
int bx_proc_is(const BxProc *p, uint64_t serial);
int bx_stop_asked(void);
// What a crashed or stopped process held, released by the module that made
// it: set by fs.c and tls.c when first used, so programs that never use
// them don't link them in.
extern void (*bx_fs_cleanup)(uint64_t serial);
void bx_ws_ended(const struct BxProc *p); // websocket.c
extern void (*bx_tls_cleanup)(uint64_t serial);
int bx_fd_claim(int64_t fd, uint64_t p);
int64_t bx_net_keep(int64_t h);
// Handles for sockets and files (sched.c): what BinX code holds instead of
// a descriptor's number.
int64_t bx_fd_handle(int64_t fd);
int64_t bx_fd_of(int64_t h);
int64_t bx_fd_hold(int64_t h);
void bx_fd_let(void);
void bx_fd_unused(int64_t fd);
int64_t bx_fd_take(int64_t h);
void bx_fd_retire(int64_t fd);
// The running process's serial (BxProc.serial), 0 outside any process.
uint64_t bx_proc_now_serial(void);
void bx_wake(BxProc *p);
void bx_io_register(int fd, int dir); // dir 0 = read, 1 = write
void bx_timer_register(int64_t ms);

#endif
