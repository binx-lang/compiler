// binx.json's "traps": things no honest code touches. A fake variable or file
// is there only to be found by someone who shouldn't be looking, so one read
// is enough to know. The warning takes the same way as a landmark's: the
// standard error output, and `binx guard --tell`.
//
// The compiler writes the list into bx_opt_traps (src/pkg.rs, encode_traps):
// empty without traps, else one per line,
//
//   then warn|stop
//   every <seconds>
//   env <NAME>
//   file <path>
#include <limits.h>
#include <pthread.h>
#include <stdatomic.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>
#include <unistd.h>

#include "bx.h"

extern const char bx_opt_traps[];
void bx_proc_mark_say(const BxStr *text);
int64_t bx_time_now_ms(void);

// src/pkg.rs allows this many (MAX_TRAPS).
#define MAX_TRAPS 64
// A shorter value could be in an honest text by chance.
#define SHORTEST_BAIT 8

typedef struct {
    int file;            // else a variable
    const char *name;    // as binx.json says it
    char *full;          // a file's full path
    struct stat was;     // the file at the start (st_ino 0: it didn't exist)
    _Atomic int64_t next; // no warning before this time (0: never warned)
} Trap;

static Trap traps[MAX_TRAPS];
static int ntraps, nfiles, stops;
static int64_t every_ms = 60000;
static _Atomic int64_t touched;

int64_t bx_trap_count(void) { return atomic_load(&touched); }

static void say(const char *text) {
    BxStr *s = bx_str_from(text, (int64_t)strlen(text));
    bx_proc_mark_say(s);
    bx_release(s);
}

static void spring(Trap *t, const char *how) {
    atomic_fetch_add(&touched, 1);
    int64_t now = bx_time_now_ms(), next = atomic_load(&t->next);
    // One warning per trap and period: a loop must not bury the log.
    if (stops || next == 0 || now >= next) {
        if (atomic_compare_exchange_strong(&t->next, &next, now + every_ms)) {
            char line[480];
            snprintf(line, sizeof line, "security: the trap \"%.200s\" was touched: %s", t->name, how);
            say(line);
        }
    }
    if (stops) bx_fatal("stopped by a trap (binx.json \"traps\": \"then\" is \"stop\")");
}

// `/a/./b//c/../d` is `/a/b/d`. Only the text: the file may not exist.
static void tidy(char *p) {
    char *out = p, *s = p;
    while (*s) {
        while (*s == '/') s++;
        size_t n = strcspn(s, "/");
        if (n == 0) break;
        if (n == 2 && s[0] == '.' && s[1] == '.') {
            while (out > p && *--out != '/') {}
        } else if (!(n == 1 && s[0] == '.')) {
            *out++ = '/';
            memmove(out, s, n);
            out += n;
        }
        s += n;
    }
    if (out == p) *out++ = '/';
    *out = 0;
}

int bx_full_path(const char *p, char *out, size_t cap); // acts.c too
int bx_full_path(const char *p, char *out, size_t cap) {
    // The program's folder never changes, and asking the system takes 13
    // microseconds on macOS. The first call is at the start, before the
    // sandbox and any other thread.
    static char cwd[PATH_MAX];
    if (p[0] != '/' && !cwd[0] && !getcwd(cwd, sizeof cwd)) return 0;
    int n = snprintf(out, cap, "%s/%s", p[0] == '/' ? "" : cwd, p);
    if (n < 0 || (size_t)n >= cap) return 0;
    tidy(out);
    return 1;
}

