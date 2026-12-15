// Recursive Fibonacci of 40, written by hand in ARM64 assembly (macOS).
// The same algorithm as fib.c and fib.bx: a reference for the hardware limit.
.text
.p2align 2
_fib:                          // x0 = n -> x0 = fib(n)
    cmp x0, #2
    b.lt 1f                    // fib(0) = 0, fib(1) = 1: n itself
    stp x29, x30, [sp, #-32]!
    mov x29, sp
    stp x19, x20, [sp, #16]
    mov x19, x0
    sub x0, x0, #1
    bl _fib
    mov x20, x0
    sub x0, x19, #2
    bl _fib
    add x0, x0, x20
    ldp x19, x20, [sp, #16]
    ldp x29, x30, [sp], #32
1:  ret

.globl _main
.p2align 2
_main:
    sub sp, sp, #32
    stp x29, x30, [sp, #16]
    add x29, sp, #16
    mov x0, #40
    bl _fib
    str x0, [sp]               // printf's variadic argument goes on the stack
    adrp x0, Lfmt@PAGE
    add x0, x0, Lfmt@PAGEOFF
    bl _printf
    mov w0, #0
    ldp x29, x30, [sp, #16]
    add sp, sp, #32
    ret

.section __TEXT,__cstring
Lfmt: .asciz "fib(40) = %lld\n"
