// BinX runtime: where one text is in another (String and Bytes: find, find_last, contains,
// replace, split; the parts of a form in http.c).
//
// The usual texts take the quick way: 64 places at a time, by the two bytes of
// the word that texts have least. A text made on purpose can have false hopes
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

// How common each byte is, from 0 (hardly ever) to 255: counted in English and
// French text, code, web pages and a compiled program. The byte that begins a
// letter of several bytes (0xC3 of "é") counts as common: it says nothing more
// than the one after it. Only the speed depends on this table.
static const uint8_t COMMON[256] = {
    237, 210, 192, 218, 131, 154, 140, 142, 193, 173, 246, 126, 98, 114, 104, 102,
    60, 95, 90, 141, 188, 122, 113, 157, 97, 83, 109, 88, 58, 31, 20, 152,
    255, 171, 227, 198, 73, 56, 170, 186, 232, 231, 203, 133, 230, 240, 233, 215,
    201, 195, 177, 160, 161, 149, 159, 121, 134, 144, 225, 207, 191, 222, 206, 167,
    212, 190, 183, 184, 130, 165, 128, 101, 135, 182, 80, 110, 162, 148, 169, 163,
    143, 55, 200, 196, 208, 96, 84, 139, 99, 48, 43, 180, 91, 176, 181, 217,
    238, 252, 228, 242, 243, 254, 234, 229, 244, 249, 151, 223, 245, 241, 250, 247,
    239, 166, 248, 251, 253, 236, 220, 224, 219, 226, 172, 214, 213, 211, 30, 65,
    209, 164, 168, 153, 57, 77, 71, 82, 132, 69, 54, 150, 107, 76, 39, 93,
    49, 204, 47, 44, 189, 11, 86, 127, 5, 50, 92, 94, 38, 0, 35, 87,
    106, 112, 45, 59, 46, 33, 10, 37, 118, 202, 205, 27, 29, 156, 24, 32,
    174, 115, 129, 105, 178, 175, 53, 79, 179, 103, 158, 136, 116, 147, 187, 125,
    138, 78, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255,
    255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255,
    255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255,
    255, 255, 255, 255, 255, 74, 108, 75, 155, 216, 85, 67, 81, 124, 68, 199,
};

// The two places in the word to look for: its rarest byte, and the rarest that
// isn't the same one.
static void rarest(const uint8_t *w, int64_t m, int64_t *one, int64_t *two) {
    int64_t few = m < 256 ? m : 256, a = 0, b = -1;
    int low = COMMON[w[0]], next = 256;
    for (int64_t i = 1; i < few; i++) {
        int c = COMMON[w[i]];
        if (c >= next || w[i] == w[a]) continue;
        if (c < low)
            b = a, next = low, a = i, low = c;
        else
            b = i, next = c;
    }
    if (b < 0) {
        // A long word can still have another one further on.
        b = m - 1;
        while (b > 1 && w[b] == w[a]) b--;
        if (w[b] == w[a]) b = m - 1;
    }
    *one = a;
    *two = b;
}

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

    int64_t near, far;
    rarest(w, m, &near, &far);

    const int64_t places = n - m + 1;
    int64_t at = 0, cost = 0;
    const uint8_t *e = s + near, *f = s + far;
    const Bytes16 one = (Bytes16){0} + w[near], two = (Bytes16){0} + w[far];
#define HOPES(i) ((Bytes16)(at16(e + (i)) == one) & (Bytes16)(at16(f + (i)) == two))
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
        if (e[at] == w[near] && f[at] == w[far] && memcmp(s + at, w, (size_t)m) == 0) return at;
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
    int64_t near, far;
    rarest(w, m, &near, &far);

    // `at`: the places below it are still to be looked at.
    int64_t at = n - m + 1, cost = 0;
    const int64_t places = at;
    const uint8_t *e = s + near, *f = s + far;
    const Bytes16 one = (Bytes16){0} + w[near], two = (Bytes16){0} + w[far];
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
            if (e[at] != w[near] || f[at] != w[far]) continue;
            if (memcmp(s + at, w, (size_t)m) == 0) return at;
            cost += m;
            if (cost > AT_FIRST + PATIENCE * (places - at)) return turned(s, at + m - 1, w, m);
        }
    }
    return -1;
}

// ---------------------------------------------------------------- one of several words
//
// Each word is in one of 8 groups. For one, two or three places in the words
// two small tables say which groups may have a byte with this lower half there,
// and which one with this upper half. So 16 bytes are asked at once, and only
// where a group is left after all of them is the text compared with the group's
// words. (The idea is Teddy's, by Geoffrey Langdale, in Intel's Hyperscan.
// There it's always the first three bytes; here it's the places where these
// words have bytes that texts have least, and as few of them as will do.)

