#include <stdio.h>
#include <stdlib.h>
static long sieve(long limit) {
    char *marks = NULL;
    long len = 0, cap = 0;
    for (long i = 0; i < limit; i++) {
        if (len == cap) { cap = cap ? cap * 2 : 4; marks = realloc(marks, cap); }
        marks[len++] = 1;
    }
    long count = 0;
    for (long i = 2; i < limit; i++)
        if (marks[i]) {
            count++;
            for (long j = i * i; j < limit; j += i) marks[j] = 0;
        }
    free(marks);
    return count;
}
int main(void) {
    long total = 0;
    for (int r = 0; r < 10; r++) total += sieve(20000000);
    printf("primes found: %ld\n", total);
}
