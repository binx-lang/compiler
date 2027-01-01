// BinX runtime: Map, a hash table that keeps insertion order.
//
//   Map { rc, desc, len @16, used, cap, entries, index, nindex }
//
// `entries` holds the pairs in the order they were first inserted (a
// removed pair leaves a hole until the next rebuild); `index` is an
// open-addressing table of positions in `entries` (-1 empty, -2 removed).
// Keys are Int or String. desc->refmask: bit 0 = keys are Strings,
// bit 1 = values are references. Like lists, Maps are values: they are
// copied before a change when shared (bx_make_unique).
//
// Hashes are keyed with a random seed per program run, so input chosen by
// an attacker (JSON keys, form fields) can't force collisions. Iteration
// order never depends on it: it is insertion order.

#include "bx.h"
#include <stdlib.h>
#include <string.h>

#define REMOVED (1ull << 63) // in an entry's hash: the pair was removed

typedef struct {
    uint64_t hash;
    int64_t key;
    int64_t val;
} BxEntry;

typedef struct {
    BxHdr h;
    int64_t len;    // @16 live pairs (`len()` reads it here, as for lists)
    int64_t used;   // entries written, holes included
    int64_t cap;    // entries allocated
    BxEntry *e;
    uint8_t *tags;   // nindex + 8: EMPTY, GONE, or 7 bits of the hash (TAG); the
                     // last 8 repeat the first 8, so 8 can always be read at once
    int32_t *index;  // nindex: where in e the slot's pair is (when tagged)
    int64_t nindex;  // a power of two, more than cap * 4/3
} BxMap;

// A lookup scans the one-byte tags first and reads a position (and the
// entry) only when 7 bits of the hash match. The tags of a million keys take
// 2 MB, small enough to stay in the CPU cache, so most lookups for a missing
// key never touch main memory (the control bytes of Rust's and Abseil's tables).
#define EMPTY 0xff
#define GONE 0xfe
#define TAG(h) ((uint8_t)((h) >> 56)) // 0..127: the hash's top bit is always 0

static const BxDesc MAP_DESCS[4] = {{K_MAP, 0, 0}, {K_MAP, 0, 1}, {K_MAP, 0, 2}, {K_MAP, 0, 3}};

static uint64_t seed;

// A seeded run (`binx test --seed 7`) goes the same way every time, and so
// does what's read in the order of the hashes: `shared.Table.keys()`.
static int from_the_run(void) {
    const char *run = getenv("BINX_SEED");
    if (!run || !*run) return 0;
    seed = 0x9e3779b97f4a7c15u;
    for (; *run; run++) seed = (seed ^ (unsigned char)*run) * 0x100000001b3u;
    return 1;
}

#if defined(__linux__)
#include <sys/random.h>
__attribute__((constructor)) static void map_seed(void) {
    if (from_the_run()) return;
    if (getrandom(&seed, sizeof seed, 0) != sizeof seed) seed = (uint64_t)(uintptr_t)&seed ^ 0x9e3779b97f4a7c15u;
}
#else
__attribute__((constructor)) static void map_seed(void) {
    if (!from_the_run()) arc4random_buf(&seed, sizeof seed);
}
#endif

static inline int key_ref(const BxMap *m) { return m->h.desc->refmask & 1; }
static inline int val_ref(const BxMap *m) { return (m->h.desc->refmask >> 1) & 1; }

static inline uint64_t mix(uint64_t x) { // splitmix64's finalizer
    x ^= x >> 30;
    x *= 0xbf58476d1ce4e5b9ull;
    x ^= x >> 27;
    x *= 0x94d049bb133111ebull;
    x ^= x >> 31;
    return x;
}

// `refs`: the key is a String. Tables (table.c) use it too.
uint64_t bx_hash_key(int refs, int64_t key) {
    uint64_t h;
    if (refs) {
        const BxStr *s = (const BxStr *)key;
        h = seed ^ 0xcbf29ce484222325ull;
        int64_t i = 0;
        for (; i + 8 <= s->len; i += 8) {
            uint64_t w;
            memcpy(&w, s->data + i, 8);
            h = mix(h ^ w);
        }
        uint64_t tail = 0;
        memcpy(&tail, s->data + i, (size_t)(s->len - i));
        h = mix(h ^ tail ^ ((uint64_t)s->len << 56));
    } else {
        h = mix((uint64_t)key ^ seed);
    }
    return h & ~REMOVED;
}

