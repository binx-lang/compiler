// AES-GCM and ChaCha20-Poly1305 around BoringSSL's assembler (see README.md). This part is
// BinX's: it asks what the processor has, and does what isn't a whole number of blocks.

#include "aead.h"

#include <string.h>

#include "mbedtls/platform_util.h"

#if (defined(__aarch64__) || defined(__x86_64__)) && (defined(__APPLE__) || defined(__linux__))

typedef struct {
    uint32_t round[60];
    uint32_t rounds;
} Aes;
_Static_assert(offsetof(bx_gcm_key, rounds) == offsetof(Aes, rounds), "BoringSSL's AES_KEY");
typedef uint64_t Powers[16][2];

void bx_aes_hw_encrypt(const uint8_t *in, uint8_t *out, const Aes *k);
void bx_aes_hw_ctr32_encrypt_blocks(const uint8_t *in, uint8_t *out, size_t blocks, const Aes *k, const uint8_t iv[16]);

typedef union {
    struct {
        _Alignas(16) uint8_t key[32];
        uint32_t counter;
        uint8_t nonce[12];
        const uint8_t *more;   // more to seal: not used
        size_t more_len;
    } in;
    uint8_t tag[16];
} Chacha;

static int allowed = 100;   // the tests take ways away

// ================================================================ what the processor has

#if defined(__aarch64__)

#if defined(__linux__)
#include <sys/auxv.h>
#endif

int bx_aes_hw_set_encrypt_key(const uint8_t *key, int bits, Aes *k);
void bx_gcm_init_v8(Powers t, const uint64_t h[2]);
void bx_gcm_ghash_v8(uint8_t x[16], const Powers t, const uint8_t *in, size_t len);
typedef void Kernel(const uint8_t *in, uint64_t bits, void *out, void *x, uint8_t *iv, const Aes *k, const Powers t);
Kernel bx_aes_gcm_enc_kernel, bx_aes_gcm_dec_kernel, bx_aes_gcm_enc_kernel_eor3, bx_aes_gcm_dec_kernel_eor3;
void bx_chacha20_poly1305_seal(uint8_t *out, const uint8_t *in, size_t len, const uint8_t *ad, size_t ad_len, Chacha *d);
void bx_chacha20_poly1305_open(uint8_t *out, const uint8_t *in, size_t len, const uint8_t *ad, size_t ad_len, Chacha *d);

// 1: AES and PMULL. 2: SHA3's three-way XOR too.
static int best_way(void) {
#if defined(__APPLE__)
    return 2;   // every Mac with an ARM processor
#else
    const unsigned long has = getauxval(AT_HWCAP);
    if (!(has & (1ul << 3)) || !(has & (1ul << 4))) return 0;   // AES, PMULL
    return has & (1ul << 17) ? 2 : 1;                            // SHA3
#endif
}
static int best_chacha(void) { return 1; }

static void set_key(Aes *k, const uint8_t *key, int bits, int way) {
    (void)way;
    bx_aes_hw_set_encrypt_key(key, bits, k);
}
static void set_powers(Powers t, const uint64_t h[2], int way) {
    (void)way;
    bx_gcm_init_v8(t, h);
}
static void hash(uint8_t x[16], const Powers t, const uint8_t *in, size_t len, int way) {
    (void)way;
    bx_gcm_ghash_v8(x, t, in, len);
}
// Encrypts and hashes whole blocks, and says how many bytes it did.
static size_t bulk(const uint8_t *in, uint8_t *out, size_t len, const Aes *k, uint8_t iv[16], const Powers t, uint8_t x[16],
                   int way, int open) {
    len &= ~(size_t)15;
    if (len == 0) return 0;
    Kernel *f = way == 2 ? (open ? bx_aes_gcm_dec_kernel_eor3 : bx_aes_gcm_enc_kernel_eor3)
                         : (open ? bx_aes_gcm_dec_kernel : bx_aes_gcm_enc_kernel);
    f(in, (uint64_t)len * 8, out, x, iv, k, t);
    return len;
}
static void chacha(uint8_t *out, const uint8_t *in, size_t len, const uint8_t *ad, size_t ad_len, Chacha *d, int way, int open) {
    (void)way;
    (open ? bx_chacha20_poly1305_open : bx_chacha20_poly1305_seal)(out, in, len, ad, ad_len, d);
}

#else   // x86-64

int bx_aes_hw_set_encrypt_key_base(const uint8_t *key, int bits, Aes *k);
typedef void Init(Powers t, const uint64_t h[2]);
typedef void Hash(uint8_t x[16], const Powers t, const uint8_t *in, size_t len);
Init bx_gcm_init_clmul, bx_gcm_init_avx, bx_gcm_init_vpclmulqdq_avx2;
Hash bx_gcm_ghash_clmul, bx_gcm_ghash_avx, bx_gcm_ghash_vpclmulqdq_avx2;
typedef size_t Some(const uint8_t *in, uint8_t *out, size_t len, const Aes *k, uint8_t iv[16], const Powers t, uint8_t x[16]);
Some bx_aesni_gcm_encrypt, bx_aesni_gcm_decrypt;
typedef void Whole(const uint8_t *in, uint8_t *out, size_t len, const Aes *k, const uint8_t iv[16], const Powers t, uint8_t x[16]);
Whole bx_aes_gcm_enc_update_vaes_avx2, bx_aes_gcm_dec_update_vaes_avx2;
typedef void Together(uint8_t *out, const uint8_t *in, size_t len, const uint8_t *ad, size_t ad_len, Chacha *d);
Together bx_chacha20_poly1305_seal_sse41, bx_chacha20_poly1305_seal_avx2;
Together bx_chacha20_poly1305_open_sse41, bx_chacha20_poly1305_open_avx2;

