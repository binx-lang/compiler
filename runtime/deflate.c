// The compressor behind gzip.compress (std/gzip.bx): deflate, RFC 1951.
//
// Two steps, block by block. First the data becomes symbols, a byte or
// "copy LENGTH bytes from DISTANCE back" (LZ77 over a 32 KB window). Then
// the block is written the smallest of three ways: stored, with the fixed
// Huffman codes, or with codes of its own.
//
// Level 1 looks at one earlier place for each position, and hurries
// through data that doesn't repeat. Levels 2 to 9 follow chains of earlier
// places with the same four bytes, longer ones at higher levels, and from
// level 4 also try the next byte (or two) for a better copy (lazy
// matching). Level 0 stores.
//
// A copy isn't always worth it: where bytes are cheap (a photo's rows,
// filtered for PNG, take 3 bits a byte), a copy of 4 or 5 bytes from far
// away costs more than the bytes themselves. So every copy is weighed
// first, at the prices of the block before.
//
// What the tables say about earlier places is only a hint: every copy is
// checked byte by byte against the data before it's used, so nothing in
// them (a stale place, one that wrapped around after 4 GB) can produce
// wrong output.

#include "bx.h"

#include <pthread.h>
#include <stdlib.h>
#include <string.h>

// ---------------------------------------------------------------- bits out

typedef struct {
    unsigned char *p;
    size_t len, cap;
    uint64_t bits; // not written yet, the first one lowest
    unsigned nbits;
} BitOut;

// Room for `more` bytes, and the 8 that `flush_bits` always writes.
static void out_grow(BitOut *o, size_t more) {
    size_t need = o->len + more + 8;
    if (need <= o->cap) return;
    size_t cap = o->cap + o->cap / 2;
    o->cap = cap > need ? cap : need;
    o->p = realloc(o->p, o->cap);
    if (!o->p) bx_fatal("out of memory");
}

// The whole bytes among the waiting bits go out; at most 7 bits stay.
static inline void flush_bits(BitOut *o) {
    memcpy(o->p + o->len, &o->bits, 8); // (both processors are little-endian)
    unsigned bytes = o->nbits >> 3;
    o->len += bytes;
    o->bits >>= bytes * 8;
    o->nbits &= 7;
}

// `n` bits (56 at most between two flushes); the caller made the room.
static inline void put_bits(BitOut *o, uint64_t v, unsigned n) {
    o->bits |= v << o->nbits;
    o->nbits += n;
}

// `data` as stored blocks of at most 65,535 bytes.
static void put_stored(BitOut *o, const unsigned char *data, size_t n, int last) {
    out_grow(o, n + (n / 65535 + 1) * 5 + 1);
    do {
        size_t take = n > 65535 ? 65535 : n;
        put_bits(o, last && take == n, 3);
        o->nbits = (o->nbits + 7) & ~7u; // the rest of this byte is empty
        put_bits(o, take | (~take & 0xffff) << 16, 32);
        flush_bits(o);
        memcpy(o->p + o->len, data, take);
        o->len += take;
        data += take;
        n -= take;
    } while (n);
}

// ---------------------------------------------------------------- Huffman codes

static const uint16_t LEN_BASE[29] = {3,  4,  5,  6,  7,  8,  9,  10, 11,  13,  15,  17,  19,  23, 27,
                                      31, 35, 43, 51, 59, 67, 83, 99, 115, 131, 163, 195, 227, 258};
static const uint8_t LEN_EXTRA[29] = {0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0};
static const uint16_t DIST_BASE[30] = {1,   2,   3,   4,   5,   7,    9,    13,   17,   25,   33,   49,   65,    97,    129,
                                       193, 257, 385, 513, 769, 1025, 1537, 2049, 3073, 4097, 6145, 8193, 12289, 16385, 24577};
static const uint8_t DIST_EXTRA[30] = {0, 0, 0, 0, 1, 1, 2, 2,  3,  3,  4,  4,  5,  5,  6,
                                       6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12, 13, 13};

// The code each length has, and each distance: those up to 256 one by one,
// the others by their distance / 128 (all in one step have the same code).
static uint8_t len_sym[259], dist_sym[512];
static pthread_once_t syms_once = PTHREAD_ONCE_INIT;

