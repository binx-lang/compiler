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
//
// After table.limit(), each shard has its entries in a line, the next to leave
// first. A write moves an entry to the end. A read only counts: an entry whose
// turn it is and that was read goes to the end then. In a big table the first
// in line of the shard being written leaves, under the lock the write has
// anyway. In a small one the shards are too uneven for that: there it's the
// oldest of all shards' first ones.
//
// A claim (table.claim) is an entry without a value: a process is computing
// it. It's a slot like the others, but `live` never gives it, and it's not in
// the line nor counted. Whatever is written or taken out under its key ends
// it, so its version says in one step whether the value still counts.

#include "bx.h"
#include <stdlib.h>
#include <string.h>

#define SHARDS 64 // a power of two
#define LOOK 4    // slots a write looks at for entries that have ended
#define SMALL 512 // bytes: a value up to this is copied under the lock
#define UNEVEN 4096 // up to so many entries, a limit looks at all shards

typedef struct Item {
    uint64_t hash;
    int64_t key;
    BxStruct *slot;       // shared.Found: the value and its version; a claim's: who
    int64_t until;        // ms: when it ends, 0 for never
    int64_t idle;         // ms without a reader after which it ends, 0 for never
    int64_t fresh;        // ms: from when it's old, 0 for never
    int64_t last;         // ms: last read or written, kept when `idle` is set
    int64_t reads;        // since table.reads last asked
    _Atomic int64_t pins; // the table's own, and one per reader copying it
    struct Item *next, *prev; // in its shard's line; or the next one put aside
    int64_t stamp;        // when it came to the end of the line
    int64_t size;         // what key and value count for (bx_turn_used)
    int claim;            // a CLAIMED one has no value yet; WANTED: somebody waits
    short why;            // put aside: why it left
    short read;           // since a limit last looked
} Item;
enum { CLAIMED = 1, WANTED = 2 };
enum { REPLACED, ENDED, EVICTED }; // Item.why

// The hash stands beside the entry: a search reads no entry but the one it
// finds, and most of them are far from the processor.
typedef struct {
    uint64_t hash;
    Item *x; // NULL: a free slot
} Cell;

typedef struct {
    _Alignas(128) bx_lock_t lock;
    Cell *at; // open addressing
    int64_t len, cap;
    int64_t look;    // where the next write looks for ended entries
    int64_t version; // of the last write or claim here: goes up by SHARDS, from the shard's number
    int64_t claimed; // so many of them were claims
    int64_t bytes;   // what the entries here take
    int64_t hits, misses;
    int64_t timed, claims; // so many have a time, are claims
    int64_t evicted, ended;
    int lined;       // the entries are in a line, and counted in Table.held
    _Atomic int64_t soonest; // ms: no entry here ends before (see `ends_soon`)
    int64_t rest;            // ms: until then nobody looks for those again
    Item *first, *last;
    _Atomic int64_t oldest; // the stamp of `first`: read without the lock
    _Atomic(Item *) spare;  // one that left, for the next to come: see `reused`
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
    // After table.limit(): at most `limit` entries (0: any number), of `held`.
    // A full table only reads the two, so writers don't fight for them.
    _Atomic int64_t limit, chances, held, stamp;
    _Atomic int news, alarm; // see bx_table_news
    _Atomic int64_t soonest; // ms: the least of the shards' ones
    Shard shard[SHARDS];
} Table;
#define UNTOLD 2
#define NOBODY INT64_MAX // Shard.oldest without entries, `soonest` when none ends

static Table *of(void *chan) { return *bx_chan_table(chan); }

static inline int texts(const Table *t) { return atomic_load_explicit(&t->keys, memory_order_relaxed) == 1; }

// Nobody has written yet. Whoever goes through all entries asks this first: what keys are
// would be told, and the first one come, while it's on its way.
static inline int untold(const Table *t) { return atomic_load(&t->keys) == UNTOLD; }

void *bx_table_new(void) {
    void *t = aligned_alloc(128, sizeof(Table));
    if (!t) bx_fatal("out of memory");
    memset(t, 0, sizeof(Table));
    atomic_init(&((Table *)t)->keys, UNTOLD);
    atomic_init(&((Table *)t)->soonest, NOBODY);
    ((Table *)t)->aside_lock = BX_LOCK_INIT;
    for (int i = 0; i < SHARDS; i++) {
        ((Table *)t)->shard[i].lock = BX_LOCK_INIT;
        atomic_init(&((Table *)t)->shard[i].oldest, NOBODY);
        atomic_init(&((Table *)t)->shard[i].soonest, NOBODY);
        ((Table *)t)->shard[i].version = i;
    }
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
            if (t->shard[i].at[k].x) unpin(t->shard[i].at[k].x, refs);
        free(t->shard[i].at);
        if (t->shard[i].spare) unpin(t->shard[i].spare, refs);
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
    while (s->at[i].x && (s->at[i].hash != h || !bx_same_key(texts(t), s->at[i].x->key, key))) i = (i + 1) & (s->cap - 1);
    return i;
}

