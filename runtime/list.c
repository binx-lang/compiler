// BinX runtime: list tools. sort, contains, find, slice, insert, pop, ...
//
// Lists hold one 8-byte word per item, or one byte for the items of a
// List[Bool] and a List[Byte] (LIST_BYTES).
// Functions that change a list get it already unshared (as bx_list_push);
// the others borrow it. `kind` says what an item is, for a list that has
// been empty since it was made (its descriptor doesn't know yet).
//
// Sorting is stable, and never compares two items when it doesn't have to:
//
//   numbers   placed by their highest bits that differ, then each place by
//             the bits below; a few by a fixed network of swaps and by
//             merging, with no branch that depends on them;
//   text      by the next 8 bytes as one number, then, only among the texts
//             where those are equal, by the 8 after them.
#include "bx.h"
#include <string.h>

typedef struct BxDec BxDec;
int64_t bx_dec_cmp(const BxDec *a, const BxDec *b);

// How two items compare, and what a list is sorted by.
enum { BY_INT = 0, BY_FLOAT = 1, BY_TEXT = 2, BY_DEC = 3 };

static inline int is_bytes(const BxList *l) { return l->h.desc->refmask == LIST_BYTES; }
static inline int is_refs(const BxList *l) { return l->h.desc->refmask == LIST_REFS; }

// An item as an optional: a box for a number or a Bool, the reference (one
// more of it) for the rest.
static void *some(int64_t v, int64_t box) { return box ? bx_box(v) : bx_retain((void *)v); }

// ---------------------------------------------------------------- order of text

// -1, 0 or 1, byte by byte: the order of the characters' numbers in Unicode.
int64_t bx_str_cmp(const BxStr *a, const BxStr *b) {
    int64_t n = a->len < b->len ? a->len : b->len;
    int c = memcmp(a->data, b->data, (size_t)n);
    if (c) return c < 0 ? -1 : 1;
    return (a->len > b->len) - (a->len < b->len);
}

// ---------------------------------------------------------------- searching

// The position of the first item equal to `v`, or -1.
static int64_t position(const BxList *l, int64_t v, int64_t by) {
    int64_t n = l->len, i = 0;
    if (n == 0) return -1;
    if (is_bytes(l)) {
        if (v < 0 || v > 255) return -1;
        const uint8_t *at = memchr(l->items, (int)(v & 0xFF), (size_t)n);
        return at ? at - (const uint8_t *)l->items : -1;
    }
    if (by == BY_INT) {
        // 16 at a time, without a branch for each: the compiler uses the
        // processor's vector registers for the inner loop.
        const int64_t *p = (const int64_t *)l->items;
        for (; i + 16 <= n; i += 16) {
            uint64_t any = 0;
            for (int k = 0; k < 16; k++) any |= (uint64_t)-(p[i + k] == v);
            if (any) break;
        }
        for (; i < n; i++)
            if (p[i] == v) return i;
        return -1;
    }
    if (by == BY_FLOAT) {
        const double *p = (const double *)l->items;
        double x;
        memcpy(&x, &v, 8);
        for (; i + 16 <= n; i += 16) {
            uint64_t any = 0;
            for (int k = 0; k < 16; k++) any |= (uint64_t)-(p[i + k] == x);
            if (any) break;
        }
        for (; i < n; i++)
            if (p[i] == x) return i;
        return -1;
    }
    if (by == BY_DEC) {
        for (; i < n; i++)
            if (bx_dec_cmp((const BxDec *)l->items[i], (const BxDec *)v) == 0) return i;
        return -1;
    }
    const BxStr *s = (const BxStr *)v;
    for (; i < n; i++) {
        const BxStr *x = l->items[i];
        if (x == s || (x->len == s->len && memcmp(x->data, s->data, (size_t)s->len) == 0)) return i;
    }
    return -1;
}

int64_t bx_list_contains(const BxList *l, int64_t v, int64_t by) { return position(l, v, by) >= 0; }

void *bx_list_find(const BxList *l, int64_t v, int64_t by) {
    int64_t i = position(l, v, by);
    return i < 0 ? NULL : bx_box(i);
}

