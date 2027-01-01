// Dates as text: time.Time's `iso()` and `format(layout)`, and what JSON
// writes for a Time (std/time.bx says what each letter of a layout means).
// The playground's interpreter has the same in src/interp.rs (time_iso,
// time_format). Below them, reading the usual ISO 8601 text (time.parse).

#include "bx.h"

#include <stdlib.h>
#include <string.h>

// Each name with its length. Copied 9 bytes at a time whatever the length
// (SLACK is there for it), which needs no call.
typedef struct {
    char text[10];
    unsigned char len;
} Name;

enum { LONGEST = 9, SLACK = 16 };

static const Name MONTHS[] = {{"January", 7}, {"February", 8}, {"March", 5},     {"April", 5},   {"May", 3},      {"June", 4},
                              {"July", 4},    {"August", 6},   {"September", 9}, {"October", 7}, {"November", 8}, {"December", 8}};
static const Name DAYS[] = {{"Monday", 6}, {"Tuesday", 7}, {"Wednesday", 9}, {"Thursday", 8}, {"Friday", 6}, {"Saturday", 8}, {"Sunday", 6}};

static char *name(char *p, const Name *n, int64_t letters) {
    memcpy(p, n->text, LONGEST);
    return p + (letters == 4 ? n->len : 3);
}

static int64_t fdiv(int64_t a, int64_t b) {
    int64_t q = a / b;
    return (a % b != 0 && a < 0) ? q - 1 : q; // b > 0
}

// The date and time of day that clocks `off` seconds east of UTC show.
typedef struct {
    int64_t days; // since 1970-01-01
    int year, month, day, hour, minute, second, nano;
} Clock;

// Less than a day east or west, as every real one is: what's written below has room
// for two digits of hours, and a file of zones may say anything.
static int64_t near_utc(int64_t off) { return off > 86399 ? 86399 : off < -86399 ? -86399 : off; }

static Clock clock_at(int64_t ns, int64_t off) {
    off = near_utc(off);
    // Seconds first, then the offset: the very last moments don't overflow.
    int64_t secs = fdiv(ns, 1000000000);
    int nano = (int)(ns - secs * 1000000000);
    secs += off;
    int64_t days = fdiv(secs, 86400);
    int rest = (int)(secs - days * 86400);
    // The date, with multiplications where other ways divide: "Euclidean
    // affine functions and their application to calendar algorithms" (Neri
    // and Schneider, 2022). Counted from the 1st of March of the year 0, so
    // a leap day comes last; `yday` is the day of such a year.
    uint32_t n = 4 * (uint32_t)(days + 719468) + 3;
    uint32_t century = n / 146097, in_century = n % 146097 | 3;
    uint64_t p = (uint64_t)2939745 * in_century;
    uint32_t yday = (uint32_t)p / 2939745 / 4;
    uint32_t m = 2141 * yday + 197913;
    int next = yday >= 306; // January and February
    return (Clock){days,
                   (int)(100 * century + (uint32_t)(p >> 32)) + next,
                   (int)(m >> 16) - (next ? 12 : 0),
                   (int)((m & 0xffff) / 2141) + 1,
                   rest / 3600,
                   rest / 60 % 60,
                   rest % 60,
                   nano};
}

// `n` with `width` digits, zeros in front.
static char *digits(char *p, int n, int width) {
    for (int i = width - 1; i >= 0; i--, n /= 10) p[i] = (char)('0' + n % 10);
    return p + width;
}

// Two digits at once: "00" to "99".
static const char PAIRS[] =
    "0001020304050607080910111213141516171819"
    "2021222324252627282930313233343536373839"
    "4041424344454647484950515253545556575859"
    "6061626364656667686970717273747576777879"
    "8081828384858687888990919293949596979899";

static char *two(char *p, int n) {
    memcpy(p, PAIRS + 2 * n, 2);
    return p + 2;
}

static char *four(char *p, int n) { return two(two(p, n / 100), n % 100); }

static char *pair(char *p, char a, char b) {
    p[0] = a;
    p[1] = b;
    return p + 2;
}

// 1 or 2 digits.
static char *few(char *p, int n) {
    if (n >= 10) return two(p, n);
    *p = (char)('0' + n);
    return p + 1;
}

static char *copy(char *p, const char *s, size_t n) {
    memcpy(p, s, n);
    return p + n;
}

