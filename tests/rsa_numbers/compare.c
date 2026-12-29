// runtime/rsa against Mbed TLS's plain powers: the same answers for both operations, with
// new keys each time, with numbers at the edges, and with primes at the edges, where a
// lost carry hides. And what isn't sound is refused, with nothing given out.
//
//     compare ROUNDS SEED

#define MBEDTLS_ALLOW_PRIVATE_ACCESS
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "mbedtls/bignum.h"
#include "mbedtls/rsa.h"

int bx_rsa_public(const mbedtls_rsa_context *rsa, const unsigned char *in, unsigned char *out);
int bx_rsa_private(const mbedtls_rsa_context *rsa, const unsigned char *in, unsigned char *out);

static uint64_t state;
static uint64_t next(void) {
    uint64_t z = state += 0x9e3779b97f4a7c15ull;
    z = (z ^ z >> 30) * 0xbf58476d1ce4e5b9ull;
    z = (z ^ z >> 27) * 0x94d049bb133111ebull;
    return z ^ z >> 31;
}
static int any(void *no, unsigned char *out, size_t n) {
    (void)no;
    for (size_t i = 0; i < n; i++) out[i] = (unsigned char)next();
    return 0;
}

#define MUST(x) do { if (!(x)) { printf("line %d, %s: %s\n", __LINE__, where, #x); exit(1); } } while (0)
#define OK(x) MUST((x) == 0)
static char where[80];

// ================================================================ the public operation

// x^e mod n, for every n and e that is allowed.
static void public_one(const mbedtls_rsa_context *k, const mbedtls_mpi *x) {
    unsigned char in[512], out[512], want[512];
    mbedtls_mpi m, w;
    mbedtls_mpi_init(&m);
    mbedtls_mpi_init(&w);
    OK(mbedtls_mpi_mod_mpi(&m, x, &k->N));
    OK(mbedtls_mpi_write_binary(&m, in, k->len));
    OK(mbedtls_mpi_exp_mod(&w, &m, &k->E, &k->N, NULL));
    OK(mbedtls_mpi_write_binary(&w, want, k->len));
    MUST(bx_rsa_public(k, in, out) == 1);
    OK(memcmp(out, want, k->len));
    // The same place for both, as Mbed TLS allows.
    MUST(bx_rsa_public(k, in, in) == 1);
    OK(memcmp(in, want, k->len));
    mbedtls_mpi_free(&m);
    mbedtls_mpi_free(&w);
}

static void public_refused(const mbedtls_rsa_context *k, int fill) {
    unsigned char in[1024], out[1024], none[1024];
    memset(in, fill, sizeof in);
    memset(out, 0xaa, sizeof out);
    memset(none, 0xaa, sizeof none);
    MUST(bx_rsa_public(k, in, out) == 0);
    OK(memcmp(out, none, sizeof out));
}

static void public_all(int rounds) {
    const uint64_t exponents[] = {65537, 3, 5, 0xffffffffffffffffull, 0x8000000000000001ull};
    for (size_t bits = 1024; bits <= 4096; bits += 256) {
        for (int shape = 0; shape < 5; shape++) {
            mbedtls_rsa_context k;
            mbedtls_mpi x;
            mbedtls_rsa_init(&k);
            mbedtls_mpi_init(&x);
            k.len = bits / 8;
            // Any number, and those where every digit is as large or as small as it can be.
            OK(mbedtls_mpi_fill_random(&k.N, k.len, any, NULL));
            if (shape == 1 || shape == 2) {
                OK(mbedtls_mpi_lset(&k.N, 1));
                OK(mbedtls_mpi_shift_l(&k.N, bits));
                OK(mbedtls_mpi_sub_int(&k.N, &k.N, shape == 1 ? 1 : 3));
            }
            if (shape == 3) OK(mbedtls_mpi_lset(&k.N, 1));
            if (shape == 4) OK(mbedtls_mpi_shift_r(&k.N, bits / 2));
            OK(mbedtls_mpi_set_bit(&k.N, bits - 1, 1));
            OK(mbedtls_mpi_set_bit(&k.N, 0, 1));
            for (int e = 0; e < 5; e++) {
                sprintf(where, "public, %zu bits, shape %d, exponent %d", bits, shape, e);
                OK(mbedtls_mpi_lset(&k.E, 1));
                k.E.p[0] = exponents[e];
                for (int i = 0; i < 3; i++) {
                    OK(mbedtls_mpi_lset(&x, i));
                    public_one(&k, &x);
                    OK(mbedtls_mpi_sub_int(&x, &k.N, i + 1));
                    public_one(&k, &x);
                }
                for (int i = 0; i < (e ? 2 : rounds); i++) {
                    OK(mbedtls_mpi_fill_random(&x, k.len, any, NULL));
                    public_one(&k, &x);
                }
            }

            // What isn't for here: x not below n, an even n or e, e of 1, too short a number.
            public_refused(&k, 0xff);
            const int not_ones[] = {0, 1, 4};
            for (int i = 0; i < 3; i++) {
                sprintf(where, "public, %zu bits, exponent %d", bits, not_ones[i]);
                OK(mbedtls_mpi_lset(&k.E, not_ones[i]));
                public_refused(&k, 0);
            }
            OK(mbedtls_mpi_lset(&k.E, 65537));
            sprintf(where, "public, %zu bits, a wrong n", bits);
            OK(mbedtls_mpi_set_bit(&k.N, 0, 0));
            public_refused(&k, 0);
            OK(mbedtls_mpi_set_bit(&k.N, 0, 1));
            OK(mbedtls_mpi_set_bit(&k.N, bits - 1, 0));
            public_refused(&k, 0);
            OK(mbedtls_mpi_set_bit(&k.N, bits - 1, 1));
            // A length that says more or less than the number has.
            k.len -= 32;
            public_refused(&k, 0);
            k.len += 64;
            public_refused(&k, 0);
            OK(mbedtls_mpi_lset(&k.E, 1));
            OK(mbedtls_mpi_shift_l(&k.E, 64));
            OK(mbedtls_mpi_set_bit(&k.E, 0, 1));
            k.len -= 32;
            public_refused(&k, 0);
            mbedtls_rsa_free(&k);
            mbedtls_mpi_free(&x);
        }
    }
}