// ---------------------------------------------------------------- reading

void *bx_list_first(const BxList *l, int64_t box) { return l->len ? some(bx_list_get(l, 0), box) : NULL; }
void *bx_list_last(const BxList *l, int64_t box) { return l->len ? some(bx_list_get(l, l->len - 1), box) : NULL; }

void *bx_list_slice(const BxList *l, int64_t from, int64_t to, int64_t kind) {
    if (from < 0 || to < from || to > l->len) bx_panic_msg("list slice out of range");
    if (to == from) return bx_list_new(kind, 0);
    BxList *s = bx_list_new(l->h.desc->refmask, to - from);
    size_t size = bx_item_size(l);
    memcpy(s->items, (const char *)l->items + size * (size_t)from, size * (size_t)(to - from));
    if (is_refs(s))
        for (int64_t i = 0; i < s->len; i++) bx_retain(s->items[i]);
    return s;
}

// ---------------------------------------------------------------- changing

// Takes the last item out, or gives none.
void *bx_list_pop(BxList *l, int64_t box) {
    if (l->len == 0) return NULL;
    int64_t v = bx_list_get(l, --l->len);
    return box ? bx_box(v) : (void *)v; // the list's reference moves to the caller
}

int64_t bx_list_remove_at(BxList *l, int64_t i) {
    if (i < 0 || i >= l->len) bx_panic_msg("no item at that position to remove");
    int64_t v = bx_list_get(l, i);
    size_t size = bx_item_size(l);
    char *at = (char *)l->items + size * (size_t)i;
    memmove(at, at + size, size * (size_t)(l->len - i - 1));
    l->len--;
    return v;
}

// Takes the caller's reference to `v`.
void bx_list_insert(BxList *l, int64_t i, int64_t v, int64_t kind) {
    if (i < 0 || i > l->len) {
        if (kind == LIST_REFS) bx_release((void *)v);
        bx_panic_msg("no such position to insert at");
    }
    bx_list_push(l, (void *)v, kind);
    if (i == l->len - 1) return;
    size_t size = bx_item_size(l);
    char *at = (char *)l->items + size * (size_t)i;
    memmove(at + size, at, size * (size_t)(l->len - i - 1));
    if (is_bytes(l)) *(uint8_t *)at = (uint8_t)v;
    else *(int64_t *)at = v;
}

// Keeps the first `n` items (all of them if there are fewer).
void bx_list_truncate(BxList *l, int64_t n) {
    if (n < 0) bx_panic_msg("a list can't keep a negative number of items");
    if (n >= l->len) return;
    int64_t old = l->len;
    l->len = n;
    if (is_refs(l))
        for (int64_t i = n; i < old; i++) bx_release(l->items[i]);
}

void bx_list_reverse(BxList *l) {
    int64_t n = l->len;
    if (n < 2) return;
    if (is_bytes(l)) {
        uint8_t *p = (uint8_t *)l->items;
        for (int64_t i = 0, j = n - 1; i < j; i++, j--) {
            uint8_t t = p[i];
            p[i] = p[j];
            p[j] = t;
        }
        return;
    }
    void **p = l->items;
    for (int64_t i = 0, j = n - 1; i < j; i++, j--) {
        void *t = p[i];
        p[i] = p[j];
        p[j] = t;
    }
}

// ---------------------------------------------------------------- sorting numbers

// Numbers are sorted as uint64_t whose order is the numbers' order.
static inline uint64_t int_key(int64_t v) { return (uint64_t)v ^ (UINT64_C(1) << 63); }
static inline int64_t key_int(uint64_t k) { return (int64_t)(k ^ (UINT64_C(1) << 63)); }

