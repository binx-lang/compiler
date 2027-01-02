// WebSocket frames (RFC 6455) and per-message compression (RFC 7692), for
// std/websocket.bx: BinX reads and writes the connection, and this turns
// bytes into messages and back.
//
// Each open connection has a Ws, found by its socket. It's freed when the
// socket closes, whoever closes it (bx_fd_forget: also when the process
// that had it crashed), so nothing has to remember to do it.
#include <errno.h>
#include <poll.h>
#include <pthread.h>
#include <stdatomic.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>
#include <sys/socket.h>
#include <unistd.h>

#include "bx.h"

int bx_utf8_valid(const unsigned char *p, int64_t n);                                               // runtime.c
unsigned char *bx_deflate_message(const unsigned char *src, size_t n, int level, size_t *len);        // deflate.c
BxStr *bx_inflate_raw(const unsigned char *src, size_t n, int64_t max, int *too_big);                // fs.c
void *bx_crypto_random(int64_t n);                                                                   // crypto.c
extern int64_t (*bx_tls_socket)(int64_t session);                                                   // tls.c
int64_t bx_fd_of(int64_t h);                                                                        // sched.c
int64_t bx_http_hold(int64_t h, int64_t which, int64_t n, int64_t whole);
void bx_http_hold_less(int64_t h, int64_t which, int64_t n);
int bx_simnet_is(int64_t fd);                                                                       // simnet.c

enum { TEXT = 1, BINARY = 2, CLOSE = 8, PING = 9, PONG = 10 };
// What bx_ws_next gives when it can't go on: the close code to send, below 0.
enum { PROTOCOL = -1002, NOT_TEXT = -1007, TOO_BIG = -1009, GONE = -1 };

typedef struct Ws {
    struct Ws *next;
    int64_t id;
    int refs; // under the bucket's lock: the table's, and each call's
    int server, zips;
    int64_t max;
    _Atomic int writing, said_close;
    // What arrived and isn't used yet.
    unsigned char *in;
    size_t at, len, cap;
    // The message so far: its kind (0: none), and its bytes.
    int kind, zipped;
    unsigned char *msg;
    size_t mlen, mcap;
    // The data frame being read, when it came in pieces: how much is left.
    uint64_t left;
    unsigned char mask[4];
    int masked, turn, last;
    // What bx_ws_take hands over.
    BxStr *ready;
    int64_t code; // of the close frame
    // Answers that leave together: see bx_ws_keep.
    int together;
    int ms;                   // how long the other side may take
    _Atomic(void *) receiver; // the process that receives
    bx_lock_t kept_lock;      // `kept`
    unsigned char *kept;
    size_t klen, kcap;
    BxStr *going; // what was kept, for its sender to write
    // What a slow listener of a room is behind: see bx_ws_later.
    int behind; // a process writes it
    // The process that is writing, and which one it was (under kept_lock): one that is
    // stopped in the middle leaves half a frame, and nothing can come after that. 0 when
    // no process is, as for answers that leave together.
    const BxProc *writer;
    uint64_t writes;
    // And the one that receives: what arrived has no lock of its own (bx_ws_reads).
    const BxProc *reader;
    uint64_t reads;
    // Who waits to write, in the order they came: see `ask`.
    struct Waits {
        const BxProc *who; // NULL: what a slow listener is behind
        uint64_t serial;
        int64_t since;
    } *line;
    int waiting, line_cap;
    const BxProc *catcher; // the process that writes what's behind, once it has asked
    uint64_t catches;
    int over;       // the goodbye went out: nothing may come after it
    int64_t stream; // the number of a streamed answer (std/http.bx), 0 for a WebSocket
    unsigned char *late;
    size_t llen, lcap;
} Ws;

enum { BUCKETS = 4096 };
static struct {
    bx_lock_t lock;
    Ws *first;
} table[BUCKETS];
_Atomic int bx_ws_any; // bx_fd_forget looks here first

static unsigned bucket(int64_t id) { return (unsigned)id % BUCKETS; } // its low half: the descriptor

static void destroy(Ws *w) {
    free(w->in);
    free(w->msg);
    free(w->kept);
    free(w->late);
    free(w->line);
    if (w->ready) bx_release(w->ready);
    if (w->going) bx_release(w->going);
    free(w);
}

static Ws *get(int64_t id) {
    unsigned b = bucket(id);
    bx_lock(&table[b].lock);
    Ws *w = table[b].first;
    while (w && w->id != id) w = w->next;
    if (w) w->refs++;
    bx_unlock(&table[b].lock);
    return w;
}

