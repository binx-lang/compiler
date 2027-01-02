// The `sqlite` module: SQLite (runtime/sqlite, unchanged), behind handles.
// Linked, with SQLite, only into programs that use it.
//
// Connections and statements are handles with a generation, like sockets:
// a stale or made-up one fails with SQLITE_MISUSE instead of touching
// freed memory. `refs` counts the handle and every call under way, so a
// close from one process while another is inside a call frees nothing
// until that call ends. SQLite is built serialized (SQLITE_THREADSAFE=1):
// calls on one connection from several threads take its mutex. What a call
// has to say, also why it failed, it reads before it lets the mutex go: a
// moment later it's about somebody else's statement.
//
// A connection keeps the statements it ran last (`kept`), so running the
// same SQL again doesn't prepare it again; and the rows of a statement come
// out in blocks, many values in one call (bx_sqlite_fetch).

#include "bx.h"

#include <errno.h>
#include <pthread.h>
#include <stdatomic.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>
#include <unistd.h>

#define SQLITE_ENABLE_PREUPDATE_HOOK // (it says how deep in triggers a row is added)
#include "sqlite3.h"

// Bytes that grow, in a small place of the caller's own to begin with.
typedef struct Pile {
    char *data;
    int64_t len, cap;
    char *own;
} Pile;

// A statement a connection keeps, ready to run.
typedef struct Kept {
    sqlite3_stmt *stmt;
    char *sql;
    int64_t len;
    int more;
    int64_t used; // the connection's `runs` when it was last used
} Kept;

// A process that waits for a half-read statement's end (see half_read).
typedef struct Waiter {
    uint64_t who;  // 1 more than its serial
    int64_t since; // the connection's `reads` when it came
    int64_t seen;  // when it last asked, in ms
} Waiter;
enum { WAITERS = 64 };

typedef struct Obj {
    int kind; // 1 a connection, 2 a statement
    sqlite3 *db;
    sqlite3_stmt *stmt;
    struct Obj *owner; // a statement's connection (it holds a reference)
    _Atomic int64_t refs;
    // When to stop, in ms on the monotonic clock, 0 for never: a statement's own, and
    // a connection's, under its mutex, that of the call it's in now.
    _Atomic int64_t deadline;
    _Atomic int timed_out;
    int inserted; // a connection's, under its mutex: the statement added a row
    int depth;    // and how deep in triggers the last row is that's being added
    int asked; // a connection's, under its mutex: SQLite would have waited for a lock
    int more; // a statement's: the SQL it was made from goes on with another one
    int64_t total; // a statement's: the connection's total changes when it began
    // A statement's: the process that is running it now, and the one that
    // made it to run it once (0: nobody). They may crash, or be stopped.
    _Atomic uint64_t claimed, once;
    // Who made it (0: it doesn't end with a process) and who used it last, as serials;
    // and whether others were given it. Under slot_lock (see belongs_to).
    uint64_t opener, user;
    int handed;
    // A statement's: the handle of the connection that it was made with, and whether it
    // stays after a run (db.prepare). A connection's: how many of these it has.
    int64_t from;
    int stays;
    _Atomic int64_t prepared;
    char *sql;               // a statement's own SQL, when it can be kept
    int64_t sql_len;
    Kept *kept; // a connection's, under its mutex: `kept_count` of `keep`
    int64_t kept_count, keep, runs;
    // A connection's, changed under its mutex: whose transaction is open (1 more than
    // that process's serial, 0 for none), and its number. A statement's: the number of
    // the transaction that it was made in.
    _Atomic uint64_t inside;
    _Atomic int64_t tx;
    // A connection's, under its mutex: the last transaction that was undone. And who may
    // not begin one until when, since others waited for the end of its last one (see yields).
    int64_t undone;
    int refused; // 1 another transaction, 2 a statement without one
    uint64_t again;
    int64_t again_from;
    // A connection's, under its mutex: the statement whose rows are half read, by whom (1
    // more than its serial), how many such there were, and who waits for its end.
    struct Obj *half;
    _Atomic uint64_t reading;
    int64_t reads;
    Waiter *waiters;
    int nwaiters;
    _Atomic int entering; // threads that wait for the mutex (see take)
} Obj;

static _Atomic int64_t transactions; // open now, on all the connections
static _Atomic int64_t owned;        // connections and statements that have an `opener`

static bx_lock_t slot_lock = BX_LOCK_INIT;
static Obj **slot_ptr;
static uint32_t *slot_gen;
static int64_t slot_count, slot_cap;
static int64_t *free_slots;
static int64_t free_count;

static int64_t slot_add(Obj *o) {
    bx_lock(&slot_lock);
    int64_t i;
    if (free_count > 0) {
        i = free_slots[--free_count];
    } else {
        if (slot_count == slot_cap) {
            slot_cap = slot_cap ? slot_cap * 2 : 64;
            slot_ptr = realloc(slot_ptr, (size_t)slot_cap * sizeof *slot_ptr);
            slot_gen = realloc(slot_gen, (size_t)slot_cap * sizeof *slot_gen);
            free_slots = realloc(free_slots, (size_t)slot_cap * sizeof *free_slots);
            if (!slot_ptr || !slot_gen || !free_slots) bx_fatal("out of memory");
        }
        i = slot_count++;
        slot_gen[i] = 0;
    }
    slot_ptr[i] = o;
    int64_t h = ((int64_t)slot_gen[i] << 32) | (i + 1);
    bx_unlock(&slot_lock);
    return h;
}

// Under slot_lock: it doesn't end with the process that made it any more.
static void nobodys(Obj *o) {
    if (o->opener) atomic_fetch_sub(&owned, 1);
    o->opener = 0;
}

// Under slot_lock: takes the handle in place `i` away.
static void slot_take(int64_t i) {
    nobodys(slot_ptr[i]);
    if (slot_ptr[i]->stays) atomic_fetch_sub(&slot_ptr[i]->owner->prepared, 1);
    slot_ptr[i] = NULL;
    slot_gen[i]++;
    free_slots[free_count++] = i;
}

// Under the connection's mutex: nobody reads there any more, if it was `s` that was half
// read.
static void let_in(Obj *o, const Obj *s) {
    if (o->half != s) return;
    o->half = NULL;
    o->reading = 0;
    o->reads++;
}

// Finalizes the statements a connection keeps past its first `most`.
static void forget_statements(Obj *o, int64_t most) {
    while (o->kept_count > most) {
        Kept *k = &o->kept[--o->kept_count];
        sqlite3_finalize(k->stmt);
        free(k->sql);
    }
    if (most == 0) {
        free(o->kept);
        o->kept = NULL;
    }
}

// Takes the connection's mutex.
static void take(Obj *o) {
    sqlite3_mutex *m = sqlite3_db_mutex(o->db);
    if (sqlite3_mutex_try(m) == SQLITE_OK) return;
    atomic_fetch_add(&o->entering, 1);
    sqlite3_mutex_enter(m);
    atomic_fetch_sub(&o->entering, 1);
}

