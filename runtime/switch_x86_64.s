# BinX runtime: switching between processes (x86-64, Linux). The ARM64
# version is switch.s; this one does the same, for code translated by
# src/x86.rs.
#
# Compiled BinX code keeps the current worker (BxWorker*) in r15.
# Worker fields: limit @0, preempt @8, sys_sp @16, action @24, current @32,
# scratch @40 (scratch[11] @128: bx_morestack must yield), sched @136,
# cstack_spare @304, xregs @312: the ARM registers that have no x86 one
# (x6 @312, x7 @320, x9 @328, x10 @336, x11..x15 @344..376, x17 @384,
# x22..x26 @392..424, x30 @432).
# The scheduler's registers (BxCtx at sched): rbx @0, r12 @8, r13 @16,
# r14 @24, r15 @32, rbp @40, rsp @48. BxProc: rbp @0, sp @16, cstack @56.
#
# A switched-out process keeps, on its own stack from its sp up: x26..x22
# (its registers in xregs), r13, r12, rbx (x21..x19, where compiled code
# holds Int variables), then the address to resume at.

.intel_syntax noprefix
.text

# void bx_run_proc(BxWorker *w, BxProc *p)
# Called by the scheduler: saves the scheduler's registers and resumes `p`.
# Returns when the process parks, yields or finishes (w->action says which).
.globl bx_run_proc
.p2align 4
bx_run_proc:
    mov [rdi + 136], rbx
    mov [rdi + 144], r12
    mov [rdi + 152], r13
    mov [rdi + 160], r14
    mov [rdi + 168], r15
    mov [rdi + 176], rbp
    mov [rdi + 184], rsp
    # C functions called by the process run on this thread's stack, below us.
    lea rax, [rsp - 256]
    and rax, -16
    mov [rdi + 16], rax
    # Resume the process.
    mov rbp, [rsi]
    mov rsp, [rsi + 16]
    mov r15, rdi
    pop qword ptr [r15 + 424]
    pop qword ptr [r15 + 416]
    pop qword ptr [r15 + 408]
    pop qword ptr [r15 + 400]
    pop qword ptr [r15 + 392]
    pop r13
    pop r12
    pop rbx
    ret

# Called by compiled code (on the process stack, r15 = worker). They save the
# process and return into the scheduler from bx_run_proc.
.globl bx_park
.p2align 4
bx_park:                    # wait until woken (channel message, I/O, timer)
    mov eax, 1
    jmp .Lswitch_out

.globl bx_yield
.p2align 4
bx_yield:                   # let other processes run
    mov eax, 2
    jmp .Lswitch_out

.globl bx_proc_finish
.p2align 4
bx_proc_finish:             # rdi = the process function's result
    mov eax, 3
    jmp .Lswitch_out

.globl bx_proc_crash
.p2align 4
bx_proc_crash:              # rdi = worker. From C, after a panic: never returns
    mov r15, rdi
    mov eax, 4
    jmp .Lswitch_out

.Lswitch_out:
    mov [r15 + 24], rax
    mov [r15 + 40], rdi
    # Keep the process's registers on its own stack (the red zone below
    # every frame leaves room for them).
    push rbx
    push r12
    push r13
    push qword ptr [r15 + 392]
    push qword ptr [r15 + 400]
    push qword ptr [r15 + 408]
    push qword ptr [r15 + 416]
    push qword ptr [r15 + 424]
    mov rax, [r15 + 32]
    mov [rax], rbp
    mov [rax + 16], rsp
    mov rbx, [r15 + 136]
    mov r12, [r15 + 144]
    mov r13, [r15 + 152]
    mov r14, [r15 + 160]
    mov rbp, [r15 + 176]
    mov rsp, [r15 + 184]
    mov r15, [r15 + 168]
    ret

# First code a new process runs: rbx = its arguments (8 slots at the top of
# its stack, where sp points), r12 = the function.
.globl bx_proc_entry
.p2align 4
bx_proc_entry:
    xor ebp, ebp            # end of the frame chain (bx_morestack walks it)
    mov rdi, [rbx]
    mov rsi, [rbx + 8]
    mov rdx, [rbx + 16]
    mov rcx, [rbx + 24]
    mov r8, [rbx + 32]
    mov r9, [rbx + 40]
    mov rax, [rbx + 48]
    mov [r15 + 312], rax
    mov rax, [rbx + 56]
    mov [r15 + 320], rax
    add rsp, 48             # the argument slots are free again, but the last two:
    mov [rsp + 8], r12      # the function, for binx top (top_function)
    call r12
    # A failure it returned, that nothing handled, crashes the process
    # (bx_proc_returned, on the worker's C stack, with no frame chain).
    mov r12, rsp
    xor ebp, ebp
    mov rsp, [r15 + 16]
    call bx_proc_returned
    mov rsp, r12
    mov rdi, rax
    jmp bx_proc_finish