static void put(Ws *w) {
    unsigned b = bucket(w->id);
    bx_lock(&table[b].lock);
    int gone = --w->refs == 0;
    bx_unlock(&table[b].lock);
    if (gone) destroy(w);
}

// The socket `fd` closed (sched.c, simnet.c).
void bx_ws_forget(int64_t fd) {
    unsigned b = bucket(fd);
    Ws *gone = NULL;
    bx_lock(&table[b].lock);
    for (Ws **p = &table[b].first; *p;) {
        Ws *w = *p;
        if ((w->id & 0xffffffff) != fd) {
            p = &w->next;
            continue;
        }
        *p = w->next;
        if (--w->refs == 0) {
            w->next = gone;
            gone = w;
        }
    }
    bx_unlock(&table[b].lock);
    while (gone) {
        Ws *w = gone;
        gone = w->next;
        destroy(w);
    }
}

// With kept_lock. This process is the one that writes; and has the one that did ended?
static void mine(Ws *w) {
    BxProc *me = bx_tls_worker->current;
    w->writer = me;
    w->writes = me->serial;
    me->writes_ws = 1;
}
static void not_mine(Ws *w) { // (also what left together, which is no process's)
    BxProc *me = bx_tls_worker ? bx_tls_worker->current : NULL;
    if (me && w->writes == me->serial) me->writes_ws = 0;
    w->writes = 0;
    atomic_store(&w->writing, 0);
}
static int left_half(Ws *w) { return w->writes && atomic_load(&w->writing) && !bx_proc_is(w->writer, w->writes); }

// The process `p` was stopped, or crashed, while it wrote: half a frame went out, and the
// other side would wait for the rest. So the connection ends, for whoever reads it here too.
void bx_ws_ended(const BxProc *p) {
    for (unsigned b = 0; b < BUCKETS; b++) {
        if (!__atomic_load_n(&table[b].first, __ATOMIC_RELAXED)) continue;
        bx_lock(&table[b].lock); // (while it's in the table, its descriptor is its own)
        for (Ws *w = table[b].first; w; w = w->next) {
            bx_lock(&w->kept_lock);
            int half = w->writes == p->serial && w->writer == p && atomic_load(&w->writing);
            bx_unlock(&w->kept_lock);
            int64_t fd = w->id & 0xffffffff;
            if (half && !bx_simnet_is(fd)) shutdown((int)fd, SHUT_RDWR);
        }
        bx_unlock(&table[b].lock);
    }
}

/*
  The line of those who wait to write, all under kept_lock.

  Whoever sends in a loop gives the connection back and takes it again within microseconds,
  and who looks once a millisecond never finds it free. So who waits stands in a line. A
  newcomer may still pass (two that send quickly would wait a millisecond for each message
  otherwise), but not once the first has waited FAIR milliseconds, and never what waits for
  a slow listener: a message sent after another one arrives after it.
*/
enum { FAIR = 5 };

static int place_of(const Ws *w, const BxProc *who, uint64_t serial) {
    for (int i = 0; i < w->waiting; i++)
        if (w->line[i].who == who && w->line[i].serial == serial) return i;
    return -1;
}

static void leave_line(Ws *w, int at) {
    if (at < 0) return;
    w->waiting--;
    memmove(w->line + at, w->line + at + 1, (size_t)(w->waiting - at) * sizeof *w->line);
}

static void join_line(Ws *w, const BxProc *who, uint64_t serial) {
    if (w->waiting == w->line_cap) {
        w->line_cap = w->line_cap ? 2 * w->line_cap : 4;
        w->line = realloc(w->line, (size_t)w->line_cap * sizeof *w->line);
        if (!w->line) bx_fatal("out of memory");
    }
    w->line[w->waiting++] = (struct Waits){who, serial, bx_time_now_ms()};
}

// May somebody who isn't in the line write before those who are?
static int may_pass(Ws *w) {
    while (w->waiting && w->line[0].who && !bx_proc_is(w->line[0].who, w->line[0].serial)) leave_line(w, 0);
    if (!w->waiting) return 1;
    return place_of(w, NULL, 0) < 0 && bx_time_now_ms() - w->line[0].since < FAIR;
}

// This process wants to write; `behind`, what a slow listener is behind. 1: it may, and the
// connection is marked; 0: not yet, ask again; -1: nothing may be written any more; -2:
// whoever wrote has ended in the middle.
static int ask(Ws *w, int behind) {
    const BxProc *me = bx_tls_worker->current;
    if (left_half(w) || (w->catches && !bx_proc_is(w->catcher, w->catches))) return -2;
    if (w->over) return -1;
    int first = may_pass(w); // (and those who ended have left)
    int at = behind ? place_of(w, NULL, 0) : place_of(w, me, me->serial);
    if (behind) {
        w->catcher = me;
        w->catches = me->serial;
    }
    if ((at == 0 || (at < 0 && first)) && !atomic_exchange(&w->writing, 1)) {
        leave_line(w, at);
        mine(w);
        return 1;
    }
    if (at < 0) join_line(w, behind ? NULL : me, behind ? 0 : me->serial);
    return 0;
}