static void leave(Obj *o) { sqlite3_mutex_leave(sqlite3_db_mutex(o->db)); }

// Before the next block of rows: lets those go first who wait for the mutex already. They
// only look, and then wait parked (half_read). Who lets a lock go and takes it again at
// once nearly always gets it, and their threads stood still until the last block.
static void let_look(Obj *o) {
    for (int i = 0; i < 50 && atomic_load(&o->entering); i++) usleep(20);
}

// Leaves a statement nobody uses any more with its connection, in the place
// of the one unused for longest when there's no room. 0: it isn't kept.
static int keep_statement(Obj *s) {
    Obj *o = s->owner;
    if (!s->sql) return 0;
    take(o);
    if (o->keep == 0) {
        leave(o);
        return 0;
    }
    if (!o->kept) {
        o->kept = malloc((size_t)o->keep * sizeof *o->kept);
        if (!o->kept) bx_fatal("out of memory");
    }
    // One that wasn't read to its end would hold its locks.
    sqlite3_reset(s->stmt);
    sqlite3_clear_bindings(s->stmt);
    let_in(o, s);
    int64_t at = o->kept_count;
    if (at < o->keep) {
        o->kept_count++;
    } else {
        at = 0;
        for (int64_t i = 1; i < o->kept_count; i++) {
            if (o->kept[i].used < o->kept[at].used) at = i;
        }
        sqlite3_finalize(o->kept[at].stmt);
        free(o->kept[at].sql);
    }
    o->kept[at] = (Kept){s->stmt, s->sql, s->sql_len, s->more, ++o->runs};
    leave(o);
    return 1;
}

static void obj_put(Obj *o) {
    if (--o->refs > 0) return;
    if (o->kind == 2) {
        if (!keep_statement(o)) {
            take(o->owner);
            sqlite3_finalize(o->stmt);
            let_in(o->owner, o);
            leave(o->owner);
            free(o->sql);
        }
        obj_put(o->owner);
    } else {
        forget_statements(o, 0);
        free(o->waiters);
        if (o->inside) atomic_fetch_sub(&transactions, 1);
        sqlite3_close_v2(o->db);
    }
    free(o);
}

// The object behind `h` of `kind`, with a reference for the caller (give it
// back with obj_put), or NULL. TAKE also takes the handle away; with LOOK, the process
// doesn't count as using it.
enum { USE, TAKE, LOOK };
static Obj *obj_get(int64_t h, int kind, int how) {
    int64_t i = (h & 0xffffffff) - 1;
    uint32_t gen = (uint32_t)((uint64_t)h >> 32);
    Obj *o = NULL;
    bx_lock(&slot_lock);
    if (h > 0 && i >= 0 && i < slot_count && slot_ptr[i] && slot_gen[i] == gen && slot_ptr[i]->kind == kind) {
        o = slot_ptr[i];
        o->refs++;
        if (how != LOOK) o->user = bx_proc_now_serial();
        if (how == TAKE) slot_take(i);
    }
    bx_unlock(&slot_lock);
    return o;
}

static int64_t now_ms(void) {
    struct timespec t;
    clock_gettime(CLOCK_MONOTONIC, &t);
    return (int64_t)t.tv_sec * 1000 + t.tv_nsec / 1000000;
}

// Called by SQLite every 1000 steps of a statement: nonzero stops it
// (SQLITE_INTERRUPT) once the connection's time limit has passed, or when the process that
// runs it was asked to stop: it kept its connection of a pool until the query's own end.
static int past_deadline(void *arg) {
    Obj *o = arg;
    int64_t d = o->deadline;
    if (d > 0 && now_ms() > d) {
        o->timed_out = 1;
        return 1;
    }
    return bx_stop_asked();
}

static BxStr *text_of(const char *s) {
    if (!s) return bx_str_from("", 0);
    return bx_str_from(s, (int64_t)strlen(s));
}

static char *c_string(const BxStr *s) {
    char *p = malloc((size_t)s->len + 1);
    if (!p) bx_fatal("out of memory");
    memcpy(p, s->data, (size_t)s->len);
    p[s->len] = 0;
    return p;
}

// Under the connection's mutex, after a call on it failed: why, kept in the process
// (bx_sqlite_why gives it).
static void keep_why(Obj *o) {
    const char *why = sqlite3_errmsg(o->db);
    bx_err_say(bx_current(), why, (int64_t)strlen(why));
}

// Why this process's last call failed, which gave `code`.
void *bx_sqlite_why(int64_t code) {
    BxProc *p = bx_current();
    BxStr *s = bx_err_get(p);
    if (!s) return text_of(sqlite3_errstr((int)code));
    bx_retain(s);
    bx_err_put(p, NULL);
    return s;
}

/*
  Waiting for a lock that another connection holds.

  SQLite would sleep here, on the worker's thread. With as many processes
  waiting as there are workers nothing else ran, not even the one that had
  the lock. So it never waits: what it was doing ends with SQLITE_BUSY, and
  the process waits in BinX (std/sqlite.bx, `busy`) and tries again.

  SQLite calls this only when waiting can help. For two transactions that
  wait for each other it doesn't, and that SQLITE_BUSY goes to the program.
*/
static int would_wait(void *arg, int times) {
    (void)times;
    ((Obj *)arg)->asked = 1;
    return 0;
}

// Added to a result code: nothing was done, and the lock may come free.
#define WAIT ((int64_t)1 << 30)

// Before something that may need a lock: is there no transaction open?
static int before_lock(Obj *o) {
    o->asked = 0;
    return sqlite3_get_autocommit(o->db);
}

// After it gave `rc`: WAIT when it can be tried again as it was. (Not when
// SQLite undid the whole transaction it was in.)
static int64_t wait_or_not(Obj *o, int rc, int alone) {
    return (rc & 255) == SQLITE_BUSY && o->asked && (alone || !sqlite3_get_autocommit(o->db)) ? WAIT : 0;
}

/*
  Whose transaction it is.

  Several processes may share one connection, and SQLite has one transaction for all
  of it: an insert of one process went into the transaction of another, and was undone
  with it, though it had been told "saved". So an open transaction belongs to the
  process that began it, and to who has its number (the `tx` that `transaction` gives).
  The others wait for its end, as they do for a lock.
*/
// Added to a result code, with WAIT: another process has a transaction open here.
#define OTHERS ((int64_t)1 << 29)
// The transaction that the statement is a part of is over: SQLite undid it, as it does
// when a statement is stopped halfway. Alone, the statement would be saved by itself.
#define GONE ((int64_t)1 << 28)
// It was stopped by its time limit.
#define LATE ((int64_t)1 << 27)
// With GONE: it was undone, and didn't end with a commit.
#define UNDONE ((int64_t)1 << 26)
// With WAIT: only a moment, for those who waited (see yields).
#define AFTER_YOU ((int64_t)1 << 25)
// With WAIT: another process has read only a part of its rows here.
#define HALF_READ ((int64_t)1 << 24)

static void process_gone(uint64_t serial, int well);