// Before the sandbox and any other thread: from here on the list is only read.
void bx_traps_init(void) {
    const char *l = bx_opt_traps;
    char here[PATH_MAX * 2];
    bx_full_path(".", here, sizeof here); // remembers the folder
    while (*l) {
        size_t n = strcspn(l, "\n");
        char *line = strndup(l, n);
        if (!line) bx_fatal("out of memory");
        l += n + (l[n] == '\n');
        char *v = strchr(line, ' ');
        if (!v) bx_fatal("binx.json's traps can't be read");
        *v++ = 0;
        if (strcmp(line, "then") == 0) {
            stops = strcmp(v, "stop") == 0;
        } else if (strcmp(line, "every") == 0) {
            every_ms = strtoll(v, NULL, 10) * 1000;
        } else {
            if (ntraps == MAX_TRAPS) bx_fatal("binx.json lists more than 64 traps");
            Trap *t = &traps[ntraps++];
            t->name = v;
            if (strcmp(line, "file") == 0) {
                char full[PATH_MAX * 2];
                if (!bx_full_path(v, full, sizeof full)) bx_fatal("a trap's path is too long");
                t->file = 1;
                t->full = strdup(full);
                if (!t->full) bx_fatal("out of memory");
                nfiles++;
                if (stat(t->full, &t->was) != 0) {
                    t->was.st_ino = 0;
                    fprintf(stderr, "warning: the trap \"%s\" (binx.json \"traps\") doesn't exist, so nobody will find it\n", v);
                }
            }
            continue; // its name stays
        }
        free(line);
    }
}

// Someone reads the variable `name` (runtime/fs.c, bx_env_get).
void bx_trap_env(const char *name) {
    for (int i = 0; i < ntraps; i++)
        if (!traps[i].file && strcmp(traps[i].name, name) == 0) spring(&traps[i], "the program read this variable");
}

static int same(const struct stat *a, const struct stat *b) { return a->st_dev == b->st_dev && a->st_ino == b->st_ino; }

// Someone uses the path `p` (runtime/fs.c, cpath; runtime/sqlite.c). A link
// to the trap, another way to write its path, or a new name for its folder
// counts too.
void bx_trap_file(const char *p) {
    if (nfiles == 0) return;
    char full[PATH_MAX * 2];
    int named = bx_full_path(p, full, sizeof full);
    struct stat a, b;
    int there = stat(p, &a) == 0;
    for (int i = 0; i < ntraps; i++) {
        Trap *t = &traps[i];
        if (!t->file) continue;
        if ((named && strcmp(full, t->full) == 0) ||
            (there && t->was.st_ino && same(&a, &t->was)) || (there && stat(t->full, &b) == 0 && same(&a, &b)))
            spring(t, "the program used this file");
    }
}

// The folder `p` is removed with all that's in it: the traps in there go too.
void bx_trap_folder(const char *p) {
    if (nfiles == 0) return;
    char full[PATH_MAX * 2], real[PATH_MAX], own[PATH_MAX];
    int named = bx_full_path(p, full, sizeof full), there = realpath(p, real) != NULL;
    for (int i = 0; i < ntraps; i++) {
        Trap *t = &traps[i];
        struct stat st;
        if (!t->file || lstat(t->full, &st) != 0) continue;
        size_t n = named ? strlen(full) : 0, m = there ? strlen(real) : 0;
        if ((named && !strncmp(t->full, full, n) && t->full[n] == '/') ||
            (there && realpath(t->full, own) && !strncmp(own, real, m) && own[m] == '/'))
            spring(t, "the program removed the folder with this file");
    }
}

// traps.caught: does `text`, from outside, hold a trap variable's value?
int64_t bx_trap_caught(const BxStr *text) {
    int found = -1;
    bx_lock(&bx_env_lock);
    for (int i = 0; i < ntraps && found < 0; i++) {
        const char *v = traps[i].file ? NULL : getenv(traps[i].name);
        size_t n = v ? strlen(v) : 0;
        if (n < SHORTEST_BAIT || (size_t)text->len < n) continue;
        for (size_t at = 0; at + n <= (size_t)text->len; at++) {
            if (memcmp(text->data + at, v, n) == 0) {
                found = i;
                break;
            }
        }
    }
    bx_unlock(&bx_env_lock);
    if (found >= 0) spring(&traps[found], "someone outside used its value");
    return found >= 0;
}

// traps.sprung: the program found out by itself.
void bx_trap_sprung(const BxStr *what) {
    atomic_fetch_add(&touched, 1);
    char line[480];
    snprintf(line, sizeof line, "security: %.*s", (int)(what->len < 400 ? what->len : 400), what->data);
    for (char *c = line; *c; c++)
        if ((unsigned char)*c < 32) *c = ' '; // no made-up lines in the log
    say(line);
    if (stops) bx_fatal("stopped by a trap (binx.json \"traps\": \"then\" is \"stop\")");
}
