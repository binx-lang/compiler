/*
  runtime/sha2/sha256_x86.c: the processor's instructions against the plain
  code, on random blocks and states. Says which ways this computer has.
*/
#include "../../runtime/sha2/sha256_x86.c"

#include <stdio.h>
#include <stdlib.h>

#if defined(__x86_64__)
static uint64_t next(uint64_t *s) { return *s = *s * 6364136223846793005u + 1442695040888963407u; }
#endif

int main(int argc, char **argv) {
#if defined(__x86_64__)
    uint64_t s = strtoull(argv[argc - 1], NULL, 10);
    if (!has_sha()) return puts("plain only"), 0;
    for (int n = 0; n < 1000000; n++) {
        uint32_t a[8], b[8];
        unsigned char block[64 + 15];
        for (int i = 0; i < 8; i++) a[i] = b[i] = (uint32_t)(next(&s) >> 32);
        for (size_t i = 0; i < sizeof block; i++) block[i] = (unsigned char)(next(&s) >> 56);
        block_sha(a, block + n % 16); // wherever it starts
        block_plain(b, block + n % 16);
        if (memcmp(a, b, sizeof a)) return printf("different at %d\n", n), 1;
    }
    puts("both the same");
#else
    (void)argc, (void)argv;
    puts("not for this processor");
#endif
    return 0;
}
