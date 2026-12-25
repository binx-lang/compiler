// The `sqlite` module: SQLite (runtime/sqlite, unchanged), behind handles.
// Linked, with SQLite, only into programs that use it.
//
// Connections and statements are handles with a generation, like sockets:
// a stale or made-up one fails with SQLITE_MISUSE instead of touching
// freed memory. `refs` counts the handle and every call under way, so a
// close from one process while another is inside a call frees nothing
// until that call ends. SQLite is built serialized (SQLITE_THREADSAFE=1):
// calls on one connection from several threads take its mutex.

#include "bx.h"

#include <pthread.h>
#include <stdatomic.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>

#include "sqlite3.h"

typedef struct Obj {
    int kind; // 1 a connection, 2 a statement
    sqlite3 *db;
    sqlite3_stmt *stmt;
    struct Obj *owner; // a statement's connection (it holds a reference)
    _Atomic int64_t refs;
    _Atomic int64_t deadline; // a connection's: ms on the monotonic clock, 0 for none
    _Atomic int timed_out;
    int64_t tail; // a statement's: bytes of the SQL it used
    int64_t total; // a statement's: the connection's total changes when it began
    _Atomic int64_t changed; // a connection's: rows the last statement changed
} Obj;

static pthread_mutex_t slot_lock = PTHREAD_MUTEX_INITIALIZER;
static Obj **slot_ptr;
static uint32_t *slot_gen;
static int64_t slot_count, slot_cap;
static int64_t *free_slots;
static int64_t free_count;

static int64_t slot_add(Obj *o) {
    pthread_mutex_lock(&slot_lock);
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
    pthread_mutex_unlock(&slot_lock);
    return h;
}

static void obj_put(Obj *o) {
    if (--o->refs > 0) return;
    if (o->kind == 2) {
        sqlite3_finalize(o->stmt);
        obj_put(o->owner);
    } else {
        sqlite3_close_v2(o->db);
    }
    free(o);
}

// The object behind `h` of `kind`, with a reference for the caller (give it
// back with obj_put), or NULL. `take` also takes the handle away.
static Obj *obj_get(int64_t h, int kind, int take) {
    int64_t i = (h & 0xffffffff) - 1;
    uint32_t gen = (uint32_t)((uint64_t)h >> 32);
    Obj *o = NULL;
    pthread_mutex_lock(&slot_lock);
    if (h > 0 && i < slot_count && slot_ptr[i] && slot_gen[i] == gen && slot_ptr[i]->kind == kind) {
        o = slot_ptr[i];
        o->refs++;
        if (take) {
            slot_ptr[i] = NULL;
            slot_gen[i]++;
            free_slots[free_count++] = i;
        }
    }
    pthread_mutex_unlock(&slot_lock);
    return o;
}

static int64_t now_ms(void) {
    struct timespec t;
    clock_gettime(CLOCK_MONOTONIC, &t);
    return (int64_t)t.tv_sec * 1000 + t.tv_nsec / 1000000;
}

