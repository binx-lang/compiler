/*
  mbedTLS's own ECDSA, unchanged but for its functions' names: what
  p256_ecdsa.c (next to this file) uses for every curve that isn't P-256.
*/
#include "mbedtls/build_info.h"

#undef MBEDTLS_ECDSA_SIGN_ALT
#undef MBEDTLS_ECDSA_VERIFY_ALT

#define mbedtls_ecdsa_can_do bx_any_ecdsa_can_do
#define mbedtls_ecdsa_sign_restartable bx_any_ecdsa_sign_restartable
#define mbedtls_ecdsa_sign bx_any_ecdsa_sign
#define mbedtls_ecdsa_sign_det_restartable bx_any_ecdsa_sign_det_restartable
#define mbedtls_ecdsa_sign_det_ext bx_any_ecdsa_sign_det_ext
#define mbedtls_ecdsa_verify_restartable bx_any_ecdsa_verify_restartable
#define mbedtls_ecdsa_verify bx_any_ecdsa_verify
#define mbedtls_ecdsa_write_signature_restartable bx_any_ecdsa_write_signature_restartable
#define mbedtls_ecdsa_write_signature bx_any_ecdsa_write_signature
#define mbedtls_ecdsa_read_signature bx_any_ecdsa_read_signature
#define mbedtls_ecdsa_read_signature_restartable bx_any_ecdsa_read_signature_restartable
#define mbedtls_ecdsa_genkey bx_any_ecdsa_genkey
#define mbedtls_ecdsa_from_keypair bx_any_ecdsa_from_keypair
#define mbedtls_ecdsa_init bx_any_ecdsa_init
#define mbedtls_ecdsa_free bx_any_ecdsa_free
#define mbedtls_ecdsa_restart_init bx_any_ecdsa_restart_init
#define mbedtls_ecdsa_restart_free bx_any_ecdsa_restart_free

#include "../mbedtls/library/ecdsa.c"
