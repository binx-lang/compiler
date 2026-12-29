// os.descriptor (std/os.bx): waiting for a file descriptor that the C of a
// package has. The runtime waits on a copy of its number (dup), so the C may
// close its own whenever it wants, and neither end surprises the other.
//
// Nothing is read or written here, and the C need not empty what it reads:
// each wait first asks the system how things are now (poll), and only parks
// when there is nothing. An event of the poller then only means "ask again".

#include "bx.h"
#include "native_glue.h"

#include <errno.h>
#include <fcntl.h>
#include <poll.h>
#include <string.h>
#include <unistd.h>

#ifdef __linux__
#include <sys/epoll.h>
#else
#include <sys/event.h>
#endif

int64_t bx_fd_wait(int64_t fd, int64_t dir);
int64_t bx_fd_register(int64_t fd);
void bx_fd_borrowed(int64_t fd);
int64_t bx_fd_opened(int64_t h);
void bx_acting(int64_t *owner, int64_t *through);

static int ready_now(int fd, int writing) {
    struct pollfd p = {.fd = fd, .events = writing ? POLLOUT : POLLIN};
    int n;
    while ((n = poll(&p, 1, 0)) < 0 && errno == EINTR) {
    }
    return n != 0; // an error too: the C's next read or write says which
}

// Whether the poller takes it: it ends the program for one that it doesn't.
static int can_wait(int fd) {
#ifdef __linux__
    int q = epoll_create1(EPOLL_CLOEXEC);
    struct epoll_event ev = {.events = EPOLLIN};
    int ok = q >= 0 && epoll_ctl(q, EPOLL_CTL_ADD, fd, &ev) == 0;
#else
    int q = kqueue();
    struct kevent ev;
    EV_SET(&ev, fd, EVFILT_READ, EV_ADD, 0, 0, NULL);
    int ok = q >= 0 && kevent(q, &ev, 1, NULL, 0, NULL) == 0;
#endif
    if (q >= 0) close(q);
    // A file on a disk: nothing to wait for, it's always ready.
    return ok || (ready_now(fd, 0) && ready_now(fd, 1));
}

static int64_t refused(const char *why) {
    bx_err_put(bx_tls_worker->current, bx_str_from(why, (int64_t)strlen(why)));
    return -1;
}

int64_t bx_os_descriptor(int64_t fd) {
    int64_t owner, through;
    bx_acting(&owner, &through);
    if (owner > 0 && bx_c_isolated())
        return refused("this package's C runs in a program of its own (\"c\": \"isolated\" in binx.json), so its numbers mean nothing in this one");
    int copy = fd < 0 || fd > INT32_MAX ? -1 : fcntl((int)fd, F_DUPFD_CLOEXEC, 0);
    if (copy < 0) return refused(fd >= 0 && errno == EMFILE ? "too many files are open" : "it isn't open");
    if (!can_wait(copy)) {
        close(copy);
        return refused("the system can't wait for this kind of file");
    }
    bx_fd_register(copy);
    bx_fd_borrowed(copy);
    return bx_fd_opened(bx_fd_handle(copy));
}

// 1: ready. 0: closed. -1: the caller parks, and asks again.
int64_t bx_os_descriptor_ready(int64_t h, int64_t writing) {
    for (;;) {
        int64_t fd = bx_fd_of(h);
        if (fd < 0) return 0;
        if (ready_now((int)fd, writing != 0)) return bx_fd_of(h) == fd;
        if (!bx_fd_wait(fd, writing != 0)) continue;
        if (bx_fd_of(h) != fd) bx_fd_kick(fd); // closed meanwhile
        return -1;
    }
}
