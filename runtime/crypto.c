// The `crypto` and `base64` modules: hashing, HMAC, PBKDF2, signatures,
// secure random bytes and base64, from mbedTLS (runtime/mbedtls) and, for
// Ed25519, Monocypher (runtime/monocypher). The parts where speed counts have
// folders of their own, each with a README: p256, rsa, sha2, aead,
// x25519. Linked, with mbedTLS, only into programs that call it.

#include "bx.h"

#include <stdint.h>
#include <errno.h>
#include <stdbool.h>
#include <stdlib.h>
#include <string.h>

#include "mbedtls/aes.h"
#include "mbedtls/asn1write.h"
#include "mbedtls/base64.h"
#include "mbedtls/ecdsa.h"
#include "mbedtls/ecp.h"
#include "aead/aead.h"
#include "x25519/x25519.h"
#include "mbedtls/chacha20.h"
#include "mbedtls/chachapoly.h"
#include "mbedtls/constant_time.h"
#include "mbedtls/gcm.h"
#include "mbedtls/platform_util.h"
#include "mbedtls/md.h"
#include "mbedtls/md5.h"
#include "mbedtls/pk.h"
#include "mbedtls/pkcs5.h"
#include "mbedtls/poly1305.h"
#include "mbedtls/rsa.h"
#include "mbedtls/sha1.h"
#include "mbedtls/sha256.h"
#include "mbedtls/sha512.h"
#include "monocypher-ed25519.h"
#include "monocypher.h"

#if defined(__APPLE__)
// arc4random_buf is in stdlib.h
#else
#include <sys/random.h> // getrandom
#endif

void *bx_crypto_sha256(const BxStr *data) {
    unsigned char out[32];
    mbedtls_sha256((const unsigned char *)data->data, (size_t)data->len, out, 0);
    return bx_str_from((const char *)out, 32);
}

void *bx_crypto_sha512(const BxStr *data) {
    unsigned char out[64];
    mbedtls_sha512((const unsigned char *)data->data, (size_t)data->len, out, 0);
    return bx_str_from((const char *)out, 64);
}

void *bx_crypto_sha384(const BxStr *data) {
    unsigned char out[64];
    mbedtls_sha512((const unsigned char *)data->data, (size_t)data->len, out, 1);
    return bx_str_from((const char *)out, 48);
}

// crypto.Hasher: a hash fed piece by piece. Its state is mbedTLS's context,
// plain memory without pointers, kept as Bytes and so copied like any value.
// A state of another length wasn't made here: NULL.
void *bx_crypto_hash_new(int64_t bits) {
    if (bits == 256) {
        mbedtls_sha256_context c;
        mbedtls_sha256_init(&c);
        mbedtls_sha256_starts(&c, 0);
        return bx_str_from((const char *)&c, sizeof c);
    }
    mbedtls_sha512_context c;
    mbedtls_sha512_init(&c);
    mbedtls_sha512_starts(&c, bits == 384);
    return bx_str_from((const char *)&c, sizeof c);
}

void *bx_crypto_hash_add(int64_t bits, const BxStr *state, const BxStr *data) {
    const unsigned char *in = (const unsigned char *)data->data;
    if (bits == 256) {
        mbedtls_sha256_context c;
        if (state->len != sizeof c) return NULL;
        memcpy(&c, state->data, sizeof c);
        mbedtls_sha256_update(&c, in, (size_t)data->len);
        return bx_str_from((const char *)&c, sizeof c);
    }
    mbedtls_sha512_context c;
    if (state->len != sizeof c) return NULL;
    memcpy(&c, state->data, sizeof c);
    mbedtls_sha512_update(&c, in, (size_t)data->len);
    return bx_str_from((const char *)&c, sizeof c);
}

void *bx_crypto_hash_end(int64_t bits, const BxStr *state) {
    unsigned char out[64];
    if (bits == 256) {
        mbedtls_sha256_context c;
        if (state->len != sizeof c) return NULL;
        memcpy(&c, state->data, sizeof c);
        mbedtls_sha256_finish(&c, out);
    } else {
        mbedtls_sha512_context c;
        if (state->len != sizeof c) return NULL;
        memcpy(&c, state->data, sizeof c);
        mbedtls_sha512_finish(&c, out);
    }
    return bx_str_from((const char *)out, bits / 8);
}

void *bx_crypto_hmac_sha384(const BxStr *key, const BxStr *msg) {
    unsigned char out[48];
    mbedtls_md_hmac(mbedtls_md_info_from_type(MBEDTLS_MD_SHA384), (const unsigned char *)key->data,
                    (size_t)key->len, (const unsigned char *)msg->data, (size_t)msg->len, out);
    return bx_str_from((const char *)out, 48);
}

void *bx_crypto_hmac_sha512(const BxStr *key, const BxStr *msg) {
    unsigned char out[64];
    mbedtls_md_hmac(mbedtls_md_info_from_type(MBEDTLS_MD_SHA512), (const unsigned char *)key->data,
                    (size_t)key->len, (const unsigned char *)msg->data, (size_t)msg->len, out);
    return bx_str_from((const char *)out, 64);
}

// Ed25519 (RFC 8032). A key is its 32-byte seed; std/crypto.bx has checked
// every length. Monocypher wipes the seed copy it's given, and the expanded
// secret key is wiped here before returning.
static void ed25519_expand(const BxStr *seed, uint8_t secret[64], uint8_t public_key[32]) {
    uint8_t copy[32];
    memcpy(copy, seed->data, 32);
    crypto_ed25519_key_pair(secret, public_key, copy);
}

void *bx_crypto_ed25519_public_key(const BxStr *seed) {
    uint8_t secret[64], public_key[32];
    ed25519_expand(seed, secret, public_key);
    crypto_wipe(secret, sizeof secret);
    return bx_str_from((const char *)public_key, 32);
}

void *bx_crypto_ed25519_sign(const BxStr *seed, const BxStr *msg) {
    uint8_t secret[64], public_key[32], signature[64];
    ed25519_expand(seed, secret, public_key);
    crypto_ed25519_sign(signature, secret, (const uint8_t *)msg->data, (size_t)msg->len);
    crypto_wipe(secret, sizeof secret);
    return bx_str_from((const char *)signature, 64);
}

// Whether 32 bytes write a point the one way RFC 8032 (5.1.3) allows: its
// number below 2^255 - 19, and no sign for the two points that have none
// (y = 1 and y = -1). Monocypher lets the others through.
static int ed25519_point_canonical(const uint8_t p[32]) {
    int middle_ff = 1, middle_0 = 1;
    for (int i = 1; i < 31; i++) {
        middle_ff &= p[i] == 0xff;
        middle_0 &= p[i] == 0;
    }
    int top = p[31] & 0x7f, sign = p[31] >> 7;
    if (middle_ff && top == 0x7f && p[0] >= 0xed) return 0;
    if (sign && middle_0 && top == 0 && p[0] == 1) return 0;
    if (sign && middle_ff && top == 0x7f && p[0] == 0xec) return 0;
    return 1;
}

// The points of order 1, 2, 4 and 8, without their sign: for such a key,
// one signature can hold for many messages.
static int ed25519_small_order(const uint8_t p[32]) {
    static const uint8_t points[5][32] = {
        {0},
        {1},
        {0x26, 0xe8, 0x95, 0x8f, 0xc2, 0xb2, 0x27, 0xb0, 0x45, 0xc3, 0xf4, 0x89, 0xf2, 0xef, 0x98, 0xf0,
         0xd5, 0xdf, 0xac, 0x05, 0xd3, 0xc6, 0x33, 0x39, 0xb1, 0x38, 0x02, 0x88, 0x6d, 0x53, 0xfc, 0x05},
        {0xc7, 0x17, 0x6a, 0x70, 0x3d, 0x4d, 0xd8, 0x4f, 0xba, 0x3c, 0x0b, 0x76, 0x0d, 0x10, 0x67, 0x0f,
         0x2a, 0x20, 0x53, 0xfa, 0x2c, 0x39, 0xcc, 0xc6, 0x4e, 0xc7, 0xfd, 0x77, 0x92, 0xac, 0x03, 0x7a},
        {0xec, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff,
         0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x7f}};
    for (int i = 0; i < 5; i++)
        if (memcmp(p, points[i], 31) == 0 && (p[31] & 0x7f) == points[i][31]) return 1;
    return 0;
}

int64_t bx_crypto_ed25519_verify(const BxStr *public_key, const BxStr *msg, const BxStr *signature) {
    const uint8_t *key = (const uint8_t *)public_key->data, *r = (const uint8_t *)signature->data;
    if (!ed25519_point_canonical(key) || !ed25519_point_canonical(r) || ed25519_small_order(key)) return 0;
    return crypto_ed25519_check((const uint8_t *)signature->data, (const uint8_t *)public_key->data,
                                (const uint8_t *)msg->data, (size_t)msg->len) == 0;
}

