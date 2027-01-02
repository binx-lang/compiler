// Files, folders, the environment and program arguments (std/fs.bx,
// std/env.bx, std/os.bx).
//
// Every operation that can fail returns NULL, -1 or 0 and records why in
// the running process (BxProc.err); the BinX side turns that into an
// error result with `bx_os_take_error()`. Keeping the reason in the
// process, not in a thread-local, is what makes it safe: a process can
// move to another thread between two calls.
//
// Reading transparently decompresses gzip (including the multi-member
// files bgzip writes for sequencing data), with a small streaming inflate
// below, so nothing outside the runtime is needed.

#include "bx.h"

#include <dirent.h>
#include <errno.h>
#include <fcntl.h>
#include <limits.h>
#include <pthread.h>
#include <signal.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>
#include <unistd.h>

// ---------------------------------------------------------------- errors

int bx_sandbox_on(void);
int bx_sim_on(void);         // sched.c
void bx_net_close(int64_t h); // runtime.c

// ---------------------------------------------------------------- files that a database has open
//
// SQLite's locks belong to the whole program, and the system drops all of a file's
// locks as soon as the program closes ANY descriptor of it (POSIX, fcntl). So a copy of
// the folder with the database in it, made while a transaction is open, would let
// another program write in the middle of that one, and a row told as saved would be lost.
//
// SQLite says here which files it has open (sqlite.c). A descriptor of such a file isn't
// closed but kept, until SQLite has closed the last of its own, and the next one to read
// (or write) the file gets it: there are never more than do so at one time.
typedef struct Held {
    dev_t dev;
    ino_t ino;
    int used; // by SQLite
    int *spare;
    int n, cap;
    struct Held *next;
} Held;
static Held *held;
static bx_lock_t held_lock = BX_LOCK_INIT;
static atomic_int databases; // one was opened, ever

static Held **held_at(const struct stat *st) {
    Held **h = &held;
    while (*h && ((*h)->dev != st->st_dev || (*h)->ino != st->st_ino)) h = &(*h)->next;
    return h;
}

// SQLite's own `open` and `close`.
int bx_fs_db_open(const char *path, int flags, int mode);
int bx_fs_db_open(const char *path, int flags, int mode) {
    atomic_store(&databases, 1);
    int fd = open(path, flags, mode);
    struct stat st;
    if (fd < 0 || fstat(fd, &st) != 0) return fd;
    int why = errno;
    bx_lock(&held_lock);
    Held **at = held_at(&st);
    if (!*at) {
        *at = calloc(1, sizeof(Held));
        if (!*at) bx_fatal("out of memory");
        (*at)->dev = st.st_dev;
        (*at)->ino = st.st_ino;
    }
    (*at)->used++;
    bx_unlock(&held_lock);
    errno = why;
    return fd;
}

int bx_fs_db_close(int fd);
int bx_fs_db_close(int fd) {
    struct stat st;
    int known = fstat(fd, &st) == 0;
    bx_lock(&held_lock);
    Held **at = known ? held_at(&st) : NULL, *h = at ? *at : NULL;
    if (h && --h->used == 0) {
        *at = h->next;
        for (int i = 0; i < h->n; i++) close(h->spare[i]);
        free(h->spare);
        free(h);
    }
    int r = close(fd), why = errno;
    bx_unlock(&held_lock);
    errno = why;
    return r;
}

// `close`, for a file that may be a database's.
static int close_file(int fd) {
    struct stat st;
    if (!atomic_load(&databases) || fstat(fd, &st) != 0) return close(fd);
    bx_lock(&held_lock);
    Held *h = *held_at(&st);
    int r = 0, why = 0;
    if (!h) {
        r = close(fd); // in here: SQLite can't have opened it meanwhile, and locked it
        why = errno;
    } else {
        if (h->n == h->cap) {
            h->cap = h->cap ? h->cap * 2 : 4;
            h->spare = realloc(h->spare, (size_t)h->cap * sizeof(int));
            if (!h->spare) bx_fatal("out of memory");
        }
        h->spare[h->n++] = fd;
    }
    bx_unlock(&held_lock);
    errno = why;
    return r;
}

// `open`: one that was kept, if there is one for the same work.
static int open_file(const char *path, int flags, int perms) {
    struct stat st;
    int how = flags & O_ACCMODE;
    if (atomic_load(&databases) && stat(path, &st) == 0 && access(path, how == O_RDONLY ? R_OK : W_OK) == 0) {
        int fd = -1;
        bx_lock(&held_lock);
        Held *h = *held_at(&st);
        for (int i = 0; h && i < h->n && fd < 0; i++)
            if ((fcntl(h->spare[i], F_GETFL) & O_ACCMODE) == how) {
                fd = h->spare[i];
                h->spare[i] = h->spare[--h->n];
            }
        bx_unlock(&held_lock);
        if (fd >= 0 && lseek(fd, 0, SEEK_SET) == 0 && (how == O_RDONLY || fcntl(fd, F_SETFL, flags & O_APPEND) == 0) &&
            (!(flags & O_TRUNC) || ftruncate(fd, 0) == 0))
            return fd;
        if (fd >= 0) close_file(fd);
    }
    return open(path, flags, perms);
}

static int open_to_read(const char *path, int flags) { return open_file(path, flags, 0); }

static const char *reason(int e) {
    // Refused by binx.json's sandbox (Linux says EACCES, macOS EPERM).
    if ((e == EACCES || e == EPERM) && bx_sandbox_on())
        return "not allowed (by binx.json's \"sandbox\": list its folder in \"read\" or \"write\")";
    switch (e) {
    case ENOENT: return "no such file or folder";
    case EACCES: return "permission denied";
    case EPERM: return "not allowed";
    case EISDIR: return "it is a folder, not a file";
    case ENOTDIR: return "a part of the path is not a folder";
    case EEXIST: return "it already exists";
    case ENOSPC: return "no space left on the disk";
    case EMFILE:
    case ENFILE: return "too many files are open";
    case ENAMETOOLONG: return "the path is too long";
    case EROFS: return "the disk is read-only";
    case ENOTEMPTY: return "the folder is not empty";
    case EIO: return "input/output error";
    case EBADF: return "the file is closed";
    default: return strerror(e);
    }
}

static void set_err_text(const char *msg, int n) {
    BxProc *p = bx_tls_worker ? bx_tls_worker->current : NULL;
    if (!p) return;
    bx_err_say(p, msg, n);
}

// "could not open "data.txt": no such file or folder"
static void set_err(const char *what, const char *path, const char *why) {
    char buf[1200];
    int n = snprintf(buf, sizeof buf, "could not %s \"%s\": %s", what, path, why);
    if (n < 0) n = 0;
    if (n >= (int)sizeof buf) n = (int)sizeof buf - 1;
    set_err_text(buf, n);
}

static void set_errno(const char *what, const char *path, int e) { set_err(what, path, reason(e)); }

int bx_utf8_valid(const unsigned char *p, int64_t n);
BxStr *bx_text_from(const char *p, int64_t n);
int64_t bx_text_whole(const char *p, int64_t n);

// Whether n bytes of the file `path` are text. A String is always UTF-8:
// other bytes are an error, never changed, or a file read and saved again
// would lose them.
static int is_text(const char *path, const unsigned char *p, size_t n, const char *instead) {
    if (bx_utf8_valid(p, (int64_t)n)) return 1;
    char why[160];
    snprintf(why, sizeof why, "it holds bytes that aren't text (UTF-8): %s", instead);
    set_err("read", path, why);
    return 0;
}

static BxStr *text_of(const char *path, const unsigned char *p, size_t n, const char *instead) {
    return is_text(path, p, n, instead) ? bx_str_from((const char *)p, (int64_t)n) : NULL;
}

int64_t bx_os_failed(void) {
    BxProc *p = bx_tls_worker->current;
    return bx_err_get(p) != NULL;
}

// The reason of the last failure, handed over (and cleared).
BxStr *bx_os_take_error(void) {
    BxProc *p = bx_tls_worker->current;
    BxStr *s = bx_err_get(p);
    if (s) {
        bx_retain(s);
        bx_err_put(p, NULL);
    }
    if (!s) s = bx_str_from("unknown error", 13);
    return s;
}

static void clear_err(void) {
    BxProc *p = bx_tls_worker->current;
    if (bx_err_get(p)) bx_err_put(p, NULL);
}

// For io.c.
void bx_io_failed(const char *what, const char *path, int e) { set_errno(what, path, e); }
void bx_io_no_error(void) { clear_err(); }

void bx_trap_file(const char *path); // runtime/traps.c
void bx_trap_env(const char *name);

// A BinX string as a C path. 0 (with the error set) if it can't be one.
static int cpath(const BxStr *s, char *out, size_t cap, const char *what) {
    if (s->len == 0) {
        set_err_text("the path is empty", 17);
        return 0;
    }
    if ((size_t)s->len >= cap) {
        set_err(what, "...", "the path is too long");
        return 0;
    }
    if (memchr(s->data, 0, (size_t)s->len)) {
        set_err_text("a path can't contain a zero byte", 32);
        return 0;
    }
    memcpy(out, s->data, (size_t)s->len);
    out[s->len] = 0;
    bx_trap_file(out);
    // The words of the messages that only look.
    int looks = !strcmp(what, "open") || !strncmp(what, "read", 4) || !strncmp(what, "list", 4) ||
                !strncmp(what, "find", 4);
    int itself = !strcmp(what, "remove") || !strncmp(what, "rename", 6) || !strcmp(what, "create the link") ||
                 !strcmp(what, "read the link") || !strcmp(what, "read about the link");
    if (!(itself ? bx_act_itself : bx_act)(looks ? ACT_READ : ACT_WRITE, out)) {
        set_err(what, out, bx_act_why());
        return 0;
    }
    return 1;
}

// ---------------------------------------------------------------- gzip

// CRC-32 (the gzip checksum) and CRC-32C (Kafka's, S3's, iSCSI's): the
// processor's own instructions where it has them (64-bit ARM; Intel and AMD
// for CRC-32C), else tables, 8 bytes at a time.
#if defined(__ARM_FEATURE_CRC32)
#include <arm_acle.h>
#define CRC_BY(name, word, byte)                                            \
    static uint32_t name(uint32_t c, const unsigned char *p, size_t n) {    \
        for (; n >= 8; p += 8, n -= 8) {                                    \
            uint64_t v;                                                     \
            memcpy(&v, p, 8);                                               \
            c = word(c, v);                                                 \
        }                                                                   \
        while (n--) c = byte(c, *p++);                                      \
        return c;                                                           \
    }
CRC_BY(crc32_update, __crc32d, __crc32b)
CRC_BY(crc32c_update, __crc32cd, __crc32cb)
static void crc_init(void) {}
#else
typedef uint32_t CrcTable[8][256];
static CrcTable crc_table, crc32c_table;

static void crc_fill(CrcTable t, uint32_t poly) {
    for (uint32_t i = 0; i < 256; i++) {
        uint32_t c = i;
        for (int k = 0; k < 8; k++) c = c & 1 ? poly ^ (c >> 1) : c >> 1;
        t[0][i] = c;
    }
    for (int k = 1; k < 8; k++)
        for (int i = 0; i < 256; i++) t[k][i] = (t[k - 1][i] >> 8) ^ t[0][t[k - 1][i] & 0xff];
}

static void crc_init(void) {
    crc_fill(crc_table, 0xedb88320u);
    crc_fill(crc32c_table, 0x82f63b78u);
}

static uint32_t crc_by_table(CrcTable t, uint32_t c, const unsigned char *p, size_t n) {
    while (n >= 8) {
        uint32_t a = c ^ (uint32_t)(p[0] | p[1] << 8 | p[2] << 16 | (uint32_t)p[3] << 24);
        c = t[7][a & 0xff] ^ t[6][a >> 8 & 0xff] ^ t[5][a >> 16 & 0xff] ^ t[4][a >> 24] ^ t[3][p[4]] ^ t[2][p[5]] ^ t[1][p[6]] ^
            t[0][p[7]];
        p += 8;
        n -= 8;
    }
    while (n--) c = t[0][(c ^ *p++) & 0xff] ^ (c >> 8);
    return c;
}

static uint32_t crc32_update(uint32_t c, const unsigned char *p, size_t n) { return crc_by_table(crc_table, c, p, n); }

