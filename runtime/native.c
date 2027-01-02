// Values on their way to a package's C code and back (docs/c-libraries.md).
//
// The C never sees a BinX value: it gets plain numbers, text with a 0 at its
// end, and a pointer to bytes with their count. What it gives back is copied,
// and checked, since nothing it says can be trusted to be right.
#include <errno.h>
#include <fcntl.h>
#include <signal.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/socket.h>
#include <sys/types.h>
#include <sys/uio.h>
#include <sys/wait.h>
#include <unistd.h>

#include "native_glue.h"

int bx_utf8_valid(const unsigned char *p, int64_t n);

_Thread_local const char *bx_in_c;

static void *room(size_t n) {
    void *p = malloc(n ? n : 1);
    if (!p) bx_fatal("out of memory while calling a C function");
    return p;
}

// ---------------------------------------------------------------- going in

// A copy with a 0 after it: C code looks for one, and BinX text has none.
binx_text bx_text_in(const BxStr *s, char small[BX_SMALL_TEXT]) {
    if (!s) return (binx_text){NULL, 0};
    size_t n = (size_t)s->len;
    char *p = small;
#ifndef BX_ASAN
    if (n >= BX_SMALL_TEXT)
#endif
        p = room(n + 1); // (always with AddressSanitizer: it watches the end)
    memcpy(p, s->data, n);
    p[n] = 0;
    return (binx_text){p, n};
}

void bx_text_done(binx_text t, const char *small) {
    if (t.data != small) free((void *)t.data);
}

// Bytes aren't copied: a photo can be large, and C only reads them. With
// AddressSanitizer they are, into a block of exactly their size, so reading
// one byte too many is caught.
binx_bytes bx_bytes_in(const BxStr *s) {
    if (!s) return (binx_bytes){NULL, 0};
    size_t n = (size_t)s->len;
#ifdef BX_ASAN
    uint8_t *p = room(n);
    memcpy(p, s->data, n);
    return (binx_bytes){p, n};
#else
    return (binx_bytes){(const uint8_t *)s->data, n};
#endif
}

void bx_bytes_done(binx_bytes b) {
#ifdef BX_ASAN
    free((void *)b.data);
#else
    (void)b;
#endif
}

// ---------------------------------------------------------------- coming out

static int in_helper; // this program is a helper (below): no BinX values here

binx_result binx_give(const void *data, size_t len) {
    if (in_helper) {
        BxStr *s = room(sizeof(BxStr) + len);
        s->len = (int64_t)len;
        if (len) memcpy(s->data, data, len);
        return (binx_result){s};
    }
    return (binx_result){bx_str_from(data, (int64_t)len)};
}

static void wrong(const char *who, const char *what) {
    char msg[256];
    snprintf(msg, sizeof msg, "the C function %s %s", who, what);
    bx_panic_msg(msg);
}

void *bx_bytes_out(binx_result r, int may_be_none, const char *who) {
    if (!r.binx && !may_be_none)
        wrong(who, "gave nothing, and its `extern fn` promises a value: add a `?` to its type if that can happen");
    return r.binx;
}

// BinX text is always UTF-8, which C knows nothing about.
void *bx_text_out(binx_result r, int may_be_none, const char *who) {
    BxStr *s = bx_bytes_out(r, may_be_none, who);
    if (s && !bx_utf8_valid((const unsigned char *)s->data, s->len)) {
        bx_release(s);
        wrong(who, "gave text that isn't UTF-8: declare it as Bytes, and use to_string()");
    }
    return s;
}

// ---------------------------------------------------------------- isolated C
//
// Three kinds of process:
//
//   the program   asks for a call and waits for the answer
//   the launcher  split off at the start, before threads and before the
//                 sandbox; starts a helper when asked for one. It runs no C
//                 of any package
//   a helper      under the program's sandbox; runs one package's C
//
// When the C crashes, its helper ends, the call gets no answer, and the BinX
// process that made it stops with a message. The next call gets a new helper.

static BxCLib *libs;
static int launcher = -1; // the program's end of its line to the launcher
static bx_lock_t launcher_lock = BX_LOCK_INIT;

void bx_sandbox_apply(void);

void bx_c_register(BxCLib *lib) {
    lib->id = libs ? libs->id + 1 : 0;
    lib->next = libs;
    libs = lib;
}

int bx_c_isolated(void) { return libs != NULL; }

void bx_wire_start(BxWire *w) {
    w->p = w->small;
    w->cap = sizeof w->small;
    w->len = w->at = 0;
}

void bx_wire_done(BxWire *w) {
    if (w->p != w->small) free(w->p);
}

// Room for `n` more bytes at the end.
static char *more(BxWire *w, size_t n) {
    if (w->cap - w->len < n) {
        size_t cap = w->cap * 2;
        while (cap - w->len < n) cap *= 2;
        char *p = room(cap);
        memcpy(p, w->p, w->len);
        bx_wire_done(w);
        w->p = p;
        w->cap = cap;
    }
    char *p = w->p + w->len;
    w->len += n;
    return p;
}

void bx_wire_put(BxWire *w, int64_t v) { memcpy(more(w, 8), &v, 8); }

