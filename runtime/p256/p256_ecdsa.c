/*
  mbedTLS's hooks for ECDSA (MBEDTLS_ECDSA_SIGN_ALT and _VERIFY_ALT, in
  tls_config.h): everything that signs or checks with P-256, TLS
  certificates included, uses p256.c. The other curves use mbedTLS's own
  code (ecdsa_any.c).
*/
#include <string.h>

#include "mbedtls/ecdsa.h"
#include "mbedtls/platform_util.h"
#include "p256.h"

typedef int (*random_fn)(void *, unsigned char *, size_t);

int bx_any_ecdsa_sign(mbedtls_ecp_group *grp, mbedtls_mpi *r, mbedtls_mpi *s, const mbedtls_mpi *d,
                      const unsigned char *buf, size_t blen, random_fn f_rng, void *p_rng);
int bx_any_ecdsa_verify(mbedtls_ecp_group *grp, const unsigned char *buf, size_t blen, const mbedtls_ecp_point *q,
                        const mbedtls_mpi *r, const mbedtls_mpi *s);

// The hash as P-256 takes it: its first 32 bytes, or zeros before a short one.
static void hash_32(uint8_t out[32], const unsigned char *buf, size_t len) {
    memset(out, 0, 32);
    if (len > 32) len = 32;
    if (len > 0) memcpy(out + 32 - len, buf, len);
}

int mbedtls_ecdsa_sign(mbedtls_ecp_group *grp, mbedtls_mpi *r, mbedtls_mpi *s, const mbedtls_mpi *d,
                       const unsigned char *buf, size_t blen, random_fn f_rng, void *p_rng) {
    if (grp->id != MBEDTLS_ECP_DP_SECP256R1) return bx_any_ecdsa_sign(grp, r, s, d, buf, blen, f_rng, p_rng);
    if (mbedtls_mpi_cmp_int(d, 1) < 0 || mbedtls_mpi_cmp_mpi(d, &grp->N) >= 0) return MBEDTLS_ERR_ECP_INVALID_KEY;

    uint8_t hash[32], key[32], once[32], r32[32], s32[32];
    hash_32(hash, buf, blen);
    mbedtls_mpi k;
    mbedtls_mpi_init(&k);
    int ret = mbedtls_mpi_write_binary(d, key, 32);
    int done = 0;
    for (int tries = 0; ret == 0 && !done && tries < 10; tries++) {
        ret = mbedtls_ecp_gen_privkey(grp, &k, f_rng, p_rng);
        if (ret == 0) ret = mbedtls_mpi_write_binary(&k, once, 32);
        if (ret == 0) done = bx_p256_sign(r32, s32, key, once, hash) == 0;
    }
    if (ret == 0 && !done) ret = MBEDTLS_ERR_ECP_RANDOM_FAILED;
    if (ret == 0) ret = mbedtls_mpi_read_binary(r, r32, 32);
    if (ret == 0) ret = mbedtls_mpi_read_binary(s, s32, 32);
    mbedtls_mpi_free(&k);
    mbedtls_platform_zeroize(key, sizeof key);
    mbedtls_platform_zeroize(once, sizeof once);
    return ret;
}

int mbedtls_ecdsa_verify(mbedtls_ecp_group *grp, const unsigned char *buf, size_t blen, const mbedtls_ecp_point *q,
                         const mbedtls_mpi *r, const mbedtls_mpi *s) {
    if (grp->id != MBEDTLS_ECP_DP_SECP256R1) return bx_any_ecdsa_verify(grp, buf, blen, q, r, s);
    uint8_t hash[32], x[32], y[32], r32[32], s32[32];
    hash_32(hash, buf, blen);
    // A negative number, or one that doesn't fit, is no signature or point.
    if (mbedtls_mpi_cmp_int(r, 1) < 0 || mbedtls_mpi_cmp_int(s, 1) < 0 || mbedtls_mpi_write_binary(r, r32, 32) != 0 ||
        mbedtls_mpi_write_binary(s, s32, 32) != 0 || mbedtls_mpi_cmp_int(&q->MBEDTLS_PRIVATE(Z), 1) != 0 ||
        mbedtls_mpi_write_binary(&q->MBEDTLS_PRIVATE(X), x, 32) != 0 ||
        mbedtls_mpi_write_binary(&q->MBEDTLS_PRIVATE(Y), y, 32) != 0) {
        return MBEDTLS_ERR_ECP_VERIFY_FAILED;
    }
    return bx_p256_verify(x, y, r32, s32, hash) ? 0 : MBEDTLS_ERR_ECP_VERIFY_FAILED;
}
