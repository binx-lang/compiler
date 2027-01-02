/*
  Unix sockets: connections between programs of one computer, for std/net.bx.
  They have the path of a file instead of an address and a port.

  Only opening them is different: once open, they are read, written and
  closed as TCP's (runtime.c).

  Who may open one: strict_network lists them one by one ("unix:/run/shop.sock",
  hosts.c), and the sandbox never allows any, because the program behind one
  (Docker's, say) can often do what this one may not.
*/

#include "bx.h"

#include <errno.h>
#include <fcntl.h>
#include <limits.h>
#include <pthread.h>
#include <signal.h>
#include <stdatomic.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/file.h>
#include <sys/socket.h>
#include <sys/stat.h>
#include <sys/un.h>
#include <unistd.h>

// What a function gives instead of a socket. (std/net.bx, unix_failure)
enum { FAILED = -1, BUSY = -2, NOT_A_PATH = -3, IN_USE = -4, REFUSED = -5 };

int bx_unix_allowed(const char *path); // hosts.c
const char *bx_act_why(void);          // acts.c
int bx_simnet_active(void);            // simnet.c
int bx_full_path(const char *p, char *out, size_t cap); // traps.c
void bx_trap_file(const char *p);
int64_t bx_fd_hold(int64_t h);         // sched.c
void bx_fd_let(void);
void bx_unix_closed(int64_t fd);

#ifdef __APPLE__
#define OR_BUSY ", or is too busy"
#else
#define OR_BUSY ""
#endif

static int64_t because(int64_t what, const char *why) {
    BxProc *p = bx_tls_worker ? bx_tls_worker->current : NULL;
    if (p) bx_err_say(p, why, (int64_t)strlen(why));
    return what;
}

static int unix_socket(void) {
#if defined(__linux__)
    return socket(AF_UNIX, SOCK_STREAM | SOCK_NONBLOCK | SOCK_CLOEXEC, 0);
#else
    int fd = socket(AF_UNIX, SOCK_STREAM, 0);
    if (fd < 0) return fd;
    fcntl(fd, F_SETFD, FD_CLOEXEC);
    fcntl(fd, F_SETFL, fcntl(fd, F_GETFL) | O_NONBLOCK);
    int on = 1;
    setsockopt(fd, SOL_SOCKET, SO_NOSIGPIPE, &on, sizeof on);
    return fd;
#endif
}

// `path` from the root, into `full`; and into `a`, as the system takes it.
// 0 and the reason when it can't be one.
static int address(const BxStr *path, char *full, size_t cap, struct sockaddr_un *a) {
    memset(a, 0, sizeof *a);
    a->sun_family = AF_UNIX;
    if (path->len == 0 || memchr(path->data, 0, (size_t)path->len)) {
        because(0, "it isn't the path of a file");
        return 0;
    }
    char text[PATH_MAX];
    int64_t len = path->len < (int64_t)sizeof text ? path->len : (int64_t)sizeof text - 1;
    memcpy(text, path->data, (size_t)len);
    text[len] = 0;
    // The system gets the path that is compared, without `..`: a link on the
    // way could make it another file. A short one from the program's folder
    // stays as it is when the whole one doesn't fit.
    int whole = len == path->len && bx_full_path(text, full, cap);
    if (whole && strlen(full) < sizeof a->sun_path) strcpy(a->sun_path, full);
    else if (whole && len < (int64_t)sizeof a->sun_path && !strstr(text, "..")) strcpy(a->sun_path, text);
    else {
        char why[100];
        snprintf(why, sizeof why, "the path is too long: the system takes at most %d bytes", (int)sizeof a->sun_path - 1);
        because(0, why);
        return 0;
    }
    bx_trap_file(a->sun_path);
    return 1;
}

// May the program use it? strict_network, and what each package may do.
static int allowed(int kind, const char *full) {
    if (kind == ACT_CONNECT && !bx_unix_allowed(full)) {
        because(0, "binx.json's \"strict_network\" doesn't list it");
        return 0;
    }
    char what[PATH_MAX * 2 + 8];
    snprintf(what, sizeof what, "unix:%s", full);
    if (bx_act(kind, what)) return 1;
    because(0, bx_act_why());
    return 0;
}

