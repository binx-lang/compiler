/* BinX's settings for mbedTLS (MBEDTLS_USER_CONFIG_FILE: applied on top of
 * mbedTLS's own default configuration).
 *
 * Kept: TLS 1.2 and 1.3, client and server, with ECDHE key exchange
 * (X25519, P-256, P-384), AES-GCM and ChaCha20-Poly1305, RSA and ECDSA
 * certificates, PEM files, and readable error messages. Left out: what a
 * web server or client today doesn't need (DTLS, old ciphers, pre-shared
 * keys, renegotiation), so less code goes into programs. */

/* Thread-safe: BinX runs processes on several threads. */
#define MBEDTLS_THREADING_C
#define MBEDTLS_THREADING_PTHREAD

/* Sockets are BinX's own (non-blocking, through its scheduler). */
#undef MBEDTLS_NET_C
#undef MBEDTLS_TIMING_C

/* No datagram TLS. */
#undef MBEDTLS_SSL_PROTO_DTLS
#undef MBEDTLS_SSL_DTLS_ANTI_REPLAY
#undef MBEDTLS_SSL_DTLS_HELLO_VERIFY
#undef MBEDTLS_SSL_DTLS_CLIENT_PORT_REUSE
#undef MBEDTLS_SSL_DTLS_CONNECTION_ID
#undef MBEDTLS_SSL_DTLS_SRTP
#undef MBEDTLS_SSL_COOKIE_C

/* No renegotiation (a source of attacks, and gone in TLS 1.3). */
#undef MBEDTLS_SSL_RENEGOTIATION

/* Old or rarely used ciphers and hashes. */
#undef MBEDTLS_DES_C
#undef MBEDTLS_CAMELLIA_C
#undef MBEDTLS_ARIA_C
#undef MBEDTLS_CMAC_C
#undef MBEDTLS_NIST_KW_C
#undef MBEDTLS_RIPEMD160_C
#undef MBEDTLS_CIPHER_MODE_CFB
#undef MBEDTLS_CIPHER_MODE_OFB
#undef MBEDTLS_CIPHER_MODE_XTS
#undef MBEDTLS_CIPHER_NULL_CIPHER
#undef MBEDTLS_ECJPAKE_C
#undef MBEDTLS_KEY_EXCHANGE_ECJPAKE_ENABLED
#undef MBEDTLS_LMS_C
#undef MBEDTLS_PKCS7_C

/* Only ECDHE key exchanges (forward secrecy), no pre-shared keys or static
 * RSA. */
#undef MBEDTLS_KEY_EXCHANGE_PSK_ENABLED
#undef MBEDTLS_KEY_EXCHANGE_DHE_PSK_ENABLED
#undef MBEDTLS_KEY_EXCHANGE_ECDHE_PSK_ENABLED
#undef MBEDTLS_KEY_EXCHANGE_RSA_PSK_ENABLED
#undef MBEDTLS_KEY_EXCHANGE_RSA_ENABLED
#undef MBEDTLS_KEY_EXCHANGE_DHE_RSA_ENABLED
#undef MBEDTLS_KEY_EXCHANGE_ECDH_ECDSA_ENABLED
#undef MBEDTLS_KEY_EXCHANGE_ECDH_RSA_ENABLED
#undef MBEDTLS_DHM_C
#undef MBEDTLS_SSL_TLS1_3_KEY_EXCHANGE_MODE_PSK_ENABLED
#undef MBEDTLS_SSL_TLS1_3_KEY_EXCHANGE_MODE_PSK_EPHEMERAL_ENABLED
#undef MBEDTLS_SSL_EARLY_DATA

/* Curves: X25519, P-256, P-384 (what browsers and servers use), and P-521
 * for crypto.p521_* (tls.c doesn't offer it for key exchange). */
#undef MBEDTLS_ECP_DP_SECP192R1_ENABLED
#undef MBEDTLS_ECP_DP_SECP224R1_ENABLED
#undef MBEDTLS_ECP_DP_SECP192K1_ENABLED
#undef MBEDTLS_ECP_DP_SECP224K1_ENABLED
#undef MBEDTLS_ECP_DP_SECP256K1_ENABLED
#undef MBEDTLS_ECP_DP_BP256R1_ENABLED
#undef MBEDTLS_ECP_DP_BP384R1_ENABLED
#undef MBEDTLS_ECP_DP_BP512R1_ENABLED
#undef MBEDTLS_ECP_DP_CURVE448_ENABLED

/* Not used by BinX: certificate writing and requests, test code, debug
 * output, PSA's on-disk key storage. (Key writing in DER stays:
 * crypto.rsa_public_key gives a private key's public half with it.) */
#undef MBEDTLS_X509_CRT_WRITE_C
#undef MBEDTLS_X509_CSR_WRITE_C
#undef MBEDTLS_X509_CREATE_C
#undef MBEDTLS_X509_CSR_PARSE_C
#undef MBEDTLS_PEM_WRITE_C
#undef MBEDTLS_SELF_TEST
#undef MBEDTLS_DEBUG_C
#undef MBEDTLS_PSA_CRYPTO_STORAGE_C
#undef MBEDTLS_PSA_ITS_FILE_C
#undef MBEDTLS_VERSION_FEATURES
#undef MBEDTLS_SSL_CACHE_C
#undef MBEDTLS_SSL_TICKET_C

/* ECDSA with P-256 is p256/p256.c, ten times faster; p256/p256_ecdsa.c hands
 * the other curves to mbedTLS's own code. */
#define MBEDTLS_ECDSA_SIGN_ALT
#define MBEDTLS_ECDSA_VERIFY_ALT

/* On ARM, SHA-256 and SHA-512 with the processor's own instructions, when it
 * has them (asked once, as the program runs). */
#if defined(__aarch64__)
#define MBEDTLS_SHA256_USE_ARMV8_A_CRYPTO_IF_PRESENT
#define MBEDTLS_SHA512_USE_A64_CRYPTO_IF_PRESENT
#endif

/* SHA-1, on both: sha2/sha1.c. */
#define MBEDTLS_SHA1_PROCESS_ALT

/* The same for SHA-256 on Intel and AMD: sha2/sha256_x86.c. */
#if defined(__x86_64__)
#define MBEDTLS_SHA256_PROCESS_ALT
#endif