int bx_same_key(int refs, int64_t a, int64_t b) {
    if (!refs) return a == b;
    const BxStr *x = (const BxStr *)a, *y = (const BxStr *)b;
    return x == y || (x->len == y->len && bx_same(x->data, y->data, x->len));
}

static inline uint64_t hash_key(const BxMap *m, int64_t key) { return bx_hash_key(key_ref(m), key); }
static inline int same_key(const BxMap *m, int64_t a, int64_t b) { return bx_same_key(key_ref(m), a, b); }

void *bx_map_new(int64_t kind) {
    BxMap *m = bx_alloc(sizeof(BxMap));
    m->h.rc = 1;
    m->h.desc = &MAP_DESCS[kind];
    m->len = m->used = m->cap = m->nindex = 0;
    m->e = NULL;
    m->index = NULL;
    m->tags = NULL;
    return m;
}

static inline void set_tag(BxMap *m, uint64_t i, uint8_t t) {
    m->tags[i] = t;
    if (i < 8) m->tags[m->nindex + (int64_t)i] = t;
}

// Bytes of w that are 0 get their top bit set (the lowest one exactly; any
// above it may be false, which the caller tolerates).
static inline uint64_t zero_bytes(uint64_t w) { return (w - 0x0101010101010101ull) & ~w & 0x8080808080808080ull; }

// For lookups: position in e of `key`, or -1. Checks 8 tags per step.
static int64_t find_fast(const BxMap *m, int64_t key, uint64_t h) {
    if (!m->nindex) return -1;
    uint64_t mask = (uint64_t)m->nindex - 1;
    uint64_t want = 0x0101010101010101ull * TAG(h);
    int strs = key_ref(m);
    for (uint64_t pos = h & mask;; pos = (pos + 8) & mask) {
        uint64_t w;
        memcpy(&w, m->tags + pos, 8);
        uint64_t hit = zero_bytes(w ^ want), empty = zero_bytes(~w);
        if (empty) hit &= (empty & -empty) - 1; // only the slots before the first empty one
        while (hit) {
            uint64_t i = (pos + (uint64_t)(__builtin_ctzll(hit) >> 3)) & mask;
            hit &= hit - 1;
            if (m->tags[i] != (uint8_t)want) continue;
            int64_t p = m->index[i];
            const BxEntry *e = &m->e[p];
            if (e->hash == h && (strs ? same_key(m, e->key, key) : e->key == key)) return p;
        }
        if (empty) return -1;
    }
}

// Position in e of `key`, or -1. `*slot`: where it is in the index (or the
// first free place to put it there).
static int64_t find(const BxMap *m, int64_t key, uint64_t h, int64_t *slot) {
    if (!m->nindex) return -1;
    uint64_t mask = (uint64_t)m->nindex - 1;
    int64_t free_at = -1;
    uint8_t tag = TAG(h);
    for (uint64_t i = h & mask;; i = (i + 1) & mask) {
        uint8_t x = m->tags[i];
        if (x == EMPTY) {
            if (slot) *slot = free_at >= 0 ? free_at : (int64_t)i;
            return -1;
        }
        if (x == GONE) {
            if (free_at < 0) free_at = (int64_t)i;
            continue;
        }
        if (x != tag) continue;
        int64_t p = m->index[i];
        if (m->e[p].hash == h && same_key(m, m->e[p].key, key)) {
            if (slot) *slot = (int64_t)i;
            return p;
        }
    }
}

// Room for one more pair: drops holes and regrows the index as needed.
static void reserve(BxMap *m) {
    if (m->used < m->cap) return;
    int64_t want = m->len * 2 < 8 ? 8 : m->len * 2;
    BxEntry *e = bx_alloc(sizeof(BxEntry) * (size_t)want);
    int64_t n = 0;
    for (int64_t i = 0; i < m->used; i++)
        if (!(m->e[i].hash & REMOVED)) e[n++] = m->e[i];
    bx_free(m->e);
    m->e = e;
    m->used = n;
    m->cap = want;
    if (want > INT32_MAX / 2) bx_fatal("Map too large");
    int64_t ni = 16;
    while (ni * 3 < want * 4) ni *= 2;
    bx_free(m->index);
    bx_free(m->tags);
    m->index = bx_alloc(sizeof(int32_t) * (size_t)ni);
    m->tags = bx_alloc((size_t)ni + 8);
    memset(m->tags, EMPTY, (size_t)ni + 8);
    m->nindex = ni;
    for (int64_t p = 0; p < n; p++) {
        uint64_t i = e[p].hash & (uint64_t)(ni - 1);
        while (m->tags[i] != EMPTY) i = (i + 1) & (uint64_t)(ni - 1);
        set_tag(m, i, TAG(e[p].hash));
        m->index[i] = (int32_t)p;
    }
}

