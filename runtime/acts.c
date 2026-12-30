// What a program does outside itself, and which package does it: connecting,
// listening, reading and writing files, reading variables, starting programs.
//
//   - binx.json's "permissions" hold while the program runs too: a package
//     that may not use the network can't, not even through a function
//     somebody handed it (`http.get` as a value).
//   - binx.behaviour lists what the program is known to do: anything else
//     warns, or is refused ("behaviour": "refuse").
//   - `binx test --record` writes that list, from what the tests do.
//
// Who acts: the nearest function on the call stack that isn't the standard
// library's. The compiler gives every function its owner (the frame table):
// 0 your code, 1 and up a package, below 0 the standard library, by the
// permission its module needs (KIND_*). A process started on a standard
// function belongs to whoever started it (BxProc.owner).
//
// The compiler writes bx_opt_acts (src/behaviour.rs, encode), empty when
// there is nothing to watch, else one per line:
//
//   package <number> <permissions, as bits> <name>
//   record
//   then warn|refuse
//   may <owner> <kind> <pattern>
#include <errno.h>
#include <fcntl.h>
#include <limits.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>

#include "bx.h"

extern const char bx_opt_acts[];
void bx_proc_mark_say(const BxStr *text);
int bx_host_matches(const char *p, const char *pe, const char *h, const char *he); // hosts.c
int bx_full_path(const char *p, char *out, size_t cap); // traps.c
int bx_temp_has(const char *p);                         // temp.c

// The owner of `env`'s functions (src/behaviour.rs, owner).
#define THROUGH_ENV (-4)

int bx_acts_on; // sched.c gives new processes their owner when it's set

// In the order of the ACT_* in bx.h.
static const char *const NAMES[] = {"connect", "listen", "read", "write", "env", "run"};
static const char *const DOES[] = {"connects to", "listens on port", "reads", "writes", "reads the variable", "starts"};

typedef struct {
    const char *name;
    int64_t mask;
} Package;

typedef struct {
    int64_t owner;
    int kind;
    const char *pattern;
} May;

static Package *packages; // from 1
static int64_t npackages;
static May *mays;
static size_t nmays;
static int listed, refuses, record_fd = -1;
static char cwd[PATH_MAX], tmp[PATH_MAX];

static _Thread_local char why[160];
const char *bx_act_why(void) { return why; }

// ---------------------------------------------------------------- the list

static void grow(void **list, size_t n, size_t size) {
    *list = realloc(*list, (n + 1) * size);
    if (!*list) bx_fatal("out of memory");
}

// Before the sandbox and any other thread: from here on it's only read.
void bx_acts_init(void) {
    if (!bx_opt_acts[0]) return;
    bx_acts_on = 1;
    bx_frames_check();
    if (!getcwd(cwd, sizeof cwd)) cwd[0] = 0;
    const char *t = getenv("TMPDIR");
    if (!bx_full_path(t && *t ? t : "/tmp", tmp, sizeof tmp)) tmp[0] = 0;
    // Stays: names and patterns point into it. (`kept`, for the leak checker.)
    static char *volatile kept;
    char *text = kept = strdup(bx_opt_acts);
    if (!text) bx_fatal("out of memory");
    for (char *l = text, *end; *l; l = end + 1) {
        end = strchr(l, '\n');
        *end = 0;
        int at = 0;
        long long a = 0, b = 0;
        if (sscanf(l, "package %lld %lld %n", &a, &b, &at) == 2 && at) {
            grow((void **)&packages, (size_t)a, sizeof *packages);
            packages[a] = (Package){l + at, b};
            npackages = a;
        } else if (sscanf(l, "may %lld %lld %n", &a, &b, &at) == 2 && at) {
            grow((void **)&mays, nmays, sizeof *mays);
            mays[nmays++] = (May){a, (int)b, l + at};
        } else if (strncmp(l, "then ", 5) == 0) {
            listed = 1;
            refuses = strcmp(l + 5, "refuse") == 0;
        } else if (strcmp(l, "record") == 0) {
            const char *f = getenv("BINX_RECORD");
            if (f) record_fd = open(f, O_WRONLY | O_CREAT | O_APPEND | O_CLOEXEC, 0600);
            unsetenv("BINX_RECORD"); // not for the programs this one starts
        }
    }
}