static void let_go_at_exit(void) {
    if (bx_tls_worker) bx_ws_let_go(bx_tls_worker);
}

// `id`: the socket's handle, also under TLS. `together`: answers may leave
// together (never with TLS), and the other side has `ms` to take them.
int64_t bx_ws_open(int64_t id, int64_t server, int64_t zips, int64_t max, int64_t together, int64_t ms) {
    if (id < 0) return 0;
    bx_ws_forget(id & 0xffffffff);
    Ws *w = calloc(1, sizeof *w);
    if (!w) bx_fatal("out of memory");
    w->id = id;
    w->refs = 1;
    w->server = (int)server;
    w->zips = (int)zips;
    w->max = max;
    w->together = together && !bx_simnet_is(bx_fd_of(id));
    w->ms = ms > INT32_MAX ? INT32_MAX : (int)ms;
    unsigned b = bucket(id);
    bx_lock(&table[b].lock);
    w->next = table[b].first;
    table[b].first = w;
    bx_unlock(&table[b].lock);
    if (!atomic_exchange(&bx_ws_any, 1)) atexit(let_go_at_exit); // os.exit() inside a turn
    return 1;
}

int64_t bx_ws_socket(int64_t session) { return bx_tls_socket ? bx_tls_socket(session) : -1; }

static void room(unsigned char **p, size_t *cap, size_t need) {
    if (need <= *cap) return;
    size_t c = *cap ? *cap : 512;
    while (c < need) c *= 2;
    *p = realloc(*p, c);
    if (!*p) bx_fatal("out of memory");
    *cap = c;
}

void bx_ws_feed(int64_t id, const BxStr *data) {
    Ws *w = get(id);
    if (!w) return;
    if (w->at) {
        memmove(w->in, w->in + w->at, w->len - w->at);
        w->len -= w->at;
        w->at = 0;
    }
    room(&w->in, &w->cap, w->len + (size_t)data->len);
    memcpy(w->in + w->len, data->data, (size_t)data->len);
    w->len += (size_t)data->len;
    put(w);
}

// Copies, taking the mask off (or putting it on): `turn` is where in the
// mask the first byte is. The compiler turns the loop into vector code.
static void unmask(unsigned char *restrict to, const unsigned char *restrict from, size_t n, const unsigned char mask[4], int turn) {
    unsigned char m[8];
    for (int i = 0; i < 8; i++) m[i] = mask[(turn + i) & 3];
    uint64_t k;
    memcpy(&k, m, 8);
    size_t i = 0;
    for (; i + 8 <= n; i += 8) {
        uint64_t v;
        memcpy(&v, from + i, 8);
        v ^= k;
        memcpy(to + i, &v, 8);
    }
    for (; i < n; i++) to[i] = from[i] ^ m[i & 7];
}

static void copy(unsigned char *to, const unsigned char *from, size_t n, int masked, const unsigned char mask[4], int turn) {
    if (masked) unmask(to, from, n, mask, turn);
    else memcpy(to, from, n);
}

static void hand(Ws *w, BxStr *s) {
    if (w->ready) bx_release(w->ready);
    // It's the connection's until somebody takes it: another process that closes it
    // meanwhile gives it back.
    bx_own_give(s);
    w->ready = s;
}

// The message is whole: unpacks and checks it. `s` is owned.
static int64_t whole(Ws *w, BxStr *s, int kind, int zipped) {
    if (zipped) {
        int too_big = 0;
        BxStr *t = bx_inflate_raw((const unsigned char *)s->data, (size_t)s->len, w->max, &too_big);
        bx_release(s);
        if (!t) return too_big ? TOO_BIG : NOT_TEXT;
        s = t;
    }
    if (kind == TEXT && !bx_utf8_valid((const unsigned char *)s->data, s->len)) {
        bx_release(s);
        return NOT_TEXT;
    }
    hand(w, s);
    return kind;
}

static int good_code(int64_t c) {
    return (c >= 1000 && c <= 1003) || (c >= 1007 && c <= 1014) || (c >= 3000 && c <= 4999);
}

