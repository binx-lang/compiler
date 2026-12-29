// compare.c: runtime/x25519 (every way that this processor has) beside Monocypher's
// portable C, with random keys and the points at the edges. `compare ROUNDS SEED` prints
// "ways G" and "ok".

#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "monocypher/monocypher.h"
#include "x25519/x25519.h"

static uint64_t state;
static uint8_t rnd(void) {
    uint64_t z = (state += 0x9e3779b97f4a7c15u);
    z = (z ^ (z >> 30)) * 0xbf58476d1ce4e5b9u;
    z = (z ^ (z >> 27)) * 0x94d049bb133111ebu;
    return (uint8_t)(z >> 40);
}

static void wrong(const char *what, int way, const uint8_t key[32], const uint8_t point[32]) {
    printf("%s differs: way %d, key ", what, way);
    for (int i = 0; i < 32; i++) printf("%02x", key[i]);
    printf(", point ");
    for (int i = 0; i < 32; i++) printf("%02x", point[i]);
    puts("");
    exit(1);
}

static void one(int way, const uint8_t key[32], const uint8_t point[32]) {
    uint8_t want[32], got[32], any = 0;
    crypto_x25519(want, key, point);
    for (int i = 0; i < 32; i++) any |= want[i];
    if (bx_x25519_shared(got, key, point) != (any != 0)) wrong("the answer", way, key, point);
    if (memcmp(want, got, 32) != 0) wrong("the secret", way, key, point);
    crypto_x25519_public_key(want, key);
    bx_x25519_public(got, key);
    if (memcmp(want, got, 32) != 0) wrong("the public key", way, key, point);
}

int main(int count, char **args) {
    const int rounds = count > 1 ? atoi(args[1]) : 1000;
    state = count > 2 ? strtoull(args[2], NULL, 10) : 1;
    const int ways = bx_x25519_ways(2);
    printf("ways %d\n", ways);
    for (int way = 1; way <= ways; way++) {
        bx_x25519_ways(way);
        uint8_t key[32], point[32];
        for (int i = 0; i < rounds; i++) {
            for (int j = 0; j < 32; j++) key[j] = rnd(), point[j] = rnd();
            one(way, key, point);
        }
        // Points around 0 and around 2^255 - 19, with the top bit and without; keys of
        // only zeros and only ones.
        for (int low = 0; low < 256; low++) {
            for (int kind = 0; kind < 4; kind++) {
                memset(point, kind & 1 ? 0xff : 0, 32);
                point[0] = (uint8_t)low;
                if (kind == 1) point[31] = 0x7f;
                if (kind == 2) point[31] = 0x80;
                memset(key, low & 1 ? 0xff : 0, 32);
                one(way, key, point);
                for (int j = 0; j < 32; j++) key[j] = rnd();
                one(way, key, point);
            }
        }
    }
    puts("ok");
}
