/*
  runtime/sha2/sha1.c: the processor's instructions against the plain code, on
  random blocks and states. Says which ways this computer has.
*/
#include "../../runtime/sha2/sha1.c"

#include <stdio.h>
#include <stdlib.h>

static uint64_t next(uint64_t *s) { return *s = *s * 6364136223846793005u + 1442695040888963407u; }

int main(int argc, char **argv) {
    uint64_t s = strtoull(argv[argc - 1], NULL, 10);
    if (!has_sha1()) return puts("plain only"), 0;
    for (int n = 0; n < 1000000; n++) {
        uint32_t a[5], b[5];
        unsigned char block[64 + 15];
        for (int i = 0; i < 5; i++) a[i] = b[i] = (uint32_t)(next(&s) >> 32);
        for (size_t i = 0; i < sizeof block; i++) block[i] = (unsigned char)(next(&s) >> 56);
        sha1_own(a, block + n % 16); // wherever it starts
        sha1_plain(b, block + n % 16);
        if (memcmp(a, b, sizeof a)) return printf("different at %d\n", n), 1;
    }
    puts("both the same");
    return 0;
}