#if defined(__x86_64__)
#include <nmmintrin.h>
__attribute__((target("sse4.2"))) static uint32_t crc32c_sse(uint32_t c, const unsigned char *p, size_t n) {
    uint64_t c8 = c;
    for (; n >= 8; p += 8, n -= 8) {
        uint64_t v;
        memcpy(&v, p, 8);
        c8 = _mm_crc32_u64(c8, v);
    }
    c = (uint32_t)c8;
    while (n--) c = _mm_crc32_u8(c, *p++);
    return c;
}
static uint32_t crc32c_update(uint32_t c, const unsigned char *p, size_t n) {
    return __builtin_cpu_supports("sse4.2") ? crc32c_sse(c, p, n) : crc_by_table(crc32c_table, c, p, n);
}
#else
static uint32_t crc32c_update(uint32_t c, const unsigned char *p, size_t n) { return crc_by_table(crc32c_table, c, p, n); }
#endif
#endif
static pthread_once_t crc_once = PTHREAD_ONCE_INIT;

enum { FAST_BITS = 10 };

typedef struct {
    uint16_t count[16];
    uint16_t symbol[320];
    // Codes up to FAST_BITS long, indexed by the next bits: symbol << 4 | length.
    uint16_t fast[1 << FAST_BITS];
} Huff;

enum { GZ_MEMBER, GZ_BLOCK, GZ_STORED, GZ_HUFF, GZ_TRAILER, GZ_END };

// Output: 32 KB of history (what matches copy from) then room to decode
// into; when it fills up, the last 32 KB slide to the front.
enum { HIST = 1 << 15, OUTROOM = 1 << 18, OUTSIZE = HIST + OUTROOM };

typedef struct {
    int fd; // -1: read from `mem` instead (gzip.decompress)
    const unsigned char *mem;
    size_t mem_len, mem_pos;
    unsigned char in[1 << 16];
    size_t ipos, ilen;
    int in_eof;
    uint64_t bits;
    int nbits;
    int padded; // zero bits added past the end of the input
    unsigned char out[OUTSIZE + 8];
    size_t opos;  // where the next byte goes
    size_t ocons; // the first byte not yet handed out
    uint64_t total; // bytes produced in this member (matches can't reach before it)
    int state, last;
    int raw; // deflate alone, without gzip's header and checksum (bx_inflate_raw); 2: may end without a last block
    int tailed; // raw 2: the four bytes the sender leaves out were added
    uint32_t stored_left;
    int copy_len, copy_dist;
    Huff lit, dist;
    uint32_t crc, size;
    const char *bad; // why the data is corrupt, or NULL
    int io_errno;
} Gz;

static int gz_byte(Gz *z) {
    if (z->ipos == z->ilen) {
        if (z->in_eof) return -1;
        ssize_t n;
        if (z->fd < 0) {
            n = (ssize_t)(z->mem_len - z->mem_pos);
            if (n > (ssize_t)sizeof z->in) n = (ssize_t)sizeof z->in;
            memcpy(z->in, z->mem + z->mem_pos, (size_t)n);
            z->mem_pos += (size_t)n;
            if (n == 0 && z->raw == 2 && !z->tailed) {
                // What the sender leaves out of every message (RFC 7692, 7.2.2).
                memcpy(z->in, "\x00\x00\xff\xff", 4);
                z->tailed = 1;
                n = 4;
            }
        } else {
            do n = read(z->fd, z->in, sizeof z->in);
            while (n < 0 && errno == EINTR);
        }
        if (n <= 0) {
            if (n < 0) z->io_errno = errno;
            z->in_eof = 1;
            return -1;
        }
        z->ipos = 0;
        z->ilen = (size_t)n;
    }
    return z->in[z->ipos++];
}

// At least 56 bits in the buffer: 8 bytes at a time when the input has
// them, else byte by byte (adding zero bytes past the end, counted).
static inline void gz_refill(Gz *z) {
    if (z->nbits > 56) return;
    if (z->ilen - z->ipos >= 8) {
        uint64_t v;
        memcpy(&v, z->in + z->ipos, 8);
        z->bits |= v << z->nbits;
        z->ipos += (size_t)((63 - z->nbits) >> 3);
        z->nbits |= 56;
        return;
    }
    while (z->nbits <= 56) {
        int c = gz_byte(z);
        if (c < 0) {
            if (z->padded >= 64) break;
            c = 0;
            z->padded += 8;
        }
        z->bits |= (uint64_t)c << z->nbits;
        z->nbits += 8;
    }
}

static inline void gz_drop(Gz *z, int n) {
    z->bits >>= n;
    z->nbits -= n;
    if (z->nbits < z->padded && !z->bad) z->bad = "the file ends too early (it is truncated)";
}

static inline uint32_t gz_bits(Gz *z, int n) {
    if (z->nbits < n) gz_refill(z);
    uint32_t v = (uint32_t)(z->bits & ((1ull << n) - 1));
    gz_drop(z, n);
    return v;
}

static void gz_align(Gz *z) {
    int drop = z->nbits & 7;
    z->bits >>= drop;
    z->nbits -= drop;
}

// A table with codes left over is damaged, as for every other reader of deflate. `lone` 1:
// except one code of one bit (a text with one distance has it); 2: the fixed distances,
// whose last two codes stand for nothing.
static int huff_build(Huff *h, const uint8_t *len, int n, int lone) {
    memset(h->count, 0, sizeof h->count);
    for (int s = 0; s < n; s++) h->count[len[s]]++;
    memset(h->fast, 0, sizeof h->fast);
    if (h->count[0] == n) return 0; // no codes: valid only if never used
    int left = 1;
    for (int l = 1; l < 16; l++) {
        left <<= 1;
        left -= h->count[l];
        if (left < 0) return -1; // over-subscribed
    }
    if (left > 0 && lone != 2 && !(lone && h->count[1] == 1 && h->count[0] == n - 1)) return -1;
    uint16_t offs[16];
    offs[1] = 0;
    for (int l = 1; l < 15; l++) offs[l + 1] = (uint16_t)(offs[l] + h->count[l]);
    for (int s = 0; s < n; s++)
        if (len[s]) h->symbol[offs[len[s]]++] = (uint16_t)s;
    // The fast table: canonical codes, bit-reversed (deflate sends them
    // most significant bit first; they are read least significant first).
    int code = 0, idx = 0;
    for (int l = 1; l <= FAST_BITS; l++) {
        for (int k = 0; k < h->count[l]; k++, code++, idx++) {
            int rev = 0;
            for (int b = 0; b < l; b++)
                if (code >> b & 1) rev |= 1 << (l - 1 - b);
            for (int fill = rev; fill < (1 << FAST_BITS); fill += 1 << l)
                h->fast[fill] = (uint16_t)(h->symbol[idx] << 4 | l);
        }
        code <<= 1;
    }
    return 0;
}

// A code longer than FAST_BITS, one bit at a time (puff's canonical decoding).
static int huff_slow(Gz *z, const Huff *h) {
    int code = 0, first = 0, index = 0;
    for (int l = 1; l < 16; l++) {
        code |= (int)gz_bits(z, 1);
        int count = h->count[l];
        if (code - count < first) return h->symbol[index + (code - first)];
        index += count;
        first += count;
        first <<= 1;
        code <<= 1;
    }
    return -1;
}

static inline int huff_decode(Gz *z, const Huff *h) {
    if (z->nbits < 15) gz_refill(z);
    uint16_t e = h->fast[z->bits & ((1u << FAST_BITS) - 1)];
    if (e) {
        gz_drop(z, e & 15);
        return e >> 4;
    }
    return huff_slow(z, h);
}

static const uint16_t LEN_BASE[29] = {3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27,
                                      31, 35, 43, 51, 59, 67, 83, 99, 115, 131, 163, 195, 227, 258};
static const uint8_t LEN_EXTRA[29] = {0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2,
                                      2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0};
static const uint16_t DIST_BASE[30] = {1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129,
                                       193, 257, 385, 513, 769, 1025, 1537, 2049, 3073, 4097, 6145, 8193, 12289, 16385, 24577};
static const uint8_t DIST_EXTRA[30] = {0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6,
                                       6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12, 13, 13};

static int gz_tables(Gz *z, int dynamic) {
    uint8_t lens[320];
    if (!dynamic) {
        int s = 0;
        for (; s < 144; s++) lens[s] = 8;
        for (; s < 256; s++) lens[s] = 9;
        for (; s < 280; s++) lens[s] = 7;
        for (; s < 288; s++) lens[s] = 8;
        if (huff_build(&z->lit, lens, 288, 0)) return -1;
        for (s = 0; s < 30; s++) lens[s] = 5;
        return huff_build(&z->dist, lens, 30, 2);
    }
    int nlen = (int)gz_bits(z, 5) + 257, ndist = (int)gz_bits(z, 5) + 1, ncode = (int)gz_bits(z, 4) + 4;
    if (nlen > 286 || ndist > 30) return -1;
    static const uint8_t ORDER[19] = {16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15};
    uint8_t cl[19] = {0};
    for (int i = 0; i < ncode; i++) cl[ORDER[i]] = (uint8_t)gz_bits(z, 3);
    Huff lc;
    if (huff_build(&lc, cl, 19, 0)) return -1;
    int i = 0;
    while (i < nlen + ndist) {
        int sym = huff_decode(z, &lc);
        if (sym < 0) return -1;
        if (sym < 16) {
            lens[i++] = (uint8_t)sym;
            continue;
        }
        int rep, val = 0;
        if (sym == 16) {
            if (i == 0) return -1;
            val = lens[i - 1];
            rep = 3 + (int)gz_bits(z, 2);
        } else if (sym == 17) {
            rep = 3 + (int)gz_bits(z, 3);
        } else {
            rep = 11 + (int)gz_bits(z, 7);
        }
        if (i + rep > nlen + ndist) return -1;
        while (rep--) lens[i++] = (uint8_t)val;
    }
    if (lens[256] == 0) return -1; // no end-of-block code
    if (huff_build(&z->lit, lens, nlen, 1)) return -1;
    return huff_build(&z->dist, lens + nlen, ndist, 1);
}

// A byte at a byte boundary: whole bytes left in the bit buffer first
// (read ahead past the previous member's end), then the input. -1 at the end.
static int hdr_byte(Gz *z) {
    if (z->nbits - z->padded >= 8) {
        int c = (int)(z->bits & 0xff);
        z->bits >>= 8;
        z->nbits -= 8;
        return c;
    }
    if (z->nbits > 0) return -1; // only padding is left
    z->bits = 0;                 // drop bytes read ahead (they are read again below)
    return gz_byte(z);
}

// A gzip member header. 0 at the clean end of the input, -1 if corrupt.
static int gz_member(Gz *z) {
    int c = hdr_byte(z);
    if (c < 0) return 0;
    int c2 = hdr_byte(z);
    if (c != 0x1f || c2 != 0x8b || hdr_byte(z) != 8) return -1;
    int flags = hdr_byte(z);
    // (The rest of the flags are reserved, for what can't be read here: RFC 1952, 2.3.1.2.)
    if (flags < 0 || flags & 0xe0) return -1;
    for (int i = 0; i < 6; i++) hdr_byte(z); // time, extra flags, OS
    if (flags & 4) {
        int low = hdr_byte(z), high = hdr_byte(z);
        // (Cut here, there's nothing to unpack either: that's said as such.)
        for (int left = high < 0 ? 0 : low | high << 8; left > 0; left--) hdr_byte(z);
    }
    if (flags & 8)
        while ((c = hdr_byte(z)) > 0) {}
    if (flags & 16)
        while ((c = hdr_byte(z)) > 0) {}
    if (flags & 2) {
        hdr_byte(z);
        hdr_byte(z);
    }
    if (c < 0) return -1;
    z->crc = 0;
    z->size = 0;
    z->total = 0;
    return 1;
}

// Copies a match: `len` bytes from `dist` back. The output has 8 bytes of
// slack at its end, so whole 8-byte words may be copied.
static inline unsigned char *copy_match(unsigned char *o, int dist, int len) {
    const unsigned char *from = o - dist;
    if (dist >= 8) {
        unsigned char *end = o + len;
        do {
            uint64_t v;
            memcpy(&v, from, 8);
            memcpy(o, &v, 8);
            o += 8;
            from += 8;
        } while (o < end);
        return end;
    }
    for (int i = 0; i < len; i++) o[i] = from[i];
    return o + len;
}

