// The benchmark job in C, as a floor for the others: the same totals as
// totals.cbl and the BinX version, read 1 MB at a time.
//   cc -O2 totals.c -o totals_c && ./totals_c cobol_benchmark.dat
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>

enum { REC = 100, BLOCK = REC * 10000 };

static int64_t packed(const unsigned char *p, int size) {
    int64_t n = 0;
    for (int i = 0; i < size - 1; i++) {
        int hi = p[i] >> 4, lo = p[i] & 15;
        if (hi > 9 || lo > 9) { fprintf(stderr, "bad packed decimal\n"); exit(1); }
        n = n * 100 + hi * 10 + lo;
    }
    int d = p[size - 1] >> 4, sign = p[size - 1] & 15;
    if (d > 9 || sign < 10) { fprintf(stderr, "bad packed decimal\n"); exit(1); }
    n = n * 10 + d;
    return (sign == 13 || sign == 11) ? -n : n;
}

int main(int argc, char **argv) {
    if (argc < 2) { fprintf(stderr, "usage: totals_c <file>\n"); return 2; }
    FILE *f = fopen(argv[1], "rb");
    if (!f) { perror(argv[1]); return 1; }
    static unsigned char buf[BLOCK];
    int64_t records = 0, cents = 0, negative = 0, tx = 0, type_a = 0;
    size_t n;
    while ((n = fread(buf, 1, BLOCK, f)) > 0) {
        for (size_t at = 0; at + REC <= n; at += REC) {
            const unsigned char *r = buf + at;
            int64_t c = packed(r + 10, 8);
            cents += c;
            negative += c < 0;
            tx += (int32_t)((uint32_t)r[18] << 24 | (uint32_t)r[19] << 16 | (uint32_t)r[20] << 8 | r[21]);
            type_a += r[22] == 0xC1;
            records++;
        }
    }
    fclose(f);
    printf("records %lld\nbalance_cents %lld\nnegative %lld\ntx_count %lld\ntype_a %lld\ntype_b %lld\n",
           (long long)records, (long long)cents, (long long)negative, (long long)tx, (long long)type_a,
           (long long)(records - type_a));
    return 0;
}
