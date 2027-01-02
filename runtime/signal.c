// Signals (std/os.bx `os.signals()`) and graceful shutdown (std/http.bx).
//
// A program that never asks for signals keeps the usual behaviour: SIGTERM
// and Ctrl+C (SIGINT) end it at once. Asking for them (os.signals(), or
// http.serve, which shuts down gracefully) installs a handler that writes
// the signal's number into a pipe per listener; a BinX process waits on
// that pipe like on a socket, so a signal arrives as an ordinary message.
//
// When everybody who listened has been stopped, a signal ends the program
// again, as if nobody had asked.
//
// A second SIGTERM or SIGINT always stops the program at once, so a
// shutdown that hangs never traps anyone.

#include "bx.h"

#include <errno.h>
#include <fcntl.h>
#include <pthread.h>
#include <signal.h>
#include <stdatomic.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>
#include <unistd.h>

int64_t bx_fd_wait(int64_t fd, int64_t dir);
int64_t bx_fd_register(int64_t fd);
void bx_fd_quiet(int64_t fd);
void bx_fd_stop(int64_t fd);
void bx_fd_kick(int64_t fd);
int64_t bx_fd_hold(int64_t h);
void bx_net_close(int64_t h);
void bx_fd_let(void);

// tests/stop_sockets.rs builds the runtime with this, to make a moment that is
// almost never hit last long enough to be hit. Nothing in a real build.
#ifdef BX_STRETCH_WAITS
static void stretch(void) { usleep(3000); }
#else
#define stretch() ((void)0)
#endif

enum { MAX_LISTENERS = 32 };

// Bit masks: which signals a listener wants.
// LOOKS: one of os.signals(), whose process may have ended and left it behind.
enum { SIG_HUP = 1, SIG_INT = 2, SIG_TERM = 4, LOOKS = 8 };
enum { MANY = 8, LOOK = 255 }; // from so many on, each new one asks those to look

static int sig_bit(int signo) {
    return signo == SIGHUP ? SIG_HUP : signo == SIGINT ? SIG_INT : signo == SIGTERM ? SIG_TERM : 0;
}

// One place for each listener: what it wants, the pipe's end to write to, and
// the handle of the end it reads. The process that asked owns that one, so it
// closes when the process is stopped or crashes: then the place is free again.
typedef struct {
    _Atomic int mask; // 0: nobody's yet
    _Atomic int fd;
    _Atomic int64_t reader;
} Listener;

static Listener listener[MAX_LISTENERS];
static _Atomic int listeners; // places used so far; the handler looks at these
static _Atomic int stops;     // SIGINT/SIGTERM received so far
static _Atomic int first_by;  // who sent the first of those: 1 our parent, 2 another
static _Atomic int64_t first_ms;
static _Atomic int passed_on; // that one came a second time already
static pthread_mutex_t sig_lock = PTHREAD_MUTEX_INITIALIZER;
static int installed; // signals with our handler (bits)

// One byte for a listener: 0 when it has just closed. (Its SIGPIPE is blocked
// while the handler runs. macOS sends that to the whole program, so there the
// pipe itself doesn't give it.)
static int tell(int fd, int signo) {
    unsigned char c = (unsigned char)signo;
    if (write(fd, &c, 1) >= 0 || errno != EPIPE) return 1;
#ifdef __linux__
    sigset_t pipe_only;
    struct timespec now = {0, 0};
    sigemptyset(&pipe_only);
    sigaddset(&pipe_only, SIGPIPE);
    sigtimedwait(&pipe_only, NULL, &now);
#endif
    return 0;
}

/*
  A stop that goes to a whole group of programs (Ctrl+C, systemd, `timeout`) reaches this
  one and the `binx run` or `binx guard` that started it, which passes it on: one stop,
  that comes twice. The second counted as "at once", and visitors were cut off. So one
  from our parent and one from somebody else, within a second, are the same; and so are
  any two within a tenth of it (`timeout` sends two), faster than a person asks again.
*/
static int same_stop(const siginfo_t *from) {
    struct timespec t;
    clock_gettime(CLOCK_MONOTONIC, &t);
    int64_t ms = (int64_t)t.tv_sec * 1000 + t.tv_nsec / 1000000;
    int by = from && from->si_pid > 0 && from->si_pid == getppid() ? 1 : 2, none = 0;
    if (atomic_compare_exchange_strong(&first_by, &none, by)) {
        atomic_store(&first_ms, ms);
        return 0;
    }
    int64_t since = ms - atomic_load(&first_ms);
    return since < 100 || (none != by && since < 1000 && !atomic_exchange(&passed_on, 1));
}