static int64_t step(Ws *w) {
    for (;;) {
        const unsigned char *p = w->in + w->at;
        size_t n = w->len - w->at;
        if (w->left) { // the rest of a big frame, as it comes
            if (!n) return 0;
            size_t take = n < w->left ? n : (size_t)w->left;
            room(&w->msg, &w->mcap, w->mlen + take);
            copy(w->msg + w->mlen, p, take, w->masked, w->mask, w->turn);
            w->turn = (int)((w->turn + take) & 3);
            w->mlen += take;
            w->at += take;
            w->left -= take;
            if (w->left) return 0;
        } else {
            if (n < 2) return 0;
            int fin = p[0] >> 7, zipped = p[0] >> 6 & 1, op = p[0] & 15, masked = p[1] >> 7;
            uint64_t size = p[1] & 127;
            size_t head = 2;
            if (p[0] & 0x30 || (zipped && (!w->zips || op > 2 || op == 0))) return PROTOCOL;
            if (masked != w->server) return PROTOCOL; // a client masks, a server doesn't
            if (op > 2 && op < 8) return PROTOCOL;
            if (op > PONG) return PROTOCOL;
            if (op >= 8 && (!fin || size > 125)) return PROTOCOL;
            if (size == 126) {
                if (n < 4) return 0;
                size = (uint64_t)p[2] << 8 | p[3];
                head = 4;
            } else if (size == 127) {
                if (n < 10) return 0;
                size = 0;
                for (int i = 0; i < 8; i++) size = size << 8 | p[2 + i];
                if (size >> 63) return PROTOCOL;
                head = 10;
            }
            if (op < 8) {
                if ((op == 0) != (w->kind != 0)) return PROTOCOL; // a piece of nothing, or a message inside another
                if (size > (uint64_t)w->max || w->mlen + size > (uint64_t)w->max) return TOO_BIG;
            }
            unsigned char mask[4] = {0};
            if (masked) {
                if (n < head + 4) return 0;
                memcpy(mask, p + head, 4);
                head += 4;
            }
            if (op >= 8 || (fin && op && n >= head + size)) {
                // In one piece, as nearly all are: straight into its text.
                if (n < head + size) return 0;
                BxStr *s = bx_str_alloc((int64_t)size);
                copy((unsigned char *)s->data, p + head, (size_t)size, masked, mask, 0);
                w->at += head + (size_t)size;
                if (op < 8) return whole(w, s, op, zipped);
                w->code = 1005; // "no code was given"
                if (op == CLOSE && size) {
                    const unsigned char *d = (const unsigned char *)s->data;
                    w->code = size > 1 ? d[0] << 8 | d[1] : 0;
                    int text = size > 1 && bx_utf8_valid(d + 2, (int64_t)size - 2);
                    BxStr *why = text ? bx_str_from(s->data + 2, (int64_t)size - 2) : NULL;
                    bx_release(s);
                    if (!good_code(w->code)) return PROTOCOL;
                    if (!text) return NOT_TEXT;
                    s = why;
                }
                hand(w, s);
                return op;
            }
            if (op) {
                w->kind = op;
                w->zipped = zipped;
                w->mlen = 0;
            }
            w->at += head;
            w->left = size;
            w->masked = masked;
            w->turn = 0;
            w->last = fin;
            memcpy(w->mask, mask, 4);
            if (size) continue;
        }
        if (!w->last) continue;
        int kind = w->kind;
        BxStr *s = bx_str_from((const char *)w->msg, (int64_t)w->mlen);
        w->kind = 0;
        w->mlen = 0;
        if (w->mcap > 1 << 16) { // a big message once isn't memory for ever
            free(w->msg);
            w->msg = NULL;
            w->mcap = 0;
        }
        return whole(w, s, kind, w->zipped);
    }
}

// The next message or control frame in what arrived: its opcode, and
// bx_ws_take its content; 0, more is needed; below 0, see above.
int64_t bx_ws_next(int64_t id) {
    Ws *w = get(id);
    if (!w) return GONE;
    atomic_store_explicit(&w->receiver, bx_tls_worker->current, memory_order_relaxed);
    int64_t r = step(w);
    if (r == 0) bx_ws_let_go(bx_tls_worker); // it will wait for more
    if (r == 0 && w->at == w->len && w->cap) { // quiet connections hold no buffer
        free(w->in);
        w->in = NULL;
        w->at = w->len = w->cap = 0;
    }
    put(w);
    return r;
}

BxStr *bx_ws_take(int64_t id) {
    Ws *w = get(id);
    BxStr *s = w ? w->ready : NULL;
    if (w) {
        w->ready = NULL;
        put(w);
    }
    return s ? s : bx_str_from("", 0);
}