// Where the next statement of `sql` begins: after the spaces, comments and semicolons,
// which SQLite skips too.
static const char *statement_in(const char *sql) {
    for (;;) {
        if (*sql == ' ' || *sql == ';' || (*sql >= 9 && *sql <= 13)) {
            sql++;
        } else if (!strncmp(sql, "\xEF\xBB\xBF", 3)) {
            sql += 3;
        } else if (sql[0] == '-' && sql[1] == '-') {
            while (*sql && *sql != '\n') sql++;
        } else if (sql[0] == '/' && sql[1] == '*' && sql[2]) {
            const char *end = strstr(sql + 2, "*/");
            sql = end ? end + 2 : sql + strlen(sql);
        } else {
            return sql;
        }
    }
}

// Whether `sql` begins with the word `word`.
static int first_word(const char *sql, const char *word) {
    size_t n = strlen(word);
    sql = statement_in(sql);
    return !sqlite3_strnicmp(sql, word, (int)n) && !((sql[n] | 32) >= 'a' && (sql[n] | 32) <= 'z');
}

#define ANYBODY UINT64_MAX

// Under the connection's mutex, before the statement `sql` (NULL: none that begins a
// transaction) of the transaction `tx` (0: of none).
static int64_t not_now(Obj *o, int64_t tx, const char *sql) {
    if (tx) return tx == o->tx ? 0 : GONE | (tx == o->undone ? UNDONE : 0) | SQLITE_ABORT;
    if (!o->inside || o->inside == bx_proc_now_serial() + 1) return 0;
    o->refused |= sql && first_word(sql, "begin") ? 1 : 2;
    return WAIT | OTHERS | SQLITE_BUSY;
}

/*
  Whose turn it is, while rows are half read.

  The rows of a statement come in blocks, and between two of them the mutex is free. To
  SQLite the statement is still running then, and all that runs on the connection
  meanwhile is one with it: an insert with `returning` became part of the transaction
  that another process began between two blocks, and was undone with it; and a query read
  values that were never saved. So until its last block, or its end some other way (it
  failed, or its process was stopped or crashed), only its process runs anything here.

  The others ask again every two milliseconds at most. So that none is passed over for
  ever, those who came while one statement was read go before those who came later, and
  the one who was reading is one of these. One that doesn't ask any more (its time was
  up, or it was stopped) loses its place.
*/
enum { GIVES_UP = 100 }; // ms

// Under the connection's mutex, before a statement that not_now lets go. `free`: it's in
// the transaction that is open, so nobody goes before it.
static int64_t half_read(Obj *o, int free) {
    if (!o->reading && !o->nwaiters) return 0;
    uint64_t me = bx_proc_now_serial() + 1;
    if (o->reading == me) return 0;
    int64_t now = bx_time_now_ms(), since = o->reads;
    int mine = -1, others = 0;
    for (int i = 0; i < o->nwaiters;) {
        Waiter *w = &o->waiters[i];
        if (w->who != me && now - w->seen > GIVES_UP) {
            *w = o->waiters[--o->nwaiters];
            continue;
        }
        if (w->who == me) mine = i, since = w->since;
        i++;
    }
    for (int i = 0; i < o->nwaiters; i++) others |= o->waiters[i].since < since;
    if (!o->reading && (free || !others)) {
        if (mine >= 0) o->waiters[mine] = o->waiters[--o->nwaiters];
        return 0;
    }
    if (mine < 0 && o->nwaiters < WAITERS) {
        if (!o->waiters) o->waiters = malloc(WAITERS * sizeof *o->waiters);
        if (!o->waiters) bx_fatal("out of memory");
        mine = o->nwaiters++;
        o->waiters[mine] = (Waiter){me, since, now};
    }
    if (mine >= 0) o->waiters[mine].seen = now;
    return WAIT | HALF_READ | SQLITE_BUSY;
}

// This process waits no longer: its place in the line is free at once. (One that was
// stopped leaves it after GIVES_UP.)
void bx_sqlite_leave_line(int64_t h);
void bx_sqlite_leave_line(int64_t h) {
    // `h` is the connection, or a statement of it.
    Obj *st = NULL, *o = obj_get(h, 1, USE);
    if (!o) {
        st = obj_get(h, 2, USE);
        if (!st) return;
        o = st->owner;
    }
    uint64_t me = bx_proc_now_serial() + 1;
    take(o);
    for (int i = 0; i < o->nwaiters; i++)
        if (o->waiters[i].who == me) {
            o->waiters[i] = o->waiters[--o->nwaiters];
            break;
        }
    leave(o);
    obj_put(st ? st : o);
}

// Takes the connection's mutex. 0: another process, whose rows are half read, is making
// the next of them, so nothing can run yet. Waiting here would keep the thread.
static int go_in(Obj *o) {
    uint64_t who = atomic_load_explicit(&o->reading, memory_order_relaxed);
    if (who == bx_proc_now_serial() + 1) let_look(o);
    else if (who) return sqlite3_mutex_try(sqlite3_db_mutex(o->db)) == SQLITE_OK;
    take(o);
    return 1;
}

// Under the connection's mutex, before the statement `sql` of the transaction `tx` runs.
static int64_t not_my_turn(Obj *o, int64_t tx, const char *sql) {
    int64_t no = not_now(o, tx, sql);
    return no ? no : half_read(o, o->inside != 0);
}

/*
  Who waits for the end of a transaction looks again every two milliseconds at most. A
  process that does one after another (an import) leaves only microseconds between two:
  the others found that gap by luck, after seconds. So when somebody waited, the same
  process begins its next one a few milliseconds later; and everybody does, when who
  waited wants no transaction (several that import would take turns with each other).
*/
static int64_t yields(Obj *o, const char *sql) {
    if (!o->again || (o->again != ANYBODY && o->again != bx_proc_now_serial() + 1) || !first_word(sql, "begin")) return 0;
    if (bx_time_now_ms() < o->again_from) return WAIT | AFTER_YOU | SQLITE_BUSY;
    o->again = 0;
    return 0;
}

// process_gone is called when this process ends.
static void ends_with_it(void) {
    bx_on_crash = process_gone;
    bx_current()->undoes = 1;
}

// ...and after it, which was `sql`: a transaction may have begun, or ended.
static void settle(Obj *o, const char *sql) {
    static _Atomic int64_t last;
    int open = !sqlite3_get_autocommit(o->db);
    if (open == (o->inside != 0)) return;
    if (open) {
        ends_with_it();
        o->tx = atomic_fetch_add(&last, 1) + 1;
        o->refused = 0;
    } else {
        if (!sql || !(first_word(sql, "commit") || first_word(sql, "end") || first_word(sql, "release"))) o->undone = o->tx;
        o->tx = 0;
        o->again = o->refused & 2 ? ANYBODY : o->refused ? (uint64_t)o->inside : 0;
        o->again_from = bx_time_now_ms() + 4; // (a seed's clock too: the same seed, the same turns)
    }
    o->inside = open ? bx_proc_now_serial() + 1 : 0;
    atomic_fetch_add(&transactions, open ? 1 : -1);
}