void *bx_crypto_sha1(const BxStr *data) {
    unsigned char out[20];
    mbedtls_sha1((const unsigned char *)data->data, (size_t)data->len, out);
    return bx_str_from((const char *)out, 20);
}

// mbedTLS's random source for RSA padding: the operating system's.
static int os_random(void *unused, unsigned char *out, size_t n) {
    (void)unused;
#if defined(__APPLE__)
    arc4random_buf(out, n);
#else
    for (size_t done = 0; done < n;) {
        ssize_t got = getrandom(out + done, n - done, 0);
        if (got < 0) {
            if (errno == EINTR) continue;
            return -1;
        }
        done += (size_t)got;
    }
#endif
    return 0;
}

// `data` encrypted with the RSA public key in `pem` (PEM, SubjectPublicKeyInfo
// or PKCS#1), padded with OAEP and SHA-1 (OpenSSL's RSA_PKCS1_OAEP_PADDING, as
// MySQL asks). NULL when the key isn't an RSA public key, or `data` is too long
// for it.
void *bx_crypto_rsa_encrypt(const BxStr *pem, const BxStr *data) {
    mbedtls_pk_context pk;
    mbedtls_pk_init(&pk);

    // The parser wants the text with its terminating zero.
    char *text = malloc((size_t)pem->len + 1);
    if (!text) bx_fatal("out of memory");
    memcpy(text, pem->data, (size_t)pem->len);
    text[pem->len] = 0;

    void *result = NULL;
    unsigned char out[MBEDTLS_MPI_MAX_SIZE];
    size_t olen = 0;
    if (mbedtls_pk_parse_public_key(&pk, (const unsigned char *)text, (size_t)pem->len + 1) == 0 &&
        mbedtls_pk_get_type(&pk) == MBEDTLS_PK_RSA) {
        mbedtls_rsa_context *rsa = mbedtls_pk_rsa(pk);
        if (mbedtls_rsa_set_padding(rsa, MBEDTLS_RSA_PKCS_V21, MBEDTLS_MD_SHA1) == 0 &&
            mbedtls_rsa_pkcs1_encrypt(rsa, os_random, NULL, (size_t)data->len, (const unsigned char *)data->data,
                                      out) == 0) {
            olen = mbedtls_rsa_get_len(rsa);
            result = bx_str_from((const char *)out, (int64_t)olen);
        }
    }

    free(text);
    mbedtls_pk_free(&pk);
    return result;
}

// The PEM text with the terminating zero mbedTLS's parser wants (free it).
static char *pem_text(const BxStr *pem) {
    char *text = malloc((size_t)pem->len + 1);
    if (!text) bx_fatal("out of memory");
    memcpy(text, pem->data, (size_t)pem->len);
    text[pem->len] = 0;
    return text;
}

// An RSA private key from PEM (PKCS#1 "RSA PRIVATE KEY" or PKCS#8
// "PRIVATE KEY", not encrypted) into `pk`: 0 when it is one.
static int rsa_private(mbedtls_pk_context *pk, const BxStr *pem) {
    char *text = pem_text(pem);
    int rc = mbedtls_pk_parse_key(pk, (const unsigned char *)text, (size_t)pem->len + 1, NULL, 0, os_random,
                                  NULL);
    mbedtls_platform_zeroize(text, (size_t)pem->len);
    free(text);
    if (rc != 0 || mbedtls_pk_get_type(pk) != MBEDTLS_PK_RSA) return -1;
    return 0;
}

// SHA-256, SHA-384 or SHA-512 (`bits`, which std/crypto.bx gives) of `data`
// into `out`: its length; `*type` is mbedTLS's name for it.
static size_t hash_of(int64_t bits, const BxStr *data, unsigned char out[64], mbedtls_md_type_t *type) {
    const unsigned char *in = (const unsigned char *)data->data;
    if (bits == 256) {
        *type = MBEDTLS_MD_SHA256;
        mbedtls_sha256(in, (size_t)data->len, out, 0);
    } else {
        *type = bits == 384 ? MBEDTLS_MD_SHA384 : MBEDTLS_MD_SHA512;
        mbedtls_sha512(in, (size_t)data->len, out, bits == 384);
    }
    return (size_t)bits / 8;
}

// The RSA signature of `data` hashed with SHA-`bits`, by the private key in
// `pem`: RSASSA-PKCS1-v1_5 (RS256, DKIM), or RSASSA-PSS with `pss` 1 (PS256),
// whose salt is as long as the hash. NULL when the key isn't an RSA one, or
// is too short for the hash.
void *bx_crypto_rsa_sign(const BxStr *pem, const BxStr *data, int64_t bits, int64_t pss) {
    mbedtls_pk_context pk;
    mbedtls_pk_init(&pk);
    void *result = NULL;
    if (rsa_private(&pk, pem) == 0) {
        mbedtls_rsa_context *rsa = mbedtls_pk_rsa(pk);
        unsigned char hash[64], sig[MBEDTLS_MPI_MAX_SIZE];
        mbedtls_md_type_t type;
        size_t n = hash_of(bits, data, hash, &type);
        int rc = mbedtls_rsa_set_padding(rsa, pss ? MBEDTLS_RSA_PKCS_V21 : MBEDTLS_RSA_PKCS_V15,
                                         pss ? type : MBEDTLS_MD_NONE);
        if (rc == 0) {
            rc = pss ? mbedtls_rsa_rsassa_pss_sign_ext(rsa, os_random, NULL, type, (unsigned)n, hash, (int)n, sig)
                     : mbedtls_rsa_pkcs1_sign(rsa, os_random, NULL, type, (unsigned)n, hash, sig);
        }
        if (rc == 0) result = bx_str_from((const char *)sig, (int64_t)mbedtls_rsa_get_len(rsa));
    }
    mbedtls_pk_free(&pk);
    return result;
}

// Whether `sig` is such a signature of `data` by the RSA public key in `pem`.
// 0 when it isn't, or the key isn't one. A PSS salt must be as long as the
// hash, as JWT, TLS and web certificates ask.
int64_t bx_crypto_rsa_verify(const BxStr *pem, const BxStr *data, const BxStr *sig, int64_t bits, int64_t pss) {
    mbedtls_pk_context pk;
    mbedtls_pk_init(&pk);
    char *text = pem_text(pem);
    int64_t ok = 0;
    if (mbedtls_pk_parse_public_key(&pk, (const unsigned char *)text, (size_t)pem->len + 1) == 0 &&
        mbedtls_pk_get_type(&pk) == MBEDTLS_PK_RSA) {
        mbedtls_rsa_context *rsa = mbedtls_pk_rsa(pk);
        unsigned char hash[64];
        mbedtls_md_type_t type;
        size_t n = hash_of(bits, data, hash, &type);
        const unsigned char *given = (const unsigned char *)sig->data;
        ok = (size_t)sig->len == mbedtls_rsa_get_len(rsa) &&
             mbedtls_rsa_set_padding(rsa, pss ? MBEDTLS_RSA_PKCS_V21 : MBEDTLS_RSA_PKCS_V15,
                                     pss ? type : MBEDTLS_MD_NONE) == 0 &&
             (pss ? mbedtls_rsa_rsassa_pss_verify_ext(rsa, type, (unsigned)n, hash, type, (int)n, given)
                  : mbedtls_rsa_pkcs1_verify(rsa, type, (unsigned)n, hash, given)) == 0;
    }
    free(text);
    mbedtls_pk_free(&pk);
    return ok;
}

// A new RSA private key of `bits` bits (even, 2048 to 8192: std/crypto.bx
// checked), with the public exponent 65537, as PKCS#8 DER: the version 0, the
// algorithm (rsaEncryption, NULL), and mbedTLS's PKCS#1 DER in an OCTET STRING.
void *bx_crypto_rsa_generate(int64_t bits) {
    static const unsigned char head[] = {0x02, 0x01, 0x00, 0x30, 0x0d, 0x06, 0x09, 0x2a, 0x86,
                                         0x48, 0x86, 0xf7, 0x0d, 0x01, 0x01, 0x01, 0x05, 0x00};
    mbedtls_pk_context pk;
    mbedtls_pk_init(&pk);
    void *result = NULL;
    // The DER is written from the end: 8192 bits take 4.7 KB.
    unsigned char buf[6000];
    if (mbedtls_pk_setup(&pk, mbedtls_pk_info_from_type(MBEDTLS_PK_RSA)) == 0 &&
        mbedtls_rsa_gen_key(mbedtls_pk_rsa(pk), os_random, NULL, (unsigned)bits, 65537) == 0) {
        int n = mbedtls_pk_write_key_der(&pk, buf, sizeof buf);
        if (n > 0) {
            // Room is left before it for the heads, which can't fail then.
            unsigned char *p = buf + sizeof buf - n;
            size_t len = (size_t)n;
            len += (size_t)mbedtls_asn1_write_len(&p, buf, len);
            len += (size_t)mbedtls_asn1_write_tag(&p, buf, MBEDTLS_ASN1_OCTET_STRING);
            p -= sizeof head;
            memcpy(p, head, sizeof head);
            len += sizeof head;
            len += (size_t)mbedtls_asn1_write_len(&p, buf, len);
            len += (size_t)mbedtls_asn1_write_tag(&p, buf, MBEDTLS_ASN1_CONSTRUCTED | MBEDTLS_ASN1_SEQUENCE);
            result = bx_str_from((const char *)p, (int64_t)len);
        }
    }
    mbedtls_platform_zeroize(buf, sizeof buf);
    mbedtls_pk_free(&pk);
    return result;
}

