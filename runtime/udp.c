/*
  UDP: messages without a connection, for std/net.bx.

  A socket is non-blocking and waits as TCP's do (sched.c): when nothing has
  come, the function records that the process must wait (bx_io_wait_needed),
  and the library parks it and tries again.

  An address travels as 22 bytes, whatever its kind: 16 of IPv6 (an IPv4
  address as ::ffff:1.2.3.4), 2 of port and 4 of scope (which network card,
  for fe80:: addresses). BinX code never looks inside: see net.Peer.
*/

#include "bx.h"

#include <arpa/inet.h>
#include <errno.h>
#include <fcntl.h>
#include <netinet/in.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/socket.h>
#include <unistd.h>

#define PEER_BYTES 22
#define LARGEST 65507 // 65535 less the headers of IPv4 and UDP

// What a function gives instead of a socket or a count.
enum { FAILED = -4, REFUSED = -5, NOT_AN_ADDRESS = -6 };

void bx_ipv6_text(const struct in6_addr *a, uint32_t card, char *out, size_t cap); // hosts.c
#define ADDRESS_TEXT (INET6_ADDRSTRLEN + 20) // with a network card's name

// runtime.c
socklen_t bx_socket_address(const BxStr *address, int64_t port, struct sockaddr_storage *out);
int64_t bx_socket_failed(int e);
char *bx_socket_buffer(void); // 64 KB of this thread
void bx_net_close(int64_t h);
int bx_dns_lookup(const char *host, int port, struct sockaddr_storage *out, socklen_t *lens, int max, const char **why);
int bx_host_allowed(const char *host, int64_t port); // hosts.c
int bx_act_connect(const char *host, int64_t port);  // acts.c
int bx_act_listen(int64_t port);
const char *bx_act_why(void);

// sched.c
void bx_fd_messages(int64_t fd, int ipv4);
int bx_fd_ipv4(int64_t fd);
void bx_fd_receiving(int64_t fd);
void bx_fd_received(int64_t fd);
int64_t bx_fd_hold(int64_t h);
void bx_fd_let(void);

// simnet.c
int bx_simnet_active(void);
int bx_simnet_is(int64_t fd);
int64_t bx_simnet_udp(int64_t port, int local);
int bx_simnet_udp_is(int64_t fd);
int64_t bx_simnet_udp_node(const char *host, int64_t port, int for_connect);
int64_t bx_simnet_udp_connect(int64_t node, int64_t port);
int64_t bx_simnet_udp_send(int64_t fd, int64_t node, int64_t port, const char *data, int64_t len);
int64_t bx_simnet_udp_recv(int64_t fd, char *buf, int64_t *node, int64_t *port);

// The socket of a handle, held until bx_fd_let; -1 when it's closed.
static int64_t open_socket(int64_t h) {
    int64_t fd = bx_fd_hold(h);
    return fd >= 0 && bx_simnet_is(fd) && !bx_simnet_udp_is(fd) ? -1 : fd;
}

static void why_is(const char *why) {
    BxProc *p = bx_tls_worker ? bx_tls_worker->current : NULL;
    if (p) bx_err_say(p, why, (int64_t)strlen(why));
}

static int64_t failed(int e) {
    why_is(strerror(e));
    return FAILED;
}

// ---------------------------------------------------------------- addresses

static void peer_of(const struct sockaddr_storage *a, uint8_t *out) {
    memset(out, 0, PEER_BYTES);
    if (a->ss_family == AF_INET) {
        const struct sockaddr_in *v4 = (const struct sockaddr_in *)a;
        out[10] = out[11] = 0xff;
        memcpy(out + 12, &v4->sin_addr, 4);
        memcpy(out + 16, &v4->sin_port, 2);
        return;
    }
    const struct sockaddr_in6 *v6 = (const struct sockaddr_in6 *)a;
    memcpy(out, &v6->sin6_addr, 16);
    memcpy(out + 16, &v6->sin6_port, 2);
    uint32_t scope = v6->sin6_scope_id;
    memcpy(out + 18, &scope, 4);
}

