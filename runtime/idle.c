/*
  idle.c: the web client's connections between two requests (std/http.bx).

  A connection whose answer is over stays open for the next request to the same
  server, whichever process makes it. Three things end one that nobody asks for:
  its time (50 seconds, looked at by the scheduler's monitor), its number (a
  quarter of the files the program may have open: the oldest goes first), and
  whatever the server does with it.

  They are kept here, not in a channel with a name, so that no other code can
  take one, or stop the client by using its name.
*/

#include <pthread.h>
#include <stdlib.h>
#include <string.h>
#include <sys/resource.h>
#include <sys/socket.h>
#include <errno.h>

#include "bx.h"

int64_t bx_time_now_ms(void);
int64_t bx_fd_hold(int64_t h);
void bx_fd_let(void);
void bx_fd_nobodys(int64_t h); // sched.c
void bx_fd_mine(int64_t h);
extern int64_t (*bx_idle_look)(void); // sched.c: called now and then
int64_t bx_tls_quiet(int64_t session); // tls.c
int64_t bx_tls_socket_of(int64_t session);
void bx_ssl_close(int64_t session);
void bx_ssl_client_free(int64_t config);
void bx_net_close(int64_t h);
int bx_simnet_is(int64_t fd);
int bx_simnet_ready(int64_t fd);
int32_t bx_sim_node_current(void);

typedef struct Kept {
    struct Kept *below, *above;   // by age: `above` was kept later
    struct Kept *next;            // in its bucket, the latest first
    int64_t conn, config, since;  // a socket's handle, or a session's when `secure`
    int secure;
    int32_t node; // in a seeded run: the simulated machine it's on
    uint32_t bucket;
    int64_t len;
    char key[];
} Kept;

enum { BUCKETS = 1024 };
static pthread_mutex_t lock = PTHREAD_MUTEX_INITIALIZER;
static Kept *buckets[BUCKETS], *oldest, *latest;
static int64_t count, most = -1, lasts = 50000;
static _Atomic int64_t next_end; // when the oldest one's time is over; 0: there is none

static uint32_t bucket_of(const BxStr *key) {
    uint64_t h = 1469598103934665603ULL;
    for (int64_t i = 0; i < key->len; i++) h = (h ^ (unsigned char)key->data[i]) * 1099511628211ULL;
    return (uint32_t)(h >> 32) % BUCKETS;
}

static int64_t most_now(void) {
    if (most >= 0) return most;
    struct rlimit r;
    if (getrlimit(RLIMIT_NOFILE, &r) != 0 || r.rlim_cur == RLIM_INFINITY || r.rlim_cur > 65536) return 16384;
    return (int64_t)r.rlim_cur / 4;
}

// With the lock held: takes `k` out of the lists.
static void take_out(Kept *k) {
    Kept **at = &buckets[k->bucket];
    while (*at != k) at = &(*at)->next;
    *at = k->next;
    if (k->below) k->below->above = k->above;
    else oldest = k->above;
    if (k->above) k->above->below = k->below;
    else latest = k->below;
    count--;
    atomic_store(&next_end, oldest ? oldest->since + lasts : 0);
}

static void finish(Kept *k) {
    if (k->secure) {
        bx_ssl_close(k->conn);
        bx_ssl_client_free(k->config);
    } else bx_net_close(k->conn);
    free(k);
}

// Closes those whose time is over, and the oldest of too many.
static void sweep(void) {
    for (;;) {
        int64_t now = bx_time_now_ms();
        pthread_mutex_lock(&lock);
        Kept *k = oldest;
        if (k && now - k->since < lasts && count <= most_now()) k = NULL;
        if (k) take_out(k);
        pthread_mutex_unlock(&lock);
        if (!k) return;
        finish(k);
    }
}

// Gives how long until there is something to do, in ms; -1: nothing.
static int64_t look(void) {
    int64_t end = atomic_load(&next_end), now = end ? bx_time_now_ms() : 0;
    if (end && now >= end) {
        sweep();
        end = atomic_load(&next_end);
    }
    return !end ? -1 : end > now ? end - now : 0;
}

// The answer on this connection is over: it's kept for the next request with
// the same key.
void bx_http_idle_keep(const BxStr *key, int64_t secure, int64_t conn, int64_t config) {
    Kept *k = malloc(sizeof *k + (size_t)key->len);
    if (!k) bx_fatal("out of memory");
    *k = (Kept){.conn = conn, .config = config, .secure = (int)secure, .node = bx_sim_node_current(), .bucket = bucket_of(key), .len = key->len};
    memcpy(k->key, key->data, (size_t)key->len);
    bx_fd_nobodys(secure ? bx_tls_socket_of(conn) : conn);
    k->since = bx_time_now_ms();
    pthread_mutex_lock(&lock);
    k->next = buckets[k->bucket];
    buckets[k->bucket] = k;
    k->below = latest;
    if (latest) latest->above = k;
    else oldest = k;
    latest = k;
    count++;
    int first = count == 1, many = count > most_now();
    atomic_store(&next_end, oldest->since + lasts);
    pthread_mutex_unlock(&lock);
    if (first) __atomic_store_n(&bx_idle_look, look, __ATOMIC_RELEASE);
    if (many) sweep();
}

// Open, and with nothing to read: what a server sends between two requests is
// nobody's answer.
static int quiet(Kept *k) {
    if (k->secure) return (int)bx_tls_quiet(k->conn);
    int64_t fd = bx_fd_hold(k->conn);
    int ok = 0;
    if (fd >= 0 && bx_simnet_is(fd)) ok = !bx_simnet_ready(fd);
    else if (fd >= 0) {
        char c;
        ssize_t n;
        do n = recv((int)fd, &c, 1, MSG_PEEK | MSG_DONTWAIT);
        while (n < 0 && errno == EINTR);
        ok = n < 0 && (errno == EAGAIN || errno == EWOULDBLOCK);
    }
    bx_fd_let();
    return ok;
}

// A kept connection with this key, as [conn, config]; [] when there is none. The
// one used last: the server is the least likely to have closed it.
void *bx_http_idle_take(const BxStr *key, int64_t secure) {
    sweep();
    uint32_t b = bucket_of(key);
    int32_t node = bx_sim_node_current();
    for (;;) {
        pthread_mutex_lock(&lock);
        Kept *k = buckets[b];
        while (k && !(k->secure == (int)secure && k->node == node && k->len == key->len && memcmp(k->key, key->data, (size_t)key->len) == 0)) k = k->next;
        if (k) take_out(k);
        pthread_mutex_unlock(&lock);
        if (!k) return bx_list_new(0, 0);
        if (!quiet(k)) {
            finish(k);
            continue;
        }
        bx_fd_mine(k->secure ? bx_tls_socket_of(k->conn) : k->conn);
        BxList *out = bx_list_new(0, 2);
        out->items[0] = (void *)k->conn;
        out->items[1] = (void *)k->config;
        free(k);
        return out;
    }
}

// http.keep_connections: how many wait at most (below 0: as before), and how long.
void bx_http_idle_limits(int64_t n, int64_t ms) {
    pthread_mutex_lock(&lock);
    if (n >= 0) most = n;
    if (ms >= 0) lasts = ms < 1LL << 52 ? ms : 1LL << 52; // a time is added to it
    atomic_store(&next_end, oldest ? oldest->since + lasts : 0);
    pthread_mutex_unlock(&lock);
    sweep();
}