// The public half of the RSA private key in `pem`, as DER
// SubjectPublicKeyInfo (what DKIM's DNS record holds, in base64). NULL when
// it isn't an RSA private key.
void *bx_crypto_rsa_public_key(const BxStr *pem) {
    mbedtls_pk_context pk;
    mbedtls_pk_init(&pk);
    void *result = NULL;
    // A key whose numbers don't belong together is found here, before anything is signed with it.
    if (rsa_private(&pk, pem) == 0 && mbedtls_rsa_check_privkey(mbedtls_pk_rsa(pk)) == 0) {
        unsigned char buf[4096];
        // The DER is written at the end of the buffer.
        int n = mbedtls_pk_write_pubkey_der(&pk, buf, sizeof buf);
        if (n > 0) result = bx_str_from((const char *)buf + sizeof buf - n, n);
    }
    mbedtls_pk_free(&pk);
    return result;
}

void *bx_crypto_md5(const BxStr *data) {
    unsigned char out[16];
    mbedtls_md5((const unsigned char *)data->data, (size_t)data->len, out);
    return bx_str_from((const char *)out, 16);
}

void *bx_crypto_hmac_md5(const BxStr *key, const BxStr *msg) {
    unsigned char out[16];
    mbedtls_md_hmac(mbedtls_md_info_from_type(MBEDTLS_MD_MD5), (const unsigned char *)key->data, (size_t)key->len,
                    (const unsigned char *)msg->data, (size_t)msg->len, out);
    return bx_str_from((const char *)out, 16);
}

void *bx_crypto_hmac_sha256(const BxStr *key, const BxStr *msg) {
    unsigned char out[32];
    mbedtls_md_hmac(mbedtls_md_info_from_type(MBEDTLS_MD_SHA256), (const unsigned char *)key->data,
                    (size_t)key->len, (const unsigned char *)msg->data, (size_t)msg->len, out);
    return bx_str_from((const char *)out, 32);
}

// The caller (std/crypto.bx) has checked 1 <= iterations < 2^32 (mbedTLS counts them
// in 32 bits) and 1 <= len <= 1024.
void *bx_crypto_pbkdf2_sha256(const BxStr *password, const BxStr *salt, int64_t iterations, int64_t len) {
    unsigned char out[1024];
    mbedtls_pkcs5_pbkdf2_hmac_ext(MBEDTLS_MD_SHA256, (const unsigned char *)password->data, (size_t)password->len,
                                  (const unsigned char *)salt->data, (size_t)salt->len, (unsigned int)iterations,
                                  (uint32_t)len, out);
    return bx_str_from((const char *)out, len);
}

// A seeded test (`binx test --seed N`) replays the ids and the random pauses
// of the program it tests, so its bytes come from the seed. Only there: in
// any other program BINX_SEED changes no key and no token.
extern int bx_in_test;     // runtime.c
int bx_sim_on(void);       // sched.c
uint64_t bx_sim_seed(void); // sched.c
static void *replayed(char *buf, int64_t n) {
    static uint64_t state, started; // a seeded run has one worker
    if (!started) {
        started = 1;
        state = bx_sim_seed() ^ 0xbb67ae8584caa73bull; // a stream of its own
    }
    for (int64_t i = 0; i < n; i += 8) {
        uint64_t z = (state += 0x9e3779b97f4a7c15ull);
        z = (z ^ (z >> 30)) * 0xbf58476d1ce4e5b9ull;
        z = (z ^ (z >> 27)) * 0x94d049bb133111ebull;
        z ^= z >> 31;
        memcpy(buf + i, &z, n - i < 8 ? (size_t)(n - i) : 8);
    }
    void *s = bx_str_from(buf ? buf : "", n);
    free(buf);
    return s;
}

// `n` bytes from the operating system's secure random generator. The caller
// has checked 0 <= n <= 1 MB.
void *bx_crypto_random(int64_t n) {
    char *buf = n > 0 ? malloc((size_t)n) : NULL;
    if (n > 0 && !buf) bx_fatal("out of memory");
    if (__builtin_expect(bx_in_test && bx_sim_on(), 0)) return replayed(buf, n);
#if defined(__APPLE__)
    if (n > 0) arc4random_buf(buf, (size_t)n);
#else
    for (int64_t done = 0; done < n;) {
        ssize_t got = getrandom(buf + done, (size_t)(n - done), 0);
        if (got < 0) {
            if (errno == EINTR) continue;
            bx_panic_msg("crypto.random_bytes: the operating system gave no random bytes");
        }
        done += got;
    }
#endif
    void *s = bx_str_from(buf ? buf : "", n);
    free(buf);
    return s;
}

// Compares in a time that depends only on the lengths, so a secret (a
// token, a MAC) can't be guessed byte by byte from how long a compare takes.
int64_t bx_crypto_equal(const BxStr *a, const BxStr *b) {
    if (a->len != b->len) return false;
    unsigned char diff = 0;
    for (int64_t i = 0; i < a->len; i++) diff |= (unsigned char)(a->data[i] ^ b->data[i]);
    return diff == 0;
}

// Every step is arithmetic, with no table in memory and no branch that depends
// on the data: it's often a key or a password. `url`: with - and _ (RFC 4648, 5) and no padding.
static inline unsigned char b64_char(unsigned v, int url) {
    unsigned c = 'A' + v;
    c += (v > 25) * 6;  // 'a'
    c -= (v > 51) * 75; // '0'
    c -= (v > 61) * (url ? 13u : 15u);
    c += (v > 62) * (url ? 49u : 3u);
    return (unsigned char)c;
}

// Many characters at a time, with the processor's vector instructions: how
// many groups were done. The table they look in is inside a register, so the
// time doesn't depend on the data here either.
#if defined(__aarch64__)
#include <arm_neon.h>
static inline size_t b64_write_fast(unsigned char *restrict to, const unsigned char *restrict from, size_t threes, int url) {
    unsigned char abc[64];
    for (unsigned v = 0; v < 64; v++) abc[v] = b64_char(v, url);
    uint8x16x4_t table = vld1q_u8_x4(abc);
    uint8x16_t six = vdupq_n_u8(63);
    size_t i = 0;
    for (; i + 16 <= threes; i += 16) {
        uint8x16x3_t in = vld3q_u8(from + 3 * i);
        uint8x16x4_t out;
        out.val[0] = vqtbl4q_u8(table, vshrq_n_u8(in.val[0], 2));
        out.val[1] = vqtbl4q_u8(table, vandq_u8(vsliq_n_u8(vshrq_n_u8(in.val[1], 4), in.val[0], 4), six));
        out.val[2] = vqtbl4q_u8(table, vandq_u8(vsliq_n_u8(vshrq_n_u8(in.val[2], 6), in.val[1], 2), six));
        out.val[3] = vqtbl4q_u8(table, vandq_u8(in.val[2], six));
        vst4q_u8(to + 4 * i, out);
    }
    return i;
}

static inline uint8x16_t b64_bits_fast(uint8x16_t c, uint8x16_t *good, int url) {
    uint8x16_t up = vsubq_u8(c, vdupq_n_u8('A')), low = vsubq_u8(c, vdupq_n_u8('a')), digit = vsubq_u8(c, vdupq_n_u8('0'));
    uint8x16_t is_up = vcltq_u8(up, vdupq_n_u8(26)), is_low = vcltq_u8(low, vdupq_n_u8(26));
    uint8x16_t is_digit = vcltq_u8(digit, vdupq_n_u8(10));
    uint8x16_t p = vceqq_u8(c, vdupq_n_u8(url ? '-' : '+')), q = vceqq_u8(c, vdupq_n_u8(url ? '_' : '/'));
    uint8x16_t v = vandq_u8(up, is_up);
    v = vbslq_u8(is_low, vaddq_u8(low, vdupq_n_u8(26)), v);
    v = vbslq_u8(is_digit, vaddq_u8(digit, vdupq_n_u8(52)), v);
    v = vbslq_u8(p, vdupq_n_u8(62), v);
    v = vbslq_u8(q, vdupq_n_u8(63), v);
    *good = vandq_u8(*good, vorrq_u8(vorrq_u8(vorrq_u8(is_up, is_low), is_digit), vorrq_u8(p, q)));
    return v;
}