// The address as a socket of `family` takes it: its length, 0 when an IPv4
// socket can't reach it.
static socklen_t address_for(int family, const uint8_t *peer, struct sockaddr_storage *out) {
    memset(out, 0, sizeof *out);
    if (family == AF_INET) {
        static const uint8_t mapped[12] = {[10] = 0xff, [11] = 0xff};
        if (memcmp(peer, mapped, 12) != 0) return 0;
        struct sockaddr_in *v4 = (struct sockaddr_in *)out;
        v4->sin_family = AF_INET;
        memcpy(&v4->sin_addr, peer + 12, 4);
        memcpy(&v4->sin_port, peer + 16, 2);
        return sizeof *v4;
    }
    struct sockaddr_in6 *v6 = (struct sockaddr_in6 *)out;
    v6->sin6_family = AF_INET6;
    memcpy(&v6->sin6_addr, peer, 16);
    memcpy(&v6->sin6_port, peer + 16, 2);
    uint32_t scope;
    memcpy(&scope, peer + 18, 4);
    v6->sin6_scope_id = scope;
    return sizeof *v6;
}

BxStr *bx_udp_peer_address(const BxStr *peer) {
    char text[ADDRESS_TEXT] = "";
    if (peer->len == PEER_BYTES) {
        struct in6_addr v6;
        uint32_t card;
        memcpy(&v6, peer->data, sizeof v6);
        memcpy(&card, peer->data + 18, sizeof card);
        if (IN6_IS_ADDR_V4MAPPED(&v6)) inet_ntop(AF_INET, peer->data + 12, text, sizeof text);
        else bx_ipv6_text(&v6, card, text, sizeof text);
    }
    return bx_str_from(text, (int64_t)strlen(text));
}

int64_t bx_udp_peer_port(const BxStr *peer) {
    if (peer->len != PEER_BYTES) return 0;
    const uint8_t *p = (const uint8_t *)peer->data;
    return p[16] << 8 | p[17];
}

// Node 0 of the simulated network is 10.0.0.1, and so on, as for TCP.
static void node_peer(int64_t node, int64_t port, uint8_t *out) {
    memset(out, 0, PEER_BYTES);
    out[10] = out[11] = 0xff;
    out[12] = 10;
    out[14] = (uint8_t)(node / 250);
    out[15] = (uint8_t)(node % 250 + 1);
    out[16] = (uint8_t)(port >> 8);
    out[17] = (uint8_t)port;
}

// The host as C text; 0 when it can't be one.
static int host_text(const BxStr *host, char *out, size_t cap) {
    if (host->len >= (int64_t)cap || memchr(host->data, 0, (size_t)host->len)) return 0;
    memcpy(out, host->data, (size_t)host->len);
    out[host->len] = 0;
    return 1;
}

// May this program send to host:port? The reason is recorded when not.
static int may_send(const char *host, int64_t port) {
    if (!bx_host_allowed(host, port)) {
        why_is("binx.json's \"strict_network\" doesn't list it");
        return 0;
    }
    if (!bx_act_connect(host, port)) {
        why_is(bx_act_why());
        return 0;
    }
    return 1;
}

// How bx_udp_lookup and bx_udp_connect failed, for net.bx's messages. Kept with the process,
// as the reason is: it may go on in another thread before it asks.
static void kind_is(int64_t code) {
    BxProc *p = bx_current();
    if (p) bx_err_kind_put(p, code);
}
int64_t bx_udp_code(void) { return bx_err_kind(bx_current()); }

