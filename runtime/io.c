// The program's input, its two outputs and the terminal (std/io.bx).
//
// The input (descriptor 0) belongs to whoever started the program too: a
// shell, or another program reading the same pipe. So it's never made
// non-blocking, which would change it for them as well. Instead, `more` asks
// first whether something is there, and the process waits for it as for a
// socket, while others run.
//
// Any number of processes may read. What one reads is taken whole (a line, a
// key, a block) under `in_lock`, so two of them never get halves of a line.

#include "bx.h"

#include <errno.h>
#include <fcntl.h>
#include <pthread.h>
#include <signal.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/ioctl.h>
#include <sys/select.h>
#include <sys/stat.h>
#include <termios.h>
#include <unistd.h>

#ifdef __APPLE__
#include <sys/event.h>
#else
#include <sys/epoll.h>
#endif

int bx_sim_on(void); // sched.c
int64_t bx_fd_wait(int64_t fd, int64_t dir);
void bx_fd_register_for_all(int64_t fd);
void bx_io_failed(const char *what, const char *path, int e); // fs.c
void bx_io_no_error(void);

// Started with its input or an output closed (`app <&-`), a program would
// give that number to the first file or socket it opens, and then read it as
// its input or print into it. As Rust does, it gets an empty one instead.
__attribute__((constructor)) static void fill_the_gaps(void) {
    for (int fd = 0; fd < 3; fd++)
        if (fcntl(fd, F_GETFD) < 0 && open("/dev/null", O_RDWR) < 0) return;
}

static bx_lock_t in_lock;
static unsigned char *in;             // in[in_pos..in_len] was read and nobody took it yet
static size_t in_pos, in_len, in_cap;
static int in_eof;
static int in_watch; // how to wait for more: 0 not known yet, 1 as a socket, 2 by asking again

// Can the system tell when descriptor 0 has something? For a terminal and a
// pipe yes, but macOS can't for the name /dev/tty (`app < /dev/tty`).
static int can_watch(void) {
    int ok = 0;
#ifdef __APPLE__
    int q = kqueue();
    struct kevent ev;
    EV_SET(&ev, 0, EVFILT_READ, EV_ADD | EV_CLEAR, 0, 0, NULL);
    ok = q >= 0 && kevent(q, &ev, 1, NULL, 0, NULL) == 0;
#else
    int q = epoll_create1(EPOLL_CLOEXEC);
    struct epoll_event ev = {.events = EPOLLIN};
    ok = q >= 0 && epoll_ctl(q, EPOLL_CTL_ADD, 0, &ev) == 0;
#endif
    if (q >= 0) close(q);
    return ok;
}

// Must the caller sleep a little and ask again, instead of parking?
int64_t bx_io_asks_again(void) { return __atomic_load_n(&in_watch, __ATOMIC_RELAXED) == 2; }

enum { MORE = 1, END = 0, FAILED = -1, WAIT = -2 };

// Reads more into the buffer. WAIT: nothing is there yet, and the process is
// registered to be woken when it is (or asks again, see above).
static int more(void) {
    if (in_eof) return END;
    if (in_pos > 0) {
        memmove(in, in + in_pos, in_len - in_pos);
        in_len -= in_pos;
        in_pos = 0;
    }
    if (in_len == in_cap) {
        in_cap = in_cap ? 2 * in_cap : 65536;
        in = realloc(in, in_cap);
        if (!in) bx_fatal("out of memory");
    }
    for (;;) {
        fd_set set;
        FD_ZERO(&set);
        FD_SET(0, &set);
        struct timeval now = {0, 0};
        // (Under a seed there's one worker and no real waiting: it reads.)
        if (!bx_sim_on() && select(1, &set, NULL, NULL, &now) == 0) {
            if (!in_watch) {
                __atomic_store_n(&in_watch, can_watch() ? 1 : 2, __ATOMIC_RELAXED);
                if (in_watch == 1) bx_fd_register_for_all(0);
            }
            if (in_watch == 2 || bx_fd_wait(0, 0)) return WAIT;
            continue; // it came meanwhile
        }
        ssize_t n = read(0, in + in_len, in_cap - in_len);
        if (n > 0) {
            in_len += (size_t)n;
            return MORE;
        }
        if (n < 0 && errno == EINTR) continue;
        if (n < 0) {
            bx_io_failed("read", "the input", errno);
            return FAILED;
        }
        in_eof = 1;
        return END;
    }
}

