// Signals (std/os.bx `os.signals()`) and graceful shutdown (std/http.bx).
//
// A program that never asks for signals keeps the usual behaviour: SIGTERM
// and Ctrl+C (SIGINT) end it at once. Asking for them (os.signals(), or
// http.serve, which shuts down gracefully) installs a handler that writes
// the signal's number into a pipe per listener; a BinX process waits on
// that pipe like on a socket, so a signal arrives as an ordinary message.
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
#include <unistd.h>

int64_t bx_fd_wait(int64_t fd, int64_t dir);
int64_t bx_fd_register(int64_t fd);
void bx_fd_quiet(int64_t fd);
void bx_fd_stop(int64_t fd);

enum { MAX_LISTENERS = 32 };

// Bit masks: which signals a listener wants.
enum { SIG_HUP = 1, SIG_INT = 2, SIG_TERM = 4 };

static int sig_bit(int signo) {
    return signo == SIGHUP ? SIG_HUP : signo == SIGINT ? SIG_INT : signo == SIGTERM ? SIG_TERM : 0;
}

// Filled before the handler can see them (count is published last).
static int listener_fd[MAX_LISTENERS];
static int listener_mask[MAX_LISTENERS];
static _Atomic int listeners;
static _Atomic int stops; // SIGINT/SIGTERM received so far
static pthread_mutex_t sig_lock = PTHREAD_MUTEX_INITIALIZER;
static int installed; // signals with our handler (bits)

static void on_signal(int signo) {
    int saved = errno;
    int bit = sig_bit(signo);
    if (bit != SIG_HUP && atomic_fetch_add(&stops, 1) >= 1) {
        static const char msg[] = "\nbinx: second stop signal: stopping now\n";
        ssize_t w = write(2, msg, sizeof msg - 1);
        (void)w;
        bx_io_restore();
        bx_cov_flush();
        _exit(128 + signo);
    }
    unsigned char c = (unsigned char)signo;
    int n = atomic_load(&listeners);
    for (int i = 0; i < n; i++)
        if (listener_mask[i] & bit) {
            ssize_t w = write(listener_fd[i], &c, 1);
            (void)w;
        }
    errno = saved;
}

// Starts delivering the signals in `mask` to a new pipe. Returns the pipe's
// read end, or -1 if too many listeners exist.
int64_t bx_os_sig_listen(int64_t mask) {
    int p[2];
    if (pipe(p) < 0) return -1;
    for (int i = 0; i < 2; i++) {
        fcntl(p[i], F_SETFL, fcntl(p[i], F_GETFL) | O_NONBLOCK);
        fcntl(p[i], F_SETFD, FD_CLOEXEC);
    }
    pthread_mutex_lock(&sig_lock);
    int n = atomic_load(&listeners);
    if (n == MAX_LISTENERS) {
        pthread_mutex_unlock(&sig_lock);
        close(p[0]);
        close(p[1]);
        return -1;
    }
    listener_fd[n] = p[1];
    listener_mask[n] = (int)mask;
    atomic_store(&listeners, n + 1);
    static const int SIGS[3] = {SIGHUP, SIGINT, SIGTERM};
    for (int i = 0; i < 3; i++) {
        int bit = sig_bit(SIGS[i]);
        if ((mask & bit) && !(installed & bit)) {
            struct sigaction sa;
            memset(&sa, 0, sizeof sa);
            sa.sa_handler = on_signal;
            sa.sa_flags = SA_RESTART | SA_ONSTACK; // see bx_alt_stack
            sigemptyset(&sa.sa_mask);
            sigaction(SIGS[i], &sa, NULL);
            installed |= bit;
        }
    }
    pthread_mutex_unlock(&sig_lock);
    bx_fd_register(p[0]);
    bx_fd_quiet(p[0]); // waiting for a signal isn't waiting on the network
    return bx_fd_handle(p[0]);
}

// The next signal's number from a listener's pipe; -1 when the caller must
// park and retry (bx_io_wait_needed() says so).
int64_t bx_os_sig_next(int64_t h) {
    int64_t fd = bx_fd_of(h);
    if (fd < 0) return 0; // closed: no signal will come
    for (;;) {
        unsigned char c;
        ssize_t n = read((int)fd, &c, 1);
        if (n == 1) return c;
        if (n < 0 && errno == EINTR) continue;
        if (!bx_fd_wait(fd, 0)) continue;
        return -1;
    }
}

// ---------------------------------------------------------------- http shutdown

static _Atomic int64_t http_busy;
static _Atomic int http_draining;

void bx_http_busy(int64_t delta) { atomic_fetch_add(&http_busy, delta); }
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