// 1: AES-NI and PCLMULQDQ. 2: AVX and MOVBE. 3: VAES and VPCLMULQDQ on 256 bits.
// (`__builtin_cpu_supports("avx")` also asks whether the system keeps those registers.)
static int best_way(void) {
    __builtin_cpu_init();
    if (!__builtin_cpu_supports("aes") || !__builtin_cpu_supports("pclmul") || !__builtin_cpu_supports("ssse3")) return 0;
    uint32_t a = 1, b, c = 0, d;
    __asm__("cpuid" : "+a"(a), "=b"(b), "+c"(c), "=d"(d));
    if (!__builtin_cpu_supports("avx") || !(c >> 22 & 1)) return 1;   // MOVBE
    if (!__builtin_cpu_supports("avx2") || !__builtin_cpu_supports("bmi2")) return 2;
    a = 7, c = 0;
    __asm__("cpuid" : "+a"(a), "=b"(b), "+c"(c), "=d"(d));
    return (c >> 9 & 1) && (c >> 10 & 1) ? 3 : 2;   // VAES, VPCLMULQDQ
}
static int best_chacha(void) {
    __builtin_cpu_init();
    if (!__builtin_cpu_supports("sse4.1")) return 0;
    return __builtin_cpu_supports("avx2") && __builtin_cpu_supports("bmi2") ? 2 : 1;
}

static void set_key(Aes *k, const uint8_t *key, int bits, int way) {
    (void)way;
    bx_aes_hw_set_encrypt_key_base(key, bits, k);
}
static void set_powers(Powers t, const uint64_t h[2], int way) {
    (way == 3 ? bx_gcm_init_vpclmulqdq_avx2 : way == 2 ? bx_gcm_init_avx : bx_gcm_init_clmul)(t, h);
}
static void hash(uint8_t x[16], const Powers t, const uint8_t *in, size_t len, int way) {
    (way == 3 ? bx_gcm_ghash_vpclmulqdq_avx2 : way == 2 ? bx_gcm_ghash_avx : bx_gcm_ghash_clmul)(x, t, in, len);
}
static void add_to_counter(uint8_t iv[16], size_t blocks) {
    uint32_t n;
    memcpy(&n, iv + 12, 4);
    n = __builtin_bswap32(__builtin_bswap32(n) + (uint32_t)blocks);
    memcpy(iv + 12, &n, 4);
}
static size_t bulk(const uint8_t *in, uint8_t *out, size_t len, const Aes *k, uint8_t iv[16], const Powers t, uint8_t x[16],
                   int way, int open) {
    size_t done = 0;
    if (way == 3) {
        done = len & ~(size_t)15;
        if (done) (open ? bx_aes_gcm_dec_update_vaes_avx2 : bx_aes_gcm_enc_update_vaes_avx2)(in, out, done, k, iv, t, x);
        add_to_counter(iv, done / 16);
        return done;
    }
    if (way == 2) done = (open ? bx_aesni_gcm_decrypt : bx_aesni_gcm_encrypt)(in, out, len, k, iv, t, x);
    const size_t rest = (len - done) & ~(size_t)15;
    if (rest) {
        if (open) hash(x, t, in + done, rest, way);
        bx_aes_hw_ctr32_encrypt_blocks(in + done, out + done, rest / 16, k, iv);
        if (!open) hash(x, t, out + done, rest, way);
        add_to_counter(iv, rest / 16);
    }
    return done + rest;
}
static void chacha(uint8_t *out, const uint8_t *in, size_t len, const uint8_t *ad, size_t ad_len, Chacha *d, int way, int open) {
    Together *f = way == 2 ? (open ? bx_chacha20_poly1305_open_avx2 : bx_chacha20_poly1305_seal_avx2)
                           : (open ? bx_chacha20_poly1305_open_sse41 : bx_chacha20_poly1305_seal_sse41);
    f(out, in, len, ad, ad_len, d);
}
#endif

static int least(int a, int b) { return a < b ? a : b; }

int bx_aead_ways(int most) {
    allowed = most;
    return best_way();
}

// The same place, or apart: the assembler writes ahead of what it has read.
static int fits(const unsigned char *in, const unsigned char *out, size_t len) {
    const uintptr_t a = (uintptr_t)in, b = (uintptr_t)out;
    return a == b || a + len <= b || b + len <= a;
}

// ================================================================ AES-GCM