static int64_t no_socket(int e) {
    // Only the sandbox refuses the socket itself.
    if (e == EPERM || e == EACCES) return because(REFUSED, "the sandbox keeps the program away from other programs' sockets");
    return because(FAILED, strerror(e));
}

static int is_socket(const char *path) {
    struct stat s;
    return stat(path, &s) == 0 && S_ISSOCK(s.st_mode);
}

// ---------------------------------------------------------------- connecting

// A connection to whoever listens at `path`. BUSY: too many wait there
// already, and a moment later it may work.
int64_t bx_unix_connect(const BxStr *path) {
    struct sockaddr_un a;
    char full[PATH_MAX * 2];
    if (!address(path, full, sizeof full, &a)) return NOT_A_PATH;
    if (!allowed(ACT_CONNECT, full)) return REFUSED;
    if (bx_simnet_active()) return because(FAILED, "a simulated network has no Unix sockets");
    signal(SIGPIPE, SIG_IGN);
    int fd = unix_socket();
    if (fd < 0) return no_socket(errno);
    int r;
    do r = connect(fd, (struct sockaddr *)&a, sizeof a);
    while (r < 0 && errno == EINTR);
    if (r < 0 && errno != EINPROGRESS) {
        int e = errno;
        close(fd);
        if (e == EAGAIN) return because(BUSY, "too many programs wait for it already");
        if (e == EPERM) return no_socket(e); // macOS: the sandbox
        if (e == EACCES) return because(REFUSED, "this program may not use it (the file's permissions say who may)");
        if (e == ENOENT) return because(FAILED, "there is no such file: nothing listens there, or not yet");
        if (!is_socket(full)) return because(FAILED, "it's a file, but not a socket");
        // macOS says the same of a program that is too busy.
        if (e == ECONNREFUSED) return because(FAILED, "nobody answers: the program that listened there has ended" OR_BUSY);
        return because(FAILED, strerror(e));
    }
    bx_fd_register(fd);
    bx_fd_outside(fd, full, 0);
    return bx_fd_opened(bx_fd_handle(fd));
}

// ---------------------------------------------------------------- listening

// The files of the sockets this program listens on, to remove each when it
// closes: only if it's still the same file.
typedef struct Mine {
    int64_t fd;
    dev_t dev;
    ino_t ino;
    struct Mine *next;
    char path[];
} Mine;

static Mine *mine;
static atomic_int how_many;
static pthread_mutex_t mine_lock = PTHREAD_MUTEX_INITIALIZER;

static void remember(int64_t fd, const char *path) {
    struct stat s;
    if (lstat(path, &s) != 0) return;
    size_t n = strlen(path) + 1;
    Mine *m = malloc(sizeof *m + n);
    if (!m) bx_fatal("out of memory");
    m->fd = fd;
    m->dev = s.st_dev;
    m->ino = s.st_ino;
    memcpy(m->path, path, n);
    pthread_mutex_lock(&mine_lock);
    m->next = mine;
    mine = m;
    atomic_fetch_add(&how_many, 1);
    pthread_mutex_unlock(&mine_lock);
}

// `fd` is about to close: every socket comes by here, so it costs one look
// at a number when there are none.
void bx_unix_closed(int64_t fd) {
    if (atomic_load_explicit(&how_many, memory_order_relaxed) == 0) return;
    pthread_mutex_lock(&mine_lock);
    Mine **at = &mine;
    while (*at && (*at)->fd != fd) at = &(*at)->next;
    Mine *m = *at;
    if (m) {
        *at = m->next;
        atomic_fetch_sub(&how_many, 1);
    }
    pthread_mutex_unlock(&mine_lock);
    if (!m) return;
    struct stat s;
    if (lstat(m->path, &s) == 0 && s.st_dev == m->dev && s.st_ino == m->ino) unlink(m->path);
    free(m);
}

