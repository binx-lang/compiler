// The `crypto` and `base64` modules: hashing, HMAC, PBKDF2, secure random
// bytes and base64, all from mbedTLS (runtime/mbedtls). BinX implements no
// cryptography itself. Linked, with mbedTLS, only into programs that call it.

#include "bx.h"

#include <stdint.h>
#include <errno.h>
#include <stdbool.h>
#include <stdlib.h>
#include <string.h>

#include "mbedtls/base64.h"
#include "mbedtls/md.h"
#include "mbedtls/md5.h"
#include "mbedtls/pkcs5.h"
#include "mbedtls/sha256.h"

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

void *bx_crypto_md5(const BxStr *data) {
    unsigned char out[16];
    mbedtls_md5((const unsigned char *)data->data, (size_t)data->len, out);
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
bool bx_crypto_equal(const BxStr *a, const BxStr *b) {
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