// ================================================================ the private one

#ifdef __aarch64__
// c^d with Mbed TLS's plain power, without the primes.
static void both_ways(const mbedtls_rsa_context *k, const mbedtls_mpi *c) {
    unsigned char in[512], out[512], want[512];
    mbedtls_mpi m, w;
    mbedtls_mpi_init(&m);
    mbedtls_mpi_init(&w);
    OK(mbedtls_mpi_mod_mpi(&m, c, &k->N));
    OK(mbedtls_mpi_write_binary(&m, in, k->len));
    OK(mbedtls_mpi_exp_mod(&w, &m, &k->D, &k->N, NULL));
    OK(mbedtls_mpi_write_binary(&w, want, k->len));
    MUST(bx_rsa_private(k, in, out) == 1);
    OK(memcmp(out, want, k->len));
    mbedtls_mpi_free(&m);
    mbedtls_mpi_free(&w);
}

static void edges(const mbedtls_rsa_context *k) {
    mbedtls_mpi c, r;
    mbedtls_mpi_init(&c);
    mbedtls_mpi_init(&r);
    for (int i = 0; i < 3; i++) {
        OK(mbedtls_mpi_lset(&c, i));
        both_ways(k, &c);
    }
    for (int i = 1; i < 3; i++) {
        OK(mbedtls_mpi_sub_int(&c, &k->N, i));
        both_ways(k, &c);
    }
    // Zero, and nearly, modulo one of the primes.
    for (int i = 0; i < 4; i++) {
        const mbedtls_mpi *p = i & 1 ? &k->Q : &k->P;
        OK(mbedtls_mpi_fill_random(&r, k->len / 2 - 1, any, NULL));
        OK(mbedtls_mpi_mul_mpi(&c, p, &r));
        if (i & 2) OK(mbedtls_mpi_sub_int(&c, &c, 1));
        both_ways(k, &c);
    }
    mbedtls_mpi_free(&c);
    mbedtls_mpi_free(&r);
}

// Many numbers: Mbed TLS's public operation has to give each one back.
static void there_and_back(mbedtls_rsa_context *k, int rounds) {
    unsigned char in[512], out[512], back[512];
    for (int i = 0; i < rounds; i++) {
        any(NULL, in, k->len);
        in[0] = 0;
        MUST(bx_rsa_private(k, in, out) == 1);
        OK(mbedtls_rsa_public(k, out, back));
        OK(memcmp(in, back, k->len));
    }
}

static void refused(const mbedtls_rsa_context *k) {
    unsigned char in[512], out[512], none[512];
    memset(in, 0, sizeof in);
    in[k->len - 1] = 5;
    memset(out, 0xaa, sizeof out);
    memset(none, 0xaa, sizeof none);
    MUST(bx_rsa_private(k, in, out) == 0);
    OK(memcmp(out, none, sizeof out));
}