// How many bytes have come of a message that isn't whole yet.
int64_t bx_ws_held(int64_t id) {
    Ws *w = get(id);
    int64_t n = w ? (int64_t)(w->mlen + w->len - w->at) : 0;
    if (w) put(w);
    return n;
}

// And how many it will have, as far as the other side says: below 0 when more frames
// follow this one.
int64_t bx_ws_whole(int64_t id) {
    Ws *w = get(id);
    if (!w) return 0;
    int64_t held = (int64_t)(w->mlen + w->len - w->at), n = (int64_t)(w->mlen + w->left);
    if (n < held) n = held;
    if (!w->last || !w->left) n = -n;
    put(w);
    return n;
}

int64_t bx_ws_code(int64_t id) {
    Ws *w = get(id);
    if (!w) return 1006;
    int64_t c = w->code;
    put(w);
    return c;
}

/*
  Marks, so that several processes can use one connection: `which` 0, one
  writes (a frame goes out whole); 2, this side says goodbye. Sets it to `on` and gives
  what it was; -1, the connection is gone.
  For `which` 0, `on` is 1 to ask for a turn (again each time, until it's given: 0; see
  `ask`), 3 the same for what a slow listener is behind, 4 to ask no more, 0 when done, 2 to
  take over from the process that started this one, and 5 by who has the turn and says
  goodbye: the last one.
  -2: whoever wrote has ended in the middle, so the connection is of no use.
*/
int64_t bx_ws_mark(int64_t id, int64_t which, int64_t on) {
    Ws *w = get(id);
    if (!w) return -1;
    int64_t was;
    if (which) {
        was = atomic_exchange(&w->said_close, (int)on);
    } else {
        bx_lock(&w->kept_lock);
        was = 0;
        if (on == 1 || on == 3) {
            int r = ask(w, on == 3);
            was = r < 0 ? r : !r;
        } else if (on == 2) {
            mine(w);
            w->catcher = w->writer;
            w->catches = w->writes;
        } else if (on == 4) {
            const BxProc *me = bx_tls_worker->current;
            leave_line(w, place_of(w, me, me->serial));
        } else if (on == 5) {
            w->over = 1;
        } else {
            not_mine(w);
        }
        bx_unlock(&w->kept_lock);
    }
    put(w);
    return was;
}

/*
  One process at a time takes messages out of what arrived: whoever calls bx_ws_next,
  bx_ws_take and bx_ws_feed has asked here first (`on` 1), and says when it's done (0).
  1: it may; 0: another process does; -1: the connection is gone. One that ended in the
  middle doesn't count.
*/
int64_t bx_ws_reads(int64_t id, int64_t on) {
    Ws *w = get(id);
    if (!w) return -1;
    const BxProc *me = bx_tls_worker->current;
    bx_lock(&w->kept_lock);
    int my_own = w->reads && w->reader == me && w->reads == me->serial;
    int64_t ok = my_own || !w->reads || !bx_proc_is(w->reader, w->reads);
    if (ok) {
        w->reader = me;
        w->reads = on ? me->serial : 0;
    }
    bx_unlock(&w->kept_lock);
    put(w);
    return ok;
}

// Has this side said goodbye? Also yes when the connection is gone: nothing more is heard.
int64_t bx_ws_said(int64_t id) {
    Ws *w = get(id);
    int64_t said = !w || atomic_load(&w->said_close);
    if (w) put(w);
    return said;
}

/*
  A streamed answer (http.Stream) can be given to other processes, as a WebSocket can, so
  it's kept here too: one writes at a time, and each part goes out whole. The connection
  serves other requests after it, so each answer has a number, and who still holds the
  Stream of one that is over writes nothing.

  bx_stream_turn: 1, this process may write; 0, another one is; -1, the answer is over;
  -2, whoever wrote has ended in the middle: nothing may come after that.
*/
int64_t bx_stream_open(int64_t sock) {
    static _Atomic int64_t numbers;
    bx_ws_open(sock, 1, 0, 0, 0, 0);
    Ws *w = get(sock);
    if (!w) return 0;
    int64_t n = w->stream = atomic_fetch_add(&numbers, 1) + 1;
    put(w);
    return n;
}

static Ws *stream(int64_t sock, int64_t n) {
    Ws *w = get(sock);
    if (w && w->stream != n) {
        put(w);
        w = NULL;
    }
    return w;
}

int64_t bx_stream_turn(int64_t sock, int64_t n) {
    Ws *w = stream(sock, n);
    if (!w) return -1;
    bx_lock(&w->kept_lock);
    int64_t r = ask(w, 0);
    bx_unlock(&w->kept_lock);
    put(w);
    return r;
}

