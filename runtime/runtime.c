// BinX runtime (milestone 1): printing, string equality and runtime errors.
// Linked into every BinX program. Kept deliberately tiny.

#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

// A BinX string: length followed by UTF-8 bytes (not NUL-terminated).
typedef struct {
    int64_t len;
    char data[];
} BxStr;

void bx_print_int(int64_t v) { printf("%lld", (long long)v); }

void bx_print_bool(int64_t v) { fputs(v ? "true" : "false", stdout); }

void bx_print_str(const BxStr *s) { fwrite(s->data, 1, (size_t)s->len, stdout); }

void bx_print_newline(void) { putchar('\n'); }

int64_t bx_str_eq(const BxStr *a, const BxStr *b) {
    return a->len == b->len && memcmp(a->data, b->data, (size_t)a->len) == 0;
}

// Called by compiled code on overflow, division by zero, etc.
// Exits with status 101 instead of silently producing a wrong result.
void bx_panic(const BxStr *msg, int64_t line) {
    fflush(stdout);
    fprintf(stderr, "panic: %.*s (line %lld)\n", (int)msg->len, msg->data, (long long)line);
    exit(101);
}