static inline size_t b64_read_fast(unsigned char *restrict to, const unsigned char *restrict from, size_t fours, int url, unsigned char *bad) {
    uint8x16_t good = vdupq_n_u8(255);
    size_t i = 0;
    for (; i + 16 <= fours; i += 16) {
        uint8x16x4_t in = vld4q_u8(from + 4 * i);
        for (int k = 0; k < 4; k++) in.val[k] = b64_bits_fast(in.val[k], &good, url);
        uint8x16x3_t out;
        out.val[0] = vsliq_n_u8(vshrq_n_u8(in.val[1], 4), in.val[0], 2);
        out.val[1] = vsliq_n_u8(vshrq_n_u8(in.val[2], 2), in.val[1], 4);
        out.val[2] = vsliq_n_u8(in.val[3], in.val[2], 6);
        vst3q_u8(to + 3 * i, out);
    }
    *bad |= (unsigned char)~vminvq_u8(good);
    return i;
}
#elif defined(__x86_64__)
#include <tmmintrin.h>
// (SSSE3 came in 2006: a processor without it takes the loops below.)
__attribute__((target("ssse3")))
static size_t b64_write_fast(unsigned char *restrict to, const unsigned char *restrict from, size_t threes, int url) {
    if (!__builtin_cpu_supports("ssse3")) return 0;
    const __m128i spread = _mm_setr_epi8(1, 0, 2, 1, 4, 3, 5, 4, 7, 6, 8, 7, 10, 9, 11, 10);
    // What to add to a value, by which part of the alphabet it's in.
    const __m128i add = _mm_setr_epi8('a' - 26, -4, -4, -4, -4, -4, -4, -4, -4, -4, -4, (char)((url ? '-' : '+') - 62),
                                      (char)((url ? '_' : '/') - 63), 'A', 0, 0);
    size_t i = 0;
    for (; i + 6 <= threes; i += 4) { // it reads 16 bytes and takes 12
        __m128i in = _mm_shuffle_epi8(_mm_loadu_si128((const __m128i *)(from + 3 * i)), spread);
        __m128i high = _mm_mulhi_epu16(_mm_and_si128(in, _mm_set1_epi32(0x0fc0fc00)), _mm_set1_epi32(0x04000040));
        __m128i low = _mm_mullo_epi16(_mm_and_si128(in, _mm_set1_epi32(0x003f03f0)), _mm_set1_epi32(0x01000010));
        __m128i v = _mm_or_si128(high, low);
        __m128i part = _mm_subs_epu8(v, _mm_set1_epi8(51));
        part = _mm_or_si128(part, _mm_and_si128(_mm_cmpgt_epi8(_mm_set1_epi8(26), v), _mm_set1_epi8(13)));
        _mm_storeu_si128((__m128i *)(to + 4 * i), _mm_add_epi8(v, _mm_shuffle_epi8(add, part)));
    }
    return i;
}

__attribute__((target("ssse3")))
static size_t b64_read_fast(unsigned char *restrict to, const unsigned char *restrict from, size_t fours, int url, unsigned char *bad) {
    if (!__builtin_cpu_supports("ssse3")) return 0;
    const __m128i pack = _mm_setr_epi8(2, 1, 0, 6, 5, 4, 10, 9, 8, 14, 13, 12, -1, -1, -1, -1);
    __m128i good = _mm_set1_epi8(-1);
    size_t i = 0;
#define BETWEEN(c, a, z) _mm_and_si128(_mm_cmpgt_epi8(c, _mm_set1_epi8((a) - 1)), _mm_cmpgt_epi8(_mm_set1_epi8((z) + 1), c))
    for (; i + 6 <= fours; i += 4) { // it writes 16 bytes, of which 12 count
        __m128i c = _mm_loadu_si128((const __m128i *)(from + 4 * i));
        __m128i up = BETWEEN(c, 'A', 'Z'), low = BETWEEN(c, 'a', 'z'), digit = BETWEEN(c, '0', '9');
        __m128i p = _mm_cmpeq_epi8(c, _mm_set1_epi8(url ? '-' : '+')), q = _mm_cmpeq_epi8(c, _mm_set1_epi8(url ? '_' : '/'));
        __m128i v = _mm_and_si128(up, _mm_sub_epi8(c, _mm_set1_epi8('A')));
        v = _mm_or_si128(v, _mm_and_si128(low, _mm_sub_epi8(c, _mm_set1_epi8('a' - 26))));
        v = _mm_or_si128(v, _mm_and_si128(digit, _mm_add_epi8(c, _mm_set1_epi8(4))));
        v = _mm_or_si128(v, _mm_or_si128(_mm_and_si128(p, _mm_set1_epi8(62)), _mm_and_si128(q, _mm_set1_epi8(63))));
        good = _mm_and_si128(good, _mm_or_si128(_mm_or_si128(_mm_or_si128(up, low), digit), _mm_or_si128(p, q)));
        __m128i pairs = _mm_maddubs_epi16(v, _mm_set1_epi32(0x01400140));
        __m128i all = _mm_madd_epi16(pairs, _mm_set1_epi32(0x00011000));
        _mm_storeu_si128((__m128i *)(to + 3 * i), _mm_shuffle_epi8(all, pack));
    }
#undef BETWEEN
    if (_mm_movemask_epi8(good) != 0xffff) *bad = 1;
    return i;
}
#else
static size_t b64_write_fast(unsigned char *to, const unsigned char *from, size_t threes, int url) { return 0; }
static size_t b64_read_fast(unsigned char *to, const unsigned char *from, size_t fours, int url, unsigned char *bad) { return 0; }
#endif

static inline void b64_write(unsigned char *restrict to, const unsigned char *restrict from, size_t threes, int url) {
    size_t i = b64_write_fast(to, from, threes, url), left = threes - i;
    if (left > 2 && left <= 16) {
        // The last ones together, from a copy long enough.
        unsigned char in[60] = {0}, out[80];
        memcpy(in, from + 3 * i, 3 * left);
        if (b64_write_fast(out, in, 20, url) >= 16) {
            memcpy(to + 4 * i, out, 4 * left);
            i = threes;
        }
    }
    for (; i < threes; i++) {
        unsigned a = from[3 * i], b = from[3 * i + 1], c = from[3 * i + 2];
        to[4 * i] = b64_char(a >> 2, url);
        to[4 * i + 1] = b64_char((a & 3) << 4 | b >> 4, url);
        to[4 * i + 2] = b64_char((b & 15) << 2 | c >> 6, url);
        to[4 * i + 3] = b64_char(c & 63, url);
    }
}

void *bx_crypto_base64(const BxStr *data, int64_t url) {
    size_t n = (size_t)data->len, threes = n / 3, rest = n % 3;
    const unsigned char *from = (const unsigned char *)data->data;
    BxStr *s = bx_str_alloc((int64_t)(4 * threes + (rest == 0 ? 0 : url ? rest + 1 : 4)));
    unsigned char *to = (unsigned char *)s->data;
    // (Two loops: each knows its alphabet.)
    if (url) b64_write(to, from, threes, 1);
    else b64_write(to, from, threes, 0);
    if (rest) {
        unsigned char last[3] = {0}, four[4];
        memcpy(last, from + 3 * threes, rest);
        b64_write(four, last, 1, url != 0);
        if (!url) memset(four + rest + 1, '=', 3 - rest);
        memcpy(to + 4 * threes, four, url ? rest + 1 : 4);
    }
    return s;
}

// The six bits of a character, or 0 and a bit in *bad.
static inline unsigned char b64_bits(unsigned char c, unsigned char *bad, int url) {
    unsigned char up = -((unsigned char)(c - 'A') < 26), low = -((unsigned char)(c - 'a') < 26);
    unsigned char digit = -((unsigned char)(c - '0') < 10);
    unsigned char p = -(c == (url ? '-' : '+')), q = -(c == (url ? '_' : '/'));
    *bad |= (unsigned char)~(up | low | digit | p | q);
    return (unsigned char)((up & (c - 65)) | (low & (c - 71)) | (digit & (c + 4)) | (p & 62) | (q & 63));
}

static inline unsigned char b64_read(unsigned char *restrict to, const unsigned char *restrict from, size_t fours, int url) {
    unsigned char bad = 0;
    size_t i = b64_read_fast(to, from, fours, url, &bad), left = fours - i;
    if (left > 2 && left <= 16) {
        unsigned char in[80], out[64];
        memset(in, 'A', sizeof in);
        memcpy(in, from + 4 * i, 4 * left);
        if (b64_read_fast(out, in, 20, url, &bad) >= 16) {
            memcpy(to + 3 * i, out, 3 * left);
            i = fours;
        }
    }
    for (; i < fours; i++) {
        unsigned char a = b64_bits(from[4 * i], &bad, url), b = b64_bits(from[4 * i + 1], &bad, url);
        unsigned char c = b64_bits(from[4 * i + 2], &bad, url), d = b64_bits(from[4 * i + 3], &bad, url);
        to[3 * i] = (unsigned char)(a << 2 | b >> 4);
        to[3 * i + 1] = (unsigned char)(b << 4 | c >> 2);
        to[3 * i + 2] = (unsigned char)(c << 6 | d);
    }
    return bad;
}

