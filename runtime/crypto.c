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

#include "mbedtls/base64.h"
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

int64_t bx_crypto_ed25519_verify(const BxStr *public_key, const BxStr *msg, const BxStr *signature) {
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

// The RSASSA-PKCS1-v1_5 signature of `data` with SHA-256 (RS256, DKIM's
// rsa-sha256), made with the RSA private key in `pem`. NULL when it isn't one.
void *bx_crypto_rsa_sign_sha256(const BxStr *pem, const BxStr *data) {
    mbedtls_pk_context pk;
    mbedtls_pk_init(&pk);
    void *result = NULL;
    if (rsa_private(&pk, pem) == 0) {
        mbedtls_rsa_context *rsa = mbedtls_pk_rsa(pk);
        unsigned char hash[32];
        unsigned char sig[MBEDTLS_MPI_MAX_SIZE];
        size_t olen = 0;
        if (mbedtls_rsa_set_padding(rsa, MBEDTLS_RSA_PKCS_V15, MBEDTLS_MD_NONE) == 0 &&
            mbedtls_sha256((const unsigned char *)data->data, (size_t)data->len, hash, 0) == 0 &&
            mbedtls_pk_sign(&pk, MBEDTLS_MD_SHA256, hash, sizeof hash, sig, sizeof sig, &olen, os_random, NULL) ==
                0) {
            result = bx_str_from((const char *)sig, (int64_t)olen);
        }
    }
    mbedtls_pk_free(&pk);
    return result;
}

// Whether `sig` is the RSASSA-PKCS1-v1_5 SHA-256 signature of `data` by the
// RSA public key in `pem`. 0 when it isn't, or the key isn't one.
int64_t bx_crypto_rsa_verify_sha256(const BxStr *pem, const BxStr *data, const BxStr *sig) {
    mbedtls_pk_context pk;
    mbedtls_pk_init(&pk);
    char *text = pem_text(pem);
    int64_t ok = 0;
    unsigned char hash[32];
    if (mbedtls_pk_parse_public_key(&pk, (const unsigned char *)text, (size_t)pem->len + 1) == 0 &&
        mbedtls_pk_get_type(&pk) == MBEDTLS_PK_RSA &&
        mbedtls_rsa_set_padding(mbedtls_pk_rsa(pk), MBEDTLS_RSA_PKCS_V15, MBEDTLS_MD_NONE) == 0 &&
        mbedtls_sha256((const unsigned char *)data->data, (size_t)data->len, hash, 0) == 0) {
        ok = mbedtls_pk_verify(&pk, MBEDTLS_MD_SHA256, hash, sizeof hash, (const unsigned char *)sig->data,
                               (size_t)sig->len) == 0;
    }
    free(text);
    mbedtls_pk_free(&pk);
    return ok;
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

// The caller (std/crypto.bx) has checked 1 <= iterations and 1 <= len <= 1024.
void *bx_crypto_pbkdf2_sha256(const BxStr *password, const BxStr *salt, int64_t iterations, int64_t len) {
    unsigned char out[1024];
    mbedtls_pkcs5_pbkdf2_hmac_ext(MBEDTLS_MD_SHA256, (const unsigned char *)password->data, (size_t)password->len,
                                  (const unsigned char *)salt->data, (size_t)salt->len, (unsigned int)iterations,
                                  (uint32_t)len, out);
    return bx_str_from((const char *)out, len);
}

// `n` bytes from the operating system's secure random generator. The caller
// has checked 0 <= n <= 1 MB.
void *bx_crypto_random(int64_t n) {
    char *buf = n > 0 ? malloc((size_t)n) : NULL;
    if (n > 0 && !buf) bx_fatal("out of memory");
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
