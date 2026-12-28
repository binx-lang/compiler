// BinX runtime: shared tables (std/shared.bx), which every process reads and
// writes without a message.
//
// A table hangs on a channel that nobody sends on: channels already are
// shared by all processes, counted, and freed with their last holder.
//
// Processes share no memory in BinX, and a table keeps it so: what goes in is
// a copy, and what comes out is another one. Nobody can see a value change.
//
// It's split into shards by the key's hash, each with its own lock, so two
// processes rarely want the same one. A small value is copied while its shard
// is locked; a big one is pinned instead, and copied after unlocking, so a
// reader of a big value never holds up the others.
//
// An entry can end: at a time (`until`), or when nobody has read it for long
// enough (`idle`). One that has ended is never given; its memory goes when its
// key is written again, when another write to its shard comes across it (each
// looks at a few), or with table.clean().

#include "bx.h"
#include <stdlib.h>
#include <string.h>

#define SHARDS 64 // a power of two
#define LOOK 4    // slots a write looks at for entries that have ended
#define SMALL 512 // bytes: a value up to this is copied under the lock

typedef struct {
    uint64_t hash;
    int64_t key;
    BxStruct *slot;       // shared.Slot: the value and its version
    int64_t size;         // what key and value count for (bx_turn_used)
    int64_t until;        // ms: when it ends, 0 for never
    int64_t idle;         // ms without a reader after which it ends, 0 for never
    int64_t last;         // ms: last read or written, kept when `idle` is set
    int64_t reads;        // since table.reads last asked
    _Atomic int64_t pins; // the table's own, and one per reader copying it
} Item;

typedef struct {
    _Alignas(128) bx_lock_t lock;
    Item **at; // open addressing: NULL is a free slot
    int64_t len, cap;
    int64_t look;    // where the next write looks for ended entries
    int64_t version; // of the last write here
    int64_t hits, misses;
} Shard;

typedef struct {
    // What keys are: 0 Ints, 1 Strings, UNTOLD before the first write, which
    // says it (bx_table_kind). Nothing is in the table until then.
    _Atomic int keys;
    Shard shard[SHARDS];
} Table;
#define UNTOLD 2

static Table *of(void *chan) { return *bx_chan_table(chan); }

static inline int texts(const Table *t) { return atomic_load_explicit(&t->keys, memory_order_relaxed) == 1; }

void *bx_table_new(void) {
    void *t = aligned_alloc(128, sizeof(Table));
    if (!t) bx_fatal("out of memory");
    memset(t, 0, sizeof(Table));
    atomic_init(&((Table *)t)->keys, UNTOLD);
    for (int i = 0; i < SHARDS; i++) ((Table *)t)->shard[i].lock = BX_LOCK_INIT;
    void *chan = bx_chan_new();
    *bx_chan_table(chan) = t;
    return chan;
}

// Tells what keys are, by a Map that has one.
void bx_table_kind(void *chan, void *map) {
    atomic_store(&of(chan)->keys, (int)(((BxHdr *)map)->desc->refmask & 1));
}

// Lets go of an entry. Its memory was nobody's: whoever's turn this is isn't
// credited with it.
static void unpin(Item *x, int refs) {
    if (atomic_fetch_sub_explicit(&x->pins, 1, memory_order_acq_rel) != 1) return;
    bx_turn_move(-x->size);
    if (refs) bx_release((void *)x->key);
    bx_release(x->slot);
    free(x);
}

// From bx_chan_free (sched.c): nothing refers to the table any more.
void bx_table_free(void *table) {
    Table *t = table;
    int refs = texts(t);
    for (int i = 0; i < SHARDS; i++) {
        for (int64_t k = 0; k < t->shard[i].cap; k++)
            if (t->shard[i].at[k]) unpin(t->shard[i].at[k], refs);
        free(t->shard[i].at);
    }
    free(t);
}

static inline Shard *shard_of(Table *t, uint64_t h) { return &t->shard[h >> 40 & (SHARDS - 1)]; }