// Does a program have the socket at `a`? 1 yes, 0 no: the one that made it has ended,
// -1: can't ask (errno).
//
// Asked with a socket for single messages, which nobody here listens with: the system
// answers "another kind" as long as the program lives, and "refused" once it has ended.
// A usual connection is also refused, on macOS, by a server whose queue is full.
static int answers(const struct sockaddr_un *a) {
    int fd = socket(AF_UNIX, SOCK_DGRAM, 0);
    if (fd < 0) return -1;
    int r = connect(fd, (const struct sockaddr *)a, sizeof *a), e = errno;
    close(fd);
    return r == 0 || e != ECONNREFUSED;
}

// Two programs that start at once must not each take the file the other has
// just made: the folder is locked meanwhile. Without a lock (a folder it
// can't read, a system without them) it goes on.
static int lock_folder(const char *full) {
    char dir[PATH_MAX * 2];
    snprintf(dir, sizeof dir, "%s", full);
    char *slash = strrchr(dir, '/');
    if (slash) slash[slash == dir] = 0;
    int fd = open(dir, O_RDONLY | O_CLOEXEC);
    if (fd < 0) return -1;
    for (int i = 0; i < 100 && flock(fd, LOCK_EX | LOCK_NB) != 0 && errno == EWOULDBLOCK; i++) usleep(10000);
    return fd;
}

static int64_t bound(int fd, const struct sockaddr_un *a, const char *full, int64_t mode) {
    struct stat s;
    if (lstat(full, &s) == 0) {
        if (!S_ISSOCK(s.st_mode)) return because(NOT_A_PATH, "there is a file with that name already, and it isn't a socket");
        int there = answers(a);
        if (there < 0) return because(FAILED, strerror(errno));
        if (there) return because(IN_USE, "another program listens there");
        unlink(full); // left by one that was stopped at once
    }
    if (bind(fd, (const struct sockaddr *)a, sizeof *a) < 0) {
        int e = errno;
        if (e == EACCES || e == EPERM || e == EROFS) return because(REFUSED, "this program may not make files in that folder");
        if (e == ENOENT || e == ENOTDIR) return because(FAILED, "its folder doesn't exist");
        return because(FAILED, strerror(e));
    }
    // Nobody can connect before `listen`, so nobody gets in before this.
    if (chmod(full, (mode_t)mode) < 0 || listen(fd, 4096) < 0) {
        int e = errno;
        unlink(full);
        return because(FAILED, strerror(e));
    }
    return 0;
}

int64_t bx_unix_listen(const BxStr *path, int64_t mode) {
    struct sockaddr_un a;
    char full[PATH_MAX * 2];
    if (!address(path, full, sizeof full, &a)) return NOT_A_PATH;
    if (!allowed(ACT_LISTEN, full)) return REFUSED;
    if (bx_simnet_active()) return because(FAILED, "a simulated network has no Unix sockets");
    signal(SIGPIPE, SIG_IGN);
    int fd = unix_socket();
    if (fd < 0) return no_socket(errno);
    int folder = lock_folder(full);
    int64_t why = bound(fd, &a, full, mode);
    if (why == 0) remember(fd, full);
    if (folder >= 0) close(folder);
    if (why < 0) {
        close(fd);
        return why;
    }
    bx_fd_register(fd);
    return bx_fd_opened(bx_fd_handle(fd));
}

// The number of the user whose program is at the other end; -1 when it isn't
// a Unix socket, or it's gone.
int64_t bx_unix_user(int64_t h) {
    int64_t fd = bx_fd_hold(h), user = -1;
    struct sockaddr_storage a;
    socklen_t n = sizeof a;
    if (fd >= 0 && !bx_simnet_active() && getsockname((int)fd, (struct sockaddr *)&a, &n) == 0 && a.ss_family == AF_UNIX) {
#if defined(__linux__)
        struct { pid_t pid; uid_t uid; gid_t gid; } who;
        socklen_t len = sizeof who;
        if (getsockopt((int)fd, SOL_SOCKET, SO_PEERCRED, &who, &len) == 0 && who.uid != (uid_t)-1) user = (int64_t)who.uid;
#else
        uid_t uid;
        gid_t gid;
        if (getpeereid((int)fd, &uid, &gid) == 0) user = (int64_t)uid;
#endif
    }
    bx_fd_let();
    return user;
}