// Every NaN goes last, and -0.0 right before 0.0.
#define NAN_KEY UINT64_MAX
static inline uint64_t float_key(int64_t bits) {
    uint64_t b = (uint64_t)bits;
    if ((b & ~(UINT64_C(1) << 63)) > UINT64_C(0x7FF0000000000000)) return NAN_KEY;
    return b ^ ((uint64_t)((int64_t)b >> 63) | (UINT64_C(1) << 63));
}
static inline int64_t key_float(uint64_t k) {
    if (k == NAN_KEY) return INT64_C(0x7FF8000000000000);
    return (int64_t)(k >> 63 ? k ^ (UINT64_C(1) << 63) : ~k);
}

// A key, and in the low half where its item was: what everything but plain
// numbers sorts. As one number, equal keys stay in their first order.
typedef unsigned __int128 Pair;
#define PAIR(key, at) ((Pair)(key) << 64 | (uint64_t)(at))
#define KEY_OF(p) ((uint64_t)((p) >> 64))
#define AT_OF(p) ((int64_t)(uint64_t)(p))

// The same code for plain keys and for pairs. Up to 16 values go through a
// fixed network of compare-and-swaps, and longer runs are merged from both
// ends at once: no branch depends on the values, so none is mispredicted.
#if defined(__has_builtin)
#if __has_builtin(__builtin_unpredictable)
#define EITHER(c) __builtin_unpredictable(c)
#endif
#endif
#ifndef EITHER
#define EITHER(c) (c)
#endif
#define SWAP2(a, b)                                                                               \
    do {                                                                                          \
        __typeof__(a) x_ = (a), y_ = (b);                                                                  \
        int s_ = y_ < x_;                                                                         \
        (a) = EITHER(s_) ? y_ : x_;                                                                       \
        (b) = EITHER(s_) ? x_ : y_;                                                                       \
    } while (0)

#define S(a, b) SWAP2(v[a], v[b]);
#define MOST_BITS 10
// The shortest known network for 16 values.
#define NET16                                                                                      \
    S(0, 13) S(1, 12) S(2, 15) S(3, 14) S(4, 8) S(5, 6) S(7, 11) S(9, 10)                          \
    S(0, 5) S(1, 7) S(2, 9) S(3, 4) S(6, 13) S(8, 14) S(10, 15) S(11, 12)                          \
    S(0, 1) S(2, 3) S(4, 5) S(6, 8) S(7, 9) S(10, 11) S(12, 13) S(14, 15)                          \
    S(0, 2) S(1, 3) S(4, 10) S(5, 11) S(6, 7) S(8, 9) S(12, 14) S(13, 15)                          \
    S(1, 2) S(3, 12) S(4, 6) S(5, 7) S(8, 10) S(9, 11) S(13, 14)                                   \
    S(1, 4) S(2, 6) S(5, 8) S(7, 10) S(9, 13) S(11, 14)                                            \
    S(2, 4) S(3, 6) S(9, 12) S(11, 13) S(3, 5) S(6, 8) S(7, 9) S(10, 12)                           \
    S(3, 4) S(5, 6) S(7, 8) S(9, 10) S(11, 12) S(6, 7) S(8, 9)

#if defined(__aarch64__)
#ifndef sort_keys_SPLIT_FROM
#define sort_keys_SPLIT_FROM 129
#endif
// Two runs of 9 to 16 numbers each, sorted at once: a register holds one
// number of each, so the network runs once for both.
typedef uint64_t Two __attribute__((vector_size(16)));
#define SWAP_TWO(a, b)                                                                             \
    do {                                                                                          \
        Two x_ = (a), y_ = (b), s_ = (Two)(y_ < x_);                                              \
        (a) = (y_ & s_) | (x_ & ~s_);                                                             \
        (b) = (x_ & s_) | (y_ & ~s_);                                                             \
    } while (0)