// Ends the program as the signal does to any. The system lets process 1, a container's
// first, ignore what it has no handler for, so that one ends by itself.
static void end_by(int signo) {
    bx_io_restore();
    bx_cov_flush();
    if (getpid() == 1) _exit(128 + signo);
    signal(signo, SIG_DFL);
    kill(getpid(), signo);
}

static void on_signal(int signo, siginfo_t *from, void *context) {
    (void)context;
    int saved = errno;
    int bit = sig_bit(signo);
    if (bit != SIG_HUP && same_stop(from)) {
        errno = saved;
        return;
    }
    if (bit != SIG_HUP && atomic_fetch_add(&stops, 1) >= 1) {
        static const char msg[] = "\nbinx: second stop signal: stopping now\n";
        ssize_t w = write(2, msg, sizeof msg - 1);
        (void)w;
        bx_io_restore();
        bx_cov_flush();
        _exit(128 + signo);
    }
    int n = atomic_load(&listeners), heard = 0;
    for (int i = 0; i < n; i++)
        if ((atomic_load(&listener[i].mask) & bit) && bx_fd_of(atomic_load(&listener[i].reader)) >= 0)
            heard |= tell(atomic_load(&listener[i].fd), signo);
    if (!heard) {
        // Everybody who listened has ended: what it does to any program.
        end_by(signo);
    }
    errno = saved;
}

// Starts delivering the signals in `mask` to a new pipe. Returns the pipe's
// read end, -1 if too many listeners exist, or -2 when no file is free for the pipe.
int64_t bx_os_sig_listen(int64_t mask) {
    int p[2];
    if (pipe(p) < 0) return -2;
    for (int i = 0; i < 2; i++) {
        fcntl(p[i], F_SETFL, fcntl(p[i], F_GETFL) | O_NONBLOCK);
        fcntl(p[i], F_SETFD, FD_CLOEXEC);
    }
#ifdef F_SETNOSIGPIPE
    fcntl(p[1], F_SETNOSIGPIPE, 1);
#endif
    pthread_mutex_lock(&sig_lock);
    int n = atomic_load(&listeners), at = 0;
    while (at < n && bx_fd_of(atomic_load(&listener[at].reader)) >= 0) at++;
    if (n >= MANY) {
        for (int i = 0; i < n; i++)
            if ((atomic_load(&listener[i].mask) & LOOKS) && bx_fd_of(atomic_load(&listener[i].reader)) >= 0)
                tell(atomic_load(&listener[i].fd), LOOK);
    }
    if (at == MAX_LISTENERS) {
        pthread_mutex_unlock(&sig_lock);
        close(p[0]);
        close(p[1]);
        return -1;
    }
    bx_fd_register(p[0]);
    bx_fd_quiet(p[0]); // waiting for a signal isn't waiting on the network
    int64_t h = bx_fd_handle(p[0]);
    Listener *l = &listener[at];
    if (at < n) {
        // The same number for the new pipe: a handler that runs right now may
        // have read it already.
        atomic_store(&l->mask, 0);
        dup2(p[1], atomic_load(&l->fd));
        fcntl(atomic_load(&l->fd), F_SETFD, FD_CLOEXEC);
#ifdef F_SETNOSIGPIPE
        fcntl(atomic_load(&l->fd), F_SETNOSIGPIPE, 1);
#endif
        close(p[1]);
    } else {
        atomic_store(&l->fd, p[1]);
    }
    atomic_store(&l->reader, h);
    atomic_store(&l->mask, (int)mask);
    if (at == n) atomic_store(&listeners, n + 1);
    static const int SIGS[3] = {SIGHUP, SIGINT, SIGTERM};
    for (int i = 0; i < 3; i++) {
        int bit = sig_bit(SIGS[i]);
        if ((mask & bit) && !(installed & bit)) {
            struct sigaction sa;
            memset(&sa, 0, sizeof sa);
            sa.sa_sigaction = on_signal;
            sa.sa_flags = SA_RESTART | SA_ONSTACK | SA_SIGINFO; // see bx_alt_stack
            sigemptyset(&sa.sa_mask);
            sigaddset(&sa.sa_mask, SIGPIPE); // see tell
            sigaction(SIGS[i], &sa, NULL);
            installed |= bit;
        }
    }
    pthread_mutex_unlock(&sig_lock);
    return h;
}

