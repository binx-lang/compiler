#include <ctype.h>
#include <math.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include "binx.h"

int64_t add(int64_t a, int64_t b) { return a + b; }
double half(double x) { return x / 2; }
bool is_even(int64_t n) { return n % 2 == 0; }
binx_result shout(binx_text t) {
    char *p = malloc(t.len + 1);
    for (size_t i = 0; i <= strlen(t.data); i++) p[i] = (t.data[i] & 0x80) ? t.data[i] : (char)toupper(t.data[i]);
    binx_result r = binx_give(p, t.len);
    free(p);
    return r;
}
binx_result turned(binx_bytes d) {
    uint8_t *p = malloc(d.len + 1);
    for (size_t i = 0; i < d.len; i++) p[i] = d.data[d.len - 1 - i];
    binx_result r = binx_give(p, d.len);
    free(p);
    return r;
}
bool first_number(binx_text t, int64_t *out) {
    const char *p = t.data;
    while (*p && !isdigit((unsigned char)*p)) p++;
    if (!*p) return false;
    *out = atoll(p);
    return true;
}
bool root(double x, double *out) { if (x < 0) return false; *out = sqrt(x); return true; }
bool flag(int64_t n, bool *out) { if (n < 0) return false; *out = n == 1; return true; }
binx_result after(binx_text t, binx_text sep) {
    const char *p = strstr(t.data, sep.data);
    if (!p) return binx_none();
    p += sep.len;
    return binx_give(p, strlen(p));
}
binx_result seen(const int64_t *n, const double *x, const bool *b, binx_text s, binx_bytes d) {
    char out[200];
    int k = snprintf(out, sizeof out, "%lld %.1f %d %s %zu", n ? (long long)*n : -1LL, x ? *x : -1.0, b ? *b : -1, s.data ? s.data : "none", d.data ? d.len : 99);
    return binx_give(out, (size_t)k);
}
binx_result eight(int64_t a, double b, bool c, binx_text d, binx_bytes e, const int64_t *f, binx_text g, int64_t h) {
    char out[200];
    int k = snprintf(out, sizeof out, "%lld %.1f %d [%s] %zu %lld %s %lld", (long long)a, b, c, d.data, e.len, f ? (long long)*f : 0LL, g.data, (long long)h);
    return binx_give(out, (size_t)k);
}
static int64_t total;
void count_up(void) { total++; }
int64_t counted(void) { return total; }
binx_result bad_text(void) { return binx_give("\xff\xfe", 2); }
binx_result nothing(void) { return binx_none(); }
void crash(void) { *(volatile int *)8 = 1; }