// ---------------------------------------------------------------- connections

// SQLite asks for the working directory to make a path whole (a database's,
// an ATTACHed one's), which macOS refuses in a sandbox (runtime/sandbox.c).
char *bx_sandbox_getcwd(char *buf, size_t size);

// SQLite's locks. It takes a connection's again in nearly every call, also
// inside another that holds it (about 20 times to read one row), and the
// system's lock does all its work each time. This one sees that the thread
// has it already, and counts.
struct sqlite3_mutex {
    _Atomic(void *) owner; // whose it is: the address of that thread's `me`
    int64_t times;
    bx_lock_t lock;
};

static __thread char me;
static sqlite3_mutex fixed_locks[SQLITE_MUTEX_STATIC_VFS3 + 1]; // SQLite's own, by number

static int locks_ready(void) { return SQLITE_OK; }

static sqlite3_mutex *lock_new(int kind) {
    if (kind > SQLITE_MUTEX_RECURSIVE) return &fixed_locks[kind];
    sqlite3_mutex *m = calloc(1, sizeof *m);
    if (!m) bx_fatal("out of memory");
    return m;
}

static void lock_free(sqlite3_mutex *m) { free(m); }

// Only this thread writes its own address there, and only it takes it out:
// when `owner` is `me`, the lock is held, by this thread.
static void lock_take(sqlite3_mutex *m) {
    if (atomic_load_explicit(&m->owner, memory_order_relaxed) == &me) {
        m->times++;
        return;
    }
    bx_lock(&m->lock);
    atomic_store_explicit(&m->owner, &me, memory_order_relaxed);
    m->times = 1;
}

static int lock_try(sqlite3_mutex *m) {
    if (atomic_load_explicit(&m->owner, memory_order_relaxed) != &me) {
        if (!bx_trylock(&m->lock)) return SQLITE_BUSY;
        atomic_store_explicit(&m->owner, &me, memory_order_relaxed);
        m->times = 0;
    }
    m->times++;
    return SQLITE_OK;
}

static void lock_leave(sqlite3_mutex *m) {
    if (--m->times > 0) return;
    atomic_store_explicit(&m->owner, NULL, memory_order_relaxed);
    bx_unlock(&m->lock);
}

void bx_trap_file(const char *path); // runtime/traps.c
int bx_fs_db_open(const char *path, int flags, int mode); // runtime/fs.c
int bx_fs_db_close(int fd);

// Every database SQLite opens comes through here: the program's own, and those
// that its SQL names (`attach`, `vacuum into`). So the list of what the program
// does, and the traps, hold for them too. (Its journals and temporary files don't:
// they belong to a database that was allowed.)
static int (*system_open)(sqlite3_vfs *, sqlite3_filename, sqlite3_file *, int, int *);
static _Thread_local int was_refused;

static int open_file(sqlite3_vfs *v, sqlite3_filename name, sqlite3_file *f, int flags, int *got) {
    if (name && *name && flags & SQLITE_OPEN_MAIN_DB) {
        bx_trap_file(name);
        if (!bx_act(flags & SQLITE_OPEN_READWRITE ? ACT_WRITE : ACT_READ, name)) {
            f->pMethods = NULL; // SQLite asks: nothing to close
            was_refused = 1;
            return SQLITE_PERM;
        }
    }
    return system_open(v, name, f, flags, got);
}

static void handed_on(BxStruct *s);

static void set_up(void) {
    bx_db_handed_on = handed_on;
    static const sqlite3_mutex_methods locks = {locks_ready, locks_ready, lock_new, lock_free,
                                                lock_take,   lock_try,    lock_leave, NULL, NULL};
    sqlite3_config(SQLITE_CONFIG_MUTEX, &locks);
    sqlite3_initialize();
    sqlite3_vfs *v = sqlite3_vfs_find(NULL);
    if (!v) return;
    v->xSetSystemCall(v, "getcwd", (sqlite3_syscall_ptr)bx_sandbox_getcwd);
    // So that reading a database's file with `fs` doesn't drop its locks.
    v->xSetSystemCall(v, "open", (sqlite3_syscall_ptr)bx_fs_db_open);
    v->xSetSystemCall(v, "close", (sqlite3_syscall_ptr)bx_fs_db_close);
    system_open = v->xOpen;
    v->xOpen = open_file;
}

// A connection that only reads opens nothing else: `attach` could open a file to
// write in, and `vacuum into` makes one (SQLite asks about it as an `attach`).
static int only_reads(void *arg, int what, const char *a, const char *b, const char *c, const char *d) {
    (void)arg, (void)a, (void)b, (void)c, (void)d;
    return what == SQLITE_ATTACH ? SQLITE_DENY : SQLITE_OK;
}

// SQLite calls it just before a row changes, while a statement adds rows: `depth` is 0 for
// the statement itself, more for what its triggers do.
static void how_deep(void *o, sqlite3 *db, int what, const char *base, const char *table, sqlite3_int64 was, sqlite3_int64 row) {
    (void)what, (void)base, (void)table, (void)was, (void)row;
    ((Obj *)o)->depth = sqlite3_preupdate_depth(db);
}

// SQLite calls it for each row that changes. (A row that a trigger adds isn't the statement's:
// SQLite forgets its number again, and an older one would be given.)
static void row_changed(void *o, int what, const char *base, const char *table, sqlite3_int64 row) {
    (void)base, (void)table, (void)row;
    if (what == SQLITE_INSERT && !((Obj *)o)->depth) ((Obj *)o)->inserted = 1;
}

/*
  Whose a connection is, or a statement from `prepare`.

  As with a file, it's closed when the process that made it crashes or is stopped, if
  that process also used it last: else another has taken it over. When that process ends
  normally, only if no other was given it, by a `spawn` or a channel. (A pool's
  connections are the pool's, and `main` ends with the whole program.)
*/
static int belongs_to(const Obj *o, uint64_t serial, int well) {
    return o->opener == serial && o->user == serial && !(well && o->handed);
}

// It was made by this process.
static void made_by_me(Obj *o) {
    if (bx_current()->is_main) return;
    bx_lock(&slot_lock);
    o->opener = o->user = bx_proc_now_serial();
    atomic_fetch_add(&owned, 1);
    bx_unlock(&slot_lock);
    ends_with_it();
}

static void hand_on(int64_t h) {
    for (int kind = 1; kind <= 2; kind++) {
        Obj *o = obj_get(h, kind, LOOK);
        if (!o) continue;
        bx_lock(&slot_lock);
        o->handed = 1;
        bx_unlock(&slot_lock);
        obj_put(o);
    }
}

// `s` goes to another process: a Conn, whose link is a handle or a pool's mailbox, or a
// Statement, which begins with its connection's handle and its own (std/sqlite.bx).
static void handed_on(BxStruct *s) {
    if (!bx_field_ref(s->h.desc, 0)) {
        hand_on((int64_t)s->f[0]);
        hand_on((int64_t)s->f[1]);
        return;
    }
    BxStruct *link = s->f[0];
    if (!bx_field_ref(link->h.desc, 0)) hand_on((int64_t)link->f[0]);
}