// Called by SQLite every 1000 steps of a statement: nonzero stops it
// (SQLITE_INTERRUPT) once the connection's time limit has passed.
static int past_deadline(void *arg) {
    Obj *o = arg;
    int64_t d = o->deadline;
    if (d > 0 && now_ms() > d) {
        o->timed_out = 1;
        return 1;
    }
    return 0;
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


// ---------------------------------------------------------------- connections

// SQLite asks for the working directory to make a path whole (a database's,
// an ATTACHed one's), which macOS refuses in a sandbox (runtime/sandbox.c).
char *bx_sandbox_getcwd(char *buf, size_t size);

static void use_our_getcwd(void) {
    sqlite3_initialize();
    sqlite3_vfs *v = sqlite3_vfs_find(NULL);
    if (v) v->xSetSystemCall(v, "getcwd", (sqlite3_syscall_ptr)bx_sandbox_getcwd);
}

void bx_trap_file(const char *path); // runtime/traps.c

// A handle even when opening failed: read its error, then close it.
int64_t bx_sqlite_open(const BxStr *path, int64_t flags) {
    static pthread_once_t once = PTHREAD_ONCE_INIT;
    pthread_once(&once, use_our_getcwd);
    char *p = c_string(path);
    bx_trap_file(p);
    sqlite3 *db = NULL;
    // flags 1 only reads; a database in memory touches no file.
    int memory = !*p || strcmp(p, ":memory:") == 0;
    int ok = memory || bx_act(flags & 1 ? ACT_READ : ACT_WRITE, p);
    sqlite3_open_v2(ok ? p : ":memory:", &db, (int)flags | SQLITE_OPEN_FULLMUTEX | SQLITE_OPEN_EXRESCODE, NULL);
    free(p);
    if (!db) bx_fatal("sqlite: out of memory");
    if (!ok) sqlite3_set_errmsg(db, SQLITE_PERM, bx_act_why());
    Obj *o = calloc(1, sizeof *o);
    if (!o) bx_fatal("out of memory");
    o->kind = 1;
    o->db = db;
    o->refs = 1;
    sqlite3_progress_handler(db, 1000, past_deadline, o);
    sqlite3_extended_result_codes(db, 1);
    return slot_add(o);
}

void bx_sqlite_close(int64_t h) {
    Obj *o = obj_get(h, 1, 1);
    if (!o) return;
    obj_put(o); // the caller's
    obj_put(o); // the handle's
}

int64_t bx_sqlite_errcode(int64_t h) {
    Obj *o = obj_get(h, 1, 0);
    if (!o) return SQLITE_MISUSE;
    int64_t rc = sqlite3_extended_errcode(o->db);
    obj_put(o);
    return rc;
}

void *bx_sqlite_errmsg(int64_t h) {
    Obj *o = obj_get(h, 1, 0);
    if (!o) return text_of("the connection is closed");
    BxStr *s = text_of(sqlite3_errmsg(o->db));
    obj_put(o);
    return s;
}

void *bx_sqlite_errstr(int64_t code) {
    return text_of(sqlite3_errstr((int)code));
}

// Rows a statement changed: what SQLite says after an INSERT, UPDATE or
// DELETE. After any other it still gives the number of the one before, so
// `before` (sqlite3_total_changes64 then) tells whether this one did
// anything.
static int64_t changed_since(sqlite3 *db, int64_t before) {
    return sqlite3_total_changes64(db) == before ? 0 : sqlite3_changes64(db);
}

// Runs `sql` (any number of statements, no values), up to the first that
// fails.
int64_t bx_sqlite_exec(int64_t h, const BxStr *sql) {
    Obj *o = obj_get(h, 1, 0);
    if (!o) return SQLITE_MISUSE;
    char *p = c_string(sql);
    int rc = SQLITE_OK;
    o->changed = 0;
    for (const char *at = p; rc == SQLITE_OK && *at;) {
        sqlite3_stmt *st = NULL;
        rc = sqlite3_prepare_v2(o->db, at, -1, &st, &at);
        if (rc != SQLITE_OK || !st) continue; // only a comment, or nothing
        int64_t before = sqlite3_total_changes64(o->db);
        while (sqlite3_step(st) == SQLITE_ROW) {}
        o->changed = changed_since(o->db, before);
        rc = sqlite3_finalize(st);
    }
    free(p);
    obj_put(o);
    return rc;
}

int64_t bx_sqlite_busy_timeout(int64_t h, int64_t ms) {
    Obj *o = obj_get(h, 1, 0);
    if (!o) return SQLITE_MISUSE;
    int rc = sqlite3_busy_timeout(o->db, (int)ms);
    obj_put(o);
    return rc;
}

// The time limit for what runs next: `ms` from now (0: none). Whether the
// last statement stopped because of it, read with bx_sqlite_timed_out.
void bx_sqlite_deadline(int64_t h, int64_t ms) {
    Obj *o = obj_get(h, 1, 0);
    if (!o) return;
    o->timed_out = 0;
    o->deadline = ms > 0 ? now_ms() + ms : 0;
    obj_put(o);
}

int64_t bx_sqlite_timed_out(int64_t h) {
    Obj *o = obj_get(h, 1, 0);
    if (!o) return 0;
    int64_t t = o->timed_out;
    obj_put(o);
    return t;
}

void bx_sqlite_interrupt(int64_t h) {
    Obj *o = obj_get(h, 1, 0);
    if (!o) return;
    sqlite3_interrupt(o->db);
    obj_put(o);
}

// 0 the rows the last statement changed (0 for one that changes none, like
// `create index`), 1 last insert id, 3 inside a transaction (1) or not (0).
int64_t bx_sqlite_info(int64_t h, int64_t what) {
    Obj *o = obj_get(h, 1, 0);
    if (!o) return 0;
    int64_t v = 0;
    switch (what) {
    case 0: v = o->changed; break;
    case 1: v = sqlite3_last_insert_rowid(o->db); break;
    case 3: v = !sqlite3_get_autocommit(o->db); break;
    }
    obj_put(o);
    return v;
}

// Copies the whole database of `from` into `to` (another connection).
int64_t bx_sqlite_backup(int64_t from, int64_t to) {
    Obj *a = obj_get(from, 1, 0);
    if (!a) return SQLITE_MISUSE;
    Obj *b = obj_get(to, 1, 0);
    if (!b) {
        obj_put(a);
        return SQLITE_MISUSE;
    }
    int rc;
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
    obj_put(b);
    obj_put(a);
    return rc;
}

void *bx_sqlite_version(void) {
    return text_of(sqlite3_libversion());
}


// ---------------------------------------------------------------- statements

// A statement handle, or 0 when the SQL is wrong (the connection's error
// says why) or holds no statement (then its error code is SQLITE_OK).
int64_t bx_sqlite_prepare(int64_t h, const BxStr *sql) {
    Obj *o = obj_get(h, 1, 0);
    if (!o) return 0;
    sqlite3_stmt *st = NULL;
    const char *tail = NULL;
    int rc = sqlite3_prepare_v3(o->db, sql->data, (int)sql->len, 0, &st, &tail);
    if (rc != SQLITE_OK || !st) {
        obj_put(o);
        return 0;
    }
    Obj *s = calloc(1, sizeof *s);
    if (!s) bx_fatal("out of memory");
    s->kind = 2;
    s->stmt = st;
    s->owner = o; // keeps the caller's reference
    s->refs = 1;
    s->tail = tail ? (int64_t)(tail - sql->data) : sql->len;
    return slot_add(s);
}

void bx_sqlite_finalize(int64_t h) {
    Obj *s = obj_get(h, 2, 1);
    if (!s) return;
    obj_put(s);
    obj_put(s);
}

// 0 the bytes of SQL it used, 1 its parameters, 2 its columns, 4 whether
// it's still there (1; 0 once finalized).
int64_t bx_sqlite_stmt_info(int64_t h, int64_t what) {
    Obj *s = obj_get(h, 2, 0);
    if (!s) return 0;
    int64_t v = 1;
    switch (what) {
    case 0: v = s->tail; break;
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
    Obj *s = obj_get(h, 2, 0);
    if (!s) return SQLITE_MISUSE;
    int rc;
    switch (kind) {
    case 1: rc = sqlite3_bind_int64(s->stmt, (int)i, n); break;
    case 2: rc = sqlite3_bind_double(s->stmt, (int)i, float_of(f)); break;
    case 3: rc = sqlite3_bind_text64(s->stmt, (int)i, b->data, (sqlite3_uint64)b->len, SQLITE_TRANSIENT, SQLITE_UTF8); break;
    case 4: rc = sqlite3_bind_blob64(s->stmt, (int)i, b->data, (sqlite3_uint64)b->len, SQLITE_TRANSIENT); break;
    default: rc = sqlite3_bind_null(s->stmt, (int)i); break;
    }
    obj_put(s);
    return rc;
}

// SQLITE_ROW (100), SQLITE_DONE (101), or an error.
int64_t bx_sqlite_step(int64_t h) {
    Obj *s = obj_get(h, 2, 0);
    if (!s) return SQLITE_MISUSE;
    sqlite3 *db = s->owner->db;
    if (!sqlite3_stmt_busy(s->stmt)) s->total = sqlite3_total_changes64(db);
    int rc = sqlite3_step(s->stmt);
    if (rc == SQLITE_DONE) s->owner->changed = changed_since(db, s->total);
    else if (rc != SQLITE_ROW) rc = sqlite3_extended_errcode(db);
    obj_put(s);
    return rc;
}

// Ready to run again, its values cleared.
void bx_sqlite_reset(int64_t h) {
    Obj *s = obj_get(h, 2, 0);
    if (!s) return;
    sqlite3_reset(s->stmt);
    sqlite3_clear_bindings(s->stmt);
    obj_put(s);
}

// Column `i`'s type in the current row: 1 integer, 2 float, 3 text,
// 4 blob, 5 NULL.
int64_t bx_sqlite_column_type(int64_t h, int64_t i) {
    Obj *s = obj_get(h, 2, 0);
    if (!s) return SQLITE_NULL;
    int64_t t = sqlite3_column_type(s->stmt, (int)i);
    obj_put(s);
    return t;
}

int64_t bx_sqlite_column_int(int64_t h, int64_t i) {
    Obj *s = obj_get(h, 2, 0);
    if (!s) return 0;
    int64_t v = sqlite3_column_int64(s->stmt, (int)i);
    obj_put(s);
    return v;
}

int64_t bx_sqlite_column_float(int64_t h, int64_t i) {
    Obj *s = obj_get(h, 2, 0);
    if (!s) return 0;
    double v = sqlite3_column_double(s->stmt, (int)i);
    obj_put(s);
    int64_t bits;
    memcpy(&bits, &v, sizeof bits);
    return bits;
}

// The value as bytes (text as UTF-8): text and blobs.
void *bx_sqlite_column_bytes(int64_t h, int64_t i) {
    Obj *s = obj_get(h, 2, 0);
    if (!s) return bx_str_from("", 0);
    const void *p = sqlite3_column_blob(s->stmt, (int)i);
    int n = sqlite3_column_bytes(s->stmt, (int)i);
    BxStr *v = bx_str_from(p ? p : "", p ? n : 0);
    obj_put(s);
    return v;
}

// 0 its name, 1 its declared type ("" for an expression).
void *bx_sqlite_column_text_info(int64_t h, int64_t i, int64_t what) {
    Obj *s = obj_get(h, 2, 0);
    if (!s) return bx_str_from("", 0);
    BxStr *v = text_of(what == 0 ? sqlite3_column_name(s->stmt, (int)i) : sqlite3_column_decltype(s->stmt, (int)i));
    obj_put(s);
    return v;
}
