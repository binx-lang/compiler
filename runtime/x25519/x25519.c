// X25519 around s2n-bignum's assembler (see README.md).

#include "x25519.h"

typedef void Shared(uint8_t out[32], const uint8_t key[32], const uint8_t other[32]);
typedef void Public(uint8_t out[32], const uint8_t key[32]);

static int allowed = 2;

#if defined(__aarch64__)

#if defined(__APPLE__)
Shared bx_curve25519_x25519_byte_alt;
Public bx_curve25519_x25519base_byte_alt;
#define SHARED bx_curve25519_x25519_byte_alt
#define PUBLIC bx_curve25519_x25519base_byte_alt
#else
Shared bx_curve25519_x25519_byte;
Public bx_curve25519_x25519base_byte;
#define SHARED bx_curve25519_x25519_byte
#define PUBLIC bx_curve25519_x25519base_byte
#endif

static int best_way(void) { return 1; }
static Shared *shared_way(void) { return SHARED; }
static Public *public_way(void) { return PUBLIC; }

#elif defined(__x86_64__)

Shared bx_curve25519_x25519_byte, bx_curve25519_x25519_byte_alt;
Public bx_curve25519_x25519base_byte, bx_curve25519_x25519base_byte_alt;

// 2: with BMI2 and ADX (Intel since 2015, AMD since 2017). 1: any processor.
static int best_way(void) {
    __builtin_cpu_init();
    if (!__builtin_cpu_supports("bmi2")) return 1;
    uint32_t a = 7, b = 0, c = 0, d = 0;
    __asm__("cpuid" : "+a"(a), "=b"(b), "+c"(c), "=d"(d));
    return b >> 19 & 1 ? 2 : 1;   // ADX
}
static int newer(void) { return allowed > 1 && best_way() > 1; }
static Shared *shared_way(void) { return newer() ? bx_curve25519_x25519_byte : bx_curve25519_x25519_byte_alt; }
static Public *public_way(void) { return newer() ? bx_curve25519_x25519base_byte : bx_curve25519_x25519base_byte_alt; }

#else
#error "BinX builds for ARM64 and x86-64"
#endif

int bx_x25519_ways(int most) {
    allowed = most;
    return best_way();
}

void bx_x25519_public(uint8_t out[32], const uint8_t key[32]) { public_way()(out, key); }

int bx_x25519_shared(uint8_t out[32], const uint8_t key[32], const uint8_t other[32]) {
    shared_way()(out, key, other);
    uint8_t any = 0;
    for (int i = 0; i < 32; i++) any |= out[i];
    return any != 0;
}