// A signal came to the listener `h`, and nobody holds its channel any more: it's as if
// it had never listened. When nobody else does, the signal ends the program.
void bx_os_sig_unheard(int64_t h, int64_t signo) {
    int bit = sig_bit((int)signo);
    bx_net_close(h);
    for (int i = 0; i < atomic_load(&listeners); i++)
        if ((atomic_load(&listener[i].mask) & bit) && bx_fd_of(atomic_load(&listener[i].reader)) >= 0) return;
    end_by((int)signo);
}

// The next signal's number from a listener's pipe; -1 when the caller must
// park and retry (bx_io_wait_needed() says so); 0 when it's closed, since the
// process that asked for it was stopped: no signal will come.
//
// Who asked can be stopped at any moment, and their pipe closed: so every turn
// looks again which descriptor it is, and holds it while it reads. (Looked at
// once, a pipe closed after that gave an error each time: a core kept busy for
// ever, or somebody else's byte, once the number was used again.)
int64_t bx_os_sig_next(int64_t h) {
    for (;;) {
        int64_t fd = bx_fd_hold(h);
        if (fd < 0) return 0;
        unsigned char c;
        ssize_t n = read((int)fd, &c, 1);
        int failed = n < 0 ? errno : 0;
        bx_fd_let();
        if (n == 1) return c;
        if (failed == EINTR) continue;
        stretch();
        if (!bx_fd_wait(fd, 0)) continue;
        if (bx_fd_of(h) != fd) bx_fd_kick(fd); // closed meanwhile
        return -1;
    }
}

// ---------------------------------------------------------------- http shutdown

static _Atomic int64_t http_busy;
static _Atomic int http_draining;

// The process that runs begins to answer a request (1), or is done (-1).
void bx_http_busy(int64_t delta) {
    atomic_fetch_add(&http_busy, delta);
    bx_current()->http_busy = delta > 0;
}

// One crashed, or was stopped, before its answer: no shutdown waits for it.
void bx_http_busy_lost(void) { atomic_fetch_sub(&http_busy, 1); }

int64_t bx_http_busy_count(void) { return atomic_load(&http_busy); }
int64_t bx_http_draining(void) { return atomic_load(&http_draining); }

// Stops accepting on `listener`: the process waiting in accept() wakes up
// and gets none.
void bx_http_drain(int64_t listener) {
    atomic_store(&http_draining, 1);
    int64_t fd = bx_fd_of(listener);
    if (fd >= 0) bx_fd_stop(fd);
}

// ---------------------------------------------------------------- with binx

#ifdef __APPLE__
static int parent_signal;

static void *watch_parent(void *arg) {
    pid_t parent = (pid_t)(intptr_t)arg;
    // Somebody else's child now: the one that started us is gone.
    while (getppid() == parent) usleep(500 * 1000);
    kill(getpid(), parent_signal);
    return NULL;
}
#endif

#ifdef __linux__
static void end_first(int signo) {
    end_by(signo);
}
#endif

// A container's first program (process 1) is asked to stop like any other, but the
// system lets it ignore that as long as it has no handler: `docker stop` waited ten
// seconds, and killed it. So it has one. (os.signals puts its own in that place.)
void bx_first_process(void) {
#ifdef __linux__
    if (getpid() != 1) return;
    static const int SIGS[3] = {SIGHUP, SIGINT, SIGTERM};
    for (int i = 0; i < 3; i++) {
        struct sigaction sa;
        memset(&sa, 0, sizeof sa);
        sa.sa_handler = end_first;
        sa.sa_flags = SA_ONSTACK;
        sigemptyset(&sa.sa_mask);
        sigaction(SIGS[i], &sa, NULL);
    }
#endif
}

// A program that `binx run` or `binx test` started ends when binx does, even
// by `kill -9` (src/child.rs). Linux does it by itself; on macOS binx says who
// it is in BINX_PARENT, "<pid> term" or "<pid> kill", and a thread looks.
// The programs this one starts are not binx's: they don't see the variable.
void bx_parent_watch(void) {
#ifdef __APPLE__
    const char *e = getenv("BINX_PARENT");
    if (!e) return;
    char *how;
    long parent = strtol(e, &how, 10);
    parent_signal = strcmp(how, " kill") ? SIGTERM : SIGKILL;
    unsetenv("BINX_PARENT");
    pthread_t t;
    if (parent > 1 && !pthread_create(&t, NULL, watch_parent, (void *)(intptr_t)parent)) pthread_detach(t);
#endif
}
