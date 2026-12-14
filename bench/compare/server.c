// Same minimal HTTP as the BinX and Go raw servers, in plain C: one kqueue
// event loop per CPU core (SO_REUSEPORT), non-blocking sockets. This is how
// fast C servers are written; C has no lightweight processes.
#include <errno.h>
#include <fcntl.h>
#include <netinet/in.h>
#include <netinet/tcp.h>
#include <pthread.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/event.h>
#include <sys/socket.h>
#include <unistd.h>

#define PORT 8086

static const char *route(const char *path, size_t n, size_t *len) {
    static const char ok[] = "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 42\r\n\r\n"
                             "{\"message\":\"Hello from BinX!\",\"version\":1}";
    static const char health[] = "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 15\r\n\r\n"
                                 "{\"status\":\"ok\"}";
    static const char missing[] = "HTTP/1.1 404 Not Found\r\nContent-Type: application/json\r\nContent-Length: 22\r\n\r\n"
                                  "{\"status\":\"not found\"}";
    if (n == 1 && path[0] == '/') { *len = sizeof ok - 1; return ok; }
    if (n == 7 && memcmp(path, "/health", 7) == 0) { *len = sizeof health - 1; return health; }
    *len = sizeof missing - 1;
    return missing;
}

static void *worker(void *arg) {
    (void)arg;
    int ls = socket(AF_INET, SOCK_STREAM, 0), one = 1;
    setsockopt(ls, SOL_SOCKET, SO_REUSEADDR, &one, sizeof one);
    setsockopt(ls, SOL_SOCKET, SO_REUSEPORT, &one, sizeof one);
    struct sockaddr_in a = {.sin_family = AF_INET, .sin_port = htons(PORT), .sin_addr.s_addr = htonl(INADDR_ANY)};
    if (bind(ls, (struct sockaddr *)&a, sizeof a) || listen(ls, 4096)) { perror("listen"); exit(1); }
    fcntl(ls, F_SETFL, O_NONBLOCK);
    int kq = kqueue();
    struct kevent ev;
    EV_SET(&ev, ls, EVFILT_READ, EV_ADD, 0, 0, NULL);
    kevent(kq, &ev, 1, NULL, 0, NULL);
    struct kevent evs[256];
    static __thread char buf[65536];
    for (;;) {
        int n = kevent(kq, NULL, 0, evs, 256, NULL);
        for (int i = 0; i < n; i++) {
            int fd = (int)evs[i].ident;
            if (fd == ls) {
                int c;
                while ((c = accept(ls, NULL, NULL)) >= 0) {
                    fcntl(c, F_SETFL, O_NONBLOCK);
                    setsockopt(c, IPPROTO_TCP, TCP_NODELAY, &one, sizeof one);
                    EV_SET(&ev, c, EVFILT_READ, EV_ADD, 0, 0, NULL);
                    kevent(kq, &ev, 1, NULL, 0, NULL);
                }
                continue;
            }
            ssize_t r = read(fd, buf, sizeof buf);
            if (r <= 0) {
                if (r < 0 && errno == EAGAIN) continue;
                close(fd);
                continue;
            }
            // "GET /path HTTP/1.1": the path is between the first two spaces.
            char *sp1 = memchr(buf, ' ', (size_t)r);
            char *sp2 = sp1 ? memchr(sp1 + 1, ' ', (size_t)(buf + r - sp1 - 1)) : NULL;
            if (!sp2) { close(fd); continue; }
            size_t len;
            const char *resp = route(sp1 + 1, (size_t)(sp2 - sp1 - 1), &len);
            if (write(fd, resp, len) < 0) close(fd);
        }
    }
    return NULL;
}

int main(void) {
    long n = sysconf(_SC_NPROCESSORS_ONLN);
    pthread_t t;
    for (long i = 1; i < n; i++) pthread_create(&t, NULL, worker, NULL);
    worker(NULL);
}
