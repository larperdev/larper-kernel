.section .bss
.align 8
saved_kernel_rsp:
    .quad 0

.section .text
.code64
.global user_mode_entry
.type user_mode_entry, @function
user_mode_entry:
    /* Save the kernel context.  user_mode_resume restores it after sys_exit. */
    pushq %rbx
    pushq %rbp
    pushq %r12
    pushq %r13
    pushq %r14
    pushq %r15
    movq %rsp, saved_kernel_rsp(%rip)

    /* rdi = entry, rsi = user stack, rdx = user CS, rcx = user DS. */
    movw %cx, %ax
    movw %ax, %ds
    movw %ax, %es

    pushq %rcx              /* SS */
    pushq %rsi              /* RSP */
    pushq $0x202            /* RFLAGS: IF set, IOPL 0 */
    pushq %rdx              /* CS */
    pushq %rdi              /* RIP */
    iretq

.global user_mode_resume
.type user_mode_resume, @function
user_mode_resume:
    movq saved_kernel_rsp(%rip), %rsp

    /* The syscall frame is abandoned; restore kernel data selectors and the
       caller's callee-saved registers, then return to Rust. */
    movw $0x10, %ax
    movw %ax, %ds
    movw %ax, %es

    popq %r15
    popq %r14
    popq %r13
    popq %r12
    popq %rbp
    popq %rbx
    sti
    ret

/* Enter ring 3 without a saved kernel continuation.  The scheduler has already
   pointed TSS.rsp0 at this task's kernel stack.  rdi = entry, rsi = user stack,
   rdx = user CS, rcx = user DS.  This never returns. */
.global user_mode_start
.type user_mode_start, @function
user_mode_start:
    movw %cx, %ax
    movw %ax, %ds
    movw %ax, %es
    pushq %rcx              /* SS */
    pushq %rsi              /* RSP */
    pushq $0x202            /* RFLAGS: IF set, IOPL 0 */
    pushq %rdx              /* CS */
    pushq %rdi              /* RIP */
    iretq
.size user_mode_start, . - user_mode_start

/* Same as user_mode_start, but put the fifth argument in RDI for the user
   entry function.  r8 = argument. */
.global user_mode_start_arg
.type user_mode_start_arg, @function
user_mode_start_arg:
    movw %cx, %ax
    movw %ax, %ds
    movw %ax, %es
    pushq %rcx              /* SS */
    pushq %rsi              /* RSP */
    pushq $0x202            /* RFLAGS */
    pushq %rdx              /* CS */
    pushq %rdi              /* RIP */
    movq %r8, %rdi          /* user argument */
    iretq
.size user_mode_start_arg, . - user_mode_start_arg