// The bytes of `text`, written the one right way; else NULL. `url`: the
// padding may be left out.
static BxStr *b64_strict(const BxStr *text, int url) {
    const unsigned char *from = (const unsigned char *)text->data;
    size_t n = (size_t)text->len, pads = 0;
    if (n % 4 == 0)
        while (pads < 2 && pads < n && from[n - 1 - pads] == '=') pads++;
    else if (!url) return NULL;
    n -= pads;
    size_t fours = n / 4, rest = n % 4;
    if (rest == 1) return NULL;
    BxStr *s = bx_str_alloc((int64_t)(3 * fours + (rest ? rest - 1 : 0)));
    unsigned char *to = (unsigned char *)s->data;
    unsigned char bad = url ? b64_read(to, from, fours, 1) : b64_read(to, from, fours, 0);
    if (rest) {
        unsigned char four[4] = {'A', 'A', 'A', 'A'}, three[3];
        memcpy(four, from + 4 * fours, rest);
        bad |= b64_read(three, four, 1, url);
        // The bits its last character has too many must be zeros: else one
        // value would have several texts.
        for (size_t i = rest - 1; i < 3; i++) bad |= three[i];
        memcpy(to + 3 * fours, three, rest - 1);
    }
    if (!bad) return s;
    bx_release(s);
    return NULL;
}

void *bx_crypto_from_base64url(const BxStr *text) { return b64_strict(text, 1); }

// NULL (none) if `text` isn't base64. Line ends inside are fine, as emails
// and key files have them.
void *bx_crypto_from_base64(const BxStr *text) {
    BxStr *s = b64_strict(text, 0);
    if (s) return s;
    size_t need = 0;
    int r = mbedtls_base64_decode(NULL, 0, &need, (const unsigned char *)text->data, (size_t)text->len);
    if (r == MBEDTLS_ERR_BASE64_INVALID_CHARACTER) return NULL;
    unsigned char *buf = malloc(need + 1);
    if (!buf) bx_fatal("out of memory");
    size_t n = 0;
    r = mbedtls_base64_decode(buf, need + 1, &n, (const unsigned char *)text->data, (size_t)text->len);
    if (r == 0) s = bx_str_from((const char *)buf, (int64_t)n);
    free(buf);
    return s;
}

/*
 * AES-GCM, ChaCha20-Poly1305 and XChaCha20-Poly1305: authenticated encryption,
 * with the processor's instructions (runtime/aead) or else Mbed TLS. `seal`
 * gives the ciphertext followed by its 16-byte tag; `open` checks the tag and
 * gives the plaintext, or NULL (none) when the key, nonce, data or extra data
 * don't match. The BinX side checks the lengths of keys and nonces first.
 */
enum { AES_GCM, CHACHA, XCHACHA };   // the numbers std/crypto.bx gives

// Seals (`open` 0) or opens `n` bytes. False: they aren't what was sealed.
static bool aead(int64_t kind, int open, const BxStr *key, const BxStr *nonce, const BxStr *aad,
                 const unsigned char *in, size_t n, unsigned char *out, unsigned char *tag) {
    const unsigned char *k = (const unsigned char *)key->data, *iv = (const unsigned char *)nonce->data;
    const unsigned char *ad = (const unsigned char *)aad->data;
    const size_t ad_len = (size_t)aad->len;
    unsigned char found[16];
    bool done;

    if (kind == AES_GCM) {
        bx_gcm_key ready;
        bx_gcm_ready(&ready, k, (unsigned)key->len * 8);
        done = (open ? bx_gcm_open : bx_gcm_seal)(&ready, iv, ad, ad_len, in, n, out, found);
        mbedtls_platform_zeroize(&ready, sizeof ready);
        if (!done) {
            // A processor without AES: Mbed TLS's tables.
            mbedtls_gcm_context g;
            mbedtls_gcm_init(&g);
            int r = mbedtls_gcm_setkey(&g, MBEDTLS_CIPHER_ID_AES, k, (unsigned)key->len * 8);
            if (r == 0) {
                r = mbedtls_gcm_crypt_and_tag(&g, open ? MBEDTLS_GCM_DECRYPT : MBEDTLS_GCM_ENCRYPT, n, iv, 12, ad, ad_len,
                                              in, out, 16, found);
            }
            mbedtls_gcm_free(&g);
            if (r != 0) bx_fatal("crypto: AES-GCM takes at most 64 GB in one message");
        }
    } else {
        // XChaCha: a key of its own from the nonce's first 16 bytes, then the other 8.
        unsigned char own[32], rest[12] = {0};
        if (kind == XCHACHA) {
            crypto_chacha20_h(own, k, iv);
            memcpy(rest + 4, iv + 16, 8);
            iv = rest;
        } else {
            memcpy(own, k, 32);
        }
        done = (open ? bx_chacha_open : bx_chacha_seal)(own, iv, ad, ad_len, in, n, out, found);
        if (!done) {
            mbedtls_chachapoly_context c;
            mbedtls_chachapoly_init(&c);
            int r = mbedtls_chachapoly_setkey(&c, own);
            r |= mbedtls_chachapoly_starts(&c, iv, open ? MBEDTLS_CHACHAPOLY_DECRYPT : MBEDTLS_CHACHAPOLY_ENCRYPT);
            r |= mbedtls_chachapoly_update_aad(&c, ad, ad_len);
            r |= mbedtls_chachapoly_update(&c, n, in, out);
            r |= mbedtls_chachapoly_finish(&c, found);
            mbedtls_chachapoly_free(&c);
            if (r != 0) bx_fatal("crypto: ChaCha20-Poly1305 takes at most 256 GB in one message");
        }
        mbedtls_platform_zeroize(own, sizeof own);
    }

    if (!open) {
        memcpy(tag, found, 16);
        return true;
    }
    return mbedtls_ct_memcmp(tag, found, 16) == 0;
}

// The sealed bytes, and their tag of 16 bytes after them.
void *bx_crypto_aead_seal(int64_t kind, const BxStr *key, const BxStr *nonce, const BxStr *plain, const BxStr *aad) {
    BxStr *s = bx_str_alloc(plain->len + 16);
    unsigned char *out = (unsigned char *)s->data;
    aead(kind, 0, key, nonce, aad, (const unsigned char *)plain->data, (size_t)plain->len, out, out + plain->len);
    return s;
}

/*
 * The parts that sealing is made of, for protocols that put them together in
 * their own way (SSH, QUIC). The BinX side checks every length first.
 */
void *bx_crypto_aes_ctr(const BxStr *key, const BxStr *counter, const BxStr *data) {
    BxStr *s = bx_str_alloc(data->len);
    unsigned char at[16], left[16];
    size_t used = 0;
    memcpy(at, counter->data, 16);

    mbedtls_aes_context c;
    mbedtls_aes_init(&c);
    int r = mbedtls_aes_setkey_enc(&c, (const unsigned char *)key->data, (unsigned)key->len * 8);
    if (r == 0) {
        r = mbedtls_aes_crypt_ctr(&c, (size_t)data->len, &used, at, left, (const unsigned char *)data->data,
                                  (unsigned char *)s->data);
    }
    mbedtls_aes_free(&c);
    mbedtls_platform_zeroize(left, sizeof left);
    if (r != 0) bx_fatal("crypto: AES failed");
    return s;
}

void *bx_crypto_chacha20(const BxStr *key, const BxStr *nonce, int64_t counter, const BxStr *data) {
    BxStr *s = bx_str_alloc(data->len);
    if (mbedtls_chacha20_crypt((const unsigned char *)key->data, (const unsigned char *)nonce->data, (uint32_t)counter,
                               (size_t)data->len, (const unsigned char *)data->data, (unsigned char *)s->data) != 0) {
        bx_fatal("crypto: ChaCha20 failed");
    }
    return s;
}

void *bx_crypto_poly1305(const BxStr *key, const BxStr *data) {
    BxStr *s = bx_str_alloc(16);
    if (mbedtls_poly1305_mac((const unsigned char *)key->data, (const unsigned char *)data->data, (size_t)data->len,
                             (unsigned char *)s->data) != 0) {
        bx_fatal("crypto: Poly1305 failed");
    }
    return s;
}

// X25519: both sides' keys are 32 bytes (the BinX side checks). NULL for a public key that
// gives nothing but zeros.
void *bx_crypto_x25519_public(const BxStr *key) {
    BxStr *s = bx_str_alloc(32);
    bx_x25519_public((uint8_t *)s->data, (const uint8_t *)key->data);
    return s;
}

void *bx_crypto_x25519_shared(const BxStr *key, const BxStr *other) {
    BxStr *s = bx_str_alloc(32);
    if (bx_x25519_shared((uint8_t *)s->data, (const uint8_t *)key->data, (const uint8_t *)other->data)) return s;
    bx_release(s);
    return NULL;
}