// What an entry takes. Its shard's sum is changed in its lock, and read
// without it (bx_table_count).
static inline int64_t weight(const Item *x) { return x->size + (int64_t)sizeof *x; }
static inline void weigh(Shard *s, int64_t by) { __atomic_store_n(&s->bytes, s->bytes + by, __ATOMIC_RELAXED); }

static inline int timed(const Item *x) { return (x->until | x->idle | x->fresh) != 0; }

static inline int ended(const Item *x, int64_t now) {
    return (x->until && now >= x->until) || (x->idle && now - x->last >= x->idle);
}

static inline void oldest(Shard *s) {
    atomic_store_explicit(&s->oldest, s->first ? s->first->stamp : NOBODY, memory_order_relaxed);
}

static void line_out(Shard *s, Item *x) {
    if (x->prev) x->prev->next = x->next;
    else s->first = x->next;
    if (x->next) x->next->prev = x->prev;
    else s->last = x->prev;
    if (!x->prev) oldest(s);
}

// A small table: its limit looks at all shards.
static inline int small(const Table *t) {
    int64_t limit = atomic_load_explicit(&t->limit, memory_order_relaxed);
    return limit && limit <= UNEVEN;
}

static void line_end(Table *t, Shard *s, Item *x) {
    // Stamps say who is older in another shard. A big table never asks, but
    // for table.leaving(): the shard's own count is good enough there.
    x->stamp = small(t) ? atomic_fetch_add_explicit(&t->stamp, 1, memory_order_relaxed) : s->version;
    x->next = NULL;
    x->prev = s->last;
    if (s->last) s->last->next = x;
    else s->first = x;
    s->last = x;
    if (!x->prev) oldest(s);
}

// `x` takes the place of `old` in the line.
static void line_same(Shard *s, Item *old, Item *x) {
    x->stamp = old->stamp;
    x->next = old->next;
    x->prev = old->prev;
    if (x->prev) x->prev->next = x;
    else s->first = x;
    if (x->next) x->next->prev = x;
    else s->last = x;
}

// So many more entries of a shard have a time. The first one is news: somebody
// has to look when it's over.
static inline void times(Table *t, Shard *s, int by) {
    s->timed += by;
    if (by > 0 && s->timed == by) atomic_store_explicit(&t->news, 1, memory_order_release);
}

// An entry of a locked shard ends, unless somebody reads or writes it: a full table frees
// those that did before one that hasn't (`free_ended`). Reading only moves an end further
// away, so the time kept is never too late.
static void ends_soon(Table *t, Shard *s, const Item *x) {
    int64_t end = x->until ? x->until : NOBODY;
    if (x->idle && x->last + x->idle < end) end = x->last + x->idle;
    if (end < s->rest) end = s->rest;
    if (end < atomic_load_explicit(&s->soonest, memory_order_relaxed)) atomic_store(&s->soonest, end);
    int64_t least = atomic_load(&t->soonest);
    while (end < least && !atomic_compare_exchange_weak(&t->soonest, &least, end)) {}
}

// What a shard counts of its entries, when one comes (1) or goes (-1).
static inline void counted(Table *t, Shard *s, const Item *x, int by) {
    weigh(s, by * weight(x));
    if (x->claim) s->claims += by;
    else if (timed(x)) {
        times(t, s, by);
        if (by > 0) ends_soon(t, s, x);
    }
}

// Takes slot i out. The entries after it move back over the hole, so a
// search never has to step over removed ones. Table.held is the caller's.
static Item *take_out(Table *t, Shard *s, int64_t i) {
    Item *x = s->at[i].x;
    int64_t mask = s->cap - 1;
    for (int64_t j = (i + 1) & mask; s->at[j].x; j = (j + 1) & mask) {
        int64_t from = home(s, s->at[j].hash);
        if (((j - from) & mask) < ((j - i) & mask)) continue; // it would land before its place
        s->at[i] = s->at[j];
        i = j;
    }
    s->at[i].x = NULL;
    s->len--;
    counted(t, s, x, -1);
    if (s->lined && !x->claim) line_out(s, x);
    return x;
}

static void grow(Shard *s) {
    Cell *old = s->at;
    int64_t cap = s->cap;
    s->cap = cap ? cap * 2 : 8;
    s->at = calloc((size_t)s->cap, sizeof *s->at);
    if (!s->at) bx_fatal("out of memory");
    for (int64_t k = 0; k < cap; k++) {
        if (!old[k].x) continue;
        int64_t i = home(s, old[k].hash);
        while (s->at[i].x) i = (i + 1) & (s->cap - 1);
        s->at[i] = old[k];
    }
    free(old);
}

