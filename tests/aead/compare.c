// compare.c: runtime/aead (every way that this processor has) beside Mbed TLS's own code,
// which its step-by-step functions still are. `compare SEED` prints "ways G" and "ok".

#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "aead/aead.h"
#include "mbedtls/chachapoly.h"
#include "mbedtls/gcm.h"

static uint64_t state;
static uint64_t rnd(void) {
    uint64_t z = (state += 0x9e3779b97f4a7c15u);
    z = (z ^ (z >> 30)) * 0xbf58476d1ce4e5b9u;
    z = (z ^ (z >> 27)) * 0x94d049bb133111ebu;
    return z ^ (z >> 31);
}
static void fill(unsigned char *p, size_t n) {
    for (size_t i = 0; i < n; i++) p[i] = (unsigned char)rnd();
}

static void wrong(const char *what, int way, unsigned bits, size_t len, size_t ad) {
    printf("%s differs: way %d, a key of %u bits, %zu bytes, %zu beside them\n", what, way, bits, len, ad);
    exit(1);
}
#define SAME(a, b, n, what) \
    if ((n) && memcmp(a, b, n) != 0) wrong(what, way, bits, len, ad_len)

// Each buffer is exactly as long as it says, for the memory checks.
static unsigned char *some(size_t n) {
    unsigned char *p = malloc(n ? n : 1);
    if (p == NULL) abort();
    fill(p, n);
    return p;
}

static void gcm(int way, unsigned bits, size_t len, size_t ad_len) {
    unsigned char key[32], nonce[12], tag[16], want_tag[16];
    fill(key, 32);
    fill(nonce, 12);
    unsigned char *ad = some(ad_len), *in = some(len), *want = some(len), *out = some(len);

    mbedtls_gcm_context g;
    size_t n;
    mbedtls_gcm_init(&g);
    int r = mbedtls_gcm_setkey(&g, MBEDTLS_CIPHER_ID_AES, key, bits);
    r |= mbedtls_gcm_starts(&g, MBEDTLS_GCM_ENCRYPT, nonce, 12);
    r |= mbedtls_gcm_update_ad(&g, ad, ad_len);
    r |= mbedtls_gcm_update(&g, in, len, want, len, &n);
    r |= mbedtls_gcm_finish(&g, NULL, 0, &n, want_tag, 16);
    if (r != 0) abort();

    bx_gcm_key k;
    bx_gcm_ready(&k, key, bits);
    if (k.way != way) wrong("the way", way, bits, len, ad_len);
    if (!bx_gcm_seal(&k, nonce, ad, ad_len, in, len, out, tag)) wrong("seal's answer", way, bits, len, ad_len);
    SAME(out, want, len, "seal");
    SAME(tag, want_tag, 16, "seal's tag");

    if (!bx_gcm_open(&k, nonce, ad, ad_len, want, len, out, tag)) wrong("open's answer", way, bits, len, ad_len);
    SAME(out, in, len, "open");
    SAME(tag, want_tag, 16, "open's tag");

    // In its own place, both ways, as TLS does.
    if (!bx_gcm_seal(&k, nonce, ad, ad_len, out, len, out, tag)) abort();
    SAME(out, want, len, "seal in place");
    SAME(tag, want_tag, 16, "the tag of seal in place");
    if (!bx_gcm_open(&k, nonce, ad, ad_len, out, len, out, tag)) abort();
    SAME(out, in, len, "open in place");
    SAME(tag, want_tag, 16, "the tag of open in place");

    // Through Mbed TLS, with a short tag, a changed one, and a nonce that is not usual.
    if (mbedtls_gcm_crypt_and_tag(&g, MBEDTLS_GCM_ENCRYPT, len, nonce, 12, ad, ad_len, in, out, 12, tag)) abort();
    SAME(out, want, len, "Mbed TLS's seal");
    SAME(tag, want_tag, 12, "a short tag");
    if (mbedtls_gcm_auth_decrypt(&g, len, nonce, 12, ad, ad_len, want_tag, 16, want, out)) wrong("Mbed TLS's open", way, bits, len, ad_len);
    SAME(out, in, len, "Mbed TLS's open");
    want_tag[rnd() % 16] ^= 1 << rnd() % 8;
    if (mbedtls_gcm_auth_decrypt(&g, len, nonce, 12, ad, ad_len, want_tag, 16, want, out) != MBEDTLS_ERR_GCM_AUTH_FAILED)
        wrong("a changed tag", way, bits, len, ad_len);
    for (size_t i = 0; i < len; i++)
        if (out[i] != 0) wrong("what a changed tag leaves", way, bits, len, ad_len);
    if (mbedtls_gcm_crypt_and_tag(&g, MBEDTLS_GCM_ENCRYPT, len, nonce, 11, ad, ad_len, in, out, 16, tag)) abort();
    if (mbedtls_gcm_auth_decrypt(&g, len, nonce, 11, ad, ad_len, tag, 16, out, out)) wrong("a nonce of 11", way, bits, len, ad_len);
    SAME(out, in, len, "a nonce of 11");
    if (mbedtls_gcm_crypt_and_tag(&g, MBEDTLS_GCM_ENCRYPT, len, nonce, 12, ad, ad_len, in, out, 3, tag) != MBEDTLS_ERR_GCM_BAD_INPUT)
        wrong("a tag of 3 bytes", way, bits, len, ad_len);

    mbedtls_gcm_free(&g);
    free(ad), free(in), free(want), free(out);
}

