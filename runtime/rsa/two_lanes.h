// two_lanes.h: RSA with a private key whose two primes have WORDS * 64 bits each. Both
// halves of the work are done at once, one in each lane of a NEON register.
// Included once for each size, with WORDS, L (limbs, a multiple of 4), B (bits of a limb),
// DOUBLE and SQUARE (see `ready`) and CROWDED (columns that need `relieve`).

#define Two NAME(Two)
#define Mod NAME(Mod)
#define settle NAME(settle)
#define rows NAME(rows)
#define clear NAME(clear)
#define settle4 NAME(settle4)
#define product4 NAME(product4)
#define square4 NAME(square4)
#define reduce4 NAME(reduce4)
#define relieve NAME(relieve)
#define mul_in NAME(mul_in)
#define sqr_in NAME(sqr_in)
#define mul NAME(mul)
#define sqr NAME(sqr)
#define pick NAME(pick)
#define put NAME(put)
#define take NAME(take)
#define Key NAME(Key)
#define ready NAME(ready)
#define enter NAME(enter)
#define digit NAME(digit)
#define Work NAME(Work)
#define raw NAME(raw)
#define whole NAME(whole)

typedef struct { _Alignas(16) uint32_t v[L + 2 * PAD][2]; } Two;   // v[PAD + limb][lane]
typedef struct { Two n, inv, rr; } Mod;                            // inv: four limbs of -1/n mod 2^(4B)


// Two rounds of carries, all limbs at once: each ends below 2^B + 2^7. Gives what
// leaves at the top.
static inline Wide settle(const Wide *t, Two *r) {
    const Wide m = vdupq_n_u64(MASK);
    Wide c = vdupq_n_u64(0), d = c;
    for (int j = 0; j < L; j += 2) {
        Wide t0 = t[j], t1 = t[j + 1];
        Wide x0 = vsraq_n_u64(vandq_u64(t0, m), c, B), x1 = vsraq_n_u64(vandq_u64(t1, m), t0, B);
        Wide y0 = vsraq_n_u64(vandq_u64(x0, m), d, B), y1 = vsraq_n_u64(vandq_u64(x1, m), x0, B);
        c = t1; d = x1;
        vst1q_u32(LIMB(r, j), vuzp1q_u32(vreinterpretq_u32_u64(y0), vreinterpretq_u32_u64(y1)));
    }
    return vaddq_u64(vshrq_n_u64(c, B), vshrq_n_u64(d, B));
}

/* t[j] += x[0] * b[j] + x[1] * b[j-1] + x[2] * b[j-2] + x[3] * b[j-3], for the columns
   from `from` (where b's limbs before it don't count) to L + 3. The first two columns and
   the last four have fewer products. */
static inline __attribute__((always_inline)) void rows(Wide *t, const uint32x2_t x[4], const Two *b, int from) {
    const uint32x4_t x0 = vcombine_u32(x[0], x[0]), x1 = vcombine_u32(x[1], x[1]);
    const uint32x4_t x2 = vcombine_u32(x[2], x[2]), x3 = vcombine_u32(x[3], x[3]);
    uint32x4_t b0 = vld1q_u32(LIMB(b, from)), b1 = vdupq_n_u32(0), b2 = b0, b3 = vextq_u32(b1, b0, 2);
    t[from] = vmlal_u32(t[from], vget_low_u32(b0), x[0]);
    t[from + 1] = high(high(t[from + 1], b0, x0), b3, x1);
    for (int j = from + 2; j < L; j += 2) {
        b0 = vld1q_u32(LIMB(b, j));
        b1 = vextq_u32(b2, b0, 2);
        Wide u = t[j], w = t[j + 1];
        u = vmlal_u32(u, vget_low_u32(b0), x[0]);
        w = high(w, b0, x0);
        u = vmlal_u32(u, vget_low_u32(b1), x[1]);
        w = high(w, b1, x1);
        u = vmlal_u32(u, vget_low_u32(b2), x[2]);
        w = high(w, b2, x2);
        u = vmlal_u32(u, vget_low_u32(b3), x[3]);
        w = high(w, b3, x3);
        t[j] = u;
        t[j + 1] = w;
        b2 = b0;
        b3 = b1;
    }
    b1 = vextq_u32(b2, vdupq_n_u32(0), 2);
    t[L] = vmlal_u32(vmlal_u32(vmlal_u32(t[L], vget_low_u32(b1), x[1]), vget_low_u32(b2), x[2]), vget_low_u32(b3), x[3]);
    t[L + 1] = high(high(t[L + 1], b2, x2), b3, x3);
    t[L + 2] = vmlal_u32(t[L + 2], vget_low_u32(b1), x[3]);
}