#if defined(__aarch64__)
#include <arm_neon.h>
typedef uint8x16_t Row;
#define CAN_LOOK_UP 1
#define WITH_LOOK_UP
#define ROW(p) vld1q_u8(p)
#define LOOK_UP(table, v) vqtbl1q_u8(table, v)
#define LOWER(v) vandq_u8(v, vdupq_n_u8(15))
#define UPPER(v) vshrq_n_u8(v, 4)
#define BOTH(a, b) vandq_u8(a, b)
#define EITHER(a, b) vorrq_u8(a, b)
#define NOTHING(v) (vmaxvq_u32(vreinterpretq_u32_u8(v)) == 0)
#else
#include <tmmintrin.h>
typedef __m128i Row;
#define CAN_LOOK_UP __builtin_cpu_supports("ssse3")
#define WITH_LOOK_UP __attribute__((target("ssse3")))
#define ROW(p) _mm_loadu_si128((const __m128i *)(p))
#define LOOK_UP(table, v) _mm_shuffle_epi8(table, v)
#define LOWER(v) _mm_and_si128(v, _mm_set1_epi8(15))
#define UPPER(v) _mm_and_si128(_mm_srli_epi16(v, 4), _mm_set1_epi8(15))
#define BOTH(a, b) _mm_and_si128(a, b)
#define EITHER(a, b) _mm_or_si128(a, b)
#define NOTHING(v) (_mm_movemask_epi8(_mm_cmpeq_epi8(v, _mm_setzero_si128())) == 0xffff)
#endif

typedef struct {
    const BxFindWord *words;
    int64_t n;
    int any_case;
    int ways, place[3];     // how many places in the words are asked, and which
    uint8_t low[3][16], high[3][16];
    uint8_t groups[256];    // for one byte at a time, at place[0]
    int64_t cost;           // of false hopes
} Several;

static int is_letter(uint8_t c) { return (c | 32) >= 'a' && (c | 32) <= 'z'; }

static int same_but_case(const uint8_t *a, const uint8_t *b, int64_t n) {
    for (int64_t i = 0; i < n; i++)
        if (a[i] != b[i] && !((a[i] ^ b[i]) == 32 && is_letter(a[i]))) return 0;
    return 1;
}

static int begins(Several *f, const uint8_t *s, int64_t left, unsigned groups) {
    for (int64_t i = 0; i < f->n; i++) {
        const BxFindWord *w = &f->words[i];
        if (!(groups >> (i & 7) & 1) || w->len > left) continue;
        if (f->any_case ? same_but_case(s, w->data, w->len) : memcmp(s, w->data, (size_t)w->len) == 0) return 1;
        f->cost += w->len;
    }
    return 0;
}

// Which part of a text is this byte, about? COMMON has only the order: 12
// steps down are half as many.
static double part(uint8_t c, int any_case) {
    double all = (double)((12 + COMMON[c] % 12) << (COMMON[c] / 12)) * 2.5e-9;
    return any_case && is_letter(c) ? all + (double)((12 + COMMON[c ^ 32] % 12) << (COMMON[c ^ 32] / 12)) * 2.5e-9 : all;
}

// The places to ask: one more only if it saves more than it costs.
static void choose(Several *f, int64_t shortest, double *hope) {
    double best = 1e9;
    for (int64_t i = 0; i < f->n; i++) hope[i] = 1;
    f->ways = 0;
    for (int way = 0; way < 3 && way < shortest; way++) {
        double least = 1e9;
        int at = 0;
        for (int o = 0; o < shortest; o++) {
            if ((way > 0 && o == f->place[0]) || (way > 1 && o == f->place[1])) continue;
            double sum = 0;
            for (int64_t i = 0; i < f->n; i++) sum += hope[i] * part(f->words[i].data[o], f->any_case);
            if (sum < least) least = sum, at = o;
        }
        double cost = 0.025 * (way + 1) + 6 * least;
        if (cost >= best) break;
        best = cost;
        f->place[way] = at;
        f->ways = way + 1;
        for (int64_t i = 0; i < f->n; i++) hope[i] *= part(f->words[i].data[at], f->any_case);
    }
    for (int64_t i = 0; i < f->n; i++)
        for (int way = 0; way < f->ways; way++) {
            uint8_t c = f->words[i].data[f->place[way]], group = (uint8_t)(1 << (i & 7));
            for (int turn = 0; turn < 2; turn++) {
                f->low[way][c & 15] |= group;
                f->high[way][c >> 4] |= group;
                if (way == 0) f->groups[c] |= group;
                if (!f->any_case || !is_letter(c)) break;
                c ^= 32;
            }
        }
}

WITH_LOOK_UP static inline __attribute__((always_inline)) Row left_over(const uint8_t *s, const Several *f, const Row *low,
                                                                        const Row *high, int ways) {
    Row v = ROW(s + f->place[0]);
    Row r = BOTH(LOOK_UP(low[0], LOWER(v)), LOOK_UP(high[0], UPPER(v)));
    for (int way = 1; way < ways; way++) {
        v = ROW(s + f->place[way]);
        r = BOTH(r, BOTH(LOOK_UP(low[way], LOWER(v)), LOOK_UP(high[way], UPPER(v))));
    }
    return r;
}

