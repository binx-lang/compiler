/*
  The key exchange X25519MLKEM768 for TLS 1.3: the one Chrome, Firefox, Go
  and Cloudflare use against an attacker who records traffic today and
  decrypts it years from now with a quantum computer.

  Both exchanges are done, and the connection's keys come from both secrets
  together. Someone has to break X25519 (what TLS already used) AND ML-KEM to
  read anything: the new mathematics can only add protection.

      client's share   ML-KEM public key (1184 bytes) + X25519 (32)
      server's share   ML-KEM ciphertext (1088)       + X25519 (32)
      shared secret    ML-KEM's (32)                  + X25519's (32)

  (draft-ietf-tls-ecdhe-mlkem.) Mbed TLS 3.6 doesn't have it: its files call
  these functions, in the few places marked "BinX".
*/
#include <string.h>

#include "ssl_misc.h"
#include "ssl_tls13_keys.h"
#include "mbedtls/platform.h"
#include "mbedtls/platform_util.h"

#define MLK_CONFIG_PARAMETER_SET 768
#include "mlkem/mlkem_native.h"

enum { EK = MLKEM768_PUBLICKEYBYTES, DK = MLKEM768_SECRETKEYBYTES, CT = MLKEM768_CIPHERTEXTBYTES, X = 32 };

static int is_client(const mbedtls_ssl_context *ssl) { return ssl->conf->endpoint == MBEDTLS_SSL_IS_CLIENT; }

void bx_hybrid_free(mbedtls_ssl_handshake_params *hs) {
    if (hs->bx_kem_key) mbedtls_zeroize_and_free(hs->bx_kem_key, DK);
    hs->bx_kem_key = NULL;
    mbedtls_platform_zeroize(hs->bx_kem_secret, sizeof hs->bx_kem_secret);
}

// Room for the client's private key, or (smaller) the public key a server got.
static int key_room(mbedtls_ssl_handshake_params *hs) {
    bx_hybrid_free(hs);
    hs->bx_kem_key = mbedtls_calloc(1, DK);
    return hs->bx_kem_key ? 0 : MBEDTLS_ERR_SSL_ALLOC_FAILED;
}

/*
  Our side's share, into `buf`. A client makes a new ML-KEM key; a server
  makes the secret, locked with the key the client sent.
*/
int bx_hybrid_write(mbedtls_ssl_context *ssl, unsigned char *buf, unsigned char *end, size_t *out_len) {
    mbedtls_ssl_handshake_params *hs = ssl->handshake;
    size_t kem = is_client(ssl) ? EK : CT, x = 0;
    MBEDTLS_SSL_CHK_BUF_PTR(buf, end, kem + X);

    unsigned char random[64];
    int r = ssl->conf->f_rng(ssl->conf->p_rng, random, sizeof random);
    if (r == 0 && is_client(ssl)) {
        r = key_room(hs);
        if (r == 0 && bx_mlkem768_keypair_derand(buf, hs->bx_kem_key, random) != 0) r = MBEDTLS_ERR_SSL_INTERNAL_ERROR;
    } else if (r == 0) {
        // The only failure is a public key that isn't one (FIPS 203, 7.2).
        if (bx_mlkem768_enc_derand(buf, hs->bx_kem_secret, hs->bx_kem_key, random) != 0) {
            MBEDTLS_SSL_PEND_FATAL_ALERT(MBEDTLS_SSL_ALERT_MSG_ILLEGAL_PARAMETER, MBEDTLS_ERR_SSL_ILLEGAL_PARAMETER);
            r = MBEDTLS_ERR_SSL_ILLEGAL_PARAMETER;
        }
    }
    mbedtls_platform_zeroize(random, sizeof random);
    if (r != 0) return r;

    r = mbedtls_ssl_tls13_generate_and_write_xxdh_key_exchange(ssl, MBEDTLS_SSL_IANA_TLS_GROUP_X25519, buf + kem, end, &x);
    *out_len = kem + x;
    return r;
}

/*
  The other side's share: `buf` starts at its two bytes of length. A server
  keeps the ML-KEM key for bx_hybrid_write; a client opens the ciphertext
  (a changed one gives a different secret, and the handshake fails later:
  that's how ML-KEM is defined, it tells an attacker nothing).
*/
int bx_hybrid_read(mbedtls_ssl_context *ssl, const unsigned char *buf, size_t len) {
    mbedtls_ssl_handshake_params *hs = ssl->handshake;
    size_t kem = is_client(ssl) ? CT : EK;
    if (len < 2 || MBEDTLS_GET_UINT16_BE(buf, 0) != kem + X || len - 2 < kem + X) {
        MBEDTLS_SSL_PEND_FATAL_ALERT(MBEDTLS_SSL_ALERT_MSG_ILLEGAL_PARAMETER, MBEDTLS_ERR_SSL_ILLEGAL_PARAMETER);
        return MBEDTLS_ERR_SSL_ILLEGAL_PARAMETER;
    }
    buf += 2;

    if (is_client(ssl)) {
        if (bx_mlkem768_dec(hs->bx_kem_secret, buf, hs->bx_kem_key) != 0) return MBEDTLS_ERR_SSL_INTERNAL_ERROR;
    } else {
        int r = key_room(hs);
        if (r != 0) return r;
        memcpy(hs->bx_kem_key, buf, EK);
    }

    memcpy(hs->xxdh_psa_peerkey, buf + kem, X);
    hs->xxdh_psa_peerkey_len = X;
    hs->tls13_key_exchange_inputs |= MBEDTLS_SSL_TLS1_3_KEY_EXCHANGE_INPUT_EPHEMERAL_PEER;
    return 0;
}

// Puts ML-KEM's secret before X25519's: *secret becomes the two together.
int bx_hybrid_secret(mbedtls_ssl_context *ssl, unsigned char **secret, size_t *len) {
    mbedtls_ssl_handshake_params *hs = ssl->handshake;
    size_t kem = sizeof hs->bx_kem_secret;
    unsigned char *both = mbedtls_calloc(1, kem + *len);
    if (!both) return MBEDTLS_ERR_SSL_ALLOC_FAILED;
    memcpy(both, hs->bx_kem_secret, kem);
    memcpy(both + kem, *secret, *len);
    mbedtls_zeroize_and_free(*secret, *len);
    *secret = both;
    *len += kem;
    bx_hybrid_free(hs);
    return 0;
}