// The connection `h` is a pool's: it stays when the process that opened it ends.
void bx_sqlite_pools(int64_t h) {
    Obj *o = obj_get(h, 1, USE);
    if (!o) return;
    bx_lock(&slot_lock);
    nobodys(o);
    bx_unlock(&slot_lock);
    obj_put(o);
}

// A handle even when opening failed: ask bx_sqlite_opened, then close it.
int64_t bx_sqlite_open(const BxStr *path, int64_t flags) {
    static pthread_once_t once = PTHREAD_ONCE_INIT;
    pthread_once(&once, set_up);
    char *p = c_string(path);
    sqlite3 *db = NULL;
    int more = SQLITE_OPEN_FULLMUTEX | SQLITE_OPEN_EXRESCODE;
    was_refused = 0;
    sqlite3_open_v2(p, &db, (int)flags | more, NULL);
    free(p);
    if (was_refused) { // one that failed to open can't be given the reason
        sqlite3_close(db);
        sqlite3_open_v2(":memory:", &db, (int)flags | more, NULL);
    }
    if (!db) bx_fatal("sqlite: out of memory");
    if (was_refused) sqlite3_set_errmsg(db, SQLITE_PERM, bx_act_why());
    Obj *o = calloc(1, sizeof *o);
    if (!o) bx_fatal("out of memory");
    o->kind = 1;
    o->db = db;
    sqlite3_update_hook(db, row_changed, o);
    o->refs = 1;
    sqlite3_progress_handler(db, 1000, past_deadline, o);
    sqlite3_busy_handler(db, would_wait, o);
    sqlite3_extended_result_codes(db, 1);
    if (flags & SQLITE_OPEN_READONLY) sqlite3_set_authorizer(db, only_reads, NULL);
    made_by_me(o);
    return slot_add(o);
}

// The handle `h` of the connection `o` was taken away: so are the statements that were
// prepared with it and not released, which would keep the database open.
static void statements_from(Obj *o, int64_t h) {
    for (int64_t i = 0; atomic_load(&o->prepared) > 0; i++) {
        bx_lock(&slot_lock);
        int more = i < slot_count;
        Obj *s = more ? slot_ptr[i] : NULL;
        int goes = s && s->stays && s->owner == o && s->from == h;
        if (goes) slot_take(i);
        bx_unlock(&slot_lock);
        if (!more) return;
        if (goes) obj_put(s); // the handle's
    }
}

void bx_sqlite_close(int64_t h) {
    Obj *o = obj_get(h, 1, TAKE);
    if (!o) return;
    statements_from(o, h);
    obj_put(o); // the caller's
    obj_put(o); // the handle's
}

// How opening `h` went: 0, or why not (and bx_sqlite_why has the words).
// Could a file not be opened because the program, or the machine, has too many open?
int64_t bx_sqlite_no_files(int64_t h) {
    Obj *o = obj_get(h, 1, USE);
    if (!o) return 0;
    int e = sqlite3_system_errno(o->db);
    obj_put(o);
    return e == EMFILE || e == ENFILE;
}

int64_t bx_sqlite_opened(int64_t h) {
    Obj *o = obj_get(h, 1, USE);
    if (!o) return SQLITE_MISUSE;
    int64_t rc = sqlite3_extended_errcode(o->db);
    if (rc) keep_why(o);
    obj_put(o);
    return rc;
}

// Rows a statement changed: what SQLite says after an INSERT, UPDATE or
// DELETE. After any other it still gives the number of the one before, so
// `before` (sqlite3_total_changes64 then) tells whether this one did
// anything.
static int64_t changed_since(sqlite3 *db, int64_t before) {
    return sqlite3_total_changes64(db) == before ? 0 : sqlite3_changes64(db);
}

// Runs `sql` from the byte `from` on (any number of statements, no values),
// up to the first that fails. Below 0 when all went well: -1 minus the rows that the
// last one changed. With WAIT, the upper 32 bits say where the one that has to wait
// starts: those before it are done. `tx` is the number of the transaction that
// it's a part of, `until` when to stop (bx_sqlite_until).
int64_t bx_sqlite_exec(int64_t h, const BxStr *sql, int64_t from, int64_t tx, int64_t until) {
    Obj *o = obj_get(h, 1, USE);
    if (!o) return SQLITE_MISUSE;
    char *p = c_string(sql);
    int rc = SQLITE_OK;
    int64_t wait = 0, changed = 0;
    if (!go_in(o)) {
        free(p);
        obj_put(o);
        return WAIT | HALF_READ | SQLITE_BUSY | from << 32;
    }
    o->timed_out = 0;
    o->deadline = until;
    for (const char *at = p + from; rc == SQLITE_OK && *at;) {
        sqlite3_stmt *st = NULL;
        const char *start = at;
        if ((wait = not_my_turn(o, tx, at)) || (!tx && (wait = yields(o, at)))) {
            wait |= (int64_t)(start - p) << 32;
            break;
        }
        int alone = before_lock(o);
        rc = sqlite3_prepare_v2(o->db, at, -1, &st, &at);
        if (rc == SQLITE_OK) {
            if (!st) continue; // only a comment, or nothing
            int64_t before = sqlite3_total_changes64(o->db);
            int rows = 0;
            while (sqlite3_step(st) == SQLITE_ROW) rows = 1;
            changed = changed_since(o->db, before);
            rc = sqlite3_finalize(st);
            settle(o, start);
            if (rows) continue;
        }
        wait = wait_or_not(o, rc, alone);
        if (wait) wait |= (int64_t)(start - p) << 32;
    }
    o->deadline = 0;
    if (rc && !wait) keep_why(o);
    if (rc && o->timed_out) wait |= LATE;
    leave(o);
    free(p);
    obj_put(o);
    return rc || wait ? rc | wait : -1 - changed;
}

// The moment `ms` from now, as a time limit (0: none).
// A number for each that waits for a connection of a pool.
int64_t bx_sqlite_ticket(void) {
    static _Atomic int64_t last;
    return atomic_fetch_add(&last, 1) + 1;
}

int64_t bx_sqlite_until(int64_t ms) { return ms > 0 ? now_ms() + ms : 0; }

// When a statement stops. Its own: it was the connection's, and another process that
// used the connection meanwhile lifted it.
void bx_sqlite_limit(int64_t h, int64_t until) {
    Obj *s = obj_get(h, 2, USE);
    if (!s) return;
    s->deadline = until;
    obj_put(s);
}

void bx_sqlite_interrupt(int64_t h) {
    Obj *o = obj_get(h, 1, LOOK);
    if (!o) return;
    sqlite3_interrupt(o->db);
    obj_put(o);
}

// Ready to run from its beginning, its values cleared.
static void start_again(Obj *s) {
    take(s->owner);
    sqlite3_reset(s->stmt);
    sqlite3_clear_bindings(s->stmt);
    let_in(s->owner, s);
    leave(s->owner);
}

