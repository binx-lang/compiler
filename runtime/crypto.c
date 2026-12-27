// The `crypto` and `base64` modules: hashing, HMAC, PBKDF2, signatures,
// secure random bytes and base64, from mbedTLS (runtime/mbedtls) and, for
// Ed25519, Monocypher (runtime/monocypher). BinX implements no cryptography
// itself. Linked, with mbedTLS, only into programs that call it.

#include "bx.h"

#include <stdint.h>
#include <errno.h>
#include <stdbool.h>
#include <stdlib.h>
#include <string.h>

#include "mbedtls/asn1write.h"
#include "mbedtls/base64.h"
#include "mbedtls/ecdsa.h"
#include "mbedtls/ecp.h"
#include "mbedtls/gcm.h"
#include "mbedtls/platform_util.h"
#include "mbedtls/md.h"
#include "mbedtls/md5.h"
#include "mbedtls/pk.h"
#include "mbedtls/pkcs5.h"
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
    if (rsa_private(&pk, pem) == 0) {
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

void *bx_crypto_base64(const BxStr *data) {
    size_t need = 0;
    mbedtls_base64_encode(NULL, 0, &need, (const unsigned char *)data->data, (size_t)data->len);
    unsigned char *buf = malloc(need + 1);
    if (!buf) bx_fatal("out of memory");
    size_t n = 0;
    mbedtls_base64_encode(buf, need + 1, &n, (const unsigned char *)data->data, (size_t)data->len);
    void *s = bx_str_from((const char *)buf, (int64_t)n);
    free(buf);
    return s;
}

// NULL (none) if `text` isn't valid base64.
void *bx_crypto_from_base64(const BxStr *text) {
    size_t need = 0;
    int r = mbedtls_base64_decode(NULL, 0, &need, (const unsigned char *)text->data, (size_t)text->len);
    if (r == MBEDTLS_ERR_BASE64_INVALID_CHARACTER) return NULL;
    unsigned char *buf = malloc(need + 1);
    if (!buf) bx_fatal("out of memory");
    size_t n = 0;
    r = mbedtls_base64_decode(buf, need + 1, &n, (const unsigned char *)text->data, (size_t)text->len);
    void *s = r == 0 ? bx_str_from((const char *)buf, (int64_t)n) : NULL;
    free(buf);
    return s;
}

/*
 * AES-256-GCM: authenticated encryption. `seal` gives the ciphertext followed
 * by its 16-byte tag; `open` checks the tag and gives the plaintext, or NULL
 * (none) when the key, nonce, data or extra data don't match. The BinX side
 * checks the lengths (32-byte key, 12-byte nonce) before calling.
 */
void *bx_crypto_aes256_gcm_seal(const BxStr *key, const BxStr *nonce, const BxStr *plain, const BxStr *aad) {
    mbedtls_gcm_context g;
    mbedtls_gcm_init(&g);
    if (mbedtls_gcm_setkey(&g, MBEDTLS_CIPHER_ID_AES, (const unsigned char *)key->data, 256) != 0) {
        bx_fatal("crypto.aes256_gcm_seal: the key wasn't accepted");
    }
    unsigned char *out = malloc((size_t)plain->len + 16 + 1);
    if (!out) bx_fatal("out of memory");
    int r = mbedtls_gcm_crypt_and_tag(&g, MBEDTLS_GCM_ENCRYPT, (size_t)plain->len,
        (const unsigned char *)nonce->data, (size_t)nonce->len,
        (const unsigned char *)aad->data, (size_t)aad->len,
        (const unsigned char *)plain->data, out, 16, out + plain->len);
    mbedtls_gcm_free(&g);
    if (r != 0) bx_fatal("crypto.aes256_gcm_seal: encryption failed");
    void *s = bx_str_from((const char *)out, plain->len + 16);
    free(out);
    return s;
}

void *bx_crypto_aes256_gcm_open(const BxStr *key, const BxStr *nonce, const BxStr *sealed, const BxStr *aad) {
    if (sealed->len < 16) return NULL;
    mbedtls_gcm_context g;
    mbedtls_gcm_init(&g);
    if (mbedtls_gcm_setkey(&g, MBEDTLS_CIPHER_ID_AES, (const unsigned char *)key->data, 256) != 0) {
        bx_fatal("crypto.aes256_gcm_open: the key wasn't accepted");
    }
    size_t n = (size_t)sealed->len - 16;
    unsigned char *out = malloc(n + 1);
    if (!out) bx_fatal("out of memory");
    int r = mbedtls_gcm_auth_decrypt(&g, n,
        (const unsigned char *)nonce->data, (size_t)nonce->len,
        (const unsigned char *)aad->data, (size_t)aad->len,
        (const unsigned char *)sealed->data + n, 16,
        (const unsigned char *)sealed->data, out);
    mbedtls_gcm_free(&g);
    void *s = r == 0 ? bx_str_from((const char *)out, (int64_t)n) : NULL;
    mbedtls_platform_zeroize(out, n);
    free(out);
    return s;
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