static BxStr *take(size_t n) {
    BxStr *s = bx_str_from((char *)in + in_pos, (int64_t)n);
    in_pos += n;
    return s;
}

// The next line, without its ending. NULL: the end, an error
// (bx_os_failed), or nothing yet: bx_io_not_yet says which.
// (std/io.bx asks right after, before anything that could move the process
// to another thread.)
static _Thread_local int in_waiting;
// The line there was isn't text: it's passed, and the next one can be read.
static _Thread_local int in_not_text;
int64_t bx_io_not_text(void) { return in_not_text; }
int bx_utf8_valid(const unsigned char *p, int64_t n); // runtime.c
int64_t bx_io_not_yet(void) { return in_waiting; }

static BxStr *line(void) {
    size_t seen = 0;
    for (;;) {
        unsigned char *nl = in_len > in_pos + seen ? memchr(in + in_pos + seen, '\n', in_len - in_pos - seen) : NULL;
        size_t n = nl ? (size_t)(nl - in) - in_pos : in_len - in_pos;
        if (!nl) {
            seen = n;
            int r = more();
            if (r == MORE) continue;
            in_waiting = r == WAIT;
            if (r != END || n == 0) return NULL;
        }
        int cr = n > 0 && in[in_pos + n - 1] == '\r';
        int64_t size = (int64_t)(n - (size_t)cr);
        in_not_text = !bx_utf8_valid(in + in_pos, size);
        BxStr *s = in_not_text ? NULL : bx_str_from((char *)in + in_pos, size);
        in_pos += n + (nl != NULL);
        return s;
    }
}

BxStr *bx_io_line(void) {
    bx_io_no_error();
    in_waiting = in_not_text = 0;
    bx_lock(&in_lock);
    BxStr *s = line();
    bx_unlock(&in_lock);
    return s;
}

// Up to `max` bytes, as soon as there are any.
BxStr *bx_io_block(int64_t max) {
    bx_io_no_error();
    in_waiting = 0;
    bx_lock(&in_lock);
    BxStr *s = NULL;
    int r = in_len > in_pos ? MORE : more();
    if (r == MORE) s = take(in_len - in_pos < (size_t)max ? in_len - in_pos : (size_t)max);
    in_waiting = r == WAIT;
    bx_unlock(&in_lock);
    return s;
}

// How many bytes the key at the start of `p` takes, 0 if more must come. A
// letter takes 1 to 4 (UTF-8), an arrow or a function key ESC, [ or O, and
// up to its last letter. The terminal sends those at once, so an ESC alone
// is the Escape key.
static size_t key_size(const unsigned char *p, size_t n) {
    if (p[0] == 27 && n > 1) {
        if (p[1] != '[' && p[1] != 'O') { // Alt and a letter
            size_t letter = p[1] == 27 ? 1 : key_size(p + 1, n - 1);
            return letter ? 1 + letter : 0;
        }
        if (p[1] == '[' && n > 2 && p[2] == '[') return n > 3 ? 4 : n; // F1 to F5 on Linux's own console
        for (size_t i = 2; i < n; i++)
            if (p[i] >= 0x40 && p[i] <= 0x7E) return i + 1;
        return n; // cut short: what there is of it
    }
    size_t size = p[0] >= 0xF0 ? 4 : p[0] >= 0xE0 ? 3 : p[0] >= 0xC0 ? 2 : 1;
    // A byte of an old encoding looks like the first of a longer letter: it must not take
    // the keys typed after it, Ctrl+C for one.
    for (size_t i = 1; i < size && i < n; i++)
        if ((p[i] & 0xC0) != 0x80) return 1;
    return size <= n ? size : 0;
}

BxStr *bx_io_key(void) {
    bx_io_no_error();
    in_waiting = 0;
    bx_lock(&in_lock);
    BxStr *s = NULL;
    for (;;) {
        size_t n = in_len - in_pos, size = n ? key_size(in + in_pos, n) : 0;
        if (size) {
            s = take(size);
            break;
        }
        int r = more();
        if (r == MORE) continue;
        in_waiting = r == WAIT;
        if (r == END && n) s = take(n); // the input ended in the middle of a letter
        break;
    }
    bx_unlock(&in_lock);
    return s;
}

