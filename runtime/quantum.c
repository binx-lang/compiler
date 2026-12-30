/*
  crypto.mlkem* and crypto.mldsa*: cryptography that holds against quantum
  computers (FIPS 203 and 204), from mlkem-native and mldsa-native
  (runtime/mlkem, runtime/mldsa).

  std/crypto.bx checks every length before it calls: a private key is a seed
  or the whole key, and the functions here tell them apart by length.
*/
#include <stdint.h>
#include <string.h>

#include "bx.h"
#include "monocypher.h" // crypto_wipe

typedef struct {
    int level;
    int pk, sk, out; // sizes: public key, private key, ciphertext or signature
    int (*keypair)(uint8_t *pk, uint8_t *sk, const uint8_t *seed);
    int (*enc)(uint8_t *ct, uint8_t *secret, const uint8_t *pk, const uint8_t *random);
    int (*dec)(uint8_t *secret, const uint8_t *ct, const uint8_t *sk);
} Kem;

typedef struct {
    int level;
    int pk, sk, out;
    int (*keypair)(uint8_t *pk, uint8_t *sk, const uint8_t *seed);
    int (*sign)(uint8_t *sig, const uint8_t *m, size_t mlen, const uint8_t *pre, size_t prelen, const uint8_t *random,
                const uint8_t *sk, int externalmu);
    int (*verify)(const uint8_t *sig, const uint8_t *m, size_t mlen, const uint8_t *ctx, size_t ctxlen,
                  const uint8_t *pk);
} Dsa;

#define KEM(L)                                                                      \
    int bx_mlkem##L##_keypair_derand(uint8_t *, uint8_t *, const uint8_t *);        \
    int bx_mlkem##L##_enc_derand(uint8_t *, uint8_t *, const uint8_t *, const uint8_t *); \
    int bx_mlkem##L##_dec(uint8_t *, const uint8_t *, const uint8_t *);
#define DSA(L)                                                                      \
    int bx_mldsa##L##_keypair_internal(uint8_t *, uint8_t *, const uint8_t *);      \
    int bx_mldsa##L##_signature_internal(uint8_t *, const uint8_t *, size_t, const uint8_t *, size_t, const uint8_t *, \
                                         const uint8_t *, int);                     \
    int bx_mldsa##L##_verify(const uint8_t *, const uint8_t *, size_t, const uint8_t *, size_t, const uint8_t *);
KEM(768)
KEM(1024)
DSA(44)
DSA(65)
DSA(87)

enum { KEM_SK = 3168, KEM_PK = 1568, KEM_CT = 1568, DSA_SK = 4896, DSA_PK = 2592, DSA_SIG = 4627 }; // the largest

static Kem kem(int64_t level) {
    if (level == 768)
        return (Kem){768, 1184, 2400, 1088, bx_mlkem768_keypair_derand, bx_mlkem768_enc_derand, bx_mlkem768_dec};
    return (Kem){1024, 1568, 3168, 1568, bx_mlkem1024_keypair_derand, bx_mlkem1024_enc_derand, bx_mlkem1024_dec};
}

static Dsa dsa(int64_t level) {
    if (level == 44)
        return (Dsa){44, 1312, 2560, 2420, bx_mldsa44_keypair_internal, bx_mldsa44_signature_internal, bx_mldsa44_verify};
    if (level == 65)
        return (Dsa){65, 1952, 4032, 3309, bx_mldsa65_keypair_internal, bx_mldsa65_signature_internal, bx_mldsa65_verify};
    return (Dsa){87, 2592, 4896, 4627, bx_mldsa87_keypair_internal, bx_mldsa87_signature_internal, bx_mldsa87_verify};
}

static const uint8_t *bytes(const BxStr *s) { return (const uint8_t *)s->data; }

// The public key (or, with `whole`, the private one) of a 64-byte seed.
void *bx_crypto_mlkem_key(int64_t level, const BxStr *seed, int64_t whole) {
    Kem k = kem(level);
    uint8_t pk[KEM_PK], sk[KEM_SK];
    // (It only fails when told to check itself, which isn't built in.)
    (void)!k.keypair(pk, sk, bytes(seed));
    void *out = whole ? bx_str_from((const char *)sk, k.sk) : bx_str_from((const char *)pk, k.pk);
    crypto_wipe(sk, sizeof sk);
    return out;
}