static inline int64_t home(const Shard *s, uint64_t h) { return (int64_t)(h & (uint64_t)(s->cap - 1)); }

// Where `key` is, or the free slot where it would go; -1 with no slots yet.
static int64_t place(const Table *t, const Shard *s, int64_t key, uint64_t h) {
    if (!s->cap) return -1;
    int64_t i = home(s, h);
    while (s->at[i] && (s->at[i]->hash != h || !bx_same_key(texts(t), s->at[i]->key, key))) i = (i + 1) & (s->cap - 1);
    return i;
}

// Takes slot i out. The entries after it move back over the hole, so a
// search never has to step over removed ones.
static Item *take_out(Shard *s, int64_t i) {
    Item *x = s->at[i];
    int64_t mask = s->cap - 1;
    for (int64_t j = (i + 1) & mask; s->at[j]; j = (j + 1) & mask) {
        int64_t from = home(s, s->at[j]->hash);
        if (((j - from) & mask) < ((j - i) & mask)) continue; // it would land before its place
        s->at[i] = s->at[j];
        i = j;
    }
    s->at[i] = NULL;
    s->len--;
    return x;
}

static void grow(Shard *s) {
    Item **old = s->at;
    int64_t cap = s->cap;
    s->cap = cap ? cap * 2 : 8;
    s->at = calloc((size_t)s->cap, sizeof *s->at);
    if (!s->at) bx_fatal("out of memory");
    for (int64_t k = 0; k < cap; k++) {
        if (!old[k]) continue;
        int64_t i = home(s, old[k]->hash);
        while (s->at[i]) i = (i + 1) & (s->cap - 1);
        s->at[i] = old[k];
    }
    free(old);
}

static inline int timed(const Item *x) { return (x->until | x->idle) != 0; }

static inline int ended(const Item *x, int64_t now) {
    return (x->until && now >= x->until) || (x->idle && now - x->last >= x->idle);
}

// The entry of `key` in its locked shard, unless it has ended; *i says where
// it is, or would go.
static Item *live(const Table *t, const Shard *s, int64_t key, uint64_t h, int64_t *i, int64_t *now) {
    *i = place(t, s, key, h);
    Item *x = *i < 0 ? NULL : s->at[*i];
    if (!x) return NULL;
    if (timed(x)) {
        *now = bx_time_now_ms();
        if (ended(x, *now)) return NULL;
    }
    return x;
}

// What a reader gets of an entry: the whole shared.Slot, or its value as an
// optional (a number in a box of its own, or the value itself).
static void *copied(const Item *x, int whole) {
    if (whole) return bx_deep_copy(x->slot);
    return bx_field_ref(x->slot->h.desc, 0) ? bx_deep_copy(x->slot->f[0]) : bx_box((int64_t)x->slot->f[0]);
}

static void *look_up(void *chan, int64_t key, int quiet, int whole) {
    bx_sim_yield();
    Table *t = of(chan);
    uint64_t h = bx_hash_key(texts(t), key);
    Shard *s = shard_of(t, h);
    int64_t i, now = 0;
    bx_lock(&s->lock);
    Item *x = live(t, s, key, h, &i, &now);
    if (!quiet) {
        if (x) {
            s->hits++;
            x->reads++;
            if (x->idle) x->last = now;
        } else {
            s->misses++;
        }
    }
    if (!x || x->size <= SMALL) {
        void *copy = x ? copied(x, whole) : NULL;
        bx_unlock(&s->lock);
        return copy;
    }
    atomic_fetch_add_explicit(&x->pins, 1, memory_order_relaxed);
    bx_unlock(&s->lock);
    void *copy = copied(x, whole);
    unpin(x, texts(t));
    return copy;
}

// The value of `key`, a copy of the reader's own, or NULL.
void *bx_table_get(void *chan, int64_t key) { return look_up(chan, key, 0, 0); }

// The same, without counting as a read.
void *bx_table_peek(void *chan, int64_t key) { return look_up(chan, key, 1, 0); }

