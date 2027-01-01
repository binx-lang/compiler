// Which names a certificate authority may sign for (cert_names.c).
#pragma once
#include <stdint.h>
#include "mbedtls/x509_crt.h"

#define BX_MOST_CHAIN MBEDTLS_X509_MAX_VERIFY_CHAIN_SIZE

typedef struct {
    const mbedtls_x509_crt *chain[BX_MOST_CHAIN];
    const char *host; // the server's name, for a client
    int next, top;
    int work;
    int refused; // for a name that one of them may not sign for
} BxNames;

// For mbedtls_ssl_set_verify, with a BxNames.
int bx_names_look(void *chain, mbedtls_x509_crt *crt, int depth, uint32_t *flags);