// ---------------------------------------------------------------- matching

// `*` is any text within one folder, `**` any text at all.
static int path_matches(const char *p, const char *s) {
    for (; *p; p++, s++) {
        if (*p == '*') {
            int deep = p[1] == '*';
            p += deep ? 2 : 1;
            for (;; s++) {
                if (path_matches(p, s)) return 1;
                if (!*s || (!deep && *s == '/')) return 0;
            }
        }
        if (*p != *s) return 0;
    }
    return !*s;
}

static int place_matches(const char *p, const char *s) {
    const char *pc = strrchr(p, ':'), *sc = strrchr(s, ':');
    if (!pc || !sc) return 0;
    return (strcmp(pc, ":*") == 0 || strcmp(pc, sc) == 0) && bx_host_matches(p, pc, s, sc);
}

// "unix:/run/shop.sock": the path of a Unix socket. (A computer called `unix`
// has a port there.)
static int is_unix(const char *place) { return strncmp(place, "unix:/", 6) == 0; }

static int may(int64_t owner, int kind, const char *what) {
    for (size_t i = 0; i < nmays; i++) {
        const May *m = &mays[i];
        if (m->owner != owner) continue;
        // Who may write a file may read it, as in the sandbox.
        if (m->kind != kind && !(kind == ACT_READ && m->kind == ACT_WRITE)) continue;
        if (is_unix(what) != is_unix(m->pattern) && kind == ACT_CONNECT) continue;
        int ok = is_unix(what) && is_unix(m->pattern)      ? path_matches(m->pattern + 5, what + 5)
                 : kind == ACT_CONNECT                     ? place_matches(m->pattern, what)
                 : kind == ACT_READ || kind == ACT_WRITE ? path_matches(m->pattern, what)
                                                         : strcmp(m->pattern, "*") == 0 || strcmp(m->pattern, what) == 0;
        if (ok) return 1;
    }
    return 0;
}

// A path as the list writes it: from the program's folder, "$TMP/..." in
// the folder for temporary files, else whole.
static void short_path(const char *p, char *out, size_t cap) {
    char full[PATH_MAX * 2];
    if (!bx_full_path(p, full, sizeof full)) {
        snprintf(out, cap, "%s", p);
        return;
    }
    size_t c = strlen(cwd), t = strlen(tmp);
    if (c > 1 && strncmp(full, cwd, c) == 0 && (full[c] == '/' || !full[c])) {
        snprintf(out, cap, "%s", full[c] ? full + c + 1 : ".");
    } else if (t > 1 && strncmp(full, tmp, t) == 0 && (full[t] == '/' || !full[t])) {
        snprintf(out, cap, "$TMP%s", full + t);
    } else {
        snprintf(out, cap, "%s", full);
    }
}

// ---------------------------------------------------------------- acting

// What was already looked at, so each thing is matched and said once.
// Full, it says nothing new: a loop over a million files must not grow it.
enum { SEEN = 1 << 14 };
static uint64_t seen[SEEN]; // the hash, its lowest bit: allowed
static int nseen;
static bx_lock_t lock = BX_LOCK_INIT;

static uint64_t hash(int64_t owner, int kind, const char *what) {
    uint64_t h = 1469598103934665603ULL ^ (uint64_t)(owner * 8 + kind);
    h *= 1099511628211ULL;
    for (; *what; what++) h = (h ^ (unsigned char)*what) * 1099511628211ULL;
    return h & ~1ULL ? h & ~1ULL : 2;
}

// 1 allowed, 0 not, -1 not seen yet.
static int known(uint64_t h) {
    for (uint64_t i = h >> 20;; i++) {
        uint64_t v = seen[i % SEEN];
        if (!v) return -1;
        if ((v & ~1ULL) == h) return (int)(v & 1);
    }
}

