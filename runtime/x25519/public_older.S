// public_older.S: which of s2n-bignum's files this processor and system use (see README.md).

#if defined(__x86_64__)
#include "s2n/curve25519_x25519base_alt.S"
#endif

#if defined(__ELF__)
.section .note.GNU-stack, "", %progbits   // no code on the stack, in an empty file too
#endif
