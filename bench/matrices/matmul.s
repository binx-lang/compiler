// 300x300 matrix multiply of Ints, five times, by hand in ARM64 assembly
// (macOS). The same algorithm and loop order (i, k, j) as matmul.c.
.text
.p2align 2
_matmul:                       // x0 = a, x1 = b, x2 = n -> x0 = c (calloc'd)
    stp x29, x30, [sp, #-64]!
    mov x29, sp
    stp x19, x20, [sp, #16]
    stp x21, x22, [sp, #32]
    stp x23, x24, [sp, #48]
    mov x19, x0                // a
    mov x20, x1                // b
    mov x21, x2                // n
    mul x0, x2, x2
    mov x1, #8
    bl _calloc
    mov x22, x0                // c
    lsl x23, x21, #3           // row size in bytes
    mov x9, #0                 // i
Li:
    cmp x9, x21
    b.ge Lret
    madd x13, x9, x23, x22     // c row i
    madd x14, x9, x23, x19     // a row i
    mov x10, #0                // k
Lk:
    cmp x10, x21
    b.ge Li_next
    ldr x11, [x14, x10, lsl #3]    // x = a[i*n+k]
    madd x15, x10, x23, x20    // b row k
    mov x16, x13               // c[i*n+0]
    mov x12, x21               // j counter
Lj:
    ldr x6, [x15], #8
    ldr x7, [x16]
    madd x7, x11, x6, x7
    str x7, [x16], #8
    subs x12, x12, #1
    b.ne Lj
    add x10, x10, #1
    b Lk
Li_next:
    add x9, x9, #1
    b Li
Lret:
    mov x0, x22
    ldp x23, x24, [sp, #48]
    ldp x21, x22, [sp, #32]
    ldp x19, x20, [sp, #16]
    ldp x29, x30, [sp], #64
    ret

.globl _main
.p2align 2
_main:
    sub sp, sp, #80
    stp x29, x30, [sp, #64]
    add x29, sp, #64
    stp x19, x20, [sp, #16]
    stp x21, x22, [sp, #32]
    stp x23, x24, [sp, #48]
    mov x21, #300              // n
    mul x22, x21, x21          // n * n
    lsl x0, x22, #3
    bl _malloc
    mov x19, x0                // a
    lsl x0, x22, #3
    bl _malloc
    mov x20, x0                // b
    mov x9, #0
    mov x10, #7
    mov x11, #5
Lfill:
    udiv x12, x9, x10
    msub x12, x12, x10, x9
    str x12, [x19, x9, lsl #3] // a[i] = i % 7
    udiv x12, x9, x11
    msub x12, x12, x11, x9
    str x12, [x20, x9, lsl #3] // b[i] = i % 5
    add x9, x9, #1
    cmp x9, x22
    b.lt Lfill
    mov x23, #0                // check
    mov x24, #0                // r
Lround:
    mov x0, x19
    mov x1, x20
    mov x2, x21
    bl _matmul
    mov x1, #1000
    mul x1, x24, x1
    add x1, x1, #17
    ldr x2, [x0, x1, lsl #3]
    add x23, x23, x2           // check += c[r*1000+17]
    bl _free
    add x24, x24, #1
    cmp x24, #5
    b.lt Lround
    str x23, [sp]
    adrp x0, Lfmt@PAGE
    add x0, x0, Lfmt@PAGEOFF
    bl _printf
    mov w0, #0
    ldp x23, x24, [sp, #48]
    ldp x21, x22, [sp, #32]
    ldp x19, x20, [sp, #16]
    ldp x29, x30, [sp, #64]
    add sp, sp, #80
    ret

.section __TEXT,__cstring
Lfmt: .asciz "check: %lld\n"
