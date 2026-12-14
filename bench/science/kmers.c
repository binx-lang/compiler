// The core of k-mer counting (see kmers.bx).
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>

int main(void) {
    const int64_t n = 200000000, k = 8;
    int64_t size = 1;
    for (int i = 0; i < k; i++) size *= 4;
    int64_t *counts = calloc((size_t)size, sizeof *counts);
    int64_t x = 42, code = 0;
    for (int64_t i = 0; i < n; i++) {
        x = (x * 1103515245 + 12345) % 2147483648;
        code = (code * 4 + x / 65536 % 4) % size;
        if (i >= k - 1) counts[code]++;
    }
    int64_t best = 0, distinct = 0;
    for (int64_t i = 0; i < size; i++) {
        if (counts[i] > counts[best]) best = i;
        if (counts[i] > 0) distinct++;
    }
    printf("distinct %lld, most frequent %lld x %lld\n", distinct, best, counts[best]);
    return 0;
}