void *bx_crypto_aead_open(int64_t kind, const BxStr *key, const BxStr *nonce, const BxStr *sealed, const BxStr *aad) {
    if (sealed->len < 16) return NULL;
    const int64_t n = sealed->len - 16;
    const unsigned char *in = (const unsigned char *)sealed->data;
    BxStr *s = bx_str_alloc(n);
    unsigned char tag[16];
    memcpy(tag, in + n, 16);
    if (aead(kind, 1, key, nonce, aad, in, (size_t)n, (unsigned char *)s->data, tag)) return s;
    mbedtls_platform_zeroize(s->data, (size_t)n);
    bx_release(s);
    return NULL;
}

// ---------------------------------------------------------------- HMAC-SHA-1, PBKDF2-SHA-512

// HMAC-SHA-1 (RFC 2104): 20 bytes. For protocols that ask for it (TOTP,
// RFC 6238; old webhooks); SHA-1's weakness doesn't break HMAC.
void *bx_crypto_hmac_sha1(const BxStr *key, const BxStr *msg) {
    unsigned char out[20];
    mbedtls_md_hmac(mbedtls_md_info_from_type(MBEDTLS_MD_SHA1), (const unsigned char *)key->data,
                    (size_t)key->len, (const unsigned char *)msg->data, (size_t)msg->len, out);
    return bx_str_from((const char *)out, 20);
}

// PBKDF2 with HMAC-SHA-512; std/crypto.bx checked `len` (1 to 1024) and
// `iterations` (1 to 2^32 - 1).
void *bx_crypto_pbkdf2_sha512(const BxStr *password, const BxStr *salt, int64_t iterations, int64_t len) {
    unsigned char *out = malloc((size_t)len);
    if (!out) bx_fatal("out of memory");
    mbedtls_pkcs5_pbkdf2_hmac_ext(MBEDTLS_MD_SHA512, (const unsigned char *)password->data, (size_t)password->len,
                                  (const unsigned char *)salt->data, (size_t)salt->len, (unsigned int)iterations,
                                  (uint32_t)len, out);
    void *s = bx_str_from((const char *)out, (int64_t)len);
    mbedtls_platform_zeroize(out, (size_t)len);
    free(out);
    return s;
}

// ---------------------------------------------------------------- Argon2id

/* ---------------------------------------------------------------- bcrypt

   Checking bcrypt hashes ($2a$, $2b$, $2y$: PHP's password_hash default,
   Laravel's, Rails'), so passwords stored by those keep working. BinX never
   makes new ones: password_hash gives Argon2id. Blowfish as Bruce Schneier
   defined it, and bcrypt as Niels Provos and David Mazieres did (OpenBSD);
   the constants in blowfish_pi.h are pi's digits. */

#include "blowfish_pi.h"

typedef struct {
    uint32_t p[18];
    uint32_t s[4][256];
} BfState;

static uint32_t bf_f(const BfState *st, uint32_t x) {
    return ((st->s[0][x >> 24] + st->s[1][(x >> 16) & 0xff]) ^ st->s[2][(x >> 8) & 0xff]) + st->s[3][x & 0xff];
}

static void bf_encrypt(const BfState *st, uint32_t *l, uint32_t *r) {
    uint32_t a = *l, b = *r;
    for (int i = 0; i < 16; i += 2) {
        a ^= st->p[i];
        b ^= bf_f(st, a);
        b ^= st->p[i + 1];
        a ^= bf_f(st, b);
    }
    *l = b ^ st->p[17];
    *r = a ^ st->p[16];
}

// The next 4 bytes of `data`, big-endian, going round to its start.
static uint32_t bf_word(const uint8_t *data, size_t len, size_t *at) {
    uint32_t w = 0;
    for (int i = 0; i < 4; i++) {
        w = (w << 8) | data[*at];
        *at = (*at + 1) % len;
    }
    return w;
}

// Blowfish's key schedule, salted as bcrypt's ExpandKey: `salt` is NULL for
// the rounds without one.
static void bf_expand(BfState *st, const uint8_t *salt, const uint8_t *key, size_t key_len) {
    size_t k = 0, sa = 0;
    for (int i = 0; i < 18; i++) st->p[i] ^= bf_word(key, key_len, &k);
    uint32_t l = 0, r = 0;
    uint32_t *all[2] = {st->p, &st->s[0][0]};
    size_t sizes[2] = {18, 4 * 256};
    for (int part = 0; part < 2; part++) {
        for (size_t i = 0; i < sizes[part]; i += 2) {
            if (salt) {
                l ^= bf_word(salt, 16, &sa);
                r ^= bf_word(salt, 16, &sa);
            }
            bf_encrypt(st, &l, &r);
            all[part][i] = l;
            all[part][i + 1] = r;
        }
    }
}

static const char BCRYPT64[] = "./ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789";

static void bcrypt64_encode(const uint8_t *in, size_t n, char *out) {
    size_t o = 0;
    for (size_t i = 0; i < n; i += 3) {
        uint32_t c = (uint32_t)in[i] << 16;
        if (i + 1 < n) c |= (uint32_t)in[i + 1] << 8;
        if (i + 2 < n) c |= in[i + 2];
        out[o++] = BCRYPT64[(c >> 18) & 63];
        out[o++] = BCRYPT64[(c >> 12) & 63];
        if (i + 1 < n) out[o++] = BCRYPT64[(c >> 6) & 63];
        if (i + 2 < n) out[o++] = BCRYPT64[c & 63];
    }
}

// 22 characters into bcrypt's 16-byte salt; false if one isn't in the alphabet.
static bool bcrypt64_salt(const char *in, uint8_t out[16]) {
    uint32_t acc = 0;
    int bits = 0, o = 0;
    for (int i = 0; i < 22; i++) {
        const char *at = memchr(BCRYPT64, in[i], 64);
        if (!at) return false;
        acc = (acc << 6) | (uint32_t)(at - BCRYPT64);
        bits += 6;
        if (bits >= 8) {
            bits -= 8;
            out[o++] = (uint8_t)(acc >> bits);
        }
    }
    return true;
}

/* Whether `password` is the one bcrypt `hash` was made from: the hash is made
   again from its cost and salt and compared whole, in constant time, as PHP's
   password_verify does (a salt written another way doesn't match). */
int64_t bx_crypto_bcrypt_verify(const BxStr *password, const BxStr *hash) {
    const char *h = hash->data;
    if (hash->len != 60 || h[0] != '$' || h[1] != '2' || (h[2] != 'a' && h[2] != 'b' && h[2] != 'y') || h[3] != '$' ||
        h[4] < '0' || h[4] > '3' || h[5] < '0' || h[5] > '9' || h[6] != '$')
        return 0;
    int cost = (h[4] - '0') * 10 + (h[5] - '0');
    uint8_t salt[16];
    if (cost < 4 || cost > 31 || !bcrypt64_salt(h + 7, salt)) return 0;

    // The key: the password and its ending zero byte, at most 72 bytes.
    uint8_t key[72] = {0};
    size_t key_len = password->len < 72 ? (size_t)password->len + 1 : 72;
    memcpy(key, password->data, password->len < 72 ? (size_t)password->len : 72);

    BfState *st = malloc(sizeof *st);
    if (!st) bx_fatal("out of memory");
    memcpy(st->p, BF_PI_P, sizeof st->p);
    memcpy(st->s, BF_PI_S, sizeof st->s);
    bf_expand(st, salt, key, key_len);
    for (uint64_t round = 0; round < ((uint64_t)1 << cost); round++) {
        bf_expand(st, NULL, key, key_len);
        bf_expand(st, NULL, salt, 16);
    }
    static const uint8_t magic[24] = "OrpheanBeholderScryDoubt";
    size_t at = 0;
    uint32_t c[6];
    for (int i = 0; i < 6; i++) c[i] = bf_word(magic, 24, &at);
    for (int n = 0; n < 64; n++)
        for (int i = 0; i < 6; i += 2) bf_encrypt(st, &c[i], &c[i + 1]);
    free(st);
    memset(key, 0, sizeof key);

    uint8_t out[24];
    for (int i = 0; i < 6; i++) {
        out[4 * i] = (uint8_t)(c[i] >> 24);
        out[4 * i + 1] = (uint8_t)(c[i] >> 16);
        out[4 * i + 2] = (uint8_t)(c[i] >> 8);
        out[4 * i + 3] = (uint8_t)c[i];
    }
    char again[60];
    memcpy(again, h, 7);
    bcrypt64_encode(salt, 16, again + 7);
    bcrypt64_encode(out, 23, again + 29);
    uint8_t diff = 0;
    for (int i = 0; i < 60; i++) diff |= (uint8_t)(again[i] ^ h[i]);
    return diff == 0;
}

// Argon2id (RFC 9106) from Monocypher: `memory_kib` KiB of work memory,
// `passes` passes over it, `lanes` lanes (computed one after the other,
// with the same result as in parallel), an optional secret key and
// associated data. NULL when the memory can't be had. std/crypto.bx checked
// the numbers.
/* Six arguments: x86-64 passes only six in registers, and BinX's calls into C use only those.
   sizes = memory_kib * 2048 + len (len <= 1024), work = passes * 2^24 + lanes (lanes < 2^24). */