// Where one begins, from `at` on. Or -2 - the place where it stopped: at the
// last bytes of the text, or because false hopes cost too much.
WITH_LOOK_UP static inline __attribute__((always_inline)) int64_t rows(Several *f, const uint8_t *s, int64_t n, int64_t at, int ways) {
    Row low[3], high[3];
    for (int way = 0; way < 3; way++) low[way] = ROW(f->low[way]), high[way] = ROW(f->high[way]);
    const int64_t from = at;
    for (; at + 64 + 32 <= n; at += 64) {
        Row a = left_over(s + at, f, low, high, ways), b = left_over(s + at + 16, f, low, high, ways);
        Row c = left_over(s + at + 32, f, low, high, ways), d = left_over(s + at + 48, f, low, high, ways);
        if (__builtin_expect(NOTHING(EITHER(EITHER(a, b), EITHER(c, d))), 1)) continue;
        uint64_t eights[8];
        memcpy(eights, &a, 16);
        memcpy(eights + 2, &b, 16);
        memcpy(eights + 4, &c, 16);
        memcpy(eights + 6, &d, 16);
        for (int i = 0; i < 8; i++)
            for (uint64_t left = eights[i]; left;) {
                int bit = __builtin_ctzll(left) & ~7;
                int64_t p = at + i * 8 + bit / 8;
                if (begins(f, s + p, n - p, (unsigned)(left >> bit) & 255)) return p;
                left &= ~(0xffull << bit);
            }
        if (f->cost > AT_FIRST + PATIENCE * (at - from)) return -2 - (at + 64);
    }
    return -2 - at;
}

WITH_LOOK_UP static int64_t by_rows(Several *f, const uint8_t *s, int64_t n, int64_t at) {
    if (f->ways == 1) return rows(f, s, n, at, 1);
    if (f->ways == 2) return rows(f, s, n, at, 2);
    return rows(f, s, n, at, 3);
}

static uint8_t *in_lower(const uint8_t *s, int64_t n) {
    uint8_t *b = malloc((size_t)n + 1);
    if (!b) bx_panic_msg("out of memory");
    for (int64_t i = 0; i < n; i++) b[i] = s[i] >= 'A' && s[i] <= 'Z' ? s[i] | 32 : s[i];
    return b;
}

// Word by word, for a text with false hopes everywhere: `bx_find` takes no
// longer for those. In pieces that grow, so that a word that isn't there
// doesn't cost the whole text when another one begins nearby.
static int64_t one_by_one(const Several *f, const uint8_t *s, int64_t n, int64_t at) {
    int64_t longest = 0, size = AT_FIRST;
    for (int64_t i = 0; i < f->n; i++)
        if (f->words[i].len > longest) longest = f->words[i].len;
    if (size < longest) size = longest;

    for (; at < n; at += size, size *= 2) {
        // The places `at` to `at + size`, and what a word there can need.
        int64_t left = n - at, end = size - 1 + longest < left ? size - 1 + longest : left, best = -1;
        uint8_t *text = f->any_case ? in_lower(s + at, end) : NULL;
        for (int64_t i = 0; i < f->n; i++) {
            const BxFindWord *w = &f->words[i];
            // Only what begins before the best one is still of use.
            int64_t need = (best < 0 ? size : best) - 1 + w->len;
            uint8_t *word = f->any_case ? in_lower(w->data, w->len) : NULL;
            int64_t p = bx_find(text ? (char *)text : (const char *)s + at, need < end ? need : end,
                                word ? (char *)word : (const char *)w->data, w->len);
            free(word);
            if (p >= 0) best = p;
        }
        free(text);
        if (best >= 0) return at + best;
    }
    return -1;
}

// Where the first of `words` begins, from `at` on, or -1.
int64_t bx_find_any(const char *text, int64_t n, const BxFindWord *words, int64_t count, int64_t at, int any_case) {
    const uint8_t *s = (const uint8_t *)text;
    if (count == 0) return -1;
    int64_t shortest = 32;
    for (int64_t i = 0; i < count; i++)
        if (words[i].len < shortest) shortest = words[i].len;
    if (shortest == 0) return at;
    if (count == 1 && !any_case) {
        int64_t p = bx_find(text + at, n - at, (const char *)words[0].data, words[0].len);
        return p < 0 ? -1 : at + p;
    }

    Several f = {.words = words, .n = count, .any_case = any_case};
    double few[32], *hope = count <= 32 ? few : malloc((size_t)count * sizeof *hope);
    if (!hope) bx_panic_msg("out of memory");
    choose(&f, shortest, hope);
    if (hope != few) free(hope);

    const int64_t from = at;
    if (CAN_LOOK_UP && n - at >= 96) {
        int64_t p = by_rows(&f, s, n, at);
        if (p >= 0) return p;
        at = -2 - p;
    }
    for (const int64_t ask = f.place[0]; at + shortest <= n; at++) {
        if (f.groups[s[at + ask]] && begins(&f, s + at, n - at, f.groups[s[at + ask]])) return at;
        if (f.cost > AT_FIRST + PATIENCE * (at - from)) return one_by_one(&f, s, n, at + 1);
    }
    return -1;
}