ALONE void clear(Wide *t, int n) { memset(t, 0, sizeof(Wide) * (size_t)n); }

// Two rounds of carries for four columns, what leaves at the top is dropped.
static inline __attribute__((always_inline)) void settle4(uint32x2_t r[4], const Wide s[4]) {
    const Wide m = vdupq_n_u64(MASK);
    Wide x0 = vandq_u64(s[0], m), x1 = vsraq_n_u64(vandq_u64(s[1], m), s[0], B), x2 = vsraq_n_u64(vandq_u64(s[2], m), s[1], B), x3 = vsraq_n_u64(vandq_u64(s[3], m), s[2], B);
    r[0] = vmovn_u64(x0);
    r[1] = vmovn_u64(vandq_u64(x1, m));
    r[2] = vmovn_u64(vsraq_n_u64(vandq_u64(x2, m), x1, B));
    r[3] = vmovn_u64(vsraq_n_u64(vandq_u64(x3, m), x2, B));
}

// One block of a product, and of a square.
static inline __attribute__((always_inline)) void product4(Wide *t, const Two *a, const Two *b, int i) { FOUR(x, a, i); rows(t + i, x, b, 0); }
static inline __attribute__((always_inline)) void square4(Wide *t, const Two *a, int i) {
    FOUR(x, a, i);
    const uint32x2_t d[4] = {vshl_n_u32(x[0], 1), vshl_n_u32(x[1], 1), vshl_n_u32(x[2], 1), vshl_n_u32(x[3], 1)};
    Wide *u = t + 2 * i;
    u[0] = vmlal_u32(u[0], x[0], x[0]);
    u[1] = vmlal_u32(u[1], d[0], x[1]);
    u[2] = vmlal_u32(vmlal_u32(u[2], d[0], x[2]), x[1], x[1]);
    u[3] = vmlal_u32(vmlal_u32(u[3], d[0], x[3]), d[1], x[2]);
    u[4] = vmlal_u32(vmlal_u32(u[4], d[1], x[3]), x[2], x[2]);
    u[5] = vmlal_u32(u[5], d[2], x[3]);
    u[6] = vmlal_u32(u[6], x[3], x[3]);
    if (i + 4 < L) rows(t + i, d, a, i + 4);
}
/* One block of the reduction. q makes the four lowest columns a multiple of 2^(4B);
   then only their carry is needed. It's a whole number, and the two highest of the four
   give it but for less than 2^-20: adding a half and cutting is exact. */
static inline __attribute__((always_inline)) void reduce4(Wide *t, const Mod *md, int i) {
    FOUR(v, &md->inv, 0);
    Wide *s = t + i;
    uint32x2_t l[4], q[4];
    settle4(l, s);
    const Wide p[4] = {
        vmull_u32(l[0], v[0]),
        vmlal_u32(vmull_u32(l[1], v[0]), l[0], v[1]),
        vaddq_u64(vmlal_u32(vmull_u32(l[2], v[0]), l[1], v[1]), vmull_u32(l[0], v[2])),
        vaddq_u64(vmlal_u32(vmull_u32(l[3], v[0]), l[2], v[1]), vmlal_u32(vmull_u32(l[0], v[3]), l[1], v[2]))};
    settle4(q, p);
    rows(s, q, &md->n, 0);
    s[4] = vaddq_u64(s[4], vshrq_n_u64(vaddq_u64(vsraq_n_u64(s[3], s[2], B), vdupq_n_u64(1u << (B - 1))), B));
}
// A column gets up to 72 products of 2^58, and 64 bits hold 64: half way, the middle ones
// hand their carries on.
static inline __attribute__((always_inline)) void relieve(Wide *t) {
    const Wide m = vdupq_n_u64(MASK);
    Wide before = vdupq_n_u64(0);
    UNROLL
    for (int j = L - 6; j < L + 6; j++) { Wide x = t[j]; t[j] = vsraq_n_u64(vandq_u64(x, m), before, B); before = x; }
    t[L + 6] = vsraq_n_u64(t[L + 6], before, B);
}
/* a * b / R mod n. The reduction's block i needs the columns below i + 4 only, which the
   product's first blocks have finished: taken in turns, one works while the other waits. */