// Who `host` and `port` are: 22 bytes, or NULL with the reason recorded.
// IPv4 first when a name has both, as Go does: every network has it.
void *bx_udp_lookup(const BxStr *host, int64_t port) {
    char h[256];
    uint8_t peer[PEER_BYTES];
    kind_is(NOT_AN_ADDRESS);
    if (port < 1 || port > 65535) {
        why_is("the port must be between 1 and 65535");
        return NULL;
    }
    kind_is(FAILED);
    if (!host_text(host, h, sizeof h)) {
        why_is("no such host");
        return NULL;
    }
    kind_is(REFUSED);
    if (!may_send(h, port)) return NULL;
    int64_t node = bx_simnet_udp_node(h, port, 0);
    if (node >= 0) {
        node_peer(node, port, peer);
        return bx_str_from((char *)peer, sizeof peer);
    }
    kind_is(FAILED);
    struct sockaddr_storage addrs[16];
    socklen_t lens[16];
    const char *why = "no such host";
    int n = bx_dns_lookup(h, (int)port, addrs, lens, 16, &why), best = 0;
    if (n <= 0) {
        why_is(why);
        return NULL;
    }
    for (int i = n - 1; i >= 0; i--)
        if (addrs[i].ss_family == AF_INET) best = i;
    peer_of(&addrs[best], peer);
    return bx_str_from((char *)peer, sizeof peer);
}

// ---------------------------------------------------------------- opening

static int udp_socket(int family) {
#if defined(__linux__)
    int fd = socket(family, SOCK_DGRAM | SOCK_CLOEXEC | SOCK_NONBLOCK, 0);
#else
    int fd = socket(family, SOCK_DGRAM, 0);
    if (fd >= 0) {
        fcntl(fd, F_SETFD, FD_CLOEXEC);
        fcntl(fd, F_SETFL, fcntl(fd, F_GETFL) | O_NONBLOCK);
        // macOS refuses messages over 9,216 bytes unless there's room for them.
        int room = 65536;
        setsockopt(fd, SOL_SOCKET, SO_SNDBUF, &room, sizeof room);
    }
#endif
    return fd;
}

#ifdef __APPLE__
/*
  macOS gives a socket for every address a port that another program has on IPv4
  already, also when it may choose a free one: the messages then go to the other
  program. (Linux refuses, and chooses another.) So the port is first taken on
  IPv4 alone, which fails when anybody has it, and held until ours has it too:
  `a` gets its number. The socket to close then, -1 when the port is in use, -2
  when there is nothing to hold.
*/
static int hold_port(struct sockaddr_storage *a) {
    struct sockaddr_in6 *six = (struct sockaddr_in6 *)a;
    if (a->ss_family != AF_INET6 || !IN6_IS_ADDR_UNSPECIFIED(&six->sin6_addr)) return -2;
    int fd = udp_socket(AF_INET);
    if (fd < 0) return -2;
    struct sockaddr_in four = {.sin_family = AF_INET, .sin_port = six->sin6_port};
    socklen_t len = sizeof four;
    if (bind(fd, (struct sockaddr *)&four, len) < 0 || getsockname(fd, (struct sockaddr *)&four, &len) < 0) {
        int why = errno;
        close(fd);
        return why == EADDRINUSE ? -1 : -2;
    }
    six->sin6_port = four.sin_port;
    return fd;
}
#endif

static int64_t opened(int fd, int family) {
    bx_fd_register(fd);
    bx_fd_messages(fd, family == AF_INET);
    return bx_fd_opened(bx_fd_handle(fd));
}

// Other programs of this computer may listen to the same group.
static int shared(int fd) {
    int on = 1;
    if (setsockopt(fd, SOL_SOCKET, SO_REUSEADDR, &on, sizeof on) < 0) return -1;
#if defined(__APPLE__)
    return setsockopt(fd, SOL_SOCKET, SO_REUSEPORT, &on, sizeof on);
#else
    return 0;
#endif
}