// ---------------------------------------------------------------- the outputs

// Text or bytes to the output (1) or the error output (2), at once and
// without a new line. What was printed before goes out first.
void bx_io_write(int64_t to, const BxStr *s) {
    bx_out((int)to, s->data, (size_t)s->len);
}

// ---------------------------------------------------------------- the terminal

int64_t bx_io_is_terminal(int64_t fd) { return isatty((int)fd); }

// columns * 2^32 + rows of the terminal the program shows itself in, or 0.
int64_t bx_io_size(void) {
    static const int TRY[] = {1, 2, 0};
    for (int i = 0; i < 3; i++) {
        struct winsize w;
        if (ioctl(TRY[i], TIOCGWINSZ, &w) == 0 && w.ws_col > 0) return (int64_t)w.ws_col << 32 | w.ws_row;
    }
    return 0;
}

// How the terminal was before the program changed it. It's put back when the
// program ends, however it does: the user's shell would be left silent.
static struct termios before;
static volatile sig_atomic_t changed; // the mode it's in now (bx_io_mode)
static int saved; // `before` is known, and the ends below are watched
static bx_lock_t tty_lock;

static void put_back(void) {
    if (!changed) return;
    tcsetattr(0, TCSANOW, &before);
    changed = 0; // only now: a program that ends in between puts it back too
}

// The program ends. Another process may be changing the mode in this very
// moment: it's waited for, and the lock is kept, so nobody changes it again.
// (A signal may have come to the thread that has the lock: it can't go on, so
// the wait ends after 50 ms.)
void bx_io_restore(void) {
    static volatile sig_atomic_t over;
    for (int i = 0; !over && !bx_trylock(&tty_lock) && i < 500; i++) {
        struct timespec nap = {0, 100000};
        nanosleep(&nap, NULL);
    }
    over = 1;
    put_back();
}

// Ctrl+C and the like: put it back, and end as the program would have.
static void on_end(int signo) {
    bx_io_restore();
    signal(signo, SIG_DFL);
    raise(signo);
}

static void watch_ends(void) {
    static const int ENDS[] = {SIGINT, SIGTERM, SIGHUP, SIGQUIT};
    atexit(bx_io_restore);
    for (int i = 0; i < 4; i++) {
        struct sigaction now, ours;
        // A program that handles it already (os.signals) decides.
        if (sigaction(ENDS[i], NULL, &now) != 0 || now.sa_handler != SIG_DFL) continue;
        memset(&ours, 0, sizeof ours);
        ours.sa_handler = on_end;
        ours.sa_flags = SA_ONSTACK;
        sigemptyset(&ours.sa_mask);
        sigaction(ENDS[i], &ours, NULL);
    }
}

// 0: as it was. 1: lines, but nothing typed is shown (a password). 2: each
// key at once, nothing shown; Ctrl+C still ends the program. 3: the same,
// and Ctrl+C is a key too. 0 when the input isn't a terminal.
int64_t bx_io_mode(int64_t mode) {
    if (!isatty(0)) return 0;
    bx_lock(&tty_lock);
    if (!saved && tcgetattr(0, &before) == 0) {
        saved = 1;
        watch_ends();
    }
    if (mode == 0) {
        put_back();
    } else {
        struct termios t = before;
        t.c_lflag &= ~(tcflag_t)ECHO;
        if (mode == 1) t.c_lflag |= ECHONL; // Enter still goes to the next line
        if (mode >= 2) {
            t.c_lflag &= ~(tcflag_t)(ICANON | IEXTEN);
            t.c_iflag &= ~(tcflag_t)(IXON | ICRNL);
            t.c_cc[VMIN] = 1;
            t.c_cc[VTIME] = 0;
        }
        if (mode == 3) t.c_lflag &= ~(tcflag_t)ISIG;
        changed = (sig_atomic_t)mode;
        tcsetattr(0, TCSANOW, &t);
    }
    bx_unlock(&tty_lock);
    return 1;
}

int64_t bx_io_mode_now(void) { return changed; }

// Has io.pretend been called? Only then is it worth looking whether this
// process is one that pretends: a program that doesn't reads 25% faster.
int64_t bx_io_pretends(int64_t now) {
    static _Atomic int64_t pretends;
    if (now) pretends = 1;
    return pretends;
}