// Decodes into z->out until `limit`, the end of a block, or an error.
static void gz_huff(Gz *z, size_t limit) {
    unsigned char *base = z->out, *o = base + z->opos, *end = base + limit;
    while (o < end) {
        if (z->copy_len) {
            // A match cut short by the end of the room last time.
            int n = z->copy_len;
            if (n > end - o) n = (int)(end - o);
            for (int i = 0; i < n; i++) o[i] = o[i - z->copy_dist];
            o += n;
            z->total += (uint64_t)n;
            z->copy_len -= n;
            continue;
        }
        int sym = huff_decode(z, &z->lit);
        if (sym < 256) {
            if (sym < 0) {
                if (!z->bad) z->bad = "a compressed block is corrupt";
                break;
            }
            *o++ = (unsigned char)sym;
            z->total++;
            continue;
        }
        if (sym == 256) {
            z->state = GZ_BLOCK;
            break;
        }
        sym -= 257;
        if (sym >= 29) {
            if (!z->bad) z->bad = "a compressed block is corrupt";
            break;
        }
        int len = LEN_BASE[sym] + (int)gz_bits(z, LEN_EXTRA[sym]);
        int d = huff_decode(z, &z->dist);
        if (d < 0 || d >= 30) {
            if (!z->bad) z->bad = "a compressed block is corrupt";
            break;
        }
        int dist = DIST_BASE[d] + (int)gz_bits(z, DIST_EXTRA[d]);
        if ((uint64_t)dist > z->total) {
            z->bad = "a compressed block points before the start of the data";
            break;
        }
        if (z->bad) break;
        if (len <= end - o) {
            o = copy_match(o, dist, len);
        } else {
            int n = (int)(end - o);
            for (int i = 0; i < n; i++) o[i] = o[i - dist];
            o += n;
            z->copy_len = len - n;
            z->copy_dist = dist;
        }
        z->total += (uint64_t)len - (uint64_t)z->copy_len;
    }
    z->opos = (size_t)(o - base);
}

// Decodes more output. Returns 0 at the end of the data.
static int gz_more(Gz *z) {
    // Slide the history to the front when the room is used up.
    if (z->opos > OUTSIZE - 300) {
        memmove(z->out, z->out + z->opos - HIST, HIST);
        z->opos = HIST;
        z->ocons = HIST;
    }
    size_t limit = OUTSIZE;
    size_t start = z->opos;
    while (z->opos == start && !z->bad) {
        switch (z->state) {
        case GZ_MEMBER: {
            int r = gz_member(z);
            if (r == 0) {
                z->state = GZ_END;
                return 0;
            }
            if (r < 0) {
                z->bad = "it is not a valid gzip file";
                return 1;
            }
            z->state = GZ_BLOCK;
            z->last = 0;
            break;
        }
        case GZ_BLOCK: {
            if (z->last || (z->tailed && z->ipos == z->ilen && z->nbits <= z->padded)) {
                if (z->raw) {
                    z->state = GZ_END;
                    return z->opos > start;
                }
                z->state = GZ_TRAILER;
                break;
            }
            z->last = (int)gz_bits(z, 1);
            int type = (int)gz_bits(z, 2);
            if (type == 0) {
                gz_align(z);
                uint32_t len = gz_bits(z, 16), nlen = gz_bits(z, 16);
                if ((len ^ 0xffff) != nlen) {
                    if (!z->bad) z->bad = "a stored block is corrupt";
                    break;
                }
                z->stored_left = len;
                z->state = GZ_STORED;
            } else if (type == 1 || type == 2) {
                if (gz_tables(z, type == 2)) {
                    if (!z->bad) z->bad = "a compressed block is corrupt";
                    break;
                }
                z->copy_len = 0;
                z->state = GZ_HUFF;
            } else {
                if (!z->bad) z->bad = "a block has an invalid type";
            }
            break;
        }
        case GZ_STORED:
            while (z->stored_left && z->opos < limit) {
                z->out[z->opos++] = (unsigned char)gz_bits(z, 8);
                z->stored_left--;
                z->total++;
            }
            if (!z->stored_left) z->state = GZ_BLOCK;
            break;
        case GZ_HUFF: gz_huff(z, limit); break;
        case GZ_TRAILER: {
            gz_align(z);
            uint32_t crc = gz_bits(z, 16);
            crc |= gz_bits(z, 16) << 16;
            uint32_t size = gz_bits(z, 16);
            size |= gz_bits(z, 16) << 16;
            if (z->bad) break;
            if (crc != z->crc || size != z->size) {
                z->bad = "its checksum doesn't match: the data is damaged";
                break;
            }
            // Another member may follow (bgzip files have many); bytes
            // already in the bit buffer are read first (hdr_byte).
            z->state = GZ_MEMBER;
            break;
        }
        case GZ_END: return 0;
        }
        // The checksum covers everything produced, before a trailer is
        // checked (a member's output always ends before its trailer).
        if (z->opos > start && !z->raw) {
            z->crc = ~crc32_update(~z->crc, z->out + start, z->opos - start);
            z->size += (uint32_t)(z->opos - start);
        }
        if (z->state == GZ_TRAILER || z->state == GZ_MEMBER || z->state == GZ_BLOCK) {
            if (z->opos > start) break;
            start = z->opos;
        }
    }
    return 1;
}

// Up to `cap` decompressed bytes into `dst`. How many; 0 at the end; -1 if
// the data is corrupt (z->bad says why) or can't be read.
static ssize_t gz_read(Gz *z, unsigned char *dst, size_t cap) {
    while (z->ocons == z->opos) {
        if (z->bad || z->io_errno) return -1;
        if (!gz_more(z)) return z->bad || z->io_errno ? -1 : 0;
    }
    if (z->bad || z->io_errno) return -1;
    size_t n = z->opos - z->ocons;
    if (n > cap) n = cap;
    memcpy(dst, z->out + z->ocons, n);
    z->ocons += n;
    return (ssize_t)n;
}

// ---------------------------------------------------------------- gzip in memory

// gzip.decompress: every member of `data`, into one buffer. NULL (with the
// reason as the process's error) if it is not gzip, is damaged, or unpacks
// to more than `max` bytes (0 or more): it stops there, so a small bomb
// can't fill the memory.
BxStr *bx_gzip_decompress(const BxStr *data, int64_t max) {
    clear_err();
    pthread_once(&crc_once, crc_init);
    Gz *z = calloc(1, sizeof(Gz));
    if (!z) bx_fatal("out of memory");
    z->fd = -1;
    z->mem = (const unsigned char *)data->data;
    z->mem_len = (size_t)data->len;
    if (data->len < 2 || z->mem[0] != 0x1f || z->mem[1] != 0x8b) {
        free(z);
        set_err_text("it is not gzip data", 19);
        return NULL;
    }
    // Room for one byte past the limit, which tells that there is more.
    size_t most = max < INT64_MAX - 65536 ? (size_t)max + 1 : (size_t)INT64_MAX;
    size_t cap = (size_t)data->len * 4 + 65536, len = 0;
    if (cap > most) cap = most;
    unsigned char *out = malloc(cap);
    if (!out) bx_fatal("out of memory");
    for (;;) {
        if (len > (size_t)max) {
            set_err_text("it unpacks to more than the limit", 33);
            free(out);
            free(z);
            return NULL;
        }
        if (cap - len < 65536 && cap < most) {
            cap = cap < most / 2 ? cap * 2 : most;
            out = realloc(out, cap);
            if (!out) bx_fatal("out of memory");
        }
        ssize_t n = gz_read(z, out + len, cap - len);
        if (n < 0) {
            const char *why = z->bad ? z->bad : "it is damaged";
            // The file wording ("the file ends too early") reads well for data too.
            char buf[200];
            int m = snprintf(buf, sizeof buf, "could not decompress: %s", why);
            set_err_text(buf, m);
            free(out);
            free(z);
            return NULL;
        }
        if (n == 0) break;
        len += (size_t)n;
    }
    free(z);
    BxStr *s = bx_str_from((const char *)out, (int64_t)len);
    free(out);
    return s;
}

// gzip.compress: `data` as one gzip member, at `level` (0 to 9), by the
// compressor in runtime/deflate.c.
BxStr *bx_gzip_compress(const BxStr *data, int64_t level) {
    pthread_once(&crc_once, crc_init);
    if (level < 0) level = 0;
    if (level > 9) level = 9;
    const unsigned char *src = (const unsigned char *)data->data;
    size_t n = (size_t)data->len, len;
    unsigned char *out = bx_deflate(src, n, (int)level, 10, 8, &len);
    // The member's header: no name, no time (the same input always gives
    // the same bytes), and the system "unknown".
    const unsigned char hdr[10] = {0x1f, 0x8b, 8, 0, 0, 0, 0, 0, (unsigned char)(level == 9 ? 2 : level == 1 ? 4 : 0), 255};
    memcpy(out, hdr, 10);
    uint32_t crc = ~crc32_update(~0u, src, n);
    unsigned char *tail = out + len;
    for (int i = 0; i < 4; i++) {
        tail[i] = (unsigned char)(crc >> (8 * i));
        tail[4 + i] = (unsigned char)(n >> (8 * i));
    }
    BxStr *s = bx_str_from((const char *)out, (int64_t)len + 8);
    free(out);
    return s;
}

// ---------------------------------------------------------------- deflate alone

/*
  Unpacks `n` bytes of raw deflate, up to `max` bytes. `whole` 0: it may end
  without a last block and its last four bytes, as WebSocket messages do (websocket.c). NULL when
  it's damaged (z->bad in *why) or too big (*too_big).
*/
static BxStr *inflate_raw(const unsigned char *src, size_t n, int64_t max, int whole, int *too_big, const char **why) {
    // 350 KB to unpack one small message would be most of the work: each
    // thread keeps the one it used.
    static _Thread_local Gz *kept;
    if (!kept) kept = malloc(sizeof *kept);
    Gz *z = kept;
    if (!z) bx_fatal("out of memory");
    z->fd = -1;
    z->mem = src;
    z->mem_len = n;
    z->mem_pos = z->ipos = z->ilen = z->opos = z->ocons = 0;
    z->in_eof = z->nbits = z->padded = z->last = z->copy_len = z->copy_dist = z->io_errno = 0;
    z->bits = z->total = 0;
    z->stored_left = z->crc = z->size = 0;
    z->state = GZ_BLOCK;
    z->raw = whole ? 1 : 2;
    z->tailed = 0;
    z->bad = NULL;
    *too_big = 0;
    size_t cap = n * 4 + 256, len = 0;
    unsigned char *out = malloc(cap);
    if (!out) bx_fatal("out of memory");
    for (;;) {
        if (cap == len) {
            cap *= 2;
            out = realloc(out, cap);
            if (!out) bx_fatal("out of memory");
        }
        ssize_t got = gz_read(z, out + len, cap - len);
        if (got == 0) break;
        if (got > 0) len += (size_t)got;
        *too_big = got > 0 && len > (size_t)max;
        if (got < 0 || *too_big) {
            *why = z->bad ? z->bad : "it is damaged";
            free(out);
            return NULL;
        }
    }
    BxStr *s = bx_str_from((const char *)out, (int64_t)len);
    free(out);
    return s;
}

BxStr *bx_inflate_raw(const unsigned char *src, size_t n, int64_t max, int *too_big) {
    const char *why;
    return inflate_raw(src, n, max, 0, too_big, &why);
}

// gzip.inflate.
BxStr *bx_gzip_inflate(const BxStr *data, int64_t max) {
    clear_err();
    int too_big;
    const char *why = "";
    BxStr *s = inflate_raw((const unsigned char *)data->data, (size_t)data->len, max, 1, &too_big, &why);
    if (s) return s;
    char buf[200];
    int m = too_big ? snprintf(buf, sizeof buf, "it unpacks to more than the limit") : snprintf(buf, sizeof buf, "could not decompress: %s", why);
    set_err_text(buf, m);
    return NULL;
}

// gzip.deflate.
BxStr *bx_gzip_deflate(const BxStr *data, int64_t level) {
    if (level < 0) level = 0;
    if (level > 9) level = 9;
    size_t len;
    unsigned char *out = bx_deflate((const unsigned char *)data->data, (size_t)data->len, (int)level, 0, 0, &len);
    BxStr *s = bx_str_from((const char *)out, (int64_t)len);
    free(out);
    return s;
}