static void syms_init(void) {
    for (int c = 0; c < 29; c++)
        for (int l = LEN_BASE[c]; l < LEN_BASE[c] + (1 << LEN_EXTRA[c]) && l <= 258; l++) len_sym[l] = (uint8_t)c;
    for (int c = 0; c < 30; c++)
        for (int d = DIST_BASE[c] - 1; d < DIST_BASE[c] - 1 + (1 << DIST_EXTRA[c]); d++)
            dist_sym[d < 256 ? d : 256 + (d >> 7)] = (uint8_t)c;
}

static inline unsigned dist_code(uint32_t dist) {
    uint32_t d = dist - 1;
    return dist_sym[d < 256 ? d : 256 + (d >> 7)];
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

// ---------------------------------------------------------------- blocks

enum { WSIZE = 1 << 15, WMASK = WSIZE - 1, HBITS = 15, HSIZE = 1 << HBITS, MAXBLOCK = 1 << 14 };

typedef struct {
    BitOut o;
    const unsigned char *src;
    size_t n;
    size_t start; // where the current block began
    int nsym;
    // A byte as itself, or a copy: distance << 16 | length.
    uint32_t syms[MAXBLOCK];
    // What each byte, length and distance code costs, in bits.
    uint8_t lit_cost[256], len_cost[29], dist_cost[30];
    unsigned shift; // 32 - the bits of a hash
    int most; // earlier places tried at most, going by the block before
    int dull; // the block before didn't get smaller at all
    // Where each hash of 4 bytes (and of 3) was last seen, and for each
    // position in the window the one before it with the same hash. The low
    // 32 bits of the positions: only differences are used.
    uint32_t head[HSIZE], head3[HSIZE], prev[WSIZE];
} Deflate;

static const uint8_t CL_ORDER[19] = {16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15};
static const uint8_t CL_EXTRA[19] = {[16] = 2, [17] = 3, [18] = 7};

// The symbols, with the codes given, and the end of the block.
static void write_syms(BitOut *o, const uint32_t *syms, int n, const uint16_t *lc, const uint8_t *ll, const uint16_t *dc,
                       const uint8_t *dl) {
    // Every length with its extra bits, as one code.
    uint32_t len_bits[259];
    uint8_t len_n[259];
    for (int l = 3; l <= 258; l++) {
        int c = len_sym[l];
        len_bits[l] = lc[257 + c] | (uint32_t)(l - LEN_BASE[c]) << ll[257 + c];
        len_n[l] = (uint8_t)(ll[257 + c] + LEN_EXTRA[c]);
    }
    BitOut b = *o; // a copy of its own, which can stay in registers
    for (int i = 0; i < n; i++) {
        uint32_t s = syms[i], dist = s >> 16;
        if (!dist) {
            put_bits(&b, lc[s], ll[s]);
        } else {
            uint32_t len = s & 0xffff;
            unsigned c = dist_code(dist);
            put_bits(&b, len_bits[len], len_n[len]);
            put_bits(&b, dc[c] | (uint64_t)(dist - DIST_BASE[c]) << dl[c], dl[c] + DIST_EXTRA[c]);
        }
        flush_bits(&b);
    }
    put_bits(&b, lc[256], ll[256]);
    flush_bits(&b);
    *o = b;
}

// The prices for the next block: this one's code lengths. What it didn't
// use is as dear as something rare.
static void set_costs(Deflate *z, const uint8_t *ll, const uint8_t *dl) {
    enum { RARE = 13 };
    for (int i = 0; i < 256; i++) z->lit_cost[i] = ll[i] ? ll[i] : RARE;
    for (int i = 0; i < 29; i++) z->len_cost[i] = (uint8_t)((ll[257 + i] ? ll[257 + i] : RARE) + LEN_EXTRA[i]);
    for (int i = 0; i < 30; i++) z->dist_cost[i] = (uint8_t)((dl[i] ? dl[i] : RARE) + DIST_EXTRA[i]);
}

// Those for the first block: its bytes by how often they come in the first
// 32 KB, copies at what they usually cost.
static void first_costs(Deflate *z) {
    uint32_t freq[256] = {0};
    uint8_t ll[288], dl[30];
    for (size_t i = z->start; i < z->n && i < z->start + WSIZE; i++) freq[z->src[i]]++;
    memset(ll, 7, sizeof ll);
    memset(dl, 5, sizeof dl);
    lengths_of(freq, 256, 15, ll);
    set_costs(z, ll, dl);
}

// The current block, which ends before src[end], goes out.
static void write_block(Deflate *z, size_t end, int last) {
    BitOut *o = &z->o;
    int n = z->nsym;
    uint32_t lf[288] = {0}, df[30] = {0};
    for (int i = 0; i < n; i++) {
        uint32_t s = z->syms[i], dist = s >> 16;
        if (!dist) {
            lf[s]++;
        } else {
            lf[257 + len_sym[s & 0xffff]]++;
            df[dist_code(dist)]++;
        }
    }
    lf[256] = 1;
    uint64_t extra_bits = 0;
    for (int i = 0; i < 29; i++) extra_bits += (uint64_t)lf[257 + i] * LEN_EXTRA[i];
    for (int i = 0; i < 30; i++) extra_bits += (uint64_t)df[i] * DIST_EXTRA[i];

    // Its own codes.
    uint8_t ll[288], dl[30];
    lengths_of(lf, 286, 15, ll);
    ll[286] = ll[287] = 0;
    lengths_of(df, 30, 15, dl);
    int nlit = 286, ndist = 30;
    while (nlit > 257 && !ll[nlit - 1]) nlit--;
    while (ndist > 1 && !dl[ndist - 1]) ndist--;
    // A block without a copy still needs one distance code (any length).
    if (ndist == 1 && !dl[0]) dl[0] = 1;

    // The code lengths, run-length coded (16 repeats, 17 and 18 are zeros).
    uint8_t all[316], rle[316], rle_extra[316];
    memcpy(all, ll, (size_t)nlit);
    memcpy(all + nlit, dl, (size_t)ndist);
    int nall = nlit + ndist, nrle = 0;
    uint32_t cf[19] = {0};
    for (int i = 0; i < nall;) {
        int v = all[i], run = 1, code = v, extra = 0;
        while (i + run < nall && all[i + run] == v) run++;
        if (v == 0 && run >= 3) {
            if (run > 138) run = 138;
            code = run >= 11 ? 18 : 17;
            extra = run - (run >= 11 ? 11 : 3);
        } else if (i > 0 && all[i - 1] == v && run >= 3) {
            if (run > 6) run = 6;
            code = 16;
            extra = run - 3;
        } else {
            run = 1;
        }
        rle[nrle] = (uint8_t)code;
        rle_extra[nrle++] = (uint8_t)extra;
        cf[code]++;
        i += run;
    }
    uint8_t cl[19];
    lengths_of(cf, 19, 7, cl);
    int ncl = 19;
    while (ncl > 4 && !cl[CL_ORDER[ncl - 1]]) ncl--;

    // The size each way, in bits.
    uint64_t dyn = 3 + 14 + (uint64_t)ncl * 3 + extra_bits, fixed = 3 + extra_bits;
    for (int i = 0; i < 19; i++) dyn += (uint64_t)cf[i] * (cl[i] + CL_EXTRA[i]);
    uint8_t fl[288], fd[30];
    for (int i = 0; i < 288; i++) fl[i] = i < 144 ? 8 : i < 256 ? 9 : i < 280 ? 7 : 8;
    memset(fd, 5, sizeof fd);
    for (int i = 0; i < 286; i++) {
        dyn += (uint64_t)lf[i] * ll[i];
        fixed += (uint64_t)lf[i] * fl[i];
    }
    for (int i = 0; i < 30; i++) {
        dyn += (uint64_t)df[i] * dl[i];
        fixed += (uint64_t)df[i] * fd[i];
    }
    size_t raw = end - z->start;
    uint64_t stored = (uint64_t)(raw / 65535 + 1) * 40 + (uint64_t)raw * 8;

    uint16_t lc[288] = {0}, dc[30] = {0}, cc[19] = {0};
    z->dull = stored <= dyn && stored <= fixed;
    if (z->dull) {
        put_stored(o, z->src + z->start, raw, last);
    } else if (fixed <= dyn) {
        out_grow(o, fixed / 8 + 1);
        codes_of(fl, 288, lc);
        codes_of(fd, 30, dc);
        put_bits(o, (uint64_t)last | 1 << 1, 3);
        write_syms(o, z->syms, n, lc, fl, dc, fd);
    } else {
        out_grow(o, dyn / 8 + 1);
        codes_of(ll, 286, lc);
        codes_of(dl, 30, dc);
        codes_of(cl, 19, cc);
        put_bits(o, (uint64_t)last | 2 << 1 | (uint64_t)(nlit - 257) << 3 | (uint64_t)(ndist - 1) << 8 | (uint64_t)(ncl - 4) << 13,
                 17);
        for (int i = 0; i < ncl; i++) {
            flush_bits(o);
            put_bits(o, cl[CL_ORDER[i]], 3);
        }
        for (int i = 0; i < nrle; i++) {
            flush_bits(o);
            put_bits(o, cc[rle[i]] | (uint64_t)rle_extra[i] << cl[rle[i]], cl[rle[i]] + CL_EXTRA[rle[i]]);
        }
        flush_bits(o);
        write_syms(o, z->syms, n, lc, ll, dc, dl);
    }
    z->nsym = 0;
    z->start = end;

    // For the next one: the prices, and how long a search is worth its
    // time. Where copies cover under a quarter of the data, hardly any.
    // But a byte that takes hardly more than a bit (no Huffman code is
    // shorter) gets a little more: there, long copies are all that helps.
    size_t alone = 0;
    uint64_t alone_bits = 0;
    for (int i = 0; i < 256; i++) {
        alone += lf[i];
        alone_bits += (uint64_t)lf[i] * ll[i];
    }
    z->most = (raw - alone) * 4 >= raw ? INT32_MAX : alone_bits * 4 > (uint64_t)alone * 7 ? 4 : 16;
    set_costs(z, ll, dl);
}

// One more symbol, which ends before src[end].
static inline void add_sym(Deflate *z, uint32_t sym, size_t end) {
    z->syms[z->nsym++] = sym;
    if (z->nsym == MAXBLOCK && end < z->n) write_block(z, end, 0);
}

// ---------------------------------------------------------------- finding copies

static inline uint32_t load32(const unsigned char *p) {
    uint32_t v;
    memcpy(&v, p, 4);
    return v;
}

static inline uint32_t hash4(const Deflate *z, uint32_t v) { return v * 2654435761u >> z->shift; }

// How far a and b agree, up to `max`; they may overlap.
static inline uint32_t agree(const unsigned char *a, const unsigned char *b, uint32_t l, uint32_t max) {
    while (l + 8 <= max) {
        uint64_t x, y;
        memcpy(&x, a + l, 8);
        memcpy(&y, b + l, 8);
        if (x != y) return l + (uint32_t)(__builtin_ctzll(x ^ y) >> 3);
        l += 8;
    }
    while (l < max && a[l] == b[l]) l++;
    return l;
}

static inline uint32_t most_at(const Deflate *z, size_t pos) { return z->n - pos > 258 ? 258 : (uint32_t)(z->n - pos); }

// Is copying `len` bytes to `pos` cheaper than writing them one by one?
static inline int worth(const Deflate *z, size_t pos, uint32_t len, uint32_t dist) {
    unsigned copy = z->len_cost[len_sym[len]] + z->dist_cost[dist_code(dist)], bytes = 0;
    // (Stops as soon as the bytes cost more, so long copies take no time.)
    for (uint32_t i = 0; i < len && bytes <= copy + 1; i++) bytes += z->lit_cost[z->src[pos + i]];
    return copy + 1 < bytes;
}

// Level 1: one earlier place for each position.
static void fast(Deflate *z) {
    const unsigned char *src = z->src;
    size_t pos = z->start, n = z->n;
    for (size_t k = 0; k < pos && n - k >= 4; k++) z->head[hash4(z, load32(src + k))] = (uint32_t)k;
    uint32_t misses = 0;
    while (n - pos >= 4) {
        uint32_t v = load32(src + pos), h = hash4(z, v);
        uint32_t d = (uint32_t)pos - z->head[h];
        z->head[h] = (uint32_t)pos;
        if (d - 1 < WSIZE && load32(src + pos - d) == v) {
            uint32_t len = agree(src + pos - d, src + pos, 4, most_at(z, pos));
            if (worth(z, pos, len, d)) {
                size_t end = pos + len;
                add_sym(z, d << 16 | len, end);
                // Its last positions may start the next copy.
                for (size_t k = end - 2; k < end && n - k >= 4; k++) z->head[hash4(z, load32(src + k))] = (uint32_t)k;
                pos = end;
                misses = 0;
                continue;
            }
        }
        // Nothing found for long: look at fewer places.
        uint32_t step = 1 + (misses++ >> 6);
        if (step > 16) step = 16;
        for (uint32_t i = 0; i < step && pos < n; i++, pos++) add_sym(z, src[pos], pos + 1);
    }
    for (; pos < n; pos++) add_sym(z, src[pos], pos + 1);
}

// How hard levels 2 to 9 look.
typedef struct {
    int chain;      // earlier places tried
    uint32_t nice;  // a copy this long is taken without looking further
    uint32_t lazy;  // shorter copies make it try the next byte
    int two;        // and the byte after that
} Effort;

static const Effort EFFORT[10] = {
    {0, 0, 0, 0},       {0, 0, 0, 0},       {4, 16, 0, 0},      {12, 32, 0, 0},      {16, 32, 16, 0},
    {32, 64, 32, 0},    {128, 128, 64, 0},  {256, 200, 130, 0}, {1024, 258, 258, 1}, {4096, 258, 258, 1},
};

// `pos` goes into the tables. The place its hash was at before.
static inline uint32_t insert(Deflate *z, size_t pos) {
    uint32_t v = load32(z->src + pos), h = hash4(z, v);
    uint32_t before = z->head[h];
    z->head[h] = (uint32_t)pos;
    z->prev[pos & WMASK] = before;
    z->head3[hash4(z, v << 8)] = (uint32_t)pos;
    return before;
}

// The longest copy for `pos` that is longer than `best`, or 0; `pos` goes
// into the tables. At least 4 bytes must be left.
static inline uint32_t longest(Deflate *z, size_t pos, uint32_t best, int chain, uint32_t nice, uint32_t *dist) {
    const unsigned char *b = z->src + pos;
    uint32_t v = load32(b), max = most_at(z, pos), found = 0;
    uint32_t d3 = (uint32_t)pos - z->head3[hash4(z, v << 8)];
    uint32_t cand = insert(z, pos);
    if (best >= max) return 0;
    if (nice > max) nice = max;
    // Three bytes: only from the last place that has them.
    if (best < 3) {
        if (d3 - 1 < WSIZE - 1 && !memcmp(b - d3, b, 3)) {
            found = best = 3;
            *dist = d3;
        } else {
            best = 3;
        }
    }
    uint32_t end = load32(b + best - 3), far = 0;
    while (chain-- > 0) {
        uint32_t d = (uint32_t)pos - cand;
        // Out of the window, or an entry that a newer position replaced.
        if (d <= far || d >= WSIZE) break;
        far = d;
        const unsigned char *a = b - d;
        if (load32(a + best - 3) == end && load32(a) == v) {
            uint32_t l = agree(a, b, 4, max);
            if (l > best) {
                found = best = l;
                *dist = d;
                if (l >= nice) break;
                end = load32(b + best - 3);
            }
        }
        cand = z->prev[cand & WMASK];
    }
    return found;
}

// Is the copy (l2, d2), `later` bytes further on, better than (len, dist)?
// A byte of copy is worth about 4 bits, and a distance costs its size.
static inline int better(uint32_t l2, uint32_t d2, uint32_t len, uint32_t dist, int later) {
    return 4 * ((int)l2 - (int)len) + (__builtin_clz(d2) - __builtin_clz(dist)) > (later == 1 ? 2 : 6);
}

// Levels 2 to 9.
static void chains(Deflate *z, const Effort *e) {
    const unsigned char *src = z->src;
    size_t pos = z->start, n = z->n;
    for (size_t k = 0; k < pos && n - k >= 4; k++) insert(z, k);
    uint32_t misses = 0;
    while (n - pos >= 4) {
        int chain = e->chain < z->most ? e->chain : z->most;
        uint32_t dist = 0, len = longest(z, pos, 2, chain, e->nice, &dist);
        if (!len || !worth(z, pos, len, dist)) {
            // After a block that didn't get smaller (zipped data, a JPEG),
            // look at fewer places, as level 1 does.
            uint32_t step = z->dull ? 1 + (misses++ >> 5) : 1;
            if (step > 16) step = 16;
            for (uint32_t i = 0; i < step && pos < n; i++, pos++) add_sym(z, src[pos], pos + 1);
            continue;
        }
        misses = 0;
        size_t in = pos + 1; // the next position to go into the tables
        while (len < e->lazy && n - in >= 4) {
            uint32_t d2 = 0, l2 = longest(z, in, len - 1, e->chain >> 1, e->nice, &d2);
            in++;
            if (l2 && better(l2, d2, len, dist, 1)) {
                add_sym(z, src[pos], pos + 1);
                pos++;
                len = l2;
                dist = d2;
                continue;
            }
            if (!e->two || n - in < 4) break;
            l2 = longest(z, in, len - 1, e->chain >> 2, e->nice, &d2);
            in++;
            if (!l2 || !better(l2, d2, len, dist, 2)) break;
            add_sym(z, src[pos], pos + 1);
            add_sym(z, src[pos + 1], pos + 2);
            pos += 2;
            len = l2;
            dist = d2;
        }
        size_t end = pos + len;
        for (; in < end && n - in >= 4; in++) insert(z, in);
        add_sym(z, dist << 16 | len, end);
        pos = end;
    }
    for (; pos < n; pos++) add_sym(z, src[pos], pos + 1);
}

// How the data ends.
enum {
    MESSAGE, // no last block, but an empty stored one without its four bytes (a WebSocket message)
    WHOLE,   // with a last block
    PART,    // an empty stored block, so it ends with a whole byte and more can follow
};

// `src` from `start` on as deflate at `level` (0 to 9), after `before` bytes
// left free for a header and with room for `after` more. What is before
// `start` (32 KB of it at most) was written already: copies may come from
// there. The caller frees it.
static unsigned char *pack(const unsigned char *src, size_t start, size_t n, int level, size_t before, size_t after, int end,
                           size_t *len) {
    int whole = end == WHOLE;
    size_t todo = n - start;
    pthread_once(&syms_once, syms_init);
    BitOut o = {0};
    o.len = before;
    out_grow(&o, after + (level == 0 ? todo : todo / 4) + 64);
    if (level == 0 || todo == 0) {
        if (todo) {
            put_stored(&o, src + start, todo, whole);
        } else if (whole) {
            put_bits(&o, 1 | 1 << 1, 10); // an empty block, with the fixed codes
        }
    } else {
        Deflate *z = malloc(sizeof *z);
        if (!z) bx_fatal("out of memory");
        z->o = o;
        z->src = src;
        z->n = n;
        z->start = start;
        z->nsym = 0;
        // Small data needs only small tables, which are quicker to clear.
        unsigned bits = 8;
        while (bits < HBITS && n >> bits) bits++;
        z->shift = 32 - bits;
        // Farther than the window from every position (see `longest`).
        for (int i = 0; i < 1 << bits; i++) z->head[i] = z->head3[i] = 0x80000000u;
        z->most = INT32_MAX;
        z->dull = 0;
        first_costs(z);
        if (level == 1) fast(z);
        else chains(z, &EFFORT[level]);
        write_block(z, n, whole);
        o = z->o;
        free(z);
    }
    out_grow(&o, after + 10);
    if (!whole) put_bits(&o, 0, 3);
    o.nbits = (o.nbits + 7) & ~7u;
    if (end == PART) put_bits(&o, 0xffff0000u, 32);
    flush_bits(&o);
    *len = o.len;
    return o.p;
}

unsigned char *bx_deflate(const unsigned char *src, size_t n, int level, size_t before, size_t after, size_t *len) {
    return pack(src, 0, n, level, before, after, WHOLE, len);
}

// A WebSocket message (RFC 7692, 7.2.1).
unsigned char *bx_deflate_message(const unsigned char *src, size_t n, int level, size_t *len) {
    return pack(src, 0, n, level, 0, 0, MESSAGE, len);
}

// src[from..to] as a part of a longer deflate, that goes on unless `last`.
unsigned char *bx_deflate_part(const unsigned char *src, size_t from, size_t to, int level, int last, size_t *len) {
    size_t base = from > WSIZE ? from - WSIZE : 0;
    return pack(src + base, from - base, to - base, level, 0, 0, last ? WHOLE : PART, len);
}