// The value cell of `key` (borrowed), added with value 0 when missing (the
// key is then retained). Valid until the Map changes again.
static int64_t *slot_of(BxMap *m, int64_t key) {
    uint64_t h = hash_key(m, key);
    int64_t slot;
    int64_t p = find(m, key, h, &slot);
    if (p >= 0) return &m->e[p].val;
    if (m->used == m->cap) {
        reserve(m);
        find(m, key, h, &slot);
    }
    p = m->used++;
    m->e[p].hash = h;
    m->e[p].key = key_ref(m) ? (int64_t)bx_retain((void *)key) : key;
    m->e[p].val = 0;
    set_tag(m, (uint64_t)slot, TAG(h));
    m->index[slot] = (int32_t)p;
    m->len++;
    return &m->e[p].val;
}

// For `m[k] = v` (compiled code). `kind`: the Map's type (bits as for
// bx_map_new), which an empty `{}` takes on here, as `[]` does on a push.
int64_t *bx_map_slot(BxMap *m, int64_t key, int64_t kind) {
    if (m->used == 0) m->h.desc = &MAP_DESCS[kind];
    return slot_of(m, key);
}

// m[key] = val: the key is borrowed, the value handed over.
void bx_map_put(void *o, int64_t key, int64_t val) {
    BxMap *m = o;
    int64_t *cell = slot_of(m, key);
    int64_t old = *cell;
    *cell = val;
    if (val_ref(m)) bx_release((void *)old);
}

// m[key] as an owned optional: a reference (retained) or a boxed Int,
// Float or Bool (`boxed`); NULL when the key isn't there.
int64_t bx_map_get(const BxMap *m, int64_t key, int64_t boxed) {
    int64_t p = find_fast(m, key, hash_key(m, key));
    if (p < 0) return 0;
    int64_t v = m->e[p].val;
    if (boxed) return (int64_t)bx_box(v);
    return (int64_t)bx_retain((void *)v);
}

// m[key] ?? dflt, for Int, Float and Bool values: no box.
int64_t bx_map_get_or(const BxMap *m, int64_t key, int64_t dflt) {
    int64_t p = find_fast(m, key, hash_key(m, key));
    return p < 0 ? dflt : m->e[p].val;
}

// Where m[key] is, for whoever looks at it at once; NULL when it isn't there.
const int64_t *bx_map_look(const BxMap *m, int64_t key) {
    int64_t p = find_fast(m, key, hash_key(m, key));
    return p < 0 ? 0 : &m->e[p].val;
}

int64_t bx_map_has(const BxMap *m, int64_t key) { return find_fast(m, key, hash_key(m, key)) >= 0; }

// Removes `key`; 1 if it was there.
int64_t bx_map_remove(BxMap *m, int64_t key) {
    int64_t slot;
    int64_t p = find(m, key, hash_key(m, key), &slot);
    if (p < 0) return 0;
    if (key_ref(m)) bx_release((void *)m->e[p].key);
    if (val_ref(m)) bx_release((void *)m->e[p].val);
    m->e[p].hash |= REMOVED;
    set_tag(m, (uint64_t)slot, GONE);
    m->len--;
    return 1;
}

// The keys or values, in order, as a new list of kind `kind` (lists.c).
static void *column(const BxMap *m, int vals, int64_t kind) {
    BxList *l = bx_list_new(kind, m->len);
    int64_t n = 0;
    int refs = vals ? val_ref(m) : key_ref(m);
    for (int64_t i = 0; i < m->used; i++) {
        if (m->e[i].hash & REMOVED) continue;
        int64_t v = vals ? m->e[i].val : m->e[i].key;
        if (refs) bx_retain((void *)v);
        if (kind == LIST_BYTES) ((uint8_t *)l->items)[n++] = (uint8_t)v;
        else l->items[n++] = (void *)v;
    }
    return l;
}

void *bx_map_keys(const BxMap *m, int64_t kind) { return column(m, 0, kind); }
void *bx_map_values(const BxMap *m, int64_t kind) { return column(m, 1, kind); }

// ---------------------------------------------------------------- memory (runtime.c)