#undef S
#define S(a, b) SWAP_TWO(v[a], v[b]);
static void sort_keys_two(const uint64_t *a, int64_t na, const uint64_t *b, int64_t nb, uint64_t *oa, uint64_t *ob) {
    Two v[16];
    for (int64_t i = 0; i < 8; i++) v[i] = (Two){a[i], b[i]};
    for (int64_t i = 8; i < 16; i++) v[i] = (Two){i < na ? a[i] : UINT64_MAX, i < nb ? b[i] : UINT64_MAX};
    NET16
    for (int64_t i = 0; i < 8; i++) oa[i] = v[i][0], ob[i] = v[i][1];
    for (int64_t i = 8; i < na; i++) oa[i] = v[i][0];
    for (int64_t i = 8; i < nb; i++) ob[i] = v[i][1];
}
#undef S
#define S(a, b) SWAP2(v[a], v[b]);
#else
#define sort_keys_SPLIT_FROM 64
#define sort_keys_two(a, na, b, nb, oa, ob) (sort_keys_16(a, na, oa), sort_keys_16(b, nb, ob))
#endif
// Shorter lists are only merged: with two runs at once, that's the faster way
// for longer.
#define sort_pairs_SPLIT_FROM 64
#define sort_pairs_two(a, na, b, nb, oa, ob) (sort_pairs_16(a, na, oa), sort_pairs_16(b, nb, ob))