static int join_group(int fd, const struct sockaddr_storage *group) {
    // (`ff02::fb%en0` joins on that card; without one, the system chooses.)
    if (group->ss_family == AF_INET) {
        struct ip_mreq m = {.imr_multiaddr = ((const struct sockaddr_in *)group)->sin_addr};
        return setsockopt(fd, IPPROTO_IP, IP_ADD_MEMBERSHIP, &m, sizeof m);
    }
    struct ipv6_mreq m = {.ipv6mr_multiaddr = ((const struct sockaddr_in6 *)group)->sin6_addr,
                          .ipv6mr_interface = ((const struct sockaddr_in6 *)group)->sin6_scope_id};
    return setsockopt(fd, IPPROTO_IPV6, IPV6_JOIN_GROUP, &m, sizeof m);
}

static int is_group(const struct sockaddr_storage *a) {
    if (a->ss_family == AF_INET) return ntohl(((const struct sockaddr_in *)a)->sin_addr.s_addr) >> 28 == 14;
    return IN6_IS_ADDR_MULTICAST(&((const struct sockaddr_in6 *)a)->sin6_addr);
}

static int is_local(const struct sockaddr_storage *a) {
    if (a->ss_family == AF_INET) return ntohl(((const struct sockaddr_in *)a)->sin_addr.s_addr) >> 24 == 127;
    return IN6_IS_ADDR_LOOPBACK(&((const struct sockaddr_in6 *)a)->sin6_addr);
}

/*
  A socket that anybody may send to, on `address` ("" is every one) and
  `port` (0 is any free one). With `group`, `address` is a multicast group,
  and it gets what is sent to the group. Else why not, as bx_net_listen.
*/
int64_t bx_udp_open(const BxStr *address, int64_t port, int64_t group) {
    if (port < 0 || port > 65535) return -3;
    struct sockaddr_storage a, any;
    socklen_t len = bx_socket_address(address, port, &a);
    if (!len || (group != 0) != (is_group(&a) != 0)) return NOT_AN_ADDRESS;
    if (!bx_act_listen(port)) {
        why_is(bx_act_why());
        return REFUSED;
    }
    if (bx_simnet_active()) {
        if (group) {
            why_is("a seeded run has no multicast groups: set BINX_NET=real");
            return FAILED;
        }
        int64_t fd = bx_simnet_udp(port, is_local(&a));
        return fd < 0 ? fd : bx_fd_opened(fd);
    }
    int held = -2;
#ifdef __APPLE__
    // (Many programs may be in a group with the same port.)
    if (!group && (held = hold_port(&a)) == -1) return bx_socket_failed(EADDRINUSE);
#endif
    int fd = udp_socket(a.ss_family), off = 0;
    if (fd < 0) {
        int why = errno;
        if (held >= 0) close(held);
        return bx_socket_failed(why);
    }
    if (a.ss_family == AF_INET6) setsockopt(fd, IPPROTO_IPV6, IPV6_V6ONLY, &off, sizeof off); // IPv4 too
    any = a;
    if (group) {
        // Bound to the port on every address: macOS and Linux both give
        // what the group gets then.
        if (a.ss_family == AF_INET) ((struct sockaddr_in *)&any)->sin_addr.s_addr = htonl(INADDR_ANY);
        else ((struct sockaddr_in6 *)&any)->sin6_addr = in6addr_any;
    }
    int bad = (group && shared(fd) < 0) || bind(fd, (struct sockaddr *)&any, len) < 0 || (group && join_group(fd, &a) < 0);
    int why = errno;
    if (held >= 0) close(held);
    if (bad) {
        close(fd);
        // Chosen on IPv4, and taken on IPv6 alone: another one, then.
        if (port == 0 && held >= 0 && why == EADDRINUSE) return bx_udp_open(address, port, group);
        return bx_socket_failed(why);
    }
    return opened(fd, a.ss_family);
}