/*
  One that is stopped in the middle of a query leaves a statement half read. It
  would keep what it reads as it was: the file with the newest writes (the WAL)
  then grows for ever, and a connection that was closed stays open. So one that
  was made for this query goes, and one that others use too begins anew.
*/
static _Atomic int64_t running;

static void statements_of(uint64_t serial, int well) {
    if (!atomic_load(&running) && !atomic_load(&owned)) return;
    for (int64_t i = 0;; i++) {
        Obj *o = NULL;
        int goes = 0, counted = 0;
        bx_lock(&slot_lock);
        int more = i < slot_count;
        Obj *s = more ? slot_ptr[i] : NULL;
        if (s && s->kind == 2 && (s->once == serial || s->claimed == serial || belongs_to(s, serial, well))) {
            o = s;
            o->refs++;
            counted = (s->once == serial) + (s->claimed == serial);
            goes = s->once == serial || belongs_to(s, serial, well);
            if (goes) slot_take(i);
        }
        bx_unlock(&slot_lock);
        if (!more) return;
        if (!o) continue;
        atomic_fetch_sub(&running, counted);
        if (goes) {
            obj_put(o); // the handle's
        } else {
            start_again(o);
            atomic_store(&o->claimed, 0);
        }
        obj_put(o);
    }
}

// Undoes what's open, whoever began it. 0: SQLite couldn't.
// (`tx`: only the transaction with this number. It may be over, and another process's begun.)
static int undo(Obj *o, int64_t tx) {
    take(o);
    int rc = SQLITE_OK;
    if (!tx || o->tx == tx) {
        if (!sqlite3_get_autocommit(o->db)) rc = sqlite3_exec(o->db, "rollback", NULL, NULL, NULL);
        settle(o, NULL);
    }
    leave(o);
    return rc == SQLITE_OK;
}

/*
  A process that crashes in its transaction, or ends without ending it, never gets to
  the commit. The others would wait for it for ever: so it's undone as the process
  ends, before anybody who waits for that process goes on. And what it forgot to close
  is closed (see belongs_to; `well`: it ended normally).
*/
static void process_gone(uint64_t serial, int well) {
    statements_of(serial, well);
    if (!atomic_load(&transactions) && !atomic_load(&owned)) return;
    for (int64_t i = 0;; i++) {
        Obj *o = NULL;
        int goes = 0;
        int64_t h = 0;
        bx_lock(&slot_lock);
        int more = i < slot_count;
        Obj *c = more ? slot_ptr[i] : NULL;
        if (c && c->kind == 1 && (atomic_load(&c->inside) == serial + 1 || belongs_to(c, serial, well))) {
            o = c;
            o->refs++;
            goes = belongs_to(c, serial, well);
            h = ((int64_t)slot_gen[i] << 32) | (i + 1);
            if (goes) slot_take(i);
        }
        bx_unlock(&slot_lock);
        if (!more) return;
        if (!o) continue;
        if (atomic_load(&o->inside) == serial + 1) undo(o, 0);
        if (goes) {
            statements_from(o, h);
            obj_put(o); // the handle's
        }
        obj_put(o);
    }
}

// For a pool, which lends a connection under a handle of its own: once given back,
// the borrower's is closed, and the connection goes on. 0: `h` is closed.
int64_t bx_sqlite_lend(int64_t h) {
    Obj *o = obj_get(h, 1, USE);
    return o ? slot_add(o) : 0; // (it keeps the reference)
}

// Undoes the transaction left open there, if any: number `tx`, or any (0). false: that failed.
int64_t bx_sqlite_undo(int64_t h, int64_t tx) {
    Obj *o = obj_get(h, 1, USE);
    if (!o) return 1;
    int done = undo(o, tx);
    obj_put(o);
    return done;
}

// 3 inside a transaction of this process (1) or not (0), 4 the number of the one that's open, whoever began it, 5 whether `h` is open.
int64_t bx_sqlite_info(int64_t h, int64_t what) {
    Obj *o = obj_get(h, 1, USE);
    if (!o) return 0;
    int64_t v = 0;
    switch (what) {
    case 3: v = o->inside == bx_proc_now_serial() + 1; break;
    case 4: v = o->tx; break;
    case 5: v = 1; break;
    }
    obj_put(o);
    return v;
}

// Copies the whole database of `from` into `to` (another connection).
int64_t bx_sqlite_backup(int64_t from, int64_t to, int64_t tx) {
    Obj *a = obj_get(from, 1, USE);
    if (!a) return SQLITE_MISUSE;
    Obj *b = obj_get(to, 1, USE);
    if (!b) {
        obj_put(a);
        return SQLITE_MISUSE;
    }
    int rc, in = go_in(a);
    // (It would copy what isn't saved yet.)
    int64_t no = in ? not_my_turn(a, tx, NULL) : WAIT | HALF_READ | SQLITE_BUSY;
    if (no) {
        if (in) leave(a);
        obj_put(b);
        obj_put(a);
        return no;
    }
    sqlite3_backup *bk = sqlite3_backup_init(b->db, "main", a->db, "main");
    if (!bk) {
        rc = sqlite3_extended_errcode(b->db);
    } else {
        // A busy or locked step isn't reported by finish: keep the step's.
        rc = sqlite3_backup_step(bk, -1);
        if (rc == SQLITE_DONE) rc = SQLITE_OK;
        int done = sqlite3_backup_finish(bk);
        if (rc == SQLITE_OK) rc = done;
    }
    leave(a);
    if (rc) keep_why(b);
    obj_put(b);
    obj_put(a);
    return rc;
}

void *bx_sqlite_version(void) {
    return text_of(sqlite3_libversion());
}


// ---------------------------------------------------------------- statements

// How many statements a connection keeps (0: none).
void bx_sqlite_keep(int64_t h, int64_t most) {
    Obj *o = obj_get(h, 1, USE);
    if (!o) return;
    take(o);
    forget_statements(o, 0);
    o->keep = most;
    leave(o);
    obj_put(o);
}

// Takes the statement kept for `sql`, if there's one, into `s`.
static int take_kept(Obj *o, Obj *s, const BxStr *sql) {
    int found = 0;
    take(o);
    for (int64_t i = 0; i < o->kept_count; i++) {
        Kept *k = &o->kept[i];
        if (k->len != sql->len || !bx_same(k->sql, sql->data, sql->len)) continue;
        s->stmt = k->stmt;
        s->sql = k->sql;
        s->sql_len = k->len;
        s->more = k->more;
        *k = o->kept[--o->kept_count];
        found = 1;
        break;
    }
    leave(o);
    return found;
}