void bx_stream_wrote(int64_t sock, int64_t n) {
    Ws *w = stream(sock, n);
    if (!w) return;
    bx_lock(&w->kept_lock);
    not_mine(w);
    bx_unlock(&w->kept_lock);
    put(w);
}

int64_t bx_stream_is_open(int64_t sock, int64_t n) {
    Ws *w = stream(sock, n);
    if (!w) return 0;
    bx_lock(&w->kept_lock);
    int64_t open = !left_half(w);
    bx_unlock(&w->kept_lock);
    put(w);
    return open;
}

void bx_stream_over(int64_t sock) { bx_ws_forget(sock & 0xffffffff); }

/*
  Answers that leave together.

  A program that sends many messages without waiting for the answers (a game,
  a feed of prices) has several of them arrive in one read. Answering each
  with a write of its own is nearly all the work there is: a write costs a
  few microseconds, and everything else a fraction of one. So while more
  messages have already arrived, the receiver's answers are kept, and leave
  with the last one, in one write.

  A kept answer never waits for something slow. It belongs to the worker's
  turn (BxWorker.kept) and leaves when the receiver has used up what
  arrived, or when its turn ends, for whatever reason: it waits, crashes,
  ends, or has run for a time slice (sched.c, worker_loop and monitor). The
  monitor is another thread, so whoever takes BxWorker.kept out writes it.

  While answers are kept the connection is marked as being written, so
  another process's message can't pass them.
*/
enum { KEEP_AT_MOST = 1 << 16 };

// The rest of a write that the network didn't take at once, on a thread of
// its own: there's no process to wait.
typedef struct {
    Ws *w;
    int fd; // its own copy, so the number can't become another socket's
    size_t at;
} Late;

static void *finish_late(void *arg) {
    Late *l = arg;
    Ws *w = l->w;
    int ok = 1;
    while (ok && l->at < w->klen) {
        struct pollfd p = {.fd = l->fd, .events = POLLOUT};
        int r = poll(&p, 1, w->ms);
        if (r < 0 && errno == EINTR) continue;
        ssize_t n = r > 0 ? send(l->fd, w->kept + l->at, w->klen - l->at, 0) : -1;
        if (n > 0) l->at += (size_t)n;
        else if (r <= 0 || (errno != EINTR && errno != EAGAIN)) ok = 0;
    }
    // Not taken in time: the receiver finds the connection lost.
    if (!ok) shutdown(l->fd, SHUT_RDWR);
    close(l->fd);
    bx_lock(&w->kept_lock);
    w->klen = 0;
    bx_unlock(&w->kept_lock);
    atomic_store(&w->writing, 0);
    put(w);
    free(l);
    return NULL;
}

// Writes what `k`'s turn kept, if it did. From that worker, or the monitor.
void bx_ws_send_kept(BxWorker *k) {
    Ws *w = atomic_exchange(&k->kept, NULL);
    if (!w) return; // the other of the two did
    bx_lock(&w->kept_lock);
    int64_t fd = bx_fd_of(w->id);
    size_t at = 0;
    while (fd >= 0 && at < w->klen) {
        ssize_t n = send((int)fd, w->kept + at, w->klen - at, 0);
        if (n > 0) {
            at += (size_t)n;
        } else if (n < 0 && errno == EAGAIN) {
            Late *l = malloc(sizeof *l);
            if (!l) bx_fatal("out of memory");
            *l = (Late){w, dup((int)fd), at};
            pthread_t t;
            if (l->fd >= 0 && pthread_create(&t, NULL, finish_late, l) == 0) {
                pthread_detach(t);
                bx_unlock(&w->kept_lock);
                return; // still marked as being written
            }
            if (l->fd >= 0) close(l->fd);
            free(l);
            shutdown((int)fd, SHUT_RDWR); // half a message can't be taken back
            break;
        } else if (!(n < 0 && errno == EINTR)) {
            break; // broken: the receiver finds out
        }
    }
    w->klen = 0;
    if (w->kcap > 4096) { // quiet connections hold no buffer
        free(w->kept);
        w->kept = NULL;
        w->kcap = 0;
    }
    bx_unlock(&w->kept_lock);
    atomic_store(&w->writing, 0);
    put(w);
}