void bx_wire_put_data(BxWire *w, const void *data, int64_t len) {
    bx_wire_put(w, data ? len : -1);
    if (!data) return;
    size_t n = (size_t)len, whole = (n + 8) & ~(size_t)7; // one 0 at least
    char *p = more(w, whole);
    memcpy(p, data, n);
    memset(p + n, 0, whole - n);
}

void bx_wire_put_str(BxWire *w, const BxStr *s) { bx_wire_put_data(w, s ? s->data : NULL, s ? s->len : 0); }

void bx_wire_put_box(BxWire *w, const BxBox *b) {
    bx_wire_put(w, b != NULL);
    bx_wire_put(w, b ? b->v : 0);
}

void bx_wire_put_result(BxWire *w, binx_result r) {
    bx_wire_put_str(w, r.binx);
    free(r.binx);
}

// What a helper sends can't be trusted to be whole: C may have written over
// it. Past the end there are only zeros.
int64_t bx_wire_get(BxWire *w) {
    int64_t v = 0;
    if (w->len - w->at >= 8) {
        memcpy(&v, w->p + w->at, 8);
        w->at += 8;
    }
    return v;
}

const char *bx_wire_get_data(BxWire *w, size_t *len) {
    int64_t n = bx_wire_get(w);
    *len = 0;
    if (n < 0 || (uint64_t)n >= w->len - w->at) return NULL;
    const char *p = w->p + w->at;
    w->at += ((size_t)n + 8) & ~(size_t)7;
    if (w->at > w->len) w->at = w->len;
    *len = (size_t)n;
    return p;
}

binx_result bx_wire_get_result(BxWire *w) {
    size_t n;
    const char *p = bx_wire_get_data(w, &n);
    return p ? binx_give(p, n) : (binx_result){NULL};
}

// All of it, or 0: the other side is gone.
static int send_all(int fd, struct iovec *v, int n) {
#ifdef MSG_NOSIGNAL
    int flags = MSG_NOSIGNAL;
#else
    int flags = 0; // (SO_NOSIGPIPE, on macOS)
#endif
    while (n > 0) {
        struct msghdr m = {.msg_iov = v, .msg_iovlen = n};
        ssize_t k = sendmsg(fd, &m, flags);
        if (k < 0 && errno == EINTR) continue;
        if (k <= 0) return 0;
        while (n > 0 && (size_t)k >= v->iov_len) k -= (ssize_t)v->iov_len, v++, n--;
        if (n > 0) v->iov_base = (char *)v->iov_base + k, v->iov_len -= (size_t)k;
    }
    return 1;
}

static int read_all(int fd, void *at, size_t n) {
    char *p = at;
    while (n > 0) {
        ssize_t k = read(fd, p, n);
        if (k < 0 && errno == EINTR) continue;
        if (k <= 0) return 0;
        p += k;
        n -= (size_t)k;
    }
    return 1;
}

static int send_wire(int fd, BxWire *w) {
    uint64_t n = w->len;
    struct iovec v[2] = {{&n, 8}, {w->p, w->len}};
    return send_all(fd, v, 2);
}

static int read_wire(int fd, BxWire *w) {
    uint64_t n;
    w->len = w->at = 0;
    if (!read_all(fd, &n, 8)) return 0;
    if (n > w->cap) { // a size no computer has is a helper gone wrong, not a lack of memory
        char *p = n < (uint64_t)1 << 48 ? malloc((size_t)n) : NULL;
        if (!p) return 0;
        bx_wire_done(w);
        w->p = p;
        w->cap = (size_t)n;
    }
    w->len = (size_t)n;
    return read_all(fd, w->p, w->len);
}

static void quiet(int fd) {
    fcntl(fd, F_SETFD, FD_CLOEXEC); // not for the programs `command` starts
#ifdef SO_NOSIGPIPE
    int on = 1;
    setsockopt(fd, SOL_SOCKET, SO_NOSIGPIPE, &on, sizeof on);
#endif
}

// ---- the helper

static _Noreturn void helper(BxCLib *lib, int fd) {
    in_helper = 1;
    bx_cov_file();
    // A crash ends the helper at once: the program says what happened.
    signal(SIGSEGV, SIG_DFL);
    signal(SIGBUS, SIG_DFL);
    bx_sandbox_apply();
    BxWire in, out;
    bx_wire_start(&in);
    bx_wire_start(&out);
    while (read_wire(fd, &in)) {
        out.len = 0;
        lib->serve(&in, &out);
        fflush(stdout);
        if (!send_wire(fd, &out)) break;
    }
    bx_cov_flush();
    _exit(0);
}

// ---- the launcher

