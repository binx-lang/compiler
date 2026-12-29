// BinX runtime: where one text is in another (String and Bytes: find, find_last, contains,
// replace, split; the parts of a form in http.c).
//
// The usual texts take the quick way: 64 places at a time, by the first and the
// last byte of the word. A text made on purpose can have false hopes
// everywhere ("aaaa...", looked through for "aaaa...ab"), and then every place
// costs the length of the word: 1 MB took 2 seconds, on macOS also with
// memmem. So the quick way counts what false hopes cost, and past a limit the
// rest is searched the Two-Way way, which looks at each byte twice at most.

#include "bx.h"
#include <stdlib.h>
#include <string.h>

typedef uint8_t Bytes16 __attribute__((vector_size(16)));
typedef uint64_t Halves __attribute__((vector_size(16)));

static inline Bytes16 at16(const uint8_t *p) {
    Bytes16 v;
    memcpy(&v, p, 16);
    return v;
}

static inline int any(Bytes16 v) {
    Halves h = (Halves)v;
    return (h[0] | h[1]) != 0;
}

// ---------------------------------------------------------------- Two-Way
//
// Maxime Crochemore and Dominique Perrin, "Two-way string-matching" (1991).
// The word is cut in two where its repetitions show best. The right part is
// compared first, forward, then the left part, backward; a difference on the
// right moves the word past it.

// Where the largest end of the word starts, less one, in the order of the bytes
// (or in the opposite one), and how often that end repeats.
static int64_t largest_end(const uint8_t *w, int64_t m, int opposite, int64_t *period) {
    int64_t best = -1, at = 0, k = 1, p = 1;
    while (at + k < m) {
        uint8_t a = w[at + k], b = w[best + k];
        if (a == b) {
            if (k == p) at += p, k = 1;
            else k++;
        } else if ((a < b) != opposite) {
            at += k;
            k = 1;
            p = at - best;
        } else {
            best = at++;
            k = p = 1;
        }
    }
    *period = p;
    return best;
}

static int64_t two_way(const uint8_t *s, int64_t n, const uint8_t *w, int64_t m) {
    int64_t p, q;
    int64_t cut = largest_end(w, m, 0, &p), other = largest_end(w, m, 1, &q);
    if (other > cut) cut = other, p = q;

    if (memcmp(w, w + p, (size_t)(cut + 1)) == 0) {
        // The whole word repeats every p bytes: after a match of the right part,
        // the first m - p bytes at the next place are known.
        int64_t known = -1;
        for (int64_t at = 0; at <= n - m;) {
            int64_t i = (cut > known ? cut : known) + 1;
            while (i < m && w[i] == s[at + i]) i++;
            if (i < m) {
                at += i - cut;
                known = -1;
                continue;
            }
            i = cut;
            while (i > known && w[i] == s[at + i]) i--;
            if (i <= known) return at;
            at += p;
            known = m - p - 1;
        }
        return -1;
    }

    int64_t left = cut + 1, right = m - cut - 1;
    p = (left > right ? left : right) + 1;
    for (int64_t at = 0; at <= n - m;) {
        int64_t i = cut + 1;
        while (i < m && w[i] == s[at + i]) i++;
        if (i < m) {
            at += i - cut;
            continue;
        }
        i = cut;
        while (i >= 0 && w[i] == s[at + i]) i--;
        if (i < 0) return at;
        at += p;
    }
    return -1;
}

// ---------------------------------------------------------------- the quick way

// The bytes the false hopes may cost for each byte of text, and before that
// counts.
#define PATIENCE 4
#define AT_FIRST 4096