#define SORTER(NAME, T, KEY, LAST)                                                                \
    /* Two sorted runs into `out`. Their lengths differ by 1 at most, so                      */  \
    /* neither end runs off its run.                                                          */  \
    static inline void NAME##_join(const T *a, int64_t na, const T *b, int64_t nb, T *out) {      \
        const T *l = a, *r = b, *le = a + na - 1, *re = b + nb - 1;                               \
        T *o = out, *oe = out + na + nb - 1;                                                      \
        for (int64_t i = (na + nb) / 2; i > 0; i--) {                                             \
            T x = *l, y = *r, xe = *le, ye = *re;                                                 \
            int right = y < x, left = ye < xe;                                                    \
            *o++ = EITHER(right) ? y : x;                                                                 \
            r += right;                                                                           \
            l += !right;                                                                          \
            *oe-- = EITHER(left) ? xe : ye;                                                               \
            le -= left;                                                                           \
            re -= !left;                                                                          \
        }                                                                                         \
        if ((na + nb) & 1) *o = l <= le ? *l : *r;                                                \
    }                                                                                             \
    /* At most 16 values from `a`, sorted, into `out` (which can be `a`):                         \
       the shortest known networks for 8 and for 16 values. */                                    \
    static void NAME##_16(const T *a, int64_t n, T *out) {                                        \
        if (n <= 2) {                                                                             \
            if (n < 1) return;                                                                    \
            T x = a[0], y = a[n - 1];                                                             \
            int s = y < x;                                                                        \
            out[0] = EITHER(s) ? y : x;                                                           \
            out[n - 1] = EITHER(s) ? x : y;                                                       \
            return;                                                                               \
        }                                                                                         \
        if (n <= 4) {                                                                             \
            T v[4] = {a[0], a[1], a[2], n == 4 ? a[3] : LAST};                                    \
            S(0, 2) S(1, 3) S(0, 1) S(2, 3) S(1, 2)                                               \
            for (int64_t i = 0; i < 3; i++) out[i] = v[i];                                        \
            if (n == 4) out[3] = v[3];                                                            \
            return;                                                                               \
        }                                                                                         \
        if (n <= 8) {                                                                             \
            T v[8];                                                                               \
            for (int64_t i = 0; i < 8; i++) v[i] = i < n ? a[i] : LAST;                           \
            S(0, 2) S(1, 3) S(4, 6) S(5, 7) S(0, 4) S(1, 5) S(2, 6) S(3, 7) S(0, 1) S(2, 3)       \
            S(4, 5) S(6, 7) S(2, 4) S(3, 5) S(1, 4) S(3, 6) S(1, 2) S(3, 4) S(5, 6)               \
            for (int64_t i = 0; i < n; i++) out[i] = v[i];                                        \
            return;                                                                               \
        }                                                                                         \
        T v[16];                                                                                  \
        for (int64_t i = 0; i < 8; i++) v[i] = a[i];                                              \
        for (int64_t i = 8; i < 16; i++) v[i] = i < n ? a[i] : LAST;                              \
        NET16                                                                                     \
        for (int64_t i = 0; i < 8; i++) out[i] = v[i];                                            \
        for (int64_t i = 8; i < n; i++) out[i] = v[i];                                            \
    }                                                                                             \
    /* Sorts `a` in place, or into `tmp`.                                                     */  \
    static void NAME##_merge(T *a, int64_t n, T *tmp, int to_tmp) {                               \
        T *out = to_tmp ? tmp : a, *in = to_tmp ? a : tmp;                                        \
        if (n <= 16) {                                                                            \
            NAME##_16(a, n, out);                                                                 \
            return;                                                                               \
        }                                                                                         \
        int64_t h = n / 2;                                                                        \
        if (h >= 8 && n - h <= 16) {                                                              \
            NAME##_two(a, h, a + h, n - h, in, in + h);                                           \
        } else {                                                                                  \
            NAME##_merge(a, h, tmp, !to_tmp);                                                     \
            NAME##_merge(a + h, n - h, tmp + h, !to_tmp);                                         \
        }                                                                                         \
        if (in[h - 1] <= in[h]) memcpy(out, in, sizeof(T) * (size_t)n);                           \
        else NAME##_join(in, h, in + h, n - h, out);                                              \
    }                                                                                             \
    /* Sorts `a` in place, or into `tmp`: placed by the highest bits that                         \
       differ, into about as many places as there are values / 16, and then                       \
       each place by the bits below. Two rounds do for a million values. */                       \
    static void NAME##_split(T *a, int64_t n, T *tmp, int to_tmp) {                               \
        if (n < NAME##_SPLIT_FROM) {                                                                \
            NAME##_merge(a, n, tmp, to_tmp);                                                      \
            return;                                                                               \
        }                                                                                         \
        uint64_t all = ~UINT64_C(0), any = 0;                                                     \
        for (int64_t i = 0; i < n; i++) all &= KEY(a[i]), any |= KEY(a[i]);                       \
        uint64_t differ = all ^ any;                                                              \
        if (differ == 0) {                                                                        \
            if (to_tmp) memcpy(tmp, a, sizeof(T) * (size_t)n);                                    \
            return;                                                                               \
        }                                                                                         \
        int top = 64 - __builtin_clzll(differ), bits = 60 - __builtin_clzll((uint64_t)n);         \
        if (bits > MOST_BITS) bits = MOST_BITS;                                                   \
        if (bits > top) bits = top;                                                               \
        int shift = top - bits, places = 1 << bits;                                               \
        int64_t end[1 << MOST_BITS];                                                              \
        memset(end, 0, sizeof(int64_t) * (size_t)places);                                         \
        for (int64_t i = 0; i < n; i++) end[(KEY(a[i]) >> shift) & (uint64_t)(places - 1)]++;     \
        for (int64_t p = 0, at = 0; p < places; p++) {                                            \
            int64_t here = end[p];                                                                \
            end[p] = at;                                                                          \
            at += here;                                                                           \
        }                                                                                         \
        for (int64_t i = 0; i < n; i++) tmp[end[(KEY(a[i]) >> shift) & (uint64_t)(places - 1)]++] = a[i];\
        if (shift == 0) {                                                                         \
            if (!to_tmp) memcpy(a, tmp, sizeof(T) * (size_t)n);                                   \
            return;                                                                               \
        }                                                                                         \
        for (int64_t p = 0, at = 0; p < places; at = end[p++])                                    \
            if (end[p] > at) NAME##_split(tmp + at, end[p] - at, a + at, !to_tmp);                \
    }                                                                                             \
    /* Sorts `a`, with room for n more at `tmp`.                                              */  \
    static void NAME(T *a, int64_t n, T *tmp) {                                                   \
        if (n <= 16) {                                                                            \
            NAME##_16(a, n, a);                                                                   \
            return;                                                                               \
        }                                                                                         \
        /* Already in order, or exactly backwards: one look is enough.                        */  \
        int64_t i = 1;                                                                            \
        if (a[0] <= a[1]) {                                                                       \
            while (i < n && a[i - 1] <= a[i]) i++;                                                \
            if (i == n) return;                                                                   \
        } else {                                                                                  \
            while (i < n && a[i - 1] > a[i]) i++;                                                 \
            if (i == n) {                                                                         \
                for (int64_t x = 0, y = n - 1; x < y; x++, y--) SWAP2(a[x], a[y]);             \
                return;                                                                           \
            }                                                                                     \
        }                                                                                         \
        NAME##_split(a, n, tmp, 0);                                                               \
    }

