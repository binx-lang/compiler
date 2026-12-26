// What a server's TLS session keeps of its client's first message (ja4.c).
#ifndef BX_JA4_H
#define BX_JA4_H

#include <stddef.h>
#include <stdint.h>

typedef struct {
    uint8_t *raw; // what has come so far, until the message is whole
    size_t n;
    int done;
    char ja4[40];   // "" when it couldn't be read
    char site[256]; // the name it asked for (SNI), or ""
} BxHello;

// Bytes from the client, as they came.
void bx_hello_take(BxHello *h, const uint8_t *data, size_t n);
// Forgets what was kept to read it.
void bx_hello_end(BxHello *h);

#endif