static _Noreturn void launch(int line) {
    // Ctrl+C reaches the whole group: the program decides when to end, and
    // the end of its line ends everybody else.
    signal(SIGINT, SIG_IGN);
    signal(SIGTERM, SIG_IGN);
    signal(SIGHUP, SIG_IGN);
    signal(SIGPIPE, SIG_IGN);
    bx_cov_file();
    pid_t *pids = NULL;
    size_t n = 0;
    int32_t id;
    while (read_all(line, &id, sizeof id)) {
        for (size_t i = 0; i < n;) // those that ended
            if (waitpid(pids[i], NULL, WNOHANG) != 0) pids[i] = pids[--n];
            else i++;
        int ends[2];
        if (socketpair(AF_UNIX, SOCK_STREAM, 0, ends) != 0) _exit(1);
        BxCLib *lib = libs;
        while (lib && lib->id != id) lib = lib->next;
        pid_t pid = lib ? fork() : -1;
        if (pid == 0) {
            close(line);
            close(ends[0]);
            helper(lib, ends[1]);
        }
        close(ends[1]);
        if (pid > 0) {
            pid_t *longer = realloc(pids, (n + 1) * sizeof *pids);
            if (!longer) _exit(1);
            pids = longer;
            pids[n++] = pid;
        }
        // The program's end, sent over the line.
        char byte = 0;
        struct iovec v = {&byte, 1};
        union {
            struct cmsghdr h;
            char room[CMSG_SPACE(sizeof(int))];
        } c;
        memset(&c, 0, sizeof c);
        struct msghdr m = {.msg_iov = &v, .msg_iovlen = 1, .msg_control = &c, .msg_controllen = sizeof c};
        struct cmsghdr *h = CMSG_FIRSTHDR(&m);
        h->cmsg_level = SOL_SOCKET;
        h->cmsg_type = SCM_RIGHTS;
        h->cmsg_len = CMSG_LEN(sizeof(int));
        memcpy(CMSG_DATA(h), &ends[0], sizeof(int));
        while (sendmsg(line, &m, 0) < 0 && errno == EINTR) {}
        close(ends[0]);
    }
    // The program ended, and its helpers see that too. C that is still
    // running half a second later is stopped.
    for (int wait = 0; wait < 50 && n > 0; wait++) {
        for (size_t i = 0; i < n;)
            if (waitpid(pids[i], NULL, WNOHANG) != 0) pids[i] = pids[--n];
            else i++;
        if (n > 0) usleep(10000);
    }
    for (size_t i = 0; i < n; i++) kill(pids[i], SIGKILL);
    bx_cov_flush();
    _exit(0);
}

// At the start of a program with isolated C: before threads, connections
// and the sandbox, so what is split off holds nothing of the program's.
void bx_c_helper_start(void) {
    if (!libs) return;
    int ends[2];
    if (socketpair(AF_UNIX, SOCK_STREAM, 0, ends) != 0) bx_fatal("can't start the helper for C code (binx.json: \"c\": \"isolated\")");
    fflush(NULL);
    pid_t pid = fork();
    if (pid < 0) bx_fatal("can't start the helper for C code (binx.json: \"c\": \"isolated\")");
    if (pid == 0) {
        close(ends[0]);
        launch(ends[1]);
    }
    close(ends[1]);
    launcher = ends[0];
    quiet(launcher);
}

// ---- the program

// No helper could be had for the last call of this thread: its C never ran.
static _Thread_local int no_file;

// A line to a new helper for `lib`, or -1.
static int new_helper(const BxCLib *lib) {
    int fd = -1;
    int32_t id = lib->id;
    struct iovec ask = {&id, sizeof id};
    bx_lock(&launcher_lock);
    if (send_all(launcher, &ask, 1)) {
        char byte;
        struct iovec v = {&byte, 1};
        union {
            struct cmsghdr h;
            char room[CMSG_SPACE(sizeof(int))];
        } c;
        struct msghdr m = {.msg_iov = &v, .msg_iovlen = 1, .msg_control = &c, .msg_controllen = sizeof c};
        ssize_t k;
        while ((k = recvmsg(launcher, &m, 0)) < 0 && errno == EINTR) {}
        struct cmsghdr *h = k > 0 ? CMSG_FIRSTHDR(&m) : NULL;
        if (h && h->cmsg_type == SCM_RIGHTS) memcpy(&fd, CMSG_DATA(h), sizeof fd);
        // No number free for its line. macOS then leaves the answer's byte where it is,
        // and the next one to ask, for another package's C perhaps, would take it for
        // its own: every helper after that would be the one before.
        if (k < 0) read_all(launcher, &byte, 1);
        no_file = fd < 0;
    }
    bx_unlock(&launcher_lock);
    if (fd >= 0) quiet(fd);
    return fd;
}

// Sends the call in `w`, and reads its answer into it. 0: the helper ended.
int bx_c_ask(BxCLib *lib, int *fd, BxWire *w) {
    no_file = 0;
    if (!lib->parallel) bx_lock(&lib->lock);
    if (*fd < 0) *fd = new_helper(lib);
    int ok = *fd >= 0 && send_wire(*fd, w) && read_wire(*fd, w);
    if (!ok && *fd >= 0) {
        close(*fd);
        *fd = -1;
    }
    if (!lib->parallel) bx_unlock(&lib->lock);
    return ok;
}

void bx_c_crashed(BxWire *w, const char *who) {
    bx_wire_done(w);
    if (no_file) wrong(who, "can't be called now: too many files are open to start the program it runs in");
    wrong(who, "crashed: it runs in a program of its own, so only this process stops");
}