static int learn(uint64_t h, int ok) { // 1: new
    if (known(h) >= 0 || nseen > SEEN / 2) return 0;
    uint64_t i = h >> 20;
    while (seen[i % SEEN]) i++;
    seen[i % SEEN] = h | (uint64_t)ok;
    nseen++;
    return 1;
}

static const char *does(int kind, const char *what) { return kind == ACT_LISTEN && is_unix(what) ? "listens on" : DOES[kind]; }

static void say(const char *line) {
    BxStr *s = bx_str_from(line, (int64_t)strlen(line));
    bx_proc_mark_say(s);
    bx_release(s);
}

/*
  The running code is about to do this. 1: go on. 0: it's refused, and
  bx_act_why says why, for the failure's message.
*/
int bx_act(int kind, const char *value) {
    if (!bx_acts_on) return 1;
    int64_t owner, through;
    bx_acting(&owner, &through);
    const char *who = owner > 0 && owner <= npackages ? packages[owner].name : NULL;
    // The permission is the one its first step into the standard library
    // needs, as for an `import`: time.zone reads a file, and needs none.
    int refused = who && through < -1 && !(packages[owner].mask >> (-through - 2) & 1);
    if (!refused && !listed && record_fd < 0) return 1;
    // What the library does for itself isn't the program's doing: time.zone's
    // file, the HTTP_PROXY that http looks at.
    int own = through == -1 || (kind == ACT_ENV && through != THROUGH_ENV);
    if (!refused && own) return 1;
    // Its own temporary folder is as much inside the program as its memory.
    if (!refused && (kind == ACT_READ || kind == ACT_WRITE) && bx_temp_has(value)) return 1;
    char what[PATH_MAX * 2 + 8], line[1400];
    if (kind == ACT_READ || kind == ACT_WRITE) short_path(value, what, sizeof what);
    else snprintf(what, sizeof what, "%s", value);


    uint64_t h = hash(owner, kind + (refused ? 8 : 0), what);
    bx_lock(&lock);
    int ok = known(h);
    bx_unlock(&lock);
    int first = 0;
    if (ok < 0) {
        ok = !refused && (!listed || may(owner, kind, what));
        bx_lock(&lock);
        first = learn(h, ok);
        bx_unlock(&lock);
        if (first && record_fd >= 0 && !refused) {
            int n = snprintf(line, sizeof line, "%s\t%s\t%s\n", who ? who : "", NAMES[kind], what);
            if (n < (int)sizeof line && !memchr(what, '\n', strlen(what)) && write(record_fd, line, (size_t)n) < 0) record_fd = -1;
        }
    }
    if (ok) return 1;
    if (refused) {
        snprintf(why, sizeof why, "binx.json's \"permissions\" doesn't allow it to the package %.60s", who);
        if (first) {
            snprintf(line, sizeof line, "security: refused: the package %s %s %.300s, which binx.json's \"permissions\" doesn't allow it", who, does(kind, what), what);
            say(line);
        }
        return 0;
    }
    if (first) {
        snprintf(line, sizeof line, "security: %s%s%s %s %.300s, which binx.behaviour doesn't list (\"%s\")", refuses ? "refused: " : "", who ? "the package " : "",
                 who ? who : "your code", does(kind, what), what, NAMES[kind]);
        say(line);
    }
    if (!refuses) return 1;
    snprintf(why, sizeof why, "binx.behaviour doesn't list it");
    return 0;
}

// This computer has several names; the list has one.
int bx_act_connect(const char *host, int64_t port) {
    if (!bx_acts_on) return 1;
    char place[300];
    int here = strcmp(host, "127.0.0.1") == 0 || strcmp(host, "::1") == 0;
    snprintf(place, sizeof place, "%s:%lld", here ? "localhost" : host, (long long)port);
    for (char *c = place; *c; c++)
        if (*c >= 'A' && *c <= 'Z') *c = (char)(*c + 32);
    return bx_act(ACT_CONNECT, place);
}

int bx_act_listen(int64_t port) {
    if (!bx_acts_on) return 1;
    char n[24];
    snprintf(n, sizeof n, "%lld", (long long)port);
    return bx_act(ACT_LISTEN, n);
}