// A socket that only exchanges messages with host:port, or -1 with the
// reason recorded and its kind in bx_udp_code.
int64_t bx_udp_connect(const BxStr *host, int64_t port) {
    char h[256];
    kind_is(NOT_AN_ADDRESS);
    if (port < 1 || port > 65535) {
        why_is("the port must be between 1 and 65535");
        return -1;
    }
    kind_is(FAILED);
    if (!host_text(host, h, sizeof h)) {
        why_is("no such host");
        return -1;
    }
    kind_is(REFUSED);
    if (!may_send(h, port)) return -1;
    int64_t node = bx_simnet_udp_node(h, port, 1);
    if (node >= 0) return bx_fd_opened(bx_simnet_udp_connect(node, port));
    kind_is(FAILED);
    struct sockaddr_storage addrs[16];
    socklen_t lens[16];
    const char *why = "no such host";
    int n = bx_dns_lookup(h, (int)port, addrs, lens, 16, &why), e = 0;
    if (n <= 0) {
        why_is(why);
        return -1;
    }
    for (int i = 0; i < n; i++) {
        int fd = udp_socket(addrs[i].ss_family);
        if (fd < 0) {
            e = errno;
            continue;
        }
        // Nothing is sent: the system only finds the way there.
        if (connect(fd, (struct sockaddr *)&addrs[i], lens[i]) == 0) return opened(fd, addrs[i].ss_family);
        e = errno;
        close(fd);
    }
    why_is(strerror(e));
    return -1;
}

// ---------------------------------------------------------------- sending

/*
  Sends one message: 0, or -1 with the reason recorded, -2 when it's larger
  than any network takes, -3 when the socket is IPv4 only and `peer` isn't.
  With bx_io_wait_needed(), the caller parks and tries again. `peer` NULL:
  the one it's connected to.
*/
static int64_t send_held(int64_t h, int64_t fd, const BxStr *peer, const BxStr *data) {
    if (fd < 0) {
        why_is("the socket is closed");
        return -1;
    }
    if (data->len > LARGEST) return -2;
    if (bx_simnet_is(fd)) {
        int64_t node = -1, port = 0;
        if (peer) {
            BxStr *address = bx_udp_peer_address(peer);
            char text[ADDRESS_TEXT];
            snprintf(text, sizeof text, "%.*s", (int)address->len, address->data);
            bx_release(address);
            port = bx_udp_peer_port(peer);
            node = bx_simnet_udp_node(text, port, 0);
            if (node < 0) {
                why_is("a seeded run reaches only itself and its simulated nodes: use udp_connect for a real server, or set BINX_NET=real");
                return -1;
            }
        }
        if (bx_simnet_udp_send(fd, node, port, data->data, data->len) == 0) return 0;
        why_is("connection refused (nothing is listening on that port)");
        return -1;
    }
    struct sockaddr_storage to;
    socklen_t len = 0;
    if (peer) {
        len = address_for(bx_fd_ipv4(fd) ? AF_INET : AF_INET6, (const uint8_t *)peer->data, &to);
        if (!len) return -3;
    }
    for (;;) {
        ssize_t n = sendto((int)fd, data->data, (size_t)data->len, 0, peer ? (struct sockaddr *)&to : NULL, len);
        if (n >= 0) return 0;
        if (errno == EINTR) continue;
        if (errno == EAGAIN) {
            if (!bx_fd_wait(fd, 1)) continue;
            if (bx_fd_of(h) < 0) bx_fd_kick(fd); // closed meanwhile
            return 0;
        }
        if (errno == EMSGSIZE) return -2;
        failed(errno);
        return -1;
    }
}

static int64_t send_it(int64_t h, const BxStr *peer, const BxStr *data) {
    int64_t done = send_held(h, open_socket(h), peer, data);
    bx_fd_let();
    return done;
}

int64_t bx_udp_send(int64_t h, const BxStr *data) { return send_it(h, NULL, data); }
int64_t bx_udp_send_to(int64_t h, const BxStr *peer, const BxStr *data) { return send_it(h, peer, data); }

// ---------------------------------------------------------------- receiving