# Called from a function prologue when the process stack is too small, or
# from a loop's back edge (x9 = 0). It is also how a process is preempted:
# the monitor thread sets the stack limit so that the next check fails.
# x9 (@328) = bytes needed; x10 (@336) = the function's return address.
# Arguments rdi..r9 are kept, and the 7th and 8th in their slots (x6, x7;
# loops that call nothing keep variables there too): those belong to the
# worker, so other processes use them during the yield. rsp and rbp are
# moved to the new stack.
# Yields afterwards if the process's turn is over.
.globl bx_morestack
.p2align 4
bx_morestack:
    mov [r15 + 40], rdi
    mov [r15 + 48], rsi
    mov [r15 + 56], rdx
    mov [r15 + 64], rcx
    mov [r15 + 72], r8
    mov [r15 + 80], r9
    mov [r15 + 120], rsp
    mov rdi, r15
    mov rsi, rsp            # (the return address is moved with the stack)
    mov rdx, rbp
    mov rcx, [r15 + 328]
    mov rsp, [r15 + 16]
    call bx_morestack_c     # returns how far the stack moved
    mov rsp, [r15 + 120]
    add rsp, rax
    test rbp, rbp
    jz 1f
    add rbp, rax
1:
    mov rdi, [r15 + 40]
    mov rsi, [r15 + 48]
    mov rdx, [r15 + 56]
    mov rcx, [r15 + 64]
    mov r8, [r15 + 72]
    mov r9, [r15 + 80]
    cmp qword ptr [r15 + 128], 0
    jne 2f
    ret
2:  mov qword ptr [r15 + 128], 0  # turn over: yield, keeping rdi..r9, x6, x7, x10, x30
                            # (what this pushes: YIELD_ROOM in sched.c)
    push rdi
    push rsi
    push rdx
    push rcx
    push r8
    push r9
    push qword ptr [r15 + 312]
    push qword ptr [r15 + 320]
    push qword ptr [r15 + 336]
    push qword ptr [r15 + 432]
    call bx_yield           # may come back on another worker (r15)
    pop qword ptr [r15 + 432]
    pop qword ptr [r15 + 336]
    pop qword ptr [r15 + 320]
    pop qword ptr [r15 + 312]
    pop r9
    pop r8
    pop rcx
    pop rdx
    pop rsi
    pop rdi
    ret

# Calls a compute function (compiled by LLVM; src/llvm.rs) from BinX code.
# r10 = the function, rdi..r9 = its arguments, the 7th and 8th in the slots
# x6 and x7 (C code finds those on the stack); returns its result in rdi.
# It runs on a compute stack of the process (see switch.s). The process may
# yield inside and come back on another worker, so r15 is read again from
# the thread afterwards (LLVM code saves and restores it as its own).
.globl bx_compute_call
.p2align 4
bx_compute_call:
    push rbp
    mov rbp, rsp
    mov rax, [r15 + 304]        # this worker's spare compute stack
    test rax, rax
    jz .Lcs_get
    mov qword ptr [r15 + 304], 0
.Lcs_have:
    mov r11, [r15 + 32]         # the current process
    mov [r11 + 56], rax
    cmp qword ptr [r15], -1     # a pending "yield soon" stays
    je 1f
    lea r11, [rax - 0xff0000]   # CSTACK_SIZE - CSTACK_MARGIN
    mov [r15], r11
1:  mov rsp, rax
    push qword ptr [r15 + 320]  # the 8th argument, then the 7th: rsp stays
    push qword ptr [r15 + 312]  # a multiple of 16, as C wants it
    call r10
    mov r15, qword ptr fs:[bx_tls_worker@tpoff]
    mov rdi, rax
    mov rsp, rbp
    mov r10, [r15 + 32]
    mov rax, [r10 + 56]
    mov qword ptr [r10 + 56], 0
    cmp qword ptr [r15 + 304], 0
    jne .Lcs_put
    mov [r15 + 304], rax
.Lcs_done:
    cmp qword ptr [r15], -1
    je 2f
    mov r11, [r10 + 32]         # the process stack's limit again
    add r11, 128                # RED_ZONE
    mov [r15], r11
2:  pop rbp
    ret
.Lcs_get:                       # no spare: from the pool (C, on the thread's stack)
    mov [r15 + 40], rdi
    mov [r15 + 48], rsi
    mov [r15 + 56], rdx
    mov [r15 + 64], rcx
    mov [r15 + 72], r8
    mov [r15 + 80], r9
    mov [r15 + 88], r10
    mov rsp, [r15 + 16]
    call bx_cstack_get
    mov rsp, rbp
    mov rdi, [r15 + 40]
    mov rsi, [r15 + 48]
    mov rdx, [r15 + 56]
    mov rcx, [r15 + 64]
    mov r8, [r15 + 72]
    mov r9, [r15 + 80]
    mov r10, [r15 + 88]
    jmp .Lcs_have
.Lcs_put:                       # this worker has a spare already: to the pool
    mov [r15 + 40], rdi
    mov rsp, [r15 + 16]
    mov rdi, rax
    call bx_cstack_put
    mov rsp, rbp
    mov rdi, [r15 + 40]
    mov r10, [r15 + 32]
    jmp .Lcs_done

# Called by compute code (C calling convention, on the compute stack) when
# its stack check fails: the time slice is over, or the stack is exhausted
# (bx_compute_check panics then). Yields if the turn is over. r14 and r15
# are LLVM's own registers there: kept here, since a switch doesn't keep them.
.globl bx_compute_slow
.p2align 4
bx_compute_slow:
    push rbp
    mov rbp, rsp
    push r14
    push r15
    mov r15, qword ptr fs:[bx_tls_worker@tpoff]
    mov rdi, r15
    mov rsi, rsp
    call bx_compute_check
    test rax, rax
    jz 1f
    call bx_yield
1:  pop r15
    pop r14
    pop rbp
    ret

.section .note.GNU-stack,"",@progbits