ALONE void mul_in(Two *r, Wide *t, const Two *a, const Two *b, const Mod *md) {
    UNROLL
    for (int i = 0; i < L; i += 4) { product4(t, a, b, i); reduce4(t, md, i); if (CROWDED && i == 16) relieve(t); }
    settle(t + L, r);
}
ALONE void sqr_in(Two *r, Wide *t, const Two *a, const Mod *md) {
    UNROLL
    for (int i = 0; i < L; i += 4) { square4(t, a, i); reduce4(t, md, i); if (CROWDED && i == 16) relieve(t); }
    settle(t + L, r);
}
static void mul(Two *r, const Two *a, const Two *b, const Mod *md) { Wide t[2 * L + 8]; clear(t, 2 * L + 8); mul_in(r, t, a, b, md); }
static void sqr(Two *r, const Two *a, const Mod *md) { Wide t[2 * L + 8]; clear(t, 2 * L + 8); sqr_in(r, t, a, md); }
// Reads the whole table whatever is asked, so the memory touched says nothing.
ALONE void pick(Two *r, const Two *tab, uint32_t dp, uint32_t dq) {
    uint32x4_t acc[L / 2];
    UNROLL
    for (int j = 0; j < L / 2; j++) acc[j] = vdupq_n_u32(0);
    const uint32x4_t want = vreinterpretq_u32_u64(vdupq_n_u64((uint64_t)dq << 32 | dp)), one = vdupq_n_u32(1);
    uint32x4_t at = vdupq_n_u32(0);
    for (int e = 0; e < 32; e++) {
        const uint32x4_t mask = vceqq_u32(want, at);
        UNROLL
        for (int j = 0; j < L / 2; j++) acc[j] = vbslq_u32(mask, vld1q_u32(LIMB(&tab[e], 2 * j)), acc[j]);
        at = vaddq_u32(at, one);
    }
    UNROLL
    for (int j = 0; j < L / 2; j++) vst1q_u32(LIMB(r, 2 * j), acc[j]);
}

// ================================================================ in and out

static void put(Two *t, int lane, const uint64_t *w, int words, int from_bit) {
    for (int j = 0; j < L; j++) {
        const int at = from_bit + j * B, k = at / 64, s = at % 64;
        uint64_t x = 0;
        if (k < words) { x = w[k] >> s; if (s > 64 - B && k + 1 < words) x |= w[k + 1] << (64 - s); }
        LIMB(t, j)[lane] = (uint32_t)x & MASK;
    }
}

// The number of a lane, below n: it comes in below 2n.
static void take(uint64_t *w, const Two *t, int lane, const uint64_t *n) {
    uint64_t wide[WORDS + 3] = {0};
    for (int j = 0; j < L; j++) {
        const int at = j * B, k = at / 64, s = at % 64;
        unsigned __int128 x = (unsigned __int128)LIMB(t, j)[lane] << s;
        x += wide[k]; wide[k] = (uint64_t)x; x >>= 64;
        for (int i = k + 1; i < WORDS + 3; i++) { x += wide[i]; wide[i] = (uint64_t)x; x >>= 64; }
    }
    below(w, wide, n, WORDS);
}

typedef struct {
    Mod m;
    uint64_t p[WORDS], q[WORDS], dp[WORDS], dq[WORDS], qinv[WORDS], n[2 * WORDS], e;
} Key;

