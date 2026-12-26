// Reads a TLS client's first message from stdin, `argv[1]` bytes at a time
// (0: all at once), and prints what runtime/ja4.c says of it.
#include "ja4.h"
#include <stdio.h>
#include <stdlib.h>

void bx_fatal(const char *why) {
    puts(why);
    exit(1);
}

int main(int argc, char **argv) {
    static uint8_t b[70000];
    size_t n = fread(b, 1, sizeof b, stdin), step = argc > 1 ? (size_t)atoi(argv[1]) : 0;
    if (!step) step = n ? n : 1;
    BxHello h = {0};
    for (size_t i = 0; i < n; i += step) bx_hello_take(&h, b + i, n - i < step ? n - i : step);
    printf("%s|%s|%d\n", h.ja4, h.site, h.done);
    bx_hello_end(&h);
}
