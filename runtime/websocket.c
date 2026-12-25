// WebSocket frames (RFC 6455) and per-message compression (RFC 7692), for
// std/websocket.bx: BinX reads and writes the connection, and this turns
// bytes into messages and back.
//
// Each open connection has a Ws, found by its socket. It's freed when the
// socket closes, whoever closes it (bx_fd_forget: also when the process
// that had it crashed), so nothing has to remember to do it.
#include <stdatomic.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>

#include "bx.h"

int bx_utf8_valid(const unsigned char *p, int64_t n);                                               // runtime.c
unsigned char *bx_deflate(const unsigned char *src, size_t n, int level, size_t before, size_t after, size_t *len);
BxStr *bx_inflate_raw(const unsigned char *src, size_t n, int64_t max, int *too_big);                // fs.c
void *bx_crypto_random(int64_t n);                                                                   // crypto.c
extern int64_t (*bx_tls_socket)(int64_t session);                                                   // tls.c

enum { TEXT = 1, BINARY = 2, CLOSE = 8, PING = 9, PONG = 10 };
// What bx_ws_next gives when it can't go on: the close code to send, below 0.
enum { PROTOCOL = -1002, NOT_TEXT = -1007, TOO_BIG = -1009, GONE = -1 };

typedef struct Ws {
    struct Ws *next;
    int64_t id;
    int refs; // under the bucket's lock: the table's, and each call's
    int server, zips;
    int64_t max;
    _Atomic int writing, reading, said_close;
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
    if (w->ready) bx_release(w->ready);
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

// `id`: the socket's handle, also under TLS.
int64_t bx_ws_open(int64_t id, int64_t server, int64_t zips, int64_t max) {
    if (id < 0) return 0;
    bx_ws_forget(id & 0xffffffff);
    Ws *w = calloc(1, sizeof *w);
    if (!w) bx_fatal("out of memory");
    w->id = id;
    w->refs = 1;
    w->server = (int)server;
    w->zips = (int)zips;
    w->max = max;
    unsigned b = bucket(id);
    bx_lock(&table[b].lock);
    w->next = table[b].first;
    table[b].first = w;
    bx_unlock(&table[b].lock);
    atomic_store(&bx_ws_any, 1);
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
    int64_t r = step(w);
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

int64_t bx_ws_code(int64_t id) {
    Ws *w = get(id);
    if (!w) return 1006;
    int64_t c = w->code;
    put(w);
    return c;
}

/*
  Marks, so that several processes can use one connection: `which` 0, one
  writes (a frame goes out whole); 1, one reads; 2, the close frame was
  sent. Sets it to `on` and gives what it was; -1, the connection is gone.
*/
int64_t bx_ws_mark(int64_t id, int64_t which, int64_t on) {
    Ws *w = get(id);
    if (!w) return -1;
    _Atomic int *m = which == 0 ? &w->writing : which == 1 ? &w->reading : &w->said_close;
    int64_t was = atomic_exchange(m, (int)on);
    put(w);
    return was;
}

int64_t bx_ws_is_open(int64_t id) {
    Ws *w = get(id);
    if (!w) return 0;
    int64_t open = !atomic_load(&w->said_close);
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
        packed = bx_deflate(from, n, 1, 0, 1, &len);
        // A last block, then an empty byte: RFC 7692, 7.2.3.4.
        packed[len++] = 0;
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
