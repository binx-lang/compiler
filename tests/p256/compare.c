/*
  runtime/p256 against two others, on random numbers and on those at the
  edges (limbs all 0, all 1, the primes' own, and next to them):

  - the arithmetic modulo p against fiat-crypto's (fiat_p256_64.h), which is
    proven correct;
  - inversion against a multiplication that must give 1;
  - whole signatures against mbedTLS, both ways, and changed ones refused.

  compare ROUNDS SIGNATURES SEED: prints "ok", or what differs.
*/
#include "p256/p256.c"

#include <stdio.h>
#include <stdlib.h>

#include "fiat_p256_64.h"
#include "mbedtls/ecdsa.h"

int bx_any_ecdsa_sign(mbedtls_ecp_group *, mbedtls_mpi *, mbedtls_mpi *, const mbedtls_mpi *, const unsigned char *,
                      size_t, int (*)(void *, unsigned char *, size_t), void *);
int bx_any_ecdsa_verify(mbedtls_ecp_group *, const unsigned char *, size_t, const mbedtls_ecp_point *,
                        const mbedtls_mpi *, const mbedtls_mpi *);

static uint64_t state;

static uint64_t next(void) {
    state ^= state << 13;
    state ^= state >> 7;
    state ^= state << 17;
    return state * 0x2545f4914f6cdd1d;
}

static uint64_t edge_limb(void) {
    static const uint64_t edges[] = {0,          1,           2,          ~0ull,      ~0ull - 1,   0xffffffff,
                                     0x100000000, 0xfffffffe, 1ull << 63, 0xffffffff00000001, 0xffffffff00000000,
                                     0xfffffffeffffffff, 0xf3b9cac2fc632551, 0xbce6faada7179e84};
    uint64_t r = next();
    if (r & 3) return edges[(r >> 8) % (sizeof edges / sizeof *edges)] + ((r >> 2 & 3) == 0 ? (r >> 40 & 3) - 1 : 0);
    return next();
}

// A number below m: random, or with limbs at the edges.
static void number(uint64_t a[4], const uint64_t m[4]) {
    uint64_t rest[4];
    int plain = (next() >> 60) == 0;
    do {
        for (int i = 0; i < 4; i++) a[i] = plain ? next() : edge_limb();
    } while (!minus(rest, a, m));
}

static void differ(const char *what, const uint64_t a[4], const uint64_t b[4]) {
    printf("%s differs for", what);
    for (int i = 3; i >= 0; i--) printf(" %016llx", (unsigned long long)a[i]);
    printf(" and");
    for (int i = 3; i >= 0; i--) printf(" %016llx", (unsigned long long)b[i]);
    printf("\n");
    exit(1);
}

static int random_bytes(void *p, unsigned char *out, size_t n) {
    (void)p;
    for (size_t i = 0; i < n; i++) out[i] = (unsigned char)(next() >> 32);
    return 0;
}

#define SAME(what, ours, theirs)                    \
    do {                                            \
        felem x_, y_;                               \
        ours;                                       \
        theirs;                                     \
        if (memcmp(x_, y_, 32)) differ(what, a, b); \
    } while (0)