#define ALL(x) (x)
SORTER(sort_keys, uint64_t, ALL, UINT64_MAX)
SORTER(sort_pairs, Pair, KEY_OF, ~(Pair)0)

// ---------------------------------------------------------------- sorting text

// A pair of texts holds the next 8 bytes of one, and between them and its
// place, 4 bits: how many of the 8 it has (the rest is zeros), or GOES_ON if
// there are more after them. So a text that ends comes before one that has
// zeros there, and texts equal in all of this are read again only if they
// go on.
#define GOES_ON 9
#define PLACE(p) (AT_OF(p) & ((INT64_C(1) << 60) - 1))
#define ENDS(p) ((int)((uint64_t)AT_OF(p) >> 60))

static inline Pair text_pair(const BxStr *s, int64_t at, int64_t place) {
    int64_t left = s->len - at;
    uint64_t k = 0;
    if (left >= 8) {
        memcpy(&k, s->data + at, 8);
        k = __builtin_bswap64(k);
    } else {
        for (int64_t i = 0; i < left; i++) k |= (uint64_t)(uint8_t)s->data[at + i] << (56 - 8 * i);
    }
    return PAIR(k, (uint64_t)(left > 8 ? GOES_ON : left) << 60 | (uint64_t)place);
}

// How far texts equal in their first `at` bytes are all the same. A look at
// a few says whether it's worth asking all of them.
static int64_t in_common(const Pair *a, int64_t n, void **texts, int64_t at) {
    const BxStr *first = texts[PLACE(a[0])];
    int64_t same = first->len;
    for (int64_t step = n > 64 ? n / 8 : 1;; step = 1) {
        for (int64_t i = step; i < n; i += step) {
            const BxStr *s = texts[PLACE(a[i])];
            int64_t most = s->len < same ? s->len : same, x = at;
            while (x < most && s->data[x] == first->data[x]) x++;
            same = x;
            if (same < at + 8) return at;
        }
        if (step == 1) return same;
    }
}

// Sorts texts that are equal in their first `at` bytes.
static void sort_texts(Pair *a, int64_t n, void **texts, int64_t at, Pair *tmp) {
    at = in_common(a, n, texts, at);
    for (int64_t i = 0; i < n; i++) {
        if (i + 16 < n) __builtin_prefetch(texts[PLACE(a[i + 16])]);
        int64_t place = PLACE(a[i]);
        a[i] = text_pair(texts[place], at, place);
    }
    sort_pairs(a, n, tmp);
    for (int64_t i = 0; i < n;) {
        int64_t j = i + 1;
        int mixed = 0;
        for (; j < n && KEY_OF(a[j]) == KEY_OF(a[i]); j++) mixed |= ENDS(a[j]) != ENDS(a[i]);
        if (mixed) {
            // Sorted by the 8 bytes only: by where they end, too.
            int64_t o = 0;
            for (int end = 0; end <= GOES_ON; end++)
                for (int64_t x = i; x < j; x++)
                    if (ENDS(a[x]) == end) tmp[o++] = a[x];
            memcpy(a + i, tmp, sizeof(Pair) * (size_t)o);
        }
        // The ones that go on are at the end.
        while (i < j && ENDS(a[i]) != GOES_ON) i++;
        if (j - i > 1) sort_texts(a + i, j - i, texts, at + 8, tmp);
        i = j;
    }
}

// ---------------------------------------------------------------- sorting Decimals