// Each number of the key with one bit changed, at both ends and in the middle.
static void damaged(mbedtls_rsa_context *k) {
    mbedtls_mpi *parts[] = {&k->N, &k->P, &k->Q, &k->DP, &k->DQ, &k->QP};
    for (int i = 0; i < 6; i++) {
        const size_t bits = i == 0 ? k->len * 8 : k->len * 4;
        const size_t at[] = {0, 1, bits / 2, bits - 1, next() % bits};
        for (int j = 0; j < 5; j++) {
            const int was = mbedtls_mpi_get_bit(parts[i], at[j]);
            sprintf(where, "%zu bits, part %d, bit %zu", k->len * 8, i, at[j]);
            OK(mbedtls_mpi_set_bit(parts[i], at[j], !was));
            refused(k);
            OK(mbedtls_mpi_set_bit(parts[i], at[j], (unsigned char)was));
        }
    }
    // Exponents that aren't one, and numbers that are too large.
    const int e = 65537;
    for (int i = 0; i < 4; i++) {
        sprintf(where, "%zu bits, exponent %d", k->len * 8, i);
        OK(mbedtls_mpi_lset(&k->E, i));
        refused(k);
    }
    OK(mbedtls_mpi_lset(&k->E, e));
    strcpy(where, "a number that isn't below n");
    unsigned char in[512], out[512], none[512];
    memset(out, 0xaa, sizeof out);
    memset(none, 0xaa, sizeof none);
    OK(mbedtls_mpi_write_binary(&k->N, in, k->len));
    MUST(bx_rsa_private(k, in, out) == 0);
    memset(in, 0xff, sizeof in);
    MUST(bx_rsa_private(k, in, out) == 0);
    OK(memcmp(out, none, sizeof out));
}

// The key of two primes and an exponent.
static void key_of(mbedtls_rsa_context *k, const mbedtls_mpi *p, const mbedtls_mpi *q, int e) {
    mbedtls_mpi x;
    mbedtls_mpi_init(&x);
    OK(mbedtls_mpi_lset(&x, e));
    mbedtls_rsa_init(k);
    OK(mbedtls_rsa_import(k, NULL, p, q, NULL, &x));
    OK(mbedtls_rsa_complete(k));
    mbedtls_mpi_free(&x);
}

// 2^bits + add
static void near(mbedtls_mpi *x, size_t bits, int add) {
    OK(mbedtls_mpi_lset(x, 1));
    OK(mbedtls_mpi_shift_l(x, bits));
    OK(mbedtls_mpi_add_int(x, x, add));
}

static void private_all(int rounds) {
    for (int bits = 2048; bits <= 4096; bits += 1024) {
        sprintf(where, "a new key of %d bits", bits);
        mbedtls_rsa_context k, turned;
        mbedtls_rsa_init(&k);
        OK(mbedtls_rsa_gen_key(&k, any, NULL, (unsigned)bits, 65537));
        edges(&k);
        there_and_back(&k, rounds);

        // The smaller prime first.
        sprintf(where, "a key of %d bits with its primes the other way round", bits);
        key_of(&turned, &k.Q, &k.P, 65537);
        edges(&turned);
        there_and_back(&turned, rounds / 4);
        mbedtls_rsa_free(&turned);

        damaged(&k);
        sprintf(where, "a key of %d bits after the damage", bits);
        there_and_back(&k, 1);
        mbedtls_rsa_free(&k);
    }

    // The largest and the smallest primes that such keys can have.
    const struct { size_t bits; int below, above; } ends[] = {{1024, 105, 1155}, {1536, 3453, 699}};
    for (size_t i = 0; i < sizeof ends / sizeof *ends; i++) {
        mbedtls_mpi p, q;
        mbedtls_mpi_init(&p);
        mbedtls_mpi_init(&q);
        near(&p, ends[i].bits, -ends[i].below);
        near(&q, ends[i].bits - 1, ends[i].above);
        for (int turn = 0; turn < 2; turn++) {
            mbedtls_rsa_context k;
            sprintf(where, "primes at the ends of %zu bits, turn %d", ends[i].bits, turn);
            key_of(&k, turn ? &q : &p, turn ? &p : &q, 65537);
            edges(&k);
            there_and_back(&k, rounds);
            mbedtls_rsa_free(&k);
        }
        mbedtls_mpi_free(&p);
        mbedtls_mpi_free(&q);
    }

    // Another exponent.
    strcpy(where, "the exponent 3");
    mbedtls_rsa_context three;
    mbedtls_rsa_init(&three);
    OK(mbedtls_rsa_gen_key(&three, any, NULL, 2048, 3));
    edges(&three);
    there_and_back(&three, rounds);
    mbedtls_rsa_free(&three);

    // Other sizes are Mbed TLS's.
    strcpy(where, "1024 bits");
    mbedtls_rsa_context small;
    mbedtls_rsa_init(&small);
    OK(mbedtls_rsa_gen_key(&small, any, NULL, 1024, 65537));
    refused(&small);
    mbedtls_rsa_free(&small);
}
#endif

int main(int argc, char **argv) {
    const int rounds = argc > 1 ? atoi(argv[1]) : 20;
    state = argc > 2 ? strtoull(argv[2], NULL, 10) : 1;
    public_all(rounds);
#ifdef __aarch64__
    private_all(rounds);
#endif
    puts("ok");
    return 0;
}