// The 32-byte secret, then the ciphertext; NULL for a public key that isn't one.
void *bx_crypto_mlkem_encapsulate(int64_t level, const BxStr *public_key, const BxStr *random) {
    Kem k = kem(level);
    uint8_t out[32 + KEM_CT];
    if (k.enc(out + 32, out, bytes(public_key), bytes(random)) != 0) return NULL;
    void *s = bx_str_from((const char *)out, 32 + k.out);
    crypto_wipe(out, 32);
    return s;
}

// The secret; NULL for a private key that isn't one (its own checksum fails).
void *bx_crypto_mlkem_decapsulate(int64_t level, const BxStr *key, const BxStr *ciphertext) {
    Kem k = kem(level);
    uint8_t pk[KEM_PK], sk[KEM_SK], secret[32];
    const uint8_t *private_key = bytes(key);
    if (key->len == 64) {
        (void)!k.keypair(pk, sk, private_key);
        private_key = sk;
    }
    void *out = k.dec(secret, bytes(ciphertext), private_key) == 0 ? bx_str_from((const char *)secret, 32) : NULL;
    crypto_wipe(sk, sizeof sk);
    crypto_wipe(secret, sizeof secret);
    return out;
}

// The public key (or, with `whole`, the private one) of a 32-byte seed.
void *bx_crypto_mldsa_key(int64_t level, const BxStr *seed, int64_t whole) {
    Dsa d = dsa(level);
    uint8_t pk[DSA_PK], sk[DSA_SK];
    (void)!d.keypair(pk, sk, bytes(seed));
    void *out = whole ? bx_str_from((const char *)sk, d.sk) : bx_str_from((const char *)pk, d.pk);
    crypto_wipe(sk, sizeof sk);
    return out;
}

// Whether a whole private key holds secret numbers that a key can have. They
// are small, from -eta to eta, but the bits they are stored in have room for
// more, and FIPS 204 leaves looking at that to the caller: signing with
// impossible ones could take for ever, or give something that isn't a
// signature. They come after rho, K and tr (128 bytes). Every byte is looked
// at whatever the others were, so that the time says nothing about the key.
static int possible(int64_t level, const uint8_t *key) {
    unsigned bad = 0;
    const uint8_t *p = key + 128;
    if (level == 65) {
        // eta 4: from 0 to 8 in 4 bits, 11 polynomials of 128 bytes.
        for (int i = 0; i < 11 * 128; i++) bad |= (p[i] >> 3) & (p[i] | p[i] >> 1 | p[i] >> 2) & 0x11u;
        return bad == 0;
    }
    // eta 2: from 0 to 4 in 3 bits, 8 or 15 polynomials of 96 bytes.
    int len = (level == 44 ? 8 : 15) * 96;
    for (int i = 0; i < len; i += 3) {
        unsigned v = p[i] | (unsigned)p[i + 1] << 8 | (unsigned)p[i + 2] << 16;
        bad |= (v >> 2) & (v | v >> 1) & 0x249249u;
    }
    return bad == 0;
}

// `random` is 32 bytes; zeros give the same signature every time (FIPS 204's
// deterministic variant). NULL for a private key that isn't one.
void *bx_crypto_mldsa_sign(int64_t level, const BxStr *key, const BxStr *msg, const BxStr *context, const BxStr *random) {
    Dsa d = dsa(level);
    uint8_t pk[DSA_PK], sk[DSA_SK], sig[DSA_SIG], pre[2 + 255];
    const uint8_t *private_key = bytes(key);
    if (key->len == 32) {
        (void)!d.keypair(pk, sk, private_key);
        private_key = sk;
    } else if (!possible(level, private_key)) {
        return NULL;
    }
    // What is signed is 0 (the message itself, not its hash), the context's
    // length, the context and the message (FIPS 204, algorithm 2).
    pre[0] = 0;
    pre[1] = (uint8_t)context->len;
    memcpy(pre + 2, context->data, (size_t)context->len);
    int r = d.sign(sig, bytes(msg), (size_t)msg->len, pre, 2 + (size_t)context->len, bytes(random), private_key, 0);
    void *out = r == 0 ? bx_str_from((const char *)sig, d.out) : NULL;
    crypto_wipe(sk, sizeof sk);
    return out;
}

int64_t bx_crypto_mldsa_verify(int64_t level, const BxStr *key, const BxStr *msg, const BxStr *context, const BxStr *sig) {
    return dsa(level).verify(bytes(sig), bytes(msg), (size_t)msg->len, bytes(context), (size_t)context->len, bytes(key)) == 0;
}
