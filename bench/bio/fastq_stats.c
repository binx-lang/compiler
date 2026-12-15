// The same FASTQ statistics as fastq_stats.bx, in plain C.
//   cc -O2 fastq_stats.c -o fastq_stats_c && ./fastq_stats_c reads.fastq
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

int main(int argc, char **argv) {
    if (argc < 2) { fprintf(stderr, "usage: fastq_stats_c FILE.fastq\n"); return 1; }
    FILE *f = fopen(argv[1], "r");
    if (!f) { perror(argv[1]); return 1; }
    const int k = 11;
    const int64_t mask = (1LL << (2 * k)) - 1;
    // Base codes by byte value: A C G T are 0..3, everything else -1.
    int64_t codes[256];
    for (int i = 0; i < 256; i++) codes[i] = -1;
    codes['A'] = 0;
    codes['C'] = 1;
    codes['G'] = 2;
    codes['T'] = 3;
    int64_t *counts = calloc((size_t)1 << (2 * k), sizeof(int64_t));
    int64_t reads = 0, bases = 0, gc = 0, qual = 0, line_no = 0;
    char *line = NULL;
    size_t cap = 0;
    ssize_t len;
    while ((len = getline(&line, &cap, f)) > 0) {
        if (line[len - 1] == '\n') len--;
        int kind = line_no++ % 4;
        if (kind == 1) {
            reads++;
            bases += len;
            int64_t kmer = 0, have = 0;
            for (ssize_t i = 0; i < len; i++) {
                int64_t c = codes[(unsigned char)line[i]];
                if (c < 0) { have = 0; continue; }
                if (c == 1 || c == 2) gc++;
                kmer = ((kmer << 2) | c) & mask;
                if (++have >= k) counts[kmer]++;
            }
        } else if (kind == 3) {
            for (ssize_t i = 0; i < len; i++) qual += (unsigned char)line[i] - 33;
        }
    }
    int64_t distinct = 0, top = 0;
    for (int64_t i = 0; i <= mask; i++) {
        if (counts[i] > 0) distinct++;
        if (counts[i] > top) top = counts[i];
    }
    printf("reads %lld, bases %lld\n", (long long)reads, (long long)bases);
    printf("GC %lld (x0.01 %%), mean quality %lld (x0.01)\n", (long long)(gc * 10000 / bases), (long long)(qual * 100 / bases));
    printf("distinct %d-mers %lld, most common seen %lld times\n", k, (long long)distinct, (long long)top);
    return 0;
}