/*
  The next message, or NULL: with bx_io_wait_needed() the caller parks and
  tries again; else it's closed ("" recorded) or the network said no (the
  reason recorded). Who sent it waits in the process for bx_udp_from.
*/
static void *receive_held(int64_t h, int64_t fd, int64_t connected) {
    char *buf = bx_socket_buffer();
    uint8_t peer[PEER_BYTES];
    BxProc *p = bx_current();
    if (fd < 0) {
        why_is("");
        return NULL;
    }
    if (bx_simnet_is(fd)) {
        int64_t node = 0, port = 0, n = bx_simnet_udp_recv(fd, buf, &node, &port);
        if (n < 0) {
            if (n == -1) why_is("");
            return NULL;
        }
        node_peer(node, port, peer);
        if (!connected) bx_err_put(p, bx_str_from((char *)peer, sizeof peer));
        return bx_str_from(buf, n);
    }
    for (;;) {
        bx_fd_receiving(fd);
        struct sockaddr_storage from;
        socklen_t len = sizeof from;
        ssize_t n = recvfrom((int)fd, buf, 65536, 0, connected ? NULL : (struct sockaddr *)&from, connected ? NULL : &len);
        if (n >= 0) {
            if (!connected) {
                peer_of(&from, peer);
                bx_err_put(p, bx_str_from((char *)peer, sizeof peer));
            }
            bx_fd_received(fd);
            return bx_str_from(buf, n);
        }
        if (errno == EINTR) continue;
        if (errno == EAGAIN) {
            if (!bx_fd_wait(fd, 0)) continue;
            if (bx_fd_of(h) < 0) bx_fd_kick(fd); // closed meanwhile
            return NULL;
        }
        // One client that left must not stop a server.
        if (!connected && (errno == ECONNREFUSED || errno == ECONNRESET || errno == EHOSTUNREACH || errno == ENETUNREACH)) continue;
        failed(errno);
        return NULL;
    }
}

void *bx_udp_receive(int64_t h, int64_t connected) {
    void *got = receive_held(h, open_socket(h), connected);
    bx_fd_let();
    return got;
}

// Who sent what bx_udp_receive just gave.
void *bx_udp_from(void) {
    BxProc *p = bx_current();
    BxStr *from = bx_err_get(p);
    if (!from) return bx_str_from("", 0);
    from = bx_str_from(from->data, from->len);
    bx_err_put(p, NULL);
    return from;
}

// ---------------------------------------------------------------- settings

// Room for `bytes` of messages that came and wait: what it got, -1 closed.
static int64_t room_held(int64_t fd, int64_t bytes) {
    if (fd < 0) return -1;
    if (bx_simnet_is(fd)) return bytes;
    int want = bytes > 1 << 30 ? 1 << 30 : bytes < 1 ? 1 : (int)bytes, got = 0;
    socklen_t n = sizeof got;
    // The system may give less: macOS then refuses, so half is asked for.
    while (setsockopt((int)fd, SOL_SOCKET, SO_RCVBUF, &want, sizeof want) < 0 && want > 1024) want /= 2;
    if (getsockopt((int)fd, SOL_SOCKET, SO_RCVBUF, &got, &n) < 0) return -1;
#if defined(__linux__)
    got /= 2; // Linux says twice what it was asked for: half is its own
#endif
    return got;
}

int64_t bx_udp_room(int64_t h, int64_t bytes) {
    int64_t got = room_held(open_socket(h), bytes);
    bx_fd_let();
    return got;
}

// Lets it send to every computer of the network at once (255.255.255.255).
int64_t bx_udp_broadcast(int64_t h) {
    int64_t fd = open_socket(h);
    int on = 1;
    int done = fd >= 0 && (bx_simnet_is(fd) || setsockopt((int)fd, SOL_SOCKET, SO_BROADCAST, &on, sizeof on) == 0);
    bx_fd_let();
    return done;
}