// 2^(64 * WORDS + DOUBLE) mod n by doubling, then squared: R * R mod n.
static void ready(Key *k) {
    Two x; memset(&x, 0, sizeof x); memset(&k->m, 0, sizeof k->m);
    for (int lane = 0; lane < 2; lane++) {
        const uint64_t *n = lane ? k->q : k->p;
        uint64_t w[WORDS], inv[3] = {0};
        uint64_t borrow = 0;
        for (int i = 0; i < WORDS; i++) { unsigned __int128 d = (unsigned __int128)0 - n[i] - borrow; w[i] = (uint64_t)d; borrow = (uint64_t)(d >> 64) & 1; }
        for (int i = 0; i < DOUBLE; i++) twice(w, n, WORDS);
        put(&x, lane, w, WORDS, 0);
        put(&k->m.n, lane, n, WORDS, 0);
        const unsigned __int128 n2 = (unsigned __int128)n[1] << 64 | n[0];
        unsigned __int128 y = n[0];
        for (int i = 0; i < 6; i++) y *= 2 - n2 * y;
        y = -y; inv[0] = (uint64_t)y; inv[1] = (uint64_t)(y >> 64);
        put(&k->m.inv, lane, inv, 2, 0);
    }
    for (int i = 0; i < SQUARE; i++) sqr(&x, &x, &k->m);
    k->m.rr = x;
}

// A number of 2 * WORDS words mod p and mod q, times R.
static void enter(Two *r, const uint64_t *w, const Mod *md) {
    Two low, high_, a, b; memset(&low, 0, sizeof low); high_ = low; a = low; b = low;
    for (int lane = 0; lane < 2; lane++) { put(&low, lane, w, 2 * WORDS, 0); put(&high_, lane, w, 2 * WORDS, L * B); }
    mul(&a, &low, &md->rr, md);
    mul(&b, &high_, &md->rr, md); mul(&b, &b, &md->rr, md);
    memset(r, 0, sizeof *r);
    Wide s[L];
    for (int j = 0; j < L; j++) s[j] = vaddl_u32(vld1_u32(LIMB(&a, j)), vld1_u32(LIMB(&b, j)));
    settle(s, r);
}

static uint32_t digit(const uint64_t *e, int at) {
    uint64_t x = e[at / 64] >> (at % 64);
    if (at % 64 > 59 && at / 64 + 1 < WORDS) x |= e[at / 64 + 1] << (64 - at % 64);
    return (uint32_t)x & 31;
}

// What a signature needs, all of it secret: cleared and given back by the caller.
typedef struct {
    Key k;
    Two tab[32], x, y, z, u, v, start;
    uint64_t c[2 * WORDS], s[2 * WORDS], mp[WORDS], mq[WORDS], h[WORDS + 1], t[WORDS], twop[WORDS + 1];
} Work;

/* w->s = w->c^d mod n, 1 when it was checked: s^e is c again modulo both primes. Nothing
   here branches on a secret, or reads memory at a place that depends on one. */