static void chacha(int way, size_t len, size_t ad_len) {
    const unsigned bits = 256;
    unsigned char key[32], nonce[12], tag[16], want_tag[16];
    fill(key, 32);
    fill(nonce, 12);
    unsigned char *ad = some(ad_len), *in = some(len), *want = some(len), *out = some(len);

    mbedtls_chachapoly_context c;
    mbedtls_chachapoly_init(&c);
    int r = mbedtls_chachapoly_setkey(&c, key);
    r |= mbedtls_chachapoly_starts(&c, nonce, MBEDTLS_CHACHAPOLY_ENCRYPT);
    r |= mbedtls_chachapoly_update_aad(&c, ad, ad_len);
    r |= mbedtls_chachapoly_update(&c, len, in, want);
    r |= mbedtls_chachapoly_finish(&c, want_tag);
    if (r != 0) abort();

    if (!bx_chacha_seal(key, nonce, ad, ad_len, in, len, out, tag)) wrong("chacha's answer", way, bits, len, ad_len);
    SAME(out, want, len, "chacha's seal");
    SAME(tag, want_tag, 16, "chacha's tag");
    if (!bx_chacha_open(key, nonce, ad, ad_len, want, len, out, tag)) abort();
    SAME(out, in, len, "chacha's open");
    SAME(tag, want_tag, 16, "the tag of chacha's open");
    if (!bx_chacha_seal(key, nonce, ad, ad_len, out, len, out, tag)) abort();
    SAME(out, want, len, "chacha's seal in place");
    if (!bx_chacha_open(key, nonce, ad, ad_len, out, len, out, tag)) abort();
    SAME(out, in, len, "chacha's open in place");
    SAME(tag, want_tag, 16, "the tag of chacha's open in place");

    if (mbedtls_chachapoly_encrypt_and_tag(&c, len, nonce, ad, ad_len, in, out, tag)) abort();
    SAME(out, want, len, "Mbed TLS's chacha");
    SAME(tag, want_tag, 16, "Mbed TLS's chacha's tag");
    want_tag[rnd() % 16] ^= 1 << rnd() % 8;
    if (mbedtls_chachapoly_auth_decrypt(&c, len, nonce, ad, ad_len, want_tag, want, out) != MBEDTLS_ERR_CHACHAPOLY_AUTH_FAILED)
        wrong("a changed tag of chacha", way, bits, len, ad_len);
    mbedtls_chachapoly_free(&c);
    free(ad), free(in), free(want), free(out);
}

int main(int count, char **args) {
    state = count > 1 ? strtoull(args[1], NULL, 10) : 1;
    const unsigned sizes[] = {128, 192, 256};
    const int ways = bx_aead_ways(100);
    printf("ways %d\n", ways);

    for (int way = 1; way <= ways; way++) {
        bx_aead_ways(way);
        // Every length up to 1,100, then some long ones, and of what goes beside them.
        for (size_t len = 0; len <= 1100; len++) {
            gcm(way, sizes[len % 3], len, rnd() % 80);
            gcm(way, sizes[rnd() % 3], len, 0);
            chacha(way, len, rnd() % 80);
        }
        for (size_t ad = 0; ad <= 300; ad++) {
            gcm(way, sizes[ad % 3], rnd() % 100, ad);
            chacha(way, rnd() % 100, ad);
        }
        for (int i = 0; i < 60; i++) {
            const size_t len = rnd() % 70000, ad = rnd() % 5000;
            gcm(way, sizes[i % 3], len, ad);
            chacha(way, len, ad);
        }
    }

    // Without what it takes, and with buffers that lie over each other: nothing is done.
    unsigned char b[64] = {0}, tag[16];
    bx_gcm_key k;
    bx_aead_ways(100);
    bx_gcm_ready(&k, b, 128);
    if (bx_gcm_seal(&k, b, NULL, 0, b, 40, b + 1, tag) || bx_chacha_open(b, b, NULL, 0, b + 1, 40, b, tag)) {
        puts("buffers over each other were taken");
        return 1;
    }
    bx_aead_ways(0);
    bx_gcm_ready(&k, b, 128);
    if (bx_gcm_seal(&k, b, NULL, 0, b, 16, b, tag) || bx_chacha_seal(b, b, NULL, 0, b, 16, b, tag)) {
        puts("a way was used that isn't there");
        return 1;
    }
    puts("ok");
}