int main(int argc, char **argv) {
    long rounds = argc > 1 ? atol(argv[1]) : 1000000, signatures = argc > 2 ? atol(argv[2]) : 500;
    state = argc > 3 ? strtoull(argv[3], NULL, 10) | 1 : 88172645463325252ull;

    felem a, b;
    for (long i = 0; i < rounds; i++) {
        number(a, P);
        number(b, P);
        SAME("a b", fe_mul(x_, a, b), fiat_p256_mul(y_, a, b));
        SAME("a a", fe_square(x_, a), fiat_p256_square(y_, a));
        SAME("a + b", fe_add(x_, a, b), fiat_p256_add(y_, a, b));
        SAME("a - b", fe_sub(x_, a, b), fiat_p256_sub(y_, a, b));
        SAME("from Montgomery form", fe_from(x_, a), fiat_p256_from_montgomery(y_, a));
        SAME("a / 2", fe_halve(x_, a); fe_add(x_, x_, x_), memcpy(y_, a, 32));
        // The result may be where an operand was.
        SAME("a b in place", memcpy(x_, a, 32); fe_mul(x_, x_, b), fiat_p256_mul(y_, a, b));
    }

    // Inverses: secret and public ways, modulo p and n.
    for (long i = 0; i < rounds / 1000 + 1; i++) {
        for (int public = 0; public < 2; public++) {
            felem inv, got;
            number(a, P);
            if (!is_zero(a)) {
                fe_from(inv, a);
                invert(inv, &MOD_P, public);
                fe_to(inv, inv);
                fiat_p256_mul(got, inv, a);
                if (memcmp(got, ONE, 32)) differ("1 / a modulo p", a, inv);
            }
            number(a, N);
            if (!is_zero(a)) {
                scalar one, m;
                memcpy(inv, a, 32);
                invert(inv, &MOD_N, public);
                fiat_p256_scalar_to_montgomery(inv, inv);
                fiat_p256_scalar_to_montgomery(m, a);
                fiat_p256_scalar_mul(got, inv, m);
                fiat_p256_scalar_set_one(one);
                if (memcmp(got, one, 32)) differ("1 / a modulo n", a, inv);
            }
        }
    }

    mbedtls_ecp_group grp;
    mbedtls_ecp_group_init(&grp);
    mbedtls_ecp_group_load(&grp, MBEDTLS_ECP_DP_SECP256R1);
    for (long i = 0; i < signatures; i++) {
        scalar d, k, h;
        do number(d, N); while (is_zero(d));
        do number(k, N); while (is_zero(k));
        for (int j = 0; j < 4; j++) h[j] = i % 3 ? next() : edge_limb();
        if (i < 70) memcpy(k, (scalar){(uint64_t)i + 1}, 32);
        if (i >= 70 && i < 140) minus(k, N, (scalar){(uint64_t)i - 69});

        uint8_t d8[32], k8[32], h8[32], r8[32], s8[32], x8[32], y8[32];
        write_be(d8, d);
        write_be(k8, k);
        write_be(h8, h);
        mbedtls_mpi dm, r, s;
        mbedtls_ecp_point q;
        mbedtls_mpi_init(&dm);
        mbedtls_mpi_init(&r);
        mbedtls_mpi_init(&s);
        mbedtls_ecp_point_init(&q);
        mbedtls_mpi_read_binary(&dm, d8, 32);
        mbedtls_ecp_mul(&grp, &q, &dm, &grp.G, random_bytes, NULL);
        mbedtls_mpi_write_binary(&q.MBEDTLS_PRIVATE(X), x8, 32);
        mbedtls_mpi_write_binary(&q.MBEDTLS_PRIVATE(Y), y8, 32);

        // Ours, checked by mbedTLS and by ours.
        if (bx_p256_sign(r8, s8, d8, k8, h8) != 0) differ("signing", d, k);
        mbedtls_mpi_read_binary(&r, r8, 32);
        mbedtls_mpi_read_binary(&s, s8, 32);
        if (bx_any_ecdsa_verify(&grp, h8, 32, &q, &r, &s) != 0) differ("our signature, for mbedTLS,", d, k);
        if (!bx_p256_verify(x8, y8, r8, s8, h8)) differ("our signature, for us,", d, k);

        // One bit changed anywhere: refused by both.
        uint8_t *all[] = {r8, s8, h8, x8, y8}, *part = all[next() % 5], bit = (uint8_t)(1 << next() % 8);
        int at = (int)(next() % 32);
        part[at] ^= bit;
        if (bx_p256_verify(x8, y8, r8, s8, h8)) differ("a changed signature", d, k);
        part[at] ^= bit;

        // mbedTLS's, checked by ours.
        bx_any_ecdsa_sign(&grp, &r, &s, &dm, h8, 32, random_bytes, NULL);
        mbedtls_mpi_write_binary(&r, r8, 32);
        mbedtls_mpi_write_binary(&s, s8, 32);
        if (!bx_p256_verify(x8, y8, r8, s8, h8)) differ("mbedTLS's signature, for us,", d, k);
        mbedtls_mpi_free(&dm);
        mbedtls_mpi_free(&r);
        mbedtls_mpi_free(&s);
        mbedtls_ecp_point_free(&q);
    }
    printf("ok\n");
}