// gzip.deflate_part: the places are inside `data` (std/gzip.bx).
BxStr *bx_gzip_deflate_part(const BxStr *data, int64_t from, int64_t to, int64_t level, int64_t last) {
    if (level < 0) level = 0;
    if (level > 9) level = 9;
    size_t len;
    unsigned char *out =
        bx_deflate_part((const unsigned char *)data->data, (size_t)from, (size_t)to, (int)level, last, &len);
    BxStr *s = bx_str_from((const char *)out, (int64_t)len);
    free(out);
    return s;
}

// gzip.crc32, going on from `before` (0 at the start).
int64_t bx_gzip_crc32(const BxStr *data, int64_t before) {
    pthread_once(&crc_once, crc_init);
    return (int64_t)(uint32_t)~crc32_update(~(uint32_t)before, (const unsigned char *)data->data, (size_t)data->len);
}

// gzip.crc32c, the same way.
int64_t bx_gzip_crc32c(const BxStr *data, int64_t before) {
    pthread_once(&crc_once, crc_init);
    return (int64_t)(uint32_t)~crc32c_update(~(uint32_t)before, (const unsigned char *)data->data, (size_t)data->len);
}

// ---------------------------------------------------------------- files

typedef struct {
    int fd;
    int writing;
    Gz *gz;
    unsigned char *buf;
    size_t pos, len, cap;
    size_t written; // so far, when `write_to` last emptied `buf`
    int lost;       // a sync failed: the disk may lack part of it
    int eof;
    // The last block `read_block` returned, kept (one reference) so the
    // next call can refill it in place when the program has let go of it:
    // no new allocation and no extra copy, as with C's reused buffer.
    // Only the process that read it touches it (reference counts aren't
    // atomic).
    BxStr *block;
    size_t block_cap;
    uint64_t block_owner; // serial of the process the block was read for
    const BxProc *block_proc; // and that process, or whoever has its place now
    // The process that last used it: if that process crashes or is
    // stopped, the file is flushed and closed (bx_fs_close_owned).
    uint64_t owner; // serial of the process that used it last
    char path[1024];
    int scrap; // removed, if it isn't closed by who writes it (bx_fs_scrap)
} File;

enum { MAX_FILES = 1 << 16 };
static File *files[MAX_FILES];
static _Atomic int64_t files_hi = -1; // the highest fd ever opened as a File

static uint64_t proc_now(void);

// Any number of processes may use one file. Its lock is held for a whole
// read or write, so lines written by several never mix, and while it's
// closed, so nobody is left using it. The locks are kept by file number and
// never freed: waiting for the lock of a file being closed is safe.
static bx_lock_t file_locks[MAX_FILES]; // all zero bits: unlocked

// Files come in and go out as handles (sched.c, "handles"): a closed one
// finds nothing, even if its number now belongs to another file. The file
// is given locked: `file_done` it. `writing`: opened to write (1), to read (0)
// or either (-1).
static File *file_of(int64_t h, int writing) {
    int64_t fd = bx_fd_of(h);
    if (fd >= 0 && fd < MAX_FILES) {
        bx_lock(&file_locks[fd]);
        File *f = files[fd];
        if (f && (writing < 0 || f->writing == writing) && bx_fd_of(h) == fd) { // still the same file, now that it's locked
            f->owner = proc_now();
            return f;
        }
        int other = f && bx_fd_of(h) == fd; // open, but for the other thing
        bx_unlock(&file_locks[fd]);
        if (other) {
            const char *why = writing ? "the file was opened to read, not to write" : "the file was opened to write, not to read";
            set_err_text(why, strlen(why));
            return NULL;
        }
    }
    set_err_text("the file is closed", 18);
    return NULL;
}

static void file_done(File *f) { bx_unlock(&file_locks[f->fd]); }

// macOS refuses to read or write 2 GB or more in one call: it's done in parts.
static size_t one_call(size_t n) { return n < (1 << 30) ? n : (1 << 30); }

static ssize_t fill_raw(File *f, unsigned char *dst, size_t cap) {
    if (f->gz) return gz_read(f->gz, dst, cap);
    ssize_t n;
    do n = read(f->fd, dst, one_call(cap));
    while (n < 0 && errno == EINTR);
    return n;
}

static void read_failed(File *f) {
    if (f->gz && f->gz->bad) set_err("read", f->path, f->gz->bad);
    else set_errno("read", f->path, f->gz && f->gz->io_errno ? f->gz->io_errno : errno);
}

// Reads more into the buffer. 1 if it got more, 0 at the end, -1 on error.
static int fill(File *f) {
    if (f->eof) return 0;
    if (f->pos > 0) {
        memmove(f->buf, f->buf + f->pos, f->len - f->pos);
        f->len -= f->pos;
        f->pos = 0;
    }
    if (f->len == f->cap) {
        f->cap *= 2;
        f->buf = realloc(f->buf, f->cap);
        if (!f->buf) bx_fatal("out of memory");
    }
    ssize_t n = fill_raw(f, f->buf + f->len, f->cap - f->len);
    if (n < 0) {
        read_failed(f);
        return -1;
    }
    if (n == 0) {
        f->eof = 1;
        return 0;
    }
    f->len += (size_t)n;
    return 1;
}

static uint64_t proc_now(void) { return bx_proc_now_serial(); }

// The last blocks of files that another process closed. Only the process a block was read
// for can let go of it (it may still be reading it, and counts aren't atomic): it does,
// the next time it opens or reads a file. One that has ended gave its memory back already.
typedef struct Left {
    struct Left *next;
    uint64_t owner;
    const BxProc *proc;
    BxStr *block;
} Left;
static Left *left;
static _Atomic int64_t left_count;
static bx_lock_t left_lock;

// Takes out what is `me`'s, and forgets what belonged to processes that have ended.
static void take_left(uint64_t me) {
    if (!atomic_load_explicit(&left_count, memory_order_relaxed)) return;
    Left *mine = NULL;
    bx_lock(&left_lock);
    for (Left **at = &left; *at;) {
        Left *l = *at;
        int ended = !bx_proc_is(l->proc, l->owner);
        if (l->owner != me && !ended) {
            at = &l->next;
            continue;
        }
        *at = l->next;
        atomic_fetch_sub_explicit(&left_count, 1, memory_order_relaxed);
        if (l->owner == me) {
            l->next = mine;
            mine = l;
        } else {
            free(l);
        }
    }
    bx_unlock(&left_lock);
    while (mine) {
        Left *l = mine;
        mine = l->next;
        bx_release(l->block);
        free(l);
    }
}

static void leave_block(File *f) {
    take_left(proc_now());
    if (!bx_proc_is(f->block_proc, f->block_owner)) return;
    Left *l = malloc(sizeof *l);
    if (!l) bx_fatal("out of memory");
    *l = (Left){NULL, f->block_owner, f->block_proc, f->block};
    bx_lock(&left_lock);
    l->next = left;
    left = l;
    atomic_fetch_add_explicit(&left_count, 1, memory_order_relaxed);
    bx_unlock(&left_lock);
}

static void file_free(File *f) {
    if (f->block && f->block_owner == proc_now()) bx_release(f->block);
    else if (f->block) leave_block(f);
    free(f->gz);
    free(f->buf);
    free(f);
}

static int flush(File *f);

// The file `h` is worth nothing until it's complete (http.sink's .part): it goes
// with the process that writes it, or with the program.
void bx_fs_scrap(int64_t h) {
    int64_t fd = bx_fd_of(h);
    if (fd < 0 || fd >= MAX_FILES) return;
    bx_lock(&file_locks[fd]);
    if (files[fd]) files[fd]->scrap = 1;
    bx_unlock(&file_locks[fd]);
}

// Process `p` ended: flush and close the files it used last (all of them if
// it crashed or was stopped, else what it forgot: bx_fd_forgotten), so what
// it wrote isn't lost and no file stays open.
static void close_owned(uint64_t p) {
    int64_t hi = atomic_load(&files_hi);
    for (int64_t fd = 0; fd <= hi; fd++) {
        if (!__atomic_load_n(&files[fd], __ATOMIC_RELAXED)) continue;
        bx_lock(&file_locks[fd]);
        File *f = files[fd];
        if (f && f->owner == p && bx_fd_forgotten(fd, p)) {
            if (f->scrap) unlink(f->path);
            else if (f->writing) flush(f);
            __atomic_store_n(&files[fd], NULL, __ATOMIC_RELAXED);
            bx_fd_retire(fd);
            close_file(f->fd);
            file_free(f);
        }
        bx_unlock(&file_locks[fd]);
    }
}

// When the program ends, however it ends (main returns, os.exit, a panic):
// what was written to files not closed yet still reaches them. A process on
// another thread can be in the middle of a write: it's waited for, but not
// for long (it could be writing to a pipe nobody reads).
static void flush_all(void) {
    int64_t hi = atomic_load(&files_hi);
    int patience = 200; // milliseconds, for all files together
    for (int64_t fd = 0; fd <= hi; fd++) {
        if (!__atomic_load_n(&files[fd], __ATOMIC_RELAXED)) continue;
        int got;
        while (!(got = bx_trylock(&file_locks[fd])) && patience-- > 0) usleep(1000);
        if (!got) continue;
        if (files[fd] && files[fd]->scrap) unlink(files[fd]->path);
        else if (files[fd] && files[fd]->writing) flush(files[fd]);
        bx_unlock(&file_locks[fd]);
    }
}
static pthread_once_t flush_once = PTHREAD_ONCE_INIT;
static void flush_at_exit(void) { atexit(flush_all); }
static void cleanup_on(void) { bx_fs_cleanup = close_owned; }
static pthread_once_t cleanup_once = PTHREAD_ONCE_INIT;

// Writes `n` bytes. How many it wrote: fewer than `n` when it failed (errno).
static size_t write_some(int fd, const char *p, size_t n) {
    size_t done = 0;
    while (done < n) {
        ssize_t w = write(fd, p + done, one_call(n - done));
        if (w < 0) {
            if (errno == EINTR) continue;
            break;
        }
        done += (size_t)w;
    }
    return done;
}

static int write_all(int fd, const char *p, size_t n) { return write_some(fd, p, n) == n ? 0 : -1; }

// Opens `path`: mode 0 to read, 1 to create (or empty) and write, 2 to
// append, 3 to read a gzip file as it is, still packed. A new file has the
// permissions in the bits after the first three, if there are any. The
// file's number, or -1.
int64_t bx_fs_open(const BxStr *path, int64_t mode) {
    clear_err();
    take_left(proc_now());
    char p[1024];
    mode_t perms = mode >> 3 ? (mode_t)(mode >> 3) & 0777 : 0644;
    mode &= 7;
    int reading = mode == 0 || mode == 3;
    const char *what = reading ? "open" : "create";
    if (!cpath(path, p, sizeof p, what)) return -1;
    int flags = reading ? O_RDONLY : mode == 1 ? O_WRONLY | O_CREAT | O_TRUNC : O_WRONLY | O_CREAT | O_APPEND;
    int fd = open_file(p, flags | O_CLOEXEC, perms);
    if (fd < 0) {
        set_errno(what, p, errno);
        return -1;
    }
    struct stat st;
    if (fstat(fd, &st) == 0 && S_ISDIR(st.st_mode)) {
        close_file(fd);
        set_errno(what, p, EISDIR);
        return -1;
    }
    if (fd >= MAX_FILES) {
        close_file(fd);
        set_errno(what, p, EMFILE);
        return -1;
    }
    File *f = calloc(1, sizeof(File));
    if (!f) bx_fatal("out of memory");
    f->fd = fd;
    f->writing = !reading;
    f->cap = 1 << 16;
    f->buf = malloc(f->cap);
    if (!f->buf) bx_fatal("out of memory");
    memcpy(f->path, p, strlen(p) + 1);
    if (!f->writing) {
        // gzip? Its first two bytes say so.
        ssize_t n;
        do n = read(fd, f->buf, f->cap);
        while (n < 0 && errno == EINTR);
        if (n < 0) {
            set_errno("read", p, errno);
            close_file(fd);
            file_free(f);
            return -1;
        }
        if (mode == 0 && n >= 2 && f->buf[0] == 0x1f && f->buf[1] == 0x8b) {
            pthread_once(&crc_once, crc_init);
            f->gz = calloc(1, sizeof(Gz));
            if (!f->gz) bx_fatal("out of memory");
            f->gz->fd = fd;
            memcpy(f->gz->in, f->buf, (size_t)n);
            f->gz->ilen = (size_t)n;
        } else {
            f->len = (size_t)n;
            if (n == 0) f->eof = 1;
        }
    }
    f->owner = proc_now();
    pthread_once(&cleanup_once, cleanup_on);
    if (f->writing) pthread_once(&flush_once, flush_at_exit);
    int64_t hi = atomic_load(&files_hi);
    while (fd > hi && !atomic_compare_exchange_weak(&files_hi, &hi, fd)) {}
    bx_lock(&file_locks[fd]);
    __atomic_store_n(&files[fd], f, __ATOMIC_RELAXED);
    bx_unlock(&file_locks[fd]);
    return bx_fd_opened(bx_fd_handle(fd));
}