static void sort_decs(Pair *a, int64_t n, void **decs, Pair *tmp) {
    if (n < 2) return;
    int64_t h = n / 2;
    sort_decs(a, h, decs, tmp);
    sort_decs(a + h, n - h, decs, tmp);
    if (bx_dec_cmp(decs[AT_OF(a[h - 1])], decs[AT_OF(a[h])]) <= 0) return;
    memcpy(tmp, a, sizeof(Pair) * (size_t)h);
    int64_t i = 0, j = h, o = 0;
    while (i < h && j < n) a[o++] = bx_dec_cmp(decs[AT_OF(tmp[i])], decs[AT_OF(a[j])]) <= 0 ? tmp[i++] : a[j++];
    while (i < h) a[o++] = tmp[i++];
}

// ---------------------------------------------------------------- sort, sort_by

// Sorts `l` by `keys`, one for each item (`l` itself for `sort`).
static void sort_by(BxList *l, const BxList *keys, int64_t by) {
    int64_t n = l->len;
    if (n < 2) return;
    if (by <= BY_FLOAT && (void *)l == (void *)keys) {
        // Plain numbers: sorted themselves.
        uint64_t *p = (uint64_t *)l->items, small[128], *tmp = small;
        if (n > 128) tmp = bx_alloc(8 * (size_t)n);
        if (by == BY_INT)
            for (int64_t i = 0; i < n; i++) p[i] = int_key((int64_t)p[i]);
        else
            for (int64_t i = 0; i < n; i++) p[i] = float_key((int64_t)p[i]);
        sort_keys(p, n, tmp);
        if (by == BY_INT)
            for (int64_t i = 0; i < n; i++) p[i] = (uint64_t)key_int(p[i]);
        else
            for (int64_t i = 0; i < n; i++) p[i] = (uint64_t)key_float(p[i]);
        if (tmp != small) bx_free(tmp);
        return;
    }
    Pair *a = bx_alloc(sizeof(Pair) * (size_t)n * 2), *tmp = a + n;
    if (by >= BY_TEXT)
        for (int64_t i = 0; i < n; i++) a[i] = PAIR(0, i);
    if (by == BY_TEXT) {
        sort_texts(a, n, keys->items, 0, tmp);
    } else if (by == BY_DEC) {
        sort_decs(a, n, keys->items, tmp);
    } else {
        const int64_t *k = (const int64_t *)keys->items;
        if (by == BY_INT)
            for (int64_t i = 0; i < n; i++) a[i] = PAIR(int_key(k[i]), i);
        else
            for (int64_t i = 0; i < n; i++) {
                // -0.0 and 0.0 are the same key: their items stay in order.
                double x;
                memcpy(&x, &k[i], 8);
                x += 0.0;
                int64_t bits;
                memcpy(&bits, &x, 8);
                a[i] = PAIR(float_key(bits), i);
            }
        sort_pairs(a, n, tmp);
    }
    // The items, in their new places: `tmp`'s memory has room for them.
    if (is_bytes(l)) {
        uint8_t *p = (uint8_t *)l->items, *t = (uint8_t *)tmp;
        for (int64_t i = 0; i < n; i++) t[i] = p[PLACE(a[i])];
        memcpy(p, t, (size_t)n);
    } else {
        void **p = l->items, **t = (void **)tmp;
        for (int64_t i = 0; i < n; i++) t[i] = p[PLACE(a[i])];
        memcpy(p, t, 8 * (size_t)n);
    }
    bx_free(a);
}

// Bytes: how many there are of each, then that many of each.
static void sort_bytes(BxList *l) {
    int64_t count[256] = {0}, n = l->len;
    uint8_t *p = (uint8_t *)l->items;
    for (int64_t i = 0; i < n; i++) count[p[i]]++;
    for (int v = 0; v < 256; v++) {
        memset(p, v, (size_t)count[v]);
        p += count[v];
    }
}

void bx_list_sort(BxList *l, int64_t by) {
    if (l->len && is_bytes(l)) sort_bytes(l);
    else sort_by(l, l, by);
}

// xs.to_bytes(), of a List[Byte].
BxStr *bx_list_to_bytes(const BxList *l) { return bx_str_from((const char *)l->items, l->len); }
void bx_list_sort_by(BxList *l, const BxList *keys, int64_t by) { sort_by(l, keys, by); }