// Where the first `w` (m bytes) is in `s` (n bytes), or -1.
int64_t bx_find(const char *text, int64_t n, const char *word, int64_t m) {
    const uint8_t *s = (const uint8_t *)text, *w = (const uint8_t *)word;
    if (m == 0) return 0;
    if (n < m) return -1;
    if (m == 1) {
        const uint8_t *p = memchr(s, w[0], (size_t)n);
        return p ? p - s : -1;
    }

    // A short text: from one place of its first byte to the next.
    if (n <= 64) {
        for (const uint8_t *p = s, *last = s + n - m; p <= last; p++) {
            p = memchr(p, w[0], (size_t)(last - p + 1));
            if (!p) return -1;
            if (bx_same(p + 1, w + 1, m - 1)) return p - s;
        }
        return -1;
    }

    // Two bytes of the word that differ, when it has them: the first, and the
    // last that isn't the same.
    int64_t far = m - 1;
    while (far > 1 && w[far] == w[0]) far--;
    if (w[far] == w[0]) far = m - 1;

    const int64_t places = n - m + 1;
    int64_t at = 0, cost = 0;
    const uint8_t *f = s + far;
    const Bytes16 one = (Bytes16){0} + w[0], two = (Bytes16){0} + w[far];
#define HOPES(i) ((Bytes16)(at16(s + (i)) == one) & (Bytes16)(at16(f + (i)) == two))
    while (at + 16 <= places) {
        if (at + 64 <= places) {
            Bytes16 a = HOPES(at), b = HOPES(at + 16), c = HOPES(at + 32), d = HOPES(at + 48);
            if (!any(a | b | c | d)) {
                at += 64;
                continue;
            }
        }
        Halves h = (Halves)HOPES(at);
        for (int half = 0; half < 2; half++) {
            for (uint64_t left = h[half]; left;) {
                int bit = __builtin_ctzll(left) & ~7;
                int64_t i = at + 8 * half + bit / 8;
                // Eight bytes tell most false hopes, without a call.
                int64_t few = m < 8 ? m : 8, same = 0;
                while (same < few && s[i + same] == w[same]) same++;
                if (same == few) {
                    if (memcmp(s + i + few, w + few, (size_t)(m - few)) == 0) return i;
                    cost += m;
                    if (cost > AT_FIRST + PATIENCE * i) {
                        int64_t rest = two_way(s + i + 1, n - i - 1, w, m);
                        return rest < 0 ? -1 : i + 1 + rest;
                    }
                }
                left &= ~(0xffull << bit);
            }
        }
        at += 16;
    }
    for (; at < places; at++)
        if (s[at] == w[0] && f[at] == w[far] && memcmp(s + at, w, (size_t)m) == 0) return at;
    return -1;
}

// ---------------------------------------------------------------- the last one

// Text and word turned around: the last one is the first.
static int64_t turned(const uint8_t *s, int64_t n, const uint8_t *w, int64_t m) {
    uint8_t *b = malloc((size_t)(n + m));
    if (!b) bx_panic_msg("out of memory");
    for (int64_t i = 0; i < n; i++) b[i] = s[n - 1 - i];
    for (int64_t i = 0; i < m; i++) b[n + i] = w[m - 1 - i];
    int64_t at = two_way(b, n, b + n, m);
    free(b);
    return at < 0 ? -1 : n - at - m;
}

// Where the last `w` is, or -1: the quick way from the end.
int64_t bx_find_last(const char *text, int64_t n, const char *word, int64_t m) {
    const uint8_t *s = (const uint8_t *)text, *w = (const uint8_t *)word;
    if (m == 0) return n;
    if (n < m) return -1;
    int64_t far = m - 1;
    while (far > 1 && w[far] == w[0]) far--;
    if (w[far] == w[0]) far = m - 1;

    // `at`: the places below it are still to be looked at.
    int64_t at = n - m + 1, cost = 0;
    const int64_t places = at;
    const uint8_t *f = s + far;
    const Bytes16 one = (Bytes16){0} + w[0], two = (Bytes16){0} + w[far];
    while (at > 0) {
        if (at >= 64 && !any(HOPES(at - 16) | HOPES(at - 32) | HOPES(at - 48) | HOPES(at - 64))) {
            at -= 64;
            continue;
        }
        if (at >= 16 && !any(HOPES(at - 16))) {
            at -= 16;
            continue;
        }
        for (int64_t stop = at >= 16 ? at - 16 : 0; at > stop;) {
            at--;
            if (s[at] != w[0] || f[at] != w[far]) continue;
            if (memcmp(s + at, w, (size_t)m) == 0) return at;
            cost += m;
            if (cost > AT_FIRST + PATIENCE * (places - at)) return turned(s, at + m - 1, w, m);
        }
    }
    return -1;
}
