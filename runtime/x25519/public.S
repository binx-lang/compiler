// public.S: which of s2n-bignum's files this processor and system use (see README.md).

#if defined(__aarch64__) && defined(__APPLE__)
#include "s2n/curve25519_x25519base_byte_alt.S"
#elif defined(__aarch64__)
#include "s2n/curve25519_x25519base_byte.S"
#elif defined(__x86_64__)
#include "s2n/curve25519_x25519base.S"
#endif

#if defined(__ELF__)
.section .note.GNU-stack, "", %progbits   // no code on the stack, in an empty file too
#endif