static int raw(Work *w) {
    const Key *k = &w->k;
    const Mod *md = &k->m;
    Two *tab = w->tab, one;
    memset(&one, 0, sizeof one);
    LIMB(&one, 0)[0] = LIMB(&one, 0)[1] = 1;
    enter(&w->x, w->c, md);
    mul(&tab[0], &one, &md->rr, md);
    tab[1] = w->x;
    for (int i = 2; i < 32; i += 2) {
        sqr(&tab[i], &tab[i / 2], md);
        mul(&tab[i + 1], &tab[i], &tab[1], md);
    }
    const int top = (WORDS * 64 - 1) / 5 * 5;
    pick(&w->y, tab, digit(k->dp, top), digit(k->dq, top));
    for (int at = top - 5; at >= 0; at -= 5) {
        for (int i = 0; i < 5; i++) sqr(&w->y, &w->y, md);
        pick(&w->z, tab, digit(k->dp, at), digit(k->dq, at));
        mul(&w->y, &w->y, &w->z, md);
    }
    mul(&w->y, &w->y, &one, md);
    take(w->mp, &w->y, 0, k->p);
    take(w->mq, &w->y, 1, k->q);

    // h = (mp - mq) / q mod p. With 2p more it isn't negative, as q < 2p.
    w->twop[0] = k->p[0] << 1;
    for (int i = 1; i < WORDS; i++) w->twop[i] = k->p[i] << 1 | k->p[i - 1] >> 63;
    w->twop[WORDS] = k->p[WORDS - 1] >> 63;
    __int128 b = 0;
    for (int i = 0; i <= WORDS; i++) {
        b += (__int128)(i < WORDS ? w->mp[i] : 0) + w->twop[i] - (i < WORDS ? w->mq[i] : 0);
        w->h[i] = (uint64_t)b;
        b >>= 64;
    }
    put(&w->u, 0, w->h, WORDS + 1, 0);
    put(&w->v, 0, k->qinv, WORDS, 0);
    mul(&w->v, &w->v, &md->rr, md);
    mul(&w->u, &w->u, &w->v, md);
    take(w->t, &w->u, 0, k->p);

    // s = mq + h * q
    uint64_t *s = w->s;
    for (int i = 0; i < 2 * WORDS; i++) s[i] = i < WORDS ? w->mq[i] : 0;
    for (int i = 0; i < WORDS; i++) {
        unsigned __int128 a = 0;
        for (int j = 0; j < WORDS; j++) {
            a += (unsigned __int128)w->t[i] * k->q[j] + s[i + j];
            s[i + j] = (uint64_t)a;
            a >>= 64;
        }
        for (int j = i + WORDS; j < 2 * WORDS; j++) {
            a += s[j];
            s[j] = (uint64_t)a;
            a >>= 64;
        }
    }

    // A half that went wrong would give the key away: is it c again?
    enter(&w->z, s, md);
    w->start = w->z;
    int bit = 63 - __builtin_clzll(k->e);
    while (bit-- > 0) {
        sqr(&w->z, &w->z, md);
        if (k->e >> bit & 1) mul(&w->z, &w->z, &w->start, md);
    }
    mul(&w->z, &w->z, &one, md);
    mul(&w->x, &w->x, &one, md);
    uint64_t wrong = 0;
    for (int lane = 0; lane < 2; lane++) {
        const uint64_t *n = lane ? k->q : k->p;
        take(w->mp, &w->z, lane, n);
        take(w->mq, &w->x, lane, n);
        for (int i = 0; i < WORDS; i++) wrong |= w->mp[i] ^ w->mq[i];
    }
    return wrong == 0;
}

/* The key's numbers as Mbed TLS has them, then the operation. 0 when this isn't for here:
   the key isn't sound, or the check failed. */
static int whole(const mbedtls_rsa_context *rsa, const unsigned char *in, unsigned char *out) {
    Work *w = calloc(1, sizeof *w);
    if (!w) return 0;
    Key *k = &w->k;
    int fine = words_of(k->p, WORDS, &rsa->P) && words_of(k->q, WORDS, &rsa->Q) && words_of(k->dp, WORDS, &rsa->DP) &&
               words_of(k->dq, WORDS, &rsa->DQ) && words_of(k->qinv, WORDS, &rsa->QP) &&
               words_of(k->n, 2 * WORDS, &rsa->N) && words_of(&k->e, 1, &rsa->E);
    // Both primes use all their bits and are odd, and the exponent is one.
    fine = fine && k->p[WORDS - 1] >> 63 && k->q[WORDS - 1] >> 63 && (k->p[0] & k->q[0] & k->e & 1) && k->e > 1;
    for (int i = 0; i < 2 * WORDS; i++) {
        uint64_t x;
        memcpy(&x, in + 8 * (2 * WORDS - 1 - i), 8);
        w->c[i] = __builtin_bswap64(x);
    }
    fine = fine && is_product(k->n, k->p, k->q, WORDS) && is_less(w->c, k->n, 2 * WORDS);
    if (fine) {
        ready(k);
        fine = raw(w);
        wipe_stack();
    }
    for (int i = 0; fine && i < 2 * WORDS; i++) {
        const uint64_t x = __builtin_bswap64(w->s[i]);
        memcpy(out + 8 * (2 * WORDS - 1 - i), &x, 8);
    }
    mbedtls_platform_zeroize(w, sizeof *w);
    free(w);
    return fine;
}

#undef Two
#undef Mod
#undef settle
#undef rows
#undef clear
#undef settle4
#undef product4
#undef square4
#undef reduce4
#undef relieve
#undef mul_in
#undef sqr_in
#undef mul
#undef sqr
#undef pick
#undef put
#undef take
#undef Key
#undef ready
#undef enter
#undef digit
#undef Work
#undef raw
#undef whole
#undef WORDS
#undef L
#undef B
#undef DOUBLE
#undef SQUARE
#undef CROWDED
#undef NAME
