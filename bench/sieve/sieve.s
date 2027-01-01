// Sieve of Eratosthenes up to 20,000,000, ten times, by hand in ARM64
// assembly (macOS). The same algorithm as sieve.c and sieve.bx, except that
// the marks are allocated and filled in one go (malloc + memset), as an
// assembly programmer would, instead of growing a list one item at a time.
.text
.p2align 2
_sieve:                        // x0 = limit -> x0 = number of primes
    stp x29, x30, [sp, #-48]!
    mov x29, sp
    stp x19, x20, [sp, #16]
    stp x21, x22, [sp, #32]
    mov x19, x0                // limit
    bl _malloc
    mov x20, x0                // marks
    mov w1, #1
    mov x2, x19
    bl _memset
    mov x21, #0                // count
    mov x22, #2                // i
Lnext_i:
    cmp x22, x19
    b.ge Lend
    ldrb w9, [x20, x22]
    cbz w9, Lskip
    add x21, x21, #1
    mul x10, x22, x22          // j = i * i
Lcross:
    cmp x10, x19
    b.ge Lskip
    strb wzr, [x20, x10]
    add x10, x10, x22
    b Lcross
Lskip:
    add x22, x22, #1
    b Lnext_i
Lend:
    mov x0, x20
    bl _free
    mov x0, x21
    ldp x21, x22, [sp, #32]
    ldp x19, x20, [sp, #16]
    ldp x29, x30, [sp], #48
    ret

.globl _main
.p2align 2
_main:
    sub sp, sp, #48
    stp x29, x30, [sp, #32]
    add x29, sp, #32
    stp x19, x20, [sp, #16]
    mov x19, #0                // total
    mov x20, #10               // rounds left
Lround:
    movz x0, #0x2D00           // 20,000,000 = 0x1312D00
    movk x0, #0x131, lsl #16
    bl _sieve
    add x19, x19, x0
    subs x20, x20, #1
    b.ne Lround
    str x19, [sp]
    adrp x0, Lfmt@PAGE
    add x0, x0, Lfmt@PAGEOFF
    bl _printf
    mov w0, #0
    ldp x19, x20, [sp, #16]
    ldp x29, x30, [sp, #32]
    add sp, sp, #48
    ret

.section __TEXT,__cstring
Lfmt: .asciz "primes found: %ld\n"
