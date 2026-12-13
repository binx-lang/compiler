#include <stdio.h>
#include <stdint.h>
#include <stdlib.h>
static int64_t *matmul(const int64_t *a, const int64_t *b, int64_t n) {
    int64_t *c = calloc(n * n, sizeof *c);
    for (int64_t i = 0; i < n; i++)
        for (int64_t k = 0; k < n; k++) {
            int64_t x = a[i * n + k];
            for (int64_t j = 0; j < n; j++) c[i * n + j] += x * b[k * n + j];
        }
    return c;
}
int main(void) {
    int64_t n = 300, check = 0;
    int64_t *a = malloc(n * n * sizeof *a), *b = malloc(n * n * sizeof *b);
    for (int64_t i = 0; i < n * n; i++) { a[i] = i % 7; b[i] = i % 5; }
    for (int64_t r = 0; r < 5; r++) { int64_t *c = matmul(a, b, n); check += c[r * 1000 + 17]; free(c); }
    printf("check: %lld\n", (long long)check);
    return 0;
}