// The same as a shared.Slot, with its version: for `update`.
void *bx_table_slot(void *chan, int64_t key) { return look_up(chan, key, 1, 1); }

// Is `key` there? Copies nothing, and doesn't count as a read.
int64_t bx_table_has(void *chan, int64_t key) {
    bx_sim_yield();
    Table *t = of(chan);
    int refs = texts(t);
    uint64_t h = bx_hash_key(refs, key);
    Shard *s = shard_of(t, h);
    int64_t i, now;
    bx_lock(&s->lock);
    int64_t there = live(t, s, key, h, &i, &now) != NULL;
    bx_unlock(&s->lock);
    return there;
}

// Writes a copy of `slot` under `key`, for `ms` (0: no end) and until nobody
// reads it for `idle` ms (0: no such end). `was`: -1 whatever is there, 0
// only if nothing is, else only over that version. 1: written, 0: not, -1:
// tell what keys are first, then ask again.
int64_t bx_table_put(void *chan, int64_t key, void *slot, int64_t ms, int64_t idle, int64_t was) {
    bx_sim_yield();
    Table *t = of(chan);
    int keys = atomic_load_explicit(&t->keys, memory_order_relaxed);
    if (keys == UNTOLD) return -1;
    int refs = keys;
    if (bx_holds_open(slot)) bx_panic_msg("a connection or an open file can't be in a shared table: it belongs to one process");
    // Both copies are made before locking, and belong to the table.
    int64_t before = bx_turn_used();
    Item *x = calloc(1, sizeof *x);
    if (!x) bx_fatal("out of memory");
    x->key = refs ? (int64_t)bx_deep_copy((void *)key) : key;
    x->slot = bx_deep_copy(slot);
    x->size = bx_turn_used() - before;
    bx_turn_move(x->size);
    if (refs) bx_own_give((void *)x->key);
    bx_own_give(x->slot);
    x->hash = bx_hash_key(refs, key);
    atomic_init(&x->pins, 1);
    int64_t start = bx_time_now_ms();
    x->until = ms ? start + ms : 0;
    x->idle = idle;
    x->last = start;

    Item *gone[LOOK + 1];
    int ngone = 0;
    Shard *s = shard_of(t, x->hash);
    int64_t i, now;
    bx_lock(&s->lock);
    Item *old = live(t, s, key, x->hash, &i, &now);
    if (was >= 0 && was != (old ? (int64_t)old->slot->f[1] : 0)) {
        bx_unlock(&s->lock);
        unpin(x, refs);
        return 0;
    }
    x->slot->f[1] = (void *)++s->version;
    if (i >= 0 && s->at[i]) { // `old`, or one that has ended
        gone[ngone++] = s->at[i];
        s->at[i] = x;
    } else {
        if ((s->len + 1) * 4 > s->cap * 3) {
            grow(s);
            i = place(t, s, key, x->hash);
        }
        s->at[i] = x;
        s->len++;
    }
    for (int n = 0; n < LOOK; n++) {
        s->look = (s->look + 1) & (s->cap - 1);
        Item *y = s->at[s->look];
        if (y && timed(y) && ended(y, start)) gone[ngone++] = take_out(s, s->look);
    }
    bx_unlock(&s->lock);
    while (ngone) unpin(gone[--ngone], refs);
    return 1;
}

// Takes `key` out, and gives its value, or NULL.
void *bx_table_pull(void *chan, int64_t key) {
    bx_sim_yield();
    Table *t = of(chan);
    int refs = texts(t);
    uint64_t h = bx_hash_key(refs, key);
    Shard *s = shard_of(t, h);
    int64_t i, now;
    bx_lock(&s->lock);
    Item *x = live(t, s, key, h, &i, &now);
    if (x) take_out(s, i);
    bx_unlock(&s->lock);
    if (!x) return NULL;
    void *copy = copied(x, 0);
    unpin(x, refs);
    return copy;
}