#define LINES "read_block gives any bytes"

// The next line, without its "\n" (or "\r\n"). NULL at the end (no error
// set) or on an error (set). The error is cleared only on the way out with
// NULL: a line read touches no thread-local state (a call on macOS).
static BxStr *read_line(File *f) {
    size_t scanned = f->pos;
    for (;;) {
        unsigned char *nl = memchr(f->buf + scanned, '\n', f->len - scanned);
        if (nl) {
            size_t end = (size_t)(nl - f->buf), start = f->pos;
            f->pos = end + 1;
            if (end > start && f->buf[end - 1] == '\r') end--;
            return text_of(f->path, f->buf + start, end - start, LINES);
        }
        size_t seen = f->len - f->pos;
        int r = fill(f);
        if (r < 0) return NULL;
        scanned = f->pos + seen;
        if (r == 0) {
            if (f->pos == f->len) {
                clear_err();
                return NULL;
            }
            size_t start = f->pos, end = f->len;
            f->pos = f->len;
            if (end > start && f->buf[end - 1] == '\r') end--;
            return text_of(f->path, f->buf + start, end - start, LINES);
        }
    }
}

BxStr *bx_fs_read_line(int64_t fd) {
    File *f = file_of(fd, 0);
    if (!f) return NULL;
    BxStr *r = read_line(f);
    file_done(f);
    return r;
}

// Up to `max` bytes; NULL at the end (no error) or on an error.
static BxStr *read_chunk(File *f, int64_t max) {
    if (max <= 0) {
        set_err_text("the chunk size must be at least 1", 33);
        return NULL;
    }
    if (f->pos == f->len) {
        int r = fill(f);
        if (r < 0) return NULL;
        if (r == 0) return NULL;
    }
    // Whole letters: one that is cut at the end comes with the next chunk.
    size_t n;
    for (;;) {
        size_t have = f->len - f->pos;
        const char *p = (const char *)f->buf + f->pos;
        n = (size_t)max < have ? (size_t)max : have;
        size_t whole = (size_t)bx_text_whole(p, (int64_t)n);
        if (whole) {
            n = whole;
            break;
        }
        // Less than one letter: it comes whole, even if that's over `max`.
        while (n < have && (p[n] & 0xC0) == 0x80 && !bx_text_whole(p, (int64_t)n)) n++;
        if (bx_text_whole(p, (int64_t)n)) break;
        if (n < have) break; // what follows isn't the rest of it: not text
        int r = fill(f);
        if (r < 0) return NULL;
        if (r == 0) break;
    }
    BxStr *s = text_of(f->path, f->buf + f->pos, n, LINES);
    f->pos += n;
    return s;
}

BxStr *bx_fs_read_chunk(int64_t fd, int64_t max) {
    clear_err();
    File *f = file_of(fd, 0);
    if (!f) return NULL;
    BxStr *r = read_chunk(f, max);
    file_done(f);
    return r;
}

static int flush(File *f) {
    size_t done = write_some(f->fd, (char *)f->buf, f->len);
    if (done < f->len) {
        set_errno("write to", f->path, errno);
        // A disk that got full took a part: another try writes only the rest.
        f->len -= done;
        memmove(f->buf, f->buf + done, f->len);
        return -1;
    }
    f->len = 0;
    return 0;
}

// A file that gets a lot is written in bigger pieces: each costs the system
// about the same, whatever its size.
enum { BIG_WRITE = 1 << 18 };

static int64_t write_to(File *f, const BxStr *data) {
    if (f->len + (size_t)data->len > f->cap) {
        f->written += f->len + (size_t)data->len;
        if (flush(f) < 0) return 0;
        if (f->cap < BIG_WRITE && f->written >= BIG_WRITE) {
            unsigned char *b = realloc(f->buf, BIG_WRITE);
            if (b) f->buf = b, f->cap = BIG_WRITE; // else on with the small one
        }
        if ((size_t)data->len >= f->cap) {
            size_t n = (size_t)data->len, done = write_some(f->fd, data->data, n);
            if (done == n) return 1;
            int why = errno;
            // A disk that got full took a part. The rest waits in the buffer, as a small
            // piece does: the next write, a flush or close writes it, or fails.
            unsigned char *b = done ? realloc(f->buf, n - done > f->cap ? n - done : f->cap) : NULL;
            if (!b) {
                set_errno("write to", f->path, why);
                return 0;
            }
            f->buf = b;
            if (n - done > f->cap) f->cap = n - done;
            memcpy(b, data->data + done, n - done);
            f->len = n - done;
            return 1;
        }
    }
    memcpy(f->buf + f->len, data->data, (size_t)data->len);
    f->len += (size_t)data->len;
    return 1;
}

int64_t bx_fs_write_to(int64_t fd, const BxStr *data) {
    clear_err();
    File *f = file_of(fd, 1);
    if (!f) return 0;
    int64_t r = write_to(f, data);
    file_done(f);
    return r;
}

// file.flush: what's buffered goes to the system.
int64_t bx_fs_flush(int64_t h) {
    clear_err();
    File *f = file_of(h, 1);
    if (!f) return 0;
    int ok = flush(f) == 0;
    file_done(f);
    return ok;
}

// file.moved: 1 if the name it was opened by leads to another file, or to
// none; 0 if it's still this one, -1 if it can't be told (the error is set).
int64_t bx_fs_moved(int64_t h) {
    clear_err();
    File *f = file_of(h, -1);
    if (!f) return -1;
    struct stat here, there;
    int64_t r = -1;
    if (fstat(f->fd, &here) == 0) {
        if (stat(f->path, &there) == 0) r = here.st_ino != there.st_ino || here.st_dev != there.st_dev;
        else if (errno == ENOENT || errno == ENOTDIR) r = 1;
    }
    if (r < 0) set_errno("look at", f->path, errno);
    file_done(f);
    return r;
}

int64_t bx_fs_close(int64_t h) {
    clear_err();
    int64_t fd = bx_fd_of(h);
    File *f = NULL;
    if (fd >= 0 && fd < MAX_FILES) {
        // Waits for whoever is reading or writing it right now. The handle
        // is taken under the lock: of two closing at once, one gets it.
        bx_lock(&file_locks[fd]);
        if (bx_fd_take(h) == fd) f = files[fd];
        if (!f) bx_unlock(&file_locks[fd]);
    }
    if (!f) {
        set_err_text("the file is already closed", 26);
        return 0;
    }
    int ok = 1;
    if (f->writing && flush(f) < 0) ok = 0;
    __atomic_store_n(&files[fd], NULL, __ATOMIC_RELAXED);
    if (close_file(f->fd) < 0 && ok) {
        set_errno("close", f->path, errno);
        ok = 0;
    }
    file_free(f);
    bx_unlock(&file_locks[fd]);
    return ok;
}

// ---------------------------------------------------------------- really on the disk
//
// The system keeps what's written in memory and puts it on the disk when it
// suits it: seconds later. A power cut in between loses it. `sync` waits
// until it's there, which takes the disk milliseconds: a thread of its own
// waits for that and answers through a pipe, and the process waits for the
// pipe as for a socket (which is also what closes it if the process ends).

typedef struct {
    int fd, answer;
} Sync;

// 0, or why it isn't on the disk.
static int sync_fd(int fd) {
    // A seed can't cut the computer's power, so its thousands of tries don't
    // wait for the real disk. What can't be synced still says so.
    struct stat st;
    if (bx_sim_on() && fstat(fd, &st) == 0 && (S_ISREG(st.st_mode) || S_ISDIR(st.st_mode))) return 0;
#ifdef F_FULLFSYNC
    // On macOS, fsync leaves it in the disk's own memory. (Some disks, as on
    // a network, only know fsync.)
    if (fcntl(fd, F_FULLFSYNC) == 0) return 0;
#endif
    int r;
    do r = fsync(fd);
    while (r < 0 && errno == EINTR);
    return r < 0 ? errno : 0;
}

static void *sync_thread(void *arg) {
    Sync *s = arg;
    int why = sync_fd(s->fd);
    // An answer nobody waits for any more (its process was stopped) is lost,
    // without a signal: see sync_start.
    ssize_t n = write(s->answer, &why, sizeof why);
    (void)n;
    close_file(s->fd);
    close(s->answer);
    free(s);
    return NULL;
}

// Starts it for `fd`, which it closes. Where the answer comes from, or -1.
static int64_t sync_start(int fd, const char *path) {
    int p[2];
    Sync *s = malloc(sizeof *s);
    if (!s) bx_fatal("out of memory");
    if (fd < 0 || pipe(p) < 0) {
        set_errno("sync", path, errno);
        if (fd >= 0) close_file(fd);
        free(s);
        return -1;
    }
    *s = (Sync){fd, p[1]};
    fcntl(p[0], F_SETFD, FD_CLOEXEC);
    fcntl(p[1], F_SETFD, FD_CLOEXEC);
    fcntl(p[0], F_SETFL, O_NONBLOCK);
#ifdef F_SETNOSIGPIPE
    // Linux sends SIGPIPE to the thread that wrote, which has it blocked
    // (below). macOS sends it to the whole program, and it would end.
    fcntl(p[1], F_SETNOSIGPIPE, 1);
#endif
    bx_fd_register(p[0]);
    sigset_t all, old;
    sigfillset(&all);
    pthread_sigmask(SIG_BLOCK, &all, &old); // signals go to the workers
    pthread_t t;
    // Under the simulator right here: how long the real disk takes can't
    // change what a seed does. (And when there's no thread to be had.)
    if (bx_sim_on() || pthread_create(&t, NULL, sync_thread, s) != 0) sync_thread(s);
    else pthread_detach(t);
    pthread_sigmask(SIG_SETMASK, &old, NULL);
    return bx_fd_handle(p[0]);
}

// file.sync, in two steps: what's buffered goes to the system, and the disk
// is asked.
int64_t bx_fs_sync_file(int64_t h) {
    clear_err();
    File *f = file_of(h, 1);
    if (!f) return -1;
    int64_t from = -1;
    // Linux tells of a lost write once, and says yes the next time.
    if (f->lost) set_err("sync", f->path, "an earlier sync failed, and part of it may be lost");
    else if (flush(f) == 0) from = sync_start(fcntl(f->fd, F_DUPFD_CLOEXEC, 0), f->path);
    file_done(f);
    return from;
}

// fs.sync: a file or a folder by its name.
int64_t bx_fs_sync_path(const BxStr *path) {
    clear_err();
    char p[1024];
    if (!cpath(path, p, sizeof p, "sync")) return -1;
    return sync_start(open_to_read(p, O_RDONLY | O_CLOEXEC | O_NONBLOCK), p);
}

// The disk's answer: 1 it's there, 0 it isn't, -1 not yet: park, and ask
// again. `h` is the file, -1 for a path.
int64_t bx_fs_sync_end(int64_t from, int64_t h, const BxStr *path) {
    clear_err();
    int64_t fd = bx_fd_of(from);
    int why;
    while (read((int)fd, &why, sizeof why) != sizeof why)
        if (bx_fd_wait(fd, 0)) return -1;
    bx_net_close(from);
    if (!why) return 1;
    File *f = file_of(h, 1); // none for a path, or if it was closed meanwhile
    if (f) {
        f->lost = 1;
        file_done(f);
    }
    // BinX's text has no zero at its end, and C's words for a message need one.
    char p[1024];
    snprintf(p, sizeof p, "%.*s", (int)(path->len < 1023 ? path->len : 1023), path->data);
    if (why == EINVAL || why == ENOTSUP) set_err("sync", p, "it isn't kept on a disk");
    else set_errno("sync", p, why);
    return 0;
}

