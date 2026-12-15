// Counts the primes below 3,000,000 by trial division, by hand in ARM64
// assembly (macOS). The same algorithm as primes.c and primes.bx.
.text
.globl _main
.p2align 2
_main:
    sub sp, sp, #48
    stp x29, x30, [sp, #32]
    add x29, sp, #32
    stp x19, x20, [sp, #16]
    str x21, [sp, #8]
    mov x19, #0                // count
    mov x20, #0                // n
    movz x21, #0xC6C0          // 3,000,000 = 0x2DC6C0
    movk x21, #0x2D, lsl #16
Lnext_n:
    cmp x20, x21
    b.ge Ldone
    cmp x20, #2
    b.lt Lnot_prime
    mov x9, #2                 // d
Ltry:
    mul x10, x9, x9
    cmp x10, x20
    b.gt Lprime                // d * d > n: no divisor found
    udiv x11, x20, x9
    msub x12, x11, x9, x20     // n % d
    cbz x12, Lnot_prime
    add x9, x9, #1
    b Ltry
Lprime:
    add x19, x19, #1
Lnot_prime:
    add x20, x20, #1
    b Lnext_n
Ldone:
    str x19, [sp]
    adrp x0, Lfmt@PAGE
    add x0, x0, Lfmt@PAGEOFF
    bl _printf
    mov w0, #0
    ldr x21, [sp, #8]
    ldp x19, x20, [sp, #16]
    ldp x29, x30, [sp, #32]
    add sp, sp, #48
    ret

.section __TEXT,__cstring
Lfmt: .asciz "primes below 3000000: %ld\n"