// Takes `key` out if its version is `was` (-1: any). Did it?
int64_t bx_table_forget(void *chan, int64_t key, int64_t was) {
    bx_sim_yield();
    Table *t = of(chan);
    int refs = texts(t);
    uint64_t h = bx_hash_key(refs, key);
    Shard *s = shard_of(t, h);
    int64_t i, now;
    bx_lock(&s->lock);
    Item *x = live(t, s, key, h, &i, &now);
    if (x && was >= 0 && was != (int64_t)x->slot->f[1]) x = NULL;
    if (x) take_out(s, i);
    bx_unlock(&s->lock);
    if (x) unpin(x, refs);
    return x != NULL;
}

// How often `key` was read since this was last asked.
int64_t bx_table_reads(void *chan, int64_t key) {
    bx_sim_yield();
    Table *t = of(chan);
    int refs = texts(t);
    uint64_t h = bx_hash_key(refs, key);
    Shard *s = shard_of(t, h);
    int64_t i, now, n = 0;
    bx_lock(&s->lock);
    Item *x = live(t, s, key, h, &i, &now);
    if (x) {
        n = x->reads;
        x->reads = 0;
    }
    bx_unlock(&s->lock);
    return n;
}

// Takes out the entries that have ended, or all of them: how many.
int64_t bx_table_clean(void *chan, int64_t all) {
    bx_sim_yield();
    Table *t = of(chan);
    int refs = texts(t);
    int64_t n = 0;
    for (int k = 0; k < SHARDS; k++) {
        Shard *s = &t->shard[k];
        bx_lock(&s->lock);
        // The shard gets new slots: freeing happens without the lock.
        Item **at = s->at;
        int64_t cap = s->cap, now = bx_time_now_ms();
        int64_t over = 0;
        for (int64_t i = 0; i < cap; i++) over += at[i] && (all || (timed(at[i]) && ended(at[i], now)));
        if (!over) {
            bx_unlock(&s->lock);
            continue;
        }
        s->at = calloc((size_t)cap, sizeof *s->at);
        if (!s->at) bx_fatal("out of memory");
        s->len -= over;
        for (int64_t i = 0; i < cap; i++) {
            if (!at[i] || all || (timed(at[i]) && ended(at[i], now))) continue;
            int64_t j = home(s, at[i]->hash);
            while (s->at[j]) j = (j + 1) & (cap - 1);
            s->at[j] = at[i];
            at[i] = NULL;
        }
        bx_unlock(&s->lock);
        for (int64_t i = 0; i < cap; i++)
            if (at[i]) unpin(at[i], refs);
        free(at);
        n += over;
    }
    return n;
}

// The keys of the entries that haven't ended, shard by shard: what is written
// meanwhile may be in it or not.
void *bx_table_keys(void *chan) {
    bx_sim_yield();
    Table *t = of(chan);
    int refs = texts(t);
    BxList *l = bx_list_new(refs, 0);
    for (int k = 0; k < SHARDS; k++) {
        Shard *s = &t->shard[k];
        bx_lock(&s->lock);
        int64_t now = bx_time_now_ms();
        for (int64_t i = 0; i < s->cap; i++) {
            Item *x = s->at[i];
            if (x && !(timed(x) && ended(x, now))) bx_list_push(l, refs ? bx_deep_copy((void *)x->key) : (void *)x->key, refs);
        }
        bx_unlock(&s->lock);
    }
    return l;
}

// 0: how many entries haven't ended; 1: reads that found one; 2: that didn't.
int64_t bx_table_count(void *chan, int64_t what) {
    Table *t = of(chan);
    int64_t n = 0;
    for (int k = 0; k < SHARDS; k++) {
        Shard *s = &t->shard[k];
        bx_lock(&s->lock);
        if (what) {
            n += what == 1 ? s->hits : s->misses;
        } else {
            int64_t now = bx_time_now_ms();
            for (int64_t i = 0; i < s->cap; i++) n += s->at[i] && !(timed(s->at[i]) && ended(s->at[i], now));
        }
        bx_unlock(&s->lock);
    }
    return n;
}