// +05:30, or +0530 without the colon; with the seconds too when it has any,
// as zones had before 1900.
static char *offset(char *p, int64_t off, int colon) {
    off = near_utc(off);
    int a = (int)(off < 0 ? -off : off);
    *p++ = off < 0 ? '-' : '+';
    p = two(p, a / 3600);
    if (colon) *p++ = ':';
    p = two(p, a / 60 % 60);
    if (a % 60) {
        if (colon) *p++ = ':';
        p = two(p, a % 60);
    }
    return p;
}

// 2026-12-17T14:30:05Z, with a fraction only when there is one, and the
// offset when it isn't UTC. Writes at most 40 characters: how many.
int bx_date_iso(char *out, int64_t ns, int64_t off) {
    Clock c = clock_at(ns, off);
    char *p = four(out, c.year);
    *p++ = '-';
    p = two(p, c.month);
    *p++ = '-';
    p = two(p, c.day);
    *p++ = 'T';
    p = two(p, c.hour);
    *p++ = ':';
    p = two(p, c.minute);
    *p++ = ':';
    p = two(p, c.second);
    if (c.nano) {
        *p++ = '.';
        p = digits(p, c.nano, 9);
        while (p[-1] == '0') p--;
    }
    if (off) p = offset(p, off, 1);
    else *p++ = 'Z';
    return (int)(p - out);
}

BxStr *bx_time_iso(int64_t ns, int64_t off) {
    char buf[48];
    return bx_str_from(buf, bx_date_iso(buf, ns, off));
}

// The letter `c`, written `n` times in a row, as `c` tokens go. NULL: it
// isn't one, and is copied.
static char *token(char *p, char c, int64_t n, const Clock *t, int64_t off, const BxStr *abbr) {
    switch (c) {
    case 'Y': return n == 4 ? four(p, t->year) : n == 2 ? two(p, t->year % 100) : NULL;
    case 'M':
        if (n == 3 || n == 4) return name(p, &MONTHS[t->month - 1], n);
        return n == 2 ? two(p, t->month) : n == 1 ? few(p, t->month) : NULL;
    case 'd': // 1970-01-01 was a Thursday
        return n == 3 || n == 4 ? name(p, &DAYS[((t->days + 3) % 7 + 7) % 7], n) : NULL;
    case 'D': return n == 2 ? two(p, t->day) : n == 1 ? few(p, t->day) : NULL;
    case 'H': return n == 2 ? two(p, t->hour) : n == 1 ? few(p, t->hour) : NULL;
    case 'h': {
        int half = t->hour % 12 ? t->hour % 12 : 12;
        return n == 2 ? two(p, half) : n == 1 ? few(p, half) : NULL;
    }
    case 'm': return n == 2 ? two(p, t->minute) : NULL;
    case 's': return n == 2 ? two(p, t->second) : NULL;
    case 'S':
        return n == 9 ? digits(p, t->nano, 9) : n == 6 ? digits(p, t->nano / 1000, 6)
             : n == 3 ? digits(p, t->nano / 1000000, 3) : NULL;
    case 'A': return n == 1 ? pair(p, t->hour < 12 ? 'A' : 'P', 'M') : NULL;
    case 'a': return n == 1 ? pair(p, t->hour < 12 ? 'a' : 'p', 'm') : NULL;
    case 'Z': return n <= 2 ? offset(p, off, n == 1) : NULL;
    case 'z':
        if (n != 1) return NULL;
        if (abbr->len) return copy(p, abbr->data, (size_t)abbr->len);
        return off ? offset(p, off, 1) : copy(p, "UTC", 3);
    default: return NULL;
    }
}

// `abbr`: the named zone's abbreviation, for `z`; empty when there's no zone.
BxStr *bx_time_format(const BxStr *layout, int64_t ns, int64_t off, const BxStr *abbr) {
    // The most a letter becomes: a name, "+05:17:32" or `abbr`.
    int64_t most = abbr->len > LONGEST ? abbr->len : LONGEST, room;
    if (__builtin_mul_overflow(layout->len, most, &room) || __builtin_add_overflow(room, SLACK, &room))
        bx_panic_msg("this text would be too long");
    char small[256], *out = small;
    if (room > (int64_t)sizeof small && !(out = malloc((size_t)room))) bx_fatal("out of memory");
    Clock t = clock_at(ns, off);
    char *p = out;
    const char *s = layout->data, *end = s + layout->len;
    while (s < end) {
        if (*s == '[') { // [these words] are copied
            const char *close = memchr(s, ']', (size_t)(end - s));
            p = copy(p, s + 1, (size_t)((close ? close : end) - s - 1));
            s = close ? close + 1 : end;
            continue;
        }
        const char *run = s + 1;
        while (run < end && *run == *s) run++;
        char *next = token(p, *s, run - s, &t, off, abbr);
        if (next) p = next;
        else for (const char *q = s; q < run; q++) *p++ = *q;
        s = run;
    }
    BxStr *r = bx_str_from(out, p - out);
    if (out != small) free(out);
    return r;
}