/*
  A frame about to be written. 1: it's kept, and will leave with the next
  ones. 2: earlier ones were kept and it's time: write bx_ws_kept() and then
  this one; the connection is already marked as being written. 0: write it.
*/
int64_t bx_ws_keep(int64_t id, const BxStr *frame) {
    Ws *w = get(id);
    if (!w) return 0;
    BxWorker *k = bx_tls_worker;
    int64_t r = 0;
    size_t n = (size_t)frame->len;
    if (w->together && atomic_load_explicit(&w->receiver, memory_order_relaxed) == (void *)k->current) {
        // Only the receiver may look. A goodbye doesn't wait: the connection
        // closes after it, whatever else arrived.
        int more = w->len > w->at && (frame->data[0] & 15) != CLOSE;
        bx_lock(&w->kept_lock);
        void *now = atomic_load(&k->kept);
        int fits = w->klen + n <= KEEP_AT_MOST;
        if (now == w && more && fits) {
            room(&w->kept, &w->kcap, w->klen + n);
            memcpy(w->kept + w->klen, frame->data, n);
            w->klen += n;
            r = 1;
        } else if (now == w) {
            if (atomic_exchange(&k->kept, NULL)) { // else the monitor is about to write it
                w->going = bx_str_from((const char *)w->kept, (int64_t)w->klen);
                bx_own_give(w->going); // as in `hand`
                w->klen = 0;
                mine(w);
                r = 2;
            }
        } else if (!now && more && n <= KEEP_AT_MOST && !w->over && may_pass(w) && !atomic_exchange(&w->writing, 1)) {
            room(&w->kept, &w->kcap, n);
            memcpy(w->kept, frame->data, n);
            w->klen = n;
            atomic_store(&k->kept, w);
            r = 1;
        }
        bx_unlock(&w->kept_lock);
        if (r == 1 && !now) return r; // k->kept holds this reference
    }
    put(w);
    if (r == 2) put(w); // the reference k->kept held
    return r;
}

BxStr *bx_ws_kept(int64_t id) {
    Ws *w = get(id);
    BxStr *s = w ? w->going : NULL;
    if (w) {
        w->going = NULL;
        put(w);
    }
    return s ? s : bx_str_from("", 0);
}

/*
  A room doesn't wait for one slow listener (websocket.send_to_all). What that one
  is behind waits here, in order, and a process of its own writes it. Both are
  limited: how long a write may take, and how much may wait (`most`). It counts as
  an answer that waits for its client (http.Limits.unread), so that many listeners
  that read nothing can't fill the memory either.

  bx_ws_later: a frame for the listener `id`.
    0: nobody is writing. The connection is marked as being written: write it
    1: it waits, behind what waits already
    2: it waits, and the caller starts the process that writes it (bx_ws_late)
   -1: the connection is gone, or is too far behind: close it
*/
static int wait_behind(Ws *w, const BxStr *frame, int64_t most) { // with its lock
    size_t n = (size_t)frame->len;
    if (w->llen && (int64_t)(w->llen + n) > most) return 0; // one message may be longer than that
    if (!bx_http_hold(w->id, 1, frame->len, frame->len)) return 0;
    room(&w->late, &w->lcap, w->llen + n);
    memcpy(w->late + w->llen, frame->data, n);
    w->llen += n;
    return 1;
}

int64_t bx_ws_later(int64_t id, const BxStr *frame, int64_t most) {
    Ws *w = get(id);
    if (!w) return -1;
    int64_t r = 0;
    bx_lock(&w->kept_lock);
    if (left_half(w) || w->over) {
        r = -1;
    } else if (!w->behind && may_pass(w) && !atomic_exchange(&w->writing, 1)) {
        mine(w);
    } else if (!wait_behind(w, frame, most)) {
        r = -1;
    } else {
        r = w->behind ? 1 : 2;
        w->behind = 1;
        if (place_of(w, NULL, 0) < 0) join_line(w, NULL, 0);
    }
    bx_unlock(&w->kept_lock);
    put(w);
    return r;
}

// The same by who marked it as being written, and finds that it would have to wait. Its
// frame goes before those that came meanwhile.
//    1: it waits, and the caller starts the process that writes it
//    2: it waits, and such a process waits for its turn already: the caller gives it back
//    0: too far behind: close it
int64_t bx_ws_slow(int64_t id, const BxStr *frame, int64_t most) {
    Ws *w = get(id);
    if (!w) return 0;
    bx_lock(&w->kept_lock);
    size_t before = w->llen, n = (size_t)frame->len;
    int64_t ok = wait_behind(w, frame, most);
    if (ok && before) {
        memmove(w->late + n, w->late, before);
        memcpy(w->late, frame->data, n);
    }
    if (ok && w->behind) ok = 2;
    else if (ok) w->writes = 0; // until that process says it's the one (bx_ws_mark, 2)
    if (ok == 2 && place_of(w, NULL, 0) < 0) join_line(w, NULL, 0);
    if (ok) w->behind = 1;
    bx_unlock(&w->kept_lock);
    put(w);
    return ok;
}