// A statement handle, 0 when the SQL holds no statement, or below 0 the result code of a
// failure. WAIT: reading what tables there are needs a lock another connection has (or,
// with OTHERS, a transaction is open here; with HALF_READ, see go_in). GONE: `tx` is over.
int64_t bx_sqlite_prepare(int64_t h, const BxStr *sql, int64_t tx) {
    Obj *o = obj_get(h, 1, USE);
    if (!o) return -SQLITE_MISUSE;
    if (!go_in(o)) {
        obj_put(o);
        return WAIT | HALF_READ;
    }
    Obj *s = calloc(1, sizeof *s);
    if (!s) bx_fatal("out of memory");
    int64_t no = not_now(o, tx, NULL) & ~(int64_t)255;
    if (!no && !take_kept(o, s, sql)) {
        const char *tail = NULL;
        int alone = before_lock(o);
        int rc = sqlite3_prepare_v3(o->db, sql->data, (int)sql->len, o->keep ? SQLITE_PREPARE_PERSISTENT : 0, &s->stmt, &tail);
        no = wait_or_not(o, rc, alone);
        if (rc != SQLITE_OK && !no) {
            keep_why(o);
            no = -rc;
        }
        if (s->stmt && tail && tail < sql->data + sql->len) {
            BxStr *rest = bx_str_from(tail, sql->data + sql->len - tail);
            char *z = c_string(rest);
            s->more = *statement_in(z) != 0;
            free(z);
            bx_release(rest);
        }
        if (s->stmt && o->keep) {
            s->sql = c_string(sql);
            s->sql_len = sql->len;
        }
    }
    leave(o);
    if (!s->stmt) {
        free(s);
        obj_put(o);
        return no;
    }
    s->kind = 2;
    s->from = h;
    s->tx = tx;
    s->once = bx_proc_now_serial();
    bx_on_crash = process_gone;
    atomic_fetch_add(&running, 1);
    s->owner = o; // keeps the caller's reference
    s->refs = 1;
    return slot_add(s);
}

// The statement stays after its first run (db.prepare): until it's released, its
// connection is closed, or the process that made it ends.
void bx_sqlite_stays(int64_t h) {
    Obj *s = obj_get(h, 2, USE);
    if (!s) return;
    made_by_me(s);
    bx_lock(&slot_lock);
    s->stays = 1;
    atomic_fetch_add(&s->owner->prepared, 1);
    bx_unlock(&slot_lock);
    if (atomic_exchange(&s->once, 0)) atomic_fetch_sub(&running, 1);
    obj_put(s);
}

void bx_sqlite_finalize(int64_t h) {
    Obj *s = obj_get(h, 2, TAKE);
    if (!s) return;
    if (atomic_exchange(&s->once, 0)) atomic_fetch_sub(&running, 1);
    obj_put(s);
    obj_put(s);
}

// A statement runs in steps, its values first and then its rows: one process at a
// time, or one would get another's. 1: it's this process's until bx_sqlite_unclaim.
int64_t bx_sqlite_claim(int64_t h) {
    Obj *s = obj_get(h, 2, USE);
    if (!s) return 0;
    uint64_t nobody = 0;
    int64_t got = atomic_compare_exchange_strong(&s->claimed, &nobody, bx_proc_now_serial());
    if (got) atomic_fetch_add(&running, 1);
    obj_put(s);
    return got;
}

void bx_sqlite_unclaim(int64_t h) {
    Obj *s = obj_get(h, 2, USE);
    if (!s) return;
    if (atomic_exchange(&s->claimed, 0)) atomic_fetch_sub(&running, 1);
    obj_put(s);
}

// 0 whether another statement follows it in the SQL, 1 its parameters, 2 its columns, 4 whether
// it's still there (1; 0 once finalized).
int64_t bx_sqlite_stmt_info(int64_t h, int64_t what) {
    Obj *s = obj_get(h, 2, USE);
    if (!s) return 0;
    int64_t v = 1;
    switch (what) {
    case 0: v = s->more; break;
    case 1: v = sqlite3_bind_parameter_count(s->stmt); break;
    case 2: v = sqlite3_column_count(s->stmt); break;
    }
    obj_put(s);
    return v;
}

// Floats come and go as their 64 bits, as BinX passes them.
static double float_of(int64_t bits) {
    double f;
    memcpy(&f, &bits, sizeof f);
    return f;
}

// Binds parameter `i` (from 1): kind 0 NULL, 1 an Int, 2 a Float, 3 text,
// 4 bytes. Gives SQLite's result code.
int64_t bx_sqlite_bind(int64_t h, int64_t i, int64_t kind, int64_t n, int64_t f, const BxStr *b) {
    Obj *s = obj_get(h, 2, USE);
    if (!s) return SQLITE_MISUSE;
    int rc;
    take(s->owner);
    switch (kind) {
    case 1: rc = sqlite3_bind_int64(s->stmt, (int)i, n); break;
    case 2: rc = sqlite3_bind_double(s->stmt, (int)i, float_of(f)); break;
    case 3: rc = sqlite3_bind_text64(s->stmt, (int)i, b->data, (sqlite3_uint64)b->len, SQLITE_TRANSIENT, SQLITE_UTF8); break;
    case 4: rc = sqlite3_bind_blob64(s->stmt, (int)i, b->data, (sqlite3_uint64)b->len, SQLITE_TRANSIENT); break;
    default: rc = sqlite3_bind_null(s->stmt, (int)i); break;
    }
    if (rc) keep_why(s->owner);
    leave(s->owner);
    obj_put(s);
    return rc;
}

// Ready to run again, its values cleared.
void bx_sqlite_reset(int64_t h) {
    Obj *s = obj_get(h, 2, USE);
    if (!s) return;
    start_again(s);
    obj_put(s);
}

static char *pile_up(Pile *p, int64_t n) {
    if (p->len + n > p->cap) {
        int64_t cap = p->cap * 2 > p->len + n ? p->cap * 2 : p->len + n;
        char *data = realloc(p->data == p->own ? NULL : p->data, (size_t)cap);
        if (!data) bx_fatal("out of memory");
        if (p->data == p->own) memcpy(data, p->own, (size_t)p->len);
        p->data = data;
        p->cap = cap;
    }
    char *at = p->data + p->len;
    p->len += n;
    return at;
}

static void pile_free(Pile *p) {
    if (p->data != p->own) free(p->data);
}

static void put64(char *p, int64_t v) {
    memcpy(p, &v, sizeof v);
}

