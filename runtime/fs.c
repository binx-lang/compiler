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
#include <pthread.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>
#include <unistd.h>

// ---------------------------------------------------------------- errors

int bx_sandbox_on(void);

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
    bx_err_put(p, bx_str_from(msg, n));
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
    return 1;
}

// ---------------------------------------------------------------- gzip

// CRC-32 (the gzip checksum): the processor's own instruction when there
// is one (64-bit ARM), else a table, 8 bytes at a time.
#if defined(__ARM_FEATURE_CRC32)
#include <arm_acle.h>
static uint32_t crc32_update(uint32_t c, const unsigned char *p, size_t n) {
    while (n >= 8) {
        uint64_t v;
        memcpy(&v, p, 8);
        c = __crc32d(c, v);
        p += 8;
        n -= 8;
    }
    while (n--) c = __crc32b(c, *p++);
    return c;
}
static void crc_init(void) {}
#else
static uint32_t crc_table[8][256];

static void crc_init(void) {
    for (uint32_t i = 0; i < 256; i++) {
        uint32_t c = i;
        for (int k = 0; k < 8; k++) c = c & 1 ? 0xedb88320u ^ (c >> 1) : c >> 1;
        crc_table[0][i] = c;
    }
    for (int t = 1; t < 8; t++)
        for (int i = 0; i < 256; i++) crc_table[t][i] = (crc_table[t - 1][i] >> 8) ^ crc_table[0][crc_table[t - 1][i] & 0xff];
}

static uint32_t crc32_update(uint32_t c, const unsigned char *p, size_t n) {
    while (n >= 8) {
        uint32_t a = c ^ (uint32_t)(p[0] | p[1] << 8 | p[2] << 16 | (uint32_t)p[3] << 24);
        c = crc_table[7][a & 0xff] ^ crc_table[6][a >> 8 & 0xff] ^ crc_table[5][a >> 16 & 0xff] ^ crc_table[4][a >> 24] ^
            crc_table[3][p[4]] ^ crc_table[2][p[5]] ^ crc_table[1][p[6]] ^ crc_table[0][p[7]];
        p += 8;
        n -= 8;
    }
    while (n--) c = crc_table[0][(c ^ *p++) & 0xff] ^ (c >> 8);
    return c;
}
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

