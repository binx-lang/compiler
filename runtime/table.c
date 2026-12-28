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
//
// A version is one write. It's the count of its shard, which only goes up:
// also when entries leave, and when the table is cleared. A key is always in
// the same shard, so no version of a key ever comes back, and what somebody
// remembers of it (table.write, swap, take, drop) can't fit a later entry.

#include "bx.h"
#include <stdlib.h>
#include <string.h>

#define SHARDS 64 // a power of two
#define LOOK 4    // slots a write looks at for entries that have ended
#define SMALL 512 // bytes: a value up to this is copied under the lock

typedef struct Item {
    uint64_t hash;
    int64_t key;
    BxStruct *slot;       // shared.Slot: the value and its version
    int64_t size;         // what key and value count for (bx_turn_used)
    int64_t until;        // ms: when it ends, 0 for never
    int64_t idle;         // ms without a reader after which it ends, 0 for never
    int64_t fresh;        // ms: from when it's old, 0 for never
    int64_t last;         // ms: last read or written, kept when `idle` is set
    int64_t reads;        // since table.reads last asked
    _Atomic int64_t pins; // the table's own, and one per reader copying it
    struct Item *next;    // the one put aside after it (table.follow)
    int over;             // put aside: it had ended
} Item;

typedef struct {
    _Alignas(128) bx_lock_t lock;
    Item **at; // open addressing: NULL is a free slot
    int64_t len, cap;
    int64_t look;    // where the next write looks for ended entries
    int64_t version; // of the last write here: never goes down
    int64_t bytes;   // what the entries here take
    int64_t hits, misses;
} Shard;

