// Looks a name up with runtime/dns.c, for tests/dns.rs. Prints each address,
// or why there is none. The "random" bytes are known: 0xAB 0xCD.

#include <arpa/inet.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/socket.h>

int bx_dns_lookup(const char *host, int port, struct sockaddr_storage *out, socklen_t *lens, int max,
                  const char **why);

ssize_t getrandom(void *buf, size_t n, unsigned flags) {
    (void)flags;
    for (size_t i = 0; i < n; i++) ((unsigned char *)buf)[i] = i % 2 ? 0xCD : 0xAB;
    return (ssize_t)n;
}

void bx_fatal(const char *msg) {
    printf("fatal: %s\n", msg);
    exit(1);
}

int main(int argc, char **argv) {
    struct sockaddr_storage out[64];
    socklen_t lens[64];
    const char *why = "?";
    int n = argc > 1 ? bx_dns_lookup(argv[1], 80, out, lens, 64, &why) : 0;
    if (n == 0) printf("none: %s\n", why);
    for (int i = 0; i < n; i++) {
        char text[64];
        const void *at = out[i].ss_family == AF_INET ? (void *)&((struct sockaddr_in *)&out[i])->sin_addr
                                                     : (void *)&((struct sockaddr_in6 *)&out[i])->sin6_addr;
        printf("%s\n", inet_ntop(out[i].ss_family, at, text, sizeof text));
    }
    return 0;
}