static int huff_build(Huff *h, const uint8_t *len, int n) {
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
        if (huff_build(&z->lit, lens, 288)) return -1;
        for (s = 0; s < 30; s++) lens[s] = 5;
        return huff_build(&z->dist, lens, 30);
    }
    int nlen = (int)gz_bits(z, 5) + 257, ndist = (int)gz_bits(z, 5) + 1, ncode = (int)gz_bits(z, 4) + 4;
    if (nlen > 286 || ndist > 30) return -1;
    static const uint8_t ORDER[19] = {16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15};
    uint8_t cl[19] = {0};
    for (int i = 0; i < ncode; i++) cl[ORDER[i]] = (uint8_t)gz_bits(z, 3);
    Huff lc;
    if (huff_build(&lc, cl, 19)) return -1;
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
    if (huff_build(&z->lit, lens, nlen)) return -1;
    return huff_build(&z->dist, lens + nlen, ndist);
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
    for (int i = 0; i < 6; i++) hdr_byte(z); // time, extra flags, OS
    if (flags & 4) {
        int xlen = hdr_byte(z);
        xlen |= hdr_byte(z) << 8;
        while (xlen-- > 0) hdr_byte(z);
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
                z->bad = "a compressed block is corrupt";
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
            z->bad = "a compressed block is corrupt";
            break;
        }
        int len = LEN_BASE[sym] + (int)gz_bits(z, LEN_EXTRA[sym]);
        int d = huff_decode(z, &z->dist);
        if (d < 0 || d >= 30) {
            z->bad = "a compressed block is corrupt";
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
            if (z->last) {
                z->state = GZ_TRAILER;
                break;
            }
            z->last = (int)gz_bits(z, 1);
            int type = (int)gz_bits(z, 2);
            if (type == 0) {
                gz_align(z);
                uint32_t len = gz_bits(z, 16), nlen = gz_bits(z, 16);
                if ((len ^ 0xffff) != nlen) {
                    z->bad = "a stored block is corrupt";
                    break;
                }
                z->stored_left = len;
                z->state = GZ_STORED;
            } else if (type == 1 || type == 2) {
                if (gz_tables(z, type == 2)) {
                    z->bad = "a compressed block is corrupt";
                    break;
                }
                z->copy_len = 0;
                z->state = GZ_HUFF;
            } else {
                z->bad = "a block has an invalid type";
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
        if (z->opos > start) {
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

// The compressor: LZ77 over a 32 KB window (hash chains, lazy matching),
// then each block of up to 16K symbols as whichever is smallest of stored,
// fixed Huffman or its own Huffman codes (RFC 1951), in a gzip member
// (RFC 1952). Levels 1 to 9 search longer chains, as zlib's do; 0 stores.

typedef struct {
    unsigned char *p;
    size_t len, cap;
    uint64_t bits;
    int nbits;
} BitOut;

static void out_grow(BitOut *o, size_t more) {
    if (o->len + more <= o->cap) return;
    while (o->len + more > o->cap) o->cap = o->cap ? o->cap * 2 : 1024;
    o->p = realloc(o->p, o->cap);
    if (!o->p) bx_fatal("out of memory");
}

static void put_bits(BitOut *o, uint32_t v, int n) {
    o->bits |= (uint64_t)v << o->nbits;
    o->nbits += n;
    while (o->nbits >= 8) {
        out_grow(o, 1);
        o->p[o->len++] = (unsigned char)o->bits;
        o->bits >>= 8;
        o->nbits -= 8;
    }
}

static void put_align(BitOut *o) {
    if (o->nbits > 0) put_bits(o, 0, 8 - o->nbits);
}

static void put_bytes(BitOut *o, const void *p, size_t n) {
    out_grow(o, n);
    memcpy(o->p + o->len, p, n);
    o->len += n;
}

static uint32_t reverse_bits(uint32_t code, int len) {
    uint32_t r = 0;
    for (int i = 0; i < len; i++) {
        r = (r << 1) | (code & 1);
        code >>= 1;
    }
    return r;
}

// Canonical codes from lengths, bit-reversed as deflate writes them.
static void codes_of(const uint8_t *len, int n, uint16_t *code) {
    int count[16] = {0}, next[16] = {0};
    for (int i = 0; i < n; i++) count[len[i]]++;
    count[0] = 0;
    int c = 0;
    for (int b = 1; b < 16; b++) {
        c = (c + count[b - 1]) << 1;
        next[b] = c;
    }
    for (int i = 0; i < n; i++)
        if (len[i]) code[i] = (uint16_t)reverse_bits((uint32_t)next[len[i]]++, len[i]);
}

/*
  Huffman code lengths for `freq`, none longer than `limit`: a Huffman tree
  built from the two lightest nodes again and again, then, if it is too
  deep, the lengths rebalanced (as miniz does: move leaves up until the
  Kraft sum fits), longest codes for the rarest symbols.
*/
static void lengths_of(const uint32_t *freq, int n, int limit, uint8_t *len) {
    int sym[320], cnt = 0;
    for (int i = 0; i < n; i++) {
        len[i] = 0;
        if (freq[i]) sym[cnt++] = i;
    }
    if (cnt == 0) return;
    if (cnt == 1) {
        len[sym[0]] = 1;
        return;
    }
    // Sort the used symbols by frequency (insertion sort: at most 288).
    for (int i = 1; i < cnt; i++) {
        int s = sym[i], j = i - 1;
        while (j >= 0 && freq[sym[j]] > freq[s]) {
            sym[j + 1] = sym[j];
            j--;
        }
        sym[j + 1] = s;
    }
    // Two queues (leaves, then internal nodes, both in increasing weight):
    // the classic linear Huffman construction.
    uint64_t w[640];
    int parent[640];
    for (int i = 0; i < cnt; i++) w[i] = freq[sym[i]];
    int leaf = 0, inner = cnt, made = cnt;
    for (int k = 0; k < cnt - 1; k++) {
        int pick[2];
        for (int t = 0; t < 2; t++) {
            if (leaf < cnt && (inner >= made || w[leaf] <= w[inner])) pick[t] = leaf++;
            else pick[t] = inner++;
        }
        w[made] = w[pick[0]] + w[pick[1]];
        parent[pick[0]] = parent[pick[1]] = made;
        made++;
    }
    // Depths, from the root down (parents always come after children).
    int depth[640];
    depth[made - 1] = 0;
    for (int i = made - 2; i >= 0; i--) depth[i] = depth[parent[i]] + 1;
    int count[64] = {0};
    for (int i = 0; i < cnt; i++) count[depth[i] < 63 ? depth[i] : 63]++;
    // Too deep: fold everything past `limit` into `limit`, then fix the
    // Kraft sum by lengthening a shorter code for each excess leaf.
    for (int b = limit + 1; b < 64; b++) {
        count[limit] += count[b];
        count[b] = 0;
    }
    uint64_t total = 0;
    for (int b = limit; b > 0; b--) total += (uint64_t)count[b] << (limit - b);
    while (total != (1ull << limit)) {
        count[limit]--;
        for (int b = limit - 1; b > 0; b--) {
            if (count[b]) {
                count[b]--;
                count[b + 1] += 2;
                break;
            }
        }
        total--;
    }
    // The rarest symbols (first in `sym`) get the longest codes.
    int i = 0;
    for (int b = limit; b > 0; b--)
        for (int k = 0; k < count[b]; k++) len[sym[i++]] = (uint8_t)b;
}

enum { WBITS = 15, WSIZE = 1 << WBITS, WMASK = WSIZE - 1, HBITS = 15, HSIZE = 1 << HBITS, MAXBLOCK = 16384 };

// One symbol: a literal byte (dist 0) or a match.
typedef struct {
    uint16_t len_or_lit;
    uint16_t dist;
} Sym;

static int len_code(int len, int *extra, int *bits) {
    int c = 28;
    while (LEN_BASE[c] > len) c--;
    *extra = len - LEN_BASE[c];
    *bits = LEN_EXTRA[c];
    return 257 + c;
}

static int dist_code(int dist, int *extra, int *bits) {
    int c = 29;
    while (DIST_BASE[c] > dist) c--;
    *extra = dist - DIST_BASE[c];
    *bits = DIST_EXTRA[c];
    return c;
}

static void write_syms(BitOut *o, const Sym *syms, int n, const uint16_t *lc, const uint8_t *ll, const uint16_t *dc,
                       const uint8_t *dl) {
    for (int i = 0; i < n; i++) {
        if (!syms[i].dist) {
            put_bits(o, lc[syms[i].len_or_lit], ll[syms[i].len_or_lit]);
            continue;
        }
        int e, b;
        int c = len_code(syms[i].len_or_lit, &e, &b);
        put_bits(o, lc[c], ll[c]);
        if (b) put_bits(o, (uint32_t)e, b);
        c = dist_code(syms[i].dist, &e, &b);
        put_bits(o, dc[c], dl[c]);
        if (b) put_bits(o, (uint32_t)e, b);
    }
    put_bits(o, lc[256], ll[256]);
}

static const uint8_t CL_ORDER[19] = {16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15};

// One block: the symbols `syms`, which came from src[start..end).
static void write_block(BitOut *o, const Sym *syms, int n, const unsigned char *src, size_t start, size_t end,
                        int last, int store) {
    uint32_t lf[288] = {0}, df[30] = {0};
    uint64_t extra_bits = 0;
    for (int i = 0; i < n; i++) {
        if (!syms[i].dist) {
            lf[syms[i].len_or_lit]++;
            continue;
        }
        int e, b;
        lf[len_code(syms[i].len_or_lit, &e, &b)]++;
        extra_bits += (uint64_t)b;
        df[dist_code(syms[i].dist, &e, &b)]++;
        extra_bits += (uint64_t)b;
    }
    lf[256] = 1;

    // Its own codes.
    uint8_t ll[288], dl[30];
    lengths_of(lf, 286, 15, ll);
    lengths_of(df, 30, 15, dl);
    int nlit = 286, ndist = 30;
    while (nlit > 257 && !ll[nlit - 1]) nlit--;
    while (ndist > 1 && !dl[ndist - 1]) ndist--;
    // A block with no match still needs one distance code (any length).
    int any_dist = 0;
    for (int i = 0; i < 30; i++) any_dist |= dl[i];
    if (!any_dist) dl[0] = 1;
    // The code lengths, run-length coded (16 repeat, 17/18 zeros).
    uint8_t all[316];
    int nall = 0;
    for (int i = 0; i < nlit; i++) all[nall++] = ll[i];
    for (int i = 0; i < ndist; i++) all[nall++] = dl[i];
    uint8_t rle[316], rle_extra[316];
    int nrle = 0;
    uint32_t cf[19] = {0};
    for (int i = 0; i < nall;) {
        int v = all[i], run = 1;
        while (i + run < nall && all[i + run] == v) run++;
        if (v == 0 && run >= 3) {
            int r = run > 138 ? 138 : run;
            rle[nrle] = r >= 11 ? 18 : 17;
            rle_extra[nrle] = (uint8_t)(r >= 11 ? r - 11 : r - 3);
            cf[rle[nrle++]]++;
            i += r;
        } else if (v != 0 && run >= 4) {
            rle[nrle] = (uint8_t)v;
            rle_extra[nrle] = 0;
            cf[v]++;
            nrle++;
            int r = run - 1 > 6 ? 6 : run - 1;
            rle[nrle] = 16;
            rle_extra[nrle] = (uint8_t)(r - 3);
            cf[16]++;
            nrle++;
            i += 1 + r;
        } else {
            rle[nrle] = (uint8_t)v;
            rle_extra[nrle] = 0;
            cf[v]++;
            nrle++;
            i++;
        }
    }
    uint8_t cl[19];
    lengths_of(cf, 19, 7, cl);
    int ncl = 19;
    while (ncl > 4 && !cl[CL_ORDER[ncl - 1]]) ncl--;

    uint64_t dyn = 3 + 14 + (uint64_t)ncl * 3 + extra_bits;
    for (int i = 0; i < nrle; i++) dyn += cl[rle[i]] + (rle[i] == 16 ? 2 : rle[i] == 17 ? 3 : rle[i] == 18 ? 7 : 0);
    uint64_t fixed = 3 + extra_bits;
    for (int i = 0; i < 288; i++) fixed += (uint64_t)lf[i] * (i < 144 ? 8 : i < 256 ? 9 : i < 280 ? 7 : 8);
    for (int i = 0; i < 30; i++) {
        dyn += (uint64_t)df[i] * dl[i];
        fixed += (uint64_t)df[i] * 5;
    }
    for (int i = 0; i < 286; i++) dyn += (uint64_t)lf[i] * ll[i];
    size_t raw = end - start;
    uint64_t stored = (uint64_t)(raw / 65535 + 1) * 40 + raw * 8 + 7;

    if (store || (stored <= dyn && stored <= fixed)) {
        // Stored, in pieces of at most 65535 bytes.
        size_t pos = start;
        do {
            size_t take = end - pos > 65535 ? 65535 : end - pos;
            int fin = last && pos + take == end;
            put_bits(o, (uint32_t)fin, 1);
            put_bits(o, 0, 2);
            put_align(o);
            unsigned char hdr[4] = {(unsigned char)take, (unsigned char)(take >> 8), (unsigned char)~take,
                                    (unsigned char)(~take >> 8)};
            put_bytes(o, hdr, 4);
            put_bytes(o, src + pos, take);
            pos += take;
        } while (pos < end);
        return;
    }
    uint16_t lc[288] = {0}, dc[30] = {0};
    if (fixed <= dyn) {
        uint8_t fl[288], fd[30];
        for (int i = 0; i < 288; i++) fl[i] = i < 144 ? 8 : i < 256 ? 9 : i < 280 ? 7 : 8;
        for (int i = 0; i < 30; i++) fd[i] = 5;
        codes_of(fl, 288, lc);
        codes_of(fd, 30, dc);
        put_bits(o, (uint32_t)last, 1);
        put_bits(o, 1, 2);
        write_syms(o, syms, n, lc, fl, dc, fd);
        return;
    }
    uint16_t cc[19] = {0};
    codes_of(ll, 286, lc);
    codes_of(dl, 30, dc);
    codes_of(cl, 19, cc);
    put_bits(o, (uint32_t)last, 1);
    put_bits(o, 2, 2);
    put_bits(o, (uint32_t)(nlit - 257), 5);
    put_bits(o, (uint32_t)(ndist - 1), 5);
    put_bits(o, (uint32_t)(ncl - 4), 4);
    for (int i = 0; i < ncl; i++) put_bits(o, cl[CL_ORDER[i]], 3);
    for (int i = 0; i < nrle; i++) {
        put_bits(o, cc[rle[i]], cl[rle[i]]);
        if (rle[i] == 16) put_bits(o, rle_extra[i], 2);
        else if (rle[i] == 17) put_bits(o, rle_extra[i], 3);
        else if (rle[i] == 18) put_bits(o, rle_extra[i], 7);
    }
    write_syms(o, syms, n, lc, ll, dc, dl);
}

static inline uint32_t hash3(const unsigned char *p) {
    uint32_t v = (uint32_t)p[0] | (uint32_t)p[1] << 8 | (uint32_t)p[2] << 16;
    return (v * 2654435761u) >> (32 - HBITS);
}

// The longest match for src[pos..] among earlier positions on its chain.
static int longest(const unsigned char *src, size_t n, size_t pos, const int32_t *head, const int32_t *prev, int chain,
                   int *dist) {
    int best = 0;
    int32_t cand = head[hash3(src + pos)];
    size_t max = n - pos > 258 ? 258 : n - pos;
    while (cand >= 0 && chain-- > 0) {
        size_t d = pos - (size_t)cand;
        if (d > WSIZE - 1) break;
        const unsigned char *a = src + cand, *b = src + pos;
        if (a[best] == b[best] && a[0] == b[0]) {
            size_t l = 0;
            while (l < max && a[l] == b[l]) l++;
            if ((int)l > best) {
                best = (int)l;
                *dist = (int)d;
                if (l == max) break;
            }
        }
        cand = prev[cand & WMASK];
    }
    return best >= 3 ? best : 0;
}

static void insert(const unsigned char *src, size_t pos, int32_t *head, int32_t *prev) {
    uint32_t h = hash3(src + pos);
    prev[pos & WMASK] = head[h];
    head[h] = (int32_t)pos;
}

// gzip.compress: `data` as one gzip member, at `level` (0 to 9).
BxStr *bx_gzip_compress(const BxStr *data, int64_t level) {
    pthread_once(&crc_once, crc_init);
    if (level < 0) level = 0;
    if (level > 9) level = 9;
    // zlib's settings: how long a chain is searched, and below which match
    // length the next byte is tried for a longer one (lazy matching).
    static const int CHAIN[10] = {0, 4, 8, 32, 16, 32, 128, 256, 1024, 4096};
    static const int LAZY[10] = {0, 0, 0, 0, 4, 16, 16, 32, 128, 258};
    const unsigned char *src = (const unsigned char *)data->data;
    size_t n = (size_t)data->len;
    BitOut o = {0};
    // The member's header: no name, no time (the same input always gives
    // the same bytes), and the system "unknown".
    unsigned char hdr[10] = {0x1f, 0x8b, 8, 0, 0, 0, 0, 0, (unsigned char)(level == 9 ? 2 : level == 1 ? 4 : 0), 255};
    put_bytes(&o, hdr, 10);

    Sym *syms = malloc(sizeof(Sym) * MAXBLOCK);
    int32_t *head = malloc(sizeof(int32_t) * HSIZE), *prev = malloc(sizeof(int32_t) * WSIZE);
    if (!syms || !head || !prev) bx_fatal("out of memory");
    for (int i = 0; i < HSIZE; i++) head[i] = -1;
    int chain = CHAIN[level], lazy = LAZY[level];

    size_t pos = 0, block_start = 0;
    int nsym = 0;
    if (n == 0) {
        // An empty block, fixed codes: just the end of block.
        put_bits(&o, 1, 1);
        put_bits(&o, 1, 2);
        put_bits(&o, 0, 7);
    }
    while (pos < n) {
        int dist = 0, len = 0;
        if (chain && pos + 3 <= n) {
            len = longest(src, n, pos, head, prev, chain, &dist);
            // Lazy matching: a longer match one byte later wins.
            if (len && len < lazy && pos + 4 <= n) {
                insert(src, pos, head, prev);
                int d2 = 0;
                int l2 = longest(src, n, pos + 1, head, prev, chain, &d2);
                if (l2 > len) {
                    syms[nsym++] = (Sym){src[pos], 0};
                    pos++;
                    len = l2;
                    dist = d2;
                } else {
                    // `pos` is already in the chains.
                    syms[nsym++] = (Sym){(uint16_t)len, (uint16_t)dist};
                    for (size_t k = pos + 1; k < pos + (size_t)len && k + 3 <= n; k++) insert(src, k, head, prev);
                    pos += (size_t)len;
                    goto flushed;
                }
            }
        }
        if (len) {
            syms[nsym++] = (Sym){(uint16_t)len, (uint16_t)dist};
            for (size_t k = pos; k < pos + (size_t)len && k + 3 <= n; k++) insert(src, k, head, prev);
            pos += (size_t)len;
        } else {
            syms[nsym++] = (Sym){src[pos], 0};
            if (chain && pos + 3 <= n) insert(src, pos, head, prev);
            pos++;
        }
    flushed:
        if (nsym >= MAXBLOCK - 2 || pos >= n) {
            write_block(&o, syms, nsym, src, block_start, pos, pos >= n, level == 0);
            nsym = 0;
            block_start = pos;
        }
    }
    put_align(&o);
    uint32_t crc = ~crc32_update(~0u, src, n);
    unsigned char tail[8] = {(unsigned char)crc, (unsigned char)(crc >> 8), (unsigned char)(crc >> 16),
                             (unsigned char)(crc >> 24), (unsigned char)n, (unsigned char)(n >> 8),
                             (unsigned char)(n >> 16), (unsigned char)(n >> 24)};
    put_bytes(&o, tail, 8);
    free(syms);
    free(head);
    free(prev);
    BxStr *s = bx_str_from((const char *)o.p, (int64_t)o.len);
    free(o.p);
    return s;
}

// ---------------------------------------------------------------- files

typedef struct {
    int fd;
    int writing;
    Gz *gz;
    unsigned char *buf;
    size_t pos, len, cap;
    int eof;
    // The last block `read_block` returned, kept (one reference) so the
    // next call can refill it in place when the program has let go of it:
    // no new allocation and no extra copy, as with C's reused buffer.
    // Only the process that read it touches it (reference counts aren't
    // atomic).
    BxStr *block;
    size_t block_cap;
    uint64_t block_owner; // serial of the process the block was read for
    // The process that last used it: if that process crashes or is
    // stopped, the file is flushed and closed (bx_fs_close_owned).
    uint64_t owner; // serial of the process that used it last
    char path[1024];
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
// is given locked: `file_done` it.
static File *file_of(int64_t h, int writing) {
    int64_t fd = bx_fd_of(h);
    if (fd >= 0 && fd < MAX_FILES) {
        bx_lock(&file_locks[fd]);
        File *f = files[fd];
        if (f && f->writing == writing && bx_fd_of(h) == fd) { // still the same file, now that it's locked
            f->owner = proc_now();
            return f;
        }
        bx_unlock(&file_locks[fd]);
    }
    set_err_text("the file is closed", 18);
    return NULL;
}

static void file_done(File *f) { bx_unlock(&file_locks[f->fd]); }

static ssize_t fill_raw(File *f, unsigned char *dst, size_t cap) {
    if (f->gz) return gz_read(f->gz, dst, cap);
    ssize_t n;
    do n = read(f->fd, dst, cap);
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

static void file_free(File *f) {
    // Another process may still be reading the last block: only its own
    // process lets go of it (else it stays allocated, one block at most).
    if (f->block && f->block_owner == proc_now()) bx_release(f->block);
    free(f->gz);
    free(f->buf);
    free(f);
}

static int flush(File *f);

// Process `p` crashed or was stopped: flush and close the files it used
// last, so what it wrote isn't lost and no file stays open.
static void close_owned(uint64_t p) {
    int64_t hi = atomic_load(&files_hi);
    for (int64_t fd = 0; fd <= hi; fd++) {
        if (!__atomic_load_n(&files[fd], __ATOMIC_RELAXED)) continue;
        bx_lock(&file_locks[fd]);
        File *f = files[fd];
        if (f && f->owner == p) {
            if (f->writing) flush(f);
            __atomic_store_n(&files[fd], NULL, __ATOMIC_RELAXED);
            bx_fd_retire(fd);
            close(f->fd);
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
        if (files[fd] && files[fd]->writing) flush(files[fd]);
        bx_unlock(&file_locks[fd]);
    }
}
static pthread_once_t flush_once = PTHREAD_ONCE_INIT;
static void flush_at_exit(void) { atexit(flush_all); }
static void cleanup_on(void) { bx_fs_cleanup = close_owned; }
static pthread_once_t cleanup_once = PTHREAD_ONCE_INIT;

static int write_all(int fd, const char *p, size_t n) {
    while (n) {
        ssize_t w = write(fd, p, n);
        if (w < 0) {
            if (errno == EINTR) continue;
            return -1;
        }
        p += w;
        n -= (size_t)w;
    }
    return 0;
}

// Opens `path`: mode 0 to read, 1 to create (or empty) and write, 2 to
// append. The file's number, or -1.
int64_t bx_fs_open(const BxStr *path, int64_t mode) {
    clear_err();
    char p[1024];
    const char *what = mode == 0 ? "open" : "create";
    if (!cpath(path, p, sizeof p, what)) return -1;
    int flags = mode == 0 ? O_RDONLY : mode == 1 ? O_WRONLY | O_CREAT | O_TRUNC : O_WRONLY | O_CREAT | O_APPEND;
    int fd = open(p, flags | O_CLOEXEC, 0644);
    if (fd < 0) {
        set_errno(what, p, errno);
        return -1;
    }
    struct stat st;
    if (fstat(fd, &st) == 0 && S_ISDIR(st.st_mode)) {
        close(fd);
        set_errno(what, p, EISDIR);
        return -1;
    }
    if (fd >= MAX_FILES) {
        close(fd);
        set_errno(what, p, EMFILE);
        return -1;
    }
    File *f = calloc(1, sizeof(File));
    if (!f) bx_fatal("out of memory");
    f->fd = fd;
    f->writing = mode != 0;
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
            close(fd);
            file_free(f);
            return -1;
        }
        if (n >= 2 && f->buf[0] == 0x1f && f->buf[1] == 0x8b) {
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
    return bx_fd_handle(fd);
}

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
            return bx_str_from((char *)f->buf + start, (int64_t)(end - start));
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
            return bx_str_from((char *)f->buf + start, (int64_t)(end - start));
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
    size_t n = f->len - f->pos;
    if ((size_t)max < n) n = (size_t)max;
    BxStr *s = bx_str_from((char *)f->buf + f->pos, (int64_t)n);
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
    if (f->len && write_all(f->fd, (char *)f->buf, f->len) < 0) {
        set_errno("write to", f->path, errno);
        return -1;
    }
    f->len = 0;
    return 0;
}

static int64_t write_to(File *f, const BxStr *data) {
    if (f->len + (size_t)data->len > f->cap) {
        if (flush(f) < 0) return 0;
        if ((size_t)data->len >= f->cap) {
            if (write_all(f->fd, data->data, (size_t)data->len) < 0) {
                set_errno("write to", f->path, errno);
                return 0;
            }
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
    if (close(f->fd) < 0 && ok) {
        set_errno("close", f->path, errno);
        ok = 0;
    }
    file_free(f);
    bx_unlock(&file_locks[fd]);
    return ok;
}

// The whole file (decompressed if it is gzip). NULL on an error.
BxStr *bx_fs_read(const BxStr *path) {
    int64_t fd = bx_fd_take(bx_fs_open(path, 0));
    if (fd < 0) return NULL;
    File *f = files[fd];
    int r;
    while ((r = fill(f)) > 0) {}
    BxStr *s = r < 0 ? NULL : bx_str_from((char *)f->buf + f->pos, (int64_t)(f->len - f->pos));
    files[fd] = NULL;
    close(f->fd);
    file_free(f);
    return s;
}

// fs.write_bytes(path, b) and file.write_bytes(b): Bytes are Strings inside.
int64_t bx_fs_write(const BxStr *path, const BxStr *data, int64_t append);
int64_t bx_fs_write_to(int64_t fd, const BxStr *data);
int64_t bx_fs_write_bytes(const BxStr *path, const BxStr *data) { return bx_fs_write(path, data, 0); }
int64_t bx_fs_write_bytes_to(int64_t fd, const BxStr *data) { return bx_fs_write_to(fd, data); }

// fs.read_bytes(path): the whole file as Bytes (gzip decompressed, as fs.read).
BxStr *bx_fs_read_bytes_all(const BxStr *path) { return bx_fs_read(path); }

// file.read_bytes(max): exactly `max` bytes, fewer only at the end of the
// file; NULL at the end (no error) or on an error.
static BxStr *read_bytes(File *f, int64_t max) {
    if (max <= 0) {
        set_err_text("the number of bytes must be at least 1", 38);
        return NULL;
    }
    size_t want = (size_t)max;
    uint64_t me = proc_now();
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
    int fd = open(p, O_WRONLY | O_CREAT | O_CLOEXEC | (append ? O_APPEND : O_TRUNC), 0644);
    if (fd < 0) {
        set_errno("write", p, errno);
        return 0;
    }
    int ok = write_all(fd, data->data, (size_t)data->len) == 0;
    if (!ok) set_errno("write", p, errno);
    if (close(fd) < 0 && ok) {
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
    return stat(p, &st) == 0;
}

int64_t bx_fs_is_dir(const BxStr *path) {
    char p[1024];
    struct stat st;
    if (path->len == 0 || (size_t)path->len >= sizeof p || memchr(path->data, 0, (size_t)path->len)) return 0;
    memcpy(p, path->data, (size_t)path->len);
    p[path->len] = 0;
    return stat(p, &st) == 0 && S_ISDIR(st.st_mode);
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
        set_errno("rename", a, errno);
        return 0;
    }
    return 1;
}

// Removes `p` and, if it is a folder, everything in it. Symbolic links are
// removed, never followed, so nothing outside the folder is touched.
static int remove_tree(char *p, size_t len, size_t cap) {
    struct stat st;
    if (lstat(p, &st) < 0) return errno == ENOENT ? 0 : -1;
    if (!S_ISDIR(st.st_mode)) return unlink(p) < 0 && errno != ENOENT ? -1 : 0;
    DIR *d = opendir(p);
    if (!d) return -1;
    struct dirent *e;
    int r = 0;
    while (r == 0 && (e = readdir(d))) {
        if (!strcmp(e->d_name, ".") || !strcmp(e->d_name, "..")) continue;
        size_t n = strlen(e->d_name);
        if (len + 1 + n >= cap) {
            errno = ENAMETOOLONG;
            r = -1;
            break;
        }
        p[len] = '/';
        memcpy(p + len + 1, e->d_name, n + 1);
        r = remove_tree(p, len + 1 + n, cap);
        p[len] = 0;
    }
    int saved = errno;
    closedir(d);
    if (r < 0) {
        errno = saved;
        return -1;
    }
    return rmdir(p) < 0 && errno != ENOENT ? -1 : 0;
}

// A file or a folder with everything in it (like `rm -rf`). Nothing there
// is not an error.
int64_t bx_fs_remove_all(const BxStr *path) {
    clear_err();
    char p[4096];
    if (!cpath(path, p, 1024, "remove")) return 0;
    size_t n = strlen(p);
    while (n > 1 && p[n - 1] == '/') p[--n] = 0;
    if (!strcmp(p, "/") || !strcmp(p, ".") || !strcmp(p, "..")) {
        set_err("remove", p, "refusing to remove this path");
        return 0;
    }
    if (remove_tree(p, n, sizeof p) < 0) {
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
        bx_list_push(l, bx_str_from(e->d_name, (int64_t)strlen(e->d_name)), LIST_REFS);
    }
    closedir(d);
    if (l->len > 1) qsort(l->items, (size_t)l->len, sizeof(void *), by_name);
    return l;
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

BxStr *bx_env_get(const BxStr *name) {
    char n[256];
    if (name->len == 0 || (size_t)name->len >= sizeof n || memchr(name->data, 0, (size_t)name->len)) return NULL;
    memcpy(n, name->data, (size_t)name->len);
    n[name->len] = 0;
    bx_lock(&bx_env_lock);
    const char *v = getenv(n);
    BxStr *value = v ? bx_str_from(v, (int64_t)strlen(v)) : NULL;
    bx_unlock(&bx_env_lock);
    return value;
}

// Sets a variable; `replace` 0 keeps a value that is already set.
int64_t bx_env_set(const BxStr *name, const BxStr *value, int64_t replace) {
    clear_err();
    char n[256];
    if (name->len == 0 || (size_t)name->len >= sizeof n || memchr(name->data, 0, (size_t)name->len) ||
        memchr(name->data, '=', (size_t)name->len)) {
        set_err_text("an environment variable's name can't be empty or contain `=`", 60);
        return 0;
    }
    if (memchr(value->data, 0, (size_t)value->len)) {
        set_err_text("an environment variable's value can't contain a zero byte", 58);
        return 0;
    }
    memcpy(n, name->data, (size_t)name->len);
    n[name->len] = 0;
    char *v = malloc((size_t)value->len + 1);
    if (!v) bx_fatal("out of memory");
    memcpy(v, value->data, (size_t)value->len);
    v[value->len] = 0;
    bx_lock(&bx_env_lock);
    int r = setenv(n, v, (int)replace);
    bx_unlock(&bx_env_lock);
    free(v);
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
    for (int i = 1; i < g_argc; i++) bx_list_push(l, bx_str_from(g_argv[i], (int64_t)strlen(g_argv[i])), LIST_REFS);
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

void bx_os_exit(int64_t code) {
    fflush(stdout);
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
    return bx_str_from(name, (int64_t)strlen(name));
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
    return bx_str_from(p, (int64_t)strlen(p));
#else
    ssize_t n = readlink("/proc/self/exe", path, sizeof path - 1);
    if (n <= 0) return bx_str_from("", 0);
    return bx_str_from(path, (int64_t)n);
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