void *bx_crypto_argon2id(const BxStr *password, const BxStr *salt, int64_t sizes, int64_t work_costs,
                         const BxStr *key, const BxStr *ad) {
    int64_t memory_kib = sizes / 2048, len = sizes % 2048;
    int64_t passes = work_costs / 16777216, lanes = work_costs % 16777216;
    void *work = malloc((size_t)memory_kib * 1024);
    if (!work) return NULL;
    unsigned char *out = malloc((size_t)len);
    if (!out) {
        free(work);
        bx_fatal("out of memory");
    }
    crypto_argon2_config config = {
        .algorithm = CRYPTO_ARGON2_ID,
        .nb_blocks = (uint32_t)memory_kib,
        .nb_passes = (uint32_t)passes,
        .nb_lanes = (uint32_t)lanes,
    };
    crypto_argon2_inputs inputs = {
        .pass = (const uint8_t *)password->data,
        .salt = (const uint8_t *)salt->data,
        .pass_size = (uint32_t)password->len,
        .salt_size = (uint32_t)salt->len,
    };
    crypto_argon2_extras extras = {
        .key = (const uint8_t *)key->data,
        .ad = (const uint8_t *)ad->data,
        .key_size = (uint32_t)key->len,
        .ad_size = (uint32_t)ad->len,
    };
    crypto_argon2(out, (uint32_t)len, work, config, inputs, extras);
    void *s = bx_str_from((const char *)out, (int64_t)len);
    crypto_wipe(out, (size_t)len);
    crypto_wipe(work, (size_t)memory_kib * 1024);
    free(out);
    free(work);
    return s;
}

// ---------------------------------------------------------------- ECDSA P-256, P-384 and P-521

/*
  ECDSA on P-256, P-384 and P-521 (secp256r1, secp384r1 and secp521r1,
  NIST's curves: JWT's ES256, ES384 and ES512, WebAuthn, TLS). Keys are read
  and made by mbedTLS, which signs and checks with P-384 and P-521 itself and
  hands P-256 to p256/p256.c (see p256/p256_ecdsa.c). All work in constant time, with
  deterministic signatures (RFC 6979), so no weak random number can leak
  the key. Keys travel as DER: PKCS#8 private keys (SEC1 "EC PRIVATE KEY"
  is read too) and SubjectPublicKeyInfo public keys; std/crypto.bx turns
  them into PEM and back.
*/

// The largest curve's number, in bytes: P-521's take 66.
#define EC_MAX 66

// Room for r and s as DER.
#define EC_DER_MAX 150

// The curve of `bits` (256, 384 or 521, which std/crypto.bx gives).
static mbedtls_ecp_group_id curve_of(int64_t bits) {
    if (bits == 256) return MBEDTLS_ECP_DP_SECP256R1;
    return bits == 384 ? MBEDTLS_ECP_DP_SECP384R1 : MBEDTLS_ECP_DP_SECP521R1;
}

// The bytes of one of the curve's numbers (a coordinate, r, s, d): 32, 48 or 66.
static size_t ec_size(int64_t bits) {
    return ((size_t)bits + 7) / 8;
}

// A key on that curve from DER or PEM (`text` NUL-terminated for PEM): 0 when it
// is one, -1 otherwise. `private_key` asks for a private one.
static int ec_load(mbedtls_pk_context *pk, int64_t bits, const BxStr *key, int private_key) {
    mbedtls_pk_init(pk);
    // PEM needs its terminating NUL counted; DER is read as it is.
    char *text = malloc((size_t)key->len + 1);
    if (!text) bx_fatal("out of memory");
    memcpy(text, key->data, (size_t)key->len);
    text[key->len] = 0;
    size_t size = (size_t)key->len + (strstr(text, "-----BEGIN") ? 1 : 0);
    int rc = private_key
                 ? mbedtls_pk_parse_key(pk, (const unsigned char *)text, size, NULL, 0, os_random, NULL)
                 : mbedtls_pk_parse_public_key(pk, (const unsigned char *)text, size);
    mbedtls_platform_zeroize(text, (size_t)key->len + 1);
    free(text);
    if (rc != 0 || mbedtls_pk_get_type(pk) != MBEDTLS_PK_ECKEY ||
        mbedtls_pk_ec(*pk)->MBEDTLS_PRIVATE(grp).id != curve_of(bits)) {
        mbedtls_pk_free(pk);
        return -1;
    }
    return 0;
}

// A DER tag and length (below 256) at `out`: how many bytes that took.
static size_t der_head(unsigned char *out, unsigned char tag, size_t len) {
    size_t at = 0;
    out[at++] = tag;
    if (len > 127) out[at++] = 0x81;
    out[at++] = (unsigned char)len;
    return at;
}

// The PKCS#8 DER of a private key, around its SEC1 DER: the version 0, the
// algorithm (id-ecPublicKey and the curve), and SEC1 in an OCTET STRING.
// mbedTLS writes SEC1 only; Go, OpenSSL and Java read PKCS#8.
static void *ec_pkcs8(mbedtls_pk_context *pk, int64_t bits) {
    static const unsigned char p256[] = {0x02, 0x01, 0x00, 0x30, 0x13, 0x06, 0x07, 0x2a, 0x86, 0x48, 0xce, 0x3d,
                                         0x02, 0x01, 0x06, 0x08, 0x2a, 0x86, 0x48, 0xce, 0x3d, 0x03, 0x01, 0x07};
    static const unsigned char p384[] = {0x02, 0x01, 0x00, 0x30, 0x10, 0x06, 0x07, 0x2a, 0x86, 0x48, 0xce,
                                         0x3d, 0x02, 0x01, 0x06, 0x05, 0x2b, 0x81, 0x04, 0x00, 0x22};
    static const unsigned char p521[] = {0x02, 0x01, 0x00, 0x30, 0x10, 0x06, 0x07, 0x2a, 0x86, 0x48, 0xce,
                                         0x3d, 0x02, 0x01, 0x06, 0x05, 0x2b, 0x81, 0x04, 0x00, 0x23};
    const unsigned char *head = bits == 256 ? p256 : bits == 384 ? p384 : p521;
    size_t head_len = bits == 256 ? sizeof p256 : sizeof p384;
    // SEC1 is 121 bytes for P-256, 167 for P-384 and 223 for P-521 (whose
    // PKCS#8 is 241, 238 of them after the first head: der_head's limit is 255).
    unsigned char sec1[260], out[300], octets[3];
    int n = mbedtls_pk_write_key_der(pk, sec1, sizeof sec1);
    if (n <= 0) return NULL;
    size_t octets_len = der_head(octets, 0x04, (size_t)n);
    size_t at = der_head(out, 0x30, head_len + octets_len + (size_t)n);
    memcpy(out + at, head, head_len);
    at += head_len;
    memcpy(out + at, octets, octets_len);
    at += octets_len;
    memcpy(out + at, sec1 + sizeof sec1 - (size_t)n, (size_t)n);
    at += (size_t)n;
    void *s = bx_str_from((const char *)out, (int64_t)at);
    mbedtls_platform_zeroize(sec1, sizeof sec1);
    mbedtls_platform_zeroize(out, sizeof out);
    return s;
}

// A new private key, as PKCS#8 DER.
void *bx_crypto_ec_generate(int64_t bits) {
    mbedtls_pk_context pk;
    mbedtls_pk_init(&pk);
    void *s = NULL;
    if (mbedtls_pk_setup(&pk, mbedtls_pk_info_from_type(MBEDTLS_PK_ECKEY)) == 0 &&
        mbedtls_ecp_gen_key(curve_of(bits), mbedtls_pk_ec(pk), os_random, NULL) == 0) {
        s = ec_pkcs8(&pk, bits);
    }
    mbedtls_pk_free(&pk);
    return s;
}

// The public key (SubjectPublicKeyInfo DER) of a private or public key.
void *bx_crypto_ec_public_der(int64_t bits, const BxStr *key, int64_t private_key) {
    mbedtls_pk_context pk;
    if (ec_load(&pk, bits, key, (int)private_key) != 0) return NULL;
    unsigned char buf[200];
    int n = mbedtls_pk_write_pubkey_der(&pk, buf, sizeof buf);
    mbedtls_pk_free(&pk);
    if (n <= 0) return NULL;
    return bx_str_from((const char *)buf + sizeof buf - (size_t)n, n);
}

// The public point, uncompressed (0x04, x, y: 65, 97 or 133 bytes), of a public key.
void *bx_crypto_ec_point(int64_t bits, const BxStr *key) {
    mbedtls_pk_context pk;
    if (ec_load(&pk, bits, key, 0) != 0) return NULL;
    unsigned char buf[1 + 2 * EC_MAX];
    size_t n = 0;
    int rc = mbedtls_ecp_write_public_key(mbedtls_pk_ec(pk), MBEDTLS_ECP_PF_UNCOMPRESSED, &n, buf, sizeof buf);
    mbedtls_pk_free(&pk);
    if (rc != 0) return NULL;
    return bx_str_from((const char *)buf, (int64_t)n);
}