/*
  Runs a statement and gives its next rows: up to about a thousand, or a
  quarter of a megabyte of text, so that the thread can run other processes too. What
  these run on the same connection waits for the last rows (see half_read).
  All numbers have 64 bits, the lowest byte first:

    0  SQLITE_ROW (100) when there may be more rows, SQLITE_DONE (101)
       after the last one, or an error (with WAIT, the statement is as it
       was before, its values too: it can be run again)
    8  how many columns
    16 how many rows
    24 where the texts start
    32 where the values start
    40 the rows it changed (0 unless it's done)
    48 the last rowid inserted
    56 a byte for each column: what every value in it, NULLs apart, is
       (1 whole numbers, 2 only 0 and 1, 4 floats, added up)
       then each column's name, ended by a zero byte
    then 16 bytes for each value, row by row:
       0 its type (1 integer, 2 float, 3 text, 4 blob, 5 NULL), and 256
         times its length for text and blobs
       8 the number, the float's bits, or where the text starts among the
         texts
    then the texts and blobs

  Once done, the statement is ready to run again.
*/
void *bx_sqlite_fetch(int64_t h) {
    enum { ROWS = 1024, TEXTS = 256 * 1024, HEAD = 56 };
    char own1[512], own2[512], own3[512];
    Pile head = {own1, 0, sizeof own1, own1}, cells = {own2, 0, sizeof own2, own2}, texts = {own3, 0, sizeof own3, own3};
    Obj *s = obj_get(h, 2, USE);
    if (!s) {
        memset(own1, 0, HEAD);
        put64(own1, SQLITE_MISUSE);
        return bx_str_from(own1, HEAD);
    }

    sqlite3 *db = s->owner->db;
    sqlite3_stmt *st = s->stmt;
    int in = go_in(s->owner);
    int fresh = in && !sqlite3_stmt_busy(st), alone = in && before_lock(s->owner);
    int64_t no = !in ? WAIT | HALF_READ | SQLITE_BUSY : fresh ? not_my_turn(s->owner, s->tx, sqlite3_sql(st)) : 0;
    if (no) {
        if (in) leave(s->owner);
        obj_put(s);
        memset(own1, 0, HEAD);
        put64(own1, no);
        return bx_str_from(own1, HEAD);
    }
    const char *sql = sqlite3_sql(st);
    int adds = fresh && (first_word(sql, "insert") || first_word(sql, "replace") || first_word(sql, "with"));
    if (fresh) {
        s->total = sqlite3_total_changes64(db);
        s->owner->inserted = 0;
        s->owner->depth = !adds; // (an `update` adds rows only by a trigger)
    }
    if (adds) sqlite3_preupdate_hook(db, how_deep, s->owner);
    s->owner->timed_out = 0;
    s->owner->deadline = s->deadline;

    int64_t rows = 0, count = 0;
    int rc;
    while (1) {
        rc = sqlite3_step(st);
        // Asked after the first step: a table that changed since the
        // statement was prepared may give other columns.
        if (rows == 0) {
            count = sqlite3_column_count(st);
            memset(pile_up(&head, HEAD + count), 0, HEAD);
            memset(head.data + HEAD, 7, (size_t)count);
            for (int64_t i = 0; i < count; i++) {
                const char *name = sqlite3_column_name(st, (int)i);
                size_t n = name ? strlen(name) : 0;
                BxStr *text = NULL; // an old program may have named it in another encoding
                if (n && !bx_utf8_valid((const unsigned char *)name, (int64_t)n)) {
                    text = bx_text_from(name, (int64_t)n);
                    name = text->data, n = (size_t)text->len;
                }
                char *p = pile_up(&head, (int64_t)n + 1);
                if (n) memcpy(p, name, n);
                p[n] = 0;
                if (text) bx_release(text);
            }
        }
        if (rc != SQLITE_ROW) break;

        char *cell = pile_up(&cells, count * 16);
        for (int64_t i = 0; i < count; i++, cell += 16) {
            // The value itself, read under the mutex we hold: the
            // sqlite3_column_ functions would take it again each time.
            sqlite3_value *x = sqlite3_column_value(st, (int)i);
            int type = sqlite3_value_type(x);
            int64_t n = 0, v = 0;
            int all = 0;
            if (type == SQLITE_INTEGER) {
                v = sqlite3_value_int64(x);
                all = v == 0 || v == 1 ? 3 : 1;
            } else if (type == SQLITE_FLOAT) {
                double f = sqlite3_value_double(x);
                memcpy(&v, &f, sizeof v);
                all = 4;
            } else if (type == SQLITE_NULL) {
                all = 7;
            } else {
                // Text comes as UTF-8, whatever the database is stored in.
                const void *p = type == SQLITE_TEXT ? (const void *)sqlite3_value_text(x) : sqlite3_value_blob(x);
                n = p ? sqlite3_value_bytes(x) : 0;
                v = texts.len;
                if (n) memcpy(pile_up(&texts, n), p, (size_t)n);
            }
            head.data[HEAD + i] &= (char)all;
            put64(cell, (int64_t)type | n << 8);
            put64(cell + 8, v);
        }
        rows++;
        if (rows == ROWS || texts.len >= TEXTS) break;
    }

    if (adds) sqlite3_preupdate_hook(db, NULL, NULL);

    int64_t changed = 0, wait = 0;
    if (rc == SQLITE_DONE) {
        changed = changed_since(db, s->total);
    } else if (rc != SQLITE_ROW) {
        rc = sqlite3_extended_errcode(db);
        if (fresh && rows == 0) wait = wait_or_not(s->owner, rc, alone);
        if (wait) sqlite3_reset(st);
        else keep_why(s->owner);
        if (s->owner->timed_out) wait |= LATE;
    }
    s->owner->deadline = 0;
    // No new row, no id: the connection still has the one of some insert before.
    int64_t id = s->owner->inserted ? sqlite3_last_insert_rowid(db) : 0;
    int64_t nums[7] = {rc | wait, count, rows, head.len + cells.len, head.len, changed, id};
    for (int i = 0; i < 7; i++) put64(head.data + i * 8, nums[i]);
    if (rc == SQLITE_DONE) {
        sqlite3_reset(st);
        sqlite3_clear_bindings(st);
    }
    if (rc == SQLITE_ROW) {
        s->owner->half = s;
        s->owner->reading = bx_proc_now_serial() + 1;
    } else {
        let_in(s->owner, s);
        settle(s->owner, sqlite3_sql(st));
    }
    leave(s->owner);
    obj_put(s);

    BxStr *out = bx_str_alloc(head.len + cells.len + texts.len);
    memcpy(out->data, head.data, (size_t)head.len);
    if (cells.len) memcpy(out->data + head.len, cells.data, (size_t)cells.len);
    if (texts.len) memcpy(out->data + head.len + cells.len, texts.data, (size_t)texts.len);
    pile_free(&head);
    pile_free(&cells);
    pile_free(&texts);
    return out;
}

// Which column `name` is in a block's head, the first of that name; -1 when
// there is none.
int64_t bx_sqlite_place(const BxStr *block, const BxStr *name) {
    if (block->len < 56) return -1;
    int64_t count;
    memcpy(&count, block->data + 8, sizeof count);
    const char *p = block->data + 56 + count, *end = block->data + block->len;
    for (int64_t i = 0; i < count && p < end; i++) {
        int64_t n = 0;
        while (n < name->len && p + n < end && p[n] && p[n] == name->data[n]) n++;
        if (n == name->len && p + n < end && !p[n]) return i;
        for (p += n; p < end && *p;) p++;
        p++;
    }
    // `select id` from a table whose column is `ID`: to SQLite it's the same name, and the
    // table's spelling comes back.
    p = block->data + 56 + count;
    for (int64_t i = 0; i < count && p < end; i++) {
        size_t n = strnlen(p, (size_t)(end - p));
        if ((int64_t)n == name->len && !sqlite3_strnicmp(p, name->data, (int)n)) return i;
        p += n + 1;
    }
    return -1;
}