// ---------------------------------------------------------------- reading

// Two digits as a number; anything else sets `bad`.
static inline __attribute__((always_inline)) int64_t two_at(const char *s, unsigned *bad) {
    unsigned a = (unsigned char)s[0] - '0', b = (unsigned char)s[1] - '0';
    *bad |= (a > 9) | (b > 9);
    return a * 10 + b;
}

static inline __attribute__((always_inline)) int64_t days_since_1970(int64_t y, int64_t m, int64_t d) {
    y -= m <= 2; // years from the 1st of March, so a leap day comes last
    int64_t era = y / 400, in_era = y % 400; // y >= 0
    int64_t yday = (153 * (m + (m > 2 ? -3 : 9)) + 2) / 5 + d - 1;
    return era * 146097 + in_era * 365 + in_era / 4 - in_era / 100 + yday - 719468;
}

/*
  The nanoseconds since 1970 of text in its usual form:

    2026-12-17T14:30:05   then a fraction of up to 9 digits or none,
                          then Z, an offset like -05:00, or nothing

  NOT_READ for any other: `time.parse` (std/time.bx) then reads it step by
  step, and knows what to say when it's wrong.
*/
int64_t bx_time_read(const BxStr *text) {
    const int64_t NOT_READ = -INT64_MAX;
    const char *s = text->data;
    int64_t n = text->len;
    if (n < 19 || s[4] != '-' || s[7] != '-' || (s[10] != 'T' && s[10] != ' ') || s[13] != ':' || s[16] != ':') return NOT_READ;
    unsigned bad = 0;
    int64_t y = two_at(s, &bad) * 100 + two_at(s + 2, &bad), mo = two_at(s + 5, &bad), d = two_at(s + 8, &bad);
    int64_t h = two_at(s + 11, &bad), mi = two_at(s + 14, &bad), sec = two_at(s + 17, &bad);
    // Years whose every moment an Int of nanoseconds holds.
    if (bad || y < 1678 || y > 2261 || mo < 1 || mo > 12 || d < 1 || h > 23 || mi > 59 || sec > 59) return NOT_READ;
    static const unsigned char LONG[] = {31, 28, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31};
    int leap = mo == 2 && y % 4 == 0 && (y % 100 != 0 || y % 400 == 0);
    if (d > LONG[mo - 1] + leap) return NOT_READ;

    int64_t i = 19, nano = 0;
    if (i < n && s[i] == '.') {
        static const int64_t UNIT[] = {0, 100000000, 10000000, 1000000, 100000, 10000, 1000, 100, 10, 1};
        int64_t from = ++i;
        while (i < n && (unsigned char)(s[i] - '0') <= 9) {
            if (i - from == 9) return NOT_READ;
            nano = nano * 10 + (s[i++] - '0');
        }
        if (i == from) return NOT_READ;
        nano *= UNIT[i - from];
    }

    int64_t off = 0;
    if (i + 6 == n && (s[i] == '+' || s[i] == '-') && s[i + 3] == ':') {
        int64_t oh = two_at(s + i + 1, &bad), om = two_at(s + i + 4, &bad);
        if (bad || oh > 23 || om > 59) return NOT_READ;
        off = (oh * 60 + om) * (s[i] == '-' ? -60 : 60);
    } else if (i != n && !(i + 1 == n && s[i] == 'Z')) {
        return NOT_READ;
    }
    int64_t secs = ((days_since_1970(y, mo, d) * 24 + h) * 60 + mi) * 60 + sec - off;
    return secs * 1000000000 + nano;
}

// The offset, in seconds, of a text `bx_time_read` has read.
int64_t bx_time_read_offset(const BxStr *text) {
    const char *s = text->data + text->len - 6;
    if (text->len < 25 || (*s != '+' && *s != '-')) return 0;
    unsigned bad = 0;
    return (two_at(s + 1, &bad) * 60 + two_at(s + 4, &bad)) * (*s == '-' ? -60 : 60);
}