// A public key (SubjectPublicKeyInfo DER) from an uncompressed or
// compressed point; NULL when the point isn't on the curve.
void *bx_crypto_ec_from_point(int64_t bits, const BxStr *point) {
    mbedtls_pk_context pk;
    mbedtls_pk_init(&pk);
    void *s = NULL;
    if (mbedtls_pk_setup(&pk, mbedtls_pk_info_from_type(MBEDTLS_PK_ECKEY)) == 0) {
        mbedtls_ecp_keypair *ec = mbedtls_pk_ec(pk);
        mbedtls_ecp_point q;
        mbedtls_ecp_point_init(&q);
        if (mbedtls_ecp_group_load(&ec->MBEDTLS_PRIVATE(grp), curve_of(bits)) == 0 &&
            mbedtls_ecp_point_read_binary(&ec->MBEDTLS_PRIVATE(grp), &q, (const unsigned char *)point->data,
                                          (size_t)point->len) == 0 &&
            mbedtls_ecp_check_pubkey(&ec->MBEDTLS_PRIVATE(grp), &q) == 0 &&
            mbedtls_ecp_copy(&ec->MBEDTLS_PRIVATE(Q), &q) == 0) {
            unsigned char buf[200];
            int n = mbedtls_pk_write_pubkey_der(&pk, buf, sizeof buf);
            if (n > 0) s = bx_str_from((const char *)buf + sizeof buf - (size_t)n, n);
        }
        mbedtls_ecp_point_free(&q);
    }
    mbedtls_pk_free(&pk);
    return s;
}

// The private scalar d (32, 48 or 66 bytes) of a private key.
void *bx_crypto_ec_scalar(int64_t bits, const BxStr *key) {
    mbedtls_pk_context pk;
    if (ec_load(&pk, bits, key, 1) != 0) return NULL;
    unsigned char d[EC_MAX];
    size_t n = ec_size(bits);
    int rc = mbedtls_mpi_write_binary(&mbedtls_pk_ec(pk)->MBEDTLS_PRIVATE(d), d, n);
    mbedtls_pk_free(&pk);
    if (rc != 0) return NULL;
    void *s = bx_str_from((const char *)d, (int64_t)n);
    mbedtls_platform_zeroize(d, sizeof d);
    return s;
}

// A private key (PKCS#8 DER) from its scalar; NULL when it's out
// of range (0, or not below the curve's order).
void *bx_crypto_ec_from_scalar(int64_t bits, const BxStr *d) {
    mbedtls_pk_context pk;
    mbedtls_pk_init(&pk);
    void *s = NULL;
    if (mbedtls_pk_setup(&pk, mbedtls_pk_info_from_type(MBEDTLS_PK_ECKEY)) == 0) {
        mbedtls_ecp_keypair *ec = mbedtls_pk_ec(pk);
        if (mbedtls_ecp_read_key(curve_of(bits), ec, (const unsigned char *)d->data, (size_t)d->len) == 0 &&
            mbedtls_ecp_keypair_calc_public(ec, os_random, NULL) == 0) {
            s = ec_pkcs8(&pk, bits);
        }
    }
    mbedtls_pk_free(&pk);
    return s;
}

// r and s (each at most 66 bytes) as DER, a SEQUENCE of two INTEGERs, at
// the end of `buf`: its length; `*at` is where it starts. It fits (at most
// 139 bytes), so the writes can't fail.
static size_t ec_der(const mbedtls_mpi *r, const mbedtls_mpi *s, unsigned char buf[EC_DER_MAX], unsigned char **at) {
    unsigned char *p = buf + EC_DER_MAX;
    size_t len = (size_t)mbedtls_asn1_write_mpi(&p, buf, s);
    len += (size_t)mbedtls_asn1_write_mpi(&p, buf, r);
    len += (size_t)mbedtls_asn1_write_len(&p, buf, len);
    len += (size_t)mbedtls_asn1_write_tag(&p, buf, MBEDTLS_ASN1_CONSTRUCTED | MBEDTLS_ASN1_SEQUENCE);
    *at = p;
    return len;
}

// The signature of `data` hashed with SHA-`hash_bits`: r and s, 32, 48 or 66
// bytes each (JWS, WebAuthn's COSE), or DER (`der` 1: X.509, TLS, most
// libraries' default). NULL when the key isn't a private one on the curve.
void *bx_crypto_ec_sign(int64_t bits, const BxStr *key, const BxStr *data, int64_t hash_bits, int64_t der) {
    mbedtls_pk_context pk;
    if (ec_load(&pk, bits, key, 1) != 0) return NULL;
    unsigned char hash[64];
    mbedtls_md_type_t type;
    size_t hash_len = hash_of(hash_bits, data, hash, &type);
    mbedtls_ecp_keypair *ec = mbedtls_pk_ec(pk);
    mbedtls_mpi r, s;
    mbedtls_mpi_init(&r);
    mbedtls_mpi_init(&s);
    // Can't fail with a loaded key (RFC 6979 needs no random numbers).
    mbedtls_ecdsa_sign_det_ext(&ec->MBEDTLS_PRIVATE(grp), &r, &s, &ec->MBEDTLS_PRIVATE(d), hash, hash_len, type,
                               os_random, NULL);
    void *out;
    if (der) {
        unsigned char buf[EC_DER_MAX], *at;
        size_t n = ec_der(&r, &s, buf, &at);
        out = bx_str_from((const char *)at, (int64_t)n);
    } else {
        unsigned char raw[2 * EC_MAX];
        size_t n = ec_size(bits);
        mbedtls_mpi_write_binary(&r, raw, n);
        mbedtls_mpi_write_binary(&s, raw + n, n);
        out = bx_str_from((const char *)raw, (int64_t)(2 * n));
    }
    mbedtls_mpi_free(&r);
    mbedtls_mpi_free(&s);
    mbedtls_pk_free(&pk);
    return out;
}

// r and s from a DER signature: 0 when it is strict DER (the shortest
// lengths, no extra zeros, nothing after it; as Go and Wycheproof want, so
// one signature has one encoding), -1 otherwise. mbedTLS alone also takes
// BER forms.
static int ec_read_der(int64_t bits, const BxStr *sig, mbedtls_mpi *r, mbedtls_mpi *s) {
    unsigned char *p = (unsigned char *)sig->data, *end = p + sig->len;
    size_t len = 0;
    if (mbedtls_asn1_get_tag(&p, end, &len, MBEDTLS_ASN1_CONSTRUCTED | MBEDTLS_ASN1_SEQUENCE) != 0 ||
        p + len != end || mbedtls_asn1_get_mpi(&p, end, r) != 0 || mbedtls_asn1_get_mpi(&p, end, s) != 0 ||
        p != end || mbedtls_mpi_size(r) > ec_size(bits) || mbedtls_mpi_size(s) > ec_size(bits)) {
        return -1;
    }
    unsigned char buf[EC_DER_MAX], *at;
    size_t n = ec_der(r, s, buf, &at);
    return n == (size_t)sig->len && memcmp(at, sig->data, n) == 0 ? 0 : -1;
}

// Whether `sig` (r and s, 32, 48 or 66 bytes each; or DER with `der` 1) signs
// `data`, hashed with SHA-`hash_bits`, for the public key `key`. False, never
// a crash, for anything malformed.
int64_t bx_crypto_ec_verify(int64_t bits, const BxStr *key, const BxStr *data, const BxStr *sig, int64_t hash_bits,
                            int64_t der) {
    mbedtls_pk_context pk;
    if (ec_load(&pk, bits, key, 0) != 0) return 0;
    unsigned char hash[64];
    mbedtls_md_type_t type;
    size_t hash_len = hash_of(hash_bits, data, hash, &type), n = ec_size(bits);
    const unsigned char *given = (const unsigned char *)sig->data;
    mbedtls_mpi r, s;
    mbedtls_mpi_init(&r);
    mbedtls_mpi_init(&s);
    int read = der ? ec_read_der(bits, sig, &r, &s) == 0
                   : (size_t)sig->len == 2 * n && mbedtls_mpi_read_binary(&r, given, n) == 0 &&
                         mbedtls_mpi_read_binary(&s, given + n, n) == 0;
    mbedtls_ecp_keypair *ec = mbedtls_pk_ec(pk);
    int ok = read && mbedtls_ecdsa_verify(&ec->MBEDTLS_PRIVATE(grp), hash, hash_len, &ec->MBEDTLS_PRIVATE(Q), &r,
                                          &s) == 0;
    mbedtls_mpi_free(&r);
    mbedtls_mpi_free(&s);
    mbedtls_pk_free(&pk);
    return ok;
}