typedef struct {
    // What keys are: 0 Ints, 1 Strings, UNTOLD before the first write, which
    // says it (bx_table_kind). Nothing is in the table until then.
    _Atomic int keys;
    // After table.follow(): what writes took out, in a line, until
    // table.left() takes it. Its lock is taken inside a shard's, never the
    // other way round.
    _Atomic int follow;
    bx_lock_t aside_lock;
    Item *aside, *aside_end;
    int64_t aside_taken; // so many went already: the first in line is the next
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
    ((Table *)t)->aside_lock = BX_LOCK_INIT;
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
    for (Item *x = t->aside, *next; x; x = next) {
        next = x->next;
        unpin(x, refs);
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

// What an entry takes. Its shard's sum is changed in its lock, and read
// without it (bx_table_count).
static inline int64_t weight(const Item *x) { return x->size + (int64_t)sizeof *x; }
static inline void weigh(Shard *s, int64_t by) { __atomic_store_n(&s->bytes, s->bytes + by, __ATOMIC_RELAXED); }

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
    weigh(s, -weight(x));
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

static inline int timed(const Item *x) { return (x->until | x->idle | x->fresh) != 0; }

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
// optional (a number in a box of its own, or the value itself). `old` makes the
// version of the copy negative (not the entry's: others may be copying it).
static void *copied(const Item *x, int whole, int old) {
    if (whole) {
        BxStruct *slot = bx_deep_copy(x->slot);
        if (old) slot->f[1] = (void *)-(int64_t)slot->f[1];
        return slot;
    }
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
    int old = x && x->fresh && now >= x->fresh;
    if (!x || x->size <= SMALL) {
        void *copy = x ? copied(x, whole, old) : NULL;
        bx_unlock(&s->lock);
        return copy;
    }
    atomic_fetch_add_explicit(&x->pins, 1, memory_order_relaxed);
    bx_unlock(&s->lock);
    void *copy = copied(x, whole, old);
    unpin(x, texts(t));
    return copy;
}

// The value of `key`, a copy of the reader's own, or NULL.
void *bx_table_get(void *chan, int64_t key) { return look_up(chan, key, 0, 0); }

// The same, without counting as a read.
void *bx_table_peek(void *chan, int64_t key) { return look_up(chan, key, 1, 0); }

// The same as a shared.Slot, with its version. `quiet`: it's no read.
void *bx_table_find(void *chan, int64_t key, int64_t quiet) { return look_up(chan, key, quiet != 0, 1); }

// The version of `key`, 0 when it isn't there. Copies nothing, and doesn't
// count as a read.
int64_t bx_table_version(void *chan, int64_t key) {
    bx_sim_yield();
    Table *t = of(chan);
    int refs = texts(t);
    uint64_t h = bx_hash_key(refs, key);
    Shard *s = shard_of(t, h);
    int64_t i, now;
    bx_lock(&s->lock);
    Item *x = live(t, s, key, h, &i, &now);
    int64_t version = x ? (int64_t)x->slot->f[1] : 0;
    bx_unlock(&s->lock);
    return version;
}

// The milliseconds `key` has left: -1 without an end, -2 when it isn't there.
int64_t bx_table_ends(void *chan, int64_t key) {
    bx_sim_yield();
    Table *t = of(chan);
    int refs = texts(t);
    uint64_t h = bx_hash_key(refs, key);
    Shard *s = shard_of(t, h);
    int64_t i, now = 0, left = -2;
    bx_lock(&s->lock);
    Item *x = live(t, s, key, h, &i, &now);
    if (x) {
        left = x->until ? x->until - now : -1;
        int64_t quiet = x->idle ? x->last + x->idle - now : -1;
        if (quiet >= 0 && (left < 0 || quiet < left)) left = quiet;
    }
    bx_unlock(&s->lock);
    return left;
}

// Gives an entry its ends, from `start` on.
static void lasts(Item *x, int64_t start, int64_t ms, int64_t idle, int64_t fresh) {
    x->until = ms ? start + ms : 0;
    x->idle = idle;
    x->fresh = fresh ? start + fresh : 0;
    x->last = start;
}

// Other ends for `key`, from now on. Is it there?
int64_t bx_table_touch(void *chan, int64_t key, int64_t ms, int64_t idle, int64_t fresh) {
    bx_sim_yield();
    Table *t = of(chan);
    int refs = texts(t);
    uint64_t h = bx_hash_key(refs, key);
    Shard *s = shard_of(t, h);
    int64_t i, now;
    bx_lock(&s->lock);
    Item *x = live(t, s, key, h, &i, &now);
    if (x) lasts(x, bx_time_now_ms(), ms, idle, fresh);
    bx_unlock(&s->lock);
    return x != NULL;
}

// From now on, what writes take out is put aside.
void bx_table_follow(void *chan) { atomic_store(&of(chan)->follow, 1); }

// Puts an entry in the line. Called in its shard's lock, so what leaves under
// one key stands there in order. Readers may still be copying it (they have
// it pinned): only fields that are no reader's change here. The table's own
// pin goes with it, until bx_table_aside_take.
static void put_aside(Table *t, Item *x, int over) {
    x->over = over;
    x->next = NULL;
    bx_lock(&t->aside_lock);
    if (t->aside) t->aside_end->next = x;
    else t->aside = x;
    t->aside_end = x;
    bx_unlock(&t->aside_lock);
}

// The number of the first entry in the line, 0 when there's none. It stays
// there: a process that is stopped now has taken nothing.
int64_t bx_table_aside(void *chan) {
    bx_sim_yield();
    Table *t = of(chan);
    bx_lock(&t->aside_lock);
    int64_t id = t->aside ? t->aside_taken + 1 : 0;
    bx_unlock(&t->aside_lock);
    return id;
}

// The key of entry `id`, or NULL when another process took it meanwhile.
void *bx_table_aside_key(void *chan, int64_t id) {
    bx_sim_yield();
    Table *t = of(chan);
    bx_lock(&t->aside_lock);
    Item *x = id == t->aside_taken + 1 ? t->aside : NULL;
    void *key = !x ? NULL : texts(t) ? bx_deep_copy((void *)x->key) : bx_box(x->key);
    bx_unlock(&t->aside_lock);
    return key;
}

// Takes entry `id` out of the line: its shared.Slot, with a negative version
// when it had ended. NULL when another process took it.
void *bx_table_aside_take(void *chan, int64_t id) {
    bx_sim_yield();
    Table *t = of(chan);
    bx_lock(&t->aside_lock);
    Item *x = id == t->aside_taken + 1 ? t->aside : NULL;
    if (x) {
        t->aside = x->next;
        t->aside_taken = id;
    }
    bx_unlock(&t->aside_lock);
    if (!x) return NULL;
    void *copy = copied(x, 1, x->over);
    unpin(x, texts(t));
    return copy;
}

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

// Writes a copy of `slot` under `key`, for `ms` (0: no end; -1: with the ends
// of the entry it's written over), until nobody reads it for `idle` ms (0: no
// such end), old after `fresh` ms (0: never). The version in `slot` says over
// what: -1 whatever is there, 0 only if nothing is, else only that version.
// Gives the new version; 0: not written, -1: tell what keys are first, then
// ask again.
int64_t bx_table_put(void *chan, int64_t key, void *slot, int64_t ms, int64_t idle, int64_t fresh) {
    bx_sim_yield();
    int64_t was = (int64_t)((BxStruct *)slot)->f[1]; // not a parameter: C gets six at most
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
    lasts(x, start, ms > 0 ? ms : 0, idle, fresh);

    Item *gone[LOOK + 1];
    int ngone = 0, follow = atomic_load_explicit(&t->follow, memory_order_acquire);
    Shard *s = shard_of(t, x->hash);
    int64_t i, now;
    bx_lock(&s->lock);
    Item *old = live(t, s, key, x->hash, &i, &now);
    if (was >= 0 && was != (old ? (int64_t)old->slot->f[1] : 0)) {
        bx_unlock(&s->lock);
        unpin(x, refs);
        return 0;
    }
    if (ms < 0 && old) {
        x->until = old->until;
        x->idle = old->idle;
        x->fresh = old->fresh;
    }
    int64_t version = s->version + 1;
    __atomic_store_n(&s->version, version, __ATOMIC_RELAXED); // read without the lock: bx_table_count
    x->slot->f[1] = (void *)version;
    weigh(s, weight(x));
    if (i >= 0 && s->at[i]) { // `old`, or one that has ended
        weigh(s, -weight(s->at[i]));
        if (follow) put_aside(t, s->at[i], !old);
        else gone[ngone++] = s->at[i];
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
        if (!y || !timed(y) || !ended(y, start)) continue;
        take_out(s, s->look);
        if (follow) put_aside(t, y, 1);
        else gone[ngone++] = y;
    }
    bx_unlock(&s->lock);
    while (ngone) unpin(gone[--ngone], refs);
    return version;
}

// Takes the entry of `key` out of its shard, or NULL. `was`: -1 whichever is
// there, else only that version, and then also when it has ended.
static Item *out(Table *t, int64_t key, int64_t was) {
    bx_sim_yield();
    uint64_t h = bx_hash_key(texts(t), key);
    Shard *s = shard_of(t, h);
    int64_t i, now;
    bx_lock(&s->lock);
    Item *x = live(t, s, key, h, &i, &now);
    if (was >= 0) {
        x = i >= 0 ? s->at[i] : NULL;
        if (x && was != (int64_t)x->slot->f[1]) x = NULL;
    }
    if (x) take_out(s, i);
    bx_unlock(&s->lock);
    return x;
}

// Takes `key` out, and gives its value, or NULL.
void *bx_table_pull(void *chan, int64_t key, int64_t was) {
    Table *t = of(chan);
    Item *x = out(t, key, was);
    if (!x) return NULL;
    void *copy = copied(x, 0, 0);
    unpin(x, texts(t));
    return copy;
}

// Takes `key` out. Did it?
int64_t bx_table_forget(void *chan, int64_t key, int64_t was) {
    Table *t = of(chan);
    Item *x = out(t, key, was);
    if (x) unpin(x, texts(t));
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
        weigh(s, -s->bytes);
        for (int64_t i = 0; i < cap; i++) {
            if (!at[i] || all || (timed(at[i]) && ended(at[i], now))) continue;
            int64_t j = home(s, at[i]->hash);
            while (s->at[j]) j = (j + 1) & (cap - 1);
            s->at[j] = at[i];
            weigh(s, weight(at[i]));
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

// 0: how many entries haven't ended; 1: reads that found one; 2: that didn't;
// 3: writes; 4: what all entries take. A program may ask for the last two at
// each write, so they take no lock.
int64_t bx_table_count(void *chan, int64_t what) {
    Table *t = of(chan);
    int64_t n = 0;
    for (int k = 0; k < SHARDS; k++) {
        Shard *s = &t->shard[k];
        if (what > 2) {
            n += __atomic_load_n(what == 3 ? &s->version : &s->bytes, __ATOMIC_RELAXED);
            continue;
        }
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