// All that waits for `id`, for the process that writes it; `wrote` is how much the last
// piece was. "": nothing more for now, and others may write: see bx_ws_catches.
BxStr *bx_ws_late(int64_t id, int64_t wrote) {
    if (wrote) bx_http_hold_less(id, 1, wrote);
    Ws *w = get(id);
    if (!w) return bx_str_from("", 0);
    bx_lock(&w->kept_lock);
    // Who came before the rest of it goes first.
    int at = place_of(w, NULL, 0), now = w->llen && at <= 0;
    BxStr *s = bx_str_from(now ? (const char *)w->late : "", now ? (int64_t)w->llen : 0);
    if (!now) {
        if (!w->llen) w->behind = 0, w->catches = 0;
        not_mine(w);
        bx_unlock(&w->kept_lock);
        put(w);
        return s;
    }
    leave_line(w, at);
    w->llen = 0;
    if (w->lcap > 65536) { // it may be quiet for hours now
        free(w->late);
        w->late = NULL;
        w->lcap = 0;
    }
    bx_unlock(&w->kept_lock);
    put(w);
    return s;
}

// Is there more that waits for `id`, and this process the one that writes it?
int64_t bx_ws_catches(int64_t id) {
    Ws *w = get(id);
    if (!w) return 0;
    const BxProc *me = bx_tls_worker->current;
    bx_lock(&w->kept_lock);
    int64_t yes = w->behind && w->catcher == me && w->catches == me->serial;
    bx_unlock(&w->kept_lock);
    put(w);
    return yes;
}

int64_t bx_ws_is_open(int64_t id) {
    Ws *w = get(id);
    if (!w) return 0;
    int64_t open = !atomic_load(&w->said_close);
    if (open && atomic_load(&w->writing)) {
        bx_lock(&w->kept_lock);
        open = !left_half(w);
        bx_unlock(&w->kept_lock);
    }
    put(w);
    return open;
}

// A client's masks must be hard to guess (RFC 6455, 10.3): from the
// system's random bytes, many at a time.
static void new_mask(unsigned char m[4]) {
    static _Thread_local unsigned char pool[1024];
    static _Thread_local size_t left;
    if (left < 4) {
        BxStr *r = bx_crypto_random(sizeof pool);
        memcpy(pool, r->data, sizeof pool);
        bx_release(r);
        left = sizeof pool;
    }
    left -= 4;
    memcpy(m, pool + left, 4);
}

// One whole frame, ready to write. `zips`: packs it when that makes it smaller.
BxStr *bx_ws_frame(int64_t op, const BxStr *data, int64_t server, int64_t zips) {
    const unsigned char *from = (const unsigned char *)data->data;
    size_t n = (size_t)data->len;
    unsigned char *packed = NULL;
    if (zips && n >= 32) {
        size_t len;
        packed = bx_deflate_message(from, n, 1, &len);
        if (len < n) {
            from = packed;
            n = len;
        } else {
            free(packed);
            packed = NULL;
        }
    }
    size_t head = n < 126 ? 2 : n < 65536 ? 4 : 10, m = server ? 0 : 4;
    BxStr *s = bx_str_alloc((int64_t)(head + m + n));
    unsigned char *o = (unsigned char *)s->data;
    o[0] = (unsigned char)(0x80 | (packed ? 0x40 : 0) | op);
    o[1] = (unsigned char)((server ? 0 : 0x80) | (n < 126 ? n : n < 65536 ? 126 : 127));
    if (head == 4) {
        o[2] = (unsigned char)(n >> 8);
        o[3] = (unsigned char)n;
    } else if (head == 10) {
        for (int i = 0; i < 8; i++) o[2 + i] = (unsigned char)((uint64_t)n >> (56 - 8 * i));
    }
    if (server) {
        memcpy(o + head, from, n);
    } else {
        unsigned char mask[4];
        new_mask(mask);
        memcpy(o + head, mask, 4);
        unmask(o + head + 4, from, n, mask, 0);
    }
    free(packed);
    return s;
}

// The content of a close frame.
BxStr *bx_ws_closing(int64_t code, const BxStr *why) {
    int64_t n = why->len < 123 ? why->len : 123;
    while (n < why->len && n > 0 && ((unsigned char)why->data[n] & 0xc0) == 0x80) n--; // not half a letter
    BxStr *s = bx_str_alloc(n + 2);
    s->data[0] = (char)(code >> 8);
    s->data[1] = (char)code;
    memcpy(s->data + 2, why->data, (size_t)n);
    return s;
}
