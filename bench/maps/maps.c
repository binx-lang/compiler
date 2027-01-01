// The maps.bx work in C. C has no hash map in its standard library, so this
// is a small hand-written one (open addressing, linear probing), as a C
// program would carry. Lookups build the "key-N" string each time, like the
// other versions.
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

// ---- Int keys -> Int values
typedef struct { int64_t key, val; uint8_t state; } ISlot;  // 0 empty, 1 full, 2 removed
typedef struct { ISlot *s; size_t cap, len, used; } IMap;
static size_t ihash(int64_t k) { return (size_t)((uint64_t)k * 0x9E3779B97F4A7C15ull >> 20); }
static void iput(IMap *m, int64_t k, int64_t v);
static void igrow(IMap *m) {
    ISlot *old = m->s; size_t oc = m->cap;
    m->cap = oc ? oc * 2 : 16; m->s = calloc(m->cap, sizeof(ISlot)); m->len = m->used = 0;
    for (size_t i = 0; i < oc; i++) if (old[i].state == 1) iput(m, old[i].key, old[i].val);
    free(old);
}
static void iput(IMap *m, int64_t k, int64_t v) {
    if ((m->used + 1) * 2 > m->cap) igrow(m);
    size_t mask = m->cap - 1, i = ihash(k) & mask, tomb = SIZE_MAX;
    for (;; i = (i + 1) & mask) {
        ISlot *s = &m->s[i];
        if (s->state == 0) break;
        if (s->state == 2) { if (tomb == SIZE_MAX) tomb = i; continue; }
        if (s->key == k) { s->val = v; return; }
    }
    if (tomb != SIZE_MAX) i = tomb; else m->used++;
    m->s[i] = (ISlot){k, v, 1}; m->len++;
}
static ISlot *ifind(IMap *m, int64_t k) {
    size_t mask = m->cap - 1;
    for (size_t i = ihash(k) & mask;; i = (i + 1) & mask) {
        ISlot *s = &m->s[i];
        if (s->state == 0) return NULL;
        if (s->state == 1 && s->key == k) return s;
    }
}
static void iremove(IMap *m, int64_t k) { ISlot *s = ifind(m, k); if (s) { s->state = 2; m->len--; } }

static int64_t ints(void) {
    IMap m = {0};
    int64_t x = 1;
    for (int64_t i = 0; i < 1000000; i++) { x = (x * 1103515245 + 12345) % 2147483648; iput(&m, x, i); }
    int64_t hits = 0, y = 1;
    for (int64_t i = 0; i < 10000000; i++) {
        y = (y * 1103515245 + 12345) % 2147483648;
        ISlot *s;
        if (i % 2 == 0) { s = ifind(&m, y); hits += s ? s->val : 0; }
        else { s = ifind(&m, i); hits += s ? s->val : 1; }
        hits %= 1000000007;
    }
    int64_t z = 1;
    for (int64_t i = 0; i < 500000; i++) { z = (z * 1103515245 + 12345) % 2147483648; iremove(&m, z); }
    return hits + (int64_t)m.len;
}

// ---- String keys -> Int values
typedef struct { char *key; uint64_t h; int64_t val; } SSlot;
typedef struct { SSlot *s; size_t cap, len; } SMap;
static uint64_t shash(const char *p) {
    uint64_t h = 1469598103934665603ull;
    for (; *p; p++) h = (h ^ (uint8_t)*p) * 1099511628211ull;
    return h;
}
static void sput(SMap *m, char *k, int64_t v);
static void sgrow(SMap *m) {
    SSlot *old = m->s; size_t oc = m->cap;
    m->cap = oc ? oc * 2 : 16; m->s = calloc(m->cap, sizeof(SSlot)); m->len = 0;
    for (size_t i = 0; i < oc; i++) if (old[i].key) sput(m, old[i].key, old[i].val);
    free(old);
}
static void sput(SMap *m, char *k, int64_t v) {  // takes ownership of k
    if ((m->len + 1) * 2 > m->cap) sgrow(m);
    uint64_t h = shash(k);
    size_t mask = m->cap - 1;
    for (size_t i = h & mask;; i = (i + 1) & mask) {
        SSlot *s = &m->s[i];
        if (!s->key) { *s = (SSlot){k, h, v}; m->len++; return; }
        if (s->h == h && strcmp(s->key, k) == 0) { s->val = v; free(k); return; }
    }
}
static SSlot *sfind(SMap *m, const char *k) {
    uint64_t h = shash(k);
    size_t mask = m->cap - 1;
    for (size_t i = h & mask;; i = (i + 1) & mask) {
        SSlot *s = &m->s[i];
        if (!s->key) return NULL;
        if (s->h == h && strcmp(s->key, k) == 0) return s;
    }
}
static int64_t strings(void) {
    SMap m = {0};
    char buf[32];
    for (int64_t i = 0; i < 200000; i++) { snprintf(buf, sizeof buf, "key-%lld", (long long)i); sput(&m, strdup(buf), i); }
    int64_t total = 0;
    for (int64_t round = 0; round < 5; round++)
        for (int64_t i = 0; i < 200000; i++) {
            snprintf(buf, sizeof buf, "key-%lld", (long long)(i + round));
            SSlot *s = sfind(&m, buf);
            total += s ? s->val : 0;
        }
    return total + (int64_t)m.len;
}

int main(void) {
    printf("%lld\n", (long long)ints());
    printf("%lld\n", (long long)strings());
    return 0;
}