void bx_gcm_ready(bx_gcm_key *k, const unsigned char *key, unsigned bits) {
    k->way = least(best_way(), allowed);
    if (k->way == 0) return;
    Aes *aes = (Aes *)k;
    set_key(aes, key, (int)bits, k->way);

    // H is a block of zeros, encrypted, as two numbers.
    _Alignas(16) uint8_t h[16] = {0};
    uint64_t two[2];
    bx_aes_hw_encrypt(h, h, aes);
    memcpy(two, h, 16);
    two[0] = __builtin_bswap64(two[0]);
    two[1] = __builtin_bswap64(two[1]);
    set_powers(k->powers, two, k->way);
    mbedtls_platform_zeroize(h, sizeof h);
    mbedtls_platform_zeroize(two, sizeof two);
}

// Hashes `len` bytes, the last block filled with zeros.
static void hash_all(uint8_t x[16], const bx_gcm_key *k, const uint8_t *in, size_t len) {
    const size_t whole = len & ~(size_t)15;
    if (whole) hash(x, k->powers, in, whole, k->way);
    if (len > whole) {
        uint8_t last[16] = {0};
        memcpy(last, in + whole, len - whole);
        hash(x, k->powers, last, 16, k->way);
    }
}

static int gcm(const bx_gcm_key *k, const unsigned char nonce[12], const unsigned char *ad, size_t ad_len,
               const unsigned char *in, size_t len, unsigned char *out, unsigned char tag[16], int open) {
    // (GCM's counter has 32 bits: 64 GB is all it can do with a nonce.)
    if (k->way == 0 || !fits(in, out, len) || (uint64_t)len > ((uint64_t)1 << 36) - 32) return 0;
    const Aes *aes = (const Aes *)k;
    _Alignas(16) uint8_t iv[16], first[16], x[16] = {0};
    memcpy(iv, nonce, 12);
    memcpy(iv + 12, "\0\0\0\1", 4);
    bx_aes_hw_encrypt(iv, first, aes);
    iv[15] = 2;

    hash_all(x, k, ad, ad_len);
    const size_t done = bulk(in, out, len, aes, iv, k->powers, x, k->way, open);
    if (len > done) {
        uint8_t last[16] = {0}, mask[16];
        const size_t n = len - done;
        bx_aes_hw_encrypt(iv, mask, aes);
        for (size_t i = 0; i < n; i++) {
            const uint8_t from = in[done + i];
            out[done + i] = from ^ mask[i];
            last[i] = open ? from : from ^ mask[i];
        }
        hash(x, k->powers, last, 16, k->way);
        mbedtls_platform_zeroize(mask, sizeof mask);
    }

    const uint64_t bits[2] = {__builtin_bswap64((uint64_t)ad_len * 8), __builtin_bswap64((uint64_t)len * 8)};
    hash(x, k->powers, (const uint8_t *)bits, 16, k->way);
    for (int i = 0; i < 16; i++) tag[i] = x[i] ^ first[i];
    mbedtls_platform_zeroize(first, sizeof first);
    return 1;
}

int bx_gcm_seal(const bx_gcm_key *k, const unsigned char nonce[12], const unsigned char *ad, size_t ad_len,
                const unsigned char *in, size_t len, unsigned char *out, unsigned char tag[16]) {
    return gcm(k, nonce, ad, ad_len, in, len, out, tag, 0);
}
int bx_gcm_open(const bx_gcm_key *k, const unsigned char nonce[12], const unsigned char *ad, size_t ad_len,
                const unsigned char *in, size_t len, unsigned char *out, unsigned char tag[16]) {
    return gcm(k, nonce, ad, ad_len, in, len, out, tag, 1);
}

// ================================================================ ChaCha20-Poly1305

static int poly(const unsigned char key[32], const unsigned char nonce[12], const unsigned char *ad, size_t ad_len,
                const unsigned char *in, size_t len, unsigned char *out, unsigned char tag[16], int open) {
    const int way = least(best_chacha(), allowed);
    if (way == 0 || !fits(in, out, len) || (uint64_t)len > ((uint64_t)1 << 38) - 64) return 0;
    Chacha d;
    memset(&d, 0, sizeof d);
    memcpy(d.in.key, key, 32);
    memcpy(d.in.nonce, nonce, 12);
    chacha(out, in, len, ad, ad_len, &d, way, open);
    memcpy(tag, d.tag, 16);
    mbedtls_platform_zeroize(&d, sizeof d);
    return 1;
}

int bx_chacha_seal(const unsigned char key[32], const unsigned char nonce[12], const unsigned char *ad, size_t ad_len,
                   const unsigned char *in, size_t len, unsigned char *out, unsigned char tag[16]) {
    return poly(key, nonce, ad, ad_len, in, len, out, tag, 0);
}
int bx_chacha_open(const unsigned char key[32], const unsigned char nonce[12], const unsigned char *ad, size_t ad_len,
                   const unsigned char *in, size_t len, unsigned char *out, unsigned char tag[16]) {
    return poly(key, nonce, ad, ad_len, in, len, out, tag, 1);
}

#else
#error "BinX builds for macOS on ARM, and Linux on ARM64 and x86-64"
#endif