// A plain file straight into the string that will hold it, when its size is
// known. NULL when that doesn't work out (it's changing, or it's no plain
// file): then the usual way reads it, from where this started.
static BxStr *read_at_once(File *f) {
    struct stat st;
    if (f->gz || f->eof || fstat(f->fd, &st) != 0 || !S_ISREG(st.st_mode) || st.st_size <= (off_t)f->len) return NULL;
    size_t had = f->len, size = (size_t)st.st_size, at = had;
    BxStr *s = bx_str_alloc((int64_t)size);
    memcpy(s->data, f->buf, had);
    ssize_t n = 1;
    while (n > 0 && at < size) {
        n = fill_raw(f, (unsigned char *)s->data + at, size - at);
        if (n > 0) at += (size_t)n;
    }
    char more;
    if (at == size && fill_raw(f, (unsigned char *)&more, 1) == 0) return s;
    bx_release(s);
    lseek(f->fd, (off_t)had, SEEK_SET);
    return NULL;
}

// The whole file. NULL on an error.
static BxStr *read_whole(const BxStr *path, int64_t mode, int text) {
    int64_t fd = bx_fd_take(bx_fs_open(path, mode));
    if (fd < 0) return NULL;
    File *f = files[fd];
    BxStr *s = read_at_once(f);
    if (!s) {
        int r;
        while ((r = fill(f)) > 0) {}
        if (r == 0) s = bx_str_from((char *)f->buf + f->pos, (int64_t)(f->len - f->pos));
    }
    if (s && text && !is_text(f->path, (const unsigned char *)s->data, (size_t)s->len, "fs.read_bytes reads any file")) {
        bx_release(s);
        s = NULL;
    }
    // (close_owned looks through every open file, for another process that ended.)
    bx_lock(&file_locks[fd]);
    __atomic_store_n(&files[fd], NULL, __ATOMIC_RELAXED);
    bx_unlock(&file_locks[fd]);
    close_file(f->fd);
    file_free(f);
    return s;
}

// Decompressed if it is gzip; and as it is on the disk.
BxStr *bx_fs_read(const BxStr *path) { return read_whole(path, 0, 1); }
BxStr *bx_fs_read_raw(const BxStr *path) { return read_whole(path, 3, 0); }

// fs.write_bytes(path, b) and file.write_bytes(b): Bytes are Strings inside.
int64_t bx_fs_write(const BxStr *path, const BxStr *data, int64_t append);
int64_t bx_fs_write_to(int64_t fd, const BxStr *data);
int64_t bx_fs_write_bytes(const BxStr *path, const BxStr *data) { return bx_fs_write(path, data, 0); }
int64_t bx_fs_write_bytes_to(int64_t fd, const BxStr *data) { return bx_fs_write_to(fd, data); }

// fs.read_bytes(path): the whole file as Bytes (gzip decompressed, as fs.read).
BxStr *bx_fs_read_bytes_all(const BxStr *path) { return read_whole(path, 0, 0); }

// file.read_bytes(max): exactly `max` bytes, fewer only at the end of the
// file; NULL at the end (no error) or on an error.
static BxStr *read_bytes(File *f, int64_t max) {
    if (max <= 0) {
        set_err_text("the number of bytes must be at least 1", 38);
        return NULL;
    }
    size_t want = (size_t)max;
    uint64_t me = proc_now();
    take_left(me);
    // The block to fill: the last one again if nothing but this file holds
    // it any more (nobody can see it change), else a new one.
    BxStr *s = NULL;
    size_t cap = want;
    int keep = f->block_owner == me || !f->block;
    if (f->block && f->block_owner == me) {
        if (f->block->h.rc == 1 && f->block_cap >= want) {
            s = f->block;
            cap = f->block_cap;
        } else {
            bx_release(f->block);
        }
        f->block = NULL;
    }
    if (!s) s = bx_str_alloc(max);
    // First what is already buffered, then straight from the file into the
    // block: no copy through the buffer.
    size_t got = f->len - f->pos;
    if (got > want) got = want;
    memcpy(s->data, f->buf + f->pos, got);
    f->pos += got;
    while (got < want && !f->eof) {
        ssize_t n = fill_raw(f, (unsigned char *)s->data + got, want - got);
        if (n < 0) {
            read_failed(f);
            bx_release(s);
            return NULL;
        }
        if (n == 0) f->eof = 1;
        got += (size_t)n;
    }
    if (got == 0) {
        bx_release(s);
        return NULL;
    }
    s->len = (int64_t)got;
    if (keep) {
        // One reference for the file, one for the caller.
        f->block = bx_retain(s);
        f->block_cap = cap;
        f->block_owner = me;
        f->block_proc = bx_current();
    }
    return s;
}

BxStr *bx_fs_read_bytes(int64_t fd, int64_t max) {
    clear_err();
    File *f = file_of(fd, 0);
    if (!f) return NULL;
    BxStr *r = read_bytes(f, max);
    file_done(f);
    return r;
}

// file.seek(pos): the next read starts `pos` bytes from the file's start.
static int64_t seek_to(File *f, int64_t pos) {
    if (pos < 0) {
        set_err_text("the position must be 0 or more", 30);
        return 0;
    }
    if (f->gz) {
        set_err_text("a gzip file can only be read from its start", 43);
        return 0;
    }
    if (lseek(f->fd, (off_t)pos, SEEK_SET) < 0) {
        set_errno("seek in", f->path, errno);
        return 0;
    }
    // What was buffered belongs to the old position.
    f->pos = f->len = 0;
    f->eof = 0;
    return 1;
}

// file.position: how many bytes from the file's start the next read or write
// is; -1 on failure.
int64_t bx_fs_position(int64_t fd) {
    clear_err();
    File *f = file_of(fd, -1);
    if (!f) return -1;
    int64_t at = -1;
    if (f->gz) {
        set_err_text("a gzip file has no positions: it can only be read from its start", 64);
    } else {
        // What's written to the end goes there, wherever the system stands.
        int to_end = f->writing && (fcntl(f->fd, F_GETFL) & O_APPEND);
        at = (int64_t)lseek(f->fd, 0, to_end ? SEEK_END : SEEK_CUR);
        if (at < 0) set_errno("find the position in", f->path, errno);
        else if (f->writing) at += (int64_t)f->len; // not handed over yet
        else at -= (int64_t)(f->len - f->pos);      // read ahead
    }
    file_done(f);
    return at;
}

int64_t bx_fs_seek(int64_t fd, int64_t pos) {
    clear_err();
    File *f = file_of(fd, 0);
    if (!f) return 0;
    int64_t r = seek_to(f, pos);
    file_done(f);
    return r;
}

int64_t bx_fs_write(const BxStr *path, const BxStr *data, int64_t append) {
    clear_err();
    char p[1024];
    if (!cpath(path, p, sizeof p, "write")) return 0;
    int fd = open_file(p, O_WRONLY | O_CREAT | O_CLOEXEC | (append ? O_APPEND : O_TRUNC), 0644);
    if (fd < 0) {
        set_errno("write", p, errno);
        return 0;
    }
    int ok = write_all(fd, data->data, (size_t)data->len) == 0;
    if (!ok) set_errno("write", p, errno);
    if (close_file(fd) < 0 && ok) {
        set_errno("write", p, errno);
        ok = 0;
    }
    return ok;
}

int64_t bx_fs_exists(const BxStr *path) {
    char p[1024];
    struct stat st;
    if (path->len == 0 || (size_t)path->len >= sizeof p || memchr(path->data, 0, (size_t)path->len)) return 0;
    memcpy(p, path->data, (size_t)path->len);
    p[path->len] = 0;
    bx_trap_file(p);
    return bx_act(ACT_READ, p) && stat(p, &st) == 0;
}

int64_t bx_fs_is_dir(const BxStr *path) {
    char p[1024];
    struct stat st;
    if (path->len == 0 || (size_t)path->len >= sizeof p || memchr(path->data, 0, (size_t)path->len)) return 0;
    memcpy(p, path->data, (size_t)path->len);
    p[path->len] = 0;
    bx_trap_file(p);
    return bx_act(ACT_READ, p) && stat(p, &st) == 0 && S_ISDIR(st.st_mode);
}

// The size in bytes, or -1.
int64_t bx_fs_size(const BxStr *path) {
    clear_err();
    char p[1024];
    struct stat st;
    if (!cpath(path, p, sizeof p, "read the size of")) return -1;
    if (stat(p, &st) < 0) {
        set_errno("read the size of", p, errno);
        return -1;
    }
    return st.st_size;
}

// A file, or an empty folder.
int64_t bx_fs_remove(const BxStr *path) {
    clear_err();
    char p[1024];
    if (!cpath(path, p, sizeof p, "remove")) return 0;
    struct stat st;
    if (lstat(p, &st) == 0 && S_ISDIR(st.st_mode)) {
        if (rmdir(p) < 0) {
            set_errno("remove", p, errno);
            return 0;
        }
        return 1;
    }
    if (unlink(p) < 0) {
        set_errno("remove", p, errno);
        return 0;
    }
    return 1;
}

// Gives the file or folder `from` the name `to`, in one step: whoever opens
// `to` finds the old file or the new one, whole.
int64_t bx_fs_rename(const BxStr *from, const BxStr *to) {
    clear_err();
    char a[1024], b[1024];
    if (!cpath(from, a, sizeof a, "rename") || !cpath(to, b, sizeof b, "rename to")) return 0;
    if (rename(a, b) < 0) {
        int e = errno;
        struct stat to_what;
        if ((e == EISDIR || e == ENOTDIR || e == ENOTEMPTY || e == EEXIST) && lstat(b, &to_what) == 0) {
            // It's about the other one: "it is a folder" read as if `a` were.
            char why[1200];
            snprintf(why, sizeof why, "there is %s at \"%s\" already",
                     !S_ISDIR(to_what.st_mode) ? "a file" : e == EISDIR ? "a folder" : "a folder with something in it", b);
            set_err("rename", a, why);
            return 0;
        }
        set_errno("rename", a, e);
        return 0;
    }
    return 1;
}

// Which folder it is, to know it again.
typedef struct {
    dev_t disk;
    ino_t number;
} FolderId;

// What a removal couldn't take away: the folders that stay, by their number, so that it
// goes past them, and the first reason.
typedef struct {
    FolderId *slots; // a hash table; a number 0 is an empty place
    size_t room, n;
    int why;
    int own; // a folder of the program's own: it may give itself the permission
} Stays;

static FolderId *stays_at(const Stays *s, FolderId f) {
    size_t i = (size_t)(f.number * 0x9E3779B97F4A7C15u) & (s->room - 1);
    while (s->slots[i].number && (s->slots[i].number != f.number || s->slots[i].disk != f.disk)) i = (i + 1) & (s->room - 1);
    return &s->slots[i];
}

static int stays(const Stays *s, dev_t disk, ino_t number) {
    return s->n && stays_at(s, (FolderId){disk, number})->number != 0;
}

static void leave(Stays *s, dev_t disk, ino_t number, int why) {
    if (!s->why) s->why = why;
    if (number == 0 || stays(s, disk, number)) return;
    if (s->n * 2 >= s->room) {
        Stays more = {.room = s->room ? s->room * 2 : 64};
        more.slots = calloc(more.room, sizeof(FolderId));
        if (!more.slots) bx_fatal("out of memory");
        for (size_t i = 0; i < s->room; i++)
            if (s->slots[i].number) *stays_at(&more, s->slots[i]) = s->slots[i];
        free(s->slots);
        s->slots = more.slots, s->room = more.room;
    }
    *stays_at(s, (FolderId){disk, number}) = (FolderId){disk, number};
    s->n++;
}

// Removes what it can from the open folder `d`, up to the first folder in it
// that has something: gives that one, open, or -1. Then `*rest` says whether
// something stayed in `d`.
static int remove_names(DIR *d, Stays *s, int *rest) {
    struct dirent *e;
    struct stat here, st;
    *rest = 0;
    if (fstat(dirfd(d), &here) < 0) {
        if (!s->why) s->why = errno;
        *rest = 1;
        return -1;
    }
    while (errno = 0, (e = readdir(d))) {
        if (!strcmp(e->d_name, ".") || !strcmp(e->d_name, "..")) continue;
        if (stays(s, here.st_dev, e->d_ino)) {
            *rest = 1;
            continue;
        }
        int folder = e->d_type == DT_DIR;
        // Some disks don't say it with the name.
        if (e->d_type == DT_UNKNOWN)
            folder = fstatat(dirfd(d), e->d_name, &st, AT_SYMLINK_NOFOLLOW) == 0 && S_ISDIR(st.st_mode);
        int how = folder ? AT_REMOVEDIR : 0, r = unlinkat(dirfd(d), e->d_name, how);
        if (r != 0 && errno == EACCES && s->own && fchmod(dirfd(d), 0700) == 0) r = unlinkat(dirfd(d), e->d_name, how);
        if (r == 0 || errno == ENOENT) continue;
        int why = errno, full = why == ENOTEMPTY || why == EEXIST, closed = why == EACCES || why == EPERM;
        if (folder && (full || closed)) {
            // Never through a link that somebody put there meanwhile.
            int flags = O_RDONLY | O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC, inside = openat(dirfd(d), e->d_name, flags);
            if (inside < 0 && errno == EACCES && s->own && fchmodat(dirfd(d), e->d_name, 0700, 0) == 0)
                inside = openat(dirfd(d), e->d_name, flags);
            if (inside < 0 && errno == ENOENT) continue;
            if (inside < 0) why = errno;
            // It stays whatever is in it, and what's in it can go.
            if (closed || inside < 0) leave(s, here.st_dev, e->d_ino, why);
            if (inside >= 0) return inside;
        }
        if (!s->why) s->why = why;
        *rest = 1;
    }
    if (errno) {
        if (!s->why) s->why = errno;
        *rest = 1;
    }
    return -1;
}

