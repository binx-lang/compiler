// BinX runtime: switching between processes (AArch64, Apple).
//
// Compiled BinX code keeps the current worker (BxWorker*) in x28.
// Worker fields: limit @0, reds @8, sys_sp @16, action @24, current @32,
// scratch @40, sched (BxCtx) @136. BxCtx: x19..x28 @0, x29 @80, x30 @88,
// sp @96, d8..d15 @104. BxProc: x29 @0, x30 @8, sp @16. A process keeps its
// callee-saved x19..x26 (where compiled code holds Int variables) on its own
// stack while it is switched out: 64 bytes at sp, x19 first.

.text

// void bx_run_proc(BxWorker *w, BxProc *p)
// Called by the scheduler: saves the scheduler's registers and resumes `p`.
// Returns when the process parks, yields or finishes (w->action says which).
.globl _bx_run_proc
.p2align 2
_bx_run_proc:
    add x9, x0, #136
    mov x10, sp
    stp x19, x20, [x9, #0]
    stp x21, x22, [x9, #16]
    stp x23, x24, [x9, #32]
    stp x25, x26, [x9, #48]
    stp x27, x28, [x9, #64]
    stp x29, x30, [x9, #80]
    str x10, [x9, #96]
    stp d8, d9, [x9, #104]
    stp d10, d11, [x9, #120]
    stp d12, d13, [x9, #136]
    stp d14, d15, [x9, #152]
    // C functions called by the process run on this thread's stack, below us.
    sub x10, x10, #256
    and x10, x10, #-16
    str x10, [x0, #16]
    // Resume the process.
    ldp x29, x30, [x1, #0]
    ldr x10, [x1, #16]
    mov sp, x10
    ldp x19, x20, [sp], #16
    ldp x21, x22, [sp], #16
    ldp x23, x24, [sp], #16
    ldp x25, x26, [sp], #16
    mov x28, x0
    ret

// Called by compiled code (on the process stack, x28 = worker). They save the
// process and return into the scheduler from bx_run_proc.
.globl _bx_park
.p2align 2
_bx_park:                   // wait until woken (channel message, I/O, timer)
    mov x9, #1
    b Lswitch_out

.globl _bx_yield
.p2align 2
_bx_yield:                  // let other processes run
    mov x9, #2
    b Lswitch_out

.globl _bx_proc_finish
.p2align 2
_bx_proc_finish:            // x0 = the process function's result
    mov x9, #3
    b Lswitch_out

.globl _bx_proc_crash
.p2align 2
_bx_proc_crash:             // x0 = worker. From C, after a panic: never returns
    mov x28, x0
    mov x9, #4
    b Lswitch_out

Lswitch_out:
    str x9, [x28, #24]
    str x0, [x28, #40]
    // Keep the process's callee-saved registers on its own stack (the red
    // zone below every frame leaves room for them).
    stp x25, x26, [sp, #-16]!
    stp x23, x24, [sp, #-16]!
    stp x21, x22, [sp, #-16]!
    stp x19, x20, [sp, #-16]!
    ldr x10, [x28, #32]
    mov x11, sp
    stp x29, x30, [x10, #0]
    str x11, [x10, #16]
    add x9, x28, #136
    ldp x19, x20, [x9, #0]
    ldp x21, x22, [x9, #16]
    ldp x23, x24, [x9, #32]
    ldp x25, x26, [x9, #48]
    ldp x27, x28, [x9, #64]
    ldp x29, x30, [x9, #80]
    ldr x10, [x9, #96]
    mov sp, x10
    ldp d8, d9, [x9, #104]
    ldp d10, d11, [x9, #120]
    ldp d12, d13, [x9, #136]
    ldp d14, d15, [x9, #152]
    ret

// First code a new process runs: x19 = its arguments (8 slots at the top of
// its stack, where sp points), x20 = the function.
.globl _bx_proc_entry
.p2align 2
_bx_proc_entry:
    mov x29, #0             // end of the frame chain (bx_morestack walks it)
    ldp x0, x1, [x19, #0]
    ldp x2, x3, [x19, #16]
    ldp x4, x5, [x19, #32]
    ldp x6, x7, [x19, #48]
    add sp, sp, #48         // the argument slots are free again, but the last two:
    str x20, [sp, #8]       // the function, for binx top (top_function)
    blr x20
    // A failure it returned, that nothing handled, crashes the process
    // (bx_proc_returned, on the worker's C stack; x29 is 0 again here).
    mov x27, sp
    ldr x16, [x28, #16]
    mov sp, x16
    bl _bx_proc_returned
    mov sp, x27
    b _bx_proc_finish

// Called from a function prologue when the process stack is too small, or
// from a loop's back edge (x9 = 0). It is also how a process is preempted:
// the monitor thread sets the stack limit so that the next check fails.
// x9 = bytes needed, x10 = the function's return address (its x30).
// Arguments x0..x7 are preserved; sp and x29 are moved to the new stack.
// Yields afterwards if the process's turn is over.
.globl _bx_morestack
.p2align 2
_bx_morestack:
    stp x0, x1, [x28, #40]
    stp x2, x3, [x28, #56]
    stp x4, x5, [x28, #72]
    stp x6, x7, [x28, #88]
    stp x10, x30, [x28, #104]
    mov x11, sp
    str x11, [x28, #120]
    ldr x12, [x28, #16]
    mov sp, x12
    mov x0, x28
    mov x1, x11
    mov x2, x29
    mov x3, x9
    bl _bx_morestack_c      // returns how far the stack moved
    ldr x11, [x28, #120]
    add x11, x11, x0
    mov sp, x11
    cbz x29, 1f
    add x29, x29, x0
1:
    ldp x6, x7, [x28, #88]
    ldp x4, x5, [x28, #72]
    ldp x2, x3, [x28, #56]
    ldp x10, x30, [x28, #104]
    ldp x0, x1, [x28, #40]
    ldr x9, [x28, #128]
    cbnz x9, 2f
    ret
2:  str xzr, [x28, #128]    // turn over: yield, keeping x0..x7, x10, x30
    sub sp, sp, #96
    stp x0, x1, [sp]
    stp x2, x3, [sp, #16]
    stp x4, x5, [sp, #32]
    stp x6, x7, [sp, #48]
    stp x10, x30, [sp, #64]
    bl _bx_yield
    ldp x0, x1, [sp]
    ldp x2, x3, [sp, #16]
    ldp x4, x5, [sp, #32]
    ldp x6, x7, [sp, #48]
    ldp x10, x30, [sp, #64]
    add sp, sp, #96
    ret

// Calls a compute function (compiled by LLVM; src/llvm.rs) from BinX code.
// x16 = the function, x0..x7 = its arguments; returns its x0. It runs on a
// compute stack of the process: fixed and large, because LLVM code may keep
// pointers into its stack, so it can't be moved the way process stacks
// grow. The worker's spare stack is taken (or one from the pool) and given
// back afterwards; while the process holds it, BxProc.cstack (@56) says
// so, and the stack limit is the compute stack's (see bx_compute_check).
// The process may yield inside and come back on another worker: x28 is
// reserved in LLVM code, and only reloaded here.
.globl _bx_compute_call
.p2align 2
_bx_compute_call:
    stp x29, x30, [sp, #-16]!
    mov x29, sp
    ldr x9, [x28, #304]         // this worker's spare compute stack
    cbz x9, Lcs_get
    str xzr, [x28, #304]
Lcs_have:
    ldr x10, [x28, #32]         // the current process
    str x9, [x10, #56]
    ldr x11, [x28]
    cmn x11, #1                 // a pending "yield soon" stays
    b.eq 1f
    sub x11, x9, #0xff0, lsl #12    // CSTACK_SIZE - CSTACK_MARGIN
    str x11, [x28]
1:  mov sp, x9
    blr x16
    mov sp, x29
    ldr x10, [x28, #32]
    ldr x9, [x10, #56]
    str xzr, [x10, #56]
    ldr x11, [x28, #304]
    cbnz x11, Lcs_put
    str x9, [x28, #304]
Lcs_done:
    ldr x11, [x28]
    cmn x11, #1
    b.eq 2f
    ldr x11, [x10, #32]         // the process stack's limit again
    add x11, x11, #128          // RED_ZONE
    str x11, [x28]
2:  ldp x29, x30, [sp], #16
    ret
Lcs_get:                        // no spare: from the pool (C, on the thread's stack)
    stp x0, x1, [x28, #40]
    stp x2, x3, [x28, #56]
    stp x4, x5, [x28, #72]
    stp x6, x7, [x28, #88]
    str x16, [x28, #104]
    ldr x12, [x28, #16]
    mov sp, x12
    bl _bx_cstack_get
    mov x9, x0
    mov sp, x29
    ldp x0, x1, [x28, #40]
    ldp x2, x3, [x28, #56]
    ldp x4, x5, [x28, #72]
    ldp x6, x7, [x28, #88]
    ldr x16, [x28, #104]
    b Lcs_have
Lcs_put:                        // this worker has a spare already: to the pool
    str x0, [x28, #40]
    ldr x12, [x28, #16]
    mov sp, x12
    mov x0, x9
    bl _bx_cstack_put
    mov sp, x29
    ldr x0, [x28, #40]
    ldr x10, [x28, #32]
    b Lcs_done

// Called by compute code (C calling convention, on the compute stack) when
// its stack check fails: the time slice is over, or the stack is exhausted
// (bx_compute_check panics then). Yields if the turn is over. x27 and x28
// are reserved in compute code; d8..d15 are kept here because switching
// processes doesn't keep them.
.globl _bx_compute_slow
.p2align 2
_bx_compute_slow:
    stp x29, x30, [sp, #-80]!
    mov x29, sp
    stp d8, d9, [sp, #16]
    stp d10, d11, [sp, #32]
    stp d12, d13, [sp, #48]
    stp d14, d15, [sp, #64]
    mov x0, x28
    mov x1, sp
    bl _bx_compute_check
    cbz x0, 1f
    bl _bx_yield
1:  ldp d8, d9, [sp, #16]
    ldp d10, d11, [sp, #32]
    ldp d12, d13, [sp, #48]
    ldp d14, d15, [sp, #64]
    ldp x29, x30, [sp], #80
    ret