// 0: stopped halfway, with entries left for later.
int bx_map_drop(void *o, int depth, BxDying *later) {
    BxMap *m = o;
    // From the end: stopped halfway, it holds the entries not freed yet.
    if (!key_ref(m) && !val_ref(m)) m->used = 0;
    while (m->used > 0) {
        int64_t i = --m->used;
        if (m->e[i].hash & REMOVED) continue;
        if (key_ref(m)) {
            later->left--;
            bx_release((void *)m->e[i].key); // a String
        }
        if (val_ref(m)) bx_release_in((void *)m->e[i].val, depth, later);
        if (later->left <= 0 && m->used > 0) return 0;
    }
    bx_free(m->e);
    bx_free(m->index);
    bx_free(m->tags);
    return 1;
}

// A Map without holes, its table copied as it is: every key stays in its
// place, so none is hashed or looked up again. The keys and values are the
// same ones, not counted yet. NULL when it has holes.
static BxMap *same_table(const BxMap *m) {
    if (m->len != m->used) return NULL;
    BxMap *c = bx_map_new((int64_t)m->h.desc->refmask);
    if (!m->len) return c;
    size_t slots = (size_t)m->nindex;
    c->e = bx_alloc(sizeof(BxEntry) * (size_t)m->cap);
    c->index = bx_alloc(sizeof(int32_t) * slots);
    c->tags = bx_alloc(slots + 8);
    memcpy(c->e, m->e, sizeof(BxEntry) * (size_t)m->used);
    memcpy(c->index, m->index, sizeof(int32_t) * slots);
    memcpy(c->tags, m->tags, slots + 8);
    c->len = m->len;
    c->used = m->used;
    c->cap = m->cap;
    c->nindex = m->nindex;
    return c;
}

// A copy of `o` for copy-on-write: the keys and values are shared (retained).
void *bx_map_copy(const void *o) {
    const BxMap *m = o;
    BxMap *c = same_table(m);
    if (c) {
        int keys = key_ref(m), vals = val_ref(m);
        for (int64_t i = 0; (keys || vals) && i < c->used; i++) {
            if (keys) bx_retain((void *)c->e[i].key);
            if (vals) bx_retain((void *)c->e[i].val);
        }
        return c;
    }
    c = bx_map_new((int64_t)m->h.desc->refmask);
    for (int64_t i = 0; i < m->used; i++) {
        if (m->e[i].hash & REMOVED) continue;
        int64_t v = m->e[i].val;
        *slot_of(c, m->e[i].key) = val_ref(m) ? (int64_t)bx_retain((void *)v) : v;
    }
    return c;
}

// A copy for another process: nothing shared (bx_deep_copy).
void *bx_map_copy_deep(const void *o, int depth, struct BxLater *later) {
    const BxMap *m = o;
    BxMap *c = same_table(m);
    if (c) {
        for (int64_t i = 0; key_ref(m) && i < c->used; i++)
            c->e[i].key = (int64_t)bx_deep_copy((void *)c->e[i].key);
    } else {
        c = bx_map_new((int64_t)m->h.desc->refmask);
        for (int64_t i = 0; i < m->used; i++) {
            if (m->e[i].hash & REMOVED) continue;
            int64_t k = m->e[i].key;
            if (key_ref(m)) k = (int64_t)bx_deep_copy((void *)k);
            *slot_of(c, k) = m->e[i].val;
            if (key_ref(m)) bx_release((void *)k); // the map retained it
        }
    }
    // Then the values, once the entries don't move any more.
    if (val_ref(m))
        for (int64_t i = 0; i < c->used; i++) bx_copy_in((void **)&c->e[i].val, depth, later);
    return c;
}

// bx_give for a Map nobody else has.
void bx_map_give(void *o, int depth, int64_t *size) {
    BxMap *m = o;
    *size += bx_block_bytes(m->e) + bx_block_bytes(m->index) + bx_block_bytes(m->tags);
    if (!key_ref(m) && !val_ref(m)) return;
    for (int64_t i = 0; i < m->used; i++) {
        if (m->e[i].hash & REMOVED) continue;
        if (key_ref(m)) m->e[i].key = (int64_t)bx_give((void *)m->e[i].key, depth + 1, size);
        if (val_ref(m)) m->e[i].val = (int64_t)bx_give((void *)m->e[i].val, depth + 1, size);
    }
}

// For JSON (json.c): the i-th live pair from position *pos on. 0 at the end.
int bx_map_next(const void *o, int64_t *pos, int64_t *key, int64_t *val) {
    const BxMap *m = o;
    while (*pos < m->used && (m->e[*pos].hash & REMOVED)) (*pos)++;
    if (*pos >= m->used) return 0;
    *key = m->e[*pos].key;
    *val = m->e[*pos].val;
    (*pos)++;
    return 1;
}