// Removes `p` and, if it is a folder, everything in it. Symbolic links are
// removed, never followed, so nothing outside the folder is touched, also
// when another program puts a link in the place of a folder while this runs:
// each folder is opened from the one above it, and names are removed from the
// open folder, not by their whole path. However deep it goes, two folders are
// open: the way back is `..`, when that's still the folder it came from.
// There it reads the names again, and finds an empty folder where it was.
//
// What can't be removed doesn't keep the rest: it goes on, and says why at the end.
// `own`: a folder of the program's own (temp.c), where a missing permission is given.
void bx_trap_folder(const char *p); // traps.c

int bx_remove_tree(const char *p, int own); // temp.c too
int bx_remove_tree(const char *p, int own) {
    struct stat st;
    if (lstat(p, &st) < 0) return errno == ENOENT ? 0 : -1;
    if (!S_ISDIR(st.st_mode)) return unlink(p) < 0 && errno != ENOENT ? -1 : 0;
    int here = open(p, O_RDONLY | O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC);
    if (here < 0 && errno == EACCES && own && chmod(p, 0700) == 0) here = open(p, O_RDONLY | O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC);
    if (here < 0) return errno == ENOENT ? 0 : -1;
    FolderId *above = NULL, left = {0};
    Stays s = {.own = own};
    size_t depth = 0, room = 0;
    int err = 0, again = 0; // err: it can't go on at all
    for (;;) {
        DIR *d = fdopendir(here);
        if (!d) {
            err = errno;
            close(here);
            break;
        }
        int rest, next;
        while ((next = remove_names(d, &s, &rest)) >= 0) {
            // A folder that is emptied and never goes away (somebody writes into it, or has
            // a file of it open on a network disk) isn't tried for ever.
            if (fstat(next, &st) < 0) err = errno;
            again = !err && st.st_dev == left.disk && st.st_ino == left.number ? again + 1 : 0;
            if (err || (again <= 8 && !stays(&s, st.st_dev, st.st_ino))) break;
            leave(&s, st.st_dev, st.st_ino, ENOTEMPTY);
            close(next);
            rest = 1;
        }
        if (next >= 0) {
            if (!err && depth == room) {
                room = room * 2 + 64;
                FolderId *more = realloc(above, room * sizeof *more);
                if (more) above = more;
                else err = ENOMEM;
            }
            if (!err && fstat(dirfd(d), &st) < 0) err = errno;
            if (!err) above[depth++] = (FolderId){st.st_dev, st.st_ino};
        } else if (depth > 0) {
            if (fstat(dirfd(d), &st) < 0) err = errno;
            left = (FolderId){st.st_dev, st.st_ino};
            if (!err && rest) leave(&s, st.st_dev, st.st_ino, s.why);
            next = openat(dirfd(d), "..", O_RDONLY | O_DIRECTORY | O_CLOEXEC);
            if (next < 0 || fstat(next, &st) < 0) err = errno;
            // Somebody moved the folder while this was in it.
            else if (st.st_dev != above[--depth].disk || st.st_ino != above[depth].number) err = ENOENT;
        }
        closedir(d);
        if (err && next >= 0) close(next);
        if (err || next < 0) break;
        here = next;
    }
    free(above);
    free(s.slots);
    if (!err) err = s.why;
    if (!err && rmdir(p) < 0 && errno != ENOENT) err = errno;
    errno = err;
    return err ? -1 : 0;
}

// A file or a folder with everything in it (like `rm -rf`). Nothing there
// is not an error.
int64_t bx_fs_remove_all(const BxStr *path) {
    clear_err();
    char p[4096];
    if (!cpath(path, p, 1024, "remove")) return 0;
    size_t n = strlen(p);
    while (n > 1 && p[n - 1] == '/') p[--n] = 0;
    // `uploads/{name}` with the name `..` is the folder above: as with `rm`, a
    // path that ends with it is never what was meant.
    const char *last = strrchr(p, '/') ? strrchr(p, '/') + 1 : p;
    if (!strcmp(p, "/") || !strcmp(last, ".") || !strcmp(last, "..")) {
        set_err("remove", p, "refusing to remove this path");
        return 0;
    }
    bx_trap_folder(p);
    if (bx_remove_tree(p, 0) < 0) {
        int e = errno;
        set_errno("remove", p, e);
        return 0;
    }
    return 1;
}

// Creates the folder and any missing folders above it (like `mkdir -p`).
int64_t bx_fs_make_dir(const BxStr *path) {
    clear_err();
    char p[1024];
    if (!cpath(path, p, sizeof p, "create the folder")) return 0;
    size_t n = strlen(p);
    for (size_t i = 1; i <= n; i++) {
        if (p[i] != '/' && p[i] != 0) continue;
        char c = p[i];
        p[i] = 0;
        // `new/../storage/c` makes `new` too: that's asked for itself.
        struct stat is;
        if (c && strstr(p + i + 1, "..") && stat(p, &is) < 0 && !bx_act(ACT_WRITE, p)) {
            set_err("create the folder", p, bx_act_why());
            return 0;
        }
        if (mkdir(p, 0755) < 0 && errno != EEXIST) {
            set_errno("create the folder", p, errno);
            return 0;
        }
        p[i] = c;
    }
    struct stat st;
    if (stat(p, &st) < 0 || !S_ISDIR(st.st_mode)) {
        set_errno("create the folder", p, EEXIST);
        return 0;
    }
    return 1;
}

static int by_name(const void *a, const void *b) {
    const BxStr *x = *(BxStr *const *)a, *y = *(BxStr *const *)b;
    int64_t n = x->len < y->len ? x->len : y->len;
    int c = memcmp(x->data, y->data, (size_t)n);
    return c ? c : (x->len > y->len) - (x->len < y->len);
}

static int by_name_after_kind(const void *a, const void *b) {
    const BxStr *x = *(BxStr *const *)a, *y = *(BxStr *const *)b;
    int64_t n = x->len < y->len ? x->len : y->len;
    int c = memcmp(x->data + 1, y->data + 1, (size_t)n - 1);
    return c ? c : (x->len > y->len) - (x->len < y->len);
}

// The names in a folder, sorted, without "." and "..". NULL on an error.
void *bx_fs_list(const BxStr *path) {
    clear_err();
    char p[1024];
    if (!cpath(path, p, sizeof p, "list the folder")) return NULL;
    DIR *d = opendir(p);
    if (!d) {
        set_errno("list the folder", p, errno);
        return NULL;
    }
    BxList *l = bx_list_new(1, 0);
    struct dirent *e;
    while ((e = readdir(d))) {
        if (!strcmp(e->d_name, ".") || !strcmp(e->d_name, "..")) continue;
        bx_list_push(l, bx_text_from(e->d_name, (int64_t)strlen(e->d_name)), LIST_REFS);
    }
    closedir(d);
    if (l->len > 1) qsort(l->items, (size_t)l->len, sizeof(void *), by_name);
    return l;
}

// The kind of a name: 0 a file, 1 a folder, 2 a link, 3 something else (a
// socket, a device). The order of `Kind` in std/fs.bx.
static int kind_of(mode_t m) { return S_ISREG(m) ? 0 : S_ISDIR(m) ? 1 : S_ISLNK(m) ? 2 : 3; }

// In nanoseconds since 1970; the nearest an Int holds for a date further
// than the year 2262 (some disks give a file without a date one).
static int64_t date_ns(struct timespec t) {
    int64_t ns;
    if (__builtin_mul_overflow((int64_t)t.tv_sec, (int64_t)1000000000, &ns) || __builtin_add_overflow(ns, (int64_t)t.tv_nsec, &ns))
        return t.tv_sec < 0 ? INT64_MIN : INT64_MAX;
    return ns;
}

// What the system knows of `path`, in the order `known` in std/fs.bx reads
// it. NULL on an error. `follow`: of what a link leads to, not of the link.
void *bx_fs_info(const BxStr *path, int64_t follow) {
    clear_err();
    char p[1024];
    struct stat st;
    if (!cpath(path, p, sizeof p, follow ? "read about" : "read about the link")) return NULL;
    if ((follow ? stat(p, &st) : lstat(p, &st)) < 0) {
        set_errno("read about", p, errno);
        return NULL;
    }
#ifdef __APPLE__
    struct timespec t = st.st_mtimespec;
#else
    struct timespec t = st.st_mtim;
#endif
    int64_t v[] = {kind_of(st.st_mode), st.st_size, date_ns(t),         st.st_mode & 07777,
                   (int64_t)st.st_uid,  (int64_t)st.st_gid, (int64_t)st.st_dev, (int64_t)st.st_ino};
    int64_t n = (int64_t)(sizeof v / sizeof v[0]);
    BxList *l = bx_list_new(LIST_VALS, n);
    memcpy(l->items, v, sizeof v);
    return l;
}

// As bx_fs_list, with the kind of each before its name: "0notes.txt".
void *bx_fs_entries(const BxStr *path) {
    clear_err();
    char p[1024];
    if (!cpath(path, p, sizeof p, "list the folder")) return NULL;
    DIR *d = opendir(p);
    if (!d) {
        set_errno("list the folder", p, errno);
        return NULL;
    }
    BxList *l = bx_list_new(1, 0);
    struct dirent *e;
    while ((e = readdir(d))) {
        if (!strcmp(e->d_name, ".") || !strcmp(e->d_name, "..")) continue;
        int kind = e->d_type == DT_REG ? 0 : e->d_type == DT_DIR ? 1 : e->d_type == DT_LNK ? 2 : 3;
        struct stat st;
        // Some disks don't say it with the name.
        if (e->d_type == DT_UNKNOWN && fstatat(dirfd(d), e->d_name, &st, AT_SYMLINK_NOFOLLOW) == 0)
            kind = kind_of(st.st_mode);
        char name[sizeof e->d_name + 2];
        int n = snprintf(name, sizeof name, "%d%s", kind, e->d_name);
        bx_list_push(l, bx_text_from(name, n), LIST_REFS);
    }
    closedir(d);
    // By name: the kind in front doesn't count.
    if (l->len > 1) qsort(l->items, (size_t)l->len, sizeof(void *), by_name_after_kind);
    return l;
}

int64_t bx_fs_set_permissions(const BxStr *path, int64_t mode) {
    clear_err();
    char p[1024];
    if (!cpath(path, p, sizeof p, "change the permissions of")) return 0;
    if (chmod(p, (mode_t)mode) < 0) {
        set_errno("change the permissions of", p, errno);
        return 0;
    }
    return 1;
}

// The date of its last change, in nanoseconds since 1970.
int64_t bx_fs_set_changed(const BxStr *path, int64_t ns) {
    clear_err();
    char p[1024];
    if (!cpath(path, p, sizeof p, "change the date of")) return 0;
    int64_t secs = ns / 1000000000, rest = ns % 1000000000;
    if (rest < 0) secs--, rest += 1000000000;
    struct timespec t[2] = {{.tv_nsec = UTIME_OMIT}, {.tv_sec = (time_t)secs, .tv_nsec = (long)rest}};
    if (utimensat(AT_FDCWD, p, t, 0) < 0) {
        set_errno("change the date of", p, errno);
        return 0;
    }
    return 1;
}