// The entry of `key` in its locked shard, unless it has ended or is a claim;
// *i says where it is, or would go.
static Item *live(const Table *t, const Shard *s, int64_t key, uint64_t h, int64_t *i, int64_t *now) {
    *i = place(t, s, key, h);
    Item *x = *i < 0 ? NULL : s->at[*i].x;
    if (!x || x->claim) return NULL;
    if (timed(x)) {
        *now = bx_time_now_ms();
        if (ended(x, *now)) return NULL;
    }
    return x;
}

// What a reader gets of an entry: the whole shared.Found, or its value as an
// optional (a number in a box of its own, or the value itself). `old` is said in
// the copy (not in the entry: others may be copying it).
static void *copied(const Item *x, int whole, int old) {
    if (whole) {
        BxStruct *slot = bx_deep_copy(x->slot);
        slot->f[2] = (void *)(int64_t)old;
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
            x->read = 1;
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

// The same as a shared.Found, with its version. `quiet`: it's no read.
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

// `ms` after `start`; the end of time when that is further away.
static int64_t after(int64_t start, int64_t ms) {
    int64_t t;
    return __builtin_add_overflow(start, ms, &t) ? INT64_MAX : t;
}

// Gives an entry its ends, from `start` on.
static void lasts(Item *x, int64_t start, int64_t ms, int64_t idle, int64_t fresh) {
    x->until = ms ? after(start, ms) : 0;
    x->idle = idle > INT64_MAX / 2 ? INT64_MAX / 2 : idle; // it's added to `last` in many places
    x->fresh = fresh ? after(start, fresh) : 0;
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
    if (x) {
        int before = timed(x);
        lasts(x, bx_time_now_ms(), ms, idle, fresh);
        times(t, s, timed(x) - before);
        if (timed(x)) ends_soon(t, s, x);
    }
    bx_unlock(&s->lock);
    return x != NULL;
}

// From now on, what writes take out is put aside.
void bx_table_follow(void *chan) { atomic_store(&of(chan)->follow, 1); }

// Puts an entry in the line. Called in its shard's lock, so what leaves under
// one key stands there in order. Readers may still be copying it (they have
// it pinned): only fields that are no reader's change here. The table's own
// pin goes with it, until bx_table_aside_take.
static void put_aside(Table *t, Item *x, int why) {
    x->why = (short)why;
    x->next = NULL;
    bx_lock(&t->aside_lock);
    if (t->aside) {
        t->aside_end->next = x;
    } else {
        t->aside = x;
        atomic_store_explicit(&t->news, 1, memory_order_release);
    }
    t->aside_end = x;
    bx_unlock(&t->aside_lock);
}

// Is there something to look at: entries put aside since there were none, or
// entries with a time where there were none? Says so once; always after
// bx_table_alarm.
int64_t bx_table_news(void *chan) {
    Table *t = of(chan);
    if (atomic_load_explicit(&t->alarm, memory_order_relaxed)) return 1;
    return atomic_load_explicit(&t->news, memory_order_relaxed) &&
           atomic_exchange_explicit(&t->news, 0, memory_order_acquire);
}

void bx_table_alarm(void *chan) { atomic_store(&of(chan)->alarm, 1); }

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

// Why entry `id` left: REPLACED, ENDED or EVICTED.
int64_t bx_table_aside_why(void *chan, int64_t id) {
    Table *t = of(chan);
    bx_lock(&t->aside_lock);
    int64_t why = id == t->aside_taken + 1 && t->aside ? t->aside->why : REPLACED;
    bx_unlock(&t->aside_lock);
    return why;
}

// Takes entry `id` out of the line: its shared.Found. NULL when another process took it.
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
    void *copy = copied(x, 1, 0);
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

// Nothing in this entry refers to anything: an Int, a Float or a Bool under
// an Int.
static inline int plain(int refs, const BxStruct *slot) { return !refs && !slot->h.desc->refmask; }

// A full table frees an entry for each one that comes. A plain one is written
// over instead: all entries of a table have the same size then.
static Item *reused(Shard *s, const BxStruct *slot) {
    if (!atomic_load_explicit(&s->spare, memory_order_relaxed)) return NULL;
    Item *x = atomic_exchange_explicit(&s->spare, NULL, memory_order_acquire);
    if (!x) return NULL;
    BxStruct *mine = x->slot;
    int64_t size = x->size;
    memset(x, 0, sizeof *x);
    mine->f[0] = slot->f[0];
    x->slot = mine;
    x->size = size;
    return x;
}

// A new entry, not in the table yet.
static Item *item(Table *t, int refs, int64_t key, void *slot) {
    uint64_t hash = bx_hash_key(refs, key);
    Item *x = plain(refs, slot) ? reused(shard_of(t, hash), slot) : NULL;
    if (x) {
        x->key = key;
    } else {
        if (bx_holds_open(slot)) bx_panic_msg("a connection or an open file can't be in a shared table: it belongs to one process");
        int64_t before = bx_turn_used();
        x = calloc(1, sizeof *x);
        if (!x) bx_fatal("out of memory");
        x->key = refs ? (int64_t)bx_deep_copy((void *)key) : key;
        x->slot = bx_deep_copy(slot);
        x->size = bx_turn_used() - before;
        bx_turn_move(x->size);
        if (refs) bx_own_give((void *)x->key);
        bx_own_give(x->slot);
    }
    x->hash = hash;
    atomic_init(&x->pins, 1);
    return x;
}

// What a write takes out, to be freed after unlocking.
typedef struct {
    Item *at[LOOK + 2];
    int n;
} Gone;

// `x` left its shard, still locked.
static void leaves(Table *t, Shard *s, Item *x, int why, Gone *gone) {
    if (!x->claim) {
        s->ended += why == ENDED;
        s->evicted += why == EVICTED;
        if (atomic_load_explicit(&t->follow, memory_order_acquire)) {
            put_aside(t, x, why);
            return;
        }
    }
    gone->at[gone->n++] = x;
}

static void let_go(Shard *s, Gone *gone, int refs) {
    while (gone->n) {
        Item *x = gone->at[--gone->n], *none = NULL;
        // Nobody reads it, and nobody will: it's out of the table.
        if (plain(refs, x->slot) && atomic_load_explicit(&x->pins, memory_order_acquire) == 1 &&
            !atomic_load_explicit(&s->spare, memory_order_relaxed) &&
            atomic_compare_exchange_strong_explicit(&s->spare, &none, x, memory_order_release, memory_order_relaxed))
            continue;
        unpin(x, refs);
    }
}

// Puts `x` where place() said, over nothing.
static void insert(Table *t, Shard *s, Item *x, int64_t i) {
    if ((s->len + 1) * 2 > s->cap) { // half full at most: short searches
        grow(s);
        i = place(t, s, x->key, x->hash);
    }
    s->at[i] = (Cell){x->hash, x};
    s->len++;
}

// Whether the first in line of the locked shard may leave. One that was read
// goes to the end instead, while there are chances left.
static int leaves_next(Table *t, Shard *s, int64_t *chances, int64_t now) {
    Item *x = s->first;
    if (!x->read || *chances <= 0 || (timed(x) && ended(x, now))) return 1;
    --*chances;
    x->read = 0;
    line_out(s, x);
    line_end(t, s, x);
    return 0;
}

static void evict_first(Table *t, Shard *s, int64_t now, Gone *gone) {
    Item *x = s->first;
    int64_t i = home(s, x->hash);
    while (s->at[i].x != x) i = (i + 1) & (s->cap - 1);
    take_out(t, s, i);
    leaves(t, s, x, timed(x) && ended(x, now) ? ENDED : EVICTED, gone);
}

// Takes one entry out: the oldest that wasn't read, of all shards. No shard is
// locked. False: there's none.
static int evict(Table *t) {
    int64_t chances = atomic_load_explicit(&t->chances, memory_order_relaxed);
    while (1) {
        Shard *s = NULL;
        int64_t least = NOBODY;
        for (int k = 0; k < SHARDS; k++) {
            int64_t n = atomic_load_explicit(&t->shard[k].oldest, memory_order_relaxed);
            if (n < least) {
                least = n;
                s = &t->shard[k];
            }
        }
        if (!s) return 0;

        Gone gone = {.n = 0};
        bx_lock(&s->lock);
        int64_t now = s->timed ? bx_time_now_ms() : 0;
        int out = s->first && leaves_next(t, s, &chances, now);
        if (out) {
            evict_first(t, s, now, &gone);
            atomic_fetch_sub_explicit(&t->held, 1, memory_order_relaxed);
        }
        bx_unlock(&s->lock);
        let_go(s, &gone, texts(t));
        if (out) return 1;
    }
}

static int full(Table *t, int64_t more) {
    int64_t limit = atomic_load_explicit(&t->limit, memory_order_relaxed);
    return limit && atomic_load_explicit(&t->held, memory_order_relaxed) + more > limit;
}

static int64_t sweep(Table *t, Shard *s, int all, int refs);

// Is there an entry that has ended, as far as anybody knows?
static int some_ended(Table *t) {
    int64_t soonest = atomic_load_explicit(&t->soonest, memory_order_relaxed);
    return soonest != NOBODY && bx_time_now_ms() >= soonest;
}

// Frees what has ended, so that nothing else has to leave. No shard is locked.
static void free_ended(Table *t) {
    atomic_store(&t->soonest, NOBODY); // whoever writes meanwhile says it again
    int64_t least = NOBODY, now = bx_time_now_ms();
    for (int k = 0; k < SHARDS; k++) {
        Shard *s = &t->shard[k];
        if (now >= atomic_load(&s->soonest)) sweep(t, s, 0, texts(t));
        int64_t soonest = atomic_load(&s->soonest);
        if (soonest < least) least = soonest;
    }
    int64_t there = atomic_load(&t->soonest);
    while (least < there && !atomic_compare_exchange_weak(&t->soonest, &there, least)) {}
}

// At most `limit` entries from now on (0: any number). When room is needed, up
// to `chances` that were read may be passed over; 0: the one that came first
// leaves, whatever was read or written since.
void bx_table_limit(void *chan, int64_t limit, int64_t chances) {
    bx_sim_yield();
    Table *t = of(chan);
    // Later than any stamp a big table gave (line_end).
    int64_t stamp = atomic_load(&t->stamp);
    for (int k = 0; k < SHARDS; k++) {
        int64_t n = __atomic_load_n(&t->shard[k].version, __ATOMIC_RELAXED);
        if (n >= stamp) stamp = n + 1;
    }
    atomic_store(&t->stamp, stamp);
    atomic_store(&t->chances, chances);
    atomic_store(&t->limit, limit);

    for (int k = 0; k < SHARDS; k++) {
        Shard *s = &t->shard[k];
        bx_lock(&s->lock);
        if (!s->lined) {
            s->lined = 1;
            for (int64_t i = 0; i < s->cap; i++)
                if (s->at[i].x && !s->at[i].x->claim) line_end(t, s, s->at[i].x);
            atomic_fetch_add(&t->held, s->len - s->claims);
        }
        bx_unlock(&s->lock);
    }
    if (full(t, 0) && some_ended(t)) free_ended(t);
    while (full(t, 0) && evict(t)) {}
}

// Looks at so many slots of a locked shard for entries that have ended.
static void tidy(Table *t, Shard *s, int slots, int64_t *now, Gone *gone) {
    if (!s->timed && !s->claims) return;
    if (!*now) *now = bx_time_now_ms();
    for (int n = 0; n < slots; n++) {
        s->look = (s->look + 1) & (s->cap - 1);
        Item *y = s->at[s->look].x;
        if (!y || !timed(y) || !ended(y, *now)) continue;
        take_out(t, s, s->look);
        if (s->lined && !y->claim) atomic_fetch_sub_explicit(&t->held, 1, memory_order_relaxed);
        leaves(t, s, y, ENDED, gone);
    }
}

// The write of bx_table_put, when it's a number over a number: the new one is
// written where the old one is, and nothing is copied or freed. Gives what
// bx_table_put gives, or -1 when it can't be done here.
static int64_t in_place(Table *t, int refs, int64_t key, const BxStruct *slot, int64_t ms, int64_t idle, int64_t fresh) {
    int64_t was = (int64_t)slot->f[1], i, now = 0;
    uint64_t h = bx_hash_key(refs, key);
    Shard *s = shard_of(t, h);
    int64_t start = ms > 0 || idle || fresh ? bx_time_now_ms() : 0;
    Gone gone = {.n = 0};
    bx_lock(&s->lock);
    Item *x = live(t, s, key, h, &i, &now);
    // Who follows the table is told of the old value: it needs an entry. And
    // a large one (its key counts) is copied by readers without the lock: it
    // can't change under them.
    if (!x || x->size > SMALL || atomic_load_explicit(&t->follow, memory_order_acquire)) {
        bx_unlock(&s->lock);
        return -1;
    }
    if (was >= 0 && was != (int64_t)x->slot->f[1]) {
        bx_unlock(&s->lock);
        return 0;
    }
    int before = timed(x);
    if (ms >= 0) lasts(x, start, ms, idle, fresh);
    else x->last = now;
    times(t, s, timed(x) - before);
    if (timed(x)) ends_soon(t, s, x);
    int64_t version = s->version + SHARDS;
    __atomic_store_n(&s->version, version, __ATOMIC_RELAXED);
    x->slot->f[0] = slot->f[0];
    x->slot->f[1] = (void *)version;
    x->read = 0;
    if (s->lined && atomic_load_explicit(&t->chances, memory_order_relaxed)) {
        line_out(s, x);
        line_end(t, s, x);
    }
    // It adds no entry, so one slot is enough.
    if (!now) now = start;
    tidy(t, s, 1, &now, &gone);
    bx_unlock(&s->lock);
    let_go(s, &gone, refs);
    return version;
}

// Writes a copy of `slot` under `key`, for `ms` (0: no end; -1: with the ends
// of the entry it's written over), until nobody reads it for `idle` ms (0: no
// such end), old after `fresh` ms (0: never). The version in `slot` says over
// what: -1 whatever is there, 0 only if nothing is, else only that version (an
// entry's, or a claim's).
// Gives the new version; 0: not written, -1: tell what keys are first, then
// ask again; -1 - version: written over a claim that somebody waits for.
int64_t bx_table_put(void *chan, int64_t key, void *slot, int64_t ms, int64_t idle, int64_t fresh) {
    bx_sim_yield();
    int64_t was = (int64_t)((BxStruct *)slot)->f[1]; // not a parameter: C gets six at most
    Table *t = of(chan);
    int refs = atomic_load_explicit(&t->keys, memory_order_relaxed);
    if (refs == UNTOLD) return -1;
    if (was && plain(0, slot)) {
        int64_t done = in_place(t, refs, key, slot, ms, idle, fresh);
        if (done >= 0) return done;
    }
    Item *x = item(t, refs, key, slot);
    int64_t now = 0;
    if (ms > 0 || idle || fresh) {
        now = bx_time_now_ms();
        lasts(x, now, ms > 0 ? ms : 0, idle, fresh);
    }

    Gone gone = {.n = 0};
    Shard *s = shard_of(t, x->hash);
    int64_t i;
    Item *old, *there;
    for (int room = 1, looked = 0;;) {
        bx_lock(&s->lock);
        old = live(t, s, key, x->hash, &i, &now);
        there = i < 0 ? NULL : s->at[i].x; // `old`, one that has ended, or a claim
        int64_t version = old || (there && there->claim && was) ? (int64_t)there->slot->f[1] : 0;
        if (was >= 0 && was != version) {
            bx_unlock(&s->lock);
            unpin(x, refs);
            return 0;
        }
        // What has ended makes room first. Then, in a small table, the next in line of
        // whichever shard.
        if (!room || !s->lined || (there && !there->claim) || !full(t, 1)) break;
        int past = !looked && some_ended(t);
        if (!past && !small(t)) break;
        bx_unlock(&s->lock);
        looked = 1;
        if (past) free_ended(t);
        else room = evict(t);
    }
    if (old) x->reads = old->reads;
    if (ms < 0 && old) {
        x->until = old->until;
        x->idle = old->idle;
        x->fresh = old->fresh;
        x->last = now;
    }
    int64_t version = s->version + SHARDS;
    __atomic_store_n(&s->version, version, __ATOMIC_RELAXED); // read without the lock: bx_table_count
    x->slot->f[1] = (void *)version;
    int wanted = there && there->claim == WANTED && was == (int64_t)there->slot->f[1];
    int over = 0; // the table may hold one too many

    if (there) s->at[i].x = x;
    else insert(t, s, x, i);
    counted(t, s, x, 1);
    if (there) counted(t, s, there, -1); // after, or one with a time would be news again
    if (s->lined) {
        if (there && !there->claim) {
            // (One that had ended has lost its place: this is another entry.)
            if (!old || atomic_load_explicit(&t->chances, memory_order_relaxed)) {
                line_out(s, there);
                line_end(t, s, x);
            } else {
                line_same(s, there, x);
            }
        } else {
            if (full(t, 1) && s->first) {
                if (s->timed && !now) now = bx_time_now_ms();
                int64_t chances = atomic_load_explicit(&t->chances, memory_order_relaxed);
                while (!leaves_next(t, s, &chances, now)) {}
                evict_first(t, s, now, &gone);
            } else {
                atomic_fetch_add_explicit(&t->held, 1, memory_order_relaxed);
                over = full(t, 0);
            }
            line_end(t, s, x);
        }
    }
    if (there) leaves(t, s, there, old ? REPLACED : ENDED, &gone);

    tidy(t, s, LOOK, &now, &gone);
    bx_unlock(&s->lock);
    let_go(s, &gone, refs);
    while (over && full(t, 0) && evict(t)) {} // two came at once
    return wanted ? -1 - version : version;
}

// Claims `key`, which has no entry, for whoever is in `slot`, for `ms`. Gives
// the claim's version; 0: there's an entry, or another claim, -1: tell what
// keys are first, then ask again.
int64_t bx_table_claim(void *chan, int64_t key, void *slot, int64_t ms) {
    bx_sim_yield();
    Table *t = of(chan);
    int refs = atomic_load_explicit(&t->keys, memory_order_relaxed);
    if (refs == UNTOLD) return -1;
    Item *x = item(t, refs, key, slot);
    x->claim = CLAIMED;
    int64_t i, now = bx_time_now_ms();
    x->until = after(now, ms);

    Gone gone = {.n = 0};
    Shard *s = shard_of(t, x->hash);
    bx_lock(&s->lock);
    Item *there = live(t, s, key, x->hash, &i, &now);
    if (!there && i >= 0) there = s->at[i].x && !ended(s->at[i].x, now) ? s->at[i].x : NULL;
    if (there) {
        bx_unlock(&s->lock);
        unpin(x, refs);
        return 0;
    }
    int64_t version = s->version + SHARDS;
    __atomic_store_n(&s->version, version, __ATOMIC_RELAXED);
    __atomic_store_n(&s->claimed, s->claimed + 1, __ATOMIC_RELAXED);
    x->slot->f[1] = (void *)version;
    Item *past = i < 0 ? NULL : s->at[i].x; // it has ended
    if (past) {
        counted(t, s, past, -1);
        s->at[i].x = x;
        if (s->lined && !past->claim) {
            line_out(s, past);
            atomic_fetch_sub_explicit(&t->held, 1, memory_order_relaxed);
        }
        leaves(t, s, past, ENDED, &gone);
    } else {
        insert(t, s, x, i);
    }
    counted(t, s, x, 1);
    bx_unlock(&s->lock);
    let_go(s, &gone, refs);
    return version;
}

// Who claimed `key`, with the claim's version, or NULL. From now on the claim
// is wanted: whoever fulfils it hears that somebody waits.
void *bx_table_claimed(void *chan, int64_t key) {
    bx_sim_yield();
    Table *t = of(chan);
    uint64_t h = bx_hash_key(texts(t), key);
    Shard *s = shard_of(t, h);
    void *copy = NULL;
    bx_lock(&s->lock);
    int64_t i = place(t, s, key, h);
    Item *x = i < 0 ? NULL : s->at[i].x;
    if (x && x->claim && !ended(x, bx_time_now_ms())) {
        x->claim = WANTED;
        copy = bx_deep_copy(x->slot);
    }
    bx_unlock(&s->lock);
    return copy;
}

// Takes the entry of `key` out of its shard, or NULL. `was`: -1 whichever is
// there, else only that version, and then also when it has ended. A claim goes
// too, but isn't an entry that was there, unless `was` is its own version.
static Item *out(Table *t, int64_t key, int64_t was) {
    bx_sim_yield();
    uint64_t h = bx_hash_key(texts(t), key);
    Shard *s = shard_of(t, h);
    int64_t i, now;
    Item *claim = NULL;
    bx_lock(&s->lock);
    Item *x = live(t, s, key, h, &i, &now);
    Item *there = i < 0 ? NULL : s->at[i].x;
    if (was >= 0) x = there && was == (int64_t)there->slot->f[1] ? there : NULL;
    else if (there && there->claim) claim = there;
    if (x || claim) {
        take_out(t, s, i);
        if (s->lined && !there->claim) atomic_fetch_sub_explicit(&t->held, 1, memory_order_relaxed);
    }
    bx_unlock(&s->lock);
    if (claim) unpin(claim, texts(t));
    return x;
}

// Takes `key` out, and gives its value, or NULL.
void *bx_table_pull(void *chan, int64_t key, int64_t was) {
    Table *t = of(chan);
    Item *x = out(t, key, was);
    if (!x) return NULL;
    void *copy = x->claim ? NULL : copied(x, 0, 0); // a claim has no value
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

// The same for one shard, which isn't locked.
static int64_t sweep(Table *t, Shard *s, int all, int refs) {
    bx_lock(&s->lock);
    if (!all && !s->timed && !s->claims) {
        atomic_store(&s->soonest, NOBODY);
        bx_unlock(&s->lock);
        return 0;
    }
    // The shard gets new slots: freeing happens without the lock.
    Cell *at = s->at;
    int64_t cap = s->cap, now = bx_time_now_ms();
    int64_t over = 0, claims = 0, soonest = NOBODY;
    for (int64_t i = 0; i < cap; i++) {
        const Item *x = at[i].x;
        if (!x) continue;
        if (all || (timed(x) && ended(x, now))) {
            over++;
            claims += x->claim != 0;
        } else if (!x->claim) {
            if (x->until && x->until < soonest) soonest = x->until;
            if (x->idle && x->last + x->idle < soonest) soonest = x->last + x->idle;
        }
    }
    // A large shard isn't gone through at every millisecond in which something ends: that
    // would be all it does.
    s->rest = now + cap / 64;
    atomic_store(&s->soonest, soonest < s->rest ? s->rest : soonest);
    if (!over) {
        bx_unlock(&s->lock);
        return 0;
    }
    s->at = calloc((size_t)cap, sizeof *s->at);
    if (!s->at) bx_fatal("out of memory");
    s->len -= over;
    int follow = !all && atomic_load_explicit(&t->follow, memory_order_acquire);
    for (int64_t i = 0; i < cap; i++) {
        Item *x = at[i].x;
        if (!x) continue;
        if (all || (timed(x) && ended(x, now))) {
            counted(t, s, x, -1);
            if (x->claim) continue;
            if (s->lined) line_out(s, x);
            s->ended += !all;
            if (!follow) continue;
            put_aside(t, x, ENDED);
        } else {
            int64_t j = home(s, x->hash);
            while (s->at[j].x) j = (j + 1) & (cap - 1);
            s->at[j] = at[i];
        }
        at[i].x = NULL;
    }
    if (s->lined) atomic_fetch_sub_explicit(&t->held, over - claims, memory_order_relaxed);
    bx_unlock(&s->lock);
    for (int64_t i = 0; i < cap; i++)
        if (at[i].x) unpin(at[i].x, refs);
    free(at);
    return over - claims;
}

// Takes out the entries that have ended, or all of them: how many. Those that
// have ended are put aside when somebody follows.
int64_t bx_table_clean(void *chan, int64_t all) {
    bx_sim_yield();
    Table *t = of(chan);
    if (untold(t)) return 0;
    int64_t n = 0;
    for (int k = 0; k < SHARDS; k++) n += sweep(t, &t->shard[k], all != 0, texts(t));
    return n;
}

// The keys of the entries that haven't ended, shard by shard: what is written
// meanwhile may be in it or not.
void *bx_table_keys(void *chan) {
    bx_sim_yield();
    Table *t = of(chan);
    int nothing = untold(t);
    int refs = texts(t);
    BxList *l = bx_list_new(refs, 0);
    if (nothing) return l;
    for (int k = 0; k < SHARDS; k++) {
        Shard *s = &t->shard[k];
        bx_lock(&s->lock);
        int64_t now = bx_time_now_ms();
        for (int64_t i = 0; i < s->cap; i++) {
            Item *x = s->at[i].x;
            if (x && !x->claim && !(timed(x) && ended(x, now))) bx_list_push(l, refs ? bx_deep_copy((void *)x->key) : (void *)x->key, refs);
        }
        bx_unlock(&s->lock);
    }
    return l;
}

typedef struct {
    int64_t read, stamp;
    Item *x;
} Place;

static int earlier(const void *a, const void *b) {
    const Place *x = a, *y = b;
    if (x->read != y->read) return x->read < y->read ? -1 : 1;
    return x->stamp < y->stamp ? -1 : x->stamp > y->stamp;
}

// The keys that would leave first, at most `most` of them (0: all).
void *bx_table_leaving(void *chan, int64_t most) {
    bx_sim_yield();
    Table *t = of(chan);
    if (untold(t)) return bx_list_new(0, 0);
    int refs = texts(t);
    int reads = atomic_load(&t->chances) > 0;
    Place *line = NULL;
    int64_t n = 0, cap = 0;
    for (int k = 0; k < SHARDS; k++) {
        Shard *s = &t->shard[k];
        bx_lock(&s->lock);
        if (n + s->len > cap) {
            cap = (n + s->len) * 2;
            line = realloc(line, (size_t)cap * sizeof *line);
            if (!line) bx_fatal("out of memory");
        }
        int64_t now = s->timed ? bx_time_now_ms() : 0;
        for (Item *x = s->first; x; x = x->next) {
            if (timed(x) && ended(x, now)) continue;
            atomic_fetch_add_explicit(&x->pins, 1, memory_order_relaxed);
            line[n++] = (Place){reads && x->read, x->stamp, x};
        }
        bx_unlock(&s->lock);
    }
    if (n) qsort(line, (size_t)n, sizeof *line, earlier);
    BxList *l = bx_list_new(refs, 0);
    for (int64_t i = 0; i < n; i++) {
        Item *x = line[i].x;
        if (!most || i < most) bx_list_push(l, refs ? bx_deep_copy((void *)x->key) : (void *)x->key, refs);
        unpin(x, refs);
    }
    free(line);
    return l;
}

// 0: how many entries haven't ended; 1: reads that found one; 2: that didn't;
// 3: writes; 4: what all entries take; 5: how many a limit took out; 6: how
// many had ended when they were taken out; 7: how many have a time. A program may ask for 3 and 4 at
// each write, so they take no lock.
int64_t bx_table_count(void *chan, int64_t what) {
    Table *t = of(chan);
    int64_t n = 0;
    for (int k = 0; k < SHARDS; k++) {
        Shard *s = &t->shard[k];
        if (what == 3 || what == 4) {
            if (what == 3) n += __atomic_load_n(&s->version, __ATOMIC_RELAXED) / SHARDS - __atomic_load_n(&s->claimed, __ATOMIC_RELAXED);
            else n += __atomic_load_n(&s->bytes, __ATOMIC_RELAXED);
            continue;
        }
        bx_lock(&s->lock);
        if (what) {
            n += what == 1 ? s->hits : what == 2 ? s->misses : what == 5 ? s->evicted : what == 6 ? s->ended : s->timed;
        } else if (!s->timed) {
            n += s->len - s->claims;
        } else {
            int64_t now = bx_time_now_ms();
            for (int64_t i = 0; i < s->cap; i++) {
                Item *x = s->at[i].x;
                n += x && !x->claim && !(timed(x) && ended(x, now));
            }
        }
        bx_unlock(&s->lock);
    }
    return n;
}