// A link at `path` that leads to `target`, which is kept as it's written.
int64_t bx_fs_link(const BxStr *target, const BxStr *path) {
    clear_err();
    char to[1024], p[1024];
    if (!cpath(path, p, sizeof p, "create the link")) return 0;
    if (target->len == 0 || (size_t)target->len >= sizeof to || memchr(target->data, 0, (size_t)target->len)) {
        set_err("create the link", p, "what it leads to isn't a path");
        return 0;
    }
    memcpy(to, target->data, (size_t)target->len);
    to[target->len] = 0;
    if (symlink(to, p) < 0) {
        set_errno("create the link", p, errno);
        return 0;
    }
    return 1;
}

BxStr *bx_fs_read_link(const BxStr *path) {
    clear_err();
    char p[1024], to[PATH_MAX];
    if (!cpath(path, p, sizeof p, "read the link")) return NULL;
    ssize_t n = readlink(p, to, sizeof to);
    if (n < 0) {
        if (errno == EINVAL) set_err("read the link", p, "it isn't a link");
        else set_errno("read the link", p, errno);
        return NULL;
    }
    return text_of(p, (unsigned char *)to, (size_t)n, "the name it leads to can't be a String");
}

char *bx_sandbox_getcwd(char *buf, size_t size); // sandbox.c

BxStr *bx_fs_real_path(const BxStr *path) {
    clear_err();
    char p[1024], real[PATH_MAX];
    if (!cpath(path, p, sizeof p, "find")) return NULL;
    // (macOS finds the folder we're in by reading it, which a sandbox may not allow: the
    // start of a relative path is the one it noted.)
    char whole[PATH_MAX];
    const char *from = p;
    if (p[0] != '/' && bx_sandbox_getcwd(whole, sizeof whole - strlen(p) - 1)) {
        strcat(strcat(whole, "/"), p);
        from = whole;
    }
    if (!realpath(from, real)) {
        set_errno("find", p, errno);
        return NULL;
    }
    return text_of(p, (unsigned char *)real, strlen(real), "its whole name can't be a String");
}

// ---------------------------------------------------------------- env, os

bx_lock_t bx_env_lock = BX_LOCK_INIT;

char *bx_env_copy(const char *name) {
    bx_lock(&bx_env_lock);
    const char *v = getenv(name);
    char *copy = v ? strdup(v) : NULL;
    bx_unlock(&bx_env_lock);
    if (v && !copy) bx_fatal("out of memory");
    return copy;
}

// A text with its zero at the end, in `room` or, when that is too small, in memory of its
// own: for done_with.
static char *ended(const BxStr *s, char *room, size_t size) {
    char *to = (size_t)s->len < size ? room : malloc((size_t)s->len + 1);
    if (!to) bx_fatal("out of memory");
    memcpy(to, s->data, (size_t)s->len);
    to[s->len] = 0;
    return to;
}

static void done_with(char *text, const char *room) {
    if (text != room) free(text);
}

BxStr *bx_env_get(const BxStr *name) {
    if (name->len == 0 || memchr(name->data, 0, (size_t)name->len)) return NULL;
    char room[256];
    char *n = ended(name, room, sizeof room);
    BxStr *value = NULL;
    if (bx_act(ACT_ENV, n)) {
        bx_lock(&bx_env_lock);
        const char *v = getenv(n);
        value = v ? bx_text_from(v, (int64_t)strlen(v)) : NULL;
        bx_unlock(&bx_env_lock);
        bx_trap_env(n);
    }
    done_with(n, room);
    return value;
}

// Sets a variable; `replace` 0 keeps a value that is already set.
int64_t bx_env_set(const BxStr *name, const BxStr *value, int64_t replace) {
    clear_err();
    if (name->len == 0 || memchr(name->data, 0, (size_t)name->len) ||
        memchr(name->data, '=', (size_t)name->len)) {
        set_err_text("an environment variable's name can't be empty or contain `=`", 60);
        return 0;
    }
    if (memchr(value->data, 0, (size_t)value->len)) {
        set_err_text("an environment variable's value can't contain a zero byte", 57);
        return 0;
    }
    if (!bx_act_may()) {
        set_err_text(bx_act_why(), (int64_t)strlen(bx_act_why()));
        return 0;
    }
    char room[256], room_v[256];
    char *n = ended(name, room, sizeof room), *v = ended(value, room_v, sizeof room_v);
    bx_lock(&bx_env_lock);
    int r = setenv(n, v, (int)replace);
    bx_unlock(&bx_env_lock);
    done_with(n, room);
    done_with(v, room_v);
    return r == 0;
}

static int g_argc;
static char **g_argv;

void bx_os_set_args(int argc, char **argv) {
    g_argc = argc;
    g_argv = argv;
}

// The program's arguments, without the program's own name.
void *bx_os_args(void) {
    BxList *l = bx_list_new(1, 0);
    for (int i = 1; i < g_argc; i++) bx_list_push(l, bx_text_from(g_argv[i], (int64_t)strlen(g_argv[i])), LIST_REFS);
    return l;
}

// A line on standard error, for logs that shouldn't reach users.
void bx_http_log_err(BxStr *line) {
    fflush(stdout);
    fprintf(stderr, "%.*s\n", (int)line->len, line->data);
}

// `fn main() -> !` failed: the message on standard error, and the exit
// code for its kind of failure. exit() (not _exit) flushes open files.
void bx_main_failed(BxStr *msg, int64_t code) {
    fflush(stdout);
    fprintf(stderr, "error: %.*s\n", (int)msg->len, msg->data);
    exit((int)code);
}

extern int bx_in_test; // runtime.c
void bx_os_exit(int64_t code) {
    fflush(stdout);
    if (!code && bx_in_test) { // what comes after it never ran
        fprintf(stderr, "os.exit(0) ended this test before it was over\n");
        code = 1;
    }
    if (!code) code = atomic_load(&bx_out_lost);
    // The system keeps the last 8 bits: 256 would be 0, a success.
    else if (!(code & 255)) code = 1;
    flush_all();
    bx_io_restore();
    bx_cov_save();
    bx_cov_flush();
    _exit((int)code);
}

// ---------------------------------------------------------------- the system

// What the program runs on, for logs, metrics and traces (os.hostname,
// os.pid, os.system, os.arch, os.executable, os.usage).

#include <limits.h>
#include <sys/resource.h>
#include <sys/time.h>
#ifdef __APPLE__
#include <libproc.h>
#include <mach-o/dyld.h>
#include <mach/mach.h>
#endif

#ifndef BX_BINX_VERSION
#define BX_BINX_VERSION "unknown"
#endif

BxStr *bx_os_hostname(void) {
    char name[256];
    if (gethostname(name, sizeof name) != 0) return bx_str_from("", 0);
    name[sizeof name - 1] = 0;
    return bx_text_from(name, (int64_t)strlen(name));
}

int64_t bx_os_pid(void) { return (int64_t)getpid(); }

// The names Rust uses (std::env::consts): "macos", "linux".
BxStr *bx_os_system(void) {
#ifdef __APPLE__
    return bx_str_from("macos", 5);
#else
    return bx_str_from("linux", 5);
#endif
}

BxStr *bx_os_arch(void) {
#if defined(__aarch64__)
    return bx_str_from("aarch64", 7);
#else
    return bx_str_from("x86_64", 6);
#endif
}

BxStr *bx_os_binx_version(void) { return bx_str_from(BX_BINX_VERSION, (int64_t)strlen(BX_BINX_VERSION)); }

// The program's own file, as a full path ("" if the system won't say).
BxStr *bx_os_executable(void) {
    char path[PATH_MAX];
#ifdef __APPLE__
    uint32_t n = sizeof path;
    if (_NSGetExecutablePath(path, &n) != 0) return bx_str_from("", 0);
    char real[PATH_MAX];
    const char *p = realpath(path, real) ? real : path;
    return bx_text_from(p, (int64_t)strlen(p));
#else
    ssize_t n = readlink("/proc/self/exe", path, sizeof path - 1);
    if (n <= 0) return bx_str_from("", 0);
    return bx_text_from(path, (int64_t)n);
#endif
}

static int64_t usage_open_files(void) {
#ifdef __APPLE__
    int size = proc_pidinfo(getpid(), PROC_PIDLISTFDS, 0, NULL, 0);
    if (size <= 0) return -1;
    struct proc_fdinfo *fds = malloc((size_t)size);
    if (!fds) return -1;
    int got = proc_pidinfo(getpid(), PROC_PIDLISTFDS, 0, fds, size);
    free(fds);
    return got < 0 ? -1 : got / (int)sizeof(struct proc_fdinfo);
#else
    DIR *d = opendir("/proc/self/fd");
    if (!d) return -1;
    int64_t n = 0;
    struct dirent *e;
    while ((e = readdir(d)))
        if (e->d_name[0] != '.') n++;
    closedir(d);
    return n - 1; // the folder being read is one of them
#endif
}

static void usage_memory(int64_t *resident, int64_t *virt) {
    *resident = -1;
    *virt = -1;
#ifdef __APPLE__
    struct mach_task_basic_info info;
    mach_msg_type_number_t n = MACH_TASK_BASIC_INFO_COUNT;
    if (task_info(mach_task_self(), MACH_TASK_BASIC_INFO, (task_info_t)&info, &n) == KERN_SUCCESS) {
        *resident = (int64_t)info.resident_size;
        *virt = (int64_t)info.virtual_size;
    }
#else
    FILE *f = fopen("/proc/self/statm", "r");
    if (!f) return;
    long size = 0, rss = 0;
    if (fscanf(f, "%ld %ld", &size, &rss) == 2) {
        long page = sysconf(_SC_PAGESIZE);
        *virt = (int64_t)size * page;
        *resident = (int64_t)rss * page;
    }
    fclose(f);
#endif
}

// When the program started, in ms since 1970 (taken at the first call:
// the runtime starts before main, and this is close enough for metrics).
static int64_t usage_started_ms(void) {
#ifdef __APPLE__
    struct proc_bsdinfo info;
    if (proc_pidinfo(getpid(), PROC_PIDTBSDINFO, 0, &info, sizeof info) == (int)sizeof info)
        return (int64_t)info.pbi_start_tvsec * 1000 + (int64_t)info.pbi_start_tvusec / 1000;
    return -1;
#else
    // Field 22 of /proc/self/stat: clock ticks after boot; boot time from
    // /proc/stat's btime.
    FILE *f = fopen("/proc/self/stat", "r");
    if (!f) return -1;
    char buf[1024];
    size_t n = fread(buf, 1, sizeof buf - 1, f);
    fclose(f);
    buf[n] = 0;
    char *p = strrchr(buf, ')');
    if (!p) return -1;
    unsigned long long ticks = 0;
    int field = 2;
    for (p++; *p && field < 22; p++)
        if (*p == ' ') field++;
    if (field != 22 || sscanf(p, "%llu", &ticks) != 1) return -1;
    f = fopen("/proc/stat", "r");
    if (!f) return -1;
    long long btime = -1;
    char line[256];
    while (fgets(line, sizeof line, f))
        if (sscanf(line, "btime %lld", &btime) == 1) break;
    fclose(f);
    long hz = sysconf(_SC_CLK_TCK);
    if (btime < 0 || hz <= 0) return -1;
    return btime * 1000 + (int64_t)(ticks * 1000 / (unsigned long long)hz);
#endif
}

// os.usage(): CPU time (user, system, in ns), memory (resident, virtual),
// open files and their limit, and the start time. -1 for what the system
// won't say (a sandbox can hide /proc). The order matches `Usage` in
// std/os.bx.
void *bx_os_usage(void) {
    struct rusage ru;
    int64_t user = -1, sys = -1;
    if (getrusage(RUSAGE_SELF, &ru) == 0) {
        user = (int64_t)ru.ru_utime.tv_sec * 1000000000 + (int64_t)ru.ru_utime.tv_usec * 1000;
        sys = (int64_t)ru.ru_stime.tv_sec * 1000000000 + (int64_t)ru.ru_stime.tv_usec * 1000;
    }
    int64_t resident, virt;
    usage_memory(&resident, &virt);
    struct rlimit rl;
    int64_t max_files = -1;
    if (getrlimit(RLIMIT_NOFILE, &rl) == 0)
        max_files = rl.rlim_cur == RLIM_INFINITY ? INT64_MAX : (int64_t)rl.rlim_cur;
    int64_t v[] = {user, sys, resident, virt, usage_open_files(), max_files, usage_started_ms()};
    int64_t n = (int64_t)(sizeof v / sizeof v[0]);
    BxList *l = bx_list_new(LIST_VALS, n);
    memcpy(l->items, v, sizeof v);
    return l;
}
